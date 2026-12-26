//! 听写、念出回答要用的两样（后台程序、本地语音）那台还没有：点麦克风、点「念出来」时弹窗问一句，答应了就装。
//! 都在后台装，进度写在麦克风旁边；不用进助手，也不会把助手打开。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::{Hit, Opts, State};

pub struct Fitting {
    /// 在哪台装：换了机器就不等了（那边照样装完）
    host: String,
    /// 叫它取过一次能装哪些了、叫它装过了、看到它在下了
    looked: bool,
    sent: bool,
    seen: bool,
}

/// 接下来怎么办
#[derive(Debug, PartialEq)]
enum Then {
    Wait,
    Look,
    Install,
    Done,
    /// 在别处按了取消
    Stop,
    Fail(String),
}

impl Fitting {
    fn new(host: &str) -> Fitting {
        Fitting { host: host.into(), looked: false, sent: false, seen: false }
    }

    /// all：那台能装哪些、装得怎么样了。叫它取、叫它装之后，之前报来的不算（调用的人清掉）
    fn next(&mut self, all: &Value) -> Then {
        let said = |v: &Value| v.as_str().filter(|e| !e.is_empty()).map(str::to_string);
        let Some(list) = all["powers"].as_array() else { return Then::Wait };
        let Some(voice) = list.iter().find(|p| p["id"] == "voice") else {
            // 后台程序刚起来，过一会儿才自己去取；取到了没有它，就是这台机器用不了
            return match said(&all["indexError"]) {
                _ if all["refreshing"] == true => Then::Wait,
                _ if !list.is_empty() => Then::Fail("这台机器用不了本地语音".into()),
                _ if !std::mem::replace(&mut self.looked, true) => Then::Look,
                Some(why) => Then::Fail(why),
                None => Then::Wait,
            };
        };
        if voice["status"] == "downloading" {
            self.seen = true;
            Then::Wait
        } else if said(&voice["installedVersion"]).is_some() {
            Then::Done
        } else if !self.seen && !std::mem::replace(&mut self.sent, true) {
            Then::Install
        } else if voice["status"] == "failed" {
            Then::Fail(said(&voice["error"]).unwrap_or("那头没说原因".into()))
        } else {
            Then::Stop
        }
    }
}

impl State {
    /// 缺了：问装不装。正装着就说一声
    pub fn want_voice(&mut self) {
        if self.fitting.is_some() {
            return self.say("语音还在装，好了会说一声".into());
        }
        // 问的时候写上要下多大
        if self.aide.connected() && self.aide.speech().is_null() {
            self.aide.ask("powers.subscribe", json!({}), Ask::Powers);
        }
        self.ask(Hit::FitVoice);
    }

    /// 弹窗里写什么
    pub fn fit_question(&self) -> (String, String) {
        let there = if self.host().is_empty() { "这台".to_string() } else { format!("「{}」", crate::machines::title(self.host())) };
        let size = self.aide.speech()["downloadSizeText"].as_str().filter(|s| !s.is_empty()).map_or(String::new(), |s| format!("，要下 {s}"));
        let what = if self.aide.missing { "后台程序（四十多 MB）和本地语音" } else { "本地语音" };
        ("装上语音？".into(), format!("说话变成字、念出回答都要用它。会在{there}装上{what}{size}，在后台装，好了说一声。不会打开助手。"))
    }

    pub fn fit_voice(&mut self, o: &Opts) {
        if self.aide.absent() {
            self.install_aide(o);
        }
        self.fitting = Some(Fitting::new(self.host()));
    }

    /// 装到哪了（写在麦克风旁边）
    pub fn fitting_note(&self) -> Option<String> {
        self.fitting.as_ref()?;
        let done = self.aide.speech()["progress"].as_f64().filter(|_| self.aide.speech()["status"] == "downloading");
        Some(done.map_or("正在装语音…".into(), |done| format!("正在装语音 {:.0}%", done * 100.0)))
    }

    pub fn follow_fitting(&mut self, o: &Opts) {
        if self.fitting.as_ref().is_some_and(|f| f.host != self.host()) {
            self.fitting = None;
        }
        if self.fitting.is_none() || self.aide.installing.is_some() {
            return;
        }
        if self.aide.missing || !self.aide.connected() && self.aide.sender().is_none() && !self.aide.status.is_empty() {
            self.fitting = None;
            return self.say(self.aide.status.clone());
        }
        if !self.aide.connected() {
            return self.reach_aide(o);
        }
        if self.aide.powers.is_null() && !std::mem::replace(&mut self.aide.powered, true) {
            self.aide.ask("powers.subscribe", json!({}), Ask::Powers);
        }
        let Some(f) = &mut self.fitting else { return };
        match f.next(&self.aide.powers) {
            Then::Wait => return,
            Then::Look => {
                self.aide.powers = Value::Null;
                return self.aide.tell("看有什么能装", "powers.refresh", json!({}));
            }
            Then::Install => {
                self.aide.powers = Value::Null;
                return self.aide.tell("装语音", "powers.install", json!({ "id": "voice" }));
            }
            Then::Done => self.say("语音装好了，点麦克风就能说".into()),
            Then::Stop => {}
            Then::Fail(why) => self.say(format!("语音没装成：{why}")),
        }
        self.fitting = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_once_and_says_how_it_went() {
        let voice = |status: &str, version: &str| json!({ "powers": [{ "id": "voice", "status": status, "installedVersion": version, "error": if status == "failed" { "盘满了" } else { "" } }] });
        let run = |all: &[Value]| {
            let mut f = Fitting::new("");
            all.iter().map(|v| f.next(v)).collect::<Vec<_>>()
        };
        let empty = |busy: bool, why: &str| json!({ "powers": [], "refreshing": busy, "indexError": why });
        // 后台程序刚装上，还没取过：叫它取，再叫它装
        let said = run(&[Value::Null, empty(false, ""), empty(false, ""), empty(true, ""), voice("notInstalled", ""), voice("downloading", ""), voice("installed", "0.5.0")]);
        assert_eq!(said, [Then::Wait, Then::Look, Then::Wait, Then::Wait, Then::Install, Then::Wait, Then::Done]);
        assert_eq!(run(&[empty(false, "上回的"), empty(false, "没有网")]), [Then::Look, Then::Fail("没有网".into())]);
        assert_eq!(run(&[json!({ "powers": [{ "id": "llm" }] })]), [Then::Fail("这台机器用不了本地语音".into())]);
        // 上回没装成的：再叫一次，这回的结果才算
        assert_eq!(run(&[voice("failed", ""), voice("downloading", ""), voice("failed", "")]), [Then::Install, Then::Wait, Then::Fail("盘满了".into())]);
        // 在设置里已经在装了，又按了取消
        assert_eq!(run(&[voice("downloading", ""), voice("notInstalled", "")]), [Then::Wait, Then::Stop]);
    }
}
