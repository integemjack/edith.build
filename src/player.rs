//! 对话里的声音和视频：读到的、写出来的、合成的，接在那一步下面，能直接放。
//! 声音 symphonia 解，喇叭 macOS、Windows 用 cpal，Linux 用 pacat（同 voice.rs）。边解边放，长的不全装进内存。
//! 视频的画面系统解（film.rs），跟着声音走；没有声音的、这台没有喇叭的自己走表。
//! 这里解不了的交给系统的程序（opener.rs）。那台机器上的先取回来。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::film::{self, Frame, Reel};
use crate::gfx::Quad;
use crate::icon::Icon;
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
    /// 放不了，为什么
    why: Option<String>,
}

struct Deck {
    tape: Mutex<Tape>,
    moved: Condvar,
    wake: Box<dyn Fn() + Send + Sync>,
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
        if !t.on || t.waits {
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
        if ran_out && t.at >= t.reach {
            (t.on, t.ended) = (false, true);
            (self.wake)();
        }
        self.moved.notify_all();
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
    pub fn new(path: String, of: Option<String>, file: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Player {
        let film = film(&path);
        let tape = Tape { on: true, waits: film, reach: if film { f64::INFINITY } else { 0.0 }, ..Tape::default() };
        let deck = Arc::new(Deck { tape: Mutex::new(tape), moved: Condvar::new(), wake: Box::new(wake) });
        let (d, f) = (deck.clone(), file.clone());
        std::thread::Builder::new()
            .name("player".into())
            .spawn(move || {
                if let Err(why) = roll(&d, &f, film) {
                    d.fail(why);
                }
            })
            .expect("起不了线程");
        Player { path, of, file, deck, due: Instant::now() }
    }

    pub fn on(&self) -> bool {
        self.deck.tape().on
    }

    /// 放到第几秒、一共几秒
    pub fn at(&self) -> (f64, f64) {
        let t = self.deck.tape();
        (if t.long > 0.0 { t.at.min(t.long) } else { t.at }, t.long)
    }

    /// 停着的接着放，放着的停；放完了的从头
    pub fn flip(&self) {
        let mut t = self.deck.tape();
        t.on = !t.on;
        if t.on && t.ended {
            t.to(0.0);
        }
        drop(t);
        self.deck.moved.notify_all();
    }

    /// 跳到第几秒
    pub fn seek(&self, at: f64) {
        self.deck.tape().to(at);
        self.deck.moved.notify_all();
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
}

impl Sound {
    /// 里面一条声音也没有是 None
    fn open(file: &Path) -> Result<Option<Sound>, String> {
        use symphonia::core::errors::Error;
        use symphonia::core::formats::{TrackType, probe::Hint};
        use symphonia::core::io::MediaSourceStream;
        let bad = |e: Error| format!("放不了：{e}");
        let open = std::fs::File::open(file).map_err(|e| format!("打不开：{e}"))?;
        let mut hint = Hint::new();
        hint.with_extension(&file.extension().unwrap_or_default().to_string_lossy().to_lowercase());
        let source = MediaSourceStream::new(Box::new(open), Default::default());
        let format = symphonia::default::get_probe().probe(&hint, source, Default::default(), Default::default()).map_err(bad)?;
        let Some(track) = format.default_track(TrackType::Audio) else { return Ok(None) };
        let (id, base) = (track.id, track.time_base);
        let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("这种声音解不了")?;
        let decoder = symphonia::default::get_codecs().make_audio_decoder(params, &Default::default()).map_err(bad)?;
        let mut sound = Sound { id, base, long: 0.0, decoder, format };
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
    let mut sound = Sound::open(file)?;
    if film {
        let (d, f, silent) = (deck.clone(), file.to_path_buf(), sound.is_none());
        let show = move || {
            if let Err(why) = show(&d, &f, silent) {
                d.fail(why);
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
    let mut reel = Reel::open(file, MOST)?;
    if silent && reel.sound {
        return Err("里面的声音这里放不了".into());
    }
    if reel.long > 0.0 {
        let mut t = deck.tape();
        (t.reach, t.long) = (reel.long, t.long.max(reel.long));
    }
    let (mut next, mut now, mut last) = (reel.next(), true, Instant::now());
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
            reel.seek(at)?;
            (next, now) = (reel.next(), true);
            continue;
        }
        let due = next.as_ref().map(|f| f.at - t.at);
        match due {
            Some(wait) if now || wait <= 0.0 => {
                let frame = next.take();
                drop(t);
                next = reel.next();
                let mut t = deck.tape();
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
                Some((bar, _)) => player.seek(player.at().1 * ((self.mouse.0 - bar[0]) / bar[2]).clamp(0.0, 1.0) as f64),
                None => player.flip(),
            }
        } else if self.place.as_ref().is_some_and(|p| p.host.is_none()) {
            self.put_on_deck(path.clone(), PathBuf::from(path));
        } else {
            self.player = None;
            self.fetch_there(&path, false);
            self.playing = self.brain.fetch.as_ref().filter(|f| f.path == path).map(|_| (path, self.stage()));
        }
    }

    /// 系统的程序放：这里放着的停下；正在取的，取完了交给它
    fn by_system(&mut self, path: String) {
        let here = self.place.as_ref().is_some_and(|p| p.host.is_none()).then(|| PathBuf::from(&path));
        let player = self.player.as_ref().filter(|p| p.path == path);
        if let Some(player) = player.filter(|p| p.on()) {
            player.flip();
        }
        if let Some(file) = player.map(|p| p.file.clone()).or(here) {
            if let Err(why) = opener::open_file(&file) {
                self.say(why);
            }
        } else if self.playing.take().is_none_or(|p| p.0 != path) {
            self.fetch_there(&path, false);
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

    /// 文件在这台上了
    pub fn put_on_deck(&mut self, path: String, file: PathBuf) {
        self.player = None;
        if media(&path).is_some() {
            let proxy = self.proxy.clone();
            self.player = Some(Player::new(path, self.stage(), file, move || _ = proxy.send_event(crate::UserEvent::Wake)));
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
            self.player = None;
            return;
        }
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
        self.words(leaf(path), 13.0, false, x, r[1] + 8.0, if film { w - 26.0 } else { w }, clip, look::INK);
        let y = r[1] + 28.0;
        let at = self.player.as_ref().filter(|p| p.path == full).map(Player::at);
        match at {
            Some((at, long)) if long > 0.0 => {
                let left = self.text_right(&format!("{} / {}", clock(at), clock(long)), r[0] + r[2] - 12.0, y, clip, look::DIM);
                let bar = [x, y + 7.0, left - 12.0 - x, 3.0];
                quads.push(Quad::fill(bar, look::FILL3, 1.5, clip));
                quads.push(Quad::fill([bar[0], bar[1], bar[2] * (at / long) as f32, 3.0], look::ACCENT, 1.5, clip));
                // 不到一半高：读屏软件点的是正中间，那是放、停
                self.bars.push(([bar[0], y + 1.0, bar[2], HIGH - 29.0], full));
            }
            _ => {
                let what = match (at, icon) {
                    (Some((at, _)), _) => clock(at),
                    (None, Icon::Stop) => label,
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
        Arc::new(Deck { tape: Mutex::new(Tape { on: true, ..Tape::default() }), moved: Condvar::new(), wake: Box::new(|| {}) })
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
            let p = Player::new("/那边/放.mp4".into(), None, file.clone(), || {});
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
            drop(p);
            let _ = std::fs::remove_file(&file);
        }
        // 里面有声音、这里又解不了的：不闷着放
        let file = crate::film::tests::clip("放.mp4", crate::film::tests::CLIP);
        let d = deck();
        d.tape().over = true;
        assert!(show(&d, &file, true).is_err());
        let _ = std::fs::remove_file(&file);
        // 画面解不了的说放不了
        let file = crate::film::tests::clip("坏.mp4", b"\0\0\0\x18ftypmp42");
        let p = Player::new("/那边/坏.mp4".into(), None, file.clone(), || {});
        until("放不了", || p.deck.tape().why.is_some());
        let _ = std::fs::remove_file(&file);
    }

    /// 真的放一遍：边解边放、跳、停、放完再来；不是声音的说放不了
    #[test]
    #[cfg(unix)]
    fn plays_a_file() {
        let file = wav("长.wav", 90.0, 8000);
        let new = |file: &Path| Player::new("/那边/长.wav".into(), None, file.into(), || {});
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
