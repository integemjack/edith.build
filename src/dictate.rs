//! 输入框的语音输入：点「语音」（或按 ⌘D）开始说，字边说边写进输入框，再点一下停；按住 ⌘D 说，松开就停（keys.rs）。
//! 先用系统自带的识别（ear.rs），就在这台机器上认；没有的在大脑那台做（edith-friday 接本地语音），
//! 走助手那条连接（助手开没开都行，缺了见 fitting.rs）。这边只管麦克风和把字写到哪。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::sync::mpsc::{Receiver, channel};

use base64::prelude::*;
use serde_json::json;

use crate::aide::Ask;
use crate::ear::{Ear, Said};
use crate::gfx::{Quad, rgba};
use crate::look;
use crate::voice::{HEARD, Talk, Told};
use crate::windows::Post;
use crate::fitting::{self, Need};
use crate::{Opts, State, UserEvent};

#[derive(Default)]
pub struct Dictation {
    /// 在哪段会话里开的：换走了就不写了
    of: Option<String>,
    /// 用的是系统自带的：它听到的从后面这个来
    ear: Option<(Arc<Ear>, Receiver<Said>)>,
    /// 走大脑那台的：已经叫它听了
    asked: bool,
    talk: Option<Talk>,
    told: Option<Receiver<String>>,
    sound: Arc<Mutex<Sound>>,
    /// 系统自带的为什么不行
    why: String,
    /// 说过一声麦克风没声音了
    dead: bool,
    wave: Arc<Mutex<Wave>>,
    /// 说完了，等最后一句
    finishing: Option<Instant>,
    /// 到现在听到的、还没写进去
    heard: String,
    fresh: bool,
    spot: Spot,
}

/// 听到的声音交给谁。一个字都还没出来时留着：换一个来听的话，从头给它，说过的不用再说
struct Sound {
    to: Option<Box<dyn Fn(&[i16]) + Send>>,
    kept: Option<Vec<i16>>,
    /// 一共多久、说了多久（采样）、最响的
    long: usize,
    spoke: usize,
    top: u16,
}

impl Default for Sound {
    fn default() -> Sound {
        Sound { to: None, kept: Some(Vec::new()), long: 0, spoke: 0, top: 0 }
    }
}

impl Sound {
    /// 最多留一分钟
    const MOST: usize = HEARD as usize * 60;

    fn hear(&mut self, pcm: &[i16]) {
        self.long += pcm.len();
        self.spoke += if crate::print::loud(pcm) > 0.05 { pcm.len() } else { 0 };
        self.top = pcm.iter().fold(self.top, |top, v| top.max(v.unsigned_abs()));
        if let Some(kept) = self.kept.as_mut().filter(|kept| kept.len() < Self::MOST) {
            kept.extend(pcm);
        }
        self.to.iter().for_each(|to| to(pcm));
    }

    /// 换成它听：前面的先给它，一次一秒
    fn hand(&mut self, to: impl Fn(&[i16]) + Send + 'static) {
        self.kept.iter().flat_map(|kept| kept.chunks(HEARD as usize)).for_each(&to);
        self.to = Some(Box::new(to));
    }

    /// 说了话（碰一下麦克风不算）
    fn said(&self) -> bool {
        self.spoke > HEARD as usize / 3
    }

    /// 开了好一会儿，一点声音都没有：静音了、不让用、选错了麦克风
    fn dead(&self) -> bool {
        self.long > HEARD as usize * 6 && self.top < 16
    }
}

/// 说完以后，系统的识别最多再等这么久：来过字的，从最后一次来字算起；还一个字没有的（它可能刚在起来）
const TAIL: Duration = Duration::from_secs(4);
const FIRST: Duration = Duration::from_secs(14);

/// 一根音波代表多久、占多宽（粗 3，隔 2）
const STEP: Duration = Duration::from_millis(60);
const PITCH: f32 = 5.0;
/// 音波图最宽
pub const WAVE: f32 = 150.0;

/// 最近这几秒多响，新的在后
pub struct Wave {
    bars: VecDeque<f32>,
    /// 正在攒的那根：这一小段里最响的
    now: f32,
    since: Instant,
    heard: Instant,
}

impl Default for Wave {
    fn default() -> Wave {
        Wave { bars: VecDeque::new(), now: 0.0, since: Instant::now(), heard: Instant::now() }
    }
}

impl Wave {
    pub fn hear(&mut self, level: f32, at: Instant) {
        self.heard = at;
        self.go(level, at);
    }

    fn go(&mut self, level: f32, at: Instant) {
        self.now = self.now.max(level);
        while at.saturating_duration_since(self.since) >= STEP {
            self.since += STEP;
            self.bars.push_back(self.now);
            self.now = level;
        }
        while self.bars.len() > (WAVE / PITCH) as usize + 1 {
            self.bars.pop_front();
        }
    }
}

/// 听到的字写在输入框的哪里
#[derive(Default)]
struct Spot {
    from: usize,
    to: usize,
    /// 写完时输入框的样子：不一样就是人改过，之后听到的从光标处接着写
    text: String,
    /// 改之前已经写进去的，不再写
    skip: usize,
    wrote: usize,
}

impl Spot {
    /// 换掉哪一段、写成什么
    fn put(&mut self, text: &str, cursor: usize, heard: &str) -> (std::ops::Range<usize>, String) {
        if text != self.text {
            (self.from, self.to, self.skip) = (cursor, cursor, self.wrote);
        }
        self.wrote = heard.chars().count();
        let new: String = heard.chars().skip(self.skip).collect();
        let old = self.from..self.to;
        self.to = self.from + new.len();
        self.text = format!("{}{new}{}", &text[..old.start], &text[old.end..]);
        (old, new)
    }
}

impl Dictation {
    /// 麦克风开着了
    pub fn listening(&self) -> bool {
        self.talk.is_some()
    }

    /// 音波从头开始，跟着听到的动
    fn waving(&self) -> impl Fn(f32) + Send + 'static {
        let wave = self.wave.clone();
        *wave.lock().unwrap() = Wave::default();
        move |level| wave.lock().unwrap().hear(level, Instant::now())
    }

    fn open(&mut self, post: Post) {
        let sound = self.sound.clone();
        let (talk, told) = listen(post, self.waving(), move |pcm| sound.lock().unwrap().hear(pcm));
        (self.talk, self.told) = (Some(talk), Some(told));
    }
}

impl State {
    /// 开始，或者说完了
    pub fn dictate(&mut self) {
        if self.aide.on_call() {
            return self.say("正在和助手说话，挂断了再用".into());
        }
        if self.dictation.is_some() {
            return self.finish_dictation();
        }
        let (tx, rx) = channel();
        let post = self.proxy.clone();
        let ear = Ear::new(Box::new(move |said| {
            let _ = tx.send(said);
            let _ = post.send_event(UserEvent::Wake);
        }));
        if ear.is_some() {
            self.tell_who_hears();
        }
        self.dictate_with(ear.map(|ear| (Arc::new(ear), rx)));
    }

    /// macOS 头一回系统会问一声；Windows 上的不问，说一声录音去哪了
    pub fn tell_who_hears(&mut self) {
        if cfg!(windows) && !self.kept.borrow().offered("ear") {
            self.kept.borrow_mut().offer(vec!["ear".into()]);
            self.say("说的话由微软的服务器认成字（Windows 自带的 Edge）".into());
        }
    }

    /// ear：系统自带的；没有的走大脑那台
    pub fn dictate_with(&mut self, ear: Option<(Arc<Ear>, Receiver<Said>)>) {
        if ear.is_none() && !self.brain_hears() {
            return;
        }
        let spot = Spot { from: self.composer.cursor, to: self.composer.cursor, text: self.composer.text.clone(), ..Default::default() };
        self.aide.dictated = None;
        self.dictation = Some(Dictation { of: self.brain.current().map(str::to_string), ear, spot, ..Default::default() });
    }

    /// 走大脑那台：正装着的等它；答应过用在线的，装着也能说
    fn brain_hears(&mut self) -> bool {
        if self.fitting.is_some() && self.kept.borrow().ears().is_empty() {
            self.want(Need::Voice);
            return false;
        }
        self.retry_aide();
        true
    }

    /// 系统自带的不行，一个字都没出来：换大脑那台听，麦克风接着开着，说过的从头给它
    fn turn_to_brain(&mut self, why: String) {
        if !self.brain_hears() {
            return self.drop_dictation();
        }
        self.aide.dictated = None;
        if let Some(d) = &mut self.dictation {
            crate::proto::mark(|| format!("系统的听不了：{why}"));
            (d.ear, d.why) = (None, why);
            d.sound.lock().unwrap().to = None;
        }
    }

    pub fn finish_dictation(&mut self) {
        match &mut self.dictation {
            Some(d) if d.talk.is_some() => {
                (d.talk, d.told, d.finishing) = (None, None, Some(Instant::now()));
                match &d.ear {
                    Some((ear, _)) => ear.finish(),
                    None if d.asked => self.aide.ask("voice.dictateStop", json!({}), Ask::Dictate),
                    None => {} // 还没接上：接上了，说过的都给了它再停
                }
            }
            Some(d) if d.finishing.is_none() => self.dictation = None,
            _ => {}
        }
    }

    /// 不要了：写进去的留着
    pub fn drop_dictation(&mut self) {
        if self.dictation.take().is_some_and(|d| d.asked) {
            self.aide.ask("voice.dictateStop", json!({ "cancel": true }), Ask::Dictate);
        }
    }

    /// 语音按钮的说明
    pub fn dictating(&self) -> &'static str {
        match &self.dictation {
            None => "语音",
            Some(d) if d.finishing.is_some() => "正在认最后一句…",
            Some(d) if d.talk.is_none() => "正在打开…",
            Some(_) if self.talking_held() => "● 在听，松开就停",
            Some(_) => "● 在听，点一下停",
        }
    }

    /// 正在听的那条音波（aide：跟助手说着话的）
    pub fn wave(&self, aide: bool) -> Option<Arc<Mutex<Wave>>> {
        if aide { self.aide.on_call().then(|| self.aide.wave.clone()) } else { self.dictation.as_ref().filter(|d| d.listening()).map(|d| d.wave.clone()) }
    }

    /// 跟着说话滚的音波：新的从右边出来，往左走
    pub fn draw_wave(&mut self, wave: &Mutex<Wave>, [x, y, w, h]: [f32; 4], quads: &mut Vec<Quad>) {
        // 一秒三十帧就够顺；一直画的话读屏软件问什么都排不上。盖着的不画
        if !self.covered {
            self.wake_by(Instant::now() + Duration::from_millis(33));
        }
        let mut wave = wave.lock().unwrap();
        // 助手在说的时候不听：接着滚，是平的
        if wave.heard.elapsed() > STEP * 3 {
            wave.go(0.0, Instant::now());
        }
        let slid = (wave.since.elapsed().as_secs_f32() / STEP.as_secs_f32()).min(1.0);
        for (i, level) in wave.bars.iter().rev().enumerate() {
            let left = x + w - 3.0 - (i as f32 + slid) * PITCH;
            if left < x {
                break;
            }
            // 轻的也看得出：开方
            let high = 3.0 + (h - 3.0) * level.sqrt();
            // 快出去的淡下去
            let faint = ((left - x) / 24.0).min(1.0);
            quads.push(Quad::new(left, y + (h - high) / 2.0, 3.0, high, rgba(look::RED, 0.85 * faint), 1.5, [x, y, x + w, y + h]));
        }
    }

    pub fn follow_dictation(&mut self, o: &Opts) {
        let Some(d) = &mut self.dictation else { return };
        let news = self.aide.dictated.take();
        if d.of.as_deref() != self.brain.current() {
            return self.drop_dictation();
        }
        if let Some(why) = d.told.as_ref().and_then(|t| t.try_recv().ok()) {
            self.drop_dictation();
            return self.say(why);
        }
        if !d.dead && d.talk.is_some() && d.sound.lock().unwrap().dead() {
            d.dead = true;
            return self.say("麦克风一直没有声音：看看是不是静音了、系统设置里选的是不是它、让不让 EDITH 用".into());
        }
        let (mut over, mut by, mut due, mut ready) = (None, String::new(), None, None);
        if let Some((ear, said)) = &d.ear {
            for said in said.try_iter() {
                match said {
                    Said::Ready => ready = Some(ear.clone()),
                    Said::Text(text) => {
                        (d.fresh, d.heard) = (true, text);
                        d.sound.lock().unwrap().kept = None;
                        d.finishing = d.finishing.map(|_| Instant::now());
                    }
                    Said::Over(why) => over = Some(why.unwrap_or_default()),
                }
            }
            if let Some(ear) = ready {
                d.sound.lock().unwrap().to = Some(Box::new(move |pcm| ear.hear(pcm)));
                d.open(self.proxy.clone());
            }
            // 最后几个字迟迟不来的不等了
            match d.finishing.map(|at| at + if d.heard.is_empty() { FIRST } else { TAIL }) {
                Some(at) if over.is_none() && at <= Instant::now() => over = Some(if d.heard.is_empty() { "没听出来".into() } else { String::new() }),
                Some(at) => due = Some(at),
                None => {}
            }
            // 一个字都没听出来就不行了
            let hopeless = d.heard.is_empty() && (d.finishing.is_none() || d.sound.lock().unwrap().said());
            if let Some(why) = over.take_if(|why| !why.is_empty() && hopeless) {
                self.turn_to_brain(why);
                return self.follow_dictation(o);
            }
        } else if !d.asked {
            if self.aide.connected() {
                let Some(sender) = self.aide.sender() else { return };
                self.aide.ask("voice.dictate", json!({ "sampleRate": HEARD, "online": self.kept.borrow().ears() }), Ask::Dictate);
                let mut sound = d.sound.lock().unwrap();
                sound.hand(feed(sender));
                sound.kept = None;
                drop(sound);
                d.asked = true;
                match d.finishing {
                    Some(_) => self.aide.ask("voice.dictateStop", json!({}), Ask::Dictate),
                    None if d.talk.is_none() => d.open(self.proxy.clone()),
                    None => {}
                }
            } else if self.aide.sender().is_none() && !self.aide.status.is_empty() {
                let why = std::mem::take(&mut d.why);
                self.dictation = None;
                return if self.aide.missing { self.want(Need::Listen(String::new(), why)) } else { self.say(self.aide.status.clone()) };
            } else {
                self.reach_aide(o);
            }
            return;
        }
        if let Some(v) = news.filter(|_| d.ear.is_none()) {
            by = v["online"].as_str().unwrap_or("").into();
            if let Some(text) = v["text"].as_str() {
                (d.fresh, d.heard) = (true, text.to_string());
            }
            over = (v["active"] == false).then(|| v["error"].as_str().unwrap_or("").to_string());
        }
        // 正用输入法组字：等上屏了再写
        if d.fresh && (self.composer.preedit.is_none() || over.is_some()) {
            d.fresh = false;
            let (range, new) = d.spot.put(&self.composer.text, self.composer.cursor, &d.heard);
            if self.composer.text[range.clone()] != *new {
                self.composer.splice(range, &new);
                self.relayout_composer();
            }
        }
        due.into_iter().for_each(|at| self.wake_by(at));
        if let Some(why) = over {
            let Some(d) = self.dictation.take() else { return };
            let finishing = d.finishing.is_some();
            if fitting::no_voice(&why) {
                self.want(Need::Listen(by, d.why));
            } else if !why.is_empty() {
                self.say(if finishing { why } else { format!("语音输入停了：{why}") });
            }
        }
    }
}

/// 开麦克风：每一小段有多响告诉 loud，听到的交给 to；麦克风出了毛病从后面这个来
pub fn listen(post: Post, loud: impl Fn(f32) + Send + 'static, to: impl Fn(&[i16]) + Send + 'static) -> (Talk, Receiver<String>) {
    let (tx, rx) = channel();
    let talk = Talk::start(true, false, false, move |told| match told {
        Told::Heard(pcm) => {
            loud(crate::print::loud(pcm));
            to(pcm);
        }
        Told::Playing(_) | Told::Low => {}
        Told::Failed(why) => {
            let _ = tx.send(why);
            let _ = post.send_event(UserEvent::Wake);
        }
    });
    (talk, rx)
}

/// 听到的交给大脑那台
pub fn feed(sender: crate::proto::Sender) -> impl Fn(&[i16]) + Send + 'static {
    move |pcm| {
        let bytes: Vec<u8> = pcm.iter().flat_map(|v| v.to_le_bytes()).collect();
        sender.tell("voice.dictateFeed", json!({ "pcm": BASE64_STANDARD.encode(bytes) }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_takes_over_hears_it_from_the_start() {
        let (tx, rx) = channel();
        let to = |tx: &std::sync::mpsc::Sender<Vec<i16>>| {
            let tx = tx.clone();
            move |pcm: &[i16]| drop(tx.send(pcm.to_vec()))
        };
        let mut s = Sound::default();
        s.to = Some(Box::new(to(&tx)));
        s.hear(&[1, 2]);
        // 前一个不行了，后一个还没接上
        s.to = None;
        s.hear(&[3]);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [vec![1, 2]]);
        s.hand(to(&tx));
        s.kept = None;
        s.hear(&[4]);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [vec![1, 2, 3], vec![4]]);
        // 一直没声音；有人说话
        assert!(!s.dead() && !s.said());
        s.hear(&[2; HEARD as usize * 7]);
        assert!(s.dead() && !s.said());
        s.hear(&[4000; HEARD as usize / 2]);
        assert!(!s.dead() && s.said());
    }

    #[test]
    fn the_wave_scrolls_with_time() {
        let mut w = Wave::default();
        let at = |ms: u64| Duration::from_millis(ms);
        let from = w.since;
        // 一根是这 60 毫秒里最响的
        for (ms, level) in [(20, 0.1), (40, 0.6), (60, 0.2)] {
            w.hear(level, from + at(ms));
        }
        assert_eq!(w.bars, [0.6]);
        w.hear(0.0, from + at(120));
        assert_eq!(w.bars, [0.6, 0.2]);
        // 旧的走掉，不会越攒越多
        for ms in 0..20_000 {
            w.hear(0.3, from + at(120 + ms));
        }
        assert_eq!(w.bars.len(), 31);
    }

    #[test]
    fn writes_what_it_hears_in_place() {
        let mut text = "先看，再改".to_string();
        let mut cursor = "先看".len();
        let mut spot = Spot { from: cursor, to: cursor, text: text.clone(), ..Default::default() };
        let mut hear = |text: &mut String, cursor: &mut usize, heard: &str| {
            let (range, new) = spot.put(text, *cursor, heard);
            *cursor = range.start + new.len();
            text.replace_range(range, &new);
        };
        // 正在说的那句边说边改
        hear(&mut text, &mut cursor, "日子");
        hear(&mut text, &mut cursor, "日志。");
        assert_eq!(text, "先看日志。，再改");
        // 人改过：之前的留着，新听到的写在光标处
        text = "先看日志，再改好".into();
        cursor = text.len();
        hear(&mut text, &mut cursor, "日志。然后");
        hear(&mut text, &mut cursor, "日志。然后提交。");
        assert_eq!(text, "先看日志，再改好然后提交。");
    }
}
