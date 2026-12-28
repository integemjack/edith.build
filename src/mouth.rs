//! 系统自带的声音：没装本地语音、也没有在线的能念时，用它念回答（aloud.rs）。不用下载，也不经过后台程序。
//! - macOS：AVSpeechSynthesizer（一句几十毫秒），它没有的声音（Siri 的）用 `say` 合成到临时文件（一秒多）。
//!   系统设置里选的声音会说这种话就用它，不会的换成这种话默认的那个
//! - Windows：Windows.Media.SpeechSynthesis，同样先用系统里选的
//! - Linux：没有像样的中文声音，不用

use crate::doc::{Builder, Ctx, Kind, Line};

/// 系统有没有自带的
pub const OWN: bool = cfg!(any(target_os = "macos", windows));

/// 有会说中文的：英文版 Windows 上要另外加（加了重开才认）
pub fn able() -> bool {
    #[cfg(windows)]
    return os::voice("zh").is_ok_and(|v| v.is_some());
    #[cfg(not(windows))]
    OWN
}

/// 念哪些字：代码、公式、网址、表情不念，表格一行念成一句
pub fn words(markdown: &str) -> String {
    let lines: Vec<Line> = markdown.lines().map(|l| Line::Body(l.into())).collect();
    let mut b = Builder::new(&lines, usize::MAX, Vec::new());
    b.run(0, Ctx::None);
    let mut out: Vec<String> = Vec::new();
    let mut number = String::new();
    for p in b.segs.iter().flat_map(|s| &s.1) {
        let text = |i: usize| said(&p.plain(i, 0..p.buffer.lines[i].text().len()));
        match &p.kind {
            Kind::Code { first: true, .. } => out.push("代码略。".into()),
            Kind::Math { .. } => out.push("公式略。".into()),
            // 「1.」要念，圆点不念
            Kind::Marker { .. } => number = Some(text(0) + " ").filter(|t| t.contains(char::is_alphanumeric)).unwrap_or_default(),
            Kind::Cell { col, .. } if *col > 0 => {
                if let Some(row) = out.last_mut() {
                    *row = format!("{row}，{}", text(0));
                }
            }
            Kind::Flow { .. } | Kind::Cell { .. } => {
                out.extend((0..p.buffer.lines.len()).map(|i| std::mem::take(&mut number) + &text(i)));
            }
            _ => {}
        }
    }
    out.retain(|l| l.chars().any(char::is_alphanumeric));
    // 换行念出来不停顿：句末没有标点的补上
    let stop = if tongue(&out.concat()) == "en" { '.' } else { '。' };
    for line in &mut out {
        if line.ends_with(|c: char| c.is_alphanumeric() || ")）]】」』”\"".contains(c)) {
            line.push(stop);
        }
    }
    out.join("\n")
}

/// 一行里不念的去掉
fn said(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = ["http://", "https://"].iter().filter_map(|h| rest.find(h)).min() {
        out += &rest[..at];
        out += "链接";
        let url = &rest[at..];
        rest = &url[url.find(|c: char| !c.is_ascii_graphic() || "()<>\"|".contains(c)).unwrap_or(url.len())..];
    }
    out += rest;
    let picture = |c: char| matches!(c as u32, 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE0F | 0x200D | 0x1F000..);
    // 公式的记号；「[[」对 say 是命令
    out.retain(|c| !picture(c) && !"$\\".contains(c));
    out.replace("[[", "[ [").trim().to_string()
}

/// 切成段：头一段短，早点出声；后面的长，接得顺。一句话不切开
pub fn parts(words: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut now = String::new();
    for sentence in words.split_inclusive(['。', '！', '？', '；', '!', '?', '\n']) {
        let limit = if out.is_empty() { 60 } else { 300 };
        if !now.is_empty() && now.chars().count() + sentence.chars().count() > limit {
            out.push(std::mem::take(&mut now));
        }
        now += sentence;
    }
    out.push(now);
    out.retain(|p| !p.trim().is_empty());
    out
}

/// 说的是哪种话：找声音用
pub fn tongue(words: &str) -> &'static str {
    let count = |of: fn(u32) -> bool| words.chars().filter(|c| of(*c as u32)).count();
    let han = count(|c| matches!(c, 0x3400..=0x9FFF | 0x20000..=0x3FFFF));
    let kana = count(|c| matches!(c, 0x3040..=0x30FF));
    let hangul = count(|c| matches!(c, 0xAC00..=0xD7A3));
    match () {
        _ if han + kana + hangul == 0 => "en",
        // 中文里提到一两个词的不算
        _ if kana * 3 > han => "ja",
        _ if hangul > han => "ko",
        _ => "zh",
    }
}

/// 系统里选的那个会不会说：用字母写的话认不出是哪种，只要它不是说中日韩的就用它
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn speaks(voice: &str, tongue: &str) -> bool {
    if tongue == "en" { !["zh", "ja", "ko"].iter().any(|t| voice.starts_with(t)) } else { voice.starts_with(tongue) }
}

/// 念一段：16 位单声道、voice::SAID 的采样率。pace：1 是平常的快慢。头一回要一两秒，在后台线程里调
pub fn say(words: &str, tongue: &str, pace: f64) -> Result<Vec<u8>, String> {
    let (pcm, rate) = os::sound(words, tongue, pace)?;
    Ok(crate::voice::retimed(&pcm, rate))
}

/// 16 位单声道，和它的采样率
type Sound = (Vec<u8>, u32);

/// WAV 里的声音和采样率
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn unwrapped(wav: &[u8]) -> Result<Sound, String> {
    chunks(wav).map(|(pcm, rate)| (pcm.to_vec(), rate)).ok_or("系统给的声音不会放".into())
}

fn chunks(wav: &[u8]) -> Option<(&[u8], u32)> {
    let mut rest = wav.strip_prefix(b"RIFF")?.get(4..)?.strip_prefix(b"WAVE")?;
    let mut rate = None;
    while let Some((head, body)) = rest.split_at_checked(8) {
        let size = u32::from_le_bytes(head[4..].try_into().ok()?) as usize;
        let body = &body[..size.min(body.len())];
        match &head[..4] {
            // 单声道、16 位的
            b"fmt " if body.len() >= 16 && body[2..4] == [1, 0] && body[14..16] == [16, 0] => rate = Some(u32::from_le_bytes(body[4..8].try_into().ok()?)),
            b"data" if !body.is_empty() => return Some((body, rate?)),
            _ => {}
        }
        rest = rest.get(8 + size + size % 2..)?;
    }
    None
}

#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
const NONE: &str = "系统里没有会说这种话的声音";

#[cfg(target_os = "macos")]
mod os {
    use std::io::Write;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    use std::sync::mpsc::channel;
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    use super::Sound;

    /// 用哪个声音；是不是系统里选的那个
    fn voice(tongue: &str) -> Result<(String, bool), String> {
        // 系统问声音的那几个接口，两个线程一起问会崩
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let chosen: Retained<NSString> = msg_send![class!(NSSpeechSynthesizer), defaultVoice];
            let about: Retained<AnyObject> = msg_send![class!(NSSpeechSynthesizer), attributesForVoice: &*chosen];
            let speaks: Option<Retained<NSString>> = msg_send![&*about, objectForKey: &*NSString::from_str("VoiceLocaleIdentifier")];
            if speaks.is_some_and(|l| super::speaks(&l.to_string(), tongue)) {
                return Ok((chosen.to_string(), true));
            }
            let place = match tongue {
                "zh" => "zh-CN",
                "ja" => "ja-JP",
                "ko" => "ko-KR",
                _ => "en-US",
            };
            // 管声音的服务刚起来时给的可能没名字：过会儿再要
            for _ in 0..10 {
                let voice: Option<Retained<AnyObject>> = msg_send![class!(AVSpeechSynthesisVoice), voiceWithLanguage: &*NSString::from_str(place)];
                let id: Option<Retained<NSString>> = msg_send![&*voice.ok_or(super::NONE)?, identifier];
                if let Some(id) = id {
                    return Ok((id.to_string(), false));
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            Err(super::NONE.into())
        }
    }

    pub fn sound(words: &str, tongue: &str, pace: f64) -> Result<Sound, String> {
        let (voice, chosen) = voice(tongue)?;
        quick(words, &voice, pace).map_or_else(|| slow(words, Some(&voice).filter(|_| !chosen), pace), Ok)
    }

    struct Synth(Retained<AnyObject>);
    // 锁着用，一次一句
    unsafe impl Send for Synth {}

    /// 在程序里合成。声音从主线程一块一块给：主线程不转的（测试）等不到，之后就不试了
    fn quick(words: &str, voice: &str, pace: f64) -> Option<Sound> {
        static SYNTH: LazyLock<Mutex<Synth>> = LazyLock::new(|| Mutex::new(Synth(unsafe { msg_send![class!(AVSpeechSynthesizer), new] })));
        static DEAF: AtomicBool = AtomicBool::new(false);
        if DEAF.load(Relaxed) {
            return None;
        }
        let synth = SYNTH.lock().unwrap();
        let (tx, rx) = channel();
        // 空的一块是完了
        let given = RcBlock::new(move |block: *mut AnyObject| drop(tx.send(unsafe { samples(block) })));
        unsafe {
            let voice: Option<Retained<AnyObject>> = msg_send![class!(AVSpeechSynthesisVoice), voiceWithIdentifier: &*NSString::from_str(voice)];
            let line: Retained<AnyObject> = msg_send![class!(AVSpeechUtterance), speechUtteranceWithString: &*NSString::from_str(words)];
            let _: () = msg_send![&line, setVoice: &*voice?];
            let _: () = msg_send![&line, setRate: rate(pace)];
            let _: () = msg_send![&synth.0, writeUtterance: &*line, toBufferCallback: &*given];
        }
        let (mut pcm, mut hertz) = (Vec::new(), 0);
        loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Some((block, rate))) if !block.is_empty() => {
                    pcm.extend(block);
                    hertz = rate;
                }
                Ok(Some(_)) if hertz > 0 => return Some((pcm, hertz)),
                got => {
                    DEAF.store(got.is_err(), Relaxed);
                    let _: bool = unsafe { msg_send![&synth.0, stopSpeakingAtBoundary: 0isize] };
                    return None;
                }
            }
        }
    }

    /// 它的 0.5 是平常的，往上走得比倍数快（量出来的：0.55 快 1.29 倍、0.6 快 1.59、0.7 快 2.11）；慢的到 0.9 倍为止
    pub(super) fn rate(pace: f64) -> f32 {
        let known = [(0.9, 0.45), (1.0, 0.5), (1.29, 0.55), (1.59, 0.6), (1.83, 0.65), (2.11, 0.7)];
        let pace = pace.clamp(0.9, 2.11);
        let i = known.iter().rposition(|k| k.0 <= pace).unwrap_or(0).min(known.len() - 2);
        let ((a, from), (b, to)) = (known[i], known[i + 1]);
        (from + (to - from) * (pace - a) / (b - a)) as f32
    }

    /// 一块声音：浮点数的、16 位的都有
    unsafe fn samples(block: *mut AnyObject) -> Option<Sound> {
        unsafe {
            let block = block.as_ref()?;
            let long: u32 = msg_send![block, frameLength];
            let format: Retained<AnyObject> = msg_send![block, format];
            let rate: f64 = msg_send![&format, sampleRate];
            let floats: *const *const f32 = msg_send![block, floatChannelData];
            let whole: *const *const i16 = msg_send![block, int16ChannelData];
            let pcm = match () {
                _ if long == 0 => Vec::new(),
                _ if !floats.is_null() => {
                    std::slice::from_raw_parts(*floats, long as usize).iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect()
                }
                _ if !whole.is_null() => std::slice::from_raw_parts(*whole, long as usize).iter().flat_map(|v| v.to_le_bytes()).collect(),
                _ => return None,
            };
            Some((pcm, rate as u32))
        }
    }

    fn slow(words: &str, voice: Option<&String>, pace: f64) -> Result<Sound, String> {
        static NTH: AtomicU32 = AtomicU32::new(0);
        let file = std::env::temp_dir().join(format!("edith-say-{}-{}.wav", std::process::id(), NTH.fetch_add(1, Relaxed)));
        let bad = |e: std::io::Error| format!("系统的声音用不了：{e}");
        let mut say = crate::net::command("/usr/bin/say");
        say.arg("-o").arg(&file).args(["--data-format=LEI16@24000", "-f", "-"]);
        if let Some(voice) = voice {
            say.args(["-v", voice]);
        }
        if pace != 1.0 {
            say.args(["-r", &format!("{:.0}", 175.0 * pace)]);
        }
        let mut say = crate::net::spawn(say.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null())).map_err(bad)?;
        let _ = say.stdin.take().unwrap().write_all(words.as_bytes());
        let _ = say.wait();
        let sound = std::fs::read(&file).map_err(bad);
        let _ = std::fs::remove_file(&file);
        super::unwrapped(&sound?)
    }
}

#[cfg(windows)]
mod os {
    use windows::Media::SpeechSynthesis::{SpeechSynthesizer, VoiceInformation};
    use windows::Storage::Streams::DataReader;
    use windows::core::HSTRING;

    pub fn sound(words: &str, tongue: &str, pace: f64) -> Result<super::Sound, String> {
        super::unwrapped(&make(words, tongue, pace).map_err(|e| format!("系统的声音用不了：{}", e.message()))?.ok_or(super::NONE)?)
    }

    /// 先用系统里选的那个
    pub fn voice(tongue: &str) -> windows::core::Result<Option<VoiceInformation>> {
        let speaks = |v: &VoiceInformation| v.Language().is_ok_and(|l| super::speaks(&l.to_string(), tongue));
        Ok(SpeechSynthesizer::DefaultVoice().ok().filter(speaks).or(SpeechSynthesizer::AllVoices()?.into_iter().find(speaks)))
    }

    fn make(words: &str, tongue: &str, pace: f64) -> windows::core::Result<Option<Vec<u8>>> {
        let Some(voice) = voice(tongue)? else { return Ok(None) };
        let synth = SpeechSynthesizer::new()?;
        synth.SetVoice(&voice)?;
        synth.Options()?.SetSpeakingRate(pace)?;
        let stream = synth.SynthesizeTextToStreamAsync(&HSTRING::from(words))?.join()?;
        let size = stream.Size()? as u32;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        reader.LoadAsync(size)?.join()?;
        let mut sound = vec![0; size as usize];
        reader.ReadBytes(&mut sound)?;
        Ok(Some(sound))
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod os {
    pub fn sound(_: &str, _: &str, _: f64) -> Result<super::Sound, String> {
        Err("系统没有自带的声音".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_out_what_is_not_worth_hearing() {
        let md = "## 改好了 ✅\n\n看 [说明](https://a.b/c) 和 https://a.b/c?d=1。再说\n\n- **第一处**：`src/a.rs`\n- 第二处\n\n1. 先装\n2. 再跑\n\n```rust\nfn main() {}\n```\n\n| 名字 | 几行 |\n|--|--|\n| 甲 | 3 |\n\n$$\nx^2\n$$\n\n---\n\n式子 $x$ 完 [[slnc 9]]";
        assert_eq!(
            words(md),
            "改好了。\n看 说明 和 链接。再说。\n第一处：src/a.rs。\n第二处。\n1. 先装。\n2. 再跑。\n代码略。\n名字，几行。\n甲，3。\n公式略。\n式子 x 完 [ [slnc 9]]。"
        );
        assert_eq!(words("Done\n\nAll *good*"), "Done.\nAll good.");
        assert_eq!(words("```\nls\n```"), "代码略。");
        assert_eq!(words("\n---\n"), "");
    }

    #[test]
    fn speaks_early_and_never_cuts_a_sentence() {
        let text = "这是一句二十个字左右的话，说完就停下来。".repeat(40);
        let all = parts(&text);
        assert_eq!(all.concat(), text);
        assert!(all[0].chars().count() <= 60 && all[1].chars().count() > 200 && all.iter().all(|p| p.ends_with('。')), "{all:?}");
        assert_eq!(parts("好"), ["好"]);
        assert!(parts("").is_empty());
    }

    #[test]
    fn knows_the_tongue() {
        for (text, is) in [("改好了 build passed", "zh"), ("Done.", "en"), ("テストが通りました", "ja"), ("他说「ありがとう」，意思是谢谢，在这里是客气的说法", "zh"), ("완료했습니다", "ko")] {
            assert_eq!(tongue(text), is, "{text}");
        }
        assert!(speaks("zh_CN", "zh") && !speaks("en-US", "zh") && speaks("fr-FR", "en") && !speaks("zh-CN", "en"));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn the_system_can_say_it() {
        for text in ["先看一下日志，再跑一遍测试。", "All tests passed."] {
            let pcm = say(text, tongue(text), 1.0).unwrap();
            let loud = pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b).unsigned_abs()).max().unwrap();
            assert!(pcm.len() > crate::voice::SAID as usize && loud > 1000, "{} {loud}", pcm.len());
            let fast = say(text, tongue(text), 1.5).unwrap();
            assert!(fast.len() * 5 < pcm.len() * 4, "{} {}", fast.len(), pcm.len());
        }
        assert!(unwrapped(b"RIFF").is_err() && unwrapped(b"RIFF\0\0\0\0WAVEdata\xff\0\0\0").is_err());
        let rates = [0.5, 0.9, 1.0, 1.29, 1.6, 2.11, 3.0].map(os::rate);
        assert!(rates.is_sorted() && rates[0] == 0.45 && rates[2] == 0.5 && rates[6] == 0.7, "{rates:?}");
    }
}
