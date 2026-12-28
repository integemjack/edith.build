//! 助手派出去的子智能体：助手页上开着的「智能体」卡片和会话里的是同一张（roster.rs），里面换成助手的。
//! 只有这张卡片开在助手页上时才叫那头说它们做的每一步，平常只知道有几个在干。

use serde_json::{json, Value};

use crate::aide::Ask;
use crate::timeline::{self, Rec};
use crate::{agents, State};

/// 卡片里记着是哪段会话的：助手的写这个
pub const AIDE: &str = "#assistant";

#[derive(Default)]
pub struct Crew {
    /// 那头会说（旧的不会）；正叫它说着
    pub able: bool,
    pub watching: bool,
    pub all: Vec<Rec>,
    /// 变过几次（brain.timeline 那样的）
    version: u64,
    /// 补给它的那句交到了没有
    pub told: Option<Result<String, (String, String)>>,
}

impl Crew {
    /// 整份（assistant.agents）、它们做的一步（assistant.agent）
    pub fn hear(&mut self, method: &str, params: &Value) {
        let now = crate::usage::now() * 1000;
        if method == "assistant.agents" {
            self.all = params["agents"].as_array().into_iter().flatten().map(|a| Rec::new(a, now)).collect();
            timeline::line_up(&mut self.all);
        } else {
            timeline::hear(&mut self.all, params["type"].as_str().unwrap_or(""), &params["data"], params["at"].as_i64().unwrap_or(now));
        }
        self.version += 1;
    }
}

impl State {
    /// 智能体卡片里是助手派出去的，不是打开着的会话的
    pub fn crewed(&self) -> bool {
        self.at_aide() && self.cards.only.is_none()
    }

    /// 标题行上有没有这张卡片的按钮，最后一行点不点得开
    pub fn crew_known(&self) -> bool {
        if self.crewed() { self.aide.crew.able } else { self.brain.conv.is_some() }
    }

    /// 卡片里什么都没有时写什么
    pub fn crew_void(&self) -> String {
        match () {
            _ if !self.crewed() => "还没有后台任务".into(),
            _ if !self.aide.connected() => self.aide_note(),
            _ if !self.aide.crew.able => "那台的助手程序太旧，看不了，等它自己升级".into(),
            _ => "还没派过子智能体".into(),
        }
    }

    /// 卡片里的那些
    pub fn crew(&self) -> &[Rec] {
        if self.crewed() { &self.aide.crew.all } else { &self.brain.agents }
    }

    /// 卡片里的是哪段会话的
    pub fn crew_of(&self) -> Option<String> {
        if self.crewed() { Some(AIDE.into()) } else { self.brain.current().map(str::to_string) }
    }

    /// 用户说的每一句
    pub fn crew_asked(&self) -> Vec<(i64, String)> {
        if self.crewed() { self.aide.told_it() } else { self.brain.asked() }
    }

    /// 它要做的事在等用户点头
    pub fn crew_asks(&self, id: &str) -> Option<String> {
        if self.crewed() {
            return self.aide.asking_for(id);
        }
        self.brain.approvals.iter().find(|a| a.agent.as_deref() == Some(id)).map(|a| a.summary.clone())
    }

    /// 图变没变、还在不在动
    pub fn crew_moves(&self) -> (u64, bool) {
        if self.crewed() {
            let crew = &self.aide.crew;
            return (crew.version, self.aide.reacting() || crew.all.iter().any(Rec::running));
        }
        (self.brain.timeline, self.brain.moving())
    }

    /// 画成图的一段
    pub fn crew_session(&self) -> agents::Session {
        if !self.crewed() {
            return self.brain.session();
        }
        let mut s = timeline::assemble(self.aide.track(), &self.aide.crew.all, self.aide.reacting(), self.brain.now());
        s.agents[0].name = "助手".into();
        s
    }

    /// 标题行的按钮上写什么、有几个在干。没开着卡片时只知道几个在干
    pub fn crew_label(&self) -> (String, usize) {
        let seen = !self.crewed() || self.aide.crew.watching && !self.aide.crew.all.is_empty();
        let busy = if seen { self.crew().iter().filter(|a| a.running()).count() } else { self.aide.helpers().map_or(0, |h| h.0) };
        let label = match (self.crew().len(), busy) {
            (_, n) if !seen && n > 0 => format!("智能体 {n}"),
            (0, _) => "智能体".into(),
            _ if !seen => "智能体".into(),
            (n, 0) => format!("智能体 {n}"),
            (n, b) => format!("智能体 {b}/{n}"),
        };
        (label, busy)
    }

    pub fn stop_helper(&mut self, id: &str) {
        if self.crewed() { self.aide.tell("停掉", "assistant.agents.stop", json!({ "id": id })) } else { self.brain.stop_agent(id) }
    }

    pub fn tell_helper(&mut self, id: &str, text: &str) {
        if self.crewed() {
            self.aide.ask("assistant.agents.send", json!({ "id": id, "text": text }), Ask::Tell(text.into()));
        } else {
            self.brain.tell_agent(id, text);
        }
    }

    pub fn untell_helper(&mut self, id: &str, item: &str) {
        if self.crewed() { self.aide.tell("撤回", "assistant.agents.dequeue", json!({ "id": id, "item": item })) } else { self.brain.untell_agent(id, item) }
    }

    /// 卡片在助手页上开着就叫那头说，收起、离开了就不用说了
    pub fn follow_crew(&mut self) {
        let want = self.crewed() && self.aide.crew.able && self.panel.shown;
        if self.aide.connected() && want != self.aide.crew.watching {
            self.aide.crew.watching = want;
            self.aide.ask("assistant.agents", json!({ "watch": want }), Ask::Nudge);
        }
    }
}
