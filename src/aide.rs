//! 助手：替你盯着这台机器上所有会话的那一位（记着谁在干什么、做完了告诉你、替你转达），也能直接说话。
//! 它住在那台机器的 edith-friday 里，和 Friday 是同一个。对话照旧直接连大脑；只有打开这一页才另起一条连接
//! （`edith tools run edith-friday --attach`，说 Friday 的远程协议），没装就给个按钮装。
//! 画对话用的还是 chat.rs：打开这页时把它的那份换到 State.chat 上，关了换回去，选字、滚动、展开都是现成的。

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};

use base64::prelude::*;
use serde_json::{json, Value};

use crate::brain::{self, Block, Changed, Msg, Tool};
use crate::chat::{self, Chat};
use crate::composer::Composer;
use crate::gfx::{rgba, Quad, NO_CLIP};
use crate::pages::{Kind, Page};
use crate::proto::{Conn, Incoming};
use crate::settings::Tab;
use crate::text::Src;
use crate::plugins::News;
use crate::voice::{self, Talk, Told};
use crate::{inside, look, wrap, Hit, Opts, State, UserEvent};

/// 一次要多少条
const BATCH: usize = 60;

/// 日志里的一条：你说的、它说的、会话的回执、用的工具、说明
struct Entry {
    id: String,
    at: String,
    kind: String,
    text: String,
    data: Value,
    streaming: bool,
}

impl Entry {
    fn new(v: &Value) -> Entry {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Entry { id: s("id"), at: s("at"), kind: s("kind"), text: s("text"), data: v["data"].clone(), streaming: v["streaming"] == true }
    }

    /// 要你点头的：没有结局的审批、没回答的问题
    fn waiting(&self) -> bool {
        let state = |v: &Value| v["state"].as_str().unwrap_or("").to_string();
        if self.data["approvalEventID"].is_string() {
            return matches!(state(&self.data["approval"]).as_str(), "" | "resolving" | "failed");
        }
        self.data["question"].is_object() && state(&self.data["question"]) == "pending"
    }

    /// 画成对话里的一条；不给人看的（它自己说不用说的）是 None
    fn msg(&self) -> Option<Msg> {
        if self.data["silent"] == true {
            return None;
        }
        let files: Vec<&str> = self.data["attachments"].as_array().into_iter().flatten().filter_map(|f| f["path"].as_str()).collect();
        let mut blocks = match self.kind.as_str() {
            "user" => {
                let files: String = files.iter().map(|f| format!("\n附件：{f}")).collect();
                return Some(Msg::new(self.id.clone(), true, vec![Block::Text(format!("{}{files}", self.text))]));
            }
            "assistant" if self.text.is_empty() && self.streaming => vec![Block::Note("在想…".into())],
            "assistant" => vec![Block::Text(self.text.clone())],
            // 一行能说完的画一行，长的收着
            _ => {
                let mut lines = self.text.lines().filter(|l| !l.trim().is_empty());
                let head = lines.next().unwrap_or("").to_string();
                let rest = lines.collect::<Vec<_>>().join("\n");
                let tool = self.kind == "tool";
                let result = if tool { [self.data["arguments"].to_string(), self.data["result"].as_str().unwrap_or("").to_string()].join("\n") } else { rest };
                if result.trim().is_empty() {
                    vec![Block::Note(head)]
                } else {
                    let status = if tool { "用了工具" } else { "点开看" };
                    vec![Block::Tool(Box::new(Tool { id: self.id.clone(), name: head, status, result, ..Default::default() }))]
                }
            }
        };
        let settled = [&self.data["approval"]["text"], &self.data["question"]["answer"], &self.data["error"]];
        blocks.extend(settled.iter().filter_map(|v| v.as_str()).filter(|t| !t.is_empty()).map(|t| Block::Note(t.to_string())));
        blocks.extend(files.iter().map(|f| Block::Note(format!("附件：{f}"))));
        Some(Msg::new(self.id.clone(), false, blocks))
    }
}

/// 问出去的是什么
pub enum Ask {
    /// 定时任务（回的都是整份）；「/loop …」记进了哪段会话
    Loops,
    Loop(String),
    /// 语音输入
    Dictate,
    /// 插件、钩子（plugins.rs）：列、看一眼要装的、装、存
    Plugins,
    PluginLook,
    PluginInstall,
    Hooks,
    HooksSave,
    /// 本地模型（local.rs）；找模型、看有哪几档：第几次问的
    Stock,
    Hunt(u64),
    /// 传自己的声音、传好了让它做（timbre.rs）
    VoicePut,
    VoiceAdd,
    /// 试听：第几次点的
    VoiceTry(u64),
    /// 念回答的一段：第几次点的（aloud.rs）
    Read(u64),
    /// 接着看哪个后台命令
    Attach(String),
    /// 哪家的额度：地址、密钥名
    Usage(String, String),
    Hello,
    Subscribe,
    History,
    Say(String),
    Voice,
    Powers,
    Code(String),
    /// 六项能力用哪个（abilities.rs）
    Able,
    /// 自我改进（improve.rs，回的都是整份）
    Improve,
    /// 提示词的历史（prompts.rs，回的都是整份）；哪一版改了什么
    Prompts,
    PromptChanges(String),
    /// 数据放在哪（store.rs，回的都是整份）；开始搬
    Storage,
    Restart,
    /// 只看成没成
    Do(&'static str),
}

#[derive(Default)]
pub struct Aide {
    conn: Option<Conn>,
    asked: HashMap<u64, Ask>,
    /// 那台机器上开着的终端；它们说的、接上了的，等着交给 term.rs
    pub terminals: Vec<Value>,
    streams: Vec<(String, Value)>,
    /// 不在这页时，它的对话停在这里；在这页时停的是会话的那份
    chat: Option<Chat>,
    /// 现在 State.chat 是它的
    pub shown: bool,
    entries: Vec<Entry>,
    older: bool,
    changed: Changed,
    /// 问过能装哪些了（本地语音装没装）
    powered: bool,
    /// 看过有没有新版了
    checked: bool,
    /// 没发成、要还给输入框的；输入框里写着的（离开这页再回来还在）
    returned: String,
    draft: String,
    /// 助手的状态、设置，聊天工具，本地能力
    pub state: Value,
    pub channels: Vec<Value>,
    pub powers: Value,
    /// 那台的本地模型、在下的；问过了没有；模型列表该重新问了
    pub stock: Value,
    /// 六项能力用哪个（abilities.rs）
    pub able: crate::abilities::Able,
    pub stocked: bool,
    /// 哪个没下成
    pub unfetched: Option<String>,
    pub engines: bool,
    /// 在加的声音；做成了（叫什么）、没做成
    pub adding: Option<crate::timbre::Adding>,
    /// 在试听的那个、点到第几次了、回来的那次
    pub trying: Option<crate::timbre::Trying>,
    pub tries: u64,
    pub tried: Option<(u64, Result<Value, (i64, String)>)>,
    /// 念好的一段
    pub read: Option<(u64, Result<Value, (i64, String)>)>,
    pub added: Option<Result<String, String>>,
    /// 找模型问到第几次了、回来的那次
    pub hunts: u64,
    pub hunted: Option<(u64, Result<Value, (i64, String)>)>,
    working: usize,
    /// 没连上时说什么（空的是连上了）；没装
    pub status: String,
    pub missing: bool,
    installing: Option<Receiver<Result<(), String>>>,
    /// 说话：正开着的、那头报的（在听、在想、听到的字）
    talk: Option<Talk>,
    voice: Value,
    told: Option<Receiver<String>>,
    /// 语音输入那头最近报的（dictate.rs 来取）
    pub dictated: Option<Value>,
    /// 插件（没问过的是 None）、钩子；问过了；有一件在等着；那头回来的
    pub plugins: Option<Vec<Value>>,
    pub hooks: Value,
    pub plugged: bool,
    pub busy: bool,
    pub news: Option<News>,
    /// 绑定码：哪个聊天工具、几位数
    pub code: Option<(String, String)>,
    /// 没打开时来了新的
    pub fresh: bool,
    /// 定时任务（没问过、问不到的是 None）；打了「/loop …」等着送的：哪段会话、那句话
    pub loops: Option<Vec<Value>>,
    looped: bool,
    /// 自我改进（没问到的是空的）；那头太旧、不会这个
    pub improve: Value,
    pub improve_old: bool,
    pub prompts: Value,
    /// 数据放在哪；问过了；正在搬（它搬完就退，再连上才算完）
    pub storage: Value,
    pub stored: bool,
    pub sized: bool,
    /// 不让搬的原因
    pub unmoved: Option<String>,
    pub moving: bool,
    pub prompt_changes: Option<(String, Value)>,
    pub looping: Option<(String, String)>,
    /// 各家服务还剩多少
    pub usage: crate::usage::Usage,
    /// 哪段会话的存档变了，要重读
    noted: Option<String>,
    /// 说一声（没成的、推来的）
    pub note: Option<String>,
    pub alert: bool,
    seen: Option<String>,
}

impl Aide {
    pub fn connected(&self) -> bool {
        self.conn.is_some() && self.status.is_empty()
    }

    pub fn enabled(&self) -> bool {
        self.state["enabled"] == true
    }

    pub fn reacting(&self) -> bool {
        self.state["reacting"] == true
    }

    pub fn on_call(&self) -> bool {
        self.talk.is_some()
    }

    fn talking(&self) -> bool {
        self.voice["active"] == true
    }

    /// 等着你点头的：最近的先
    fn waiting(&self) -> Option<&Entry> {
        self.entries.iter().rev().take(200).find(|e| e.waiting())
    }

    pub fn sender(&self) -> Option<crate::proto::Sender> {
        self.conn.as_ref().map(Conn::sender)
    }

    pub fn ask(&mut self, method: &str, params: Value, what: Ask) {
        if let Some(conn) = self.conn.as_mut() {
            let id = conn.request(method, params);
            self.asked.insert(id, what);
        }
    }

    fn tell(&mut self, what: &'static str, method: &str, params: Value) {
        self.ask(method, params, Ask::Do(what));
    }

    fn attach(&mut self, conn: std::io::Result<Conn>) {
        self.asked.clear();
        self.missing = false;
        // 重连的：该问的、该报的再来一遍
        (self.looped, self.powered, self.plugged, self.stocked, self.busy, self.seen) = (false, false, false, false, false, None);
        (self.stored, self.sized) = (false, false);
        match conn {
            Ok(conn) => {
                self.conn = Some(conn);
                self.status = "正在连助手…".into();
                let client = json!({ "name": "EDITH", "version": env!("CARGO_PKG_VERSION"), "platform": std::env::consts::OS, "kind": "desktop" });
                self.ask("hello", json!({ "protocol": 1, "client": client, "features": [] }), Ask::Hello);
            }
            Err(e) => self.status = format!("起不了助手的连接：{e}"),
        }
    }

    fn poll(&mut self) {
        if let Some(done) = self.installing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.installing = None;
            (self.missing, self.status) = match done {
                Ok(()) => (false, String::new()),
                Err(e) => (true, format!("没装成：{e}")),
            };
        }
        if let Some(why) = self.told.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.hang_up();
            self.note = Some(why);
        }
        while let Some(message) = self.conn.as_ref().and_then(|c| c.rx.try_recv().ok()) {
            match message {
                Incoming::Reply { id, result } => {
                    if let Some(what) = self.asked.remove(&id) {
                        self.answered(what, result);
                    }
                }
                Incoming::Event { method, params } => self.event(&method, params),
                Incoming::Request { id, .. } => {
                    if let Some(conn) = self.conn.as_mut() {
                        conn.reply(id, Err((-32601, "这个客户端不接")));
                    }
                }
                Incoming::Closed(why) => {
                    self.conn = None;
                    self.added = Some(Err("和助手断开了，再试一次".into()));
                    self.trying = None;
                    self.read = Some((self.tries, Err((0, "和助手断开了，再试一次".into()))));
                    self.hunted = Some((self.hunts, Err((0, "和助手断开了，再试一次".into()))));
                    self.terminals.clear();
                    self.stop_talk();
                    self.dictated = Some(json!({ "active": false, "error": "和助手断开了" }));
                    self.missing = why.contains("没装 edith-friday");
                    self.status = if self.moving {
                        String::new()
                    } else if self.missing {
                        "这台机器还没有助手".into()
                    } else if why.contains("[install <工具>") {
                        "那台的 edith 太旧，没有助手：等它升级了再开".into()
                    } else {
                        format!("和助手断开了：{}", if why.is_empty() { "那头没说原因" } else { &why })
                    };
                    return;
                }
            }
        }
    }

    /// 路上推来的不带「默认缓存里还剩几个」，留着上次问的
    fn keep_storage(&mut self, mut state: Value) {
        if state["leftoverModels"].is_null() {
            state["leftoverModels"] = self.storage["leftoverModels"].take();
        }
        self.storage = state;
    }

    fn answered(&mut self, what: Ask, result: Result<Value, (i64, String)>) {
        match (what, result) {
            (Ask::Hello, Ok(v)) => {
                self.terminals = v["state"]["terminals"]["terminals"].as_array().cloned().unwrap_or_default();
                self.ask("assistant.subscribe", json!({ "count": BATCH }), Ask::Subscribe);
                self.ask("voice.state", json!({}), Ask::Voice);
            }
            (Ask::Subscribe, Ok(v)) => {
                self.status.clear();
                self.entries = v["entries"].as_array().into_iter().flatten().map(Entry::new).collect();
                self.older = self.entries.len() >= BATCH;
                self.channels = v["channels"].as_array().cloned().unwrap_or_default();
                self.state = v["state"].clone();
                self.board(&v["board"]);
                self.changed = Changed::Reset;
            }
            (Ask::History, Ok(v)) => {
                self.older = v["hasOlder"] == true;
                let known: std::collections::HashSet<&str> = self.entries.iter().map(|e| e.id.as_str()).collect();
                let mut all: Vec<Entry> = v["entries"].as_array().into_iter().flatten().map(Entry::new).filter(|e| !known.contains(e.id.as_str())).collect();
                all.append(&mut self.entries);
                self.entries = all;
                self.changed = self.changed.max(Changed::Older);
            }
            (Ask::Voice, Ok(v)) => self.voice = v,
            (Ask::Powers, Ok(v)) => self.powers = v,
            (Ask::Stock, Ok(v)) => self.stock = v,
            (Ask::Able, Ok(v)) => self.able.told(&v),
            (Ask::Able, Err((_, e))) => self.able.failed(e),
            (Ask::Improve, Ok(v)) => self.improve = v,
            (Ask::Improve, Err((-32601, _))) => self.improve_old = true,
            (Ask::Improve, Err((_, e))) => self.note = Some(e),
            (Ask::Prompts, Ok(v)) => self.prompts = v,
            (Ask::Prompts, Err((-32601, _))) => self.improve_old = true,
            (Ask::PromptChanges(id), Ok(v)) => self.prompt_changes = Some((id, v["changes"].clone())),
            (Ask::PromptChanges(_), Err((-32601, _))) => self.note = Some("那台的助手程序太旧，看不了，等它自己升级".into()),
            (Ask::Prompts | Ask::PromptChanges(_), Err((_, e))) => self.note = Some(e),
            (Ask::Storage, Ok(v)) => {
                if std::mem::take(&mut self.moving) && v["error"].is_null() {
                    self.note = Some(format!("搬好了：{}", v["dataDir"].as_str().unwrap_or("")));
                }
                self.keep_storage(v);
            }
            (Ask::Restart, Ok(_)) => self.moving = true,
            (Ask::Storage | Ask::Restart, Err((_, e))) => self.unmoved = Some(e),
            (Ask::Hunt(n), r) => self.hunted = Some((n, r)),
            (Ask::VoicePut, Ok(v)) => self.send_voice(v["path"].as_str()),
            (Ask::VoiceAdd, Ok(v)) => self.added = Some(Ok(v["voice"].as_str().unwrap_or("").into())),
            (Ask::VoicePut | Ask::VoiceAdd, Err((_, e))) => self.added = Some(Err(e)),
            (Ask::VoiceTry(n), r) => self.tried = Some((n, r)),
            (Ask::Read(n), r) => self.read = Some((n, r)),
            (Ask::Code(id), Ok(v)) => self.code = v["code"].as_str().map(|c| (id, c.to_string())),
            (Ask::Do(_), Ok(v)) => {
                if let Some(list) = v["channels"].as_array() {
                    self.channels = list.clone();
                }
                if v["config"].is_object() {
                    self.state["config"] = v["config"].clone();
                    self.state["enabled"] = v["config"]["enabled"].clone();
                }
                if v["powers"].is_array() {
                    self.powers = v;
                }
            }
            (Ask::Say(_), Ok(_)) => {}
            (Ask::Usage(url, secret), Ok(v)) => self.usage.told((url, secret), &v),
            // 旧的网关不会：菜单里不写就是了
            (Ask::Usage(..), Err(_)) => {}
            (Ask::Attach(id), Ok(v)) => self.streams.push((id, v)),
            // 刚好没了：列表马上会来
            (Ask::Attach(_), Err(_)) => {}
            (Ask::Loops, Ok(v)) => self.loops = v["tasks"].as_array().cloned(),
            (Ask::Loop(id), Ok(_)) => {
                self.noted = Some(id);
                self.ask("loops.list", json!({}), Ask::Loops);
            }
            (Ask::Loops, Err((_, e))) => {
                self.note = Some(e);
                self.loops.get_or_insert_default();
            }
            (Ask::Loop(_), Err((_, e))) => self.note = Some(format!("没建成：{e}")),
            (Ask::Hello | Ask::Subscribe, Err((_, e))) => self.status = format!("连不上助手：{e}"),
            (Ask::Say(text), Err((_, e))) => {
                self.returned = text;
                self.note = Some(format!("没发出去：{e}"));
            }
            (Ask::Voice, Err((_, e))) => {
                self.stop_talk();
                self.voice["error"] = json!(e);
            }
            (Ask::Dictate, Err((code, e))) => self.dictated = Some(json!({ "active": false, "error": if code == -32601 { "那台的助手程序太旧，等它自己升级" } else { &e } })),
            (Ask::Dictate, Ok(_)) => {}
            (Ask::Plugins, Ok(v)) => self.plugins = v["plugins"].as_array().cloned(),
            (Ask::Plugins, Err((_, e))) => {
                self.note = Some(e);
                self.plugins.get_or_insert_default();
            }
            (Ask::PluginLook, r) => self.news = Some(News::Found(r.map_err(|e| e.1))),
            (Ask::PluginInstall, r) => {
                if let Ok(v) = &r {
                    self.plugins = v["plugins"].as_array().cloned();
                }
                self.news = Some(News::Installed(r.map(drop).map_err(|e| e.1)));
            }
            (Ask::Hooks, Ok(v)) => self.hooks = v,
            (Ask::Hooks, Err((_, e))) => self.note = Some(e),
            (Ask::HooksSave, Ok(v)) => {
                self.hooks = v["state"].clone();
                self.news = Some(News::Saved(v["error"].as_str().unwrap_or("").into()));
            }
            (Ask::HooksSave, Err((_, e))) => self.news = Some(News::Saved(e)),
            (Ask::Do(what), Err((_, e))) => self.note = Some(format!("{what}没成：{e}")),
            (Ask::History, Err(_)) => self.older = false,
            (Ask::Powers | Ask::Stock | Ask::Code(_), Err((_, e))) => self.note = Some(e),
        }
    }

    fn board(&mut self, board: &Value) {
        let all = board["machines"].as_array().into_iter().flatten().flat_map(|m| m["entries"].as_array().into_iter().flatten());
        self.working = all.filter(|e| e["status"] == "running").count();
    }

    fn event(&mut self, method: &str, params: Value) {
        match method {
            "assistant.entry" => {
                let entry = Entry::new(&params["entry"]);
                self.changed = self.changed.max(Changed::Live);
                match self.entries.iter_mut().rev().find(|e| e.id == entry.id) {
                    Some(old) => *old = entry,
                    None => {
                        self.fresh |= !self.shown && entry.kind != "user" && entry.data["silent"] != true;
                        self.entries.push(entry);
                    }
                }
            }
            "assistant.state" => self.state = params,
            "assistant.board" => self.board(&params["board"]),
            "assistant.channels" => self.channels = params["channels"].as_array().cloned().unwrap_or_default(),
            // 回到聊天工具里的不在这里再叫一遍
            "assistant.push" => self.alert |= params["targets"].as_array().is_none_or(Vec::is_empty),
            "assistant.reset" => self.ask("assistant.subscribe", json!({ "count": BATCH }), Ask::Subscribe),
            "powers" => self.powers = params,
            "models" => self.stock = params,
            "modelsFailed" => self.unfetched = Some(format!("{} 没下成：{}", params["id"].as_str().unwrap_or(""), params["message"].as_str().unwrap_or(""))),
            "engines" => self.engines = true,
            "terminals" => self.terminals = params["terminals"].as_array().cloned().unwrap_or_default(),
            "term.output" => self.streams.push((String::new(), params)),
            "loops" => self.loops = params["tasks"].as_array().cloned(),
            "improve" => self.improve = params,
            "prompts" => self.prompts = params,
            "storage" => self.keep_storage(params),
            "voice.state" => {
                if params["active"] != true {
                    self.stop_talk();
                }
                self.voice = params;
            }
            // 装了、关了插件
            "scripts" => self.plugged = false,
            "voice.dictation" => self.dictated = Some(params),
            "voice.audio" => {
                if let (Some(talk), Ok(pcm)) = (&self.talk, BASE64_STANDARD.decode(params["pcm"].as_str().unwrap_or(""))) {
                    talk.play(&pcm);
                }
            }
            "voice.clearAudio" => self.talk.iter().for_each(Talk::clear),
            "voice.duck" => self.talk.iter().for_each(|t| t.lower(params["on"] == true)),
            "voice.pause" => self.talk.iter().for_each(|t| t.pause(params["paused"] == true)),
            _ => {}
        }
    }

    /// 往上翻到头了：再要一批
    fn load_older(&mut self) {
        if self.older && !self.asked.values().any(|a| matches!(a, Ask::History)) && let Some(at) = self.entries.first().map(|e| e.at.clone()) {
            self.ask("assistant.history", json!({ "before": at, "limit": BATCH }), Ask::History);
        }
    }

    // ---------------- 说话 ----------------

    fn stop_talk(&mut self) {
        (self.talk, self.told) = (None, None);
        self.voice["active"] = json!(false);
    }

    pub fn hang_up(&mut self) {
        if self.talk.is_some() {
            self.tell("挂断", "voice.stop", json!({}));
        }
        self.stop_talk();
    }

    fn call(&mut self, wake: impl Fn() + Send + 'static) {
        let Some(sender) = self.conn.as_ref().map(Conn::sender) else { return };
        let (tx, rx) = channel();
        self.told = Some(rx);
        self.ask("voice.start", json!({ "inputSampleRate": voice::HEARD, "outputSampleRate": voice::SAID }), Ask::Voice);
        self.trying = None;
        // 先要设备：没有麦克风、不给用的话马上就知道
        self.talk = Some(Talk::start(true, true, move |told| match told {
            Told::Heard(pcm) => {
                let bytes: Vec<u8> = pcm.iter().flat_map(|v| v.to_le_bytes()).collect();
                sender.tell("voice.feed", json!({ "pcm": BASE64_STANDARD.encode(bytes) }));
            }
            Told::Playing(on) => sender.tell("voice.playing", json!({ "playing": on })),
            Told::Low => {}
            Told::Failed(why) => {
                let _ = tx.send(why);
                wake();
            }
        }));
    }

    /// 本地语音这项能力现在怎么样
    pub fn speech(&self) -> &Value {
        self.powers["powers"].as_array().into_iter().flatten().find(|p| p["id"] == "voice").unwrap_or(&Value::Null)
    }
}

impl State {
    /// 助手这页开着（不算它的设置）
    pub fn at_aide(&self) -> bool {
        // 设置盖着它时也算
        [&self.page, &self.back].into_iter().flatten().any(|p| matches!(p.kind, Kind::Aide))
    }

    pub fn open_aide(&mut self, o: &Opts) {
        let mut field = Composer::new(&mut self.text.fs, chat::FONT);
        field.wide = Some(600.0);
        field.set(&self.aide.draft.clone());
        let mut p = Page::new(Kind::Aide);
        p.fields = vec![field];
        self.page = Some(p);
        self.reach_aide(o);
    }

    /// 断开过（它升级了、重启了）、又用得着：把断开那句清掉，下一帧就重连
    pub fn retry_aide(&mut self) {
        if self.aide.conn.is_none() && !self.aide.missing && self.aide.installing.is_none() {
            self.aide.status.clear();
        }
    }

    /// 没连着就连
    pub fn reach_aide(&mut self, o: &Opts) {
        if self.aide.conn.is_some() || self.aide.missing || self.aide.installing.is_some() {
            return;
        }
        let Some(place) = &self.place else { return };
        let (program, args, envs) = crate::edith_command(o, place, &["tools", "run", "edith-friday", "--attach"]);
        let proxy = self.proxy.clone();
        self.aide.attach(Conn::spawn(&program, &args, &envs, "助手".into(), move || {
            let _ = proxy.send_event(UserEvent::Wake);
        }));
    }

    /// 头一回连上这台的助手：悄悄看一眼有没有新版（没有就什么也不做；装上的下回生效）
    fn update_aide(&self, o: &Opts) {
        let Some(place) = &self.place else { return };
        let (program, args, envs) = crate::edith_command(o, place, &["tools", "update", "edith-friday"]);
        std::thread::spawn(move || {
            let _ = crate::net::command(program).args(args).envs(envs).stdin(std::process::Stdio::null()).output();
        });
    }

    fn install_aide(&mut self, o: &Opts) {
        let Some(place) = &self.place else { return };
        let (program, args, envs) = crate::edith_command(o, place, &["tools", "install", "edith-friday"]);
        let (tx, rx) = channel();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let done = crate::net::command(program).args(args).envs(envs).stdin(std::process::Stdio::null()).output();
            let _ = tx.send(match done {
                Ok(out) if out.status.success() => Ok(()),
                Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("那头没说原因").to_string()),
                Err(e) => Err(e.to_string()),
            });
            let _ = proxy.send_event(UserEvent::Wake);
        });
        self.aide.status = "正在下载、装上（四十多 MB）…".into();
        self.aide.installing = Some(rx);
    }

    /// 换了地方：那台的助手不看了
    pub fn drop_aide(&mut self) {
        (self.page, self.back) = (None, None);
        self.swap_chat();
        self.aide = Aide::default();
        self.carrying = None;
    }

    /// 打开、关了这页：画着的对话换成它的 / 换回会话的
    fn swap_chat(&mut self) {
        let want = self.at_aide();
        if want == self.aide.shown {
            return;
        }
        let other = self.aide.chat.take().unwrap_or_else(Chat::new);
        self.aide.chat = Some(std::mem::replace(&mut self.chat, other));
        self.aide.shown = want;
        self.hold = crate::Hold::None;
        self.chat.repaint();
        if want {
            self.aide.fresh = false;
            self.aide.changed = self.aide.changed.max(Changed::All);
        }
    }

    /// 每帧、每次醒来：收它说的，画着的对话跟着变
    pub fn follow_aide(&mut self, o: &Opts) {
        let installing = self.aide.installing.is_some();
        self.aide.poll();
        if installing && self.aide.installing.is_none() && self.at_aide() {
            self.reach_aide(o);
        }
        // 从设置直接点进来的：没连过就连；连上了问一次能装哪些
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::AideSettings)) {
            if self.aide.conn.is_none() && self.aide.status.is_empty() {
                self.reach_aide(o);
            } else if self.aide.connected() && !std::mem::replace(&mut self.aide.powered, true) {
                self.aide.ask("powers.subscribe", json!({}), Ask::Powers);
            }
        }
        self.follow_loops(o);
        self.follow_store(o);
        self.follow_plugins(o);
        self.follow_local(o);
        self.follow_abilities();
        self.follow_timbre();
        self.follow_bring(o);
        self.follow_give(o);
        self.follow_sweep();
        self.follow_usage(o);
        self.follow_terminals(o);
        self.swap_chat();
        if let Some(note) = self.aide.note.take() {
            self.say(note);
        }
        if std::mem::take(&mut self.aide.alert) && !self.front {
            self.brain.alert = true;
        }
        // 没发成的还给输入框
        if self.at_aide() && !self.in_sheet() && !self.aide.returned.is_empty() {
            let text = std::mem::take(&mut self.aide.returned);
            if let Some(f) = self.page.as_mut().map(|p| &mut p.fields[0]).filter(|f| f.text.is_empty()) {
                f.set(&text);
            }
        }
        // 正看着哪段：它就不用再来说一遍
        if self.aide.connected() {
            if !std::mem::replace(&mut self.aide.checked, true) {
                self.update_aide(o);
            }
            let now = self.brain.current().filter(|_| self.focused && self.page.is_none()).map(str::to_string);
            if now != self.aide.seen {
                self.aide.tell("报在看哪段", "assistant.presence", json!({ "conversationID": now }));
                self.aide.seen = now;
            }
        }
        if !self.aide.shown {
            return;
        }
        let changed = std::mem::take(&mut self.aide.changed);
        if changed == Changed::No {
            return;
        }
        if changed == Changed::Reset {
            self.chat.clear();
        }
        let msgs: Vec<(Msg, bool)> = self.aide.entries.iter().filter_map(|e| Some((e.msg()?, e.streaming))).collect();
        let older = self.chat.msg_ids().first().and_then(|id| msgs.iter().position(|m| m.0.id == *id)).unwrap_or(0);
        if older > 0 {
            self.chat.prepend_messages(msgs[..older].iter().map(|m| brain::view(&m.0, &[], &self.open)).collect());
        }
        let same = self.chat.msg_ids().iter().zip(&msgs).take_while(|(a, m)| **a == m.0.id).count();
        self.chat.truncate_messages(same);
        for (i, (m, writing)) in msgs.iter().enumerate() {
            let view = brain::view(m, &[], &self.open);
            if i >= same {
                self.chat.push_message(view, *writing);
            } else {
                self.chat.update_message(i, view, *writing);
            }
        }
        if !msgs.last().is_some_and(|m| m.1) {
            self.chat.settle();
        }
    }

    /// 后台命令：这段会话开过的话，连上才看得到
    fn follow_terminals(&mut self, o: &Opts) {
        for (id, v) in std::mem::take(&mut self.aide.streams) {
            if id.is_empty() {
                self.terms.output(v["id"].as_str().unwrap_or(""), v["data"].as_str().unwrap_or(""));
            } else {
                self.terms.attached(&id, &v);
            }
        }
        if self.aide.conn.is_none() {
            self.terms.lost();
            if self.aide.status.is_empty() && self.brain.commanded() {
                self.reach_aide(o);
            }
            return;
        }
        for (method, params) in self.terms.sending() {
            self.aide.ask(method, params, Ask::Do("传到终端"));
        }
    }

    /// 定时任务：看着那页时问一遍；打了「/loop …」的连上就送
    fn follow_loops(&mut self, o: &Opts) {
        let looking = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Agents | Kind::Improve(_) | Kind::Prompts(_)));
        if (looking || self.aide.looping.is_some()) && self.aide.conn.is_none() && self.aide.status.is_empty() {
            self.reach_aide(o);
        }
        if self.aide.connected() {
            if looking && !std::mem::replace(&mut self.aide.looped, true) {
                self.aide.ask("loops.list", json!({}), Ask::Loops);
                self.aide.ask("improve.get", json!({}), Ask::Improve);
                self.aide.ask("prompts.get", json!({}), Ask::Prompts);
            }
            if let Some((id, text)) = self.aide.looping.take() {
                self.aide.ask("runner.submit", json!({ "conversationID": id, "text": text }), Ask::Loop(id));
            }
        } else if self.aide.conn.is_none() && !self.aide.status.is_empty() && let Some((_, text)) = self.aide.looping.take() {
            // 连不上：话还回去
            let why = if self.aide.missing { "定时任务要先装助手：设置 › 助手".into() } else { self.aide.status.clone() };
            self.say(why);
            if self.composer.text.is_empty() {
                self.composer.set(&text);
            }
        }
        // 正在干的等它干完（新建的「多久一次」马上就跑第一次）
        if let Some(id) = self.aide.noted.take_if(|id| !self.brain.busy(id)) {
            self.brain.reread(&id);
        }
    }

    /// 点开、收起了哪一行
    pub fn touch_aide(&mut self) {
        self.aide.changed = self.aide.changed.max(Changed::All);
    }

    /// 回车：发给它；正问着你的，就是回答
    pub fn say_to_aide(&mut self) {
        let Some(text) = self.page.as_ref().map(|p| p.fields[0].text.trim().to_string()).filter(|t| !t.is_empty()) else { return };
        if !self.aide.connected() {
            return self.say("还没连上助手".into());
        }
        if !self.aide.enabled() {
            return self.say("助手关着：先打开它".into());
        }
        let asked = self.aide.waiting().and_then(|e| e.data["question"]["id"].as_str()).map(str::to_string);
        match asked {
            Some(id) => self.aide.tell("回答", "assistant.answerQuestion", json!({ "id": id, "answer": { "answers": [], "reply": text } })),
            None => self.aide.ask("assistant.say", json!({ "text": text }), Ask::Say(text.clone())),
        }
        if let Some(p) = self.page.as_mut() {
            p.fields[0].take();
            self.aide.draft.clear();
        }
        self.chat.at_bottom = true;
    }

    /// 点了这页（和它的设置）上的什么；归这里管的回 true
    pub fn press_aide(&mut self, hit: Hit, o: &Opts) -> bool {
        let config = |st: &State, key: &str| st.aide.state["config"][key].clone();
        let channel = |st: &State, i: usize| st.aide.channels.get(i).map(|c| (c["id"].clone(), c["enabled"] != false));
        if self.press_loop(hit) || self.press_plugin(hit) || self.press_local(hit) || self.press_abilities(hit) || self.press_improve(hit) || self.press_prompts(hit) || self.press_store(hit) || self.press_sweep(hit) || self.press_timbre(hit) || self.press_bring(hit, o) || self.press_give(hit, o) || self.press_viewer(hit) {
            return true;
        }
        match hit {
            Hit::Aide if self.at_aide() => self.page = None,
            Hit::Aide => self.open_aide(o),
            Hit::AideInstall => self.install_aide(o),
            Hit::AideRetry => self.reach_aide(o),
            Hit::AideStop => {
                self.aide.talk.iter().for_each(Talk::clear);
                let method = if self.aide.talking() { "voice.interrupt" } else { "assistant.stop" };
                self.aide.tell("停下", method, json!({}));
            }
            Hit::AideSwitch(key) => {
                let on = config(self, key) == true;
                self.aide.tell("改设置", "assistant.settings.update", json!({ key: !on }));
            }
            Hit::AidePush(rule) => self.aide.tell("改设置", "assistant.settings.update", json!({ "pushRule": rule })),
            Hit::AideEngine(i) => {
                let id = if i == 0 { json!("") } else { self.aide.state["engines"][i - 1]["id"].clone() };
                self.aide.tell("换模型", "assistant.settings.update", json!({ "brainEngineID": id }));
            }
            Hit::AideDecide(yes) => {
                if let Some((event, id)) = self.aide.waiting().map(|e| (e.data["approvalEventID"].clone(), e.id.clone())) {
                    self.aide.tell("转达", "assistant.resolveApproval", json!({ "machineID": "local", "eventID": event, "approved": yes, "entryID": id }));
                }
            }
            Hit::AideChoose(i) => {
                if let Some(q) = self.aide.waiting().map(|e| e.data["question"].clone()) {
                    let answers: Vec<Value> = q["questions"][0]["options"].get(i).map(|o| o["label"].clone()).into_iter().collect();
                    self.aide.tell("回答", "assistant.answerQuestion", json!({ "id": q["id"], "answer": { "answers": answers } }));
                }
            }
            Hit::AideTalk if self.aide.talk.is_some() => self.aide.hang_up(),
            Hit::AideTalk => {
                let proxy = self.proxy.clone();
                self.aide.call(move || {
                    let _ = proxy.send_event(UserEvent::Wake);
                });
            }
            Hit::AideSpeech => {
                self.aide.tell("装语音", "powers.install", json!({ "id": "voice" }));
            }
            Hit::ChannelSwitch(i) => {
                if let Some((id, on)) = channel(self, i) {
                    self.aide.tell("开关", "assistant.channels.update", json!({ "id": id, "enabled": !on }));
                }
            }
            Hit::ChannelCode(i) => {
                if let Some((id, _)) = channel(self, i) {
                    self.aide.ask("assistant.channels.bindCode", json!({ "id": id }), Ask::Code(id.as_str().unwrap_or("").into()));
                }
            }
            Hit::ChannelRemove(i) => {
                if let Some((id, _)) = channel(self, i) {
                    self.aide.tell("删掉", "assistant.channels.remove", json!({ "id": id }));
                }
                self.unconfirm();
            }
            Hit::ChannelAdd(kind) => {
                let mut p = Page::new(Kind::Channel(kind));
                p.fields = (0..if kind == "schat" { 2 } else { 1 }).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
                p.fields.last_mut().unwrap().secret = true;
                self.sheet(p);
            }
            _ => return false,
        }
        true
    }

    /// 加聊天工具那张表填好了
    pub fn save_channel(&mut self) {
        let Some(Page { kind: Kind::Channel(kind), fields, .. }) = &self.page else { return };
        let (kind, token) = (*kind, fields.last().unwrap().text.trim().to_string());
        let server = if kind == "schat" { fields[0].text.trim().to_string() } else { String::new() };
        if token.is_empty() || (kind == "schat" && server.is_empty()) {
            return;
        }
        let options = if server.is_empty() { json!({}) } else { json!({ "server": server }) };
        self.aide.tell("加聊天工具", "assistant.channels.add", json!({ "kind": kind, "options": options, "token": token }));
        self.open_tab(Tab::Aide);
    }

    // ---------------- 画 ----------------

    fn aide_field(&self, area: [f32; 4]) -> [f32; 4] {
        let w = (area[2] - 48.0).min(760.0);
        let lines = self.page.as_ref().and_then(|p| p.fields.first()).map_or(chat::LINE, |f| f.lines_h);
        let h = (lines.min(chat::LINE * 8.0) + 24.0).max(48.0);
        [area[0] + (area[2] - w) / 2.0, area[1] + area[3] - h - 16.0, w, h]
    }

    /// 对话画在哪：上面留一行标题，下面留输入框和要你点头的
    pub fn aide_list(&self, area: [f32; 4]) -> [f32; 4] {
        let r = self.aide_field(area);
        let top = area[1] + 44.0;
        [area[0], top, area[2], (r[1] - self.aide_card_h(r[2]) - 8.0 - top).max(0.0)]
    }

    /// 输入框上面那张卡片：在说话的样子、要你点头的（说着话也看得见）。几行字、几个按钮
    #[allow(clippy::type_complexity)]
    fn aide_card(&self, w: f32) -> Option<(Vec<String>, Vec<(String, u32, Hit)>)> {
        let a = &self.aide;
        let (mut text, mut all) = (Vec::new(), Vec::new());
        if a.talk.is_some() {
            let (state, heard) = (a.voice["state"].as_str().unwrap_or(""), a.voice["caption"].as_str().unwrap_or(""));
            let heard = format!("{}{heard}", a.voice["pending"].as_str().unwrap_or(""));
            text.push(match state {
                _ if !a.talking() => "正在接通…".into(),
                _ if !heard.is_empty() => format!("在听：{heard}"),
                "thinking" => "在想…".into(),
                "speaking" => "在说…（它说的时候听不到你，要打断点「停」）".into(),
                _ => "在听，直接说就行".into(),
            });
            if matches!(state, "thinking" | "speaking") {
                all.push(("停".to_string(), look::FILL3, Hit::AideStop));
            }
            all.push(("挂断".into(), look::RED_BG, Hit::AideTalk));
        }
        if let Some(e) = a.waiting() {
            let q = &e.data["question"]["questions"][0];
            if e.data["approval"]["state"] == "resolving" {
                text.push("正在转达…".into());
            } else if e.data["approvalEventID"].is_string() {
                text.push(e.text.clone());
                all.splice(0..0, [("批准".into(), look::GREEN_BG, Hit::AideDecide(true)), ("拒绝".into(), look::FILL3, Hit::AideDecide(false))]);
            } else if q.is_object() {
                text.push(format!("{}\n{}", e.data["question"]["session"].as_str().unwrap_or(""), q["question"].as_str().unwrap_or("")).trim().to_string());
                let options = q["options"].as_array().into_iter().flatten().enumerate();
                all.splice(0..0, options.map(|(i, o)| (o["label"].as_str().unwrap_or("").to_string(), if i == 0 { look::TINT } else { look::FILL3 }, Hit::AideChoose(i))));
            }
        }
        (!text.is_empty()).then(|| (text.iter().flat_map(|t| wrap(t, 13.5, w - 36.0)).collect(), all))
    }

    fn aide_card_h(&self, w: f32) -> f32 {
        self.aide_card(w).map_or(0.0, |(lines, buttons)| lines.len().min(8) as f32 * 21.0 + if buttons.is_empty() { 34.0 } else { 74.0 })
    }

    pub fn draw_aide(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let r = self.aide_field(area);
        let (x, right) = (r[0], r[0] + r[2]);
        let y = area[1] + 10.0;
        let connected = self.aide.connected();
        let mut all: Vec<(&str, u32, Hit)> = vec![("设置", look::FILL2, Hit::Settings(Tab::Aide)), ("关闭", look::FILL2, Hit::ClosePicker)];
        let reacting = connected && self.aide.reacting();
        if connected && self.aide.enabled() && self.aide.talk.is_none() {
            all.insert(0, ("说话", look::FILL2, Hit::AideTalk));
        }
        if reacting && self.aide.talk.is_none() {
            all.insert(0, ("停下", look::FILL2, Hit::AideStop));
        }
        if !connected {
            all.remove(0);
        }
        let left = self.buttons(right, y, &all, NO_CLIP, quads);
        let w = self.words("助手", 15.0, true, x, y + 4.0, 80.0, NO_CLIP, look::INK);
        let note = match (connected && self.aide.enabled(), reacting, self.aide.working) {
            (false, ..) => String::new(),
            (_, true, _) => "在想…".into(),
            (_, _, 0) => "没有会话在干活".into(),
            (_, _, n) => format!("{n} 段会话在干活"),
        };
        self.words(&note, 12.0, false, x + w + 12.0, y + 6.5, left - x - w - 24.0, NO_CLIP, look::DIM);

        // 还用不了：说清楚为什么、下一步点什么
        let mid = area[1] + area[3] * 0.36;
        let stuck: Option<(String, Option<(&str, Hit)>)> = if !connected {
            let next = if self.aide.missing && self.aide.installing.is_none() {
                Some(("装上", Hit::AideInstall))
            } else if self.aide.conn.is_none() && self.aide.installing.is_none() {
                Some(("再连一次", Hit::AideRetry))
            } else {
                None
            };
            Some((self.aide.status.clone(), next))
        } else if !self.aide.enabled() {
            Some(("助手现在关着。打开后它盯着这台机器上的会话：做完了、等你批准了告诉你，你说一句它替你转达".into(), Some(("打开助手", Hit::AideSwitch("enabled")))))
        } else if self.aide.entries.is_empty() {
            Some(("跟它说一句试试，比如「现在都在忙什么」".into(), None))
        } else {
            None
        };
        if let Some((text, next)) = stuck {
            let lines = wrap(&text, 14.0, (r[2] - 40.0).min(520.0));
            for (i, line) in lines.iter().enumerate() {
                let (k, lw, _) = self.text.label(line, 14.0, false, None);
                self.text.push(Src::Label(k), area[0] + (area[2] - lw) / 2.0, mid + i as f32 * 23.0, NO_CLIP, look::DIM);
            }
            if let Some((label, hit)) = next {
                let lw = self.text.label(label, 13.0, false, None).1 + 22.0;
                self.button(area[0] + (area[2] - lw) / 2.0, mid + lines.len() as f32 * 23.0 + 12.0, label, look::TINT, look::INK, hit, quads);
            }
        }
        if !connected {
            return;
        }

        if let Some((mut lines, buttons)) = self.aide_card(r[2]) {
            let more = lines.len() > 8;
            lines.truncate(8);
            if more {
                lines[7] = "……".into();
            }
            let h = self.aide_card_h(r[2]);
            let y = r[1] - h - 6.0;
            quads.push(Quad::new(x, y, r[2], h, rgba(if self.aide.talk.is_some() { look::FILL2 } else { look::AMBER_BG }, 1.0), 16.0, NO_CLIP));
            for (i, line) in lines.iter().enumerate() {
                self.words(line, 13.5, false, x + 16.0, y + 12.0 + i as f32 * 21.0, r[2] - 32.0, NO_CLIP, look::INK);
            }
            let mut bx = x + 14.0;
            for (label, bg, hit) in buttons {
                bx += self.button(bx, y + h - 40.0, &label, bg, look::INK, hit, quads)[2] + 8.0;
            }
        }
        quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL1, 1.0), 16.0, NO_CLIP));
        // 字从哪开始和 draw_field 的一样：点哪、输入法的框都按它算
        self.hits.push(([r[0] + 6.0, r[1] + 4.0, r[2] - 12.0, r[3] - 8.0], Hit::Field(0)));
        let on = self.focus_id() == Some(0) && !self.in_terminal();
        let clip = [r[0], r[1] + 6.0, r[0] + r[2], r[1] + r[3] - 6.0];
        let source = self.source(0);
        let State { page, text, aide, .. } = self;
        let field = &mut page.as_mut().unwrap().fields[0];
        field.wide = Some(r[2] - 32.0);
        aide.draft.clone_from(&field.text);
        field.draw(Src::Field(source), r[0] + 16.0, r[1] + 12.0, r[3] - 24.0, clip, text, quads, "跟助手说…  Enter 发送，Shift+Enter 换行", on);
        if self.chat.near_top(area[3]) {
            self.aide.load_older();
        }
    }

    /// 设置里它的那页
    pub fn draw_aide_settings(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "", "住在那台机器上，和 Friday 里的是同一个", quads);
        if !self.aide.connected() {
            self.words(&self.aide.status.clone(), 13.0, false, x, y, w, NO_CLIP, look::DIM);
            if self.aide.missing && self.aide.installing.is_none() {
                self.button(x, y + 30.0, "装上", look::TINT, look::INK, Hit::AideInstall, quads);
            } else if self.aide.conn.is_none() && self.aide.installing.is_none() {
                self.button(x, y + 30.0, "再连一次", look::TINT, look::INK, Hit::AideRetry, quads);
            }
            return;
        }
        let (top, bottom) = (y - 6.0, area[1] + area[3]);
        let clip = [area[0], top, area[0] + area[2], bottom];
        let config = self.aide.state["config"].clone();
        let channels = self.aide.channels.clone();
        let engines: Vec<String> = self.aide.state["engines"].as_array().into_iter().flatten().map(|e| match self.brain.models.iter().find(|m| e["id"] == json!(m.id)) {
            Some(m) => self.brain.model_name(m),
            None => e["title"].as_str().unwrap_or("").to_string(),
        }).collect();
        let total = 580.0 + self.aide.speech()["voices"].as_array().map_or(0, Vec::len) as f32 * 12.0 + channels.len() as f32 * 50.0 + engines.len() as f32 * 18.0;
        let mut ry = top - self.scrolled(top, bottom, total);

        let on = |key: &str| config[key] == true;
        self.card([x, ry, w, 150.0], 50.0, clip, quads);
        for (key, name, about) in [
            ("enabled", "助手", "盯着这台机器上的会话，替你转达；关了它什么都不做"),
            ("autoContinue", "没做到的让它接着做", "一轮做完它对照你的要求看一遍，差的直接让会话补上；关着先问你"),
            ("confirmDestructive", "删除类的先问你", "你让它转达的活里有删东西、不好撤回的，先跟你确认"),
        ] {
            self.switch(x + w - 14.0, ry + 15.0, on(key), Hit::AideSwitch(key), clip, quads);
            self.words(name, 14.0, false, x + 14.0, ry + 6.0, w - 84.0, clip, look::INK);
            self.words(about, 11.5, false, x + 14.0, ry + 27.0, w - 84.0, clip, look::FAINT);
            ry += 50.0;
        }

        self.words("什么时候叫你", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        ry += 40.0;
        let mut bx = x;
        for (rule, label) in [("important", "要紧的"), ("all", "都叫"), ("none", "不叫")] {
            let bg = if config["pushRule"] == rule { look::TINT } else { look::FILL2 };
            bx += self.button_in(bx, ry, label, bg, look::INK, Hit::AidePush(rule), clip, quads)[2] + 6.0;
        }
        ry += 40.0;

        self.words("用哪个模型", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        ry += 40.0;
        bx = x;
        let now = config["brainEngineID"].as_str().unwrap_or("").to_string();
        let ids: Vec<Value> = self.aide.state["engines"].as_array().into_iter().flatten().map(|e| e["id"].clone()).collect();
        for (i, label) in std::iter::once("跟新对话一样".to_string()).chain(engines).enumerate() {
            let lw = self.text.label(&label, 13.0, false, None).1 + 22.0;
            if bx > x && bx + lw > x + w {
                (bx, ry) = (x, ry + 34.0);
            }
            let chosen = if i == 0 { now.is_empty() } else { ids[i - 1] == json!(now) };
            bx += self.button_in(bx, ry, &label, if chosen { look::TINT } else { look::FILL2 }, look::INK, Hit::AideEngine(i), clip, quads)[2] + 6.0;
        }
        ry += 40.0;

        self.words("语音", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        ry += 36.0;
        let speech = self.aide.speech().clone();
        let (line, install) = match speech["status"].as_str().unwrap_or("") {
            "" if self.aide.powers["refreshing"] == true || self.aide.powers.is_null() => ("正在看这台能不能用…".to_string(), false),
            "" => (format!("这台用不了：{}", Some(self.aide.powers["indexError"].as_str().unwrap_or("")).filter(|e| !e.is_empty()).unwrap_or("还没有给这种机器的本地语音")), false),
            "notInstalled" => (format!("还没装。听写和念话都在那台机器上做（{}）", speech["downloadSizeText"].as_str().unwrap_or("")), true),
            "downloading" => (format!("正在装：{}", speech["statusText"].as_str().unwrap_or("")), false),
            "failed" => (format!("没起来：{}", speech["error"].as_str().unwrap_or("")), true),
            _ => ("装好了：在助手页点「说话」".into(), false),
        };
        let left = if install { self.buttons(x + w, ry - 2.0, &[("装上", look::TINT, Hit::AideSpeech)], clip, quads) } else { x + w };
        self.words(&line, 12.5, false, x, ry + 4.0, left - x - 12.0, clip, look::DIM);
        ry += 34.0;
        let confirm = self.page.as_ref().and_then(|p| p.confirm);
        ry = self.draw_voices(x, ry, w, confirm, clip, quads);

        self.words("聊天工具", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        self.buttons(x + w, ry + 8.0, &[("加 SChat", look::FILL2, Hit::ChannelAdd("schat")), ("加 Telegram", look::FILL2, Hit::ChannelAdd("telegram"))], clip, quads);
        ry += 44.0;
        if channels.is_empty() {
            self.words("还没有。加上后不在电脑前也能在手机上跟它说话、批准", 12.5, false, x, ry, w, clip, look::FAINT);
        }
        self.card([x, ry, w, channels.len() as f32 * 50.0], 50.0, clip, quads);
        let (x, w) = (x + 14.0, w - 28.0);
        for (i, c) in channels.iter().enumerate() {
            let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
            let off = c["enabled"] == false;
            let r = [x - 10.0, ry + 3.0, w + 20.0, 44.0];
            let over = inside(r, self.mouse.0, self.mouse.1) && self.mouse.1 > top;
            if over {
                quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL2, 1.0), 6.0, clip));
            }
            let asked = confirm == Some(i);
            let all: &[(&str, u32, Hit)] = if asked {
                &[("删掉", look::RED_BG, Hit::ChannelRemove(i)), ("留着", look::FILL3, Hit::Unconfirm)]
            } else {
                &[("绑定码", look::FILL3, Hit::ChannelCode(i)), (if off { "打开" } else { "关掉" }, look::FILL3, Hit::ChannelSwitch(i)), ("删掉…", look::FILL3, Hit::Confirm(i))]
            };
            let left = if over || asked { self.buttons(x + w, ry + 10.0, all, clip, quads) } else { x + w };
            let bad = s("status") == "error";
            let owners: Vec<&str> = c["owners"].as_array().into_iter().flatten().filter_map(|o| o["name"].as_str()).collect();
            let mut detail = match self.aide.code.as_ref().filter(|(id, _)| *id == s("id")) {
                Some((_, code)) => format!("在 {} 里给机器人发：/bind {code}（30 分钟内，用一次）", s("title")),
                None if owners.is_empty() => format!("{} · 还没绑人：点「绑定码」", s("statusText")),
                None => format!("{} · 绑了 {}", s("statusText"), owners.join("、")),
            };
            detail = detail.trim_start_matches(" · ").to_string();
            self.words(&s("title"), 14.0, false, x, ry + 5.0, left - x - 12.0, clip, if off { look::DIM } else { look::INK });
            self.words(&detail, 11.5, false, x, ry + 26.0, left - x - 12.0, clip, if bad { look::RED } else { look::FAINT });
            ry += 50.0;
        }
    }

    /// 打开设置里它的那页
    pub fn list_aide(&mut self) {
        self.aide.code = None;
        self.sheet(Page::new(Kind::AideSettings));
        self.aide.powered = false;
    }

    pub fn draw_channel_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Channel(kind)) = self.page.as_ref().map(|p| &p.kind) else { return };
        let schat = *kind == "schat";
        let (title, note) = if schat { ("加 SChat", "机器人的 token 存在那台机器的密钥库里") } else { ("加 Telegram", "找 @BotFather 建一个机器人，把它给的 token 填进来") };
        let (x, w, mut y) = self.draw_head(area, 640.0, title, note, quads);
        if schat {
            self.words("服务器", 13.0, false, x, y + 9.0, 60.0, NO_CLIP, look::SOFT);
            self.draw_field(0, [x + 60.0, y, w - 60.0, 36.0], "https://…", NO_CLIP, quads);
            y += 46.0;
        }
        self.words("token", 13.0, false, x, y + 9.0, 60.0, NO_CLIP, look::SOFT);
        self.draw_field(if schat { 1 } else { 0 }, [x + 60.0, y, w - 60.0, 36.0], "", NO_CLIP, quads);
        self.draw_save(x, y + 50.0, w, quads);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 那头：说 Friday 远程协议里助手和语音那几句，收到的记下来
    const FAKE: &str = r#"
import base64, json, sys
log = open(sys.argv[1], "w", buffering=1)
def out(v): print(json.dumps({"jsonrpc": "2.0", **v}), flush=True)
def event(m, p): out({"method": m, "params": p})
feeds = 0
state = lambda s, c="": {"available": True, "active": True, "state": s, "caption": c, "pending": "", "error": ""}
for line in sys.stdin:
    m = json.loads(line); method, p = m["method"], m["params"]
    log.write(method + " " + json.dumps(p, ensure_ascii=False)[:200] + "\n")
    result = {}
    if method == "assistant.subscribe":
        result = {"state": {"enabled": True, "reacting": False, "config": {}}, "channels": [], "board": {"machines": [{"entries": [{"status": "running"}, {"status": "idle"}]}]}, "entries": [
            {"id": "1", "at": "2026-12-22T10:00:00Z", "kind": "user", "text": "都在忙什么"},
            {"id": "2", "at": "2026-12-22T10:00:01Z", "kind": "assistant", "text": "两段在跑", "data": {}},
            {"id": "3", "at": "2026-12-22T10:00:02Z", "kind": "assistant", "text": "不用说", "data": {"silent": True}},
            {"id": "4", "at": "2026-12-22T10:00:03Z", "kind": "receipt", "text": "等确认｜甲\n删掉 a.txt", "data": {"approvalEventID": "E1"}}]}
    elif method == "assistant.resolveApproval":
        event("assistant.entry", {"entry": {"id": "4", "at": "x", "kind": "receipt", "text": "等确认｜甲\n删掉 a.txt", "data": {"approvalEventID": "E1", "approval": {"state": "approved", "text": "已批准"}}}})
    elif method.startswith("loops."):
        tasks = [{"id": "L1", "content": "看邮件", "trigger": {"kind": "interval", "minutes": 60}, "paused": p.get("paused", False)}]
        result = {"tasks": [] if method == "loops.remove" else tasks}
    elif method == "runner.submit":
        event("loops", {"tasks": [{"id": "L1"}, {"id": "L2"}]})
    elif method == "assistant.history":
        result = {"entries": [{"id": "0", "at": "2026-12-22T09:00:00Z", "kind": "notice", "text": "助手开了"}], "hasOlder": False}
    elif method == "assistant.say" and p["text"] == "坏的":
        out({"id": m["id"], "error": {"code": 4, "message": "没有模型"}}); continue
    elif method in ("voice.start", "voice.state"):
        result = state("listening") if method == "voice.start" else {"active": False}
    elif method == "voice.dictate":
        event("voice.dictation", {"active": True, "text": "看日志", "error": ""})
    elif method == "voice.dictateStop":
        out({"id": m["id"], "error": {"code": -32601, "message": "没有这个方法"}}); continue
    elif method == "voice.feed":
        feeds += 1
        if feeds == 10:
            event("voice.state", state("listening", "你好"))
            event("voice.audio", {"pcm": base64.b64encode(b"\x10\x20" * 12000).decode()})
    if "id" in m: out({"id": m["id"], "result": result})
"#;

    fn until(a: &mut Aide, what: &str, done: impl Fn(&Aide) -> bool) {
        let t = std::time::Instant::now();
        while !done(a) {
            assert!(t.elapsed().as_secs() < 15, "等不到：{what}（{}）", a.status);
            a.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    #[cfg(unix)]
    fn talks_to_the_assistant() {
        let root = std::env::temp_dir().join(format!("edith-aide-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (log, said) = (root.join("log"), root.join("said.pcm"));
        let mut a = Aide::default();
        let args = ["-u", "-c", FAKE, &log.to_string_lossy()].map(str::to_string);
        a.attach(Conn::spawn("python3", &args, &[], "测试".into(), || {}));
        until(&mut a, "连上", Aide::connected);
        assert!(a.enabled() && a.working == 1 && !a.older);
        // 不用说的那条不画；回执收成一行
        let shown: Vec<Msg> = a.entries.iter().filter_map(Entry::msg).collect();
        assert_eq!(shown.iter().map(|m| (m.id.as_str(), m.user)).collect::<Vec<_>>(), [("1", true), ("2", false), ("4", false)]);
        assert!(matches!(&shown[2].blocks[0], Block::Tool(t) if t.name == "等确认｜甲" && t.result == "删掉 a.txt"));
        // 要你点头的：批了就不问了
        assert_eq!(a.waiting().map(|e| e.id.as_str()), Some("4"));
        a.tell("转达", "assistant.resolveApproval", json!({ "eventID": "E1", "approved": true }));
        until(&mut a, "批准写回", |a| a.waiting().is_none());
        // 往上翻
        a.older = true;
        a.load_older();
        a.load_older();
        until(&mut a, "前面的", |a| a.entries.len() == 5);
        assert!(a.entries[0].id == "0" && !a.older && a.changed >= Changed::Older);
        // 没发成的话还回来
        a.ask("assistant.say", json!({ "text": "坏的" }), Ask::Say("坏的".into()));
        until(&mut a, "没发成", |a| a.returned == "坏的" && a.note.as_deref() == Some("没发出去：没有模型"));

        // 定时任务：列、暂停、建一个（记进了哪段会话）、删
        let paused = |a: &Aide| a.loops.as_ref().and_then(|l| l.first()).map(|t| t["paused"] == true);
        a.ask("loops.list", json!({}), Ask::Loops);
        until(&mut a, "列出来", |a| paused(a) == Some(false));
        a.ask("loops.setPaused", json!({ "id": "L1", "paused": true }), Ask::Loops);
        until(&mut a, "暂停", |a| paused(a) == Some(true));
        a.ask("runner.submit", json!({ "conversationID": "C", "text": "/loop 1h 看邮件" }), Ask::Loop("C".into()));
        until(&mut a, "记进会话", |a| a.noted.as_deref() == Some("C") && a.loops.as_ref().is_some_and(|l| l.len() == 1));
        a.ask("loops.remove", json!({ "id": "L1" }), Ask::Loops);
        until(&mut a, "删掉", |a| a.loops.as_ref().is_some_and(Vec::is_empty));

        // 说话：假麦克风一直有声音，听到「你好」，念半秒；念的时候不往那头送
        unsafe {
            std::env::set_var("EDITH_MIC", "while :; do head -c 640 /dev/zero; sleep 0.02; done");
            std::env::set_var("EDITH_SPEAKER", format!("cat > '{}'", said.display()));
        }
        a.call(|| {});
        until(&mut a, "听到", |a| a.voice["caption"] == "你好");
        let lines = || std::fs::read_to_string(&log).unwrap().lines().map(|l| l.chars().take(60).collect::<String>()).collect::<Vec<_>>();
        until(&mut a, "念完", |_| lines().iter().any(|l| l.contains(r#""playing": false"#)));
        a.hang_up();
        assert!(!a.on_call() && !a.talking());
        until(&mut a, "挂断", |_| lines().iter().any(|l| l.starts_with("voice.stop")));
        let all = lines();
        let at = |what: &str| all.iter().position(|l| l.contains(what)).unwrap();
        let during = &all[at(r#""playing": true"#)..at(r#""playing": false"#)];
        assert!(during.iter().all(|l| !l.starts_with("voice.feed")), "{during:?}");
        let pcm = std::fs::read(&said).unwrap();
        assert_eq!(pcm.chunks_exact(2).filter(|b| b == b"\x10\x20").count(), 12000, "该放的都放了");

        // 语音输入：听到的、旧的那头不认得、断了
        a.ask("voice.dictate", json!({ "sampleRate": 16000 }), Ask::Dictate);
        until(&mut a, "听写", |a| a.dictated.as_ref().is_some_and(|v| v["text"] == "看日志"));
        a.ask("voice.dictateStop", json!({}), Ask::Dictate);
        until(&mut a, "太旧", |a| a.dictated.as_ref().is_some_and(|v| v["error"].as_str().is_some_and(|e| e.contains("太旧"))));

        // 没装的认得出来
        a.attach(Conn::spawn("sh", &["-c".into(), "echo 'edith：没装 edith-friday：edith tools install edith-friday' >&2; exit 1".into()], &[], "测试".into(), || {}));
        until(&mut a, "没装", |a| a.missing);
        let _ = std::fs::remove_dir_all(&root);
    }
}
