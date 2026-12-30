//! 设置 › 助手 里它念话的声音：选一个、加自己的（一段录音克隆，或者别处做好的 .gguf 音色）、删。
//! 每个前面的小三角是试听：那台用它念一句，声音传回来在这台放，不改选的哪个。
//! 录音、视频在这台解好，取中间 15 秒再传过去：传得少，那台也不用会解视频。克隆、导入是那台的本地语音做的（edith-friday 的 `powers.importVoice`）。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use base64::prelude::*;
use serde_json::{Value, json};

use crate::aide::{Aide, Ask};
use crate::composer::Composer;
use crate::gfx::{NO_CLIP, Quad};
use crate::icon::Icon;
use crate::pages::{Kind, Page};
use crate::text::Src;
use crate::voice::{self, Talk, Told};
use crate::{Hit, State, UserEvent, look, proto};

const KINDS: [&str; 14] = ["gguf", "wav", "mp3", "m4a", "m4b", "aac", "flac", "ogg", "aif", "aiff", "caf", "mp4", "mov", "mkv"];
/// 留多长、至少多长、最多往下找多长（秒）
const KEEP: usize = 15;
const LEAST: usize = 3;
const SCAN: usize = 600;
const CHUNK: usize = 1 << 20;
/// 名字前面试听的那块多宽
const TRY: f32 = 20.0;

fn ending(path: &Path) -> String {
    path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase())
}

/// 正在加的那个：先解出来，再一块一块传，传完让那台做
pub struct Adding {
    ready: Receiver<Result<Vec<u8>, String>>,
    bytes: Vec<u8>,
    at: usize,
    /// 传到哪个文件夹、叫什么文件
    id: String,
    file: &'static str,
    name: String,
    text: String,
}

/// 在试听的那个：名字（默认的是空）、第几次点的、在放的（还没回来的是 None）、放完了 / 放不了
pub struct Trying {
    name: String,
    turn: u64,
    sound: Option<(Talk, Receiver<Option<String>>)>,
}

/// 那台要的：.gguf 原样，别的解成 WAV
fn prepare(path: &Path) -> Result<Vec<u8>, String> {
    if ending(path) != "gguf" {
        return clip(path);
    }
    let size = std::fs::metadata(path).map_err(|e| format!("打不开：{e}"))?.len();
    if size > 64 << 20 {
        return Err("这么大的不会是音色文件（一般不到 1 MB）".into());
    }
    std::fs::read(path).map_err(|e| format!("打不开：{e}"))
}

/// 录音、视频里的声音：单声道，太长的取中间一段
fn clip(path: &Path) -> Result<Vec<u8>, String> {
    use symphonia::core::errors::Error;
    use symphonia::core::formats::{probe::Hint, TrackType};
    use symphonia::core::io::MediaSourceStream;

    let bad = |e: Error| format!("解不开这个文件里的声音：{e}");
    let file = std::fs::File::open(path).map_err(|e| format!("打不开：{e}"))?;
    let mut hint = Hint::new();
    hint.with_extension(&ending(path));
    let mut format = symphonia::default::get_probe()
        .probe(&hint, MediaSourceStream::new(Box::new(file), Default::default()), Default::default(), Default::default())
        .map_err(bad)?;
    let track = format.default_track(TrackType::Audio).ok_or("这个文件里没有声音")?;
    let id = track.id;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("这个文件里没有声音")?;
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(params, &Default::default()).map_err(bad)?;
    let (mut rate, mut mono, mut part) = (0, Vec::<i16>::new(), Vec::<f32>::new());
    // 后面坏了的，用前面解出来的
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != id {
            continue;
        }
        let Ok(sound) = decoder.decode(&packet) else { continue };
        let (now, n) = (sound.spec().rate() as usize, sound.spec().channels().count().max(1));
        if rate != 0 && now != rate {
            break;
        }
        rate = now;
        sound.copy_to_vec_interleaved(&mut part);
        mono.extend(part.chunks_exact(n).map(|c| (c.iter().sum::<f32>() / n as f32 * 32767.0) as i16));
        if mono.len() > SCAN * rate {
            break;
        }
    }
    if mono.is_empty() {
        return Err("这个文件里没解出声音".into());
    }
    if mono.len() < LEAST * rate {
        return Err(format!("太短了：至少要 {LEAST} 秒，8～15 秒最好"));
    }
    let keep = mono.len().min(KEEP * rate);
    let from = (mono.len() - keep) / 2;
    Ok(wav(&mono[from..from + keep], rate as u32))
}

fn wav(pcm: &[i16], rate: u32) -> Vec<u8> {
    let size = pcm.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + size as usize);
    out.extend(b"RIFF");
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1, 0, 1, 0]);
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    out.extend(pcm.iter().flat_map(|v| v.to_le_bytes()));
    out
}

/// 名字能不能用（和那台的规矩一样，早点说）
fn named(name: &str) -> Result<(), &'static str> {
    match () {
        _ if name.is_empty() => Err("给它起个名字"),
        _ if name.chars().count() > 40 => Err("名字太长了，最多 40 个字"),
        _ if name.starts_with('.') || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) => Err("名字里不能有 \\ / : * ? \" < > |，也不能以点开头"),
        _ => Ok(()),
    }
}

/// 一排能选、能先听的：每个多宽折一行，回 (左, 上)。用在这页和选在线服务的音色（abilities.rs）
fn flow(widths: &[f32], w: f32) -> Vec<(f32, f32)> {
    let (mut x, mut y) = (0.0, 0.0);
    let place = |lw: &f32| {
        if x > 0.0 && x + lw > w {
            (x, y) = (0.0, y + 34.0);
        }
        let at = (x, y);
        x += lw + 6.0;
        at
    };
    widths.iter().map(place).collect()
}

/// 本地语音自带的，叫法、先后同 Friday
const BUILT_IN: [(&str, &str); 5] = [("", "默认女声"), ("young-male", "青年男声"), ("calm-male", "沉稳男声"), ("gentle-female", "温柔女声"), ("lively-female", "活泼女声")];

/// 能选的：默认之外的。自带的在前，自己加的照原来的先后
fn voices(speech: &Value) -> Vec<String> {
    let mut all: Vec<String> = speech["voices"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).filter(|v| *v != "default").map(str::to_string).collect();
    all.sort_by_key(|v| BUILT_IN.iter().position(|b| b.0 == v).unwrap_or(BUILT_IN.len()));
    all
}

/// 给人看的叫法；自己加的就是它的名字
fn title(voice: &str) -> &str {
    BUILT_IN.iter().find(|b| b.0 == voice).map_or(voice, |b| b.1)
}

impl Aide {
    fn mine(&self, name: &str) -> bool {
        self.speech()["userVoices"].as_array().is_some_and(|l| l.iter().any(|v| v == name))
    }

    pub fn has_speech(&self) -> bool {
        self.speech()["installedVersion"].as_str().is_some_and(|v| !v.is_empty())
    }

    /// 传下一块；传完了让它做
    pub fn send_voice(&mut self, path: Option<&str>) {
        let Some(a) = self.adding.as_mut() else { return };
        if let Some(path) = path {
            let params = json!({ "path": path, "name": a.name, "text": a.text });
            return self.ask("powers.importVoice", params, Ask::VoiceAdd);
        }
        let end = (a.at + CHUNK).min(a.bytes.len());
        let params = json!({ "uploadID": a.id, "name": a.file, "offset": a.at, "data": BASE64_STANDARD.encode(&a.bytes[a.at..end]), "last": end == a.bytes.len() });
        a.at = end;
        self.ask("file.upload", params, Ask::VoicePut);
    }
}

impl State {
    /// 在加的那个走到哪了
    pub fn follow_timbre(&mut self) {
        self.follow_trying();
        if let Some(Ok(done)) = self.aide.adding.as_ref().map(|a| a.ready.try_recv()) {
            match done {
                Ok(bytes) => {
                    self.aide.adding.as_mut().unwrap().bytes = bytes;
                    self.aide.send_voice(None);
                }
                Err(e) => self.aide.added = Some(Err(e)),
            }
        }
        let Some(done) = self.aide.added.take() else { return };
        if self.aide.adding.take().is_none() {
            return; // 不要了的
        }
        let here = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Timbre(_)));
        match done {
            Ok(name) => {
                if self.aide.order("换声音", "assistant.settings.update", json!({ "voice": name })) {
                    self.say(format!("加好了，以后用「{name}」念"));
                }
                if here {
                    self.back_to_list();
                }
            }
            Err(e) if !here => self.say(format!("声音没加成：{e}")),
            Err(e) => self.brain.page_error = e,
        }
    }

    /// 试听的那句回来了就放，放完了、走开了就收
    fn follow_trying(&mut self) {
        let here = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::AideSettings | Kind::Abilities { .. }));
        let Some(t) = self.aide.trying.as_mut().filter(|_| here) else {
            self.aide.trying = None;
            return;
        };
        if let Some((_, result)) = self.aide.tried.take().filter(|r| r.0 == t.turn) {
            let why = match result {
                Ok(v) => {
                    let pcm = crate::proto::bytes(&v["pcm"]);
                    let pcm = voice::retimed(&pcm, v["sampleRate"].as_u64().map_or(voice::SAID, |r| r as u32));
                    let ((tx, over), proxy) = (channel(), self.proxy.clone());
                    let talk = Talk::start(false, true, false, move |told| {
                        let _ = tx.send(match told {
                            Told::Playing(false) => None,
                            Told::Failed(why) => Some(why),
                            _ => return,
                        });
                        let _ = proxy.send_event(UserEvent::Wake);
                    });
                    talk.play(&pcm);
                    t.sound = Some((talk, over));
                    return;
                }
                Err((-32601, _)) => "那台的助手程序太旧，还不能试听".into(),
                Err((_, e)) => format!("没念成：{e}"),
            };
            self.aide.trying = None;
            return self.say(why);
        }
        if let Some(Ok(why)) = t.sound.as_ref().map(|s| s.1.try_recv()) {
            self.aide.trying = None;
            if let Some(why) = why {
                self.say(why);
            }
        }
    }

    /// 选好了、拖进来了一个文件：填名字
    pub fn new_timbre(&mut self, path: PathBuf) {
        if !matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::AideSettings | Kind::Timbre(_))) || !self.aide.has_speech() || self.aide.adding.is_some() {
            return;
        }
        if !KINDS.contains(&ending(&path).as_str()) {
            return self.say("要录音、视频，或者 .gguf 音色文件".into());
        }
        self.brain.page_error.clear();
        let name = path.file_stem().map_or(String::new(), |n| n.to_string_lossy().chars().take(40).collect());
        let mut p = Page::new(Kind::Timbre(path));
        p.fields = (0..2).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        p.fields[0].set(&name);
        self.sheet(p);
    }

    pub fn save_timbre(&mut self) {
        let Some(Page { kind: Kind::Timbre(path), fields, .. }) = self.page.as_ref().filter(|_| self.aide.adding.is_none()) else { return };
        let (path, name, text) = (path.clone(), fields[0].text.trim().to_string(), fields[1].text.trim().to_string());
        let taken = voices(self.aide.speech()).contains(&name);
        if let Err(e) = named(&name).and(if taken { Err("已经有叫这个的了，换个名字") } else { Ok(()) }) {
            self.brain.page_error = e.into();
            return;
        }
        self.brain.page_error.clear();
        if !self.aide.connected() {
            return self.aide.put_off();
        }
        let file = if ending(&path) == "gguf" { "voice.gguf" } else { "audio.wav" };
        let (tx, ready) = channel();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = tx.send(prepare(&path));
            let _ = proxy.send_event(UserEvent::Wake);
        });
        self.aide.adding = Some(Adding { ready, bytes: Vec::new(), at: 0, id: proto::new_id(), file, name, text });
    }

    /// 听一句，正在听的就停
    pub fn try_voice(&mut self, method: &str, key: &str, name: String) {
        if self.aide.trying.take().is_some_and(|t| t.name == name) {
            return;
        }
        if self.aide.on_call() {
            return self.say("正在和它说话，挂断了再试听".into());
        }
        if !self.aide.connected() {
            return self.aide.put_off();
        }
        self.reading = None;
        self.aide.tries += 1;
        let turn = self.aide.tries;
        self.aide.ask(method, json!({ key: name }), Ask::VoiceTry(turn));
        self.aide.trying = Some(Trying { name, turn, sound: None });
    }

    /// 一排声音画出来多高
    pub fn chips_height(&mut self, names: &[&str], w: f32) -> f32 {
        let widths: Vec<f32> = names.iter().map(|n| self.chip_w(n)).collect();
        flow(&widths, w).last().map_or(0.0, |p| p.1 + 34.0)
    }

    fn chip_w(&mut self, name: &str) -> f32 {
        self.text.label(name, 13.0, false, None).1 + 22.0 + TRY
    }

    /// 一排声音：点名字选它，点前面的小三角先听。all：试听时叫的名字、写的字
    #[allow(clippy::too_many_arguments)]
    pub fn draw_chips(&mut self, all: &[(&str, &str)], chosen: Option<usize>, [x, y, w]: [f32; 3], pick: fn(usize) -> Hit, hear: fn(usize) -> Hit, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let widths: Vec<f32> = all.iter().map(|a| self.chip_w(a.1)).collect();
        let spots = flow(&widths, w);
        for (i, ((key, name), (dx, dy))) in all.iter().zip(&spots).enumerate() {
            let r = [x + dx, y + dy, widths[i], 28.0];
            if r[1] + r[3] < clip[1] || r[1] > clip[3] {
                continue;
            }
            quads.push(Quad::fill(r, if chosen == Some(i) { look::TINT } else { look::FILL2 }, 6.0, clip));
            self.hit_in(r, clip, pick(i));
            self.picked(crate::bones::clip_rect(r, clip), chosen == Some(i));
            self.name(name, crate::bones::clip_rect(r, clip), None);
            let ear = [r[0], r[1], TRY + 8.0, 28.0];
            if self.over(ear) {
                quads.push(Quad::fill(ear, look::FILL3, 6.0, clip));
            }
            self.hit_in(ear, clip, hear(i));
            let trying = self.aide.trying.as_ref().filter(|t| t.name == *key).map(|t| t.sound.is_some());
            self.name(if trying.is_some() { "停下" } else { "试听" }, crate::bones::clip_rect(ear, clip), None);
            let sign = match trying {
                None => Some(Icon::Play),
                Some(false) => None,
                _ => Some(Icon::Stop),
            };
            match sign {
                Some(icon) => self.text.push(Src::Icon(icon, 13), r[0] + 8.0, r[1] + 7.5, clip, look::SOFT),
                None => _ = self.words("…", 10.0, false, r[0] + 11.0, r[1] + 8.0, TRY, clip, look::SOFT),
            }
            self.words(name, 13.0, false, r[0] + 11.0 + TRY, r[1] + 5.0, r[2], clip, look::INK);
        }
        y + spots.last().map_or(0.0, |p| p.1 + 34.0)
    }

    pub fn press_timbre(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::AddVoice => {
                // 测试时代替系统的选文件窗口
                if let Some(file) = std::env::var_os("EDITH_PICK") {
                    self.new_timbre(file.into());
                    return true;
                }
                let dialog = rfd::AsyncFileDialog::new().set_title("选一段录音，或者音色文件").add_filter("录音、视频、音色", &KINDS).set_parent(&*self.window);
                let (picked, proxy) = (dialog.pick_file(), self.proxy.clone());
                std::thread::spawn(move || {
                    if let Some(file) = pollster::block_on(picked) {
                        let _ = proxy.send_event(UserEvent::Voice(file.path().to_path_buf()));
                    }
                });
            }
            Hit::PickVoice(i) => {
                let name = i.checked_sub(1).and_then(|i| voices(self.aide.speech()).get(i).cloned()).unwrap_or_default();
                self.aide.tell("换声音", "assistant.settings.update", json!({ "voice": name }));
            }
            Hit::TryVoice(i) => {
                let name = i.checked_sub(1).and_then(|i| voices(self.aide.speech()).get(i).cloned()).unwrap_or_default();
                self.try_voice("powers.tryVoice", "name", name);
            }
            Hit::DropVoice(i) => {
                if let Some(name) = voices(self.aide.speech()).get(i).filter(|n| self.aide.mine(n)).cloned() {
                    self.aide.tell("删声音", "powers.deleteVoice", json!({ "name": name }));
                    self.aide.tell("换声音", "assistant.settings.update", json!({ "voice": "" }));
                }
            }
            _ => return false,
        }
        true
    }

    /// 语音那段下面：用哪个声音念。回画到哪了
    pub fn draw_voices(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        if !self.aide.has_speech() {
            return y;
        }
        let all = voices(self.aide.speech());
        let now = self.aide.state["config"]["voice"].as_str().unwrap_or("").to_string();
        let at = all.iter().position(|v| *v == now);
        let mut buttons = vec![("加一个", look::FILL2, Hit::AddVoice)];
        if let Some(i) = at.filter(|_| self.aide.mine(&now)) {
            buttons.insert(0, ("删掉选着的", look::FILL2, Hit::DropVoice(i)));
        }
        let left = self.buttons(x + w, y, &buttons, clip, quads);
        self.words("用哪个声音念，点小三角先听听。能加自己的：一段录音就行", 12.5, false, x, y + 6.0, left - x - 12.0, clip, look::DIM);
        y += 38.0;
        let list: Vec<(&str, &str)> = std::iter::once("").chain(all.iter().map(String::as_str)).map(|v| (v, title(v))).collect();
        self.draw_chips(&list, Some(at.map_or(0, |i| i + 1)), [x, y, w], Hit::PickVoice, Hit::TryVoice, clip, quads) + 6.0
    }

    pub fn voice_name(&self, i: usize) -> Option<String> {
        voices(self.aide.speech()).get(i).cloned()
    }

    pub fn draw_timbre(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Timbre(path)) = self.page.as_ref().map(|p| &p.kind) else { return };
        let made = ending(path) == "gguf";
        let file = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let note = if made { "别处做好的音色，直接导入" } else { "照这段录音学它的声音，在那台机器上做。只有一个人、安静的 8～15 秒最好；长的取中间 15 秒" };
        let (x, w, mut y) = self.draw_head(area, 640.0, "加一个声音", note, quads);
        self.words(&file, 13.0, false, x, y, w, NO_CLIP, look::DIM);
        y += 28.0;
        self.words("名字", 13.0, false, x, y + 9.0, 60.0, NO_CLIP, look::SOFT);
        self.draw_field(0, [x + 60.0, y, w - 60.0, 36.0], "", NO_CLIP, quads);
        y += 46.0;
        if !made {
            self.words("说的话", 13.0, false, x, y + 9.0, 60.0, NO_CLIP, look::SOFT);
            self.draw_field(1, [x + 60.0, y, w - 60.0, 36.0], "录音里说了什么；空着它自己听", NO_CLIP, quads);
            y += 46.0;
            self.words("别人的声音，先问过本人", 12.0, false, x + 60.0, y - 2.0, w - 60.0, NO_CLIP, look::FAINT);
            y += 26.0;
        }
        if self.aide.adding.is_some() {
            let line = if self.aide.adding.as_ref().is_some_and(|a| a.at > 0 && a.at == a.bytes.len()) { "那台正在做，头一回要先把本地语音跑起来，等一会儿…" } else { "正在传过去…" };
            self.words(line, 13.0, false, x, y + 10.0, w - 80.0, NO_CLIP, look::DIM);
            self.buttons(x + w, y + 4.0, &[("不要了", look::FILL2, Hit::BackToList)], NO_CLIP, quads);
        } else {
            self.draw_save(x, y + 4.0, w, quads);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_middle_of_a_recording() {
        let dir = std::env::temp_dir().join(format!("timbre-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("长.wav");
        // 20 秒：每秒的数是第几秒
        let pcm: Vec<i16> = (0..20 * 8000).map(|i| (i / 8000 * 100) as i16).collect();
        std::fs::write(&path, wav(&pcm, 8000)).unwrap();
        let out = clip(&path).unwrap();
        assert_eq!(out.len(), 44 + 15 * 8000 * 2);
        let first = i16::from_le_bytes([out[44], out[45]]);
        assert!((195..=200).contains(&first), "{first}"); // 从第 2.5 秒开始
        std::fs::write(&path, wav(&pcm[..16000], 8000)).unwrap();
        assert!(clip(&path).unwrap_err().contains("太短"));
        std::fs::write(&path, b"not audio at all").unwrap();
        assert!(clip(&path).unwrap_err().contains("解不开"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_and_lists() {
        assert!(named("小王").is_ok());
        for bad in ["", ".x", "a/b", "a:b"] {
            assert!(named(bad).is_err(), "{bad}");
        }
        let all = voices(&json!({ "voices": ["calm-male", "default", "小王", "young-male", "a"] }));
        assert_eq!(all, ["young-male", "calm-male", "小王", "a"]);
        assert_eq!((title(""), title(&all[0]), title("小王")), ("默认女声", "青年男声", "小王"));
    }
}
