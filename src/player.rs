//! 对话里的声音和视频：读到的、写出来的、合成的，接在那一步下面，能直接放。
//! 声音 symphonia 解，喇叭 macOS、Windows 用 cpal，Linux 用 pacat（同 voice.rs）。边解边放，长的不全装进内存。
//! 视频的画面系统解（film.rs），跟着声音走；没有声音的、这台没有喇叭的自己走表。
//! 这里解不了的交给系统的程序（opener.rs）。
//! 那台机器上的边取边放（flow.rs）：声音读到没取到的地方等着；画面是系统解的，不会等，
//! 先由探路的（Scout）在前面走几秒，走得到的才让它解。取得比放得慢时先攒够，不放一下停一下。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::film::{self, Frame, Reel};
use crate::flow::{Flow, Line, Reader};
use crate::gfx::Quad;
use crate::icon::Icon;
use crate::leap::{self, Leap};
use crate::pictures::Look;
use crate::places::leaf;
use crate::text::Src;
use crate::voice::Rate;
use crate::{Hit, State, inside, look, opener};

/// 一张多宽多高：下面这条放、停、进度都有，视频的上面多一块画面
const HIGH: f32 = 52.0;
const SCREEN: f32 = 225.0;
/// 画面离边多远
const PAD: f32 = 6.0;
/// 放的时候最多解多大（文件卡片里能放得很大）；没放时露的第一张
const MOST: (u32, u32) = (1280, 720);
const SMALL: (u32, u32) = (800, 450);
/// 先解好几秒
const AHEAD: usize = 2;
/// 边取边放：系统解画面时自己会往前多读，读到还没取到的（空的）就停在那、或者放出花的。
/// 前面这么多秒、再加这么多字节取到了才让它解。量过：Mac 一次一块约 1 MB、再加不到 4 秒；Windows 要 7 到 10 秒
const MARGIN: f64 = if cfg!(windows) { 12.0 } else { 5.0 };
const MORE: u64 = 3 << 19;
/// 跳过去要从前面的关键画面解起。不知道在哪的（leap.rs 读不出来），当它最远在这么多秒以前
const BACK: f64 = 12.0;
/// 换系统的程序放
const ELSEWHERE: &str = "用系统的程序打开";
/// 停了这么久就把喇叭还给系统
const IDLE: Duration = Duration::from_secs(5);
/// 进度多久画一次
const STEP: Duration = Duration::from_millis(200);
/// 不用设备自己的采样率时（pacat）
const PIPE: u32 = 48000;

/// 能放的是哪一种：声音、视频；别的是 None
pub fn media(path: &str) -> Option<&'static str> {
    opener::kind(path).filter(|kind| ["声音", "视频"].contains(kind))
}

/// 占多大
pub fn size(path: &str) -> (f32, f32) {
    if film(path) { (412.0, PAD + SCREEN + HIGH) } else { (300.0, HIGH) }
}

/// 窄的地方占多大：视频的跟着矮下去
pub fn fitted(path: &str, wide: f32) -> (f32, f32) {
    let (w, h) = size(path);
    let w = w.min(wide);
    (w, if film(path) { PAD + (w - PAD * 2.0) * 9.0 / 16.0 + HIGH } else { h })
}

/// 文件卡片里：声音的在中间偏上；视频放得下多大就多大，画面 16 比 9
pub fn within(path: &str, r: [f32; 4]) -> [f32; 4] {
    let (w, h) = size(path);
    let (most, top) = (r[2] - 24.0, r[1] + (r[3] * 0.36).max(20.0) + 32.0);
    let (w, h, top) = if film(path) {
        let high = ((most - PAD * 2.0) * 9.0 / 16.0).min(r[3] - 64.0 - PAD - HIGH).max(60.0);
        ((high * 16.0 / 9.0 + PAD * 2.0).min(most), PAD + high + HIGH, r[1] + 44.0)
    } else {
        (w.min(most), h, top)
    };
    [r[0] + (r[2] - w) / 2.0, top, w, h]
}

fn film(path: &str) -> bool {
    media(path) == Some("视频")
}

/// 正在放的一盘
#[derive(Default)]
struct Tape {
    /// 解好、还没放的（左、右）
    ready: VecDeque<[f32; 2]>,
    /// 放到第几秒、一共几秒（不知道是 0）
    at: f64,
    long: f64,
    seek: Option<f64>,
    on: bool,
    /// 解到头了
    done: bool,
    /// 放完了：再点从头来
    ended: bool,
    over: bool,
    /// 画面还没出来：先不走
    waits: bool,
    /// 画面有几秒：声音先完了的接着走到这里
    reach: f64,
    /// 画面跳到第几秒、新解出来还没画的一张
    turn: Option<f64>,
    frame: Option<Frame>,
    /// 后面的还没取到：等攒够了再走；放起来过没有
    short: bool,
    begun: bool,
    /// 放不了，为什么
    why: Option<String>,
}

struct Deck {
    tape: Mutex<Tape>,
    moved: Condvar,
    wake: Box<dyn Fn() + Send + Sync>,
    /// 还在从那台取的
    flow: Option<Arc<Flow>>,
}

impl Deck {
    fn tape(&self) -> MutexGuard<'_, Tape> {
        self.tape.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn fail(&self, why: String) {
        let mut t = self.tape();
        (t.why, t.on) = (Some(why), false);
        drop(t);
        (self.wake)();
    }

    /// 喇叭要一截：停着、还没解出来的给静音
    fn fill(&self, out: &mut [f32], channels: usize, rate: u32) {
        out.fill(0.0);
        let mut t = self.tape();
        if !t.on || t.waits || t.short {
            return;
        }
        let mut n = 0;
        for frame in out.chunks_exact_mut(channels) {
            let Some([left, right]) = t.ready.pop_front() else { break };
            n += 1;
            match frame {
                [one] => *one = (left + right) / 2.0,
                [l, r, ..] => (*l, *r) = (left, right),
                [] => {}
            }
        }
        let ran_out = t.done && t.ready.is_empty();
        if ran_out && t.at < t.reach {
            n = out.len() / channels;
        }
        t.at += n as f64 / rate as f64;
        t.short = !t.done && t.ready.is_empty() && self.flow().is_some();
        if ran_out && t.at >= t.reach {
            (t.on, t.ended) = (false, true);
            (self.wake)();
        }
        self.moved.notify_all();
    }

    /// 还没取完的
    fn flow(&self) -> Option<&Arc<Flow>> {
        self.flow.as_ref().filter(|f| !f.whole())
    }

    /// 等着的：手头有了、后面的也赶得上了就走
    fn settle(&self) {
        let mut t = self.tape();
        if t.short && self.flow().is_none_or(|f| !t.waits && (t.done || !t.ready.is_empty()) && f.wait_for(t.at, t.long) == Some(0.0)) {
            (t.short, t.begun) = (false, true);
        }
    }

    /// 等到整个取完；不要了、不取了是 false
    fn whole(&self) -> bool {
        self.flow.as_ref().is_none_or(|f| f.wait_whole(&|| self.tape().over))
    }

    /// 整个取到了才说放不了：交给系统的得是完整的。不要了、不取了就算了
    fn give_up(&self, why: String) {
        if self.whole() {
            self.fail(why);
        }
    }
}

/// 怎么等：放的又跳走了（picture 是画面那头）、不要了，就不等了；还没开起来的只看要不要
fn line(deck: &Arc<Deck>, flow: &Arc<Flow>, picture: bool, opened: &Arc<AtomicBool>) -> Line {
    let (d, opened) = (deck.clone(), opened.clone());
    let stop = move || {
        let t = d.tape();
        t.over || opened.load(Relaxed) && if picture { t.turn.is_some() } else { t.seek.is_some() }
    };
    let d = deck.clone();
    let slow = move || {
        // 画面接不上了：声音也停下，一起等
        if picture {
            let mut t = d.tape();
            (t.waits, t.short) = (true, true);
        }
    };
    Line::new(flow.clone(), stop, slow)
}

/// 给 symphonia 读的
fn source(file: &Path, line: Option<Line>) -> Result<Box<dyn symphonia::core::io::MediaSource>, String> {
    let open = std::fs::File::open(file).map_err(|e| format!("打不开：{e}"))?;
    let Some(line) = line else { return Ok(Box::new(open)) };
    Reader::new(line, open).map(|r| Box::new(r) as _).ok_or("没取到".into())
}

fn probe(file: &Path, source: Box<dyn symphonia::core::io::MediaSource>) -> Result<Box<dyn symphonia::core::formats::FormatReader>, String> {
    let mut hint = symphonia::core::formats::probe::Hint::new();
    hint.with_extension(&file.extension().unwrap_or_default().to_string_lossy().to_lowercase());
    let source = symphonia::core::io::MediaSourceStream::new(source, Default::default());
    symphonia::default::get_probe().probe(&hint, source, Default::default(), Default::default()).map_err(|e| format!("放不了：{e}"))
}

/// 画面前面探路的：照文件里的先后往后读，读到第几秒，那以前的就都取到了
struct Scout {
    format: Box<dyn symphonia::core::formats::FormatReader>,
    leap: Option<Leap>,
    line: Line,
    at: f64,
    /// 系统往前读得比想的多，读到了空的：再放宽几倍
    wide: f64,
    /// 走到最后了：跳回来要重新打开（同 Sound 的 spent）
    ended: bool,
}

impl Scout {
    /// 不用等的（取完了的、这台上的）是 None；看不懂的（avi）等整个取完，也是 None
    fn open(deck: &Arc<Deck>, file: &Path) -> Option<Scout> {
        let opened = Arc::new(AtomicBool::new(false));
        let line = line(deck, deck.flow()?, true, &opened);
        match source(file, Some(line.clone())).and_then(|s| probe(file, s)) {
            Ok(format) => {
                // 目录刚才已经取来了，不多等
                let leap = (format.format_info().short_name == "isomp4").then(|| Reader::new(line.clone(), std::fs::File::open(file).ok()?).and_then(|mut r| leap::read(&mut r))).flatten();
                opened.store(true, Relaxed);
                Some(Scout { format, leap, line, at: 0.0, wide: 1.0, ended: false })
            }
            Err(_) => {
                deck.whole();
                None
            }
        }
    }

    /// 够它从第 to 秒往后解了才回；跳走了、不要了也回
    fn reach(&mut self, to: f64) {
        let to = self.leap.as_ref().map_or(to, |l| l.till(to));
        while !self.line.flow.whole() {
            if self.at >= to + MARGIN * self.wide {
                return self.line.more((MORE as f64 * self.wide) as u64);
            }
            match self.format.next_packet() {
                Ok(Some(packet)) => {
                    let base = self.format.tracks().iter().find(|t| t.id == packet.track_id).and_then(|t| t.time_base);
                    self.at = self.at.max(base.map_or(0.0, |b| packet.pts.get() as f64 * b.numer.get() as f64 / b.denom.get() as f64));
                }
                Ok(None) => {
                    self.ended = true;
                    return;
                }
                // 看不懂了，剩下的不猜
                Err(_) => {
                    self.line.flow.wait_whole(&*self.line.stop);
                    return;
                }
            }
        }
    }

    fn seek(&mut self, at: f64) {
        use symphonia::core::formats::{SeekMode, SeekTo};
        // mkv 的目录它自己会看：给它哪一秒，它从那以前最近的关键画面读起
        let back = if self.format.format_info().short_name == "matroska" { leap::SLACK } else { BACK };
        let at = self.leap.as_ref().map_or((at - back).max(0.0), |l| l.from(at));
        let time = symphonia::core::units::Time::try_from_secs_f64(at).unwrap_or_default();
        self.at = if self.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: None }).is_ok() { at } else { 0.0 };
    }
}

/// 放着的声音；丢掉就停
pub struct Player {
    /// 那台机器上的哪个文件
    pub path: String,
    /// 在哪段会话里点的
    of: Option<String>,
    /// 取回来放在哪了：这里放不了时交给系统
    file: PathBuf,
    film: bool,
    deck: Arc<Deck>,
    due: Instant,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.deck.tape().over = true;
        self.deck.moved.notify_all();
    }
}

impl Player {
    /// flow：还在取着的，取到哪了
    pub fn new(path: String, of: Option<String>, file: PathBuf, flow: Option<Arc<Flow>>, wake: impl Fn() + Send + Sync + 'static) -> Player {
        let film = film(&path);
        let tape = Tape { on: true, short: flow.is_some(), begun: flow.is_none(), waits: film, reach: if film { f64::INFINITY } else { 0.0 }, ..Tape::default() };
        let deck = Arc::new(Deck { tape: Mutex::new(tape), moved: Condvar::new(), wake: Box::new(wake), flow });
        let (d, f) = (deck.clone(), file.clone());
        std::thread::Builder::new()
            .name("player".into())
            .spawn(move || {
                if let Err(why) = roll(&d, &f, film) {
                    d.give_up(why);
                }
            })
            .expect("起不了线程");
        Player { path, of, file, film, deck, due: Instant::now() }
    }

    pub fn on(&self) -> bool {
        self.deck.tape().on
    }

    /// 放起来过（没等到能放的不算）
    pub fn begun(&self) -> bool {
        self.deck.tape().begun
    }

    /// 放到第几秒、一共几秒
    pub fn at(&self) -> (f64, f64) {
        let t = self.deck.tape();
        (if t.long > 0.0 { t.at.min(t.long) } else { t.at }, t.long)
    }

    /// 在等着取：里面是还要等几秒，不知道是 None
    fn slow(&self) -> Option<Option<f64>> {
        let t = self.deck.tape();
        (t.short && t.on).then(|| self.deck.flow().filter(|f| !f.unsure()).and_then(|f| f.wait_for(t.at, t.long)))
    }

    /// 停着的接着放，放着的停；放完了的从头
    pub fn flip(&self) {
        let mut t = self.deck.tape();
        t.on = !t.on;
        if t.on && t.ended {
            self.to(&mut t, 0.0);
        }
        drop(t);
        self.deck.moved.notify_all();
    }

    /// 跳到第几秒
    pub fn seek(&self, at: f64) {
        self.to(&mut self.deck.tape(), at);
        self.deck.moved.notify_all();
    }

    fn to(&self, t: &mut Tape, at: f64) {
        t.to(at);
        // 那里多半还没取到：画面、声音都有了再走
        if self.deck.flow().is_some() {
            (t.short, t.waits) = (true, self.film);
        }
    }

    /// 画面没留住：放到哪张就再给一张
    fn again(&self) {
        let mut t = self.deck.tape();
        t.turn = Some(t.at);
        drop(t);
        self.deck.moved.notify_all();
    }
}

impl Tape {
    fn to(&mut self, at: f64) {
        self.ready.clear();
        (self.at, self.seek, self.turn, self.done, self.ended) = (at, Some(at), Some(at), false, false);
    }
}

/// 一条声音：装着它的、解它的、时间怎么算
struct Sound {
    format: Box<dyn symphonia::core::formats::FormatReader>,
    decoder: Box<dyn symphonia::core::codecs::audio::AudioDecoder>,
    id: u32,
    base: Option<symphonia::core::units::TimeBase>,
    long: f64,
    /// 读到头了：mp4 的（symphonia 0.6）读到头就再也读不了，跳回来要重新打开
    spent: bool,
}

impl Sound {
    /// 里面一条声音也没有是 None
    fn open(deck: &Arc<Deck>, file: &Path) -> Result<Option<Sound>, String> {
        use symphonia::core::formats::TrackType;
        let opened = Arc::new(AtomicBool::new(false));
        let format = probe(file, source(file, deck.flow().map(|f| line(deck, f, false, &opened)))?)?;
        opened.store(true, Relaxed);
        let Some(track) = format.default_track(TrackType::Audio) else { return Ok(None) };
        let (id, base) = (track.id, track.time_base);
        let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("这种声音解不了")?;
        let decoder = symphonia::default::get_codecs().make_audio_decoder(params, &Default::default()).map_err(|e| format!("放不了：{e}"))?;
        let mut sound = Sound { id, base, long: 0.0, decoder, format, spent: false };
        let track = sound.format.default_track(TrackType::Audio).unwrap();
        let rate = track.codec_params.as_ref().and_then(|p| p.audio()).and_then(|p| p.sample_rate);
        sound.long = match (track.duration, track.num_frames, rate) {
            (Some(d), ..) if base.is_some() => sound.seconds(d.get() as i64),
            (_, Some(n), Some(rate)) => n as f64 / rate as f64,
            _ => 0.0,
        };
        Ok(Some(sound))
    }

    fn seconds(&self, ts: i64) -> f64 {
        self.base.map_or(0.0, |b| ts as f64 * b.numer.get() as f64 / b.denom.get() as f64)
    }

    /// 跳过去，返回真的到了第几秒（不知道就是 at）；跳不到是 None
    fn seek(&mut self, at: f64) -> Option<f64> {
        use symphonia::core::formats::{SeekMode, SeekTo};
        let time = symphonia::core::units::Time::try_from_secs_f64(at).unwrap_or_default();
        let to = self.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.id) });
        self.decoder.reset();
        to.ok().map(|to| if self.base.is_some() { self.seconds(to.actual_ts.get()) } else { at })
    }
}

/// 一直到不要了：该出声时开着喇叭，前面不够了就接着解
fn roll(deck: &Arc<Deck>, file: &Path, film: bool) -> Result<(), String> {
    let mut sound = Sound::open(deck, file)?;
    if film {
        let (d, f, silent) = (deck.clone(), file.to_path_buf(), sound.is_none());
        let show = move || {
            if let Err(why) = show(&d, &f, silent) {
                d.give_up(why);
            }
        };
        std::thread::Builder::new().name("film".into()).spawn(show).expect("起不了线程");
    } else if sound.is_none() {
        return Err("这个文件里没有声音".into());
    }
    {
        let mut t = deck.tape();
        t.long = t.long.max(sound.as_ref().map_or(0.0, |s| s.long));
        t.done = sound.is_none();
    }
    (deck.wake)();

    let mut speaker: Option<(Box<dyn std::any::Any>, u32)> = None;
    let (mut quiet, mut part, mut rates) = (Instant::now(), Vec::<f32>::new(), None);
    loop {
        let mut t = deck.tape();
        if t.over {
            return Ok(());
        }
        if t.on {
            quiet = Instant::now();
        }
        let (on, idle) = (t.on, quiet.elapsed() > IDLE);
        if on && speaker.is_none() || idle && speaker.is_some() {
            drop(t);
            speaker = match on.then(|| if sound.is_some() { open_speaker(deck) } else { Ok(hush(deck)) }) {
                // 没有喇叭的，画面照样看
                Some(Err(_)) if film => Some(hush(deck)),
                Some(opened) => Some(opened?),
                None => None,
            };
            continue;
        }
        let Some(&(_, rate)) = speaker.as_ref() else {
            drop(deck.moved.wait(t));
            continue;
        };
        let Some(sound) = &mut sound else {
            (t.done, t.seek) = (true, None);
            drop(deck.moved.wait(t));
            continue;
        };
        if let Some(at) = t.seek.take() {
            drop(t);
            if sound.spent && let Ok(Some(new)) = Sound::open(deck, file) {
                *sound = new;
            }
            let to = sound.seek(at);
            rates = None;
            let mut t = deck.tape();
            match to {
                // 又跳了一次的按新的来
                _ if t.seek.is_some() => {}
                Some(to) => t.at = to,
                // 声音没有那么长
                None if film => t.done = true,
                None => (t.done, t.on, t.ended) = (true, false, true),
            }
            continue;
        }
        if t.done || t.ready.len() > AHEAD * rate as usize {
            drop(deck.moved.wait_timeout(t, Duration::from_millis(200)));
            continue;
        }
        drop(t);
        let packet = match sound.format.next_packet() {
            Ok(Some(packet)) => packet,
            // 后面坏了的，放到坏的地方为止
            _ => {
                sound.spent = true;
                let mut t = deck.tape();
                if t.seek.is_none() {
                    if t.at == 0.0 && t.ready.is_empty() && !film {
                        return Err("放不了：没解出声音".into());
                    }
                    t.done = true;
                }
                continue;
            }
        };
        if packet.track_id != sound.id {
            continue;
        }
        let Ok(heard) = sound.decoder.decode(&packet) else { continue };
        let (from, n) = (heard.spec().rate(), heard.spec().channels().count().max(1));
        heard.copy_to_vec_interleaved(&mut part);
        let pair = rates.get_or_insert_with(|| [Rate::new(from, rate), Rate::new(from, rate)]);
        let mut sides = [Vec::new(), Vec::new()];
        for frame in part.chunks_exact(n) {
            for (side, out) in sides.iter_mut().enumerate() {
                pair[side].push(frame[side.min(n - 1)], |v| out.push(v));
            }
        }
        let mut t = deck.tape();
        // 正解着又跳走了：这一截不要
        if t.seek.is_none() {
            t.ready.extend(sides[0].iter().zip(&sides[1]).map(|(l, r)| [*l, *r]));
        }
    }
}

/// 画面跟着走：到点了换下一张，赶不上的跳过；跳到哪先露出那一张，停着也露
fn show(deck: &Arc<Deck>, file: &Path, silent: bool) -> Result<(), String> {
    let mut scout = Scout::open(deck, file);
    if let Some(scout) = &mut scout {
        scout.reach(0.0);
        if deck.tape().over {
            return Ok(());
        }
    }
    let mut reel = match Reel::open(file, MOST) {
        // 还没取完的不一定开得了
        Err(_) if scout.is_some() && deck.whole() => Reel::open(file, MOST)?,
        opened => opened?,
    };
    if silent && reel.sound {
        return Err("里面的声音这里放不了".into());
    }
    if reel.long > 0.0 {
        let mut t = deck.tape();
        (t.reach, t.long) = (reel.long, t.long.max(reel.long));
    }
    let (mut now, mut last, mut seen) = (true, Instant::now(), 0.0);
    let mut next = pull(&mut reel, &mut scout, deck, seen);
    if deck.tape().over {
        return Ok(());
    }
    if next.is_none() {
        return Err("放不了：没解出画面".into());
    }
    loop {
        let mut t = deck.tape();
        if t.over {
            return Ok(());
        }
        if let Some(at) = t.turn.take() {
            drop(t);
            if scout.as_ref().is_some_and(|s| s.ended) {
                scout = Scout::open(deck, file);
            }
            if let Some(scout) = &mut scout {
                scout.seek(at);
                scout.reach(at);
            }
            // 等着的时候又跳走了：直接去新的那里
            if deck.tape().turn.is_none() {
                reel.seek(at)?;
                (next, now, seen) = (pull(&mut reel, &mut scout, deck, at), true, at);
            }
            continue;
        }
        let due = next.as_ref().map(|f| f.at - t.at);
        match due {
            Some(wait) if now || wait <= 0.0 => {
                let frame = next.take();
                drop(t);
                seen = frame.as_ref().map_or(seen, |f| f.at);
                next = pull(&mut reel, &mut scout, deck, seen);
                let mut t = deck.tape();
                if t.turn.is_some() {
                    continue;
                }
                // 停下来等过：接着走的时候马上换上
                now |= t.waits;
                if let Some(last) = frame.as_ref().filter(|_| next.is_none() && t.reach.is_infinite()) {
                    // 没写多长的，放到最后一张算完
                    t.reach = last.at;
                }
                // 下一张也到点了：这张不画，追上去；老也追不上时隔一会儿画一张
                let late = next.as_ref().is_some_and(|f| f.at <= t.at) && last.elapsed() < Duration::from_millis(250);
                if t.turn.is_none() && (now || !late) {
                    (t.frame, t.waits) = (frame, false);
                    drop(t);
                    (now, last) = (false, Instant::now());
                    (deck.wake)();
                }
            }
            Some(wait) if t.on => drop(deck.moved.wait_timeout(t, Duration::from_secs_f64(wait.clamp(0.002, 0.05)))),
            _ => drop(deck.moved.wait_timeout(t, Duration::from_millis(500))),
        }
    }
}

/// 第 seen 秒往后的下一张。前面的还没取到先等；读到了空的，再等一段、从 seen 重新解
fn pull(reel: &mut Reel, scout: &mut Option<Scout>, deck: &Arc<Deck>, seen: f64) -> Option<Frame> {
    let Some(scout) = scout else { return reel.next() };
    loop {
        scout.reach(seen);
        let t = deck.tape();
        if t.over || t.turn.is_some() {
            return None;
        }
        drop(t);
        let whole = scout.line.flow.whole();
        let next = reel.next();
        // 跳着看的，中间没取也能放到头
        if next.is_some() || whole || scout.ended && seen + 0.5 > reel.long {
            return next;
        }
        scout.wide *= 2.0;
        if scout.wide > 8.0 {
            scout.line.flow.wait_whole(&*scout.line.stop);
        }
        scout.reach(seen);
        reel.seek(seen + 0.001).ok()?;
    }
}

/// 不出声，只按时间往前走
fn hush(deck: &Arc<Deck>) -> (Box<dyn std::any::Any>, u32) {
    (Box::new(beat(deck, |_| true)), PIPE)
}

/// 每 20 毫秒要一截；丢掉就停
struct Beat(Arc<std::sync::atomic::AtomicBool>);

impl Beat {
    fn stop(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Drop for Beat {
    fn drop(&mut self) {
        self.stop();
    }
}

fn beat(deck: &Arc<Deck>, mut take: impl FnMut(&[f32]) -> bool + Send + 'static) -> Beat {
    let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (d, gone) = (deck.clone(), over.clone());
    std::thread::spawn(move || {
        let (mut out, mut next) = ([0f32; PIPE as usize / 50 * 2], Instant::now());
        while !gone.load(std::sync::atomic::Ordering::Relaxed) {
            d.fill(&mut out, 2, PIPE);
            if !take(&out) {
                if !gone.load(std::sync::atomic::Ordering::Relaxed) {
                    d.fail("声音设备断了".into());
                }
                return;
            }
            next += Duration::from_millis(20);
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    });
    Beat(over)
}

/// 开喇叭，返回它的采样率；丢掉就关
fn open_speaker(deck: &Arc<Deck>) -> Result<(Box<dyn std::any::Any>, u32), String> {
    // 测试里不出声，也不看环境变量：那是别的测试设给通话的
    if let Some(line) = if cfg!(test) { Some("cat > /dev/null".into()) } else { std::env::var("EDITH_SPEAKER").ok() } {
        return pipe(deck, &["sh".into(), "-c".into(), line]);
    }
    #[cfg(any(target_os = "macos", windows))]
    return device(deck);
    #[cfg(not(any(target_os = "macos", windows)))]
    pipe(deck, &["pacat", "--raw", "--format=s16le", "--channels=2", &format!("--rate={PIPE}"), "--latency-msec=60"].map(String::from))
}

#[cfg(any(target_os = "macos", windows))]
fn device(deck: &Arc<Deck>) -> Result<(Box<dyn std::any::Any>, u32), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let why = |e: cpal::Error| format!("用不了喇叭：{e}");
    let speaker = cpal::default_host().default_output_device().ok_or("没有喇叭")?;
    let want = speaker.default_output_config().map_err(why)?;
    if want.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!("不会用这种声音设备（{:?}）", want.sample_format()));
    }
    let (channels, rate, d, lost) = (want.channels() as usize, want.sample_rate(), deck.clone(), deck.clone());
    let failed = move |e: cpal::Error| {
        if !matches!(e.kind(), cpal::ErrorKind::Xrun) {
            lost.fail(format!("声音设备断了：{e}"));
        }
    };
    let stream = speaker.build_output_stream(want.config(), move |data: &mut [f32], _: &cpal::OutputCallbackInfo| d.fill(data, channels, rate), failed, None).map_err(why)?;
    stream.play().map_err(why)?;
    Ok((Box::new(stream), rate))
}

/// 一条命令当喇叭：往它的标准输入写，按放的快慢写
struct Pipe(std::process::Child, Beat);

impl Drop for Pipe {
    fn drop(&mut self) {
        self.1.stop();
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn pipe(deck: &Arc<Deck>, line: &[String]) -> Result<(Box<dyn std::any::Any>, u32), String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut command = crate::net::command(&line[0]);
    command.args(&line[1..]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = crate::net::spawn(&mut command).map_err(|_| format!("没有 {}：装上 pulseaudio-utils 就能放声音", line[0]))?;
    let mut to = child.stdin.take().unwrap();
    let write = move |out: &[f32]| {
        let bytes: Vec<u8> = out.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
        to.write_all(&bytes).is_ok()
    };
    Ok((Box::new(Pipe(child, beat(deck, write))), PIPE))
}

/// 1:05、1:02:09
fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

impl State {
    /// 在哪段里点的：翻去别处就不放了
    pub fn stage(&self) -> Option<String> {
        if self.at_aide() { Some("@".into()) } else { self.brain.current().map(str::to_string) }
    }

    /// 正在响的是它
    pub fn sounds(&self, full: &str) -> bool {
        self.player.as_ref().is_some_and(|p| p.path == full && p.on())
    }

    /// 点了对话里的一张、文件卡片上的「播放」「打开」：声音、视频就在这里放，别的交给系统；那台机器上的先取回来
    pub fn play(&mut self, path: &str) {
        let path = self.brain.full(path);
        self.window.request_redraw();
        // 设置里看着的没有画面：系统的程序放
        if film(&path) && self.in_sheet() {
            return self.by_system(path);
        }
        if let Some(player) = self.player.as_ref().filter(|p| p.path == path) {
            // 点在进度条上的是跳过去
            match self.bars.iter().find(|b| b.1 == path && inside(b.0, self.mouse.0, self.mouse.1)) {
                _ if !player.begun() => {
                    // 还没放起来：再点一下是不要了（双击的第二下不算）
                    if self.brain.fetch.as_ref().is_none_or(|f| !f.just()) {
                        self.leave_player(true);
                    }
                }
                Some((bar, _)) => player.seek(player.at().1 * ((self.mouse.0 - bar[0]) / bar[2]).clamp(0.0, 1.0) as f64),
                None => player.flip(),
            }
        } else if self.place.as_ref().is_some_and(|p| p.host.is_none()) {
            self.put_on_deck(path.clone(), PathBuf::from(path), None);
        } else {
            self.leave_player(true);
            // 正取着它的（要存的、翻走时还没放起来的）：接上就放
            if self.brain.fetch.as_ref().is_none_or(|f| f.path != path || f.out) {
                self.fetch_there(&path, false);
            }
            self.join(&path);
        }
    }

    /// 正在取的就是它：取到哪放到哪
    fn join(&mut self, path: &str) {
        let Some(fetch) = self.brain.fetch.as_ref().filter(|f| f.path == path && !f.out && media(path).is_some()) else { return };
        let (at, flow) = (fetch.at().to_path_buf(), fetch.flow.clone());
        self.put_on_deck(path.into(), at, Some(flow));
    }

    /// 播放的那盘是它
    pub fn at_it(&self, path: &str) -> bool {
        self.player.as_ref().is_some_and(|p| p.path == path)
    }

    /// 不放了。取来放的跟着不取了：还没放起来、也没停过的照旧取完（交给系统打开），all 是那种也不要了；要存的都接着取
    pub fn leave_player(&mut self, all: bool) {
        let Some(player) = self.player.take() else { return };
        if all || player.begun() || !player.on() {
            self.brain.fetch.take_if(|f| f.path == player.path && !f.keep && !f.out);
        }
    }

    /// 系统的程序放：这里放着的停下；正在取的，取完了交给它
    fn by_system(&mut self, path: String) {
        let here = self.place.as_ref().is_some_and(|p| p.host.is_none()).then(|| PathBuf::from(&path));
        // 还没取完的：取完了再交给它
        if self.brain.fetch.as_ref().is_some_and(|f| f.path == path && !f.out) {
            self.player.take_if(|p| p.path == path);
            self.brain.fetch.iter_mut().for_each(|f| f.out = true);
            return;
        }
        let player = self.player.as_ref().filter(|p| p.path == path);
        if let Some(player) = player.filter(|p| p.on()) {
            player.flip();
        }
        if let Some(file) = player.map(|p| p.file.clone()).or(here) {
            if let Err(why) = opener::open_file(&file) {
                self.say(why);
            }
        } else {
            self.fetch_there(&path, false);
            self.brain.fetch.iter_mut().filter(|f| f.path == path).for_each(|f| f.out = true);
        }
    }

    /// 点了画着的第几个右上角那个
    pub fn elsewhere(&mut self, n: usize) {
        if let Some(path) = self.stages.get(n).cloned() {
            self.window.request_redraw();
            self.by_system(path);
        }
    }

    /// 视频还没放（或者画面没留住）：露出一张
    pub fn poster(&mut self, path: String) {
        if let Some(player) = self.player.as_ref().filter(|p| p.path == path) {
            player.again();
        } else if self.place.as_ref().is_some_and(|p| p.host.is_none()) {
            let file = PathBuf::from(&path);
            self.pictures.poster(path, move || film::poster(&file, SMALL));
        } else {
            self.brain.read_ends(&path);
        }
    }

    /// 文件在这台上了；flow：还在取
    pub fn put_on_deck(&mut self, path: String, file: PathBuf, flow: Option<Arc<Flow>>) {
        self.player = None;
        if media(&path).is_some() {
            let proxy = self.proxy.clone();
            self.player = Some(Player::new(path, self.stage(), file, flow, move || _ = proxy.send_event(crate::UserEvent::Wake)));
        } else if let Err(why) = opener::open_file(&file) {
            self.say(why);
        }
    }

    /// 放着的：画面、进度跟着走；翻走了停下；这里放不了的交给系统
    /// 在一张卡片里放起来的，卡片关了、换了别的看：没处停，跟着停。对话里也露着的不算
    fn left_behind(&self, path: &str) -> bool {
        let Some((card, of)) = &self.heard else { return false };
        let there = match card {
            crate::cards::Card::Tree => self.panel.look == crate::roster::Look::List && self.roster.at.as_ref() == Some(of),
            _ => self.files.file.as_ref().is_some_and(|v| self.brain.full(v.path()) == *of),
        };
        !(there && self.card_on(*card)) && !self.stages.iter().any(|p| p == path)
    }

    pub fn follow_player(&mut self) {
        for (path, size, ends) in std::mem::take(&mut self.brain.ends) {
            let name = path.clone();
            self.pictures.poster(path, move || film::of_ends(&name, size, &ends, SMALL));
        }
        let stage = self.stage();
        let gone = self.player.as_ref().is_some_and(|p| self.left_behind(&p.path));
        let Some(player) = &mut self.player else { return };
        if player.of != stage || gone {
            return self.leave_player(false);
        }
        // 不取了的不放了；断着的时候那边的变了：从头来
        if player.deck.flow().is_some_and(|f| f.gone()) {
            let path = player.path.clone();
            self.player = None;
            self.window.request_redraw();
            return self.join(&path);
        }
        player.deck.settle();
        let (why, frame) = {
            let mut t = player.deck.tape();
            (t.why.take(), t.frame.take())
        };
        if let Some(frame) = frame {
            self.pictures.film(&player.path, frame);
            self.window.request_redraw();
        }
        if let Some(why) = why {
            let file = player.file.clone();
            self.player = None;
            if let Err(e) = opener::open_file(&file) {
                self.say(format!("{why}；{e}"));
            }
            self.window.request_redraw();
        } else if player.on() {
            let now = Instant::now();
            if player.due <= now {
                player.due = now + STEP;
                self.window.request_redraw();
            }
            let due = self.player.as_ref().unwrap().due;
            self.wake_by(due);
        }
    }

    /// 那一张念出来是什么
    pub fn play_label(&self, path: &str) -> String {
        format!("{} {}", self.open_label(path).unwrap_or_default(), leaf(path))
    }

    /// 对话里露着的几张
    pub fn draw_media(&mut self, list: [f32; 4], quads: &mut Vec<Quad>) {
        let clip = [list[0], list[1], list[0] + list[2], list[1] + list[3]];
        for (path, r) in std::mem::take(&mut self.chat.media) {
            self.draw_player(&path, r, clip, quads);
        }
    }

    /// 一张：左边放、停，右边名字，下面进度；视频的画面在上面
    pub fn draw_player(&mut self, path: &str, r: [f32; 4], clip: [f32; 4], quads: &mut Vec<Quad>) {
        let full = self.brain.full(path);
        let label = self.open_label(path).unwrap_or_default();
        let icon = match label.as_str() {
            "暂停" => Icon::Pause,
            "播放" => Icon::Play,
            _ => Icon::Stop,
        };
        quads.push(crate::gfx::ring(r, self.scale(), 10.0, clip));
        let (mx, my) = self.mouse;
        let over = |r: [f32; 4]| inside(r, mx, my) && mx >= clip[0] && mx < clip[2] && my >= clip[1] && my < clip[3];
        let on = over(r);
        let film = film(path);
        if film {
            let screen = [r[0] + PAD, r[1] + PAD, r[2] - PAD * 2.0, r[3] - PAD - HIGH];
            quads.push(Quad::fill(screen, look::FILL1, 6.0, clip));
            if let Look::Ready(w, h) = self.pictures.look(&full, false) {
                let k = (screen[2] / w).min(screen[3] / h);
                let (w, h) = (w * k, h * k);
                self.pictures.push(&full, false, [screen[0] + (screen[2] - w) / 2.0, screen[1] + (screen[3] - h) / 2.0, w, h], clip, 6.0);
            } else {
                self.text.push(Src::Icon(Icon::Play, 28), screen[0] + screen[2] / 2.0 - 14.0, screen[1] + screen[3] / 2.0 - 14.0, clip, look::FAINT);
            }
        }
        let r = [r[0], r[1] + r[3] - HIGH, r[2], HIGH];
        let parts = self.player.as_ref().filter(|p| p.path == full).and_then(|p| p.deck.flow()).map_or(Vec::new(), |f| f.parts());
        if film {
            // 右边一个：换系统的程序放
            let out = [r[0] + r[2] - 34.0, r[1] + 3.0, 24.0, 24.0];
            if over(out) {
                quads.push(Quad::fill(out, look::FILL2, 6.0, clip));
                self.tip = Some((ELSEWHERE.into(), out));
            }
            self.text.push(Src::Icon(Icon::Out, 15), out[0] + 4.5, out[1] + 4.5, clip, look::DIM);
            self.name(&format!("{ELSEWHERE} {}", leaf(path)), out, None);
            self.hit_in(out, clip, Hit::Elsewhere(self.stages.len()));
        }
        self.stages.push(full.clone());
        let key = [r[0] + 10.0, r[1] + 10.0, 32.0, 32.0];
        quads.push(Quad::fill(key, if on { look::FILL3 } else { look::FILL2 }, 16.0, clip));
        self.text.push(Src::Icon(icon, 16), key[0] + 8.0, key[1] + 8.0, clip, look::INK);
        let (x, w) = (r[0] + 54.0, r[2] - 66.0);
        let player = self.player.as_ref().filter(|p| p.path == full);
        let (at, begun) = (player.map(Player::at), player.is_some_and(Player::begun));
        let slow = player.and_then(Player::slow);
        let waits = if slow.is_none() || !begun { "" } else if self.linked() { " · 等着取" } else { " · 断着，连上接着取" };
        self.words(&format!("{}{waits}", leaf(path)), 13.0, false, x, r[1] + 8.0, if film { w - 26.0 } else { w }, clip, look::INK);
        let y = r[1] + 28.0;
        match at.filter(|_| begun) {
            Some((at, long)) if long > 0.0 => {
                let left = self.text_right(&format!("{} / {}", clock(at), clock(long)), r[0] + r[2] - 12.0, y, clip, look::DIM);
                let bar = [x, y + 7.0, left - 12.0 - x, 3.0];
                quads.push(Quad::fill(bar, look::FILL3, 1.5, clip));
                // 边取边放的：取到了哪几段
                for (from, to) in parts {
                    quads.push(Quad::fill([bar[0] + bar[2] * from, bar[1], bar[2] * (to - from), 3.0], look::FAINT, 1.5, clip));
                }
                quads.push(Quad::fill([bar[0], bar[1], bar[2] * (at / long) as f32, 3.0], look::ACCENT, 1.5, clip));
                // 不到一半高：读屏软件点的是正中间，那是放、停
                self.bars.push(([bar[0], y + 1.0, bar[2], HIGH - 29.0], full));
            }
            _ => {
                let what = match (at, icon) {
                    (_, Icon::Stop) => match slow.flatten().filter(|s| *s >= 2.0) {
                        Some(s) => format!("{label}，约 {s:.0} 秒后放"),
                        None => label,
                    },
                    (Some((at, _)), _) => clock(at),
                    _ => media(path).unwrap_or_default().into(),
                };
                self.words(&what, 12.0, false, x, y, w, clip, look::DIM);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一段左右不一样的声音
    #[cfg(unix)]
    fn wav(name: &str, seconds: f64, rate: u32) -> PathBuf {
        let frames = (seconds * rate as f64) as u32;
        let mut out = Vec::new();
        out.extend(b"RIFF");
        out.extend((36 + frames * 4).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend([1, 0, 2, 0]);
        out.extend(rate.to_le_bytes());
        out.extend((rate * 4).to_le_bytes());
        out.extend([4, 0, 16, 0]);
        out.extend(b"data");
        out.extend((frames * 4).to_le_bytes());
        // 左边是第几秒，右边一直是 1/4
        out.extend((0..frames).flat_map(|n| [((n / rate + 1) * 300) as i16, 8192]).flat_map(i16::to_le_bytes));
        let path = std::env::temp_dir().join(format!("edith-player-{}-{name}", crate::proto::new_id()));
        std::fs::write(&path, out).unwrap();
        path
    }

    fn deck() -> Arc<Deck> {
        Arc::new(Deck { tape: Mutex::new(Tape { on: true, ..Tape::default() }), moved: Condvar::new(), wake: Box::new(|| {}), flow: None })
    }

    fn until(what: &str, mut ok: impl FnMut() -> bool) {
        let t = Instant::now();
        while !ok() {
            // 刚开机的 Windows 头一回用它的解码要好几秒
            assert!(t.elapsed() < Duration::from_secs(30), "等不到：{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 喇叭要多少给多少：停着的给静音，放完了停下；单声道的合起来
    #[test]
    fn feeds_the_speaker() {
        let d = deck();
        d.tape().ready.extend([[0.5, 0.1]; 6]);
        let (mut two, mut one, mut four) = ([9.0; 4], [9.0; 1], [9.0; 4]);
        d.fill(&mut two, 2, 10);
        d.fill(&mut one, 1, 10);
        d.fill(&mut four, 4, 10);
        assert_eq!((two, one, four), ([0.5, 0.1, 0.5, 0.1], [0.3], [0.5, 0.1, 0.0, 0.0]));
        assert!((d.tape().at - 0.4).abs() < 1e-9);
        d.tape().on = false;
        d.fill(&mut two, 2, 10);
        assert_eq!((two, d.tape().ready.len()), ([0.0; 4], 2));
        // 还没解到头：给不够的等着，不算放完
        d.tape().on = true;
        let mut many = [9.0; 8];
        d.fill(&mut many, 2, 10);
        let on = |d: &Deck| {
            let t = d.tape();
            (t.on, t.ended)
        };
        assert_eq!((many[3], many[4], on(&d)), (0.1, 0.0, (true, false)));
        d.tape().done = true;
        d.fill(&mut two, 2, 10);
        assert_eq!(on(&d), (false, true));
    }

    #[test]
    fn tells_the_time() {
        assert_eq!([0.0, 5.9, 65.0, 3729.0, -1.0].map(clock), ["0:00", "0:05", "1:05", "1:02:09", "0:00"]);
        assert_eq!(["/a/说.MP3", "b.mp4", "c.pdf", "d.png", "e"].map(media), [Some("声音"), Some("视频"), None, None, None]);
    }

    /// 文件卡片里：视频占满、画面 16 比 9，矮了、窄了都放得下
    #[test]
    fn stands_in_the_card() {
        let of = |path: &str, w: f32, h: f32| within(path, [100.0, 50.0, w, h]);
        let (wide, low, heard) = (of("a.mp4", 1000.0, 900.0), of("a.mp4", 1000.0, 400.0), of("a.mp3", 200.0, 500.0));
        let screen = |c: [f32; 4]| (c[2] - PAD * 2.0, c[3] - PAD - HIGH);
        assert_eq!((wide[0], wide[2]), (112.0, 976.0));
        assert!((screen(wide).0 / screen(wide).1 - 16.0 / 9.0).abs() < 0.01 && (screen(low).0 / screen(low).1 - 16.0 / 9.0).abs() < 0.01, "{wide:?} {low:?}");
        assert!(low[1] + low[3] <= 450.0 && low[2] < 976.0 && (low[0] + low[2] / 2.0 - 600.0).abs() < 0.01, "{low:?}");
        assert_eq!((heard[2], heard[3]), (176.0, HIGH));
        assert_eq!((size("a.mp4"), size("a.mp3").1), ((412.0, PAD + SCREEN + HIGH), HIGH));
    }

    /// 真的放一遍视频：等画面出来才走，画面跟着声音；停着跳也露出那一张；放完再来；没有声音的也走
    #[test]
    fn plays_a_film() {
        for (name, bytes) in [("有声", crate::film::tests::CLIP), ("没声", crate::film::tests::MUTE)] {
            let file = crate::film::tests::clip("放.mp4", bytes);
            if cfg!(target_os = "linux") && Reel::open(&file, MOST).is_err() {
                return eprintln!("没试：没有 ffmpeg");
            }
            let p = Player::new("/那边/放.mp4".into(), None, file.clone(), None, || {});
            let shown = std::cell::RefCell::new(Vec::<(f64, f64, char)>::new());
            let look = || {
                let mut t = p.deck.tape();
                let at = t.at;
                if let Some(f) = t.frame.take() {
                    shown.borrow_mut().push((f.at, at, crate::film::tests::color(&f)));
                }
            };
            until(name, || {
                look();
                !p.on()
            });
            let all = shown.take();
            assert_eq!((all[0].0 < 0.05, all[0].2), (true, '红'), "{name} {all:?}");
            // 打包的机器会一下子卡住大半秒：那一两张晚了不算，得马上赶上来
            let late = all.iter().filter(|f| (f.0 - f.1).abs() >= 0.3).count();
            assert!(all.len() > 10 && late <= 2 && all.windows(2).all(|w| w[0].0 < w[1].0), "{name} {all:?}");
            assert!(all.iter().any(|f| f.2 == '绿') && all.last().unwrap().2 == '蓝', "{name} {all:?}");
            assert!((p.at().0 - 3.0).abs() < 0.15 && (p.at().1 - 3.0).abs() < 0.15, "{name} {:?}", p.at());
            // 停着：跳到中间，露出那一张，不走
            p.seek(1.45);
            until("跳到绿的", || {
                look();
                shown.borrow().last().is_some_and(|f| f.2 == '绿')
            });
            assert!(!p.on() && (p.at().0 - 1.45).abs() < 0.1, "{name} {:?}", p.at());
            // 画面没留住：再要一张还是它
            shown.take();
            p.again();
            until("再给一张", || {
                look();
                shown.borrow().last().is_some_and(|f| f.2 == '绿')
            });
            p.seek(2.9);
            p.flip();
            until("放完", || !p.on());
            p.flip();
            until("从头", || {
                look();
                p.at().0 < 2.5 && shown.borrow().last().is_some_and(|f| f.2 == '红')
            });
            until("声音也从头", || name == "没声" || p.deck.tape().ready.len() > 1000 && p.at().0 < 2.5);
            drop(p);
            let _ = std::fs::remove_file(&file);
        }
        // 只有声音的（m4a）：全解完了往回跳、放完了再来，都还有声
        let file = crate::film::tests::clip("放.m4a", crate::film::tests::CLIP);
        let p = Player::new("/那边/放.m4a".into(), None, file.clone(), None, || {});
        until("全解完", || p.deck.tape().done && p.at().0 > 0.1);
        p.seek(1.0);
        until("往回跳", || p.deck.tape().ready.len() > 1000);
        p.seek(2.8);
        until("放完", || !p.on());
        p.flip();
        until("再来", || p.at().0 > 0.1 && p.at().0 < 2.5 && p.deck.tape().ready.len() > 1000);
        assert!(p.on() && p.deck.tape().why.is_none());
        drop(p);
        let _ = std::fs::remove_file(&file);
        // 里面有声音、这里又解不了的：不闷着放
        let file = crate::film::tests::clip("放.mp4", crate::film::tests::CLIP);
        let d = deck();
        d.tape().over = true;
        assert!(show(&d, &file, true).is_err());
        let _ = std::fs::remove_file(&file);
        // 画面解不了的说放不了
        let file = crate::film::tests::clip("坏.mp4", b"\0\0\0\x18ftypmp42");
        let p = Player::new("/那边/坏.mp4".into(), None, file.clone(), None, || {});
        until("放不了", || p.deck.tape().why.is_some());
        let _ = std::fs::remove_file(&file);
    }

    /// 照取文件的那头一截一截写进来：一秒多少字节，取到 most 就停住。没取到的地方是空的
    fn drip(all: &[u8], name: &str, rate: f64, most: Arc<std::sync::atomic::AtomicU64>) -> (PathBuf, Arc<Flow>) {
        use std::io::{Seek, SeekFrom, Write};
        let (path, flow) = (std::env::temp_dir().join(format!("edith-drip-{}-{name}", crate::proto::new_id())), Arc::new(Flow::default()));
        let (mut file, all, f) = (std::fs::File::create_new(&path).unwrap(), all.to_vec(), flow.clone());
        std::thread::spawn(move || {
            while !f.whole() && !f.gone() {
                if f.got() >= most.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                let (at, len) = f.next(16 << 10);
                let (at, end) = (at as usize, (at + len).min(all.len() as u64) as usize);
                let t = Duration::from_secs_f64((end - at) as f64 / rate);
                std::thread::sleep(t);
                file.seek(SeekFrom::Start(at as u64)).and_then(|_| file.write_all(&all[at..end])).unwrap();
                f.took(end - at, t);
                f.add(at as u64, (end - at) as u64, all.len() as u64);
            }
        });
        (path, flow)
    }

    /// 看画面跟不跟得上声音的，一个一个来：小机器上一起解会晚
    static SCREEN_TURN: Mutex<()> = Mutex::new(());

    /// 边取边放：没取完就放起来；没取到的地方不会放出坏的；跳到还没取的地方先取那里；接不上了停下，来了接着走
    #[test]
    fn plays_what_is_still_coming() {
        let _turn = SCREEN_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let all = crate::film::tests::spread(crate::film::tests::LONG, 60 << 10);
        let whole = crate::film::tests::clip("整.mp4", &all);
        let can = Reel::open(&whole, MOST).is_ok();
        let _ = std::fs::remove_file(&whole);
        if cfg!(target_os = "linux") && !can {
            return eprintln!("没试：没有 ffmpeg");
        }
        let size = all.len() as u64;
        let most = Arc::new(std::sync::atomic::AtomicU64::new(size));
        let (file, flow) = drip(&all, "片.mp4", size as f64 / 8.0, most.clone());
        let p = Player::new("/那边/片.mp4".into(), None, file.clone(), Some(flow.clone()), || {});
        let shown = std::cell::RefCell::new(Vec::<(f64, f64, char)>::new());
        let look = || {
            p.deck.settle();
            let mut t = p.deck.tape();
            let at = t.at;
            if let Some(f) = t.frame.take() {
                shown.borrow_mut().push((f.at, at, crate::film::tests::color(&f)));
            }
        };
        let play = |what: &str, to: f64| {
            let from = shown.borrow().len();
            until(what, || {
                look();
                p.at().0 > to
            });
            let shown = shown.borrow();
            let new = &shown[from..];
            let bad: Vec<_> = new.iter().filter(|f| f.2 != ['红', '绿', '蓝'][(f.0 + 0.01) as usize % 3] || (f.0 - f.1).abs() > 0.3).collect();
            // 一秒 15 张，刚跳过来的头一张之后一张不少（机器卡住会跳几张）
            assert!(bad.len() <= 2 && new.len() > 2, "{what} {} 张 {bad:?}", new.len());
        };
        assert!(!p.begun());
        play("放起来", 0.6);
        assert!(p.begun() && !flow.whole(), "没取完就放起来了：{} / {size}", flow.got());
        // 线断在半路：放到没有的地方停下，不算放完
        most.store(0, Relaxed);
        until("等着", || {
            look();
            p.slow().is_some()
        });
        let at = p.at().0;
        std::thread::sleep(Duration::from_millis(300));
        look();
        assert!(p.on() && !flow.whole() && (p.at().0 - at).abs() < 0.05 && at < 58.0, "{at} {:?}", p.at());
        // 还断着，跳回有的地方：不等老地方了
        p.seek(0.2);
        play("跳回去", 0.8);
        // 接上了接着走
        let more = |secs: u64| most.store(flow.got() + size * secs / 60, Relaxed);
        p.seek(at);
        more(8);
        play("接着走", at + 1.0);
        // 往后跳：那里还没取，先取那里；中间的一直不来也放得到头
        p.seek(48.0);
        assert!({
            let t = p.deck.tape();
            t.short && t.waits
        });
        std::thread::sleep(Duration::from_millis(300));
        more(26);
        play("跳过去", 48.6);
        p.seek(58.5);
        shown.take();
        until("放完", || {
            look();
            !p.on()
        });
        std::thread::sleep(Duration::from_millis(100));
        look();
        // 中间没取也算到头，不在最后一张上打转
        assert!(shown.borrow().windows(2).all(|w| w[0].0 < w[1].0), "{:?}", shown.borrow());
        assert!((p.at().0 - 60.0).abs() < 0.2 && !flow.whole(), "{:?} {} / {size}", p.at(), flow.got());
        // 再来一遍：到头不算读到了空的，还是有这几秒就走
        p.flip();
        play("从头", 0.6);
        assert!(!flow.whole());
        drop(p);
        let _ = std::fs::remove_file(&file);
        // 系统往前读得比想的多、读到了空的：不当成放完了，来了从那里接着解
        let most = Arc::new(std::sync::atomic::AtomicU64::new(size / 6));
        let (file, flow) = drip(&all, "多读.mp4", size as f64, most.clone());
        let tape = Tape { on: true, long: 60.0, ..Tape::default() };
        let deck = Arc::new(Deck { tape: Mutex::new(tape), moved: Condvar::new(), wake: Box::new(|| {}), flow: Some(flow.clone()) });
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(900));
            most.store(size, Relaxed);
        });
        let mut scout = Scout::open(&deck, &file);
        scout.as_mut().unwrap().at = f64::INFINITY;
        let (mut reel, mut seen) = (Reel::open(&file, MOST).unwrap(), 0.0);
        while let Some(f) = pull(&mut reel, &mut scout, &deck, seen) {
            seen = f.at;
        }
        assert!(seen > 59.0, "{seen}");
        late.join().unwrap();
        drop(reel);
        let _ = std::fs::remove_file(&file);
        // 放不了的：整个取完了才说，交给系统的得是完整的；不取了的不说
        for stops in [false, true] {
            let most = Arc::new(std::sync::atomic::AtomicU64::new(30 << 10));
            let (file, flow) = drip(&[b"\0\0\0\x18ftypmp42".to_vec(), vec![7; 100 << 10]].concat(), "坏.mp4", 1e7, most.clone());
            let p = Player::new("/那边/坏.mp4".into(), None, file.clone(), Some(flow.clone()), || {});
            until("取了一些", || flow.got() >= 30 << 10);
            std::thread::sleep(Duration::from_millis(200));
            assert!(p.deck.tape().why.is_none() && !p.begun() && p.slow().is_some());
            if stops {
                flow.cut();
                std::thread::sleep(Duration::from_millis(200));
                assert!(p.deck.tape().why.is_none());
            } else {
                most.store(u64::MAX, Relaxed);
                until("放不了", || p.deck.tape().why.is_some());
                assert!(flow.whole());
            }
            drop(p);
            let _ = std::fs::remove_file(&file);
        }
    }

    /// 往后跳：从那以前最近的关键画面取起，隔得近的不多取，隔得远的不少取
    #[test]
    fn leaps_to_the_whole_picture() {
        let _turn = SCREEN_TURN.lock().unwrap_or_else(|e| e.into_inner());
        use crate::film::tests::{LONG, RARE, clip, color, spread};
        let whole = clip("整.mp4", LONG);
        let can = Reel::open(&whole, MOST).is_ok();
        let _ = std::fs::remove_file(&whole);
        if cfg!(target_os = "linux") && !can {
            return eprintln!("没试：没有 ffmpeg");
        }
        // 跳到哪；从哪取起（34 秒的那张要从第 10 秒解起，前 20 秒已经有了）
        for (from, to, key) in [(LONG, 48.6, 47.0), (RARE, 34.4, 0.0), (RARE, 58.4, 50.0), (RARE, 49.4, 35.0)] {
            let all = spread(from, 30 << 10);
            let size = all.len() as u64;
            let most = Arc::new(std::sync::atomic::AtomicU64::new(size / 3));
            let (file, flow) = drip(&all, "跳.mp4", size as f64 / 6.0, most.clone());
            let p = Player::new("/那边/跳.mp4".into(), None, file.clone(), Some(flow.clone()), || {});
            let shown = std::cell::RefCell::new(Vec::<(f64, char)>::new());
            let look = || {
                p.deck.settle();
                shown.borrow_mut().extend(p.deck.tape().frame.take().map(|f| (f.at, color(&f))));
            };
            until("放起来", || {
                look();
                p.at().0 > 0.2 && flow.got() >= size / 3
            });
            p.seek(to);
            shown.take();
            let began = Instant::now();
            most.store(u64::MAX, Relaxed);
            until("跳过去", || {
                look();
                p.at().0 > to + 0.5
            });
            let shown = shown.take();
            assert!(shown.len() > 2 && shown.iter().all(|f| f.0 > to - 0.3 && f.1 == ['红', '绿', '蓝'][(f.0 + 0.01) as usize % 3]), "{to} {shown:?}");
            // 垫的那些没用的隔着没取，不算；中间空了一秒以上的才是跳过去的
            let parts: Vec<_> = flow.parts().into_iter().map(|(a, b)| (a as f64 * 60.0, b as f64 * 60.0)).collect();
            let start = parts.windows(2).find(|w| w[1].0 - w[0].1 > 1.0 && w[1].0 <= to).map_or(0.0, |w| w[1].0);
            eprintln!("{to}：从 {start:.1} 取起，{:.1} 秒后接着放", began.elapsed().as_secs_f64());
            assert!(start <= key && start > key - 3.0, "{to} {start}");
            drop(p);
            let _ = std::fs::remove_file(&file);
        }
    }

    /// 探路的跳过去：头一口就取在关键画面那里；看不出关键画面在哪的照旧多往回取
    #[test]
    fn scouts_from_the_whole_picture() {
        use crate::film::tests::{RARE, RARE_MKV, spread};
        use std::io::{Seek, SeekFrom, Write};
        // 垫大了才会隔着跳，不垫的它一路读过去。另一个把「哪几张是整张的」清空
        let film = spread(RARE, 20 << 10);
        let mut blind = film.clone();
        let at = blind.windows(4).position(|w| w == b"stss").unwrap();
        blind[at + 4..at + 12].fill(0);
        // 头上剪掉了 5 秒的：文件里的钟比放出来的快
        let mut cut = film.clone();
        let (elst, mdhd) = (cut.windows(4).position(|w| w == b"elst").unwrap(), cut.windows(4).position(|w| w == b"mdhd").unwrap());
        let scale = u32::from_be_bytes(cut[mdhd + 16..mdhd + 20].try_into().unwrap());
        cut[elst + 16..elst + 20].copy_from_slice(&(scale * 5).to_be_bytes());
        // 从整个文件的几成取起
        for (name, all, to, want) in [("片.mp4", &film[..], 58.4, 50.0 / 60.0), ("片.mkv", RARE_MKV, 58.4, 0.806), ("片.mkv", RARE_MKV, 49.4, 0.571), ("片.mp4", &blind, 58.4, 46.4 / 60.0), ("片.mp4", &cut, 38.0, 35.0 / 60.0)] {
            let (path, flow) = (std::env::temp_dir().join(format!("edith-scout-{}-{name}", crate::proto::new_id())), Arc::new(Flow::default()));
            let mut file = std::fs::File::create_new(&path).unwrap();
            let asked = Arc::new(Mutex::new(Vec::new()));
            let (f, a, all) = (flow.clone(), asked.clone(), all.to_vec());
            // 有人等着才取，记下从哪取的
            let feed = std::thread::spawn(move || {
                while !f.gone() {
                    if f.got() > 0 && !f.wanted() {
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    let (at, len) = f.next(2 << 10);
                    let end = (at + len).min(all.len() as u64);
                    a.lock().unwrap().push(at as f64 / all.len() as f64);
                    file.seek(SeekFrom::Start(at)).and_then(|_| file.write_all(&all[at as usize..end as usize])).unwrap();
                    f.add(at, end - at, all.len() as u64);
                }
            });
            let deck = Arc::new(Deck { tape: Mutex::new(Tape::default()), moved: Condvar::new(), wake: Box::new(|| {}), flow: Some(flow.clone()) });
            let mut scout = Scout::open(&deck, &path).unwrap();
            asked.lock().unwrap().clear();
            scout.seek(to);
            scout.format.next_packet().unwrap();
            let first = asked.lock().unwrap()[0];
            assert!((first - want).abs() < 0.01, "{name} {to}：{first}，该是 {want}");
            // 走到系统会往前读到的地方为止
            let till = if to == 38.0 { to + 5.0 } else { to } + MARGIN;
            scout.reach(to);
            assert!(scout.at >= till.min(59.0), "{name} {to}：{}", scout.at);
            flow.cut();
            feed.join().unwrap();
            drop(scout);
            let _ = std::fs::remove_file(&path);
        }
    }

    /// 来得比放得慢：手头有也先攒着，攒到接得上了才走
    #[test]
    fn saves_up_on_a_slow_line() {
        let flow = Arc::new(Flow::default());
        flow.add(0, 100, 1000);
        flow.took(5, Duration::from_secs(1));
        let tape = Tape { on: true, short: true, long: 100.0, ready: [[0.0; 2]; 9].into(), ..Tape::default() };
        let d = Deck { tape: Mutex::new(tape), moved: Condvar::new(), wake: Box::new(|| {}), flow: Some(flow.clone()) };
        d.settle();
        assert!(d.tape().short && !d.tape().begun);
        flow.add(100, 500, 1000);
        d.settle();
        assert!(!d.tape().short && d.tape().begun);
    }

    /// 真的放一遍：边解边放、跳、停、放完再来；不是声音的说放不了
    #[test]
    #[cfg(unix)]
    fn plays_a_file() {
        let file = wav("长.wav", 90.0, 8000);
        let new = |file: &Path| Player::new("/那边/长.wav".into(), None, file.into(), None, || {});
        let p = new(&file);
        until("放起来", || p.at().0 > 0.1);
        assert!((p.at().1 - 90.0).abs() < 0.01 && p.on(), "{:?}", p.at());
        // 不全装进内存
        assert!(p.deck.tape().ready.len() < (AHEAD + 1) * PIPE as usize);
        p.flip();
        let stopped = p.at().0;
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!((p.at().0, p.on()), (stopped, false));
        // 跳到第 60 秒中间：左边是 61，右边不变
        p.seek(60.5);
        until("跳过去", || p.deck.tape().ready.len() > 100);
        let [left, right] = p.deck.tape().ready[50];
        assert!((left * 32768.0 / 300.0 - 61.0).abs() < 0.6 && (right - 0.25).abs() < 0.01, "{left} {right}");
        assert!((p.at().0 - 60.5).abs() < 0.3, "{:?}", p.at());
        // 放到头停下，再点从头
        p.seek(89.8);
        p.flip();
        until("放完", || !p.on());
        assert!((p.at().0 - 90.0).abs() < 0.1, "{:?}", p.at());
        p.flip();
        until("从头", || p.on() && p.at().0 > 0.05 && p.at().0 < 5.0);
        let deck = p.deck.clone();
        drop(p);
        assert!(deck.tape().over, "丢掉就不放了");
        // 还在取的：来了一截就放，跳到没取到的先取那里；来得比放得慢的先攒着
        let (all, most) = (std::fs::read(&file).unwrap(), Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX)));
        let (half, flow) = drip(&all, "长.wav", all.len() as f64 / 4.0, most.clone());
        let p = Player::new("/那边/长.wav".into(), None, half.clone(), Some(flow.clone()), || {});
        let go = |what: &str, to: f64| {
            until(what, || {
                p.deck.settle();
                p.at().0 > to
            })
        };
        go("放起来", 0.2);
        p.seek(70.5);
        go("跳过去", 70.7);
        let [left, _] = p.deck.tape().ready[0];
        assert!((left * 32768.0 / 300.0 - 71.0).abs() < 1.1 && !flow.whole(), "{left} {}", flow.got());
        most.store(0, Relaxed);
        until("等着", || p.slow().is_some());
        assert!(p.on() && p.at().0 < 89.0 && !flow.whole(), "{:?}", p.at());
        // 来得太慢：先攒着，说得出还要等多久
        (0..40).for_each(|_| flow.took(1000, Duration::from_secs(1)));
        let at = p.at().0;
        p.deck.settle();
        assert!(p.slow().flatten().is_some_and(|s| s > 10.0), "{:?}", p.slow());
        most.store(u64::MAX, Relaxed);
        go("接着走", at + 0.2);
        drop(p);
        let _ = std::fs::remove_file(&half);
        std::fs::write(&file, "不是声音").unwrap();
        let p = new(&file);
        until("放不了", || p.deck.tape().why.is_some());
        assert!(!p.on());
        drop(p);
        // 认得出是声音、里面一点也没有
        std::fs::rename(wav("空.wav", 0.0, 8000), &file).unwrap();
        let p = new(&file);
        until("没有声音的说一声", || p.deck.tape().why.is_some());
        let _ = std::fs::remove_file(&file);
    }
}
