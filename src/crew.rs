//! 助手派出去的子智能体：助手页上开着的「智能体」卡片和会话里的是同一张（roster.rs），里面换成助手的。
//! 开着助手页时叫那头说它们各自怎样了（派子智能体的那行写着），这张卡片也开着时连做的每一步都要；平常只知道有几个在干。

use serde_json::{json, Value};

use crate::aide::{Aide, Ask};
use crate::cards::Card;
use crate::roster::Look;
use crate::timeline::{self, Rec};
use crate::{agents, State};

/// 卡片里记着是哪段会话的：助手的写这个
pub const AIDE: &str = "#assistant";

/// 助手页上派子智能体的那行，后面是哪一条；会话里的一个一行，写的是「agent:哪个」
pub const SENT: &str = "sent:";

/// 这行点了到卡片里看它，不在原地展开
pub fn leads(key: &str) -> bool {
    key.starts_with("agent:") || key.starts_with(SENT)
}

#[derive(Default)]
pub struct Crew {
    /// 那头会说（旧的不会）；正叫它说着：每一步都要（true），还是只要怎样了
    pub able: bool,
    pub watching: Option<bool>,
    /// 这次叫它说以后，整份来了
    pub whole: bool,
    pub all: Vec<Rec>,
    /// 点了哪条派子智能体的，等整份来了到卡片里找；卡片是为它打开的
    seek: Option<(String, bool)>,
    /// 变过几次（brain.timeline 那样的）
    version: u64,
    /// 它们写的、改的文件，这回听到的：先前读过的旧图不能再用；听到了几点做完的
    pub remade: Vec<String>,
    upto: i64,
    /// 补给它的那句交到了没有
    pub told: Option<Result<String, (String, String)>>,
}

impl Crew {
    /// 整份（assistant.agents）、它们做的一步（assistant.agent）。回哪个在干、做完变没变
    pub fn hear(&mut self, method: &str, params: &Value) -> bool {
        let look = |all: &[Rec]| all.iter().map(|r| (r.id.clone(), r.mood().to_string(), r.rests())).collect::<Vec<_>>();
        let (now, before) = (crate::usage::now() * 1000, (params["type"] != "agent.event").then(|| look(&self.all)));
        if method == "assistant.agents" {
            self.whole = true;
            self.all = params["agents"].as_array().into_iter().flatten().map(|a| Rec::new(a, now)).collect();
            timeline::line_up(&mut self.all);
        } else {
            timeline::hear(&mut self.all, params["type"].as_str().unwrap_or(""), &params["data"], params["at"].as_i64().unwrap_or(now));
        }
        self.version += 1;
        if method == "assistant.agents" || params["data"]["type"] == "result" {
            let done = |s: &timeline::Entry| s.at + s.ms.unwrap_or(0);
            let steps = || self.all.iter().flat_map(|r| &r.track.steps).filter(|s| s.ms.is_some());
            let new: Vec<String> = steps().filter(|s| s.name != "read_file" && done(s) > self.upto).flat_map(|s| s.media.iter().cloned()).collect();
            self.upto = steps().map(done).fold(self.upto, i64::max);
            self.remade.extend(new);
        }
        before.is_some_and(|before| before != look(&self.all))
    }
}

/// 补的那句还没回就断了
pub const UNSURE: &str = "断开了，不知道交到没有";

impl Aide {
    /// 要不要那头说派出去的怎样了：每一步都要（true）、只要怎样了、不要
    pub fn watch_crew(&mut self, want: Option<bool>) {
        if self.connected() && want != self.crew.watching {
            (self.crew.watching, self.crew.whole) = (want, false);
            // 旧的那头不认 brief，每一步都说
            self.ask("assistant.agents", json!({ "watch": want.is_some(), "brief": want == Some(false) }), Ask::Nudge);
        }
    }

    pub fn stop_agent(&mut self, id: &str) {
        self.tell("停掉", "assistant.agents.stop", json!({ "id": id }));
    }

    pub fn retry_agent(&mut self, id: &str) {
        self.tell("再试", "assistant.retry", json!({ "agent": id }));
    }

    pub fn tell_agent(&mut self, id: &str, text: &str) {
        if !self.connected() {
            self.crew.told = Some(Err((text.into(), crate::brain::LATER.into())));
            return;
        }
        self.ask("assistant.agents.send", json!({ "id": id, "text": text }), Ask::Tell(text.into()));
    }

    pub fn untell_agent(&mut self, id: &str, item: &str) {
        self.tell("撤回", "assistant.agents.dequeue", json!({ "id": id, "item": item }));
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
            _ if !self.aide.linked() => self.aide_note(),
            _ if !self.aide.crew.able => "那台的助手程序太旧，看不了，等它自己升级".into(),
            _ if !self.aide.crew.whole => "正在问…".into(),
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
        let mut s = if self.crewed() {
            let mut s = timeline::assemble(self.aide.track(), &self.aide.crew.all, self.aide.reacting(), self.brain.now());
            s.agents[0].name = "助手".into();
            s
        } else {
            self.brain.session()
        };
        for a in s.agents.iter_mut().filter(|a| a.live) {
            a.asks = if a.main { !self.crewed() && self.brain.asking().is_some_and(|a| a.agent.is_none()) } else { self.crew_asks(&a.key).is_some() };
        }
        s
    }

    /// 标题行的按钮上写什么、有几个在干。没开着卡片时只知道几个在干
    pub fn crew_label(&self) -> (String, usize) {
        let seen = !self.crewed() || self.aide.crew.watching.is_some() && !self.aide.crew.all.is_empty();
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
        if self.crewed() { self.aide.stop_agent(id) } else { self.brain.stop_agent(id) }
    }

    /// 等额度、等网的只叫这一个现在再试（旧的那头不认是哪个，一起再试）
    pub fn retry_helper(&mut self, id: &str) {
        if self.crewed() { self.aide.retry_agent(id) } else { self.brain.retry_agent(id) }
    }

    pub fn tell_helper(&mut self, id: &str, text: &str) {
        if self.crewed() { self.aide.tell_agent(id, text) } else { self.brain.tell_agent(id, text) }
    }

    pub fn untell_helper(&mut self, id: &str, item: &str) {
        if self.crewed() { self.aide.untell_agent(id, item) } else { self.brain.untell_agent(id, item) }
    }

    /// 开着助手页就叫那头说（卡片也开着、有在干的要每一步，要了就一直要），离开了就不用说了
    pub fn follow_crew(&mut self) {
        let crew = &self.aide.crew;
        let every = self.panel.shown || crew.watching == Some(true) || crew.all.iter().any(Rec::running);
        let want = (self.crewed() && crew.able).then_some(every);
        self.aide.watch_crew(want);
        if want != Some(true) {
            self.aide.crew.seek = None;
        } else if self.aide.crew.whole && let Some((entry, opened)) = self.aide.crew.seek.take() {
            let found: Vec<String> = self.aide.sent(&entry).iter().map(|r| r.id.clone()).collect();
            if found.is_empty() {
                // 太早的不在里面：在原地展开，看派它时说的
                self.say("它太早了，卡片里只列最近的几十个".into());
                if opened {
                    self.shut_card(Card::Tree);
                }
                self.flip_row(format!("{SENT}{entry}"));
            } else {
                self.look_for(&found);
            }
        }
    }

    /// 点了派子智能体的那行：到卡片里看它（同 Friday 的精简）。回 false 的在原地展开、收起
    pub fn visit_crew(&mut self, key: &str) -> bool {
        let shown = self.card_on(Card::Tree);
        // 会话的那张可能在另一个窗口里开着
        let away = !self.crewed() && (self.kept.borrow().full() || self.cards.out.contains(&Card::Tree));
        if !leads(key) || away || self.opened_here().contains(key) {
            return false;
        }
        if !shown {
            self.panel.look = Look::List;
            self.show_card(Card::Tree);
        }
        match key.strip_prefix(SENT) {
            Some(entry) => self.aide.crew.seek = Some((entry.into(), !shown)),
            None => self.look_for(&[key["agent:".len()..].to_string()]),
        }
        self.follow_crew();
        true
    }
}
