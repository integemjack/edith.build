//! 麦克风和喇叭：和助手说话时用（aide.rs）。听写、念话都在那台机器上做，这里只送出去、放出来，都是 16 位单声道。
//! macOS、Windows 用 cpal；Linux 用系统带的 parec / pacat（PipeWire、PulseAudio 都有），编译不用装 ALSA 的头文件。
//! 一边放一边听要消回声（echo.rs）；消不了的，喇叭在响时麦克风收到的不送，要打断它点「停」。
//! 测试用 EDITH_MIC、EDITH_SPEAKER 指两条命令代替：前一条的标准输出当麦克风，后一条的标准输入当喇叭，当它没有回声。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::echo;

/// 送出去、要回来的采样率
pub const HEARD: u32 = 16000;
pub const SAID: u32 = 24000;
/// 喇叭停了多久才又开始听：房间里的尾音
const TAIL: Duration = Duration::from_millis(250);
/// 消回声的那套这么久没声音就是坏了
const DEAD: Duration = Duration::from_millis(1500);
/// 没放的不到这么多就说一声（8 秒）
const LOW: usize = SAID as usize * 8;
/// 换成新的：最多再念这么久（0.7 秒），等一个这么长（40 毫秒）、这么轻的停顿；等不到就这么快收住（10 毫秒）
const NEAR: usize = SAID as usize * 7 / 10;
const GAP: usize = SAID as usize / 25;
const HUSH: u16 = 400;
const FADE: usize = SAID as usize / 100;

#[derive(Default)]
pub struct Shared {
    /// 麦克风收到、还没送的
    heard: Mutex<Vec<i16>>,
    queue: Mutex<Queue>,
    /// 喇叭里放的不进麦克风：放着也听得见你
    clean: AtomicBool,
    /// 正在响
    sounding: AtomicBool,
    /// 你正在说：还没响的先不响，正在响的照放
    waiting: AtomicBool,
    /// 又给了、还没说过快放完了
    fed: AtomicBool,
    over: AtomicBool,
    failed: Mutex<String>,
}

/// 还没放的
#[derive(Default)]
struct Queue {
    now: VecDeque<i16>,
    /// 换成这些：有声音了、你也说完了就换
    next: Option<Vec<i16>>,
}

impl Queue {
    fn long(&self) -> usize {
        self.now.len() + self.next.as_ref().map_or(0, Vec::len)
    }

    /// 接上新的。旧的念到最近一个停顿为止，不把一个字切成两半
    fn turn(&mut self) {
        let next = self.next.take().unwrap_or_default();
        self.now.truncate(NEAR + GAP);
        let head = self.now.make_contiguous();
        let gap = head.windows(GAP).step_by(GAP / 4).position(|w| w.iter().all(|v| v.unsigned_abs() < HUSH)).map(|i| i * (GAP / 4));
        let end = gap.unwrap_or(FADE.min(head.len()));
        if gap.is_none() {
            // 没有停顿：很快地收住，不然「咔」一声
            head[..end].iter_mut().enumerate().for_each(|(i, v)| *v = (*v as i32 * (end - i) as i32 / end as i32) as i16);
        }
        self.now.truncate(end);
        self.now.extend(next);
    }
}

impl Shared {
    fn still(&self) -> bool {
        self.waiting.load(Relaxed) && !self.sounding.load(Relaxed)
    }

    /// 有东西正放着（等着换的，你说着就还不算）
    fn sounds(&self) -> bool {
        let queue = self.queue.lock().unwrap();
        !self.still() && if self.waiting.load(Relaxed) { !queue.now.is_empty() } else { queue.long() > 0 }
    }

    fn take(&self, out: &mut [i16]) {
        let mut queue = self.queue.lock().unwrap();
        if !self.waiting.load(Relaxed) && queue.next.as_ref().is_some_and(|next| !next.is_empty()) {
            queue.turn();
        }
        let still = self.still();
        for s in out {
            *s = if still { 0 } else { queue.now.pop_front().unwrap_or(0) };
        }
    }

    pub fn hear(&self, pcm: &[i16]) {
        self.heard.lock().unwrap().extend(pcm);
    }
}

pub struct Talk {
    shared: Arc<Shared>,
}

/// 从那个线程交出来的
pub enum Told<'a> {
    Heard(&'a [i16]),
    /// 喇叭开始响 / 放完了
    Playing(bool),
    /// 快放完了：要接着放的该给了
    Low,
    /// 设备没了、用不了
    Failed(String),
}

impl Talk {
    /// 开始；tell 在后台线程里调。只听写的不要喇叭，只放一段的不碰麦克风（免得系统来问给不给用）。
    /// both：喇叭响着也听（要消回声）
    pub fn start(mic: bool, speaker: bool, both: bool, tell: impl Fn(Told) + Send + 'static) -> Talk {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        std::thread::Builder::new()
            .name("voice".into())
            .spawn(move || {
                // 设备的句柄不能换线程：开、关都在这里
                let mut device = match open(&s, mic, speaker, both) {
                    Ok(device) => device,
                    Err(e) => return tell(Told::Failed(e)),
                };
                let fake = std::env::var_os("EDITH_MIC").is_some();
                let (mut last, mut alive, mut works) = (None::<Instant>, Instant::now(), false);
                while !s.over.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                    let heard = std::mem::take(&mut *s.heard.lock().unwrap());
                    let clean = s.clean.load(Relaxed);
                    let failed = std::mem::take(&mut *s.failed.lock().unwrap());
                    if clean && !fake {
                        works |= heard.iter().any(|v| *v != 0);
                        if works && !heard.is_empty() || !echo::ready() {
                            alive = Instant::now();
                        }
                        // 有的设备上它一声不响：换成不消的。用着用着没了的（换了耳机）：重开
                        if alive.elapsed() > DEAD || !failed.is_empty() {
                            drop(device);
                            device = match if works { open(&s, mic, speaker, both) } else { plain(&s, mic, speaker) } {
                                Ok(device) => device,
                                Err(e) => return tell(Told::Failed(e)),
                            };
                            (alive, works) = (Instant::now(), false);
                        }
                    } else if !failed.is_empty() {
                        return tell(Told::Failed(failed));
                    }
                    let sounding = s.sounds();
                    if s.queue.lock().unwrap().long() < LOW && s.fed.swap(false, Relaxed) {
                        tell(Told::Low);
                    }
                    if sounding && last.is_none() {
                        tell(Told::Playing(true));
                    }
                    if sounding {
                        last = Some(Instant::now());
                    } else if last.is_some_and(|t| t.elapsed() > TAIL) {
                        last = None;
                        tell(Told::Playing(false));
                    }
                    s.sounding.store(last.is_some(), Relaxed);
                    if (clean || last.is_none()) && !heard.is_empty() {
                        tell(Told::Heard(&heard));
                    }
                }
            })
            .expect("起不了线程");
        Talk { shared }
    }

    pub fn play(&self, pcm: &[u8]) {
        let pcm = pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b));
        let mut queue = self.shared.queue.lock().unwrap();
        match &mut queue.next {
            Some(next) => next.extend(pcm),
            None => queue.now.extend(pcm),
        }
        self.shared.fed.store(true, Relaxed);
    }

    /// 后面给的是新的：来了就换过去，之前的接着放到那时候
    pub fn turn(&self) {
        self.shared.queue.lock().unwrap().next = Some(Vec::new());
    }

    pub fn clear(&self) {
        *self.shared.queue.lock().unwrap() = Queue::default();
    }

    /// 响着也听得见你
    pub fn clean(&self) -> bool {
        self.shared.clean.load(Relaxed)
    }

    pub fn wait(&self, on: bool) {
        self.shared.waiting.store(on, Relaxed);
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        self.shared.over.store(true, Relaxed);
    }
}

fn open(shared: &Arc<Shared>, mic: bool, speaker: bool, both: bool) -> Result<Box<dyn std::any::Any>, String> {
    let (ear, mouth) = (std::env::var("EDITH_MIC"), std::env::var("EDITH_SPEAKER"));
    if if mic { ear.is_ok() } else { mouth.is_ok() } {
        let shell = |line: &str| vec!["sh".to_string(), "-c".into(), line.into()];
        let mouth = mouth.unwrap_or("cat > /dev/null".into());
        shared.clean.store(both, Relaxed);
        return pipes(shared, ear.ok().filter(|_| mic).map(|ear| shell(&ear)).as_deref(), speaker.then(|| shell(&mouth)).as_deref());
    }
    if both {
        match echo::open(shared) {
            Ok(device) => {
                shared.clean.store(true, Relaxed);
                return Ok(device);
            }
            Err(e) if std::env::var_os("EDITH_TRACE").is_some() => eprintln!("消不了回声：{e}"),
            Err(_) => {}
        }
    }
    plain(shared, mic, speaker)
}

fn plain(shared: &Arc<Shared>, mic: bool, speaker: bool) -> Result<Box<dyn std::any::Any>, String> {
    shared.clean.store(false, Relaxed);
    devices(shared, mic, speaker)
}

/// 两个子程序当设备，都是原始的 16 位单声道；关掉了没有
struct Pipes(Vec<std::process::Child>, Arc<AtomicBool>);

impl Drop for Pipes {
    fn drop(&mut self) {
        self.1.store(true, Relaxed);
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn pipes(shared: &Arc<Shared>, mic: Option<&[String]>, speaker: Option<&[String]>) -> Result<Box<dyn std::any::Any>, String> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    let run = |line: &[String]| {
        let mut c = crate::net::command(&line[0]);
        c.args(&line[1..]).stderr(Stdio::null());
        c
    };
    let lost = |line: &[String]| format!("没有 {}：装上 pulseaudio-utils 就能用语音", line[0]);
    let gone = Arc::new(AtomicBool::new(false));
    let mut all = Pipes(Vec::new(), gone.clone());
    let from = mic.map(|mic| crate::net::spawn(run(mic).stdout(Stdio::piped())).map_err(|_| lost(mic))).transpose()?.map(|mut ear| {
        let from = ear.stdout.take().unwrap();
        all.0.push(ear);
        from
    });
    let mouth = speaker.map(|speaker| crate::net::spawn(run(speaker).stdin(Stdio::piped()).stdout(Stdio::null())).map_err(|_| lost(speaker))).transpose()?;
    let to = mouth.map(|mut mouth| {
        let to = mouth.stdin.take().unwrap();
        all.0.push(mouth);
        to
    });
    let (s, over) = (shared.clone(), gone.clone());
    std::thread::spawn(move || {
        let Some(mut from) = from else { return };
        let mut bytes = [0u8; HEARD as usize / 25]; // 20 毫秒
        // 关了就不再读：结束的可能只是外面那层 sh，里面的还在往这边写
        while !over.load(Relaxed) && from.read_exact(&mut bytes).is_ok() {
            s.hear(&bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect::<Vec<_>>());
        }
        if !over.load(Relaxed) {
            *s.failed.lock().unwrap() = "麦克风断了".into();
        }
    });
    let Some(mut to) = to else { return Ok(Box::new(all)) };
    let s = shared.clone();
    std::thread::spawn(move || {
        let mut out = [0i16; SAID as usize / 50];
        let mut next = Instant::now();
        while !gone.load(Relaxed) {
            s.take(&mut out);
            let bytes: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
            if to.write_all(&bytes).and_then(|_| to.flush()).is_err() {
                return;
            }
            next += Duration::from_millis(20);
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    });
    Ok(Box::new(all))
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn line(program: &str, rate: u32) -> Vec<String> {
    [program, "--raw", "--format=s16le", "--channels=1", &format!("--rate={rate}"), "--latency-msec=40"].map(String::from).to_vec()
}

#[cfg(not(any(target_os = "macos", windows)))]
fn devices(shared: &Arc<Shared>, mic: bool, speaker: bool) -> Result<Box<dyn std::any::Any>, String> {
    pipes(shared, mic.then(|| line("parec", HEARD)).as_deref(), speaker.then(|| line("pacat", SAID)).as_deref())
}

#[cfg(any(target_os = "macos", windows))]
pub fn devices(shared: &Arc<Shared>, mic: bool, speaker: bool) -> Result<Box<dyn std::any::Any>, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let why = |e: cpal::Error| format!("用不了麦克风或喇叭：{e}");
    // 系统的混音都是浮点数；声道、采样率用设备自己的，这里换
    let known = |c: &cpal::SupportedStreamConfig| match c.sample_format() {
        cpal::SampleFormat::F32 => Ok(()),
        other => Err(format!("不会用这种声音设备（{other:?}）")),
    };
    let failed = |s: &Arc<Shared>| {
        let s = s.clone();
        move |e: cpal::Error| {
            // 漏了几毫秒的不算坏
            if !matches!(e.kind(), cpal::ErrorKind::Xrun) {
                *s.failed.lock().unwrap() = format!("声音设备断了：{e}");
            }
        }
    };
    let ear = if mic {
        let mic = host.default_input_device().ok_or("没有麦克风")?;
        let have = mic.default_input_config().map_err(why)?;
        known(&have)?;
        let (channels, mut ear) = (have.channels() as usize, Mic::new(shared, have.sample_rate()));
        let ear = mic
            .build_input_stream(have.config(), move |data: &[f32], _: &cpal::InputCallbackInfo| ear.give(data, channels), failed(shared), None)
            .map_err(why)?;
        ear.play().map_err(why)?;
        Some(ear)
    } else {
        None
    };
    if !speaker {
        return Ok(Box::new(ear));
    }
    let speaker = host.default_output_device().ok_or("没有喇叭")?;
    let want = speaker.default_output_config().map_err(why)?;
    known(&want)?;
    let (channels, mut mouth) = (want.channels() as usize, Horn::new(shared, want.sample_rate()));
    let mouth = speaker
        .build_output_stream(want.config(), move |data: &mut [f32], _: &cpal::OutputCallbackInfo| mouth.fill(data, channels), failed(shared), None)
        .map_err(why)?;
    mouth.play().map_err(why)?;
    Ok(Box::new((ear, mouth)))
}

/// 麦克风给的，换成要的采样率收着
#[cfg(any(target_os = "macos", windows))]
pub struct Mic(Arc<Shared>, Rate);

/// 喇叭要多少给多少，换成它的采样率
#[cfg(any(target_os = "macos", windows))]
pub struct Horn(Arc<Shared>, Rate, VecDeque<f32>);

#[cfg(any(target_os = "macos", windows))]
impl Mic {
    pub fn new(s: &Arc<Shared>, rate: u32) -> Mic {
        Mic(s.clone(), Rate::new(rate, HEARD))
    }

    pub fn give(&mut self, data: &[f32], channels: usize) {
        let mut heard = self.0.heard.lock().unwrap();
        for frame in data.chunks_exact(channels) {
            self.1.push(frame.iter().sum::<f32>() / channels as f32, |v| heard.push((v.clamp(-1.0, 1.0) * 32767.0) as i16));
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
impl Horn {
    pub fn new(s: &Arc<Shared>, rate: u32) -> Horn {
        Horn(s.clone(), Rate::new(SAID, rate), VecDeque::new())
    }

    pub fn fill(&mut self, data: &mut [f32], channels: usize) {
        let Horn(s, rate, ready) = self;
        let frames = data.len() / channels;
        while ready.len() < frames {
            let mut one = [0i16; 64];
            s.take(&mut one);
            one.iter().for_each(|v| rate.push(*v as f32 / 32768.0, |v| ready.push_back(v)));
        }
        for (frame, v) in data.chunks_exact_mut(channels).zip(ready.drain(..frames)) {
            frame.fill(v);
        }
    }
}

/// 换成喇叭要的采样率
pub fn retimed(pcm: &[u8], from: u32) -> Vec<u8> {
    let (mut rate, mut out) = (Rate::new(from, SAID), Vec::new());
    for b in pcm.as_chunks::<2>().0 {
        rate.push(i16::from_le_bytes([b[0], b[1]]) as f32, |v| out.extend((v as i16).to_le_bytes()));
    }
    out
}

/// 换采样率：降的时候把跨过的几个平均掉（不然高音会折回来），升的时候两点之间连直线
pub struct Rate {
    step: f64,
    /// 下一个要出的在当前这段里的位置
    at: f64,
    last: f32,
    sum: f32,
    n: u32,
}

impl Rate {
    pub fn new(from: u32, to: u32) -> Rate {
        Rate { step: from as f64 / to as f64, at: 0.0, last: 0.0, sum: 0.0, n: 0 }
    }

    pub fn push(&mut self, v: f32, mut out: impl FnMut(f32)) {
        if self.step > 1.0 {
            (self.sum, self.n) = (self.sum + v, self.n + 1);
            self.at += 1.0;
            if self.at >= self.step {
                self.at -= self.step;
                out(self.sum / self.n as f32);
                (self.sum, self.n) = (0.0, 0);
            }
            return;
        }
        while self.at < 1.0 {
            out(self.last + (v - self.last) * self.at as f32);
            self.at += self.step;
        }
        self.at -= 1.0;
        self.last = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_the_speaker() {
        let pcm: Vec<u8> = std::iter::repeat_n(500i16, 16000).flat_map(i16::to_le_bytes).collect();
        let out = retimed(&pcm, 16000);
        assert!((out.len() / 2).abs_diff(SAID as usize) <= 2 && out[2000..2002] == 500i16.to_le_bytes());
        assert_eq!(retimed(&pcm, SAID).len(), pcm.len());
    }

    #[test]
    fn turns_to_the_newest() {
        let talk = Talk { shared: Default::default() };
        let s = talk.shared.clone();
        let sound = |v: i16, n: usize| std::iter::repeat_n(v, n).flat_map(i16::to_le_bytes).collect::<Vec<u8>>();
        let take = |n: usize| {
            let mut out = vec![0i16; n];
            s.take(&mut out);
            out
        };
        // 正在响的，你说着它照放；换的说过了、还没声音，也照放
        (talk.play(&sound(1000, 3000)), talk.play(&sound(0, GAP * 2)), talk.play(&sound(1000, 9000)));
        s.sounding.store(true, Relaxed);
        talk.wait(true);
        talk.turn();
        assert_eq!(take(1000), [1000; 1000]);
        // 来了，你还没说完：不换。说完了：念到停顿就接上，中间不空着
        talk.play(&sound(2000, 500));
        assert_eq!(take(1000), [1000; 1000]);
        assert!(s.sounds());
        talk.wait(false);
        let out = take(2000);
        let at = out.iter().position(|v| *v == 2000).unwrap();
        assert!((1000..1000 + GAP / 4).contains(&at) && out[..1000] == [1000; 1000] && out[at..at + 500] == [2000; 500], "{at}");
        assert_eq!(s.queue.lock().unwrap().long(), 0);
        // 等不到停顿：很快收住就换
        talk.play(&sound(1000, 60000));
        talk.turn();
        talk.play(&sound(2000, 10));
        let out = take(FADE + 10);
        assert!(out[..FADE].is_sorted_by(|a, b| a >= b) && out[FADE - 1] < 10 && out[FADE..] == [2000; 10]);
        // 还没响的：你说完了再响
        s.sounding.store(false, Relaxed);
        talk.wait(true);
        talk.play(&sound(3000, 10));
        assert_eq!(take(10), [0; 10]);
        talk.wait(false);
        assert_eq!(take(10), [3000; 10]);
        // 旧的放完了你还没说完：这会儿不算在响
        s.sounding.store(true, Relaxed);
        (talk.play(&sound(1, 5)), talk.turn(), talk.play(&sound(2, 5)), talk.wait(true));
        assert_eq!((s.sounds(), take(5), s.sounds()), (true, vec![1; 5], false));
        talk.clear();
        // 不要了
        (talk.play(&sound(1, 10)), talk.turn(), talk.play(&sound(1, 10)), talk.clear());
        assert_eq!(s.queue.lock().unwrap().long(), 0);
    }

    #[test]
    fn changes_the_rate() {
        for (from, to) in [(48000, 16000), (44100, 16000), (24000, 48000), (24000, 44100), (16000, 16000)] {
            let (mut rate, mut out) = (Rate::new(from, to), Vec::new());
            for i in 0..from {
                rate.push((i as f32 / from as f32 * 440.0 * std::f32::consts::TAU).sin(), |v| out.push(v));
            }
            assert!(out.len().abs_diff(to as usize) <= 2, "{from} → {to}：{}", out.len());
            // 还是 440 赫兹，没变小声
            let ups = out.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
            assert!(ups.abs_diff(440) <= 2, "{from} → {to}：{ups}");
            assert!(out.iter().fold(0.0f32, |m, v| m.max(v.abs())) > 0.9);
        }
    }
}
