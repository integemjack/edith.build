//! 系统自带的语音识别：不用下载，也不经过后台程序，边说边出字（dictate.rs 先用它，用不了再走原来的）。
//! - macOS：Speech 框架。这台机器装着中文的就在本机认，没装的由 Apple 的服务器认（第一次用系统会问一声）
//! - Windows 11：「语音键入」（Win+H）。它自己弹一条、自己听，认出来的字当成打的送进来（给程序调的那套接口听完不回字，见 docs/FINDINGS-198.md）
//! - Linux：没有自带的
//!
//! macOS 一个请求最长听一分钟，所以分段：到点挑停顿的时候换下一段，前一段的字接着来。
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

pub enum Said {
    /// 准许了：可以开麦克风了
    Ready,
    /// 从头到现在听到的
    Text(String),
    /// 完了；没做成的有原因
    Over(Option<String>),
}

type Tell = Box<dyn Fn(Said) + Send + Sync>;

pub use os::{Ear, able, allow, refused};

/// 一段一段认出来的字
#[derive(Default)]
struct Parts(Vec<Part>);

#[derive(Default)]
struct Part {
    /// 停顿之前的，不会再变
    kept: String,
    now: String,
    paused: bool,
    over: bool,
}

/// 两段接起来：英文之间要空一格
fn join(mut a: String, b: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric();
    if a.chars().last().is_some_and(|c| word(c) || ".,?!;:".contains(c)) && b.chars().next().is_some_and(word) {
        a.push(' ');
    }
    a + b
}

impl Parts {
    /// 第 i 段现在听成这样；paused：说到一个停顿了
    fn hear(&mut self, i: usize, text: &str, paused: bool) {
        let p = &mut self.0[i];
        let same = p.now.chars().zip(text.chars()).take_while(|(a, b)| a == b).count();
        // 停顿之后有时会从头给，不带前面的：前面的留下
        if same < 2 && !p.now.is_empty() && (p.paused || text.chars().count() * 2 < p.now.chars().count()) {
            p.kept = join(std::mem::take(&mut p.kept), &p.now);
        }
        (p.now, p.paused) = (text.into(), paused);
    }

    fn empty(&self, i: usize) -> bool {
        self.0[i].kept.is_empty() && self.0[i].now.is_empty()
    }

    fn text(&self) -> String {
        self.0.iter().flat_map(|p| [&p.kept, &p.now]).fold(String::new(), |all, one| join(all, one))
    }

    fn over(&self) -> bool {
        self.0.iter().all(|p| p.over)
    }
}

/// 说哪种话：界面只有中文，照系统语言里的中文来（港台、粤语照它的），没有就普通话
fn tongue(preferred: &[String]) -> &'static str {
    let Some(mine) = preferred.iter().find(|l| l.starts_with("zh") || l.starts_with("yue")) else { return "zh-CN" };
    match mine {
        l if l.starts_with("yue") => "yue-CN",
        l if l.ends_with("HK") || l.ends_with("MO") => "zh-HK",
        l if l.ends_with("TW") || l.contains("Hant") => "zh-TW",
        _ => "zh-CN",
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send, sel};
    use objc2_foundation::{NSBundle, NSError, NSString};

    use super::{Parts, Said, Tell, tongue};
    use crate::voice::HEARD;

    #[link(name = "Speech", kind = "framework")]
    unsafe extern "C" {}
    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}

    /// 一段听这么久以后，等到一个停顿就换下一段；到顶了不等
    const LONG: Duration = Duration::from_secs(45);
    const MOST: Duration = Duration::from_secs(57);
    /// 停顿：这么多个采样都很轻
    const PAUSE: usize = HEARD as usize * 3 / 10;

    /// 说完了、不要了都由它管；扔掉就停
    pub struct Ear(Arc<Shared>);

    struct Shared {
        tell: Tell,
        live: Mutex<Live>,
    }

    struct Live {
        mind: Retained<AnyObject>,
        format: Retained<AnyObject>,
        request: Option<Retained<AnyObject>>,
        task: Option<Retained<AnyObject>>,
        parts: Parts,
        /// 这一段的声音：本机认不了时换一种从头再认
        sound: Vec<i16>,
        /// 在本机认
        here: bool,
        since: Instant,
        quiet: usize,
        /// 一段接一段很快就没了
        short: u32,
        ending: bool,
        done: bool,
    }

    // 这些对象在哪个线程用都行，一次只有一个在用（锁着）
    unsafe impl Send for Live {}

    impl Ear {
        /// 这台机器能用就开始；tell 在主线程里调
        pub fn new(tell: Tell) -> Option<Ear> {
            let mind = mind()?;
            unsafe {
                let raw: *mut AnyObject = msg_send![class!(AVAudioFormat), alloc];
                let format: Option<Retained<AnyObject>> = Retained::from_raw(msg_send![raw, initStandardFormatWithSampleRate: HEARD as f64, channels: 1u32]);
                let here: Bool = msg_send![&mind, supportsOnDeviceRecognition];
                let shared = Arc::new(Shared {
                    tell,
                    live: Mutex::new(Live {
                        mind,
                        format: format?,
                        request: None,
                        task: None,
                        parts: Parts::default(),
                        sound: Vec::new(),
                        here: here.as_bool(),
                        since: Instant::now(),
                        quiet: 0,
                        short: 0,
                        ending: false,
                        done: false,
                    }),
                });
                let s = Arc::downgrade(&shared);
                ask(move |yes| {
                    let Some(s) = s.upgrade() else { return };
                    if yes {
                        s.begin(&mut s.live.lock().unwrap());
                        (s.tell)(Said::Ready);
                    } else {
                        s.live.lock().unwrap().done = true;
                        (s.tell)(Said::Over(Some("没让用系统的语音识别".into())));
                    }
                });
                Some(Ear(shared))
            }
        }

        pub fn hear(&self, pcm: &[i16]) {
            let mut l = self.0.live.lock().unwrap();
            if l.ending || l.done || l.request.is_none() {
                return;
            }
            l.sound.extend_from_slice(pcm);
            l.feed(pcm);
            l.quiet = if crate::print::loud(pcm) < 0.05 { l.quiet + pcm.len() } else { 0 };
            let old = l.since.elapsed();
            if old > MOST || old > LONG && l.quiet > PAUSE {
                l.close();
                self.0.begin(&mut l);
            }
        }

        /// 说完了：最后几个字还会来，来齐了说一声 Over
        pub fn finish(&self) {
            let mut l = self.0.live.lock().unwrap();
            l.ending = true;
            l.close();
        }
    }

    impl Drop for Ear {
        fn drop(&mut self) {
            let mut l = self.0.live.lock().unwrap();
            l.done = true;
            l.close();
            if let Some(task) = l.task.take() {
                let _: () = unsafe { msg_send![&task, cancel] };
            }
        }
    }

    /// 认字的那个；用不了的（没让用，没联网、本机又没有）是没有
    fn mind() -> Option<Retained<AnyObject>> {
        if !bundled() || refused() {
            return None;
        }
        unsafe {
            let place: Retained<AnyObject> = msg_send![class!(NSLocale), localeWithLocaleIdentifier: &*NSString::from_str(tongue(&preferred()))];
            let raw: *mut AnyObject = msg_send![class!(SFSpeechRecognizer), alloc];
            let mind: Option<Retained<AnyObject>> = Retained::from_raw(msg_send![raw, initWithLocale: &*place]);
            let able: Bool = msg_send![&mind.clone()?, isAvailable];
            mind.filter(|_| able.as_bool())
        }
    }

    pub fn able() -> bool {
        mind().is_some()
    }

    fn ask(then: impl Fn(bool) + 'static) {
        let answered = RcBlock::new(move |allowed: isize| then(allowed == 3));
        let _: () = unsafe { msg_send![class!(SFSpeechRecognizer), requestAuthorization: &*answered] };
    }

    /// 先问让不让用（问过的马上就回）；用不了的是 false，不问
    pub fn allow(then: impl Fn(bool) + 'static) -> bool {
        let able = able();
        if able {
            ask(then);
        }
        able
    }

    /// 从 .app 起的才行：不然（测试、开发时）一问系统程序就没了
    fn bundled() -> bool {
        NSBundle::mainBundle().objectForInfoDictionaryKey(&NSString::from_str("NSSpeechRecognitionUsageDescription")).is_some()
    }

    /// 系统有，但是没让用：1 是人不准，2 是管着不让
    pub fn refused() -> bool {
        bundled() && matches!(unsafe { msg_send![class!(SFSpeechRecognizer), authorizationStatus] }, 1isize | 2)
    }

    fn preferred() -> Vec<String> {
        unsafe {
            let all: Retained<AnyObject> = msg_send![class!(NSLocale), preferredLanguages];
            let n: usize = msg_send![&all, count];
            (0..n).map(|i| -> Retained<NSString> { msg_send![&all, objectAtIndex: i] }).map(|l| l.to_string()).collect()
        }
    }

    impl Live {
        fn feed(&self, pcm: &[i16]) {
            let Some(request) = &self.request else { return };
            unsafe {
                let raw: *mut AnyObject = msg_send![class!(AVAudioPCMBuffer), alloc];
                let buffer: Option<Retained<AnyObject>> = Retained::from_raw(msg_send![raw, initWithPCMFormat: &*self.format, frameCapacity: pcm.len() as u32]);
                let Some(buffer) = buffer else { return };
                let _: () = msg_send![&buffer, setFrameLength: pcm.len() as u32];
                let channels: *const *mut f32 = msg_send![&buffer, floatChannelData];
                if channels.is_null() {
                    return;
                }
                let to = std::slice::from_raw_parts_mut(*channels, pcm.len());
                to.iter_mut().zip(pcm).for_each(|(to, v)| *to = *v as f32 / 32768.0);
                let _: () = msg_send![request, appendAudioPCMBuffer: &*buffer];
            }
        }

        fn close(&mut self) {
            if let Some(request) = self.request.take() {
                let _: () = unsafe { msg_send![&request, endAudio] };
            }
        }
    }

    impl Shared {
        /// 开始听下一段
        fn begin(self: &Arc<Self>, l: &mut Live) {
            let i = l.parts.0.len();
            l.parts.0.push(Default::default());
            (l.since, l.quiet) = (Instant::now(), 0);
            l.sound.clear();
            self.ask(l, i);
        }

        fn ask(self: &Arc<Self>, l: &mut Live, i: usize) {
            unsafe {
                let request: Retained<AnyObject> = msg_send![class!(SFSpeechAudioBufferRecognitionRequest), new];
                let _: () = msg_send![&request, setShouldReportPartialResults: true];
                let _: () = msg_send![&request, setRequiresOnDeviceRecognition: l.here];
                // 1 是听写
                let _: () = msg_send![&request, setTaskHint: 1isize];
                // macOS 13 才会加标点
                let can: Bool = msg_send![&request, respondsToSelector: sel!(setAddsPunctuation:)];
                if can.as_bool() {
                    let _: () = msg_send![&request, setAddsPunctuation: true];
                }
                let s = Arc::downgrade(self);
                let heard = RcBlock::new(move |result: *mut AnyObject, error: *mut NSError| {
                    let Some(s) = s.upgrade() else { return };
                    if let Some(result) = result.as_ref() {
                        let best: Retained<AnyObject> = msg_send![result, bestTranscription];
                        let text: Retained<NSString> = msg_send![&best, formattedString];
                        let about: *mut AnyObject = msg_send![result, speechRecognitionMetadata];
                        let last: Bool = msg_send![result, isFinal];
                        s.heard(i, &text.to_string(), !about.is_null(), last.as_bool());
                    }
                    if let Some(error) = error.as_ref() {
                        s.failed(i, error.localizedDescription().to_string());
                    }
                });
                let task: Retained<AnyObject> = msg_send![&l.mind, recognitionTaskWithRequest: &*request, resultHandler: &*heard];
                (l.request, l.task) = (Some(request), Some(task));
            }
        }

        fn heard(self: &Arc<Self>, i: usize, text: &str, paused: bool, last: bool) {
            let mut l = self.live.lock().unwrap();
            if l.done || l.parts.0[i].over {
                return;
            }
            // 收尾时偶尔给一个空的：不能把听到的冲掉
            if !text.is_empty() {
                l.parts.hear(i, text, paused);
            }
            let text = l.parts.text();
            if last {
                self.end(&mut l, i);
            }
            let done = l.done;
            drop(l);
            (self.tell)(Said::Text(text));
            if done {
                (self.tell)(Said::Over(None));
            }
        }

        fn failed(self: &Arc<Self>, i: usize, why: String) {
            let mut l = self.live.lock().unwrap();
            if l.done || l.parts.0[i].over {
                return;
            }
            let current = i + 1 == l.parts.0.len();
            // 说能在本机认、其实认不了（没下载那种话、听写关着）：交给服务器，从这一段开头再认
            if current && l.here && l.parts.empty(i) {
                l.here = false;
                let sound = std::mem::take(&mut l.sound);
                self.ask(&mut l, i);
                l.feed(&sound);
                l.sound = sound;
                if l.ending {
                    l.close();
                }
                return;
            }
            // 静了很久也算「没听到」，接着听；刚开始就不行的是真不行
            l.short = if l.since.elapsed() < Duration::from_secs(3) { l.short + 1 } else { 0 };
            if current && !l.ending && l.short > 2 {
                l.done = true;
                l.close();
                drop(l);
                return (self.tell)(Said::Over(Some(why)));
            }
            self.end(&mut l, i);
            let done = l.done;
            drop(l);
            if done {
                (self.tell)(Said::Over(None));
            }
        }

        /// 这一段完了：还在说的开下一段，说完了又都齐了的就收
        fn end(self: &Arc<Self>, l: &mut Live, i: usize) {
            l.parts.0[i].over = true;
            if l.ending {
                l.done = l.parts.over();
            } else if i + 1 == l.parts.0.len() {
                l.close();
                self.begin(l);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod os {
    /// 没有能用的
    pub enum Ear {}

    impl Ear {
        pub fn new(_: super::Tell) -> Option<Ear> {
            None
        }

        pub fn hear(&self, _: &[i16]) {}

        pub fn finish(&self) {}
    }

    pub fn refused() -> bool {
        false
    }

    pub fn able() -> bool {
        false
    }

    pub fn allow(_: impl Fn(bool) + 'static) -> bool {
        false
    }
}

/// 按一下 Win+H：弹出系统的「语音键入」，正听着的是停。没有的、听不了中文的是 false
#[cfg(windows)]
pub fn summon() -> bool {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::core::{PCWSTR, w};

    let about = |name: PCWSTR| {
        let (mut text, mut size) = ([0u16; 32], 64u32);
        let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
        let got = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, name, RRF_RT_REG_SZ, None, Some((&raw mut text).cast()), Some(&mut size)) };
        if got.is_ok() { String::from_utf16_lossy(&text).trim_end_matches('\0').to_string() } else { String::new() }
    };
    // Windows 11 才有，服务器版没有；测试放的假麦克风它听不到
    let eleven = about(w!("CurrentBuildNumber")).parse().is_ok_and(|n: u32| n >= 22000) && about(w!("InstallationType")) == "Client";
    if !eleven || std::env::var_os("EDITH_MIC").is_some() {
        return false;
    }
    // 它照键盘的语言听：不是中文的换过去
    let chinese = |k: &HKL| k.0 as usize & 0x3FF == 4;
    if !chinese(&unsafe { GetKeyboardLayout(0) }) {
        let mut all = [HKL::default(); 32];
        let count = unsafe { GetKeyboardLayoutList(Some(&mut all)) }.clamp(0, 32) as usize;
        let Some(k) = all[..count].iter().find(|k| chinese(k)) else { return false };
        if unsafe { ActivateKeyboardLayout(*k, ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0)) }.is_err() {
            return false;
        }
    }
    // 正按着的 Ctrl、Shift、Alt 先松开，按完了再按回去：不然成了 Ctrl+Win+H
    let held: Vec<u16> = (0xA0..=0xA5).filter(|k| unsafe { GetAsyncKeyState((*k).into()) } < 0).collect();
    let up = |k: u16| (k, KEYEVENTF_KEYUP);
    let down = |k: u16| (k, KEYBD_EVENT_FLAGS(0));
    let win = VK_LWIN.0;
    let keys: Vec<INPUT> = held.iter().map(|k| up(*k)).chain([down(win), down(VK_H.0), up(VK_H.0), up(win)]).chain(held.iter().map(|k| down(*k))).map(|(k, flags)| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(k), dwFlags: flags, ..Default::default() } },
    }).collect();
    unsafe { SendInput(&keys, size_of::<INPUT>() as i32) as usize == keys.len() }
}

#[cfg(not(windows))]
pub fn summon() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_came_before_a_pause() {
        let mut p = Parts::default();
        p.0.push(Default::default());
        for (text, paused) in [("先", false), ("先看一", false), ("先看一下日子", false), ("先看一下日志", true)] {
            p.hear(0, text, paused);
        }
        // 停顿之后接着给的
        p.hear(0, "先看一下日志，然后", false);
        assert_eq!(p.text(), "先看一下日志，然后");
        // 从头给的：前面的留着
        p.hear(0, "先看一下日志，然后改。", true);
        p.hear(0, "再", false);
        p.hear(0, "再跑测试", false);
        assert_eq!(p.text(), "先看一下日志，然后改。再跑测试");
        // 没说停顿、忽然短了一大截也是从头给的；只是头一个字改了的不算
        p.hear(0, "在跑测试", false);
        assert_eq!(p.text(), "先看一下日志，然后改。在跑测试");
        p.hear(0, "好", false);
        assert_eq!(p.text(), "先看一下日志，然后改。在跑测试好");

        // 前一段的字晚到，还在前面；英文之间空一格
        p.0.push(Default::default());
        p.hear(1, "run it", false);
        p.0.push(Default::default());
        p.hear(2, "again", false);
        p.hear(0, "好的。", false);
        assert_eq!(p.text(), "先看一下日志，然后改。在跑测试好的。run it again");
        assert!(!p.over() && !p.empty(1));
        p.0.iter_mut().for_each(|p| p.over = true);
        assert!(p.over());
    }

    #[test]
    fn listens_in_the_chinese_of_this_machine() {
        let said = |all: &[&str]| tongue(&all.iter().map(|l| l.to_string()).collect::<Vec<_>>());
        assert_eq!(said(&["zh-Hans-CN", "en-CN"]), "zh-CN");
        assert_eq!(said(&["en-US", "zh-Hant-TW"]), "zh-TW");
        assert_eq!(said(&["zh-Hant-HK"]), "zh-HK");
        assert_eq!(said(&["yue-Hant-HK"]), "yue-CN");
        assert_eq!(said(&["en-US"]), "zh-CN");
        assert_eq!(said(&["zh-Hans-SG"]), "zh-CN");
    }
}
