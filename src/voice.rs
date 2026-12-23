//! 麦克风和喇叭：和助手说话时用（aide.rs）。听写、念话都在那台机器上做，这里只送出去、放出来，都是 16 位单声道。
//! macOS、Windows 用 cpal；Linux 用系统带的 parec / pacat（PipeWire、PulseAudio 都有），编译不用装 ALSA 的头文件。
//! 没有回声消除：喇叭在响时麦克风收到的不送，要打断它点「停」。
//! 测试用 EDITH_MIC、EDITH_SPEAKER 指两条命令代替：前一条的标准输出当麦克风，后一条的标准输入当喇叭。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 送出去、要回来的采样率
pub const HEARD: u32 = 16000;
pub const SAID: u32 = 24000;
/// 喇叭停了多久才又开始听：房间里的尾音
const TAIL: Duration = Duration::from_millis(250);
/// 没放的不到这么多就说一声（8 秒）
const LOW: usize = SAID as usize * 8;

#[derive(Default)]
struct Shared {
    /// 麦克风收到、还没送的
    heard: Mutex<Vec<i16>>,
    /// 还没放的
    queue: Mutex<VecDeque<i16>>,
    /// 先停一下（没放的留着）、压低、不说了
    paused: AtomicBool,
    /// 又给了、还没说过快放完了
    fed: AtomicBool,
    low: AtomicBool,
    over: AtomicBool,
    failed: Mutex<String>,
}

impl Shared {
    fn take(&self, out: &mut [i16]) {
        let mut queue = self.queue.lock().unwrap();
        let paused = self.paused.load(Relaxed);
        let low = self.low.load(Relaxed);
        for s in out {
            let v = if paused { 0 } else { queue.pop_front().unwrap_or(0) };
            *s = if low { v / 4 } else { v };
        }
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
    /// 开始；tell 在后台线程里调。只听写的不要喇叭，只放一段的不碰麦克风（免得系统来问给不给用）
    pub fn start(mic: bool, speaker: bool, tell: impl Fn(Told) + Send + 'static) -> Talk {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        std::thread::Builder::new()
            .name("voice".into())
            .spawn(move || {
                // 设备的句柄不能换线程：开、关都在这里
                let _device = match open(&s, mic, speaker) {
                    Ok(device) => device,
                    Err(e) => return tell(Told::Failed(e)),
                };
                let mut last = None::<Instant>;
                while !s.over.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                    let heard = std::mem::take(&mut *s.heard.lock().unwrap());
                    let sounding = !s.queue.lock().unwrap().is_empty() && !s.paused.load(Relaxed);
                    if s.queue.lock().unwrap().len() < LOW && s.fed.swap(false, Relaxed) {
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
                    if last.is_none() && !heard.is_empty() {
                        tell(Told::Heard(&heard));
                    }
                    let failed = std::mem::take(&mut *s.failed.lock().unwrap());
                    if !failed.is_empty() {
                        return tell(Told::Failed(failed));
                    }
                }
            })
            .expect("起不了线程");
        Talk { shared }
    }

    pub fn play(&self, pcm: &[u8]) {
        self.shared.queue.lock().unwrap().extend(pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])));
        self.shared.fed.store(true, Relaxed);
    }

    pub fn clear(&self) {
        self.shared.queue.lock().unwrap().clear();
    }

    pub fn pause(&self, on: bool) {
        self.shared.paused.store(on, Relaxed);
    }

    pub fn lower(&self, on: bool) {
        self.shared.low.store(on, Relaxed);
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        self.shared.over.store(true, Relaxed);
    }
}

fn open(shared: &Arc<Shared>, mic: bool, speaker: bool) -> Result<Box<dyn std::any::Any>, String> {
    let (ear, mouth) = (std::env::var("EDITH_MIC"), std::env::var("EDITH_SPEAKER"));
    if if mic { ear.is_ok() } else { mouth.is_ok() } {
        let shell = |line: &str| vec!["sh".to_string(), "-c".into(), line.into()];
        let mouth = mouth.unwrap_or("cat > /dev/null".into());
        return pipes(shared, ear.ok().filter(|_| mic).map(|ear| shell(&ear)).as_deref(), speaker.then(|| shell(&mouth)).as_deref());
    }
    devices(shared, mic, speaker)
}

/// 两个子程序当设备，都是原始的 16 位单声道
struct Pipes(Vec<std::process::Child>);

impl Drop for Pipes {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn pipes(shared: &Arc<Shared>, mic: Option<&[String]>, speaker: Option<&[String]>) -> Result<Box<dyn std::any::Any>, String> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    let run = |line: &[String]| {
        let mut c = crate::net::command(&line[0]);
        c.args(&line[1..]).stderr(Stdio::null());
        c
    };
    let lost = |line: &[String]| format!("没有 {}：装上 pulseaudio-utils 就能用语音", line[0]);
    let mut all = Pipes(Vec::new());
    let from = mic.map(|mic| run(mic).stdin(Stdio::null()).stdout(Stdio::piped()).spawn().map_err(|_| lost(mic))).transpose()?.map(|mut ear| {
        let from = ear.stdout.take().unwrap();
        all.0.push(ear);
        from
    });
    let mouth = speaker.map(|speaker| run(speaker).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().map_err(|_| lost(speaker))).transpose()?;
    let to = mouth.map(|mut mouth| {
        let to = mouth.stdin.take().unwrap();
        all.0.push(mouth);
        to
    });
    let s = shared.clone();
    std::thread::spawn(move || {
        let Some(mut from) = from else { return };
        let mut bytes = [0u8; HEARD as usize / 25]; // 20 毫秒
        while from.read_exact(&mut bytes).is_ok() {
            s.heard.lock().unwrap().extend(bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])));
        }
        if !s.over.load(Relaxed) {
            *s.failed.lock().unwrap() = "麦克风断了".into();
        }
    });
    let Some(mut to) = to else { return Ok(Box::new(all)) };
    let s = shared.clone();
    std::thread::spawn(move || {
        let mut out = [0i16; SAID as usize / 50];
        let mut next = Instant::now();
        while !s.over.load(Relaxed) {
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
fn devices(shared: &Arc<Shared>, mic: bool, speaker: bool) -> Result<Box<dyn std::any::Any>, String> {
    let line = |program: &str, rate: u32| [program, "--raw", "--format=s16le", "--channels=1", &format!("--rate={rate}"), "--latency-msec=40"].map(String::from).to_vec();
    pipes(shared, mic.then(|| line("parec", HEARD)).as_deref(), speaker.then(|| line("pacat", SAID)).as_deref())
}

#[cfg(any(target_os = "macos", windows))]
fn devices(shared: &Arc<Shared>, mic: bool, speaker: bool) -> Result<Box<dyn std::any::Any>, String> {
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
        let (s, channels, mut rate) = (shared.clone(), have.channels() as usize, Rate::new(have.sample_rate(), HEARD));
        let ear = mic
            .build_input_stream(
                have.config(),
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let mut heard = s.heard.lock().unwrap();
                    for frame in data.chunks_exact(channels) {
                        rate.push(frame.iter().sum::<f32>() / channels as f32, |v| heard.push((v.clamp(-1.0, 1.0) * 32767.0) as i16));
                    }
                },
                failed(shared),
                None,
            )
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
    let (s, channels, mut rate) = (shared.clone(), want.channels() as usize, Rate::new(SAID, want.sample_rate()));
    let mut ready: VecDeque<f32> = VecDeque::new();
    let mouth = speaker
        .build_output_stream(
            want.config(),
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let frames = data.len() / channels;
                while ready.len() < frames {
                    let mut one = [0i16; 64];
                    s.take(&mut one);
                    one.iter().for_each(|v| rate.push(*v as f32 / 32768.0, |v| ready.push_back(v)));
                }
                for (frame, v) in data.chunks_exact_mut(channels).zip(ready.drain(..frames)) {
                    frame.fill(v);
                }
            },
            failed(shared),
            None,
        )
        .map_err(why)?;
    mouth.play().map_err(why)?;
    Ok(Box::new((ear, mouth)))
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
struct Rate {
    step: f64,
    /// 下一个要出的在当前这段里的位置
    at: f64,
    last: f32,
    sum: f32,
    n: u32,
}

impl Rate {
    fn new(from: u32, to: u32) -> Rate {
        Rate { step: from as f64 / to as f64, at: 0.0, last: 0.0, sum: 0.0, n: 0 }
    }

    fn push(&mut self, v: f32, mut out: impl FnMut(f32)) {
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
