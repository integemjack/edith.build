//! 输入框的语音输入：点「语音」（或按 ⌘D）开始说，字边说边写进输入框，再点一下停；按住 ⌘D 说，松开就停（keys.rs）。
//! 听写在大脑那台做（edith-friday 接本地语音），走助手那条连接；这边只管麦克风和把字写到哪。

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, channel};

use base64::prelude::*;
use serde_json::json;

use crate::aide::Ask;
use crate::voice::{HEARD, Talk, Told};
use crate::windows::Post;
use crate::{Opts, State, UserEvent};

#[derive(Default)]
pub struct Dictation {
    /// 在哪段会话里开的：换走了就不写了
    of: Option<String>,
    talk: Option<Talk>,
    told: Option<Receiver<String>>,
    /// 说完了，等最后一句
    finishing: bool,
    /// 到现在听到的、还没写进去
    heard: String,
    fresh: bool,
    spot: Spot,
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
        self.retry_aide();
        let spot = Spot { from: self.composer.cursor, to: self.composer.cursor, text: self.composer.text.clone(), ..Default::default() };
        self.aide.dictated = None;
        self.dictation = Some(Dictation { of: self.brain.current().map(str::to_string), spot, ..Default::default() });
    }

    pub fn finish_dictation(&mut self) {
        match &mut self.dictation {
            Some(d) if d.talk.is_some() => {
                (d.talk, d.told, d.finishing) = (None, None, true);
                self.aide.ask("voice.dictateStop", json!({}), Ask::Dictate);
            }
            Some(d) if !d.finishing => self.dictation = None,
            _ => {}
        }
    }

    /// 不要了：写进去的留着
    pub fn drop_dictation(&mut self) {
        if self.dictation.take().is_some_and(|d| d.talk.is_some() || d.finishing) {
            self.aide.ask("voice.dictateStop", json!({ "cancel": true }), Ask::Dictate);
        }
    }

    /// 输入框下面那个按钮写什么
    pub fn dictating(&self) -> &'static str {
        match &self.dictation {
            None => "语音",
            Some(d) if d.finishing => "正在认最后一句…",
            Some(d) if d.talk.is_none() => "正在打开…",
            Some(_) if self.talking_held() => "● 在听，松开就停",
            Some(_) => "● 在听，点一下停",
        }
    }

    pub fn follow_dictation(&mut self, o: &Opts) {
        let news = self.aide.dictated.take();
        let Some(d) = &mut self.dictation else { return };
        if d.of.as_deref() != self.brain.current() {
            return self.drop_dictation();
        }
        if let Some(why) = d.told.as_ref().and_then(|t| t.try_recv().ok()) {
            self.drop_dictation();
            return self.say(why);
        }
        if d.talk.is_none() && !d.finishing {
            if self.aide.connected() {
                self.aide.ask("voice.dictate", json!({ "sampleRate": HEARD }), Ask::Dictate);
                let (talk, told) = listen(self.aide.sender(), self.proxy.clone(), None);
                (d.talk, d.told) = (talk, Some(told));
            } else if self.aide.sender().is_none() && !self.aide.status.is_empty() {
                let why = if self.aide.missing { "语音输入要用助手那份程序：点左上角「助手」装上".into() } else { self.aide.status.clone() };
                self.dictation = None;
                return self.say(why);
            } else {
                self.reach_aide(o);
            }
            return;
        }
        let mut over = None;
        if let Some(v) = news {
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
        if let Some(why) = over {
            self.dictation = None;
            if why.contains("没装本地语音") {
                self.say("还没装本地语音：点左上角「助手」，在它的设置里装上".into());
            } else if !why.is_empty() {
                self.say(format!("语音输入停了：{why}"));
            }
        }
    }
}

/// 开麦克风，听到的交给那头；level 记现在多响
pub fn listen(sender: Option<crate::proto::Sender>, post: Post, level: Option<Arc<AtomicU32>>) -> (Option<Talk>, Receiver<String>) {
    let (tx, rx) = channel();
    let talk = sender.map(|sender| {
        Talk::start(true, false, move |told| match told {
            Told::Heard(pcm) => {
                if let Some(level) = &level {
                    level.store(crate::print::loud(pcm).to_bits(), Relaxed);
                }
                let bytes: Vec<u8> = pcm.iter().flat_map(|v| v.to_le_bytes()).collect();
                sender.tell("voice.dictateFeed", json!({ "pcm": BASE64_STANDARD.encode(bytes) }));
            }
            Told::Playing(_) | Told::Low => {}
            Told::Failed(why) => {
                let _ = tx.send(why);
                let _ = post.send_event(UserEvent::Wake);
            }
        })
    });
    (talk, rx)
}

#[cfg(test)]
mod tests {
    use super::*;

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
