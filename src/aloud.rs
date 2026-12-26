//! 念一条回答：鼠标移到回答上，点下面的「念」，再点一下（或按 Esc）停。
//! 那台用助手的音色分段念（edith-friday 的 voice.read：代码、公式、网址不念），快放完了再要下一段。
//! 那台没装本地语音（或者没有显卡、念不过来）、也没有在线的能念：用这台系统自带的声音（mouth.rs），系统也没有才问装不装。

use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::json;

use crate::aide::Ask;
use crate::brain::{Block, Msg};
use crate::voice::{self, Talk, Told};
use crate::fitting::Need;
use crate::{Opts, State, UserEvent, mouth};

pub struct Reading {
    /// 哪段会话的哪一条：换走了就停
    of: Option<String>,
    msg: String,
    text: String,
    turn: u64,
    /// 要过几段了、一共几段（头一段回来才知道）、在等那台念
    asked: usize,
    parts: usize,
    waiting: bool,
    sound: Option<(Talk, Receiver<Said>)>,
    system: Option<System>,
}

/// 用这台系统自带的声音念
struct System {
    parts: Vec<String>,
    tongue: &'static str,
    /// 系统也念不了时怎么说；空的是问装不装语音
    why: String,
    done: (Sender<Pcm>, Receiver<Pcm>),
}

type Pcm = Result<Vec<u8>, String>;

/// 喇叭那边说的
enum Said {
    Low,
    Over,
    Failed(String),
}

/// 念哪些：最后那段话（前面边干活边说的不念）
pub fn answer(m: &Msg) -> String {
    let from = m.blocks.iter().rposition(|b| matches!(b, Block::Tool(_))).map_or(0, |i| i + 1);
    let last = joined(&m.blocks[from..]);
    if last.is_empty() { joined(&m.blocks) } else { last }
}

/// 这条说的全部
pub fn joined(blocks: &[Block]) -> String {
    let texts: Vec<&str> = blocks.iter().filter_map(|b| if let Block::Text(t) = b { Some(t.trim()) } else { None }).filter(|t| !t.is_empty()).collect();
    texts.join("\n\n")
}

impl Reading {
    /// 换成系统自带的，从头念
    fn by_system(&mut self, why: String) {
        let words = mouth::words(&self.text);
        (self.asked, self.waiting) = (0, false);
        self.system = Some(System { parts: mouth::parts(&words), tongue: mouth::tongue(&words), why, done: channel() });
    }
}

impl State {
    /// 念第几条；正在念它就停
    pub fn read_aloud(&mut self, mi: usize) {
        let Some((id, text)) = self.brain.messages().0.get(mi).map(|m| (m.id.clone(), crate::kin::mentions(&answer(m)).0)) else { return };
        if self.reading.take().is_some_and(|r| r.msg == id) {
            return;
        }
        if self.aide.on_call() {
            return self.say("正在和助手说话，挂断了再念".into());
        }
        self.finish_dictation();
        self.retry_aide();
        self.aide.trying = None;
        self.aide.tries += 1;
        let of = self.brain.current().map(str::to_string);
        self.reading = Some(Reading { of, msg: id, text, turn: self.aide.tries, asked: 0, parts: 1, waiting: false, sound: None, system: None });
    }

    /// 在念这条时按钮上写什么
    pub fn reading_label(&self, id: &str) -> Option<&'static str> {
        let r = self.reading.as_ref().filter(|r| r.msg == id)?;
        Some(if r.sound.is_none() { "正在准备念…" } else { "● 在念，点一下停" })
    }

    pub fn follow_reading(&mut self, o: &Opts) {
        let reply = self.aide.read.take();
        let Some(r) = &mut self.reading else { return };
        if r.of.as_deref() != self.brain.current() || self.aide.on_call() || self.dictation.is_some() || self.aide.trying.is_some() {
            self.reading = None;
            return;
        }
        if r.system.is_none() && r.asked == 0 && !self.aide.connected() {
            if self.aide.sender().is_some() || self.aide.status.is_empty() {
                return self.reach_aide(o);
            }
            r.by_system(if self.aide.missing { String::new() } else { self.aide.status.clone() });
        }
        let got = match &r.system {
            Some(s) => s.done.1.try_recv().ok().map(|pcm| pcm.map(|pcm| (s.parts.len(), pcm)).map_err(|e| (0, e))),
            None => reply.filter(|n| n.0 == r.turn).map(|(_, result)| {
                result.map(|v| {
                    let rate = v["sampleRate"].as_u64().map_or(voice::SAID, |r| r as u32);
                    (v["parts"].as_u64().unwrap_or(1) as usize, voice::retimed(&crate::proto::bytes(&v["pcm"]), rate))
                })
            }),
        };
        match got {
            Some(Ok((parts, pcm))) => {
                (r.waiting, r.parts) = (false, parts);
                let proxy = self.proxy.clone();
                let (talk, _) = r.sound.get_or_insert_with(|| {
                    let (tx, rx) = channel();
                    let talk = Talk::start(false, true, false, move |told| {
                        let _ = tx.send(match told {
                            Told::Low => Said::Low,
                            Told::Playing(false) => Said::Over,
                            Told::Failed(why) => Said::Failed(why),
                            _ => return,
                        });
                        let _ = proxy.send_event(UserEvent::Wake);
                    });
                    (talk, rx)
                });
                talk.play(&pcm);
            }
            // 在线的也没挑、那台太旧：用系统自带的
            Some(Err((_, e))) if r.system.is_none() && e.contains("没有可用的提供方") => r.by_system(String::new()),
            Some(Err((-32601, _))) => r.by_system("那台的助手程序太旧，还不能念".into()),
            Some(Err((_, e))) => {
                let r = self.reading.take().unwrap();
                return match r.system {
                    Some(s) if r.sound.is_none() && s.why.is_empty() => self.want(Need::Voice),
                    Some(s) if r.sound.is_none() => self.say(s.why),
                    _ if e.contains("能念的") => self.say(e),
                    // 后面是说给智能体听的
                    _ => self.say(format!("没念成：{}", e.split("。没有别的").next().unwrap_or(""))),
                };
            }
            None => {}
        }
        if r.system.as_ref().is_some_and(|s| s.parts.is_empty()) {
            self.reading = None;
            return self.say("这条里没有能念的".into());
        }
        let mut more = r.asked == 0;
        while let Some(said) = r.sound.as_ref().and_then(|s| s.1.try_recv().ok()) {
            match said {
                Said::Low => more = true,
                // 下一段还没念好：接着等
                Said::Over if r.waiting || r.asked < r.parts => {}
                Said::Over => {
                    self.reading = None;
                    return;
                }
                Said::Failed(why) => {
                    self.reading = None;
                    return self.say(why);
                }
            }
        }
        if more && !r.waiting && r.asked < r.parts {
            if let Some(s) = &r.system {
                let (words, tongue, done, proxy) = (s.parts[r.asked].clone(), s.tongue, s.done.0.clone(), self.proxy.clone());
                std::thread::spawn(move || {
                    let _ = done.send(mouth::say(&words, tongue, 1.0));
                    let _ = proxy.send_event(UserEvent::Wake);
                });
            } else {
                self.aide.ask("voice.read", json!({ "text": r.text, "part": r.asked, "own": mouth::OWN }), Ask::Read(r.turn));
            }
            (r.waiting, r.asked) = (true, r.asked + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::Tool;

    #[test]
    fn reads_what_was_said_last() {
        let text = |t: &str| Block::Text(t.into());
        let m = |blocks| Msg::new("1".into(), false, blocks);
        assert_eq!(answer(&m(vec![text("我先看看"), Block::Tool(Box::<Tool>::default()), text("好了"), Block::Note("用了 3 秒".into()), text("两处")])), "好了\n\n两处");
        assert_eq!(answer(&m(vec![text("我先看看"), Block::Tool(Box::<Tool>::default())])), "我先看看");
        assert_eq!(answer(&m(vec![Block::Think("嗯".into())])), "");
    }
}
