//! 客户端手里的大脑：连接、会话列表、打开着的会话、正在干的几轮、等批准的事。不管界面，界面看 `changed` 重画对话。
//! 打开会话 = 存档的历史（sessions.get）+ 正在干的这一轮（事件一点点拼出来；一轮做完才存档）。
//! 只点名会话，不动焦点（sessions.focus）：焦点是终端和别的界面的。

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use serde_json::{json, Value};

use crate::chat::MsgView;
use crate::doc::{Line, Tone};
use crate::proto::{self, Conn, Incoming};
use crate::timeline::{self, Rec, Track};

/// 对话要怎么重画
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub enum Changed {
    #[default]
    No,
    /// 只有正在干的这一轮变了
    Live,
    /// 换了内容：全部对一遍
    All,
    /// 换了会话：清掉重来
    Reset,
}

#[derive(Clone)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub updated: i64,
    pub dir: String,
    pub working: bool,
}

pub enum Block {
    Text(String),
    Think(String),
    Tool(Box<Tool>),
    Note(String),
}

/// 一次工具调用
#[derive(Default)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub brief: String,
    pub status: &'static str,
    /// 改文件加了几行、删了几行
    pub lines: Option<(u64, u64)>,
    pub arguments: Value,
    pub result: String,
}

pub struct Msg {
    pub id: String,
    pub user: bool,
    pub blocks: Vec<Block>,
    /// 什么时候说的（一轮的第一句才有，Unix 毫秒）、这一轮的每一步（存档里记着的才有）
    pub at: i64,
    pub steps: Vec<Value>,
}

impl Msg {
    fn new(id: String, user: bool, blocks: Vec<Block>) -> Msg {
        Msg { id, user, blocks, at: 0, steps: Vec::new() }
    }
}

/// 正在干的一轮
struct Live {
    turn: String,
    msgs: Vec<Msg>,
    /// 这一轮到现在的每一步（时间线用）
    track: Track,
}

pub struct Conv {
    pub id: String,
    history: Vec<Msg>,
    /// 打开时那一轮已经在干了：前面的部分没看到，做完重新取一次
    refetch: bool,
    /// 还没在大脑里建（发第一句时才建）
    blank: bool,
    pub loaded: bool,
}

pub struct Approval {
    request: Value,
    pub session: String,
    call: String,
    agent: Option<String>,
    pub summary: String,
}

enum Req {
    List,
    Get { id: String, t: Instant },
    Agents { id: String },
    Create { id: String, text: String },
    Sense { text: String },
    Other,
}

pub struct Brain {
    conn: Option<Conn>,
    pending: HashMap<u64, Req>,
    /// 连上的是谁（空的 = 还没连上）
    pub server: String,
    /// 握手走完了（之前发的会被拒）
    ready: bool,
    workspace: String,
    /// 连接的状况、出的错（空的 = 没事）
    pub status: String,
    pub summaries: Vec<Summary>,
    pub listed: bool,
    listing: bool,
    relist: bool,
    live: HashMap<String, Live>,
    pub conv: Option<Conv>,
    pub approvals: Vec<Approval>,
    /// 打开着的会话派出去的子智能体
    pub agents: Vec<Rec>,
    /// 时间线变过几次（画的那边按它决定要不要重算）
    pub timeline: u64,
    /// 大脑那台的钟：最近一个事件的时间、收到它的时刻
    clock: Option<(i64, Instant)>,
    /// 忙时补充的话已经交给它、还没塞进去
    pub hint: String,
    /// 没发出去的话：还给输入框
    pub returned: Option<String>,
    pub changed: Changed,
    pub reply_ms: f64,
    pub events: usize,
}

impl Brain {
    pub fn new() -> Brain {
        Brain {
            conn: None,
            pending: HashMap::new(),
            server: String::new(),
            ready: false,
            workspace: String::new(),
            status: String::new(),
            summaries: Vec::new(),
            listed: false,
            listing: false,
            relist: false,
            live: HashMap::new(),
            conv: None,
            approvals: Vec::new(),
            agents: Vec::new(),
            timeline: 0,
            clock: None,
            hint: String::new(),
            returned: None,
            changed: Changed::No,
            reply_ms: 0.0,
            events: 0,
        }
    }

    pub fn attach(&mut self, conn: std::io::Result<Conn>) {
        self.pending.clear();
        self.listing = false;
        self.relist = false;
        self.approvals.clear();
        self.live.clear();
        match conn {
            Ok(c) => {
                self.status = format!("正在连 {}…", c.label);
                self.conn = Some(c);
            }
            Err(e) => self.status = format!("连不上：{e}"),
        }
    }

    pub fn connected(&self) -> bool {
        self.conn.is_some() && self.ready
    }

    pub fn has_conn(&self) -> bool {
        self.conn.is_some()
    }

    pub fn bytes_in(&self) -> u64 {
        self.conn.as_ref().map(|c| c.bytes_in.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(0)
    }

    pub fn current(&self) -> Option<&str> {
        self.conv.as_ref().map(|c| c.id.as_str())
    }

    pub fn title(&self) -> String {
        let Some(id) = self.current() else { return String::new() };
        self.summaries.iter().find(|s| s.id == id).map(|s| s.title.clone()).unwrap_or_else(|| "新对话".into())
    }

    /// 打开着的会话正在干活
    pub fn generating(&self) -> bool {
        self.current().is_some_and(|id| self.live.contains_key(id))
    }

    pub fn busy(&self, id: &str) -> bool {
        self.live.contains_key(id) || self.summaries.iter().any(|s| s.id == id && s.working)
    }

    /// 打开着的会话里等着批准的第一件
    pub fn asking(&self) -> Option<&Approval> {
        let id = self.current()?;
        self.approvals.iter().find(|a| a.session == id)
    }

    /// 要显示的消息：存档的 + 正在干的；第二个数是从第几条起是正在干的
    pub fn messages(&self) -> (Vec<&Msg>, usize) {
        let Some(conv) = &self.conv else { return (Vec::new(), 0) };
        let mut out: Vec<&Msg> = conv.history.iter().collect();
        let from = out.len();
        if conv.loaded
            && let Some(live) = self.live.get(&conv.id)
        {
            out.extend(live.msgs.iter());
        }
        (out, from)
    }

    /// 每条消息后面要列的子智能体：(接在第几块后面, 那一行)。按开始的时间找是哪一轮，接在派它的那次工具调用后面
    pub fn rows(&self) -> Vec<Vec<(usize, Tool)>> {
        let (msgs, _) = self.messages();
        let mut out: Vec<Vec<(usize, Tool)>> = msgs.iter().map(|_| Vec::new()).collect();
        for rec in self.agents.iter().filter(|r| !r.nested()) {
            // 开始的时间只记到秒：同一秒里的都算
            let Some(from) = msgs.iter().rposition(|m| m.at > 0 && m.at <= rec.started + 999) else { continue };
            let end = msgs[from + 1..].iter().position(|m| m.at > 0).map_or(msgs.len(), |n| from + 1 + n);
            let answers = || (from..end).filter(|i| !msgs[*i].user);
            let sent = answers().find_map(|i| msgs[i].blocks.iter().rposition(|b| matches!(b, Block::Tool(t) if timeline::spawns(&t.name))).map(|k| (i, k)));
            if let Some((i, k)) = sent.or_else(|| answers().next().map(|i| (i, msgs[i].blocks.len().saturating_sub(1)))) {
                out[i].push((k, rec.row()));
            }
        }
        out
    }

    /// 大脑那台现在几点（Unix 毫秒；远程的钟可能和这台不一样）
    pub fn now(&self) -> i64 {
        match self.clock {
            Some((at, seen)) => at + seen.elapsed().as_millis() as i64,
            None => std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0),
        }
    }

    /// 打开着的会话还有东西在动（主智能体或者后台的子智能体）
    pub fn moving(&self) -> bool {
        self.generating() || self.agents.iter().any(Rec::running)
    }

    /// 打开着的会话的时间线：主智能体的几轮 + 派出去的
    pub fn session(&self) -> crate::agents::Session {
        let mut main = Track::default();
        let (msgs, from) = self.messages();
        for (i, m) in msgs[..from].iter().enumerate() {
            if m.user {
                if m.at > 0 {
                    let said = m.blocks.iter().find_map(|b| if let Block::Text(t) = b { Some(t.as_str()) } else { None }).unwrap_or("");
                    main.turn(m.at, said);
                }
            } else if !m.steps.is_empty() {
                let blocks: Vec<&Block> = msgs[turn_start(&msgs, i)..=i].iter().flat_map(|m| &m.blocks).collect();
                stored_steps(&mut main, &blocks, &m.steps);
            }
        }
        if let Some(live) = self.current().and_then(|id| self.live.get(id)) {
            main.append(&live.track);
        }
        timeline::assemble(self.title(), main, &self.agents, self.generating(), self.now())
    }

    fn mark(&mut self, c: Changed) {
        self.changed = self.changed.max(c);
    }

    fn request(&mut self, method: &str, params: Value, req: Req) {
        if let Some(c) = self.conn.as_mut() {
            let id = c.request(method, params);
            self.pending.insert(id, req);
        }
    }

    fn list(&mut self) {
        if self.listing {
            self.relist = true;
            return;
        }
        self.listing = true;
        self.request("sessions.list", json!({}), Req::List);
    }

    // ---------------- 界面要做的 ----------------

    pub fn open(&mut self, id: &str) {
        self.conv = Some(Conv { id: id.to_string(), history: Vec::new(), refetch: false, blank: false, loaded: false });
        self.hint.clear();
        self.agents.clear();
        self.timeline += 1;
        self.mark(Changed::Reset);
        self.request("sessions.get", json!({ "id": id }), Req::Get { id: id.to_string(), t: Instant::now() });
        self.request("agents.list", json!({ "session": id }), Req::Agents { id: id.to_string() });
    }

    pub fn new_conversation(&mut self) {
        self.conv = Some(Conv { id: proto::new_id(), history: Vec::new(), refetch: false, blank: true, loaded: true });
        self.hint.clear();
        self.agents.clear();
        self.timeline += 1;
        self.mark(Changed::Reset);
    }

    /// 发一句；没连上就不收（话留在输入框里）
    pub fn send(&mut self, text: String) -> bool {
        if text.trim().is_empty() || !self.connected() {
            return false;
        }
        if self.conv.is_none() {
            self.new_conversation();
        }
        self.status.clear();
        let conv = self.conv.as_ref().unwrap();
        let id = conv.id.clone();
        if conv.blank {
            self.request("sessions.create", json!({ "id": id, "cwd": self.workspace }), Req::Create { id, text });
        } else {
            self.sense(&id, text);
        }
        true
    }

    fn sense(&mut self, id: &str, text: String) {
        // interject：闲着就开始一轮，正在干就补充进这一轮
        self.request("sense", json!({ "text": text, "kind": "user", "urgency": "interject", "session": id }), Req::Sense { text });
    }

    pub fn stop(&mut self) {
        if self.generating() {
            let id = self.current().unwrap().to_string();
            self.request("sessions.stop", json!({ "id": id }), Req::Other);
        }
    }

    pub fn stop_agent(&mut self, id: &str) {
        self.request("agents.stop", json!({ "id": id }), Req::Other);
    }

    /// 答打开着的会话里等着的第一件：allow / always / deny
    pub fn answer(&mut self, decision: &str) {
        let Some(id) = self.current().map(str::to_string) else { return };
        let Some(i) = self.approvals.iter().position(|a| a.session == id) else { return };
        let a = self.approvals.remove(i);
        if let Some(c) = self.conn.as_mut() {
            c.reply(a.request, Ok(json!({ "decision": decision })));
        }
    }

    // ---------------- 大脑说的 ----------------

    /// 把收到的都处理掉。断了回 true
    pub fn poll(&mut self) -> bool {
        let mut got = Vec::new();
        if let Some(c) = &self.conn {
            while let Ok(m) = c.rx.try_recv() {
                got.push(m);
            }
        }
        let mut closed = false;
        for m in got {
            match m {
                Incoming::Reply { id, result } => {
                    let req = self.pending.remove(&id).unwrap_or(Req::Other);
                    self.on_reply(req, result);
                }
                Incoming::Request { id, method, params } => self.on_request(id, &method, &params),
                Incoming::Event { method, params } => match method.as_str() {
                    "initialized" => {
                        self.ready = true;
                        self.status.clear();
                        self.list();
                        // 断了重连的：打开着的那段重新取
                        if let Some(id) = self.conv.as_ref().filter(|c| !c.blank).map(|c| c.id.clone()) {
                            self.request("agents.list", json!({ "session": id }), Req::Agents { id: id.clone() });
                            self.request("sessions.get", json!({ "id": id }), Req::Get { id, t: Instant::now() });
                        }
                    }
                    "event" => {
                        self.events += 1;
                        self.on_event(&params);
                    }
                    "approve.cancel" => {
                        let text = |key: &str| params[key].as_str().unwrap_or("").to_string();
                        let (session, call, agent) = (text("session"), text("call"), params["agent"].as_str().map(str::to_string));
                        self.approvals.retain(|a| !(a.session == session && a.call == call && a.agent == agent));
                    }
                    _ => {} // shutdown：大脑要退了，接着就断
                },
                Incoming::Closed(why) => {
                    closed = true;
                    let was = std::mem::take(&mut self.ready);
                    self.conn = None;
                    self.server.clear();
                    self.approvals.clear();
                    let why = why.trim_start_matches("edith：");
                    self.status = match (was, why.is_empty()) {
                        (true, _) => "断开了，正在重连…".into(),
                        (false, true) => "连不上：那头什么都没说就退了".into(),
                        (false, false) if why.contains("--stdio") => format!("那边的 edith 太旧，要升级（{why}）"),
                        (false, false) => format!("连不上：{why}"),
                    };
                }
            }
        }
        closed
    }

    fn on_request(&mut self, id: Value, method: &str, p: &Value) {
        let text = |key: &str| p[key].as_str().unwrap_or("").to_string();
        let answer = match method {
            "initialize" => {
                let b = &p["brain"];
                self.workspace = b["workspace"].as_str().unwrap_or("").to_string();
                let dir = self.workspace.rsplit(['/', '\\']).next().unwrap_or("");
                self.server = format!("{dir} · {} · EDITH {}", b["model"].as_str().unwrap_or(""), b["version"].as_str().unwrap_or(""));
                // 不报 senses、没有动作：只看事件的界面不进系统提示，连上断开都不影响别的会话的前缀缓存
                Ok(json!({
                    "protocolVersion": "1", "name": "desktop",
                    "capability": { "title": "EDITH 桌面端", "version": env!("CARGO_PKG_VERSION") },
                    "senses": [], "actions": [], "receives": ["*"], "sessions": "all", "approves": true,
                }))
            }
            "ping" => Ok(json!({})),
            "approve" => {
                let summary = text("summary");
                let summary = if summary.is_empty() { format!("{} {}", text("tool"), text("target")) } else { summary };
                self.approvals.push(Approval { request: id, session: text("session"), call: text("call"), agent: p["agent"].as_str().map(str::to_string), summary });
                return;
            }
            _ => Err((-32601, "没有这个方法")),
        };
        if let Some(c) = self.conn.as_mut() {
            c.reply(id, answer);
        }
    }

    fn on_reply(&mut self, req: Req, result: Result<Value, (i64, String)>) {
        let r = match result {
            Ok(r) => r,
            Err((code, msg)) => {
                self.status = format!("出错（{code}）：{msg}");
                match req {
                    Req::List => self.listing = false,
                    Req::Create { text, .. } | Req::Sense { text } => self.returned = Some(text),
                    _ => {}
                }
                return;
            }
        };
        match req {
            Req::List => {
                self.listing = false;
                self.listed = true;
                self.summaries = r.as_array().into_iter().flatten().filter(|s| s["owner"].as_str().unwrap_or("").is_empty()).map(summary).collect();
                // 连上时已经在干的几轮：交来的那句在这里
                for s in r.as_array().into_iter().flatten() {
                    if let (Some(id), Some(turn)) = (s["id"].as_str(), s["turn"]["id"].as_str())
                        && let Some(live) = self.live.get_mut(id)
                        && live.turn == turn
                        && live.msgs[0].id != format!("{turn}-0")
                    {
                        live.msgs.insert(0, first(turn, s["turn"]["text"].as_str().unwrap_or(""), 0));
                        if self.conv.as_ref().is_some_and(|c| c.id == id) {
                            self.mark(Changed::All);
                        }
                    }
                }
                if std::mem::take(&mut self.relist) {
                    self.list();
                }
            }
            Req::Get { id, t } => {
                let Some(conv) = self.conv.as_mut().filter(|c| c.id == id) else { return };
                self.reply_ms = t.elapsed().as_secs_f64() * 1000.0;
                conv.history = history(r["history"].as_array().map(Vec::as_slice).unwrap_or_default());
                conv.loaded = true;
                conv.refetch = false;
                if let Some(turn) = r["working"].as_str() {
                    conv.refetch = true;
                    if self.join(&id, turn) {
                        self.list(); // 交来的那句要从列表里拿
                    }
                }
                self.timeline += 1;
                self.mark(Changed::All);
            }
            Req::Agents { id } => {
                if self.current() == Some(id.as_str()) {
                    let now = self.now();
                    self.agents = r.as_array().into_iter().flatten().map(|a| Rec::new(a, now)).collect();
                    // 开始的时间只记到秒：一起派出去的按名字排
                    self.agents.sort_by(|a, b| (a.started / 1000, &a.name).cmp(&(b.started / 1000, &b.name)));
                    self.timeline += 1;
                    self.mark(Changed::Live);
                }
            }
            Req::Create { id, text } => {
                if let Some(c) = self.conv.as_mut().filter(|c| c.id == id) {
                    c.blank = false;
                }
                self.sense(&id, text);
            }
            Req::Sense { .. } => {
                self.hint = match r["disposition"].as_str() {
                    Some("interjected") => "已补充给它，做完手头这一步就看到".into(),
                    Some("queued") => "已排队，这一轮做完就干".into(),
                    _ => String::new(),
                }
            }
            Req::Other => {}
        }
    }

    /// 中途才看到的一轮：先立起来，前面的部分做完后补上。原来没有回 true
    fn join(&mut self, session: &str, turn: &str) -> bool {
        if self.live.get(session).is_some_and(|l| l.turn == turn) {
            return false;
        }
        let note = Block::Note("这一轮前面的部分，做完后补上".into());
        self.live.insert(session.to_string(), Live { turn: turn.to_string(), msgs: vec![Msg::new(format!("{turn}-1"), false, vec![note])], track: Track::default() });
        true
    }

    fn on_event(&mut self, p: &Value) {
        let (session, turn, kind, data) = (p["session"].as_str().unwrap_or(""), p["turn"].as_str().unwrap_or(""), p["type"].as_str().unwrap_or(""), &p["data"]);
        let here = self.current() == Some(session);
        let text = || data["text"].as_str().unwrap_or("");
        // 老的大脑事件里没有时间：按收到的时候算
        let at = p["at"].as_i64().unwrap_or_else(|| self.now());
        self.clock = Some((at, Instant::now()));
        if here {
            self.timeline += 1;
            if kind == "agent" {
                match self.agents.iter_mut().find(|a| data["id"] == a.id.as_str()) {
                    Some(agent) => agent.update(data, at),
                    None => self.agents.push(Rec::new(data, at)),
                }
                self.mark(Changed::Live);
            }
        }
        match kind {
            "turn.started" => {
                let mut track = Track::default();
                let said = first(turn, text(), at);
                if said.user {
                    track.turn(at, text());
                }
                self.live.insert(session.to_string(), Live { turn: turn.to_string(), msgs: vec![said], track });
                self.list();
            }
            "done" => {
                let live = self.live.remove(session);
                self.list();
                if !here {
                    return;
                }
                self.hint.clear();
                let conv = self.conv.as_mut().unwrap();
                if let Some(mut live) = live.filter(|l| l.turn == turn && conv.loaded) {
                    let end = match data["error"].as_str() {
                        Some(e) => Some(format!("出错：{e}")),
                        None if data["stopped"] == true => Some("已停下".into()),
                        None => None,
                    };
                    live.track.end(at);
                    let steps = live.track.stored();
                    let reply = reply_of(&mut live);
                    reply.steps = steps;
                    if let Some(end) = end {
                        reply.blocks.push(Block::Note(end));
                    }
                    conv.history.append(&mut live.msgs);
                }
                // 前面没看全的、历史还没到手的：这会儿存好了，取一次
                if conv.refetch || !conv.loaded {
                    self.request("sessions.get", json!({ "id": session }), Req::Get { id: session.to_string(), t: Instant::now() });
                }
                self.mark(Changed::All);
            }
            "stats" | "usage" | "approval" => {}
            "agent.event" => {
                if here && let Some(agent) = self.agents.iter_mut().find(|a| data["agent"] == a.id.as_str()) {
                    let steps = agent.track.len();
                    agent.track.event(data["type"].as_str().unwrap_or(""), &data["data"], at);
                    if agent.track.len() != steps {
                        self.mark(Changed::Live);
                    }
                }
            }
            "agent" => {}
            // 后台的子智能体在这一轮之后还会报：没有正在干的这一轮就不管
            "notice" if self.live.get(session).is_none_or(|l| l.turn != turn) => {}
            _ => {
                if self.join(session, turn) {
                    self.list();
                    if let Some(c) = self.conv.as_mut().filter(|c| c.id == session) {
                        c.refetch = true;
                    }
                }
                let live = self.live.get_mut(session).unwrap();
                live.track.event(kind, data, at);
                if kind == "input" {
                    let id = format!("{turn}-{}", live.msgs.len() + 1);
                    live.msgs.push(Msg::new(id, true, vec![Block::Text(text().to_string())]));
                    if here {
                        self.hint.clear();
                    }
                } else {
                    apply(reply_of(live), kind, data);
                }
                if here {
                    self.mark(Changed::Live);
                }
            }
        }
    }
}

/// 一轮开头那句；子智能体交回引起的不是用户说的，只留一行说明
fn first(turn: &str, text: &str, at: i64) -> Msg {
    let id = format!("{turn}-0");
    match aside(text) {
        Some(note) => Msg::new(id, false, vec![Block::Note(note)]),
        None => Msg { at, ..Msg::new(id, true, vec![Block::Text(shown(text))]) },
    }
}

/// 这一轮正在写的那条回答（最后一条是用户的就新开一条）
fn reply_of(live: &mut Live) -> &mut Msg {
    if live.msgs.last().is_none_or(|m| m.user) {
        let id = format!("{}-{}", live.turn, live.msgs.len() + 1);
        live.msgs.push(Msg::new(id, false, Vec::new()));
    }
    live.msgs.last_mut().unwrap()
}

/// 一个事件 → 回答里的内容
fn apply(m: &mut Msg, kind: &str, d: &Value) {
    let s = |key: &str| d[key].as_str().unwrap_or("").to_string();
    match kind {
        "text" => match m.blocks.last_mut() {
            Some(Block::Text(t)) => t.push_str(d["text"].as_str().unwrap_or("")),
            _ => m.blocks.push(Block::Text(s("text"))),
        },
        "thinking" => match m.blocks.last_mut() {
            Some(Block::Think(t)) => t.push_str(d["text"].as_str().unwrap_or("")),
            _ => m.blocks.push(Block::Think(s("text"))),
        },
        "tool" => m.blocks.push(tool(s("id"), s("name"), &d["arguments"], "在跑")),
        "result" => {
            let text = s("text");
            if let Some(t) = tool_mut(m, &s("id")) {
                t.status = if d["ok"] == true { "完成" } else { result_status(&text).unwrap_or("失败") };
                t.lines = lines_of(&d["lines"]);
                t.result = text;
            }
        }
        "external" => {
            let end = external_status(&s("status"));
            if tool_mut(m, &s("id")).is_none() {
                m.blocks.push(tool(s("id"), s("name"), &d["input"], end));
            }
            let t = tool_mut(m, &s("id")).unwrap();
            t.status = end;
            if let Some(output) = d["output"].as_str() {
                t.result = output.to_string();
            }
        }
        // 动作进度、子智能体的说明不单列
        "notice" if d["call"].is_null() && d["agent"].is_null() => m.blocks.push(Block::Note(s("text"))),
        _ => {}
    }
}

fn tool(id: String, name: String, arguments: &Value, status: &'static str) -> Block {
    let arguments = parsed(arguments);
    Block::Tool(Box::new(Tool { id, name, brief: brief(&arguments), status, lines: None, arguments, result: String::new() }))
}

/// 参数有的是写成字的 JSON
pub fn parsed(arguments: &Value) -> Value {
    match arguments.as_str() {
        Some(s) => serde_json::from_str(s).unwrap_or_else(|_| arguments.clone()),
        None => arguments.clone(),
    }
}

fn lines_of(v: &Value) -> Option<(u64, u64)> {
    Some((v["added"].as_u64().unwrap_or(0), v["removed"].as_u64().unwrap_or(0))).filter(|l| *l != (0, 0))
}

fn tool_mut<'a>(m: &'a mut Msg, want: &str) -> Option<&'a mut Tool> {
    m.blocks.iter_mut().rev().find_map(|b| match b {
        Block::Tool(t) if t.id == want => Some(&mut **t),
        _ => None,
    })
}

/// 存档里一轮的每一步 → 时间线；工具的名字按调用 id 去回答里找
fn stored_steps(track: &mut Track, blocks: &[&Block], steps: &[Value]) {
    for step in steps {
        let (kind, at) = (step["type"].as_str().unwrap_or(""), step["at"].as_i64().unwrap_or(0));
        let label = match kind {
            "tool" if step["label"].is_null() => blocks
                .iter()
                .find_map(|b| match *b {
                    Block::Tool(t) if step["call"] == t.id.as_str() => Some(format!("{} {}", t.name, t.brief)),
                    _ => None,
                })
                .unwrap_or_else(|| "工具".into()),
            _ => step["label"].as_str().unwrap_or("").to_string(),
        };
        track.push(kind, step["call"].as_str().unwrap_or(""), at, step["ms"].as_i64(), &label, step["ok"] != false);
    }
    // 没做完就断了的没有时长
    track.end(steps.iter().find(|s| s["type"] == "end").and_then(|s| s["at"].as_i64()).unwrap_or(0));
}

fn external_status(s: &str) -> &'static str {
    match s {
        "running" => "在跑",
        "success" => "完成",
        "waiting" => "等你确认",
        _ => "失败",
    }
}

/// 工具没做成的（存档里不记成败，按大脑的说法认；同 edith-friday 的 stored_status）
fn result_status(text: &str) -> Option<&'static str> {
    if text.starts_with("用户没批准") {
        return Some("没批准");
    }
    ["没有权限", "没做：", "不许：", "出错", "失败"].iter().any(|start| text.starts_with(start)).then_some("失败")
}

/// 工具参数里最说明问题的一项
pub fn brief(a: &Value) -> String {
    let v = ["path", "file_path", "command", "query", "pattern", "url", "name", "task"].iter().find_map(|k| a[*k].as_str()).unwrap_or("");
    let line = v.lines().next().unwrap_or("");
    let short: String = line.chars().take(80).collect();
    if short.len() < v.len() { format!("{short}…") } else { short }
}

/// 存档的历史（发给模型的格式）→ 消息：一轮里的回答和工具合成一条
pub fn history(items: &[Value]) -> Vec<Msg> {
    let mut out: Vec<Msg> = Vec::new();
    fn reply(out: &mut Vec<Msg>, i: usize) -> &mut Msg {
        if out.last().is_none_or(|m| m.user) {
            out.push(Msg::new(format!("h{i}"), false, Vec::new()));
        }
        out.last_mut().unwrap()
    }
    for (i, item) in items.iter().enumerate() {
        match item["role"].as_str().unwrap_or("") {
            "user" => {
                let text = content(item);
                if let Some(note) = aside(&text) {
                    reply(&mut out, i).blocks.push(Block::Note(note));
                } else {
                    let at = item["x_edith_at"].as_i64().unwrap_or(0);
                    out.push(Msg { at, ..Msg::new(format!("h{i}"), true, vec![Block::Text(shown(&text))]) });
                }
            }
            "assistant" => {
                let m = reply(&mut out, i);
                let thought = item["reasoning_content"].as_str().unwrap_or("").trim();
                if !thought.is_empty() {
                    m.blocks.push(Block::Think(thought.to_string()));
                }
                for t in item["x_edith_tools"].as_array().into_iter().flatten() {
                    apply(m, "external", t);
                }
                let text = content(item);
                if !text.trim().is_empty() {
                    m.blocks.push(Block::Text(text));
                }
                for c in item["tool_calls"].as_array().into_iter().flatten() {
                    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
                    // 没有结果的是做到一半被停下的
                    m.blocks.push(tool(s(&c["id"]), s(&c["function"]["name"]), &c["function"]["arguments"], "没做完"));
                }
            }
            "tool" => {
                let text = content(item);
                let id = item["tool_call_id"].as_str().unwrap_or("");
                if let Some(t) = out.last_mut().and_then(|m| tool_mut(m, id)) {
                    t.status = result_status(&text).unwrap_or("完成");
                    t.result = text;
                }
            }
            _ => {}
        }
        // 一轮最后那条回答记着这一轮的每一步：增删行数、成败、怎么停的。说的、想的按先后对上这一轮里的话，取开头当名字
        let from = items[..=i].iter().rposition(|m| m["x_edith_at"].is_i64()).unwrap_or(0);
        let mut words = items[from..=i].iter().filter(|m| m["role"] == "assistant").flat_map(|m| {
            let said = [("thinking", m["reasoning_content"].as_str().unwrap_or("").to_string()), ("text", content(m))];
            said.into_iter().filter(|w| !w.1.trim().is_empty())
        });
        for step in item["x_edith_steps"].as_array().into_iter().flatten() {
            // 中途补充过一句的，工具可能在前面那条回答里
            let turn = turn_start(&out, out.len());
            let call = step["call"].as_str().unwrap_or("");
            let tool = out[turn..].iter_mut().rev().find_map(|m| tool_mut(m, call));
            match step["type"].as_str() {
                Some("tool") => {
                    if let Some(t) = tool {
                        t.lines = lines_of(&step["lines"]);
                        if step["ok"] == false && t.status == "完成" {
                            t.status = "失败";
                        }
                    }
                }
                Some("end") => reply(&mut out, i).blocks.push(Block::Note(match step["error"].as_str() {
                    Some(error) => format!("出错：{error}"),
                    None => "已停下".into(),
                })),
                _ => {}
            }
            let mut step = step.clone();
            if step["type"] != "tool" {
                step["label"] = json!(words.find(|w| step["type"] == w.0).map(|w| w.1).unwrap_or_default());
            }
            reply(&mut out, i).steps.push(step);
        }
    }
    out
}

/// 第 n 条之前最近的一轮从第几条开始（一轮的第一句记着时间，中途补充的没有）
fn turn_start<M: std::borrow::Borrow<Msg>>(msgs: &[M], n: usize) -> usize {
    msgs[..n].iter().rposition(|m| m.borrow().at > 0).unwrap_or(0)
}

fn content(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// 存成用户消息、其实不是用户说的：框架追的提醒、子智能体交回的（同 edith-friday 的 is_framework / report_from）
fn aside(text: &str) -> Option<String> {
    if ["（Friday 检查", "（Friday 交付检查", "（Friday 验收"].iter().any(|p| text.starts_with(p)) {
        return Some("交付检查追了一条提醒".into());
    }
    if let Some((name, _)) = text.strip_prefix("子 Agent「").and_then(|rest| rest.split_once('」')) {
        return Some(format!("子智能体「{name}」交回了"));
    }
    if ["[并联派出的", "[打回的", "[工作流（"].iter().any(|p| text.starts_with(p)) {
        return Some("子智能体交回了".into());
    }
    None
}

/// 用户的话给人看的样子：去掉大脑给模型附的（钩子补的、发出时间、标来源的第一行；同 edith-friday 的 shown_user_text）
fn shown(text: &str) -> String {
    let text = text.split_once("\n\n[用户配的钩子补充的信息]\n").map_or(text, |(said, _)| said);
    let mut text = match text.rsplit_once("\n\n") {
        Some((said, note)) if note.starts_with("（发出时间：") && note.ends_with('）') && !note.contains('\n') => said,
        _ => text,
    };
    for _ in 0..2 {
        match text.split_once('\n') {
            Some((first, rest))
                if first.starts_with('（')
                    && first.ends_with('）')
                    && ["传来", "补充了下面这段", "记下了下面这段", "替用户转达的", "点了同意才发给你"].iter().any(|k| first.contains(k)) =>
            {
                text = rest;
            }
            _ => break,
        }
    }
    text.to_string()
}

fn summary(s: &Value) -> Summary {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    // 第一轮做完才有标题：先用交来的那句
    let mut title = text(&s["title"]);
    if title.is_empty() {
        title = text(&s["turn"]["text"]).lines().next().unwrap_or("").chars().take(40).collect();
    }
    if title.is_empty() {
        title = "新对话".into();
    }
    let cwd = text(&s["cwd"]);
    Summary {
        id: text(&s["id"]),
        title,
        updated: parse_iso(s["updated"].as_str().unwrap_or("")),
        dir: cwd.rsplit(['/', '\\']).next().unwrap_or("").to_string(),
        working: s["working"] == true,
    }
}

/// 一条消息 → 要画的行：正文按 Markdown，思考、工具收成一行，点开的（open 里有它的键）把内容接在下面
pub fn view(m: &Msg, agents: &[(usize, Tool)], open: &HashSet<String>) -> MsgView {
    let mut lines: Vec<Line> = Vec::new();
    let gap = |lines: &mut Vec<Line>| {
        if lines.last().is_some_and(|l| !matches!(l, Line::Body(t) if t.is_empty())) {
            lines.push(Line::Body(String::new()));
        }
    };
    for (n, b) in m.blocks.iter().enumerate() {
        match b {
            Block::Text(t) if m.user => lines.extend(t.split('\n').map(|l| Line::Plain(l.trim_end_matches('\r').to_string()))),
            Block::Text(t) => {
                let t = t.trim_matches('\n');
                if t.is_empty() {
                    continue;
                }
                gap(&mut lines);
                lines.extend(t.split('\n').map(|l| Line::Body(l.to_string())));
            }
            Block::Think(t) => {
                let key = format!("{}#{n}", m.id);
                let on = open.contains(&key);
                if matches!(lines.last(), Some(Line::Body(_))) {
                    gap(&mut lines);
                }
                lines.push(Line::Head { key, text: format!("思考 · {} 字", t.chars().count()), open: on, think: true });
                if on {
                    detail(&mut lines, t, Tone::Plain);
                }
            }
            Block::Tool(t) => {
                if matches!(lines.last(), Some(Line::Body(_))) {
                    gap(&mut lines);
                }
                row(&mut lines, t, open);
            }
            Block::Note(t) => lines.push(Line::Note(t.lines().next().unwrap_or("").to_string())),
        }
        for (_, t) in agents.iter().filter(|a| a.0 == n) {
            row(&mut lines, t, open);
        }
    }
    while lines.last().is_some_and(|l| matches!(l, Line::Body(t) if t.trim().is_empty())) && lines.len() > 1 {
        lines.pop();
    }
    MsgView { id: m.id.clone(), user: m.user, lines }
}

/// 一次工具调用、一个子智能体的那行，展开着就接上里面的
fn row(lines: &mut Vec<Line>, t: &Tool, open: &HashSet<String>) {
    let on = open.contains(&t.id);
    let brief = if t.brief.is_empty() { String::new() } else { format!(" {}", t.brief) };
    let changed = t.lines.map(|(a, r)| format!(" · +{a} −{r}")).unwrap_or_default();
    lines.push(Line::Head { key: t.id.clone(), text: format!("{}{brief} · {}{changed}", t.name, t.status), open: on, think: false });
    if on {
        opened(lines, t);
    }
}

/// 展开的一次工具调用：参数一项一行（改文件的旧内容 / 新内容画成 − / +），空一行接结果
fn opened(lines: &mut Vec<Line>, t: &Tool) {
    match t.arguments.as_object() {
        Some(all) => {
            for (key, v) in all {
                let text = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => continue,
                    v => v.to_string(),
                };
                match key.as_str() {
                    "old_string" | "old_text" | "old" => detail(lines, &prefixed(&text, "− "), Tone::Del),
                    "new_string" | "new_text" | "new" => detail(lines, &prefixed(&text, "+ "), Tone::Add),
                    _ if text.contains('\n') => detail(lines, &format!("{key}:\n{text}"), Tone::Mono),
                    _ => detail(lines, &format!("{key}: {text}"), Tone::Mono),
                }
            }
        }
        None if !t.arguments.is_null() => detail(lines, &t.arguments.to_string(), Tone::Mono),
        None => {}
    }
    if !t.result.trim().is_empty() {
        lines.push(Line::Detail { text: String::new(), tone: Tone::Mono });
        detail(lines, t.result.trim_matches('\n'), Tone::Mono);
    }
}

fn prefixed(text: &str, mark: &str) -> String {
    text.lines().map(|l| format!("{mark}{l}")).collect::<Vec<_>>().join("\n")
}

/// 展开的内容最多画这么多：几兆的输出不整个排
fn detail(lines: &mut Vec<Line>, text: &str, tone: Tone) {
    const LINES: usize = 400;
    const WIDE: usize = 2000;
    let total = text.lines().count();
    for l in text.lines().take(LINES) {
        let mut shown: String = l.chars().take(WIDE).map(|c| if c == '\t' { ' ' } else { c }).filter(|c| !c.is_control()).collect();
        if shown.len() < l.len() && l.chars().count() > WIDE {
            shown.push('…');
        }
        lines.push(Line::Detail { text: shown, tone });
    }
    if total > LINES {
        lines.push(Line::Detail { text: format!("……还有 {} 行没显示", total - LINES), tone: Tone::Plain });
    }
}

/// ISO 8601（2026-12-18T10:46:07Z / +08:00 / 带小数秒）→ Unix 秒
pub fn parse_iso(s: &str) -> i64 {
    let b = s.as_bytes();
    if b.len() < 19 {
        return 0;
    }
    let n = |a: usize, l: usize| s.get(a..a + l).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
    let (y, mo, d, h, mi, se) = (n(0, 4), n(5, 2), n(8, 2), n(11, 2), n(14, 2), n(17, 2));
    // days_from_civil
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let mut t = days * 86400 + h * 3600 + mi * 60 + se;
    // 时区
    let rest = &s[19..];
    let rest = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if let Some(sign) = rest.chars().next().filter(|c| *c == '+' || *c == '-') {
        let tz = &rest[1..];
        let hh = tz.get(0..2).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        let mm = tz.get(3..5).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        let off = hh * 3600 + mm * 60;
        t -= if sign == '+' { off } else { -off };
    }
    t
}

pub fn ago(t: i64, now: i64) -> String {
    let d = (now - t).max(0);
    match d {
        0..=59 => "刚刚".into(),
        60..=3599 => format!("{} 分钟前", d / 60),
        3600..=86399 => format!("{} 小时前", d / 3600),
        _ => format!("{} 天前", d / 86400),
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn lines(m: &Msg, agents: &[(usize, Tool)]) -> Vec<String> {
        let text = |l: Line| match l {
            Line::Body(t) | Line::Plain(t) | Line::Note(t) => t,
            Line::Head { text, .. } | Line::Detail { text, .. } => text,
        };
        view(m, agents, &HashSet::new()).lines.into_iter().map(text).collect()
    }

    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    #[test]
    fn ids_are_random() {
        let ids: std::collections::HashSet<_> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8).map(|_| s.spawn(|| (0..2000).map(|_| proto::new_id()).collect::<Vec<_>>())).collect();
            all.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(ids.len(), 16000);
    }

    #[test]
    fn history_groups_a_turn_and_hides_notes_for_the_model() {
        let items = [
            json!({ "role": "user", "content": "（能力「x」（command）在你工作时补充了下面这段：）\n看看\n\n（发出时间：2026年12月22日 周二 15:00）" }),
            json!({ "role": "assistant", "content": "", "reasoning_content": "想想", "tool_calls": [{ "id": "c1", "function": { "name": "read_file", "arguments": "{\"path\":\"a.md\"}" } }] }),
            json!({ "role": "tool", "tool_call_id": "c1", "content": "用户没批准：不行" }),
            json!({ "role": "user", "content": "（Friday 交付检查：……）" }),
            json!({ "role": "assistant", "content": "好了\n" }),
        ];
        let got: Vec<_> = history(&items).iter().map(|m| (m.user, lines(m, &[]))).collect();
        let want = vec!["思考 · 2 字", "read_file a.md · 没批准", "交付检查追了一条提醒", "", "好了"];
        assert_eq!(got, vec![(true, vec!["看看".to_string()]), (false, want.into_iter().map(String::from).collect())]);
    }

    // ---- 对着真的大脑（edith 仓库的假模型）：cargo test --release -- --ignored ----

    const EDITH: &str = "/Volumes/My Disk/edith";

    struct World {
        root: PathBuf,
        model: Child,
        port: String,
    }

    impl World {
        fn new(name: &str) -> World {
            use std::io::BufRead;
            let root = std::env::temp_dir().join(format!("edith-desktop-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("work/.edith")).unwrap();
            std::fs::create_dir_all(root.join("home")).unwrap();
            let mut model = Command::new("python3").args(["-u", &format!("{EDITH}/tests/fake/model.py"), "0"]).arg(root.join("requests.jsonl")).stdout(Stdio::piped()).spawn().unwrap();
            let mut port = String::new();
            std::io::BufReader::new(model.stdout.take().unwrap()).read_line(&mut port).unwrap();
            World { root, model, port: port.trim().to_string() }
        }

        fn envs(&self) -> Vec<(String, String)> {
            let envs = [
                ("EDITH_HOME", self.root.join("home").to_string_lossy().into_owned()),
                ("EDITH_BASE_URL", format!("http://127.0.0.1:{}/v1", self.port)),
                ("EDITH_MODEL", "fake".into()),
                ("EDITH_API_KEY", "none".into()),
                ("NO_PROXY", "127.0.0.1".into()),
                ("EDITH_BIN", format!("{EDITH}/target/release/edith")),
                ("EDITH_FRIDAY_HUB", "off".into()),
                ("EDITH_FRIDAY_DIRECTORY", self.root.join("work").to_string_lossy().into_owned()),
            ];
            envs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
        }

        fn conn(&self) -> std::io::Result<Conn> {
            let envs = self.envs();
            Conn::spawn(&format!("{EDITH}/target/release/edith"), &["--stdio".into(), "attach".into(), self.root.join("work").to_string_lossy().into_owned()], &envs, "测试".into(), || {})
        }

        fn client(&self) -> Brain {
            let mut b = Brain::new();
            b.attach(self.conn());
            until(&mut [&mut b], "连上", |b| b[0].listed);
            b
        }

        fn pids(&self) -> Vec<String> {
            let dir = std::fs::read_dir(self.root.join("home/instances")).into_iter().flatten().flatten();
            dir.filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .filter_map(|e| serde_json::from_slice::<Value>(&std::fs::read(e.path()).ok()?).ok())
                .map(|v| v["pid"].to_string())
                .collect()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            for pid in self.pids() {
                let _ = Command::new("kill").arg(pid).status();
            }
            let _ = self.model.kill();
        }
    }

    fn until(all: &mut [&mut Brain], what: &str, done: impl Fn(&[&mut Brain]) -> bool) {
        let t = Instant::now();
        while !done(all) {
            assert!(t.elapsed() < Duration::from_secs(12), "等不到：{what}（{}）\n{}", all[0].status, shows(all[0]).join("\n"));
            std::thread::sleep(Duration::from_millis(5));
            for b in all.iter_mut() {
                b.poll();
            }
        }
    }

    fn shows(b: &Brain) -> Vec<String> {
        b.messages().0.iter().zip(b.rows()).map(|(m, rows)| format!("{}{}", if m.user { "> " } else { "" }, lines(m, &rows).join("\n"))).collect()
    }

    fn idle(b: &Brain) -> bool {
        b.pending.is_empty() && !b.generating()
    }

    fn say(b: &mut Brain, text: &str) {
        let had = shows(b).len();
        assert!(b.send(text.into()));
        until(&mut [b], "做完", |b| idle(b[0]) && shows(b[0]).len() >= had + 2);
    }

    /// 去掉存档里没有的：「收到补充」这类说明（重新打开就看不到了）
    fn stored(b: &Brain) -> Vec<String> {
        shows(b).iter().map(|m| m.lines().filter(|l| !l.is_empty() && !l.starts_with("收到 1 段补充")).collect::<Vec<_>>().join("\n")).collect()
    }

    /// 边收边拼的和重新打开从存档读的一样
    fn same_after_reopen(b: &mut Brain) {
        let live = stored(b);
        let id = b.current().unwrap().to_string();
        b.open(&id);
        until(&mut [b], "重新打开", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().loaded);
        assert_eq!(live, stored(b));
    }

    #[test]
    #[ignore]
    fn talks_and_reopens() {
        let w = World::new("talk");
        let mut b = w.client();
        say(&mut b, "只聊天");
        assert!(shows(&b)[1].contains("你好，我是 EDITH"), "{:?}", shows(&b));
        assert_eq!(b.title(), "只聊天");
        say(&mut b, r#"调用工具 list_directory 参数 {"path":"."}"#);
        same_after_reopen(&mut b);
        assert!(b.status.is_empty(), "{}", b.status);
    }

    #[test]
    #[ignore]
    fn approves_with_two_windows() {
        let w = World::new("approve");
        let (mut a, mut b) = (w.client(), w.client());
        assert_eq!(w.pids().len(), 1);
        let file = |n: &str| w.root.join("work").join(n);
        let ask = |n: &str| format!(r#"调用工具 write_file 参数 {{"path":"{n}","content":"x"}}"#);
        // 两个窗口都问；这边答了，那边收掉
        a.send(ask("1.txt"));
        until(&mut [&mut a, &mut b], "两边都问", |c| c[0].asking().is_some() && c[1].approvals.len() == 1);
        assert!(a.asking().unwrap().summary.contains("1.txt"), "{}", a.asking().unwrap().summary);
        a.answer("allow");
        until(&mut [&mut a, &mut b], "做完", |c| idle(c[0]) && c[1].approvals.is_empty());
        assert!(file("1.txt").exists());
        // 那边打开着同一段：看得到，也能拒绝
        let id = a.current().unwrap().to_string();
        b.open(&id);
        a.send(ask("2.txt"));
        until(&mut [&mut b, &mut a], "那边问", |c| c[0].asking().is_some());
        b.answer("deny");
        until(&mut [&mut a, &mut b], "做完", |c| idle(c[0]) && idle(c[1]) && c[0].approvals.is_empty());
        assert!(!file("2.txt").exists());
        assert!(shows(&a).iter().any(|m| m.contains("没批准")), "{:?}", shows(&a));
        assert_eq!(stored(&a), stored(&b));
        // 等着批准时停下：两边都收掉
        a.send(ask("3.txt"));
        until(&mut [&mut a, &mut b], "问", |c| c[0].asking().is_some() && c[1].asking().is_some());
        a.stop();
        until(&mut [&mut a, &mut b], "停下", |c| idle(c[0]) && c[0].approvals.is_empty() && c[1].approvals.is_empty());
        assert!(!file("3.txt").exists());
        assert!(shows(&a).last().unwrap().contains("已停下"), "{:?}", shows(&a));
    }

    #[test]
    #[ignore]
    fn joins_a_turn_already_running() {
        let w = World::new("join");
        let mut a = w.client();
        a.send(r#"调用工具 write_file 参数 {"path":"j.txt","content":"x"}"#.into());
        until(&mut [&mut a], "问", |c| c[0].asking().is_some());
        // 中途连上来：看得到在干的那句，做完后补全，和一直看着的一样
        let mut b = w.client();
        assert!(b.summaries[0].working);
        let id = b.summaries[0].id.clone();
        b.open(&id);
        until(&mut [&mut b], "在干的那句", |c| c[0].pending.is_empty() && shows(c[0]).len() == 2);
        assert!(shows(&b)[0].contains("j.txt") && shows(&b)[1].contains("做完后补上"), "{:?}", shows(&b));
        a.answer("allow");
        until(&mut [&mut a, &mut b], "做完", |c| idle(c[0]) && idle(c[1]));
        assert_eq!(stored(&a), stored(&b));
    }

    #[test]
    #[ignore]
    fn interjects_and_shows_agents() {
        let w = World::new("agents");
        let mut a = w.client();
        a.send(r#"调用工具 write_file 参数 {"path":"i.txt","content":"x"}"#.into());
        until(&mut [&mut a], "问", |c| c[0].asking().is_some());
        a.send("顺便只聊天".into());
        until(&mut [&mut a], "补充", |c| !c[0].hint.is_empty());
        a.answer("allow");
        until(&mut [&mut a], "做完", |c| idle(c[0]) && shows(c[0]).iter().any(|m| m == "> 顺便只聊天"));
        assert!(a.hint.is_empty());
        same_after_reopen(&mut a);
        a.new_conversation();
        a.send("派活测试".into());
        until(&mut [&mut a], "交回", |c| idle(c[0]) && shows(c[0]).iter().any(|m| m.contains("验收通过")));
        assert!(shows(&a).iter().any(|m| m.contains("子智能体「小助手」 1 步") || m.contains("子智能体「小助手」 0 步")), "{:?}", shows(&a));
        // 时间线：边干边攒的、大脑重启后从存档读的，是同一张图
        let picture = |b: &Brain| {
            let s = b.session();
            let agents: Vec<_> = s.agents.iter().map(|a| (a.name.clone(), a.parent, a.live, a.steps.iter().map(|p| (p.label.clone(), p.fail)).collect::<Vec<_>>())).collect();
            (agents, s.turns.iter().map(|t| t.1.clone()).collect::<Vec<_>>())
        };
        let live = picture(&a);
        assert_eq!((live.0.len(), live.0[1].0.as_str(), live.0[1].1, live.0[1].2), (2, "小助手", Some(0), false), "{live:?}");
        assert!(live.0[0].3.iter().any(|s| s.0.starts_with("delegate_task")) && !live.0[1].3.is_empty(), "{live:?}");
        for pid in w.pids() {
            Command::new("kill").arg("-9").arg(pid).status().unwrap();
        }
        until(&mut [&mut a], "断开", |c| !c[0].has_conn());
        let id = a.current().unwrap().to_string();
        let mut b = w.client();
        b.open(&id);
        until(&mut [&mut b], "从存档打开", |c| c[0].pending.is_empty() && c[0].agents.len() == 1);
        let again = picture(&b);
        assert_eq!(live.0, again.0);
        for b in [&a, &b] {
            assert!(!shows(b).iter().any(|m| m.contains("交回结果")), "交回的原文不该出现：{:?}", shows(b));
        }
        // 对话里子智能体那行也还在，接在派它的那次调用后面
        let row = |b: &Brain| shows(b).iter().flat_map(|m| m.lines()).skip_while(|l| !l.starts_with("delegate_task")).nth(1).unwrap_or("").to_string();
        assert!(row(&b).starts_with("子智能体「小助手」") && row(&b).ends_with("交回了"), "{:?}", shows(&b));
        assert_eq!(row(&a), row(&b));
        assert_eq!(live.1[0], again.1[0]);
    }

    #[test]
    #[ignore]
    fn survives_a_restarted_brain() {
        let w = World::new("restart");
        let mut a = w.client();
        say(&mut a, "只聊天");
        let before = shows(&a);
        for pid in w.pids() {
            Command::new("kill").arg("-9").arg(pid).status().unwrap();
        }
        until(&mut [&mut a], "断开", |c| !c[0].has_conn());
        assert!(!a.send("没连上".into()), "断了不该收话");
        a.attach(w.conn());
        until(&mut [&mut a], "重连", |c| c[0].connected() && idle(c[0]));
        assert_eq!(before, shows(&a));
        say(&mut a, "只聊天");
        assert_eq!(shows(&a).len(), 4);
    }

    #[test]
    #[ignore]
    fn says_why_it_cannot_connect() {
        let w = World::new("why");
        std::fs::remove_dir_all(w.root.join("work")).unwrap();
        let mut b = Brain::new();
        b.attach(w.conn());
        until(&mut [&mut b], "断开", |c| !c[0].has_conn());
        assert!(b.status.contains("目录不存在"), "{}", b.status);
        assert!(Path::new(&format!("{EDITH}/target/release/edith")).exists());
    }

    /// Friday 客户端那一头：起 edith-friday --attach，说 Friday 的远程协议
    struct Friday {
        conn: Conn,
        events: Vec<(String, Value)>,
    }

    impl Friday {
        fn new(w: &World) -> Friday {
            let gateway = "/Volumes/My Disk/edith.tools/tools/friday/target/release/edith-friday";
            let conn = Conn::spawn(gateway, &["--attach".into()], &w.envs(), "网关".into(), || {}).unwrap();
            let mut f = Friday { conn, events: Vec::new() };
            f.ask("hello", json!({ "protocol": 1, "client": { "name": "Friday", "version": "9.9.9", "platform": "macos", "kind": "desktop" }, "features": [] }));
            f
        }

        fn pump(&mut self) -> Option<(u64, Result<Value, (i64, String)>)> {
            match self.conn.rx.recv_timeout(Duration::from_millis(5)) {
                Ok(Incoming::Reply { id, result }) => return Some((id, result)),
                Ok(Incoming::Event { method, params }) => self.events.push((method, params)),
                Ok(Incoming::Closed(why)) => panic!("网关断了：{why}"),
                _ => {}
            }
            None
        }

        fn ask(&mut self, method: &str, params: Value) -> Value {
            let want = self.conn.request(method, params);
            let t = Instant::now();
            loop {
                assert!(t.elapsed() < Duration::from_secs(40), "网关没回 {method}");
                if let Some((id, result)) = self.pump()
                    && id == want
                {
                    return result.unwrap_or_else(|e| panic!("{method}：{e:?}"));
                }
            }
        }

        /// 等一个事件；同时让桌面端照常收
        fn until(&mut self, desk: &mut Brain, what: &str, done: impl Fn(&[(String, Value)], &Brain) -> bool) {
            let t = Instant::now();
            while !done(&self.events, desk) {
                assert!(t.elapsed() < Duration::from_secs(20), "等不到：{what}\n{:?}", self.events.iter().rev().take(4).collect::<Vec<_>>());
                self.pump();
                desk.poll();
            }
        }
    }

    /// 最近一次看到的会话里，这件工具是什么状态、它的卡片 id
    fn card(events: &[(String, Value)], path: &str) -> Option<(String, String)> {
        events.iter().rev().find_map(|(_, p)| {
            let nodes = p["conversation"]["nodes"].as_array().cloned().unwrap_or_else(|| vec![p["message"].clone()]);
            nodes.iter().flat_map(|n| n["blocks"].as_array().cloned().unwrap_or_default()).find_map(|b| {
                let t = &b["kind"]["tool"]["_0"];
                t["arguments"].to_string().contains(path).then(|| (t["status"].as_str().unwrap().to_string(), t["id"].as_str().unwrap().to_string()))
            })
        })
    }

    fn systems(w: &World) -> Vec<String> {
        let log = std::fs::read_to_string(w.root.join("requests.jsonl")).unwrap();
        log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter_map(|r| r["messages"][0]["content"].as_str().map(str::to_string)).collect()
    }

    /// 和 Friday 用同一个大脑：都看得到、谁批都行、批了另一边收掉；桌面端开着关着 Friday 的提示词一个字不变，关了不影响它
    fn shares_with_friday(friday_first: bool) {
        let w = World::new(if friday_first { "friday-first" } else { "desk-first" });
        let write = |n: &str| format!(r#"调用工具 write_file 参数 {{"path":"{n}","content":"x"}}"#);
        let file = |n: &str| w.root.join("work").join(n);
        let id = proto::new_id().to_uppercase();
        let (mut f, mut desk);
        if friday_first {
            f = Friday::new(&w);
            f.ask("conversation.create", json!({ "id": id }));
            f.ask("conversation.subscribe", json!({ "id": id }));
            f.ask("runner.submit", json!({ "conversationID": id, "text": "只聊天", "attachments": [] }));
            f.until(&mut Brain::new(), "Friday 单独说完", |e, _| format!("{:?}", e).contains("我是 EDITH"));
            desk = w.client();
        } else {
            desk = w.client();
            f = Friday::new(&w);
            f.ask("conversation.create", json!({ "id": id }));
            f.ask("conversation.subscribe", json!({ "id": id }));
            f.ask("runner.submit", json!({ "conversationID": id, "text": "只聊天", "attachments": [] }));
        }
        f.until(&mut desk, "闲下来", |_, d| d.summaries.iter().any(|s| !s.working && s.title == "只聊天"));
        assert_eq!(w.pids().len(), 1, "只该有一个大脑");
        let lower = id.to_lowercase();
        // Friday 的会话默认自动模式，不问；换成每次都问
        f.ask("runner.setPermissionMode", json!({ "conversationID": id, "mode": "default" }));
        desk.open(&lower);
        f.until(&mut desk, "打开", |_, d| idle(d) && shows(d).len() == 2);

        // Friday 里说的，桌面端批
        f.ask("runner.submit", json!({ "conversationID": id, "text": write("1.txt"), "attachments": [] }));
        f.until(&mut desk, "两边都问", |e, d| d.asking().is_some() && card(e, "1.txt").is_some_and(|c| c.0 == "awaitingApproval"));
        desk.answer("allow");
        f.until(&mut desk, "Friday 看到做完", |e, d| idle(d) && card(e, "1.txt").is_some_and(|c| c.0 == "succeeded"));
        assert!(file("1.txt").exists());

        // 桌面端说的，Friday 里拒绝
        desk.send(write("2.txt"));
        f.until(&mut desk, "两边都问", |e, d| d.asking().is_some() && card(e, "2.txt").is_some_and(|c| c.0 == "awaitingApproval"));
        let event = card(&f.events, "2.txt").unwrap().1;
        f.ask("runner.resolveApproval", json!({ "conversationID": id, "eventID": event, "approved": false }));
        f.until(&mut desk, "桌面端收掉", |_, d| idle(d) && d.approvals.is_empty());
        assert!(!file("2.txt").exists());
        assert!(shows(&desk).iter().any(|m| m.contains("2.txt · 没批准")), "{:?}", shows(&desk));
        same_after_reopen(&mut desk);

        // 桌面端关了：Friday 照常
        drop(desk);
        std::thread::sleep(Duration::from_millis(300));
        f.events.clear();
        f.ask("runner.submit", json!({ "conversationID": id, "text": "只聊天", "attachments": [] }));
        f.until(&mut Brain::new(), "桌面端关了 Friday 照常说完", |e, _| e.iter().any(|(m, p)| m == "runner" && p["generating"].as_array().is_some_and(|g| g.is_empty())));
        // 再打开；Friday 关了，桌面端照常
        desk = w.client();
        drop(f);
        desk.open(&lower);
        until(&mut [&mut desk], "打开", |d| idle(d[0]) && d[0].conv.as_ref().unwrap().loaded);
        say(&mut desk, "只聊天");
        assert_eq!(w.pids().len(), 1);

        // 会话的系统提示从头到尾一样（最后那一句 Friday 已经走了，它自己那行没了，是原来就有的）
        let all = systems(&w);
        let with_friday = &all[..all.len() - 1];
        assert!(with_friday.len() >= 5 && with_friday.iter().all(|s| *s == with_friday[0]), "系统提示变了");
        assert!(all.iter().all(|s| !s.contains("- desktop") && !s.contains("桌面端")));
    }

    #[test]
    #[ignore]
    fn shares_a_brain_friday_started() {
        shares_with_friday(true);
    }

    #[test]
    #[ignore]
    fn shares_a_brain_with_friday_coming_later() {
        shares_with_friday(false);
    }
}
