//! 助手：替你盯着这台机器上所有会话的那一位（记着谁在干什么、做完了告诉你、替你转达），也能直接说话。
//! 它住在那台机器的 edith-friday 里，和 Friday 是同一个。对话照旧直接连大脑；只有打开这一页才另起一条连接
//! （`edith tools run edith-friday --attach`，说 Friday 的远程协议），没装就给个按钮装。
//! 画对话用的还是 chat.rs：打开这页时把它的那份换到 State.chat 上，关了换回去，选字、滚动、展开都是现成的。

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::prelude::*;
use serde_json::{json, Value};

use crate::brain::{self, Attachment, Block, Changed, Command, Job, Msg, Pref, Tool};
use crate::chat::{self, Chat};
use crate::composer::Composer;
use crate::dictate::Wave;
use crate::doing::{THINKING, WORKING, WRITING};
use crate::gfx::{Quad, NO_CLIP};
use crate::icon::Icon;
use crate::inset::Seat;
use crate::pages::{Kind, Page};
use crate::parley::{self, In, Parley};
use crate::proto::{Answer, Conn, Incoming};
use crate::settings::Tab;
use crate::shapes::{Shape, Sign};
use crate::text::Src;
use crate::timeline::{self, Track};
use crate::usage::Rest;
use crate::plugins::News;
use crate::voice::{self, Talk, Told};
use crate::when;
use crate::fitting::Need;
use crate::{keys_w, look, quiz, wrap, Hit, Opts, State, UserEvent, TEXT_X};

/// 一次要多少条
const BATCH: usize = 60;
/// 说着话的卡片里，图标占多宽
const TALK: f32 = 30.0;
const GONE: &str = "后台程序断开了，再试一次";
/// 连着多久算稳：这之后断了自己再接
const STEADY: std::time::Duration = std::time::Duration::from_secs(60);
/// 那台没装助手：换目录时隔这么久才再看一眼
const LACKED: std::time::Duration = std::time::Duration::from_secs(600);

/// 交了几回都断在半路的不再交：说不定就是它把那头弄断的
const TRIES: u8 = 3;

/// 给它的一句，或者对它一张卡片的回答。应了才算到：断线时留着，连上了再交
struct Word {
    /// 打的字、附件；点的回答没有字能还给输入框
    text: String,
    files: Vec<Attachment>,
    params: Value,
    at: Instant,
    /// 交过几回；正等着回话
    tries: u8,
    out: bool,
}

impl Word {
    /// 是回答的话，哪张卡片；要批准的是哪条回执
    fn card(&self) -> Option<&str> {
        self.params["id"].as_str().or(self.params["entryID"].as_str())
    }

    /// 答的是这一条
    fn about(&self, e: &Entry) -> bool {
        self.card().is_some_and(|id| if self.nods() { e.id == id } else { e.data["question"]["id"] == id })
    }

    /// 批准、拒绝
    fn nods(&self) -> bool {
        self.params["eventID"].is_string()
    }

    /// 「连上就发」那行写什么
    fn shown(&self) -> String {
        if !self.text.is_empty() {
            return self.text.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        if self.nods() {
            return if self.params["approved"] == true { "批准" } else { "拒绝" }.into();
        }
        let files = self.files.iter().map(|f| f.name.as_str());
        let picked = self.params["answer"]["answers"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let all = files.chain(picked).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("、");
        if all.is_empty() { "跳过".into() } else { all }
    }
}

/// 日志里的一条：你说的、它说的、会话的回执、用的工具、说明
struct Entry {
    id: String,
    at: String,
    kind: String,
    text: String,
    data: Value,
    streaming: bool,
    /// 从哪说的（微信、通话……空的、desktop 是在这里打的）；它的回答是半路被打断的
    source: String,
    interrupted: bool,
}

impl Entry {
    fn new(v: &Value) -> Entry {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Entry { id: s("id"), at: s("at"), kind: s("kind"), text: s("text"), data: v["data"].clone(), streaming: v["streaming"] == true, source: s("source"), interrupted: v["interrupted"] == true }
    }

    /// 要你点头的：没有结局的审批、没回答的问题
    fn waiting(&self) -> bool {
        let state = |v: &Value| v["state"].as_str().unwrap_or("").to_string();
        if self.data["approvalEventID"].is_string() {
            return matches!(state(&self.data["approval"]).as_str(), "" | "resolving" | "failed");
        }
        self.data["question"].is_object() && state(&self.data["question"]) == "pending"
    }

    fn time(&self) -> String {
        when::hour(brain::parse_iso(&self.at))
    }

    /// 那行前面放哪个图标
    fn icon(&self) -> Icon {
        match self.kind.as_str() {
            "tool" => match self.data["name"].as_str().unwrap_or("") {
                "post_detail" | "send_file" => Icon::File,
                "send_voice" => Icon::Speaker,
                name => brain::icon_of(name),
            },
            // 会话的回执：现在怎么样了；闲着的看这一轮怎么结束的
            "receipt" => match (self.data["status"].as_str(), self.data["brief"]["status"].as_str()) {
                (Some("approval" | "question"), _) | (_, Some("question")) => Icon::Chat,
                (Some("quota"), _) | (_, Some("quota")) => Icon::Clock,
                (Some("error"), _) | (_, Some("error")) => Icon::Close,
                (_, Some("stopped")) => Icon::Stop,
                _ => Icon::Check,
            },
            _ => Icon::File,
        }
    }

    /// 这个工具是哪条回复里用的
    fn within(&self) -> Option<&str> {
        self.data["reply"].as_str().filter(|_| self.kind == "tool")
    }

    /// 用的工具那一行；点开看参数和结果
    fn tool(&self) -> Block {
        // 写的是「转达 · 本机 #17f2 · …」：第一段是做了什么
        let head = self.text.lines().next().unwrap_or("");
        let (name, brief) = head.split_once(" · ").unwrap_or((head, ""));
        let brief = if brief.is_empty() { brain::brief(&self.data["arguments"]) } else { brief.into() };
        // 对话里也有的工具叫一样的名字；会话那几样助手有自己的叫法
        let (raw, shared) = (self.data["name"].as_str().unwrap_or(""), brain::tool_title(self.data["name"].as_str().unwrap_or("")));
        let name = if shared == raw || raw.contains("_session") { name.to_string() } else { shared };
        let status = if self.data["ok"] == false { "失败" } else { "用了工具" };
        let result = self.data["result"].as_str().unwrap_or("").to_string();
        // 派出去的记着是哪次调用（旧的后台程序不记）：点了到卡片里看它们
        let id = if self.data["call"].is_string() { format!("{}{}", crate::crew::SENT, self.id) } else { self.id.clone() };
        Block::Tool(Box::new(Tool { id, name, brief, status, arguments: self.data["arguments"].clone(), result, icon: Some(self.icon()), ..Default::default() }))
    }

    /// 它说的话，用的工具插在说到那儿的地方（offset：UTF-16 的第几个，同 Friday）
    fn told(&self, tools: &[&Entry]) -> Vec<Block> {
        let (mut blocks, mut done) = (Vec::new(), 0);
        for tool in tools {
            let mut left = tool.data["offset"].as_u64().unwrap_or(0);
            let at = self.text.char_indices().find(|(_, c)| {
                let here = left == 0;
                left = left.saturating_sub(c.len_utf16() as u64);
                here
            });
            let at = at.map_or(self.text.len(), |(at, _)| at).max(done);
            blocks.extend([Block::Text(self.text[done..at].trim().to_string()), tool.tool()]);
            done = at;
        }
        blocks.push(Block::Text(self.text[done..].trim_start_matches(|c| done > 0 && c == '\n').to_string()));
        blocks.retain(|b| !matches!(b, Block::Text(t) if t.trim().is_empty()));
        blocks
    }

    /// 你说的那句。定时任务到点交给它的：怎么收尾那几句是说给模型的
    fn said(&self) -> String {
        if self.source.starts_with("loop:") { brain::shown(&self.text) } else { self.text.clone() }
    }

    /// 什么时候，毫秒
    fn moment(&self) -> i64 {
        brain::parse_iso(&self.at) * 1000
    }

    /// 给不给人看：它自己说不用说的不给；在想、还没出字的由输入框上面那条说着（doing.rs）
    fn shown(&self) -> bool {
        self.data["silent"] != true && !(self.kind == "assistant" && self.text.is_empty() && self.streaming)
    }

    /// 带的文件。你说的带的是一串路径，它发来的还写着名字
    fn files(&self) -> Vec<&str> {
        self.data["attachments"].as_array().into_iter().flatten().filter_map(|f| f.as_str().or(f["path"].as_str())).collect()
    }

    /// 画成对话里的一条，tools 是它用的工具；不给人看的是 None
    fn msg(&self, tools: &[&Entry]) -> Option<Msg> {
        if !self.shown() {
            return None;
        }
        let files = self.files();
        let mut blocks = match self.kind.as_str() {
            "user" => {
                let timed = self.source.starts_with("loop:");
                let mut m = Msg::new(self.id.clone(), true, vec![Block::Text(self.said())]);
                m.files = files.iter().map(|f| f.to_string()).collect();
                // 在这台说的后面写着「语音」
                let from = if timed || ["", "desktop", "voice"].contains(&&*self.source) { String::new() } else { format!("来自 {} · ", place(&self.source)) };
                m.from = Some(format!("{from}{}{}", if self.data["spoken"] == true { "语音 · " } else { "" }, self.time()));
                return Some(m);
            }
            "assistant" => self.told(tools),
            "tool" => vec![self.tool()],
            "notice" => {
                let mut all = vec![Block::Middle(self.text.trim().to_string(), false)];
                // 声纹没认出来的那句：其实是你（嗓子哑了、换了麦克风），点一下记住
                if self.data["voiceConfirmed"] == true {
                    all.push(Block::Middle("记住了：14 天内都认得这个声音".into(), false));
                } else if self.data["voiceprintVector"].as_array().is_some_and(|v| !v.is_empty()) {
                    all.push(Block::Press("是我说的".into(), format!("{}{}", crate::doc::MINE, self.id)));
                }
                all
            }
            // 一行能说完的画一行，长的收着
            _ => {
                let mut lines = self.text.lines().filter(|l| !l.trim().is_empty());
                let mut head = lines.next().unwrap_or("").to_string();
                if self.kind == "receipt" {
                    head = format!("{head} · {}", self.time());
                }
                let result = lines.collect::<Vec<_>>().join("\n");
                if result.is_empty() {
                    vec![Block::Note(head)]
                } else {
                    vec![Block::Tool(Box::new(Tool { id: self.id.clone(), brief: head, status: "点开看", result, icon: Some(self.icon()), ..Default::default() }))]
                }
            }
        };
        let settled = [&self.data["approval"]["text"], &self.data["question"]["answer"]];
        blocks.extend(settled.iter().filter_map(|v| v.as_str()).filter(|t| !t.is_empty()).map(|t| Block::Note(t.to_string())));
        // 给看的长内容：收着，点开看（同 Friday）
        blocks.extend(self.data["details"].as_str().filter(|t| !t.trim().is_empty()).map(|t| Block::Fold("给看的内容".into(), t.to_string())));
        // 念给你听的（发成语音了，正文里没有）
        blocks.extend(self.data["voices"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).map(|v| Block::Note(format!("语音：{v}"))));
        if self.kind == "assistant" && !self.streaming {
            let lost: Vec<(&String, &Value)> = self.data["delivery"].as_object().into_iter().flatten().filter(|(_, how)| how["ok"] == false).collect();
            let there = !["", "desktop", "voice", "notice"].contains(&&*self.source) && !lost.iter().any(|(to, _)| **to == self.source);
            let how = [self.interrupted.then(|| "被打断".to_string()), there.then(|| format!("已回复到 {}", place(&self.source)))];
            let how = how.into_iter().flatten().collect::<Vec<_>>().join(" · ");
            blocks.extend((!how.is_empty()).then_some(Block::Note(how)));
            let mut fail = |what: String| blocks.push(Block::Note(format!("{}{what}", brain::FAILED)));
            self.data["error"].as_str().filter(|e| !e.is_empty()).into_iter().for_each(|e| fail(e.to_string()));
            for (to, how) in lost {
                fail(format!("没发到 {}：{}", place(to), how["error"].as_str().unwrap_or("")));
            }
        }
        // 发给你的文件：图直接画出来，点了放大；别的点名字打开
        let mut m = Msg::new(self.id.clone(), false, blocks);
        m.files = files.iter().map(|f| f.to_string()).collect();
        Some(m)
    }
}

impl Aide {
    /// 助手页上的一条条，和它还在写没有
    fn talk(&self) -> Vec<(Msg, bool)> {
        use std::collections::{HashMap, HashSet};
        // 用的工具画在用它的那条回复里；那条不给看的、没拿到的，照旧自己一行
        let shown: HashSet<&str> = self.entries.iter().filter(|e| e.kind == "assistant" && e.shown()).map(|e| e.id.as_str()).collect();
        let known: HashSet<&str> = self.entries.iter().map(|e| e.id.as_str()).collect();
        let within = |e: &'_ Entry| e.within().and_then(|id| shown.get(id).copied());
        let mut used: HashMap<&str, Vec<&Entry>> = HashMap::new();
        for e in &self.entries {
            within(e).into_iter().for_each(|id| used.entry(id).or_default().push(e));
        }
        let mut msgs: Vec<(Msg, bool)> = Vec::new();
        let (mut using, mut day, today) = (false, None, when::today());
        for e in self.entries.iter().filter(|e| within(e).is_none()) {
            // 用它们的那条、连着的前几个还在更早那批里：等那批来了再画。先画的话那批一到就并过去了，对不上位置，画面跳走
            let lone = |e: &Entry| e.kind == "tool" && e.within().is_none_or(|id| !known.contains(id));
            if self.older && msgs.is_empty() && lone(e) {
                continue;
            }
            let Some(m) = e.msg(used.get(&*e.id).map_or(&[], |t| t)) else { continue };
            // 换了一天隔开；最上面那天的等前面的都来了再写（不然补上来的在它上面）
            let on = when::date(brain::parse_iso(&e.at));
            if day.map_or(!self.older, |day| day != on) {
                msgs.push((Msg::new(format!("day:{}", e.id), false, vec![Block::Middle(when::named(on, today), true)]), false));
                using = false;
            }
            day = Some(on);
            // 连着用的几个工具算一条：收成一行
            match msgs.last_mut().filter(|_| using && e.kind == "tool") {
                Some((last, _)) => last.blocks.extend(m.blocks),
                None => msgs.push((m, e.streaming)),
            }
            using = e.kind == "tool";
        }
        for block in msgs.iter_mut().flat_map(|m| &mut m.0.blocks) {
            if let Block::Tool(t) = block {
                self.mark(t);
            }
        }
        msgs
    }
}

/// 从哪说的、发到哪，写给人看（同 Friday 的 sourceLabel）
fn place(source: &str) -> String {
    if let Some(on) = source.strip_prefix("call:") {
        return format!("{} 通话", place(on));
    }
    if let Some(on) = source.strip_prefix("p2ptext:") {
        return format!("{} P2P 文字", place(on));
    }
    match source {
        "" | "desktop" => "桌面端",
        "voice" => "语音",
        "weixin" => "微信",
        "telegram" => "Telegram",
        "wecom" => "企业微信",
        "feishu" => "飞书",
        "dingtalk" => "钉钉",
        _ if source.starts_with("schat") => "SChat",
        _ => source,
    }
    .to_string()
}

/// 正在答的卡片：前几题答了什么、这一题（多选的）勾了哪几个
#[derive(Default)]
struct Picks {
    card: String,
    done: Vec<String>,
    on: std::collections::BTreeSet<usize>,
}

/// 卡片上写什么、这一题的选项。几题的一题一题来（picks.done 是前面答了的），多选的勾好了再往下
fn asked(card: &Value, picks: &Picks) -> (String, Vec<(String, String)>) {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let all = card["questions"].as_array().map_or(&[][..], Vec::as_slice);
    let Some(q) = all.get(picks.done.len()) else { return (s(card, "session"), Vec::new()) };
    let mut lines = vec![s(card, "session")];
    if all.len() > 1 {
        lines.push(format!("第 {} 题，共 {} 题", picks.done.len() + 1, all.len()));
    }
    lines.push(s(q, "question") + if q["multiple"] == true { "（可以多选）" } else { "" });
    let options = q["options"].as_array().map_or(&[][..], Vec::as_slice);
    (lines.join("\n").trim().to_string(), options.iter().map(|o| (s(o, "label"), s(o, "detail"))).collect())
}

/// 对话最后面要你点头、回答的那张卡片：几行字、问题的选项（能不能多选）、几个按钮；能接着做的在 next.rs
#[derive(Default)]
struct Card {
    text: Vec<String>,
    options: Vec<crate::quiz::Choice>,
    many: bool,
    keys: Vec<(String, u32, Hit)>,
}

/// 问出去的是什么
pub enum Ask {
    /// 给派出去的一个补的那句（crew.rs）
    Tell(String),
    /// 定时任务（回的都是整份）；「/loop …」记进了哪段会话
    Loops,
    Loop(String),
    /// 语音输入
    Dictate,
    /// 登记声纹、登记过没有（print.rs）
    Enroll,
    Print,
    /// 插件、钩子（plugins.rs）：列、看一眼要装的、装、存
    Plugins,
    PluginLook,
    PluginInstall,
    Hooks,
    HooksSave,
    /// 脚本工具（scripts.rs）：列、存哪个、它以前的几版
    Scripts,
    /// 成绩（marks.rs）
    Marks,
    /// 扫码接入（channels.rs）开始了没有
    Scan,
    ScriptSave(String),
    ScriptBefore(String),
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
    /// 在那台的后台程序里开一个终端
    Shell(String),
    /// 哪家的额度：地址、密钥名
    Usage(String, String),
    /// 存哪家的控制台登录
    Console(String, String),
    Hello,
    Subscribe,
    History,
    /// 排在最前面的那句
    Word,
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
    /// 输入框里能打的「/」命令
    Commands,
    /// 网页里选着的字（web.rs）；是不是剪切
    Picked(bool),
    /// 从 Friday 搬归它管的那几样（bring.rs）：列、搬
    Bring,
    Brought,
    /// 开机后也自己起来（next.rs）
    Boot,
    /// 只看成没成
    Do(&'static str),
    /// 装上要用的（fitting.rs）
    Fit,
    /// 顺便叫它去看看，不成也不说
    Nudge,
}

#[derive(Default)]
pub struct Aide {
    conn: Option<Conn>,
    /// 它那页点开着的几行（opened.rs）
    pub open: std::collections::HashSet<String>,
    /// 一连几次进不去了，什么时候再试
    turned: u32,
    again: Option<Instant>,
    /// 什么时候看出来那台没装的
    lacked: Option<Instant>,
    /// 等着回音的；是不是人点了要做的（act）
    asked: HashMap<u64, (Ask, bool)>,
    /// 那台机器上开着的终端；它们说的、接上了的，等着交给 term.rs
    /// 断线时留着，接上了换成新的
    pub terminals: Vec<Value>,
    /// 那台的后台程序能留着人自己开的终端（term.rs 的 Stay）
    pub shells: bool,
    /// 接上过几次：终端那边看它变了就把后台命令重新接一遍
    pub hellos: u32,
    /// 智能体开的网页（web.rs）：有哪些、来的一张画面、正看着哪个（它、多宽、多高）、复制来的
    pub browser: Value,
    pub frame: Option<Value>,
    pub watching: Option<(String, u32, u32)>,
    pub picked: Option<(String, bool)>,
    /// 网页里下的文件，后来的在后面
    pub loads: Vec<crate::web::Load>,
    streams: Vec<(String, Value)>,
    /// 不在这页时，它的对话停在这里；在这页时停的是会话的那份
    chat: Option<Chat>,
    /// 现在 State.chat 是它的
    pub shown: bool,
    entries: Vec<Entry>,
    older: bool,
    changed: Changed,
    /// 问过能装哪些了（本地语音装没装）
    pub powered: bool,
    /// 查过了：没有给那种机器的本地语音（Windows arm64、Intel Mac……）
    pub voiceless: bool,
    /// 要交给它的，一句应了再交下一句；那头认不认得同一句说过没有；连上过
    words: std::collections::VecDeque<Word>,
    once: bool,
    met: bool,
    /// 没发成、要还给输入框的；输入框里写着的（离开这页再回来还在）；上回留下的拿来了
    returned: Option<(String, Vec<Attachment>)>,
    pub draft: String,
    pub drafted: bool,
    /// 助手的状态、设置，聊天工具，本地能力
    pub state: Value,
    /// 又开始干的时候最后那条已经写完了：是哪条
    done: String,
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
    pub tried: Option<(u64, Answer)>,
    /// 念好的一段
    pub read: Option<(u64, Answer)>,
    pub added: Option<Result<String, String>>,
    /// 找模型问到第几次了、回来的那次
    pub hunts: u64,
    pub hunted: Option<(u64, Answer)>,
    /// 从 Friday 能搬的、搬完的（bring.rs）
    pub bring: Option<Answer>,
    pub brought: Option<Answer>,
    /// 输入框里能打的「/」命令（find.rs）
    pub commands: Vec<Command>,
    /// 派出去的子智能体都做了什么（crew.rs）
    pub crew: crate::crew::Crew,
    /// 各段会话在干什么（board.rs）
    pub board: crate::board::Board,
    /// 没连上时说什么（空的是连上了）；没装
    pub status: String,
    pub missing: bool,
    /// 上回为什么断的、没连上（ssh、那头的原话）
    pub why: String,
    /// 大脑这回连上后招呼过它了
    hailed: bool,
    /// 什么时候连稳的；好好的什么时候断的
    since: Option<Instant>,
    cut: Option<Instant>,
    pub installing: Option<Receiver<Result<(), String>>>,
    /// 说话：正开着的、那头报的（在听、在想、听到的字）
    pub talk: Option<Talk>,
    pub wave: Arc<Mutex<Wave>>,
    voice: Value,
    /// 说着话断了、没说成：为什么（fitting.rs 来取）
    pub refused: Option<String>,
    /// 那台没装本地语音：听、念用这台系统自带的；念多快
    parley: Option<Parley>,
    heard: parley::Heard,
    pace: f64,
    told: Option<(Sender<parley::Given>, Receiver<parley::Given>)>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 语音输入那头最近报的（dictate.rs 来取）
    pub dictated: Option<Value>,
    /// 声纹：问来的；问过了；正在登记的、它报来的还没看的
    pub print: Value,
    pub printed: bool,
    pub enroll: Option<crate::print::Enroll>,
    pub enrolled: Vec<Value>,
    /// 插件（没问过的是 None）、钩子；问过了；有一件在等着；那头回来的
    pub plugins: Option<Vec<Value>>,
    /// 脚本工具（没有是那头太旧）；存好了、以前的几版回来了
    pub scripts: Option<Vec<Value>>,
    /// 成绩；这次打开问过了
    pub marks: Value,
    pub marked: bool,
    /// 扫码接入走到哪了 {stage, text, qr}；没在扫是 null
    pub scan: Value,
    pub ran: Option<(String, crate::scripts::News)>,
    pub hooks: Value,
    pub plugged: bool,
    pub busy: bool,
    /// 页上点开的那个（哪一版提示词、哪个脚本）的细处要过了没有：断过的再要
    pub opened: Option<String>,
    pub news: Option<News>,
    /// 绑定码：哪个聊天工具、几位数
    pub code: Option<(String, String)>,
    /// 没打开时来了新的
    pub fresh: bool,
    /// 定时任务（没问过、问不到的是 None）；打了「/loop …」等着送的：哪段会话、那句话
    pub loops: Option<Vec<Value>>,
    /// 那台开机后自己起来（旧的网关不会、还没问到：None，不画开关）
    pub startup: Option<bool>,
    looped: bool,
    improved: bool,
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
    /// 装不下去了（fitting.rs 拿走）
    pub unfit: Option<String>,
    /// 各家服务还剩多少
    pub usage: crate::usage::Usage,
    /// 哪段会话的存档变了，要重读
    noted: Option<String>,
    /// 说一声（没成的、推来的）
    pub note: Option<String>,
    pub alerts: Vec<(String, String)>,
    /// 说了先不答的卡片
    later: std::collections::HashSet<String>,
    /// 摆着的是哪一张、什么时候换上来的
    showing: String,
    swapped: Option<Instant>,
    /// 正写着的是哪个问题的回答：开始写的时候挂着的那个（写到一半才冒出来的不算，那句是跟助手说的）
    answers: Option<String>,
    picks: Picks,
    seen: Option<String>,
}

/// 连上那台的助手程序先说的
pub fn greeting() -> Value {
    let client = json!({ "name": "EDITH", "version": crate::update::version(), "platform": std::env::consts::OS, "kind": "desktop" });
    json!({ "protocol": 1, "client": client, "features": ["flow", "brief", "shells"] })
}

impl Aide {
    /// 那台没装助手，也没在装
    pub fn absent(&self) -> bool {
        self.missing && self.installing.is_none()
    }

    pub fn connected(&self) -> bool {
        self.conn.is_some() && self.status.is_empty()
    }

    /// 连着，或者只是闪了一下（同 State::linked）：画什么看这个
    pub fn linked(&self) -> bool {
        self.connected() || !self.missing && self.cut.is_some_and(|t| t.elapsed() < crate::install::BLINK)
    }

    /// 连过，好一会儿没连着了，不是没装、在装、在搬：断着写什么。设置里它管的几页照样画着上回的
    pub fn strayed(&self) -> Option<&'static str> {
        let out = self.known() && !self.linked() && self.installing.is_none() && !self.moving;
        out.then(|| if self.conn.is_some() { "后台程序断开了，正在重连" } else { "后台程序断开了，点这里再连" })
    }

    /// 它自己的设置画得出来：连着，或者连过、问到过
    pub fn known(&self) -> bool {
        self.linked() || !self.missing && self.state["config"].is_object()
    }

    /// 没连成，也没打算再试
    pub fn refused(&self) -> bool {
        self.conn.is_none() && !self.status.is_empty() && self.again.is_none()
    }

    /// 断着，也没在连
    pub fn cold(&self) -> bool {
        self.conn.is_none() && self.installing.is_none()
    }

    /// 连着，或者连过、这会儿断了：前面的话照看，接着写，连上了发
    pub fn usable(&self) -> bool {
        self.connected() || self.met
    }

    pub fn enabled(&self) -> bool {
        self.state["enabled"] == true
    }

    /// 正在用的工具：编号、哪一类
    pub fn using(&self) -> Option<Tool> {
        let s = |k: &str| self.state["doing"][k].as_str().unwrap_or("").to_string();
        (!s("name").is_empty()).then(|| Tool { id: s("id"), name: s("name"), brief: s("brief"), status: "在跑", ..Tool::default() })
    }

    /// 正在写回答
    pub fn writing(&self) -> bool {
        self.entries.last().is_some_and(|e| e.kind == "assistant" && e.streaming && !e.text.trim().is_empty())
    }

    pub fn reacting(&self) -> bool {
        self.state["reacting"] == true
    }

    /// 它这会儿在干什么。没人跟它说话、自己看起来的写在看什么（旧的后台程序不说，写「思考中」）
    pub fn at_it(&self) -> (Shape, String) {
        match (self.using(), self.writing()) {
            (Some(t), _) => (crate::shapes::of_tool(&t.name), WORKING.into()),
            (_, true) => (Shape::Text, WRITING.into()),
            _ => (Shape::Think, self.state["about"].as_str().filter(|a| !a.is_empty()).map_or(THINKING.into(), |a| format!("在看{a}…"))),
        }
    }

    /// 最后露着的是它说的（用的工具算在那条里）：是哪条、写完了没有
    fn last_said(&self) -> Option<(&str, bool)> {
        let said = |id: &str| self.entries.iter().rev().find(|e| e.id == id);
        // 用的工具画在用它的那条里，那条不给看的才自己一行
        let last = self.entries.iter().rev().find(|e| e.shown() && !e.within().and_then(said).is_some_and(Entry::shown))?;
        let id = last.within().unwrap_or(&last.id);
        let over = said(id).is_some_and(|e| !e.streaming);
        ["assistant", "tool"].contains(&last.kind.as_str()).then_some((id, over))
    }

    /// 它接着干的另起一段，不是接着最后那条往下写：「正在处理」跟那段一样离上一条远一点，跑完了落进对话还在原地。
    /// 闲着也这样算：它常常自己想一下、决定不说，那时候才空出来就一上一下地跳
    pub fn apart(&self) -> bool {
        !self.entries.is_empty() && self.last_said().is_none_or(|(id, over)| over && id == self.done)
    }

    /// 这一条写完了，状态才跟着报：还在干的（派出去的也算）是下一段的事
    fn hear_state(&mut self, state: Value) {
        self.state = state;
        if self.reacting() || self.helpers().is_some() {
            self.done = self.last_said().filter(|(_, over)| *over).map_or(String::new(), |(id, _)| id.to_string());
        }
    }

    /// 清空时跟着停掉的（清空的弹窗里先说一声）
    pub fn at_work(&self) -> String {
        let helpers = self.helpers().map(|(n, ..)| format!("派出去的 {n} 个子智能体"));
        let all: Vec<String> = self.reacting().then(|| "正在回的这句".to_string()).into_iter().chain(helpers).collect();
        if all.is_empty() { String::new() } else { format!("{}会停掉。\n", all.join("、")) }
    }

    /// 它自己正在回的停在那儿等什么
    pub fn resting(&self) -> Option<Rest> {
        Rest::of(&self.state["rests"]["kind"], &self.state["rests"]["resumeAt"]).filter(|_| self.reacting())
    }

    /// 它这会儿用的是设置里哪一项的：打字的单选了一个就是那个，说话的照「用哪个模型」。停下来等的时候那头会说
    pub fn engine_key(&self) -> &'static str {
        let told = self.state["restsKey"].as_str().filter(|_| self.resting().is_some());
        let typed = told.map_or(!self.on_call() && !crate::proto::text(&self.state["config"], "textEngineID").is_empty(), |key| key == "textEngineID");
        if typed { "textEngineID" } else { "brainEngineID" }
    }

    /// 派出去还没交回的：几个、里面停在那儿的几个和等什么、最早那个开始多少秒了
    pub fn helpers(&self) -> Option<(usize, Option<(usize, Rest)>, f32)> {
        let all = self.state["helpers"].as_array().filter(|all| !all.is_empty())?;
        let rests = all.iter().filter_map(|h| Rest::of(&h["rests"]["kind"], &h["rests"]["resumeAt"]));
        let began = all.iter().filter_map(|h| h["started"].as_str()).map(brain::parse_iso).filter(|at| *at > 0).min();
        Some((all.len(), crate::usage::foremost(rests), began.map_or(0, |at| (crate::usage::now() - at).max(0)) as f32))
    }

    /// 跟它说的每一句（什么时候、头一行）：派出去的按它分轮
    pub fn told_it(&self) -> Vec<(i64, String)> {
        let head = |e: &Entry| e.said().trim_start().lines().next().unwrap_or("").chars().take(60).collect();
        self.entries.iter().filter(|e| e.kind == "user" && e.moment() > 0).map(|e| (e.moment(), head(e))).collect()
    }

    /// 它自己的那一条线：跟它说的几句、用过的工具
    pub fn track(&self) -> Track {
        let mut track = Track::default();
        for e in self.entries.iter().filter(|e| e.moment() > 0) {
            match e.kind.as_str() {
                "user" => track.turn(e.moment(), &e.said()),
                "tool" => track.push("tool", (&e.id, e.data["name"].as_str().unwrap_or("")), e.moment(), Some(0), e.text.lines().next().unwrap_or(""), e.data["ok"] != false),
                _ => {}
            }
        }
        track
    }

    /// 这条派出去的是哪几个。有的服务每一轮的调用都从头编号：只认这条到下一条同号的之间开始的
    pub fn sent(&self, id: &str) -> Vec<&crate::timeline::Rec> {
        let Some(e) = self.entries.iter().find(|e| e.id == id) else { return Vec::new() };
        let next = self.entries.iter().filter(|o| o.data["call"] == e.data["call"] && o.moment() > e.moment()).map(Entry::moment).min();
        // 记下来比开始晚一点
        let within = e.moment() - 5000..next.map_or(i64::MAX, |at| at - 5000);
        self.crew.all.iter().filter(|r| !r.nested() && e.data["call"] == *r.call && within.contains(&r.started)).collect()
    }

    /// 派子智能体的那行写上它派的那几个怎样了；不知道的（太早的、旧的后台程序）照旧什么都不写
    fn mark(&self, t: &mut Tool) {
        let Some(all) = t.id.strip_prefix(crate::crew::SENT).map(|id| self.sent(id)).filter(|all| !all.is_empty()) else { return };
        let of = |mood: &str| all.iter().filter(|r| r.mood() == mood).count();
        // 又往下派的在等，也写在这一行
        let below = |r: &timeline::Rec| timeline::top(&self.crew.all, &r.id).is_some_and(|top| all.iter().any(|r| r.id == top.id));
        t.status = match () {
            _ if self.crew.all.iter().any(|r| r.running() && below(r) && self.asking_for(&r.id).is_some()) => "等你确认",
            _ if of("running") > 0 => "在跑",
            _ if of("waiting") > 0 => "等着",
            _ if of("failed") > 0 => "没做成",
            _ if of("stopped") > 0 => "停掉了",
            _ => "交回了",
        };
        let more = match t.status {
            "等着" => all.iter().find_map(|r| r.rests()),
            "没做成" if of("failed") < all.len() => Some(format!("{} 个没做成", of("failed"))),
            _ => None,
        };
        if let Some(more) = more {
            t.brief = if t.brief.is_empty() { more } else { format!("{} · {more}", t.brief) };
        }
    }

    /// 派出去的这个要做的事在等你点头。头一行说的是哪台、谁要做
    pub fn asking_for(&self, id: &str) -> Option<String> {
        let e = self.entries.iter().rev().take(200).find(|e| e.waiting() && e.data["approvalAgent"] == id)?;
        Some(e.text.split_once('\n').map_or(e.text.as_str(), |(_, what)| what).to_string())
    }

    pub fn on_call(&self) -> bool {
        self.talk.is_some()
    }

    /// 接通了。接通前就挂断的，那头随后才回「接通了」：不算
    fn talking(&self) -> bool {
        self.on_call() && self.voice["active"] == true
    }

    /// 等着你点头的：最近的先；已经摆出来的一张先答完。「可以接着做」点不点都行，不挡着那边停下来等的
    fn waiting(&self) -> Option<&Entry> {
        let all = || self.entries.iter().rev().take(200).filter(|e| e.waiting() && !self.later.contains(&e.id) && !self.settled(e));
        let stuck = || all().filter(|e| !e.data["question"]["proposal"].is_string());
        let shown = |e: &&Entry| e.id == self.showing;
        stuck().find(shown).or_else(|| stuck().next()).or_else(|| all().find(shown)).or_else(|| all().next())
    }

    /// 摆着的要是等你批准的，是哪条
    fn wanted(&self) -> Option<&Entry> {
        self.waiting().filter(|e| e.data["approvalEventID"].is_string())
    }

    /// 打的字就是点了摆着的那张哪个按钮：开始打的时候它已经摆着才算
    fn nodded(&self, text: &str) -> Option<bool> {
        self.wanted().filter(|e| self.answers.as_ref() == Some(&e.id))?;
        // 「都行」这里没有那个按钮，就当批了这一件
        quiz::nod(text).map(|d| d != "deny")
    }

    /// 摆着的那件批了、拒绝了
    fn decide(&mut self, yes: bool) {
        if let Some((event, id)) = self.wanted().map(|e| (e.data["approvalEventID"].clone(), e.id.clone())) {
            self.answer(json!({ "machineID": "local", "eventID": event, "approved": yes, "entryID": id }), String::new());
        }
    }

    /// 摆出来了：记着是哪张、什么时候换上的
    fn place(&mut self) {
        let id = self.waiting().map(|e| e.id.clone()).unwrap_or_default();
        if id != self.showing {
            (self.showing, self.swapped) = (id, Some(Instant::now()));
        }
    }

    /// 刚换上来：这一下多半是冲着前一张去的，不算
    fn just_swapped(&self) -> bool {
        self.swapped.is_some_and(|t| t.elapsed().as_millis() < 500)
    }

    /// 它自己要做的事停在那儿等你点头
    pub fn begs(&self) -> bool {
        self.begging().is_some()
    }

    /// 停了多少秒：照它开始等的时候算，窗口关过再开也接着数。没写什么时候的，照看到它的时候算（secs）
    pub fn begged(&self, secs: f32) -> Option<f32> {
        self.begging().map(|e| match brain::parse_iso(&e.at) {
            0 => secs,
            at => (crate::usage::now() - at) as f32,
        })
    }

    fn begging(&self) -> Option<&Entry> {
        self.entries.iter().rev().take(200).find(|e| e.data["approvalSession"].is_string() && e.waiting())
    }

    /// 答了，还没送到：先收起来，撤回了再摆出来。批的正在交的不收，写着正在转达
    fn settled(&self, e: &Entry) -> bool {
        self.words.iter().any(|w| w.about(e) && !(w.nods() && w.out))
    }

    fn relaying(&self, e: &Entry) -> bool {
        e.data["approval"]["state"] == "resolving" || self.words.iter().any(|w| w.nods() && w.out && w.about(e))
    }

    /// 它看过这段会话以后说可以接着做的那张，还没点的
    pub fn offered(&self, session: &str) -> Option<&Value> {
        let all = self.entries.iter().rev().take(200).filter(|e| e.waiting()).map(|e| &e.data["question"]);
        all.into_iter().find(|q| q["proposal"].is_string() && q["conversationID"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(session)))
    }

    /// 它「新建会话」的卡片开出去的（哪段会话的；空的是全部）：开出来的是哪段、卡片上写的、什么时候（毫秒），新的在前
    pub fn begun(&self, session: Option<&str>) -> Vec<(String, String, i64)> {
        let of = |q: &Value| session.is_none_or(|id| q["conversationID"].as_str().is_some_and(|of| of.eq_ignore_ascii_case(id)));
        let all = self.entries.iter().rev().take(200).map(|e| &e.data["question"]).filter(|q| of(q));
        all.filter_map(|q| Some((q["opened"].as_str()?.to_lowercase(), q["proposal"].as_str()?.to_string(), q["openedAt"].as_i64()?))).collect()
    }

    /// 挂着的问题（要批准的不算）
    pub fn asked(&self) -> Option<&Value> {
        self.waiting().map(|e| &e.data["question"]).filter(|q| q.is_object())
    }

    /// 输入框里写的是在回答哪张：问你的才算，「可以接着做」的不算（那就是跟它说一句，卡片还在）
    fn asks(&self) -> Option<&Value> {
        self.asked().filter(|q| !q["proposal"].is_string())
    }

    /// 点了这一题的第几个；None 是多选的勾好了。都答完了回：哪张卡片、每题答的
    fn pick(&mut self, at: Option<usize>) -> Option<(String, Vec<String>)> {
        let card = self.asked()?.clone();
        let id = card["id"].as_str()?.to_string();
        if self.picks.card != id {
            self.picks = Picks { card: id.clone(), ..Picks::default() };
        }
        let picks = &mut self.picks;
        let q = &card["questions"][picks.done.len()];
        match at {
            Some(i) if q["multiple"] == true => {
                if !picks.on.remove(&i) {
                    picks.on.insert(i);
                }
                return None;
            }
            Some(i) => picks.on = [i].into(),
            // 一个都没勾：不算答了
            None if picks.on.is_empty() => return None,
            None => {}
        }
        let on = std::mem::take(&mut picks.on);
        picks.done.push(on.iter().filter_map(|i| q["options"][*i]["label"].as_str()).collect::<Vec<_>>().join("、"));
        let all = card["questions"].as_array().map_or(0, Vec::len);
        (picks.done.len() >= all).then(|| (id, std::mem::take(&mut picks.done)))
    }

    /// 剩下的都不选，让它按推荐的做
    fn skip(&mut self) -> Option<(String, Vec<String>)> {
        let card = self.asked()?;
        let (id, all) = (card["id"].as_str()?.to_string(), card["questions"].as_array().map_or(0, Vec::len));
        let mut done = if self.picks.card == id { std::mem::take(&mut self.picks).done } else { Vec::new() };
        done.resize(all, String::new());
        Some((id, done))
    }

    /// 勾着的几个（多选的打字回答时一起交）
    fn ticked(&self) -> Vec<&str> {
        let Some(card) = self.asked().filter(|c| c["id"].as_str() == Some(&self.picks.card)) else { return Vec::new() };
        let options = &card["questions"][self.picks.done.len()]["options"];
        self.picks.on.iter().filter_map(|i| options[*i]["label"].as_str()).collect()
    }

    pub fn sender(&self) -> Option<crate::proto::Sender> {
        self.conn.as_ref().map(Conn::sender)
    }

    /// 发请求时顺便看着大脑那条线路：网关是排着做的，忙的时候问它不会马上回
    pub fn watched_by(&mut self, watch: Option<crate::proto::Watch>) {
        if let Some(conn) = self.conn.as_mut() {
            conn.watch = watch;
        }
    }

    pub fn cut(&self) {
        if let Some(conn) = &self.conn {
            conn.cut();
        }
    }

    pub fn ask(&mut self, method: &str, params: Value, what: Ask) {
        if let Some(conn) = self.conn.as_mut() {
            let id = conn.request(method, params);
            self.asked.insert(id, (what, false));
        }
    }

    /// 点了要后台程序去做的一件事：断着的、没等到回音就断的都说一声，不悄悄丢；没送出去回 false（同 Brain::order）
    pub fn act(&mut self, method: &str, params: Value, what: Ask) -> bool {
        let Some(conn) = self.conn.as_mut().filter(|_| self.status.is_empty()) else {
            self.put_off();
            return false;
        };
        let id = conn.request(method, params);
        self.asked.insert(id, (what, true));
        true
    }

    /// 跟它说一句
    fn put(&mut self, text: String, files: Vec<Attachment>) {
        let paths: Vec<&str> = files.iter().filter_map(|f| f.path.as_deref()).collect();
        let params = json!({ "text": text, "attachments": paths, "once": crate::proto::new_id() });
        self.line_up(text, files, params);
    }

    /// 回答一张卡片（text：打的字）。会话里那张送到了才收：又点了的按后来的
    pub fn answer(&mut self, params: Value, text: String) {
        self.words.retain(|w| w.out || w.card() != params["id"].as_str());
        self.line_up(text, Vec::new(), params);
    }

    fn line_up(&mut self, text: String, files: Vec<Attachment>, params: Value) {
        self.words.push_back(Word { text, files, params, at: Instant::now(), tries: 0, out: false });
        if self.conn.is_none() {
            self.again = Some(Instant::now()); // 断着的：马上去连
        }
        self.pump();
    }

    fn pump(&mut self) {
        let ready = self.connected();
        let Some(word) = self.words.front_mut().filter(|w| ready && !w.out) else { return };
        (word.out, word.tries) = (true, word.tries + 1);
        let method = match word.card() {
            _ if word.nods() => "assistant.resolveApproval",
            Some(_) => "assistant.answerQuestion",
            None => "assistant.say",
        };
        let params = word.params.clone();
        self.ask(method, params, Ask::Word);
    }

    /// 断开了：没应的留着，连上了再交
    fn hold_words(&mut self) {
        self.words.iter_mut().for_each(|w| w.out = false);
        if self.words.front().is_some_and(|w| w.tries >= TRIES) {
            self.doubt();
        }
        if !self.words.is_empty() && self.again.is_none() {
            self.again = Some(Instant::now() + crate::fleet::later(self.words[0].tries.into()));
        }
    }

    /// 又连上了：交过的，那头认得就再交一遍（批两遍不会做两次）；卡片已经答过的不用了
    fn resume(&mut self) {
        for word in std::mem::take(&mut self.words) {
            let done = self.entries.iter().rev().find(|e| word.about(e)).is_some_and(|e| !e.waiting());
            if word.out {
                self.words.push_back(word);
            } else if done && word.tries == 0 {
                self.note = Some("刚才答的没用上：它已经不等这个了".into());
                self.give_back(word.text, word.files);
            } else if word.tries == 0 || word.card().is_some() && !done || word.card().is_none() && self.once {
                self.words.push_back(word);
            } else if !done {
                self.words.push_front(word);
                self.doubt();
            }
        }
        self.pump();
    }

    /// 最前面那句说不准到没到，不替人再说一遍
    fn doubt(&mut self) {
        if let Some(word) = self.words.pop_front() {
            let picked = word.card().is_some() && word.text.is_empty();
            self.note = Some(if picked { "和助手断开了，刚才答的不一定送到了" } else { "和助手断开了，刚才那句不一定送到了，放回输入框里" }.into());
            self.give_back(word.text, word.files);
        }
    }

    /// 没交成的几句，断着的马上写出来，连着的等好一会儿没应才写。空的带着还要等到什么时候
    pub fn unsent(&self) -> Result<String, Option<Instant>> {
        let Some(first) = self.words.front() else { return Err(None) };
        let due = first.at + brain::LATE;
        if self.connected() && due > Instant::now() {
            return Err(Some(due));
        }
        Ok(self.words.iter().map(Word::shown).collect::<Vec<_>>().join("  "))
    }

    /// 不等了：还给输入框
    pub fn recall(&mut self) {
        for word in std::mem::take(&mut self.words) {
            // 撤回的那张摆回来，不是后面顶上来的
            if let Some(e) = self.entries.iter().rev().find(|e| word.about(e)) {
                self.showing = e.id.clone();
            }
            self.give_back(word.text, word.files);
        }
    }

    /// 人走开了：没交到的几句连着它那条线拿出去，在后面接着交（haul.rs），别的都放下。没有的是 None
    pub fn carry(&mut self) -> Option<Aide> {
        if self.words.is_empty() {
            return None;
        }
        self.hang_up();
        let asked = self.asked.extract_if(|_, a| matches!(a.0, Ask::Hello | Ask::Subscribe | Ask::Word)).collect();
        let (words, entries) = (std::mem::take(&mut self.words), std::mem::take(&mut self.entries));
        Some(Aide { conn: self.conn.take(), asked, words, entries, state: self.state.take(), status: self.status.clone(), ..Aide::default() })
    }

    /// 都交到了（没交成的 give_up 拿走）
    pub fn idle(&self) -> bool {
        self.words.is_empty()
    }

    /// 人又在这台上了：后面没交到的几句接过来，排在前面（正等着回话的那句不动）
    pub fn take_up(&mut self, mut old: Aide) {
        old.words.iter_mut().for_each(|w| w.out = false);
        if !self.met {
            // 还没连上：前面说的、等着交的先摆着
            (self.met, self.state, self.entries, self.changed) = (true, old.state, old.entries, Changed::Reset);
        }
        let at = self.words.iter().take_while(|w| w.out).count();
        old.words.into_iter().rev().for_each(|w| self.words.insert(at, w));
        if self.connected() {
            self.resume();
        }
    }

    /// 没交成、还回来的
    pub fn give_up(&mut self) -> Option<(String, Vec<Attachment>)> {
        self.returned.take()
    }

    /// 要走了：没交成的、写着的都拿走。刚交出去的多半到了，不留第二份
    pub fn leave(&mut self) -> (String, Vec<Attachment>) {
        self.words.retain(|w| !w.out || w.at.elapsed() >= brain::LATE);
        self.recall();
        let (mut text, files) = self.returned.take().unwrap_or_default();
        if !text.is_empty() && !self.draft.is_empty() {
            text.push('\n');
        }
        (text + &std::mem::take(&mut self.draft), files)
    }

    /// 没送成的一句：还给输入框
    fn give_back(&mut self, text: String, files: Vec<Attachment>) {
        if text.is_empty() && files.is_empty() {
            return;
        }
        let (had, kept) = self.returned.get_or_insert_default();
        if !had.is_empty() && !text.is_empty() {
            had.push('\n');
        }
        had.push_str(&text);
        kept.extend(files);
    }

    /// 那句没认出来的是你说的：记住这个声音
    pub fn was_me(&mut self, id: &str) {
        self.tell("记住声音", "assistant.voice.confirm", json!({ "id": id }));
    }

    pub fn tell(&mut self, what: &'static str, method: &str, params: Value) {
        self.order(what, method, params);
    }

    /// 只看成没成的
    pub fn order(&mut self, what: &'static str, method: &str, params: Value) -> bool {
        self.act(method, params, Ask::Do(what))
    }

    /// 刚点的那下做不了：说为什么；连过的马上再去连（它自己退了的本来不追着连）
    pub fn put_off(&mut self) {
        if self.met && !self.missing && self.conn.is_none() {
            self.again = Some(Instant::now());
        }
        self.note = Some(if self.refused() { self.status.clone() } else { crate::brain::COMING.into() });
    }

    /// 要它那边给的还没来，写什么；now：连着的时候写的
    pub fn awaits(&self, now: &str) -> String {
        match () {
            _ if self.linked() => now.into(),
            _ if self.met && !self.missing => "断着，连上了接着看".into(),
            _ if self.refused() => self.status.clone(),
            _ => "正在连…".into(),
        }
    }

    pub fn attach(&mut self, conn: std::io::Result<Conn>) {
        self.asked.clear();
        self.crew.watching = None;
        self.missing = false;
        // 重连的：该问的、该报的再来一遍
        (self.improved, self.looped, self.powered, self.plugged, self.stocked, self.busy, self.voiceless, self.seen) = (false, false, false, false, false, false, false, None);
        (self.stored, self.sized, self.marked, self.watching) = (false, false, false, None);
        self.able.again();
        self.opened = None;
        match conn {
            Ok(conn) => {
                self.conn = Some(conn);
                self.status = "正在连助手…".into();
                self.ask("hello", greeting(), Ask::Hello);
            }
            Err(e) => (self.status, self.why) = (format!("起不了助手的连接：{e}"), e.to_string()),
        }
    }

    pub fn poll(&mut self) {
        if let Some(done) = self.installing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.installing = None;
            (self.missing, self.status) = match done {
                Ok(()) => (false, String::new()),
                Err(e) => (true, format!("没装成：{e}")),
            };
        }
        while let Some(told) = self.told.as_ref().and_then(|t| t.1.try_recv().ok()) {
            match told {
                Ok((n, pcm)) => {
                    if self.parley.as_ref().is_some_and(|p| p.wants(n)) {
                        self.talk.iter().for_each(|t| t.play(&pcm));
                    }
                }
                Err(why) => {
                    self.hang_up();
                    self.refused = Some(why);
                }
            }
        }
        // 终端输出、网页画面收到哪了：告诉那头，它好接着发（线路慢时不积在路上）
        let mut got = None;
        while let Some(message) = self.conn.as_ref().and_then(|c| c.rx.try_recv().ok()) {
            match message {
                Incoming::Reply { id, result } => {
                    if let Some((what, _)) = self.asked.remove(&id) {
                        self.answered(what, result);
                    }
                }
                Incoming::Event { method, params } => {
                    got = params["n"].as_u64().filter(|_| matches!(method.as_str(), "term.output" | "browser.frame")).or(got);
                    self.event(&method, params);
                }
                Incoming::Request { id, .. } => {
                    if let Some(conn) = self.conn.as_mut() {
                        conn.reply(id, Err((-32601, "这个客户端不接")));
                    }
                }
                Incoming::Closed(why) => {
                    self.cut = self.connected().then(Instant::now);
                    self.conn = None;
                    // 连稳过的由 hail_aide 马上再接；刚连上又断了网的也得再来，不然一直断着。它自己退的不追
                    let brief = self.since.is_some();
                    if crate::install::passing(&why) && self.since.is_none_or(|t| t.elapsed() <= STEADY) {
                        self.again = Some(Instant::now() + crate::fleet::later(if brief { 0 } else { self.turned + 2 }));
                        self.turned += 1;
                    }
                    let mut lost: Vec<_> = std::mem::take(&mut self.asked).into_iter().collect();
                    lost.sort_by_key(|l| l.0);
                    let mut told = Vec::new();
                    for (_, (what, act)) in lost {
                        match what {
                            Ask::Tell(text) => told.push(text),
                            // 填的那页在等：写在那页上
                            Ask::Bring | Ask::Brought | Ask::PluginLook | Ask::PluginInstall | Ask::HooksSave | Ask::ScriptSave(_) | Ask::Console(..) => {
                                self.answered(what, Err((0, GONE.into())));
                            }
                            _ if act => self.note = Some(crate::brain::UNSURE.into()),
                            _ => {}
                        }
                    }
                    if !told.is_empty() {
                        self.crew.told = Some(Err((told.join(" "), crate::crew::UNSURE.into())));
                    }
                    self.hold_words();
                    self.added = Some(Err(GONE.into()));
                    self.trying = None;
                    self.read = Some((self.tries, Err((0, GONE.into()))));
                    self.hunted = Some((self.hunts, Err((0, GONE.into()))));
                    self.stop_talk();
                    self.dictated = Some(json!({ "active": false, "error": "后台程序断开了" }));
                    self.enrolled.push(json!({ "active": false, "error": "后台程序断开了" }));
                    self.printed = false;
                    self.missing = why.contains("没装 edith-friday");
                    self.lacked = self.missing.then(Instant::now);
                    self.status = if self.moving {
                        String::new()
                    } else if self.missing {
                        "这台机器还没有助手".into()
                    } else if why.contains("[install <工具>") {
                        "那台的 edith 太旧，没有助手：等它升级了再开".into()
                    } else if crate::install::turned_away(&why) {
                        "那台嫌连得太快、太多，没让它进去：过一会儿自己再连".into()
                    } else {
                        Some(&why).filter(|w| !w.is_empty() && !w.starts_with("hello：")).map_or("后台程序断开了".into(), |w| format!("后台程序断开了：{w}"))
                    };
                    self.why = why;
                    return;
                }
            }
        }
        if let (Some(n), Some(conn)) = (got, &self.conn) {
            conn.sender().tell("flow.got", json!({ "n": n }));
        }
    }

    /// 路上推来的不带「默认缓存里还剩几个」，留着上次问的
    fn keep_storage(&mut self, mut state: Value) {
        if state["leftoverModels"].is_null() {
            state["leftoverModels"] = self.storage["leftoverModels"].take();
        }
        self.storage = state;
    }

    fn answered(&mut self, what: Ask, result: Answer) {
        match (what, result) {
            (Ask::Hello, Ok(v)) => {
                self.hellos += 1;
                self.shells = v["server"]["features"].as_array().is_some_and(|all| all.iter().any(|f| f == "shells"));
                self.terminals = v["state"]["terminals"]["terminals"].as_array().cloned().unwrap_or_default();
                self.browser = v["state"]["browser"].clone();
                crate::web::again(&mut self.loads, &self.browser["downloads"]);
                self.ask("assistant.subscribe", json!({ "count": BATCH }), Ask::Subscribe);
                self.ask("voice.state", json!({}), Ask::Voice);
            }
            (Ask::Subscribe, Ok(v)) => {
                self.status.clear();
                self.entries = v["entries"].as_array().into_iter().flatten().map(Entry::new).collect();
                self.older = self.entries.len() >= BATCH;
                self.channels = v["channels"].as_array().cloned().unwrap_or_default();
                self.hear_state(v["state"].clone());
                self.board.set(&v["board"]);
                self.changed = Changed::Reset;
                (self.once, self.met) = (v["once"] == true, true);
                self.crew.able = v["crew"] == true;
                self.resume();
            }
            (Ask::History, Ok(v)) => {
                self.older = v["hasOlder"] == true;
                let known: std::collections::HashSet<&str> = self.entries.iter().map(|e| e.id.as_str()).collect();
                let mut all: Vec<Entry> = v["entries"].as_array().into_iter().flatten().map(Entry::new).filter(|e| !known.contains(e.id.as_str())).collect();
                all.append(&mut self.entries);
                self.entries = all;
                self.changed = self.changed.max(Changed::Older);
            }
            (Ask::Voice, Ok(v)) => {
                self.voice = v;
                if self.voice["own"] == true && self.talk.is_some() && self.parley.is_none() {
                    self.parley();
                }
            }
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
            (Ask::Picked(cut), Ok(v)) => self.picked = Some((v["text"].as_str().unwrap_or("").into(), cut)),
            (Ask::Picked(_), Err(_)) => self.note = Some("这台的助手还太旧，网页里的字复制不出来".into()),
            (Ask::Nudge, _) => {}
            (Ask::Tell(_), Ok(v)) => self.crew.told = Some(Ok(v["name"].as_str().unwrap_or("").into())),
            (Ask::Tell(text), Err((_, e))) => self.crew.told = Some(Err((text, e))),
            (Ask::Do(_) | Ask::Fit, Ok(v)) => {
                if let Some(list) = v["channels"].as_array() {
                    self.take_channels(&json!({ "channels": list }));
                }
                if v["config"].is_object() {
                    self.state["config"] = v["config"].clone();
                    self.state["enabled"] = v["config"]["enabled"].clone();
                }
                if v["powers"].is_array() {
                    self.powers = v;
                }
            }
            (Ask::Word, r) => {
                match (self.words.pop_front(), r) {
                    (Some(word), Err((_, e))) => {
                        self.note = Some(format!("{}：{e}", if word.card().is_some() { "没回答成" } else { "没发出去" }));
                        self.give_back(word.text, word.files);
                    }
                    // 它收下了、还没报怎样了：接着写正在转达，按钮别又露出来
                    (Some(word), Ok(_)) if word.nods() => {
                        if let Some(e) = self.entries.iter_mut().rev().find(|e| word.about(e) && e.data["approval"].is_null()) {
                            e.data["approval"] = json!({ "state": "resolving" });
                        }
                    }
                    _ => {}
                }
                self.pump();
            }
            // 都是助手这里的：不用写从哪来
            (Ask::Commands, Ok(v)) => self.commands = v["commands"].as_array().into_iter().flatten().map(|c| Command { from: String::new(), ..Command::of(c) }).collect(),
            // 旧的网关没有：不弹单子
            (Ask::Commands, Err(_)) => {}
            (Ask::Usage(url, secret), r) => self.usage.told((url, secret), r.ok().as_ref()),
            (Ask::Console(url, secret), r) => {
                self.usage.signed_in((url, secret));
                self.note = r.err().map(|(_, e)| format!("没存下来：{e}")).or(self.note.take());
            }
            // 旧的网关不会：菜单里不写就是了
            (Ask::Attach(id), Ok(v)) => self.streams.push((id, v)),
            // 刚好没了：列表马上会来
            (Ask::Attach(_), Err(_)) => {}
            (Ask::Shell(_), Ok(_)) => {}
            (Ask::Shell(id), Err((_, e))) => self.streams.push((id, json!({ "refused": e }))),
            (Ask::Loops, Ok(v)) => (self.loops, self.startup) = (v["tasks"].as_array().cloned(), v["startup"].as_bool()),
            (Ask::Boot, Ok(v)) => {
                self.startup = v["startup"].as_bool();
                self.note = Some("好，重启、登录后也自己接着做。要关：设置 › 智能体".into());
            }
            (Ask::Boot, Err((_, e))) => self.note = Some(e),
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
            (Ask::Voice, Err((_, e))) => {
                self.stop_talk();
                self.refused = Some(e);
            }
            (Ask::Dictate, Err((code, e))) => self.dictated = Some(json!({ "active": false, "error": if code == -32601 { "那台的助手程序太旧，等它自己升级" } else { &e } })),
            (Ask::Dictate | Ask::Enroll, Ok(_)) => {}
            (Ask::Enroll, Err((_, e))) => self.enrolled.push(json!({ "active": false, "error": e })),
            (Ask::Print, Ok(v)) => self.print = v,
            (Ask::Print, Err(_)) => self.print = Value::Null,
            (Ask::Plugins, Ok(v)) => self.plugins = v["plugins"].as_array().cloned(),
            (Ask::Plugins, Err((_, e))) => {
                self.note = Some(e);
                self.plugins.get_or_insert_default();
            }
            (Ask::Scripts, r) => self.scripts = r.ok().and_then(|v| v["scriptTools"].as_array().cloned()),
            (Ask::Scan, Err((code, e))) => {
                let text = if code == -32601 { "那台的助手程序太旧，还不会扫码接入，等它自己升级".into() } else { e };
                self.scan = json!({ "stage": "failed", "text": text });
            }
            (Ask::Scan, Ok(_)) => {}
            (Ask::Marks, r) => self.marks = r.unwrap_or_default(),
            (Ask::ScriptSave(name), r) => self.ran = Some((name, crate::scripts::News::Saved(r.map_err(|e| e.1)))),
            (Ask::ScriptBefore(name), r) => {
                let all = r.ok().and_then(|v| v["versions"].as_array().cloned()).unwrap_or_default();
                self.ran = Some((name.clone(), crate::scripts::News::Before(name, all)));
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
            (Ask::Bring, r) => self.bring = Some(r),
            (Ask::Brought, r) => self.brought = Some(r),
            (Ask::Do(what), Err((_, e))) => self.note = Some(format!("{what}没成：{e}")),
            (Ask::History, Err(_)) => self.older = false,
            (Ask::Fit, Err((_, e))) => self.unfit = Some(e),
            (Ask::Powers, Err((_, e))) => (self.note, self.unfit) = (Some(e.clone()), Some(e)),
            (Ask::Stock | Ask::Code(_), Err((_, e))) => self.note = Some(e),
        }
    }

    fn event(&mut self, method: &str, params: Value) {
        match method {
            "assistant.entry" => {
                let entry = Entry::new(&params["entry"]);
                self.changed = self.changed.max(Changed::Live);
                match self.entries.iter_mut().rev().find(|e| e.id == entry.id) {
                    Some(old) => *old = entry,
                    None => {
                        // 又发来一遍的是新的，先前读过的不能再用
                        if entry.kind != "user" {
                            self.crew.remade.extend(entry.files().into_iter().map(str::to_string));
                        }
                        self.fresh |= self.enabled() && !self.shown && entry.kind != "user" && entry.data["silent"] != true;
                        self.entries.push(entry);
                    }
                }
            }
            "assistant.state" => self.hear_state(params),
            "assistant.board" => self.board.set(&params["board"]),
            "assistant.agents" | "assistant.agent" => {
                if self.crew.hear(method, &params) {
                    self.changed = self.changed.max(Changed::Live);
                }
            }
            "assistant.channels" => self.take_channels(&params),
            // 别的客户端在扫的不管
            "assistant.channels.scan" if !self.scan.is_null() => self.scan = params,
            // 回到聊天工具里的不在这里再叫一遍；会话的动静状态板上看得到（news.rs）
            "assistant.push" => {
                if params["kind"] != "receipt" && params["targets"].as_array().is_none_or(Vec::is_empty) {
                    self.alerts.push((String::new(), params["text"].as_str().unwrap_or("").to_string()));
                }
            }
            "assistant.reset" => self.ask("assistant.subscribe", json!({ "count": BATCH }), Ask::Subscribe),
            "powers" => self.powers = params,
            "models" => self.stock = params,
            "modelsFailed" => self.unfetched = Some(format!("{} 没下成：{}", params["id"].as_str().unwrap_or(""), params["message"].as_str().unwrap_or(""))),
            "engines" => self.engines = true,
            "terminals" => self.terminals = params["terminals"].as_array().cloned().unwrap_or_default(),
            "browser" => self.browser = params,
            "browser.frame" => self.frame = Some(params),
            "browser.download" => crate::web::heard(&mut self.loads, &params),
            // 要人去网页里做点什么
            "browser.handOver" => self.alerts.push((params["conversationID"].as_str().unwrap_or("").to_string(), "请你去网页里操作一下".into())),
            "term.output" => self.streams.push((String::new(), params)),
            "loops" => (self.loops, self.startup) = (params["tasks"].as_array().cloned(), params["startup"].as_bool()),
            "improve" => self.improve = params,
            "prompts" => self.prompts = params,
            "storage" => self.keep_storage(params),
            "voice.state" => {
                if params["active"] != true {
                    if self.talk.is_some() {
                        self.refused = params["error"].as_str().filter(|e| !e.is_empty()).map(str::to_string);
                    }
                    self.stop_talk();
                }
                self.voice = params;
            }
            // 装了、关了插件
            "scripts" => self.plugged = false,
            "voice.dictation" if params["count"].is_u64() => self.enrolled.push(params),
            "voice.dictation" => self.dictated = Some(params),
            "voice.audio" => {
                if let (Some(talk), Ok(pcm)) = (&self.talk, BASE64_STANDARD.decode(params["pcm"].as_str().unwrap_or(""))) {
                    talk.play(&pcm);
                }
            }
            "voice.speak" if params["type"] == "start" => self.pace = params["speed"].as_f64().unwrap_or(1.0),
            "voice.speak" => self.parley.iter().for_each(|p| p.speak(&params, self.pace)),
            // 后面来的是新的回答：正在念的接着念，来了就换
            "voice.clearAudio" if params["next"] == true => self.talk.iter().for_each(Talk::turn),
            "voice.clearAudio" => self.talk.iter().for_each(Talk::clear),
            // 你在说：正在念的照念，还没开始的等你说完
            "voice.duck" => self.talk.iter().for_each(|t| t.wait(params["on"] == true)),
            _ => {}
        }
    }

    /// 往上翻到头了：再要一批
    fn load_older(&mut self) {
        if self.older && !self.asked.values().any(|a| matches!(a.0, Ask::History)) && let Some(at) = self.entries.first().map(|e| e.at.clone()) {
            self.ask("assistant.history", json!({ "before": at, "limit": BATCH }), Ask::History);
        }
    }

    // ---------------- 说话 ----------------

    fn stop_talk(&mut self) {
        (self.talk, self.told, self.parley) = (None, None, None);
        *self.heard.lock().unwrap() = None;
        self.voice["active"] = json!(false);
    }

    pub fn hang_up(&mut self) {
        if self.talk.is_some() {
            self.ask("voice.stop", json!({}), Ask::Do("挂断"));
        }
        self.stop_talk();
    }

    /// both：它念的时候也听着
    fn call(&mut self, both: bool, wake: impl Fn() + Send + Sync + 'static) {
        let Some(sender) = self.conn.as_ref().map(Conn::sender) else { return };
        let (tx, rx) = channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        (self.told, self.wake) = (Some((tx.clone(), rx)), Some(wake.clone()));
        self.ask("voice.start", json!({ "inputSampleRate": voice::HEARD, "outputSampleRate": voice::SAID, "own": parley::able() }), Ask::Voice);
        self.trying = None;
        *self.wave.lock().unwrap() = Wave::default();
        // 上一通还在等系统准不准的，这会儿准了也不算这一通的
        self.heard = Default::default();
        let (wave, heard) = (self.wave.clone(), self.heard.clone());
        // 先要设备：没有麦克风、不给用的话马上就知道
        self.talk = Some(Talk::start(true, true, both, move |told| match told {
            Told::Heard(pcm) => {
                wave.lock().unwrap().hear(crate::print::loud(pcm), Instant::now());
                if let Some(own) = &*heard.lock().unwrap() {
                    let _ = own.send(In::Heard(pcm.into()));
                    return;
                }
                let bytes: Vec<u8> = pcm.iter().flat_map(|v| v.to_le_bytes()).collect();
                sender.tell("voice.feed", json!({ "pcm": BASE64_STANDARD.encode(bytes) }));
            }
            Told::Playing(on) => sender.tell("voice.playing", json!({ "playing": on })),
            Told::Low => {}
            Told::Failed(why) => {
                let _ = tx.send(Err(why));
                wake();
            }
        }));
    }

    /// 那台没装本地语音，叫这边自己听、自己念
    fn parley(&mut self) {
        let (Some(sender), Some((tx, _)), Some(wake)) = (self.sender(), &self.told, &self.wake) else { return };
        let (tx, wake) = (tx.clone(), wake.clone());
        let give = move |told| {
            let _ = tx.send(told);
            wake();
        };
        let pause = self.voice["pauseMs"].as_u64().unwrap_or(450);
        self.parley = Some(Parley::new(pause, self.heard.clone(), Arc::new(move |method, params| sender.tell(method, params)), Arc::new(give)));
    }

    /// 那台缺了什么（显卡驱动），本地语音、大模型、生图都装不了
    pub fn lacks(&self) -> Option<&str> {
        self.powers["lacks"].as_str().filter(|why| !why.is_empty())
    }

    /// 那台装不了本地语音（没有给那种机器做的，或者缺驱动）
    pub fn without_voice(&self) -> bool {
        self.voiceless || self.lacks().is_some()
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
        self.unpark_aide();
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
        if self.aide.conn.is_none() && !self.aide.absent() {
            self.aide.status.clear();
        }
    }

    /// 大脑一连上就把它也叫起来（断了重连的再叫一次）：浏览器、画图这些工具和定时任务都是它带来的，
    /// 等人打开它那页才连，前面聊的就都没有。那台没装的当没这回事
    fn hail_aide(&mut self, o: &Opts) {
        if self.aide.connected() {
            self.aide.since.get_or_insert_with(Instant::now);
            self.aide.turned = 0;
        } else if self.aide.conn.is_none() && self.aide.since.take().is_some_and(|t| t.elapsed() > STEADY) {
            self.aide.hailed = false; // 好好的忽然断了：再接一次。一连上就断的不追着连
        }
        // 大脑连着，它却进不去：那台限制了连得多快、同时几条。越隔越久再试
        if let Some(at) = self.aide.again {
            if at > Instant::now() {
                self.wake_by(at);
            } else {
                (self.aide.again, self.aide.hailed) = (None, false);
            }
        }
        if !self.aide.connected() && self.aide.linked() {
            self.wake_by(self.aide.cut.unwrap() + crate::install::BLINK);
        }
        if !self.brain.connected() {
            self.aide.hailed = false;
        } else if self.aide.moving || self.aide.hailed {
        } else if self.aide.conn.is_some() {
            self.aide.hailed = self.aide.connected(); // 正连着：没连成还得再来
        } else {
            self.aide.hailed = true;
            self.retry_aide();
            self.reach_aide(o);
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
        self.aide.watched_by(self.brain.watch());
    }

    /// 连着助手时每台一天悄悄看一次有没有新版（没有就什么也不做；装上的下回生效）
    fn update_aide(&mut self, o: &Opts) {
        let Some(place) = self.place.as_ref().filter(|_| self.settled()) else { return };
        if self.refreshed.get(&place.host).is_some_and(|t| t.elapsed() < crate::UPGRADE_EVERY) {
            return;
        }
        self.refreshed.insert(place.host.clone(), Instant::now());
        let (program, args, envs) = crate::edith_command(o, place, &["tools", "update", "edith-friday"]);
        std::thread::spawn(move || {
            let _ = crate::net::output(crate::net::command(program).args(args).envs(envs));
        });
    }

    pub fn install_aide(&mut self, o: &Opts) {
        let Some(place) = &self.place else { return };
        let (program, args, envs) = crate::edith_command(o, place, &["tools", "install", "edith-friday"]);
        let host = place.host.clone().unwrap_or_default();
        let (tx, rx) = channel();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::install::patiently(&host, || match crate::net::output(crate::net::command(&program).args(&args).envs(envs.clone())) {
                Ok(out) if out.status.success() => Ok(()),
                Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("那头没说原因").to_string()),
                Err(e) => Err(e.to_string()),
            }));
            let _ = proxy.send_event(UserEvent::Wake);
        });
        self.aide.status = "正在下载、装上（四十多 MB）…".into();
        self.aide.installing = Some(rx);
    }

    /// 跟它说了一半的：写着的字、附件
    pub fn unsaid(&mut self) -> (String, Vec<Attachment>) {
        (std::mem::take(&mut self.aide.draft), std::mem::take(&mut self.brain.aside))
    }

    /// 换了地方：那台的助手不看了；还是那台的（same），正装着的、等着交的接着
    pub fn drop_aide(&mut self, same: bool) {
        (self.page, self.back) = (None, None);
        self.swap_chat();
        (self.carrying, self.rest) = (None, None);
        // 它管着一整台，换个目录还是它：连接、问来的都接着用
        if !same && let Some((id, text)) = std::mem::take(&mut self.aide).looping {
            self.hand_back(&id, &text);
        }
        // 没装的：隔久了才再看一眼。看一眼要登录一次，来回换几个目录就被有的服务器挡了
        self.aide.missing &= self.aide.lacked.is_some_and(|t| t.elapsed() < LACKED);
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
        self.hail_aide(o);
        let installing = self.aide.installing.is_some();
        self.aide.poll();
        if installing && self.aide.installing.is_none() {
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
        self.follow_marks(o);
        self.follow_board(o);
        self.follow_side(o);
        self.follow_scan();
        self.follow_script();
        self.follow_local(o);
        self.follow_abilities();
        self.follow_timbre();
        self.follow_print();
        self.follow_bring(o);
        self.follow_give(o);
        self.follow_sweep();
        self.follow_usage(o);
        self.follow_terminals(o);
        self.follow_crew();
        self.follow_web();
        self.swap_chat();
        if let Some(note) = self.aide.note.take() {
            self.say(note);
        }
        self.brain.alerts.append(&mut self.aide.alerts);
        // 没发成的还给输入框
        if self.at_aide() && !self.in_sheet() && let Some((text, files)) = self.aide.returned.take() {
            // 已经在写下一句了：接在前面
            self.brain.aside.splice(0..0, files);
            if let Some(f) = self.page.as_mut().map(|p| &mut p.fields[0]) {
                let now = f.take();
                f.set(&if now.is_empty() || text.is_empty() { text + &now } else { format!("{text}\n{now}") });
            }
        }
        // 正看着哪段：它就不用再来说一遍
        if self.aide.connected() {
            self.update_aide(o);
            let now = self.brain.current().filter(|_| self.focused && self.page.is_none() && !self.card_full()).map(str::to_string);
            if now != self.aide.seen {
                self.aide.ask("assistant.presence", json!({ "conversationID": now }), Ask::Do("报在看哪段"));
                self.aide.seen = now;
            }
        }
        if !self.aide.shown {
            return;
        }
        if std::mem::take(&mut self.aide.board.fresh) {
            self.touch_aide();
        }
        let changed = std::mem::take(&mut self.aide.changed);
        if changed == Changed::No {
            return;
        }
        if changed == Changed::Reset {
            self.chat.clear();
            self.aide.open.extend(self.kept.borrow().opened(&self.aide_key()).iter().cloned());
        }
        let view = |st: &State, m: &Msg, writing: bool| {
            let mut view = brain::view(m, &[], writing, &brain::How { open: &st.aide.open, full: false, asks: Vec::new() });
            st.aide.board.linked(&mut view.lines);
            view
        };
        let msgs = self.aide.talk();
        let going = self.aide.reacting();
        let older = self.chat.msg_ids().first().and_then(|id| msgs.iter().position(|m| m.0.id == *id)).unwrap_or(0);
        if older > 0 {
            let older = msgs[..older].iter().map(|m| view(self, &m.0, false)).collect();
            self.chat.prepend_messages(older);
        }
        let same = self.chat.msg_ids().iter().zip(&msgs).take_while(|(a, m)| **a == m.0.id).count();
        self.chat.truncate_messages(same);
        for (i, (m, writing)) in msgs.iter().enumerate() {
            let view = view(self, m, going && i + 1 == msgs.len());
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
            } else if let Some(why) = v["refused"].as_str() {
                self.terms.refused(&id, why);
            } else {
                self.terms.attached(&id, &v);
            }
        }
        if self.aide.conn.is_none() {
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
            // 开机后自己起来没有：对话里等着额度、停在半路时也要知道
            if !std::mem::replace(&mut self.aide.looped, true) {
                self.aide.ask("loops.list", json!({}), Ask::Loops);
            }
            if looking && !std::mem::replace(&mut self.aide.improved, true) {
                self.aide.ask("improve.get", json!({}), Ask::Improve);
                self.aide.ask("prompts.get", json!({}), Ask::Prompts);
            }
            if let Some((id, text)) = self.aide.looping.take() {
                self.aide.ask("runner.submit", json!({ "conversationID": id, "text": text }), Ask::Loop(id));
            }
        } else if self.aide.conn.is_none() && !self.aide.status.is_empty() && self.aide.installing.is_none() && let Some((id, text)) = self.aide.looping.take() {
            // 连不上：话还回去；没装的问装不装
            self.hand_back(&id, &text);
            if self.aide.missing { self.want(Need::Loop(id, text)) } else { self.say(self.aide.status.clone()) }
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

    /// 现在这句发得了吗：命令、直接发给一段会话的、回答会话问你的、批会话要做的，助手关着也行
    fn aide_takes(&self) -> bool {
        let text = self.page.as_ref().and_then(|p| p.fields.first()).map_or("", |f| f.text.trim());
        let asked = || self.aide.asked().is_some_and(|q| q["call"].is_string() && q["id"].as_str() == self.aide.answers.as_deref());
        self.aide.enabled() || self.told_directly().is_some() || text.starts_with('/') || !text.is_empty() && asked() || self.aide.nodded(text).is_some()
    }

    /// 回车：发给它；正问着你的，就是回答
    pub fn say_to_aide(&mut self) {
        let Some(text) = self.page.as_ref().map(|p| p.fields[0].text.trim().to_string()).filter(|t| !t.is_empty() || !self.brain.aside.is_empty()) else { return };
        if !self.aide.usable() {
            return self.say("还没连上助手".into());
        }
        if !self.aide_takes() {
            return self.say("助手关着：先打开它".into());
        }
        if self.brain.aside.iter().any(|f| f.path.is_none()) {
            return self.say("附件还没传完".into());
        }
        // 写明直接发给哪段的、带着附件的，不是回答
        let direct = self.told_directly().is_some() || !self.brain.aside.is_empty();
        let asked = self.aide.asks().filter(|_| !direct).and_then(|q| q["id"].as_str()).filter(|id| self.aide.answers.as_deref() == Some(id)).map(str::to_string);
        // 摆着要你批准的：「可以」「不行」就是点了按钮
        match (self.aide.nodded(&text).filter(|_| !direct), asked) {
            (Some(yes), _) => self.aide.decide(yes),
            (_, Some(id)) => {
                let reply = [self.aide.ticked(), vec![&text]].concat().join("、");
                self.aide.answer(json!({ "id": id, "answer": { "answers": [], "reply": reply } }), text);
            }
            _ => self.aide.put(text, std::mem::take(&mut self.brain.aside)),
        }
        if let Some(p) = self.page.as_mut() {
            p.fields[0].take();
            self.aide.draft.clear();
        }
        self.chat.at_bottom = true;
    }

    /// 直接跟它说话，或者挂断
    pub fn call_aide(&mut self) {
        if self.aide.on_call() {
            return self.aide.hang_up();
        }
        self.finish_dictation(); // 不然两边一起听
        if !self.aide.connected() {
            return self.say("还没连上助手".into());
        }
        if !self.aide.enabled() {
            return self.say("助手关着：先打开它".into());
        }
        if !self.aide.has_speech() && parley::usual() {
            self.tell_who_hears();
        }
        let proxy = self.proxy.clone();
        let both = self.kept.borrow().listens();
        self.aide.call(both, move || {
            let _ = proxy.send_event(UserEvent::Wake);
        });
    }

    /// 点了这页（和它的设置）上的什么；归这里管的回 true
    pub fn press_aide(&mut self, hit: Hit, o: &Opts) -> bool {
        let config = |st: &State, key: &str| st.aide.state["config"][key].clone();
        if self.press_loop(hit) || self.press_plugin(hit) || self.press_hooks(hit) || self.press_script(hit) || self.press_servers(hit) || self.press_local(hit) || self.press_hunt(hit) || self.press_abilities(hit) || self.press_improve(hit) || self.press_prompts(hit) || self.press_store(hit) || self.press_sweep(hit) || self.press_timbre(hit) || self.press_print(hit) || self.press_board(hit, o) || self.press_side(hit, o) || self.press_bring(hit, o) || self.press_give(hit, o) || self.press_viewer(hit) || self.press_open(hit) || self.press_toolbox(hit) || self.press_next(hit, o) {
            return true;
        }
        match hit {
            Hit::Aide if self.at_aide() => self.page = None,
            Hit::Aide => self.open_aide(o),
            Hit::AideInstall => self.install_aide(o),
            Hit::AideRetry => self.reach_aide(o),
            Hit::AideSay => {
                if self.page.as_ref().is_some_and(|p| p.fields.first().is_some_and(|f| f.preedit.is_none())) {
                    self.say_to_aide();
                }
            }
            Hit::AideStop if !self.aide.connected() => self.say(crate::brain::COMING.into()),
            Hit::AideStop => {
                self.aide.talk.iter().for_each(Talk::clear);
                self.aide.parley.iter().for_each(Parley::hush);
                let method = if self.aide.talking() { "voice.interrupt" } else { "assistant.stop" };
                self.aide.tell("停下", method, json!({}));
            }
            Hit::AideSwitch(key) => {
                let on = config(self, key) == true;
                self.aide.tell("改设置", "assistant.settings.update", json!({ key: !on }));
            }
            Hit::AideDecide(_) | Hit::AideChoose(_) | Hit::AideChosen | Hit::AideSkip | Hit::AideLater if self.aide.just_swapped() => {}
            Hit::AideDecide(yes) => self.aide.decide(yes),
            Hit::AideChoose(_) | Hit::AideChosen | Hit::AideSkip => {
                let answered = match hit {
                    Hit::AideChoose(i) => self.aide.pick(Some(i)),
                    Hit::AideSkip => self.aide.skip(),
                    _ => self.aide.pick(None),
                };
                if let Some((id, answers)) = answered {
                    self.aide.answer(json!({ "id": id, "answer": { "answers": answers } }), String::new());
                }
            }
            // 会话的还能去那边答；它自己的没有别处能点，关掉就是不让做
            Hit::AideLater if self.aide.waiting().is_some_and(|e| e.data["approvalSession"].is_string()) => return self.press_aide(Hit::AideDecide(false), o),
            Hit::AideLater => {
                let id = self.aide.waiting().map(|e| e.id.clone());
                self.aide.later.extend(id);
            }
            Hit::AideTalk => self.call_aide(),
            Hit::Fit => self.fit(o),
            Hit::AideSpeech => {
                self.aide.tell("装语音", "powers.install", json!({ "id": "voice" }));
            }
            _ => return self.press_channel(hit),
        }
        true
    }

    // ---------------- 画 ----------------

    pub fn aide_field(&self, area: [f32; 4]) -> [f32; 4] {
        let w = (area[2] - 48.0).min(760.0);
        let lines = self.page.as_ref().and_then(|p| p.fields.first()).map_or(chat::LINE, |f| f.lines_h);
        let h = (lines.min(chat::LINE * 8.0) + 24.0).max(48.0);
        [area[0] + (area[2] - w) / 2.0, area[1] + area[3] - h - 38.0, w, h]
    }

    /// 对话画在哪：上面留一行标题，下面留输入框和它上面那条（在说话、直接发给谁）
    pub fn aide_list(&mut self, area: [f32; 4]) -> [f32; 4] {
        let area = self.split_aide(area).0;
        let mut r = self.aide_field(area);
        r[1] -= self.files_h(r[2], true) + if self.aide.unsent().is_ok() { crate::UNSENT } else { 0.0 };
        let top = area[1] + 44.0;
        [area[0], top, area[2], (r[1] - self.aide_bar_h(r[2]) - 8.0 - top).max(0.0)]
    }

    /// 输入框上面那条：在说话的样子，或者正写着直接发给哪段的话；点关闭是什么
    fn aide_bar(&self, w: f32) -> Option<(Vec<String>, Hit)> {
        let a = &self.aide;
        let (text, close, side) = if a.talk.is_some() {
            let (state, heard) = (a.voice["state"].as_str().unwrap_or(""), a.voice["caption"].as_str().unwrap_or(""));
            let heard = format!("{}{heard}", a.voice["pending"].as_str().unwrap_or(""));
            let text = match state {
                // 系统还在问让不让用
                _ if !a.talking() && a.speech()["slow"] == true => "正在接通…（那台没有显卡，头一次要一分多钟；先说也行，接通了再听）".into(),
                _ if !a.talking() || a.parley.is_some() && a.heard.lock().unwrap().is_none() => "正在接通…".into(),
                _ if !heard.is_empty() => format!("在听：{heard}"),
                // 它停下来等你点头（那边认「可以」「不要」）
                "listening" if a.voice["asks"] == true => "等你点头：说「可以」就做，说「不要」就不做".into(),
                "thinking" => "在想…".into(),
                "speaking" if a.talk.as_ref().is_some_and(Talk::clean) => "在说…（你也可以接着说）".into(),
                "speaking" => "在说…（这会儿听不到你，要打断点停下）".into(),
                _ if a.voice["mute"] == true => "在听，直接说就行（这台念得太慢，只写不念）".into(),
                _ => "在听，直接说就行".into(),
            };
            (text, Hit::AideTalk, TALK)
        } else {
            (format!("直接发给「{}」，不经过助手", self.told_directly()?), Hit::BoardTell(None), 0.0)
        };
        let mut lines = wrap(&text, 13.5, w - 66.0 - side);
        if lines.len() > 8 {
            lines.truncate(8);
            lines[7] = "……".into();
        }
        Some((lines, close))
    }

    fn aide_bar_h(&self, w: f32) -> f32 {
        self.aide_bar(w).map_or(0.0, |b| b.0.len() as f32 * 21.0 + 22.0)
    }

    fn draw_aide_bar(&mut self, [x, bottom, w]: [f32; 3], quads: &mut Vec<Quad>) {
        let Some((lines, close)) = self.aide_bar(w) else { return };
        let h = lines.len() as f32 * 21.0 + 22.0;
        let y = bottom - h;
        quads.push(crate::gfx::ring([x, y, w, h], self.scale(), 16.0, NO_CLIP));
        // 说着话：前面是在听 / 在想 / 在说的样子
        let side = if self.aide.talk.is_some() { TALK } else { 0.0 };
        if side > 0.0 {
            // 它在想的时候你又开口了：在听
            let heard = ["caption", "pending"].iter().any(|k| self.aide.voice[*k].as_str().is_some_and(|t| !t.is_empty()));
            let shape = if self.aide.voice["state"] == "thinking" && !heard { Shape::Think } else { Shape::Hear };
            self.shapes.put("talk", Sign { shape, run: self.aide.talking(), bad: false }, [x + 10.0, y + 8.0, 28.0, 28.0], NO_CLIP, 1.0);
        }
        for (i, line) in lines.iter().enumerate() {
            self.words(line, 13.5, false, x + 16.0 + side, y + 12.0 + i as f32 * 21.0, w - 32.0 - side, NO_CLIP, look::INK);
        }
        self.close_sign(x + w, y, close, NO_CLIP, quads);
    }

    /// 要你点头、回答的那张（说着话也看得见）
    fn aide_card(&self, w: f32) -> Option<Card> {
        let a = &self.aide;
        let e = a.waiting()?;
        let card = &e.data["question"];
        let (mut out, mut text) = (Card::default(), e.text.clone());
        if a.relaying(e) {
            text = "正在转达…".into();
        } else if e.data["approvalEventID"].is_string() {
            out.keys = vec![("批准".into(), look::GREEN_BG, Hit::AideDecide(true)), ("拒绝".into(), look::FILL2, Hit::AideDecide(false))];
            // 光看这几行定不了的：去那边看它在干什么
            if let Some(i) = a.board.at_row(e.data["conversationID"].as_str().unwrap_or("")) {
                out.keys.push(("去会话里看".into(), look::FILL3, Hit::BoardOpen(i)));
            }
        } else if card.is_object() {
            let none = Picks::default();
            let picks = if card["id"].as_str() == Some(&a.picks.card) { &a.picks } else { &none };
            let options;
            (text, options) = asked(card, picks);
            // 单选的标出推荐的，多选的标出勾了的
            let q = &card["questions"][picks.done.len()];
            out.many = q["multiple"] == true;
            let best = q["recommended"].as_u64();
            let one = |(i, (label, detail)): (usize, (String, String))| crate::quiz::Choice::new(&label, &detail, best == Some(i as u64), out.many && picks.on.contains(&i), w - 28.0);
            out.options = options.into_iter().enumerate().map(one).collect();
            if out.many {
                out.keys.push(("确定".into(), if picks.on.is_empty() { look::FILL2 } else { look::TINT }, Hit::AideChosen));
            }
            // 会话停在那儿问的：也能去那边答
            if card["call"].is_string() && let Some(i) = a.board.at_row(card["conversationID"].as_str().unwrap_or("")) {
                out.keys.push(("去会话里答".into(), look::FILL2, Hit::BoardOpen(i)));
            }
            out.keys.push(("跳过".into(), look::FILL2, Hit::AideSkip));
        }
        out.text = wrap(&text, 13.5, w - 66.0);
        Some(out)
    }

    /// 卡片的按钮各放哪（从卡片左上角量）、几行；放不下的换行，太长的截到一行
    fn card_keys(&mut self, buttons: &mut [(String, u32, Hit)], w: f32) -> (Vec<[f32; 2]>, usize) {
        let (mut x, mut row, mut at) = (14.0, 0, Vec::new());
        for (label, bg, hit) in buttons.iter_mut() {
            let mut bw = self.button_w(label, *hit, *bg);
            if bw > w - 28.0 {
                let mut n = label.chars().count();
                let whole = std::mem::take(label);
                while bw > w - 28.0 && n > 1 {
                    n -= 1;
                    *label = whole.chars().take(n).chain(['…']).collect();
                    bw = self.button_w(label, *hit, *bg);
                }
            }
            if x > 14.0 && x + bw > w - 14.0 {
                (x, row) = (14.0, row + 1);
            }
            at.push([x, row as f32 * 34.0]);
            x += bw + 8.0;
        }
        (at, if buttons.is_empty() { 0 } else { row + 1 })
    }

    /// 对话最后面的（inset.rs）
    pub fn draw_aide_card(&mut self, w: f32, seat: Seat, quads: &mut Vec<Quad>) -> f32 {
        if self.aide.asked().is_some_and(|q| q["proposal"].is_string()) {
            if seat.is_some() {
                self.aide.place();
            }
            return self.draw_next(w, seat, quads).unwrap_or(0.0);
        }
        let Some(mut card) = self.aide_card(w) else { return 0.0 };
        let (at, rows) = self.card_keys(&mut card.keys, w);
        let from = 16.0 + card.text.len() as f32 * 21.0;
        let foot = from + card.options.iter().map(|o| o.tall() + 6.0).sum::<f32>();
        let h = foot + if rows == 0 { 6.0 } else { 24.0 + rows as f32 * 34.0 };
        let Some((x, y, clip)) = self.plate(seat, w, h, quads) else { return h };
        self.aide.place();
        // 关掉只是先不答，它还等着
        self.close_sign(x + w, y, Hit::AideLater, clip, quads);
        for (i, line) in card.text.iter().enumerate() {
            self.words(line, 13.5, false, x + 16.0, y + 12.0 + i as f32 * 21.0, w - 32.0, clip, look::INK);
        }
        let mut oy = y + from;
        for (i, one) in card.options.iter().enumerate() {
            self.draw_choice([x + 14.0, oy, w - 28.0, one.tall()], one, card.many, Hit::AideChoose(i), clip, quads);
            oy += one.tall() + 6.0;
        }
        for ((label, bg, hit), [bx, by]) in card.keys.into_iter().zip(at) {
            self.button_in(x + bx, y + h - 6.0 - rows as f32 * 34.0 + by, &label, bg, look::INK, hit, clip, quads);
        }
        h
    }

    pub fn draw_aide(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (area, board) = self.split_aide(area);
        self.draw_board(board, quads);
        let r = self.aide_field(area);
        let (x, right) = (r[0], r[0] + r[2]);
        let y = area[1] + 10.0;
        let (connected, usable) = (self.aide.linked(), self.aide.usable());
        // 派出去的还没交回也能停：停下时它们一起停
        let reacting = connected && (self.aide.reacting() || self.aide.helpers().is_some());
        let mut left = self.corner(right, y, "关闭", Hit::ClosePicker, look::SOFT, quads);
        if usable {
            left = self.corner(left, y, "设置", Hit::Settings(Tab::Aide), look::SOFT, quads);
        }
        if self.has_board() {
            left = self.corner(left, y, "会话", Hit::Board, if board.is_some() { look::ACCENT } else { look::SOFT }, quads);
        }
        // 有以前说过的话时，关着这件事写在标题旁边，不压在话上
        let off = connected && !self.aide.enabled() && !self.aide.entries.is_empty();
        // 旁边开着两张卡片时这里窄：钮换成图标，不压着标题
        let narrow = left - x < 130.0;
        if off {
            left = self.buttons(left - 6.0, y, &[(if narrow { "打开" } else { "打开助手" }, look::TINT, Hit::AideSwitch("enabled"))], NO_CLIP, quads);
        } else if usable && !connected && self.aide.cold() {
            let next = if self.aide.missing { ("装上", look::TINT, Hit::AideInstall) } else { (if narrow { "再连" } else { "再连一次" }, look::TINT, Hit::AideRetry) };
            left = self.buttons(left - 6.0, y, &[next], NO_CLIP, quads);
        }
        let w = self.words("助手", 15.0, true, x, y + 4.0, 80.0, NO_CLIP, look::INK);
        let note = match (connected && self.aide.enabled(), self.aide.board.working()) {
            (false, _) if off => "现在关着，不盯会话、也不回话".into(),
            // 断了：前面的话照看，写着哪里断了
            (false, _) if usable && !connected => if self.aide.status.is_empty() { "正在连助手…".into() } else { self.aide.status.clone() },
            (false, _) => String::new(),
            (_, (0, 0)) => "没有会话在干活".into(),
            (_, (n, 0)) => format!("{n} 段会话在干活"),
            (_, (0, n)) => format!("{n} 段会话在等你"),
            (_, (n, waits)) => format!("{n} 段会话在干活，{waits} 段在等你"),
        };
        // 窄得只写得下「…」就不写
        let room = left - x - w - 24.0;
        if room > 40.0 {
            self.words(&note, 12.0, false, x + w + 12.0, y + 6.5, room, NO_CLIP, look::DIM);
        }

        // 还用不了：说清楚为什么、下一步点什么
        let mid = area[1] + area[3] * 0.36;
        let stuck: Option<(String, Option<(&str, Hit)>)> = if !usable {
            let next = if self.aide.absent() {
                Some(("装上", Hit::AideInstall))
            } else if self.aide.cold() {
                Some(("再连一次", Hit::AideRetry))
            } else {
                None
            };
            // 头一回见到：它是干什么的
            let what = if matches!(next, Some((_, Hit::AideInstall))) && !self.aide.status.starts_with("没装成") { "。装上后它盯着这里的会话：做完了、等你批准了告诉你；本地模型、语音、定时任务、聊天工具也归它管" } else { "" };
            Some((format!("{}{what}", self.aide.status), next))
        } else if !self.aide.enabled() && self.aide.entries.is_empty() {
            Some(("助手现在关着。打开后它盯着这台机器上的会话：做完了、等你批准了告诉你，你说一句它替你转达".into(), Some(("打开助手", Hit::AideSwitch("enabled")))))
        } else if self.aide.entries.is_empty() {
            Some(("跟它说一句试试，比如「现在都在忙什么」".into(), None))
        } else {
            None
        };
        if let Some((text, next)) = stuck {
            let lines = wrap(&text, 14.0, (r[2] - 40.0).min(520.0));
            // 说得长、地方矮：往上挪，按钮要看得见
            let high = lines.len() as f32 * 23.0 + 48.0;
            let mid = mid.min(area[1] + area[3] - high).max(area[1]);
            for (i, line) in lines.iter().enumerate() {
                let (k, lw, _) = self.text.label(line, 14.0, false, None);
                self.text.push(Src::Label(k), area[0] + (area[2] - lw) / 2.0, mid + i as f32 * 23.0, NO_CLIP, look::DIM);
            }
            if let Some((label, hit)) = next {
                let lw = self.text.label(label, 13.0, false, None).1 + 22.0;
                self.button(area[0] + (area[2] - lw) / 2.0, mid + lines.len() as f32 * 23.0 + 12.0, label, look::TINT, look::INK, hit, quads);
            }
        }
        if !usable {
            return;
        }

        let mut top = self.draw_chosen(r, true, quads);
        match self.aide.unsent() {
            Ok(text) => top = self.draw_unsent(r, top, &text, !connected, quads),
            Err(at) => at.into_iter().for_each(|at| self.wake_by(at)),
        }
        self.draw_aide_bar([x, top - 6.0, r[2]], quads);
        quads.push(Quad::fill(r, look::FILL1, 16.0, NO_CLIP));
        // 字从哪开始和 draw_field 的一样：点哪、输入法的框都按它算
        self.hits.push(([r[0] + TEXT_X - 10.0, r[1] + 4.0, r[2] - TEXT_X + 4.0, r[3] - 8.0], Hit::Field(0)));
        let on = self.focus_id() == Some(0) && !self.in_terminal();
        let voice = &self.aide.voice;
        let stop = if self.aide.on_call() { voice["asks"] == true || matches!(voice["state"].as_str(), Some("thinking" | "speaking")) } else { reacting };
        let keys = keys_w(r[2], stop, self.aide.on_call() || self.fitting_note().is_some());
        let clip = [r[0], r[1] + 6.0, r[0] + r[2] - keys, r[1] + r[3] - 6.0];
        let source = self.source(0);
        if self.page.as_ref().is_some_and(|p| p.fields[0].text.is_empty()) {
            let nod = self.aide.wanted().map(|e| e.id.clone());
            self.aide.answers = nod.or_else(|| self.aide.asks().and_then(|q| q["id"].as_str()).map(str::to_string));
        }
        let takes = self.aide_takes();
        let State { page, text, aide, brain, .. } = self;
        let field = &mut page.as_mut().unwrap().fields[0];
        field.wide = Some(r[2] - TEXT_X - keys);
        let can = takes && field.preedit.is_none() && (!field.text.trim().is_empty() || !brain.aside.is_empty());
        aide.draft.clone_from(&field.text);
        let hint = match aide.wanted() {
            Some(e) if e.data["approvalSession"].is_string() => "说「可以」就是批准；说别的，这件先不做，听你的",
            Some(_) => "说「可以」就是批准，「不行」就是拒绝",
            None if aide.asks().is_some() => "在这里写你的回答",
            None => "跟助手说…  / 用命令，@ 直接发给一段会话",
        };
        field.draw(Src::Field(source), r[0] + TEXT_X, r[1] + 12.0, r[3] - 24.0, clip, text, quads, hint, on);
        self.draw_sends(r, (Hit::AideSay, can), stop.then_some((Hit::AideStop, false)), quads);
        self.draw_box_keys(r, stop, true, quads);
        // 框下面同对话那边：它自己用哪个、替你开的会话用哪个。两个都写出来，不然容易以为换的是它自己的
        let mut right = r[0] + r[2] - 6.0;
        for (lead, pref, about) in [
            ("开会话用 ", Pref::OPENED, "助手替你开会话时用它；没选就跟新对话一样"),
            ("助手用 ", Pref::For(Job::Aide(self.aide.engine_key())), "它自己回你、派活都用它；在等额度时换一个，马上接着做"),
        ] {
            let (all, now) = self.choices(pref);
            if all.len() > 1 {
                let one = &all[now];
                let name = if now == 0 && !one.2.is_empty() { &one.2 } else { &one.1 };
                right = self.draw_named(lead, name, [right, r[1] + r[3] + 5.0, r[2] / 2.0 - 12.0], pref, about, quads) - 4.0;
            }
        }
        if self.chat.near_top(area[3]) {
            self.aide.load_older();
        }
    }

    /// 设置里它的那页
    pub fn draw_aide_settings(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "", "住在那台机器上，和 Friday 里的是同一个", quads);
        if !self.aide.known() {
            self.words(&self.aide.status.clone(), 13.0, false, x, y, w, NO_CLIP, look::DIM);
            if self.aide.absent() {
                self.button(x, y + 30.0, "装上", look::TINT, look::INK, Hit::AideInstall, quads);
            } else if self.aide.cold() {
                self.button(x, y + 30.0, "再连一次", look::TINT, look::INK, Hit::AideRetry, quads);
            }
            return;
        }
        let (top, bottom) = (y - 6.0, area[1] + area[3]);
        let clip = [area[0], top, area[0] + area[2], bottom];
        let config = self.aide.state["config"].clone();
        // 上回画了多高，按它滚
        let from = top - self.scrolled(top, bottom, self.page.as_ref().map_or(0.0, |p| p.high));

        let on = |key: &str| config[key] == true;
        let mut ry = self.switches(&[
            (on("enabled"), "助手", "盯着这台机器上的会话，替你转达；关了它什么都不做", Hit::AideSwitch("enabled")),
            (on("autoContinue"), "没做到的让它接着做", "一轮做完它对照你的要求看一遍，差的直接让会话补上；关着先问你", Hit::AideSwitch("autoContinue")),
            (on("confirmDestructive"), "删除类的先问你", "你让它转达的活里有删东西、不好撤回的，先跟你确认", Hit::AideSwitch("confirmDestructive")),
        ], [x, from, w], clip, quads);

        self.words("什么时候叫你", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        let rules = [("important", "要紧的"), ("all", "都叫"), ("none", "不叫")].map(|(v, label)| (label, config["pushRule"] == v, Hit::AideSet("pushRule", v)));
        ry = self.picks(&rules, [x, ry + 40.0, w], clip, quads);

        ry += 14.0;
        self.card([x, ry, w, 50.0], 50.0, clip, quads);
        self.draw_offer_row([x, ry, w], "用哪个模型", "听懂你的话、派活、回你，都用它", Pref::For(Job::Aide("brainEngineID")), clip, quads);
        ry += 50.0;

        self.words("语音", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        ry += 36.0;
        let speech = self.aide.speech().clone();
        let (line, install) = match speech["status"].as_str().unwrap_or("") {
            "" if self.aide.powers["refreshing"] == true || self.aide.powers.is_null() => (self.awaiting("正在看这台能不能用…").to_string(), false),
            "" if self.aide.lacks().is_some() => (self.aide.lacks().unwrap_or("").to_string(), false),
            "" => (format!("这台用不了：{}", Some(self.aide.powers["indexError"].as_str().unwrap_or("")).filter(|e| !e.is_empty()).unwrap_or("还没有给这种机器的本地语音")), false),
            "notInstalled" => {
                let how = if speech["slow"] == true { "听写在那台机器上做；它没有显卡，念不过来，只写不念" } else { "听写和念话都在那台机器上做" };
                (format!("还没装。{how}（{}）", speech["downloadSizeText"].as_str().unwrap_or("")), true)
            }
            "downloading" => (format!("正在装：{}", speech["statusText"].as_str().unwrap_or("")), false),
            "failed" => (format!("没起来：{}", speech["error"].as_str().unwrap_or("")), true),
            _ if speech["slow"] == true => ("装好了：在助手页点「说话」。它没有显卡，念不过来，只写不念".into(), false),
            _ => ("装好了：在助手页点「说话」".into(), false),
        };
        // 这台系统自带的顶着用
        let line = match speech["status"].as_str() {
            None if parley::usual() => "说话用这台自带的听和念，在助手页点「说话」".into(),
            Some("notInstalled") if parley::usual() => format!("没装也能说：听和念用这台自带的。装上能只认你的声音、换声音（{}）", speech["downloadSizeText"].as_str().unwrap_or("")),
            _ => line,
        };
        let left = if install { self.buttons(x + w, ry - 2.0, &[("装上", look::TINT, Hit::AideSpeech)], clip, quads) } else { x + w };
        self.words(&line, 12.5, false, x, ry + 4.0, left - x - 12.0, clip, look::DIM);
        ry += 34.0;
        ry = self.draw_voices(x, ry, w, clip, quads);

        ry = self.draw_speed([x, ry, w], clip, quads);
        if self.aide.has_speech() || parley::usual() {
            let on = self.kept.borrow().listens();
            let about = "你说完了、新的回答来了才换过去。觉得它声音变小了就关掉（关了要先点「停下」再说）";
            let mut all = vec![(on, "它念的时候也听着你", about, Hit::Listens)];
            // 旧的后台程序不会挑空当念，不列
            if let Some(on) = config["speakNotices"].as_bool() {
                all.push((on, "说着话时，它主动说的也念", "会话做完了这类：等你没在说、静下来再念开头几句", Hit::AideSwitch("speakNotices")));
            }
            ry = self.switches(&all, [x, ry, w], clip, quads) + 10.0;
        }
        ry = self.draw_print([x, ry, w], clip, quads);
        ry = self.draw_channels([x, ry, w], clip, quads) + 14.0;
        self.button_in(x, ry, "更多：名字、另用的模型、放宽权限", look::FILL2, look::INK, Hit::AideMore, clip, quads);
        ry += 44.0;
        if let Some(p) = self.page.as_mut() {
            p.high = ry - from;
        }
    }

    /// 打开设置里它的那页
    pub fn list_aide(&mut self) {
        self.aide.code = None;
        self.sheet(Page::new(Kind::AideSettings));
        self.aide.powered = false;
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    impl Aide {
        /// haul.rs 的测试：跟它说一句
        pub fn say_line(&mut self, text: &str) {
            self.put(text.into(), Vec::new());
        }
    }

    /// 那头：说 Friday 远程协议里助手和语音那几句，收到的记下来
    #[cfg(unix)]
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
        result = {"tasks": [] if method == "loops.remove" else tasks, "startup": method == "loops.setStartup"}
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

    #[cfg(unix)]
    fn until(a: &mut Aide, what: &str, done: impl Fn(&Aide) -> bool) {
        let t = Instant::now();
        while !done(a) {
            assert!(t.elapsed().as_secs() < 15, "等不到：{what}（{}）", a.status);
            a.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// 定时任务交给助手的那条：只写第几次、做什么；聊天工具里说的写从哪来
    /// 它自己要做的事等着：左边那行、输入框上面那条写「等你确认」，点了就不写了
    #[test]
    fn its_own_nod_shows_until_answered() {
        let mut a = Aide::default();
        let entry = |data: Value| Entry::new(&json!({ "id": "1", "kind": "receipt", "text": "等确认", "data": data }));
        a.entries.push(entry(json!({ "approvalEventID": "E", "conversationID": "C" })));
        assert!(!a.begs(), "会话的不算");
        a.entries.push(entry(json!({ "approvalEventID": "F", "approvalSession": "s" })));
        assert!(a.begs());
        assert_eq!(a.begged(3.0), Some(3.0), "没写什么时候的，照看到它的时候算");
        a.entries.last_mut().unwrap().at = chrono::DateTime::from_timestamp(crate::usage::now() - 700, 0).unwrap().to_rfc3339();
        assert!((700.0..760.0).contains(&a.begged(900.0).unwrap()));
        // 「可以接着做」的后来，也不挡着它；摆着的那张先答完
        let card = |a: &Aide| a.waiting().map(|e| e.data["approvalEventID"].as_str().unwrap_or("可以接着做").to_string()).unwrap_or_default();
        let named = |id: &str, data: Value| Entry { id: id.into(), ..entry(data) };
        a.entries = vec![named("1", json!({ "approvalEventID": "F", "approvalSession": "s" })), named("2", json!({ "question": { "state": "pending", "proposal": "接着做登录" } }))].into();
        a.showing = "2".into();
        a.place();
        assert_eq!((card(&a), a.just_swapped()), ("F".into(), true));
        a.entries.push(named("3", json!({ "approvalEventID": "E" })));
        assert_eq!(card(&a), "F");
        // 打的「可以」「不行」就是点按钮；打到一半换上来的那张不算
        assert_eq!(a.nodded("可以"), None);
        a.answers = Some("1".into());
        assert_eq!(["可以", "都行", "不行。", "先别动 dist"].map(|t| a.nodded(t)), [Some(true), Some(true), Some(false), None]);
        a.entries[0].data["approval"] = json!({ "state": "denied" });
        assert!(!a.begs());
        assert_eq!((card(&a), a.nodded("可以")), ("E".into(), None));
        a.entries.pop();
        assert_eq!(card(&a), "可以接着做");
    }

    #[test]
    fn says_who_is_still_at_it() {
        let mut a = Aide::default();
        assert!(a.helpers().is_none());
        let at = |ago: i64| chrono::DateTime::from_timestamp(crate::usage::now() - ago, 0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let words = |a: &Aide| a.helpers().map(|(all, rests, secs)| (crate::doing::team(all, rests), secs)).unwrap();
        // 排着的还没开始：没有几时开始
        a.state = json!({ "helpers": [{ "started": at(70) }, { "started": at(30) }, { "started": null }] });
        let ((shape, said), secs) = words(&a);
        assert!(shape == Shape::Team && said == "3 个子智能体在干" && (70.0..75.0).contains(&secs), "{said} {secs}");
        a.state["helpers"][1]["rests"] = json!({ "kind": "busy", "resumeAt": at(5) });
        assert_eq!(words(&a).0, (Shape::Team, "2 个子智能体在干，1 个在等模型服务".into()));
        a.state = json!({ "helpers": [{ "started": at(9), "rests": { "kind": "network", "resumeAt": at(5) } }] });
        assert_eq!(words(&a).0, (Shape::Wait, "1 个子智能体在等网络，通了接着做".into()));
        assert_eq!(a.at_work(), "派出去的 1 个子智能体会停掉。\n");
        a.state = json!({ "helpers": [] });
        assert!(a.helpers().is_none() && a.resting().is_none() && a.at_work().is_empty());
        a.state = json!({ "reacting": true, "rests": { "kind": "busy", "resumeAt": at(5) } });
        assert_eq!(a.resting().unwrap().words(), "模型服务忙，好了接着做");
        a.state["helpers"] = json!([{ "started": at(9) }, { "started": null }]);
        assert_eq!(a.at_work(), "正在回的这句、派出去的 2 个子智能体会停掉。\n");
    }

    #[test]
    fn says_what_it_is_looking_at() {
        let mut a = Aide::default();
        let entry = |text: &str, streaming: bool| json!({ "entry": { "id": "r", "kind": "assistant", "text": text, "streaming": streaming } });
        a.event("assistant.state", json!({ "reacting": true }));
        assert_eq!(a.at_it(), (Shape::Think, THINKING.into()));
        a.event("assistant.state", json!({ "reacting": true, "about": "「跑单测」的结果" }));
        assert_eq!(a.at_it(), (Shape::Think, "在看「跑单测」的结果…".into()));
        // 去用工具、开始写了就说那个
        a.event("assistant.state", json!({ "reacting": true, "about": "「跑单测」的结果", "doing": { "id": "c", "name": "run_shell", "brief": "ls" } }));
        assert_eq!(a.at_it(), (Shape::Run, WORKING.into()));
        a.event("assistant.state", json!({ "reacting": true, "about": "「跑单测」的结果" }));
        a.event("assistant.entry", entry("单测", true));
        assert_eq!(a.at_it(), (Shape::Text, WRITING.into()));
        // 下一轮是人说话引起的
        a.event("assistant.entry", entry("单测过了。", false));
        a.event("assistant.state", json!({ "reacting": true }));
        assert_eq!(a.at_it(), (Shape::Think, THINKING.into()));
    }

    /// 助手页上那张智能体卡片：先来整份，后面一步步接着；要你点头的认得出是哪个
    #[test]
    fn the_card_follows_what_the_helpers_do() {
        let mut a = Aide::default();
        let entry = |id: &str, at: &str, kind: &str, text: &str, data: Value| json!({ "entry": { "id": id, "at": format!("2026-12-28T10:00:{at}Z"), "kind": kind, "text": text, "data": data } });
        a.event("assistant.entry", entry("u", "00", "user", "看看谁占着磁盘\n快点", Value::Null));
        a.event("assistant.entry", entry("t", "02", "tool", "派子智能体 · 查磁盘的", json!({ "name": "delegate_task", "ok": true })));
        let t0 = brain::parse_iso("2026-12-28T10:00:00Z") * 1000;
        assert_eq!(a.told_it(), [(t0, "看看谁占着磁盘".to_string())]);
        assert_eq!(a.track().len(), 1);

        let agent = |id: &str, state: &str, reply: &str| json!({ "id": id, "name": id, "state": state, "started": "2026-12-28T10:00:02Z", "reply": reply, "transcript": [] });
        let look = |a: &Aide| a.crew.all.iter().map(|r| format!("{} {} {}", r.name, r.state, r.track.len())).collect::<Vec<_>>();
        a.event("assistant.agents", json!({ "agents": [agent("旧的", "done", "好"), agent("k1", "running", "")] }));
        let step = |id: &str, kind: &str, data: Value| json!({ "type": "agent.event", "at": t0 + 3000, "data": { "agent": id, "type": kind, "data": data } });
        a.event("assistant.agent", step("k1", "tool", json!({ "id": "c", "name": "run_shell", "arguments": { "command": "du" } })));
        a.event("assistant.agent", step("没见过的", "text", json!({ "text": "?" })));
        a.event("assistant.agent", json!({ "type": "agent", "at": t0 + 4000, "data": agent("k2", "waiting", "") }));
        assert_eq!(look(&a), ["k1 running 1", "旧的 done 0", "k2 waiting 0"]);
        a.event("assistant.agent", json!({ "type": "agent", "at": t0 + 9000, "data": agent("k1", "done", "是缓存") }));
        assert_eq!((look(&a)[0].as_str(), a.crew.all[0].reply.as_str()), ("k1 done 1", "是缓存"));

        // 重写了的图：它们做完的每一步、没看着的时候做的、它自己又发来一遍的；只是读的、说过的、你发的不算
        let mut drew = |a: &mut Aide, name: &str, call: &str, at: i64, path: &str| {
            let at = |v: Value| { let mut v = v; v["at"] = json!(t0 + at); v };
            a.event("assistant.agent", at(step("k1", "tool", json!({ "id": call, "name": name }))));
            a.event("assistant.agent", at(step("k1", "result", json!({ "id": call, "ok": true, "media": [path] }))));
            std::mem::take(&mut a.crew.remade)
        };
        assert_eq!(drew(&mut a, "run_shell", "d1", 10_000, "/w/图.png"), ["/w/图.png"]);
        assert!(drew(&mut a, "read_file", "d2", 11_000, "/w/旧.png").is_empty());
        assert_eq!(drew(&mut a, "run_shell", "d3", 12_000, "/w/图.png"), ["/w/图.png"]);
        let made = |call: &str, at: i64, path: &str| json!({ "type": "tool", "call": call, "name": "run_shell", "at": t0 + at, "ms": 500, "media": [path] });
        let mut whole = agent("k1", "done", "");
        whole["transcript"] = json!([made("d3", 11_500, "/w/图.png"), made("d4", 12_000, "/w/又.png")]);
        a.event("assistant.agents", json!({ "agents": [whole] }));
        assert_eq!(std::mem::take(&mut a.crew.remade), ["/w/又.png"]);
        a.event("assistant.entry", entry("p1", "20", "assistant", "给你", json!({ "attachments": [{ "path": "/w/图.png", "name": "图.png" }] })));
        a.event("assistant.entry", entry("p1", "20", "assistant", "给你了", json!({ "attachments": [{ "path": "/w/图.png", "name": "图.png" }] })));
        a.event("assistant.entry", entry("p2", "21", "user", "看这张", json!({ "attachments": ["/w/我的.png"] })));
        assert_eq!(std::mem::take(&mut a.crew.remade), ["/w/图.png"]);
        a.event("assistant.agents", json!({ "agents": [agent("旧的", "done", "好"), agent("k1", "done", "是缓存"), agent("k2", "waiting", "")] }));

        let nod = |state: Value| entry("n", "05", "receipt", "等确认｜本机｜助手自己要做的\n删掉缓存", json!({ "approvalEventID": "E", "approvalAgent": "k2", "approval": state }));
        a.event("assistant.entry", nod(Value::Null));
        assert_eq!((a.asking_for("k2").as_deref(), a.asking_for("k1")), (Some("删掉缓存"), None));
        a.event("assistant.entry", nod(json!({ "state": "approved" })));
        assert!(a.asking_for("k2").is_none());

        // 补的那句交到了没有
        a.answered(Ask::Tell("快点".into()), Ok(json!({ "name": "k2" })));
        assert_eq!(a.crew.told.take(), Some(Ok("k2".into())));
        a.crew.watching = Some(true);
        a.attach(Err(std::io::Error::other("没有")));
        assert!(a.crew.watching.is_none());
    }

    /// 补给子智能体的话还没回就断了：都还给输入框，说不知道交到没有
    #[cfg(unix)]
    #[test]
    fn what_a_helper_was_told_comes_back_when_cut_off() {
        let mut a = Aide::default();
        a.attach(Conn::spawn("sh", &["-c".into(), "read a; read b; read c".into()], &[], "没回就断".into(), || {}));
        a.status.clear();
        a.tell_agent("k1", "快点");
        a.tell_agent("k1", "再看看乙");
        until(&mut a, "断了", |a| a.crew.told.is_some());
        assert_eq!(a.crew.told.take(), Some(Err(("快点 再看看乙".into(), crate::crew::UNSURE.into()))));
    }

    /// 点了、没等到回音就断的：说一声；填着的那页写在页上，不一直「正在…」
    #[cfg(unix)]
    #[test]
    fn what_was_pressed_is_never_lost_silently() {
        use crate::brain::{COMING, UNSURE};
        let lost = |press: &dyn Fn(&mut Aide)| {
            let mut a = Aide::default();
            (a.able.asked, a.opened) = (true, Some("甲".into()));
            a.attach(Conn::spawn("sh", &["-c".into(), "read a; read b".into()], &[], "没回就断".into(), || {}));
            assert!(!a.able.asked && a.opened.is_none(), "上一条线上问的不会回了");
            // 还没握完手：不送
            assert_eq!((a.act("x", json!({}), Ask::Hooks), a.note.take().as_deref()), (false, Some(COMING)));
            a.status.clear();
            press(&mut a);
            until(&mut a, "断了", |a| a.conn.is_none());
            a
        };
        let act = |what: fn() -> Ask| lost(&|a| assert!(a.act("x", json!({}), what())));
        for what in [|| Ask::Hooks, || Ask::Plugins, || Ask::Able, || Ask::Do("改设置")] as [fn() -> Ask; 4] {
            assert_eq!(act(what).note.take().as_deref(), Some(UNSURE));
        }
        // 自己去问的，没人点过
        assert_eq!(lost(&|a| a.ask("hooks.state", json!({}), Ask::Hooks)).note, None);
        // 填着的那几页在等：写在页上，不再说一遍
        let said = |a: Aide| match (a.news, a.ran) {
            (Some(News::Found(Err(e)) | News::Installed(Err(e)) | News::Saved(e)), None) => (e, a.note),
            (None, Some((_, crate::scripts::News::Saved(Err(e))))) => (e, a.note),
            _ => panic!("没说"),
        };
        for what in [|| Ask::PluginLook, || Ask::PluginInstall, || Ask::HooksSave, || Ask::ScriptSave("甲".into())] as [fn() -> Ask; 4] {
            assert_eq!(said(act(what)), (GONE.into(), None));
        }
        // 断着点的：没送出去，不记着
        let mut a = act(|| Ask::Hooks);
        a.again = Some(Instant::now());
        assert_eq!((a.act("x", json!({}), Ask::Hooks), a.note.take().as_deref(), a.asked.len()), (false, Some(COMING), 0));
    }

    /// 点派子智能体的那行，找到的是它派的那几个；有的服务每一轮的调用都从头编号，不能认到别的轮去
    #[test]
    fn a_row_leads_to_the_helpers_it_sent() {
        let mut a = Aide::default();
        let entry = |id: &str, at: &str, data: Value| json!({ "entry": { "id": id, "at": format!("2026-12-28T10:{at}Z"), "kind": "tool", "text": "派子智能体", "data": data } });
        let sent = |call: &str| json!({ "name": "run_parallel_tasks", "call": call, "arguments": { "tasks": [{ "name": "甲" }, { "name": "乙", "task": "看看" }] } });
        a.event("assistant.entry", entry("一", "00:02", sent("call_0")));
        a.event("assistant.entry", entry("二", "05:01", sent("call_0")));
        a.event("assistant.entry", entry("旧", "06:00", json!({ "name": "delegate_task" })));
        a.event("assistant.entry", entry("没了", "07:00", sent("call_9")));
        let agent = |id: &str, call: &str, slot: usize, at: &str, parent: Value| json!({ "id": id, "name": id, "state": "done", "call": call, "slot": slot, "parent": parent, "started": format!("2026-12-28T10:{at}Z"), "transcript": [] });
        let all = [
            agent("a1", "call_0", 0, "00:02", Value::Null),
            agent("a2", "call_0", 1, "00:01", Value::Null),
            // 它派的下级、工作流里后来才开始的一步
            agent("a11", "call_0", 0, "00:09", json!("a1")),
            agent("a3", "call_0", 2, "03:00", Value::Null),
            agent("b1", "call_0", 0, "05:00", Value::Null),
        ];
        a.event("assistant.agents", json!({ "agents": all }));
        let sent = |id: &str| a.sent(id).iter().map(|r| r.id.as_str()).collect::<Vec<_>>().join(" ");
        assert_eq!((sent("一").as_str(), sent("二").as_str()), ("a1 a2 a3", "b1"));
        assert!(a.sent("没了").is_empty() && a.sent("没有这条").is_empty());

        // 记着是哪次调用的点了到卡片里去，旧的照旧在原地展开
        let (none, msgs) = (std::collections::HashSet::new(), a.talk());
        assert!(msgs.iter().flat_map(|m| &m.0.blocks).any(|b| matches!(b, Block::Tool(t) if t.brief == "甲、乙")));
        let rows: Vec<(String, bool)> = msgs.iter().flat_map(|(m, _)| brain::view(m, &[], false, &brain::How { open: &none, full: false, asks: Vec::new() }).lines).filter_map(|l| if let crate::doc::Line::Row(r) = l { Some((r.key.clone(), r.leads)) } else { None }).collect();
        assert_eq!(rows, [("sent:一".to_string(), true), ("sent:二".into(), true), ("旧".into(), false), ("sent:没了".into(), true)]);
    }

    /// 「正在处理」是接着最后那条，还是另起一段：跑完的那行落进对话时要在原地
    #[test]
    fn the_strip_stands_where_the_next_step_will_land() {
        let mut a = Aide::default();
        let entry = |id: &str, kind: &str, text: &str, streaming: bool, data: Value| json!({ "entry": { "id": id, "at": "2026-12-29T10:00:02Z", "kind": kind, "text": text, "streaming": streaming, "data": data } });
        let state = |reacting: bool, helpers: Value| json!({ "enabled": true, "reacting": reacting, "helpers": helpers });
        let mut hears = |method: &str, v: Value| {
            a.event(&format!("assistant.{method}"), v);
            a.apart()
        };
        assert!(!hears("state", state(false, json!([]))), "还没有一条");
        assert!(hears("entry", entry("u1", "user", "看看", false, Value::Null)));
        assert!(hears("state", state(true, json!([]))));
        // 还没说话就用了工具：那行自己落在新的一段里，后面的接着它
        assert!(!hears("entry", entry("t1", "tool", "跑命令", false, json!({ "name": "run_shell", "reply": "r1" }))));
        assert!(!hears("state", state(true, json!([]))));
        assert!(!hears("entry", entry("r1", "assistant", "看了", true, Value::Null)));
        assert!(!hears("state", state(true, json!([]))));
        // 写完了、状态还没跟上的那一下不动；闲下来也不动
        assert!(!hears("entry", entry("r1", "assistant", "看了", false, Value::Null)));
        assert!(!hears("state", state(false, json!([]))));
        // 派出去的还在干、它自己又想起来了：下一段的事。想完了没说什么，留着，不一上一下地跳
        assert!(hears("state", state(false, json!([{ "started": "2026-12-29T10:00:02Z" }]))));
        assert!(hears("state", state(true, json!([]))));
        assert!(hears("entry", entry("r2", "assistant", "", false, json!({ "silent": true }))));
        assert!(hears("state", state(false, json!([]))));
        assert!(!hears("entry", entry("r3", "assistant", "还有", true, Value::Null)));
        // 会话的回执、说明后面都是新的一段，闲着也是
        assert!(!hears("entry", entry("r3", "assistant", "还有", false, Value::Null)));
        assert!(hears("entry", entry("c1", "receipt", "完成｜本机｜看看", false, Value::Null)));
        assert!(hears("state", state(true, json!([]))));
        // 不给看的回复里用过工具：那行自己在那儿，说完了就是另一段
        assert!(!hears("entry", entry("t2", "tool", "跑命令", false, json!({ "name": "run_shell", "reply": "r4" }))));
        assert!(!hears("entry", entry("r4", "assistant", "", false, json!({ "silent": true }))));
        assert!(hears("state", state(true, json!([]))));
        // 工具记在回复后面，也还是那一条：写着的时候接着它，写完了的算完
        assert!(!hears("entry", entry("r5", "assistant", "先看", true, Value::Null)));
        assert!(!hears("entry", entry("t3", "tool", "跑命令", false, json!({ "name": "run_shell", "reply": "r5" }))));
        assert!(!hears("entry", entry("r5", "assistant", "先看，好了", false, Value::Null)));
        assert!(hears("state", state(true, json!([]))));
        // 写到一半来了条回执，它又用了工具：工具画在上面那条里，最后露着的是回执
        assert!(!hears("entry", entry("r6", "assistant", "再看", true, Value::Null)));
        assert!(hears("entry", entry("c2", "receipt", "完成｜本机｜看看", false, Value::Null)));
        assert!(hears("entry", entry("t4", "tool", "跑命令", false, json!({ "name": "run_shell", "reply": "r6" }))));
    }

    /// 派子智能体的那行写着它派的怎样了：等你点头 > 在干 > 等着 > 没做成 > 停掉了 > 做完
    #[test]
    fn a_row_says_how_the_helpers_are_doing() {
        let mut a = Aide::default();
        a.event("assistant.entry", json!({ "entry": { "id": "一", "at": "2026-12-28T10:00:02Z", "kind": "tool", "text": "派子智能体", "data": { "name": "run_parallel_tasks", "call": "c1", "arguments": { "tasks": [{ "name": "甲" }, { "name": "乙" }] } } } }));
        let row = |a: &Aide| {
            let all = a.talk();
            all.iter().flat_map(|m| &m.0.blocks).find_map(|b| if let Block::Tool(t) = b { Some(format!("{} {}", t.status, t.brief)) } else { None }).unwrap()
        };
        let agent = |id: &str, state: &str| json!({ "id": id, "name": id, "state": state, "call": "c1", "started": "2026-12-28T10:00:01Z" });
        assert_eq!(row(&a), "用了工具 甲、乙");
        a.event("assistant.agents", json!({ "agents": [agent("甲", "running"), agent("乙", "waiting")] }));
        assert_eq!(row(&a), "在跑 甲、乙");
        a.changed = Changed::No;
        let hears = |a: &mut Aide, data: Value| {
            a.changed = Changed::No;
            a.event("assistant.agent", json!({ "type": "agent", "at": 0, "data": data }));
            (row(a), a.changed == Changed::Live)
        };
        // 用了个工具，还在干：不用重画
        assert_eq!(hears(&mut a, agent("甲", "running")), ("在跑 甲、乙".into(), false));
        assert_eq!(hears(&mut a, agent("甲", "failed")), ("等着 甲、乙".into(), true));
        let mut rests = agent("乙", "running");
        rests["activity"] = json!({ "kind": "quota", "of": "network", "resumeAt": "2099-01-01T00:00:00Z" });
        let (said, fresh) = hears(&mut a, rests);
        assert!(said.starts_with("等着 甲、乙 · ") && fresh, "{said}");
        a.event("assistant.entry", json!({ "entry": { "id": "要", "at": "2026-12-28T10:00:09Z", "kind": "receipt", "text": "等确认｜本机｜乙\nrm -rf old", "data": { "approvalEventID": "e1", "approvalAgent": "乙", "needsReply": true } } }));
        assert!(row(&a).starts_with("等你确认 甲、乙"));
        // 乙又往下派的那个在等：写在乙这一行
        a.entries.last_mut().unwrap().data["approvalAgent"] = json!("丙");
        assert!(row(&a).starts_with("等着 甲、乙"));
        let mut below = agent("丙", "running");
        (below["parent"], below["call"]) = (json!("乙"), json!("c2"));
        assert!(hears(&mut a, below.clone()).0.starts_with("等你确认 甲、乙"));
        below["state"] = json!("done");
        assert!(hears(&mut a, below).0.starts_with("等着 甲、乙"), "它完了，那条还没收掉");
        a.entries.pop();
        assert_eq!(hears(&mut a, agent("乙", "done")).0, "没做成 甲、乙 · 1 个没做成");
        assert_eq!(hears(&mut a, agent("乙", "failed")).0, "没做成 甲、乙");
        assert_eq!((hears(&mut a, agent("乙", "stopped")).0, hears(&mut a, agent("甲", "done")).0), ("没做成 甲、乙 · 1 个没做成".into(), "停掉了 甲、乙".into()));
        assert_eq!(hears(&mut a, agent("乙", "done")).0, "交回了 甲、乙");
    }

    // ---- 接真的后台程序和大脑（假模型）：cargo test --release -- --ignored ----

    fn wait(a: &mut Aide, what: &str, done: impl Fn(&Aide) -> bool) {
        let t = Instant::now();
        while !done(a) {
            let said: Vec<String> = a.entries.iter().map(|e| format!("{} {}", e.kind, e.text)).collect();
            assert!(t.elapsed() < std::time::Duration::from_secs(40), "等不到：{what}（{}）\n{:?}\n{}", a.status, helpers(a), said.join("\n"));
            std::thread::sleep(std::time::Duration::from_millis(5));
            a.poll();
        }
    }

    /// 派出去的：谁、怎样了、补给它还没看的
    fn helpers(a: &Aide) -> Vec<String> {
        a.crew.all.iter().map(|r| format!("{} {} {:?}", r.name, r.mood(), r.inbox.iter().map(|i| i.1.as_str()).collect::<Vec<_>>())).collect()
    }

    /// 派子智能体的那几行写着怎样了
    fn rows(a: &Aide) -> Vec<&'static str> {
        a.talk().iter().flat_map(|m| &m.0.blocks).filter_map(|b| if let Block::Tool(t) = b { Some(t.status) } else { None }).collect()
    }

    /// 开着助手页和智能体卡片
    fn open(w: &crate::brain::tests::World) -> Aide {
        let mut a = Aide::default();
        a.attach(w.gateway());
        wait(&mut a, "连上", Aide::connected);
        a.tell("打开", "assistant.settings.update", json!({ "enabled": true, "autoWakesPerHour": 0 }));
        a.watch_crew(Some(true));
        wait(&mut a, "整份来了", |a| a.crew.whole && a.enabled());
        a
    }

    /// 给助手派出去的补一句、撤回一句：它看到的只有留着的那句；交回了再补就补不了，字还回来
    #[test]
    #[ignore = "要 edith、edith-friday 的程序"]
    fn tells_a_helper_of_the_assistant() {
        let mut w = crate::brain::tests::World::new("aide-tell");
        w.hub = true;
        let mut a = open(&w);
        a.put("派活测试，慢一点，再慢点".into(), Vec::new());
        wait(&mut a, "派出去了", |a| a.crew.all.iter().any(|r| r.running()));
        let id = a.crew.all[0].id.clone();
        a.tell_agent(&id, "顺便看看乙");
        wait(&mut a, "一句在了", |a| a.crew.all[0].inbox.len() == 1);
        a.tell_agent(&id, "别忘了丙");
        wait(&mut a, "两句都在", |a| a.crew.all[0].inbox.len() == 2);
        wait(&mut a, "交到了", |a| a.crew.told.is_some());
        assert_eq!(a.crew.told.take(), Some(Ok("小助手".into())));
        let item = a.crew.all[0].inbox.iter().find(|i| i.1 == "别忘了丙").unwrap().0.clone();
        a.untell_agent(&id, &item);
        wait(&mut a, "撤回了", |a| a.crew.all[0].inbox.len() == 1);
        wait(&mut a, "交回了", |a| !a.reacting() && a.helpers().is_none() && a.entries.iter().any(|e| e.text.contains("验收通过")));
        assert_eq!((helpers(&a), rows(&a)), (vec!["小助手 done []".to_string()], vec!["交回了"]));
        assert!(a.crew.all[0].reply.contains("看到补的话了"), "{}", a.crew.all[0].reply);
        let asked = std::fs::read_to_string(w.root.join("requests.jsonl")).unwrap();
        assert!(asked.contains("顺便看看乙") && !asked.contains("别忘了丙"));
        a.crew.told = None;
        a.tell_agent(&id, "再看看");
        wait(&mut a, "交不到", |a| a.crew.told.is_some());
        assert!(matches!(a.crew.told.take(), Some(Err((text, why))) if text == "再看看" && why.contains("做完了")));
    }

    /// 大脑忽然没了：在干的那个断了，助手自己再派一个，补给它的话带着；新的照样补得进话，卡片、那几行都跟着
    #[test]
    #[ignore = "要 edith、edith-friday 的程序"]
    fn helpers_of_the_assistant_after_the_brain_crashed() {
        let mut w = crate::brain::tests::World::new("aide-crash");
        w.hub = true;
        let mut a = open(&w);
        a.put("派活测试，慢一点，再慢点".into(), Vec::new());
        wait(&mut a, "派出去了", |a| !a.reacting() && a.crew.all.iter().any(|r| r.running()));
        let tell = |a: &mut Aide, at: usize, text: &str| {
            let id = a.crew.all[at].id.clone();
            a.tell_agent(&id, text);
            wait(a, "交到了", |a| a.crew.told.is_some());
            assert_eq!(a.crew.told.take(), Some(Ok("小助手".into())));
        };
        tell(&mut a, 0, "顺便看看乙");
        w.crash();
        wait(&mut a, "断了的写着没做成，又派了一个", |a| a.crew.all.len() == 2 && a.crew.all[0].mood() == "failed" && a.crew.all[1].running());
        tell(&mut a, 1, "别忘了丙");
        wait(&mut a, "交回了", |a| !a.reacting() && a.helpers().is_none() && a.entries.iter().any(|e| e.text.contains("验收通过")));
        assert_eq!((a.crew.all.len(), rows(&a)), (2, vec!["没做成", "交回了"]));
        assert!(a.crew.all[1].task.contains("补给它的话：「顺便看看乙」"), "{}", a.crew.all[1].task);
        assert!(a.crew.all[1].reply.contains("看到补的话了"), "{}", a.crew.all[1].reply);
        assert!(std::fs::read_to_string(w.root.join("requests.jsonl")).unwrap().contains("别忘了丙"));
    }

    /// 它自己在等额度：换了它用的模型，马上用新的接着做，不等到点；替你开的会话用哪个换了不相干
    #[test]
    #[ignore = "要 edith、edith-friday 的程序"]
    fn a_new_model_ends_the_wait() {
        let mut w = crate::brain::tests::World::new("aide-model");
        (w.hub, w.fresh) = (true, true);
        let base = w.base();
        let engine = |id: &str, name: &str| json!({ "id": id, "title": id, "baseURL": base, "model": name, "apiKeySecret": "none" });
        // 同一家的两个：一个用完了，另一个还能用
        let config = json!({ "defaultEngine": "main", "engines": [engine("main", "used-up"), engine("other", "glm-5.4")], "quotaFallback": "wait" });
        std::fs::write(w.root.join("home/config.json"), config.to_string()).unwrap();
        let mut a = open(&w);
        a.put("只聊天".into(), Vec::new());
        wait(&mut a, "在等额度", |a| a.resting().is_some());
        assert_eq!(a.engine_key(), "brainEngineID");
        a.tell("改设置", "assistant.settings.update", json!({ "sessionEngineID": "other" }));
        wait(&mut a, "改好了", |a| a.state["config"]["sessionEngineID"] == "other");
        assert!(a.resting().is_some());
        a.tell("改设置", "assistant.settings.update", json!({ "brainEngineID": "other" }));
        wait(&mut a, "接着做完", |a| !a.reacting() && a.resting().is_none());
        assert!(a.entries.last().is_some_and(|e| e.kind == "assistant" && !e.text.is_empty()), "{:?}", a.entries.last().map(|e| &e.text));
        let asked = std::fs::read_to_string(w.root.join("requests.jsonl")).unwrap();
        assert!(asked.contains(r#""model": "glm-5.4""#) || asked.contains(r#""model":"glm-5.4""#));
    }

    /// 在等额度的补了两句，大脑忽然没了：起来还是它，两句都在、还能撤回；额度来了接着干，看到留着的那句
    #[test]
    #[ignore = "要 edith、edith-friday 的程序"]
    fn a_waiting_helper_keeps_what_it_was_told() {
        let mut w = crate::brain::tests::World::new("aide-waits");
        (w.hub, w.fresh) = (true, true);
        // 两家：同一家的话，助手答成一句就当额度恢复了，在等的自己又去试
        let base = |host: &str| w.base().replace("127.0.0.1", host);
        let engine = |id: &str, host: &str, name: &str| json!({ "id": id, "title": id, "baseURL": base(host), "model": name, "apiKeySecret": "none" });
        let config = json!({ "defaultEngine": "main", "engines": [engine("main", "127.0.0.1", "glm-5.4"), engine("other", "localhost", "used-up")], "quotaFallback": "wait", "subAgentEngineID": "other" });
        std::fs::write(w.root.join("home/config.json"), config.to_string()).unwrap();
        let mut a = open(&w);
        a.put("派活测试".into(), Vec::new());
        wait(&mut a, "在等额度", |a| !a.reacting() && a.crew.all.iter().any(|r| r.mood() == "waiting" && r.rest.is_some()));
        let id = a.crew.all[0].id.clone();
        a.tell_agent(&id, "顺便看看乙");
        wait(&mut a, "一句在了", |a| a.crew.all[0].inbox.len() == 1);
        a.tell_agent(&id, "别忘了丙");
        wait(&mut a, "两句都在", |a| a.crew.all[0].inbox.len() == 2);
        w.crash();
        wait(&mut a, "没了", |a| a.helpers().is_none());
        wait(&mut a, "起来还在等", |a| a.helpers().is_some() && a.crew.all[0].mood() == "waiting" && a.crew.all[0].rest.is_some());
        assert_eq!((helpers(&a), a.crew.all[0].id == id), (vec![r#"小助手 waiting ["顺便看看乙", "别忘了丙"]"#.to_string()], true));
        let item = a.crew.all[0].inbox.iter().find(|i| i.1 == "别忘了丙").unwrap().0.clone();
        a.untell_agent(&id, &item);
        wait(&mut a, "撤回了", |a| a.crew.all[0].inbox.len() == 1);
        std::fs::write(w.root.join("requests.jsonl.charged"), "").unwrap();
        a.retry_agent(&id);
        wait(&mut a, "交回了", |a| !a.reacting() && a.helpers().is_none() && a.crew.all[0].mood() == "done");
        assert_eq!((helpers(&a), rows(&a)), (vec!["小助手 done []".to_string()], vec!["交回了"]));
        // 等着的那段写完才看到补的，重写了一遍：交回的只有后写的
        assert_eq!((a.crew.all[0].reply.matches("结论：").count(), a.crew.all[0].reply.contains("看到补的话了")), (1, true), "{}", a.crew.all[0].reply);
        let asked = std::fs::read_to_string(w.root.join("requests.jsonl")).unwrap();
        assert!(asked.contains("顺便看看乙") && !asked.contains("别忘了丙"));
    }

    #[test]
    fn a_loop_given_to_the_assistant_is_shown_short() {
        let shown = |source: &str, text: &str| {
            let m = Entry::new(&json!({ "id": "e", "at": "2026-12-22T14:00:00Z", "kind": "user", "source": source, "text": text })).msg(&[]).unwrap();
            (m.blocks.iter().map(|b| if let Block::Text(t) = b { t.as_str() } else { "" }).collect::<String>(), m.from.unwrap().contains("来自"))
        };
        assert_eq!(shown("loop:telegram", "（定时任务 #1（每天 22:00）第 2 次到点，照下面的做。）\n\n提醒喝水"), ("定时任务 #1（每天 22:00）第 2 次到点\n提醒喝水".into(), false));
        assert_eq!(shown("telegram", "（好的）\n提醒喝水"), ("（好的）\n提醒喝水".into(), true));
    }

    #[test]
    fn cards_offer_one_question_as_buttons() {
        let q = |text: &str, multiple: bool| json!({ "question": text, "multiple": multiple, "options": [{ "label": "甲", "detail": "省事" }, { "label": "乙", "detail": "" }] });
        let card = |all: Value| json!({ "session": "#3f2a 登录页", "call": "c", "questions": all });
        let mut a = Aide::default();
        let look = |a: &Aide| asked(a.asked().unwrap(), &a.picks);
        let show = |a: &mut Aide, id: &str, card: Value| {
            let mut card = card;
            (card["id"], card["state"]) = (json!(id), json!("pending"));
            a.entries = vec![Entry::new(&json!({ "id": "e", "kind": "receipt", "text": "", "data": { "question": card } }))].into();
        };
        show(&mut a, "1", card(json!([q("哪种", false)])));
        assert_eq!(look(&a), ("#3f2a 登录页\n哪种".into(), vec![("甲".into(), "省事".into()), ("乙".into(), String::new())]));
        assert_eq!(a.pick(Some(1)), Some(("1".into(), vec!["乙".into()])));
        // 几题的一题一题来，多选的勾好了再往下；点错了再点一下去掉
        show(&mut a, "2", card(json!([q("哪种", false), q("平台", true)])));
        assert!(look(&a).0.starts_with("#3f2a 登录页\n第 1 题，共 2 题\n哪种"));
        assert!(a.pick(Some(0)).is_none());
        assert!(look(&a).0.contains("第 2 题，共 2 题\n平台（可以多选）"));
        for i in [0, 1, 0, 0] {
            assert!(a.pick(Some(i)).is_none());
        }
        assert_eq!(a.pick(None), Some(("2".into(), vec!["甲".into(), "甲、乙".into()])));
        // 换了一张：从头来
        show(&mut a, "3", card(json!([q("平台", true)])));
        assert!(a.pick(None).is_none() && a.pick(Some(1)).is_none() && a.picks.done.is_empty());
        assert_eq!(a.pick(None), Some(("3".into(), vec!["乙".into()])));
        assert!(asked(&Value::Null, &Picks::default()).0.is_empty());
        // 跳过：答过的留着，剩下的都空着；打字回答时勾着的一起交
        show(&mut a, "4", card(json!([q("哪种", false), q("平台", true)])));
        assert!(a.pick(Some(0)).is_none() && a.pick(Some(1)).is_none());
        assert_eq!(a.ticked(), ["乙"]);
        assert_eq!(a.skip(), Some(("4".into(), vec!["甲".into(), String::new()])));
        assert!(a.ticked().is_empty());
    }

    /// 工具画在它用的那个地方：后台程序记的顺序不管（重开后工具在回复前面），位置按 UTF-16 算；那条回复不给看的自己一行。
    /// 给看的长内容收着，发来的文件画在最后
    #[test]
    fn tools_sit_where_they_were_used() {
        let entry = |id: &str, kind: &str, text: &str, data: Value| Entry::new(&json!({ "id": id, "at": "2026-12-22T14:00:00Z", "kind": kind, "text": text, "data": data }));
        let tool = |id: &str, reply: &str, offset: usize| entry(id, "tool", "转达 · 发给 #17f2 了", json!({ "name": "send_to_session", "reply": reply, "offset": offset, "result": "发给 #17f2 了", "ok": id != "t3" }));
        let look = |entries: Vec<Entry>| {
            let mut a = Aide { older: true, ..Aide::default() };
            a.entries = entries.into();
            let words = |b: &Block| match b {
                Block::Text(t) => t.clone(),
                Block::Tool(t) => format!("[{} {} {}]", t.name, t.brief, t.status),
                Block::Fold(title, t) => format!("<{title} {t}>"),
                _ => "?".into(),
            };
            a.talk().iter().map(|(m, _)| format!("{}: {}", m.id, m.blocks.iter().map(words).collect::<Vec<_>>().join(" | "))).collect::<Vec<_>>()
        };
        let sent = "[转达 发给 #17f2 了 用了工具]";
        let said = "好😀，我去说。\n\n说了，等它。";
        let reply = || entry("a", "assistant", said, json!({ "details": "清单" }));
        let first = "好😀，我去说。".encode_utf16().count();
        assert_eq!(first, 8);
        let want = format!("a: 好😀，我去说。 | {sent} | 说了，等它。 | [转达 发给 #17f2 了 失败] | <给看的内容 清单>");
        assert_eq!(look(vec![tool("t1", "a", first), tool("t3", "a", 999), reply()]), [want.as_str()]);
        assert_eq!(look(vec![reply(), tool("t1", "a", first), tool("t3", "a", 999)]), [want.as_str()]);
        // 没说话先用的在最前面；还没出字、不给看的那条：工具自己一行
        assert_eq!(look(vec![tool("t1", "a", 0), reply()])[0], format!("a: {sent} | {said} | <给看的内容 清单>"));
        // 用它的那条还在更早那批里：先不画
        assert_eq!(look(vec![tool("t0", "更早的", 3), reply()]).len(), 1);
        assert_eq!(look(vec![reply(), tool("t0", "更早的", 3)]).len(), 2);
        let quiet = entry("a", "assistant", "", json!({ "silent": true }));
        assert_eq!(look(vec![tool("t1", "a", 0), tool("t2", "a", 0), quiet]), [format!("t1: {sent} | {sent}")]);

        let sent = entry("f", "assistant", "给你", json!({ "attachments": [{ "path": "/w/图.png", "name": "图.png" }] })).msg(&[]).unwrap();
        let open = std::collections::HashSet::new();
        let view = brain::view(&sent, &[], false, &brain::How { open: &open, full: false, asks: Vec::new() });
        assert!(matches!(view.lines.last(), Some(crate::doc::Line::File(path)) if path == "/w/图.png"));
    }

    /// 声纹没认出来的那句能点「是我说的」；点过了的、别的说明没有按钮
    #[test]
    fn a_voice_it_did_not_know() {
        let of = |data: Value| Entry::new(&json!({ "id": "n1", "kind": "notice", "text": "旁边的人说：跑一遍", "data": data })).msg(&[]).unwrap().blocks;
        let kinds = |data: Value| of(data).iter().map(|b| match b { Block::Press(label, key) => format!("{label} {key}"), Block::Middle(t, _) => t.clone(), _ => "?".into() }).collect::<Vec<_>>();
        assert_eq!(kinds(json!({ "voiceprintVector": [0.1, 0.2], "heard": "跑一遍" })), ["旁边的人说：跑一遍", "是我说的 mine:n1"]);
        assert_eq!(kinds(json!({ "voiceConfirmed": true })), ["旁边的人说：跑一遍", "记住了：14 天内都认得这个声音"]);
        assert_eq!(kinds(json!({ "voiceprintVector": [] })).len() + kinds(json!({})).len(), 2);
    }

    /// 收到一句就断开（cut 在的时候）；old：不认编号的旧网关
    #[cfg(unix)]
    pub const CUTS: &str = r#"
import json, os, sys
root = sys.argv[1]
have = lambda name: os.path.exists(root + "/" + name)
for line in sys.stdin:
    m = json.loads(line); p = m["params"]
    if m["method"] in ("assistant.say", "assistant.answerQuestion", "assistant.resolveApproval"):
        nod = {True: "批准", False: "拒绝"}.get(p.get("approved"))
        with open(root + "/log", "a") as f:
            f.write(json.dumps([p.get("once"), p.get("text") or nod or p["answer"]["answers"][0]], ensure_ascii=False) + "\n")
        if "id" in p or nod and not have("deaf"): open(root + ("/nodded" if nod else "/answered"), "w").close()
        if have("cut"): sys.exit()
        if have("mute"): continue
    card = {"id": "Q", "state": "answered" if have("answered") else "pending"}
    nod = {"id": "2", "at": "2026-12-22T09:00:00Z", "kind": "receipt", "text": "等确认", "data": {"approvalEventID": "E", **({"approval": {"state": "approved"}} if have("nodded") else {})}}
    result = {"once": not have("old"), "state": {"enabled": True}, "entries": [nod] * have("ask") + [{"id": "1", "at": "2026-12-22T10:00:00Z", "kind": "receipt", "text": "问", "data": {"question": card}}]}
    if "id" in m: print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": result}), flush=True)
"#;

    /// 刚连上没一会儿网就断了：过几秒再连；它自己退的不追；连稳过的本来就马上再接
    #[test]
    #[cfg(unix)]
    fn comes_back_after_a_brief_line() {
        let after = |why: &str, lived: u64| {
            let mut a = Aide::default();
            let hello = r#"{"jsonrpc":"2.0","id":1,"result":{"state":{}}}"#;
            let sub = r#"{"jsonrpc":"2.0","id":2,"result":{"entries":[],"state":{}}}"#;
            a.attach(Conn::spawn("sh", &["-c".into(), format!("read a; echo '{hello}'; read a; echo '{sub}'; sleep 0.3; echo '{why}' >&2; exit 255")], &[], "测试".into(), || {}));
            until(&mut a, "连上", |a| a.connected());
            a.since = Instant::now().checked_sub(std::time::Duration::from_secs(lived));
            until(&mut a, "断开", |a| a.conn.is_none());
            a.again.map(|at| at.saturating_duration_since(Instant::now()).as_secs())
        };
        let dead = "Timeout, server 10.0.0.1 not responding.";
        assert!(after(dead, 20).is_some_and(|s| s <= 5));
        assert_eq!((after(dead, 90), after("panicked", 20)), (None, None));
    }

    /// 断着时点了要它做的：说一声，不悄悄丢；不再连的说为什么
    #[test]
    fn says_what_cannot_be_done_now() {
        use crate::brain::{COMING, LATER};
        let mut a = Aide::default();
        let press = |a: &mut Aide| (a.order("改设置", "x", json!({})), a.note.take());
        assert_eq!(press(&mut a), (false, Some(COMING.into())));
        assert_eq!(a.awaits("空的"), "正在连…");
        // 它自己退了，没在连：点一下就去连
        (a.met, a.status) = (true, "后台程序断开了".into());
        assert_eq!((a.awaits("空的").as_str(), a.refused()), ("断着，连上了接着看", true));
        assert_eq!((press(&mut a), a.again.is_some()), ((false, Some(COMING.into())), true));
        // 只闪一下：写的不变，点了照样说
        a.cut = Some(Instant::now());
        assert_eq!((a.awaits("空的").as_str(), press(&mut a)), ("空的", (false, Some(COMING.into()))));
        a.tell_agent("k1", "快点");
        assert_eq!(a.crew.told, Some(Err(("快点".into(), LATER.into()))));
        // 设置里它管的几页：问到过的断着照画，标题那行写一声；刚接上还没问到的、只闪一下的不写
        assert!(!a.known() || a.linked());
        a.cut = None;
        assert_eq!((a.known(), a.strayed()), (false, None));
        a.state = json!({ "config": { "enabled": true } });
        assert_eq!((a.known(), a.strayed()), (true, Some("后台程序断开了，点这里再连")));
        a.conn = Conn::spawn("sleep", &["9".into()], &[], "测试".into(), || {}).ok();
        assert_eq!(a.strayed(), Some("后台程序断开了，正在重连"));
        let quiets: [fn(&mut Aide); 5] = [|a| a.cut = Some(Instant::now()), |a| a.moving = true, |a| a.installing = Some(channel().1), |a| a.status.clear(), |a| (a.conn, a.missing) = (None, true)];
        for quiet in quiets {
            quiet(&mut a);
            assert_eq!(a.strayed(), None);
            (a.cut, a.moving, a.installing, a.status) = (None, false, None, "后台程序断开了".into());
        }
        assert!(!a.known(), "那台的卸了：照没装的说");
        // 再连的那一下也不清掉
        a.startup = Some(true);
        a.attach(Err(std::io::Error::other("起不来")));
        assert_eq!((a.known(), a.startup), (true, Some(true)));
        // 连不成的、那台没有的：说为什么，不去连
        for (met, missing) in [(false, false), (true, true)] {
            (a.met, a.missing, a.cut, a.again, a.status) = (met, missing, None, None, "那台的 edith 太旧".into());
            let why = a.status.clone();
            assert_eq!((a.awaits("空的"), press(&mut a), a.again), (why.clone(), (false, Some(why)), None));
        }
    }

    /// 断线时没应的几句：连上了照先后再交，编号不变；答过的卡片不再答；说不准的还给输入框
    #[test]
    #[cfg(unix)]
    fn words_to_the_assistant_survive_a_break() {
        let root = std::env::temp_dir().join(format!("edith-aide-cut-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let on = |name: &str| std::fs::write(root.join(name), "").unwrap();
        let off = |name: &str| std::fs::remove_file(root.join(name)).unwrap();
        let args = ["-u", "-c", CUTS, &root.to_string_lossy()].map(str::to_string);
        let log = || -> Vec<(Option<String>, String)> {
            let all = std::fs::read_to_string(root.join("log")).unwrap_or_default();
            let _ = std::fs::remove_file(root.join("log"));
            all.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
        };
        let mut a = Aide::default();
        let join = |a: &mut Aide| {
            a.attach(Conn::spawn("python3", &args, &[], "测试".into(), || {}));
            until(a, "连上", |a| a.connected() || a.conn.is_none());
        };
        let say = |a: &mut Aide, text: &str| a.put(text.into(), Vec::new());
        join(&mut a);
        assert!(a.unsent() == Err(None) && !Aide::default().linked());

        on("cut");
        say(&mut a, "头一句");
        say(&mut a, "第二句");
        assert!(matches!(a.unsent(), Err(Some(_))), "刚交出去的先不说");
        until(&mut a, "断开", |a| a.conn.is_none());
        assert_eq!((a.unsent(), a.usable(), a.again.is_some()), (Ok("头一句  第二句".into()), true, true));
        // 头几秒照连着的画；头一下没连成、隔久了就写出来
        assert!(a.linked() && !a.connected());
        a.cut = Instant::now().checked_sub(crate::install::BLINK);
        assert!(!a.linked());
        a.cut = Some(Instant::now());
        a.attach(Conn::spawn("sh", &["-c".into(), "exit 1".into()], &[], "测试".into(), || {}));
        until(&mut a, "没连成", |a| a.conn.is_none());
        assert!(!a.linked());
        off("cut");
        join(&mut a);
        until(&mut a, "都交了", |a| a.words.is_empty());
        let got = log();
        assert_eq!(got.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["头一句", "头一句", "第二句"]);
        assert!(got[0].0.is_some() && got[0].0 == got[1].0 && got[1].0 != got[2].0 && a.returned.is_none());

        // 断着的时候点的，改了主意按后来的；点的没有字还给输入框
        let pick = |a: &mut Aide, one: &str| a.answer(json!({ "id": "Q", "answer": { "answers": [one] } }), String::new());
        a.conn = None;
        pick(&mut a, "甲");
        pick(&mut a, "乙");
        assert_eq!((a.unsent(), a.waiting().is_some()), (Ok("乙".into()), false));
        a.recall();
        assert!(a.unsent() == Err(None) && a.returned.is_none() && a.waiting().is_some());
        // 答案那头收下了才断的
        pick(&mut a, "丙");
        on("cut");
        join(&mut a);
        until(&mut a, "断开", |a| a.conn.is_none());
        off("cut");
        join(&mut a);
        assert!(a.words.is_empty() && a.returned.is_none());
        assert_eq!(log().len(), 1);

        // 批准也一样：没到的再交，在别处批过了的说一声
        let nod = |a: &mut Aide, yes: bool| a.answer(json!({ "eventID": "E", "approved": yes, "entryID": "2" }), String::new());
        let card = |a: &Aide| a.waiting().map(|e| (e.id.clone(), a.relaying(e)));
        on("ask");
        join(&mut a);
        assert_eq!(card(&a), Some(("2".into(), false)));
        on("deaf");
        on("cut");
        nod(&mut a, true);
        assert_eq!(card(&a), Some(("2".into(), true)));
        until(&mut a, "断开", |a| a.conn.is_none());
        assert_eq!((a.unsent(), card(&a)), (Ok("批准".into()), None));
        off("cut");
        join(&mut a);
        until(&mut a, "交了", |a| a.words.is_empty());
        assert_eq!((log().iter().map(|l| l.1.clone()).collect::<Vec<_>>().join(" "), card(&a)), ("批准 批准".into(), Some(("2".into(), true))));
        off("deaf");
        a.conn = None;
        nod(&mut a, true);
        a.entries.push(Entry::new(&json!({ "id": "3", "kind": "receipt", "data": { "approvalEventID": "F" } })));
        a.showing = "3".into();
        a.recall();
        assert_eq!(card(&a).map(|c| c.0), Some("2".into()), "摆回来的是撤回的那张");
        a.entries.pop();
        nod(&mut a, false);
        assert_eq!(a.unsent(), Ok("拒绝".into()));
        on("nodded");
        join(&mut a);
        until(&mut a, "不用交了", |a| a.words.is_empty());
        assert!(card(&a).is_none() && a.note.take().is_some() && log().is_empty());

        // 每回都断在它上面的，三回就不交了；旧的网关一回就还
        let mut cut = |old: bool| {
            on("cut");
            for _ in 0..5 {
                join(&mut a);
                if a.words.is_empty() && a.returned.is_none() {
                    say(&mut a, "弄断它的");
                }
                until(&mut a, "断开或者还了", |a| a.conn.is_none() || a.words.is_empty());
                if a.returned.is_some() {
                    break;
                }
                if old {
                    on("old");
                }
            }
            assert_eq!((a.returned.take().map(|r| r.0), a.note.take().is_some()), (Some("弄断它的".into()), true));
            log().len()
        };
        assert_eq!((cut(false), cut(true)), (3, 1));

        // 要走了：刚交出去的多半到了，不留第二份
        off("cut");
        join(&mut a);
        say(&mut a, "到了的");
        say(&mut a, "没交的");
        a.draft = "写一半".into();
        assert_eq!(a.leave().0, "没交的\n写一半");
        a.conn = None;

        // 走开时后面拿着的几句，回来了接过来：先说的在前，正等着回话的那句不动
        let texts = |a: &Aide| a.words.iter().map(|w| (w.text.clone(), w.out)).collect::<Vec<_>>();
        assert!(a.carry().is_none(), "没有要交的不用留");
        say(&mut a, "先说的");
        say(&mut a, "再说的");
        a.draft = "又写一半".into();
        let old = a.carry().unwrap();
        assert!(a.unsent() == Err(None) && a.draft == "又写一半" && !old.idle());
        say(&mut a, "回来说的");
        a.take_up(old);
        assert_eq!(texts(&a), [("先说的", false), ("再说的", false), ("回来说的", false)].map(|(t, out)| (t.to_string(), out)));
        let old = a.carry().unwrap();
        join(&mut a);
        log();
        say(&mut a, "已经交着的");
        say(&mut a, "排着的");
        a.take_up(old);
        assert_eq!(texts(&a), [("已经交着的", true), ("先说的", false), ("再说的", false), ("回来说的", false), ("排着的", false)].map(|(t, out)| (t.to_string(), out)));
        until(&mut a, "都交了", |a| a.words.is_empty());
        assert_eq!(log().iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["已经交着的", "先说的", "再说的", "回来说的", "排着的"]);
        // 交出去了、没等到回话就回来：连着的马上再交一遍，编号不变；还没连上的看得到等着的那句
        on("mute");
        off("old");
        join(&mut a);
        say(&mut a, "没回音的");
        let old = a.carry().unwrap();
        let t = Instant::now();
        while !std::fs::read_to_string(root.join("log")).is_ok_and(|l| l.contains("没回音的")) {
            assert!(t.elapsed().as_secs() < 15);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        off("mute");
        join(&mut a);
        a.state["now"] = json!(1);
        a.take_up(old);
        assert_eq!(a.state["now"], 1, "连着的照它自己的");
        until(&mut a, "又交了", |a| a.words.is_empty());
        let got = log();
        assert!(got.len() == 2 && got[0] == got[1], "{got:?}");
        a.conn = None;
        say(&mut a, "又断了说的");
        let (old, mut a) = (a.carry().unwrap(), Aide::default());
        a.take_up(old);
        assert!(a.usable() && a.enabled() && !a.entries.is_empty() && a.unsent() == Ok("又断了说的".into()));
        let _ = std::fs::remove_dir_all(&root); // 那头可能还在记最后一句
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
        assert!(a.enabled() && a.board.working() == (1, 0) && !a.older);
        // 不用说的那条不画；回执收成一行
        let shown: Vec<Msg> = a.entries.iter().filter_map(|e| e.msg(&[])).collect();
        assert_eq!(shown.iter().map(|m| (m.id.as_str(), m.user)).collect::<Vec<_>>(), [("1", true), ("2", false), ("4", false)]);
        assert!(matches!(&shown[2].blocks[0], Block::Tool(t) if t.brief.starts_with("等确认｜甲 · ") && t.result == "删掉 a.txt"));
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
        a.put("坏的".into(), Vec::new());
        until(&mut a, "没发成", |a| a.returned.as_ref().is_some_and(|r| r.0 == "坏的") && a.note.as_deref() == Some("没发出去：没有模型"));

        // 定时任务：列、暂停、建一个（记进了哪段会话）、删
        let paused = |a: &Aide| a.loops.as_ref().and_then(|l| l.first()).map(|t| t["paused"] == true);
        a.ask("loops.list", json!({}), Ask::Loops);
        until(&mut a, "列出来", |a| paused(a) == Some(false));
        // 开机后自己起来：没开的在对话里当场能开，开成了说一声
        assert_eq!((a.startup, a.note.take().is_some()), (Some(false), true));
        a.ask("loops.setStartup", json!({ "on": true }), Ask::Boot);
        until(&mut a, "开上", |a| a.startup == Some(true));
        assert!(a.note.take().is_some_and(|n| n.contains("重启")));
        a.ask("loops.setPaused", json!({ "id": "L1", "paused": true }), Ask::Loops);
        until(&mut a, "暂停", |a| paused(a) == Some(true));
        a.ask("runner.submit", json!({ "conversationID": "C", "text": "/loop 1h 看邮件" }), Ask::Loop("C".into()));
        until(&mut a, "记进会话", |a| a.noted.as_deref() == Some("C") && a.loops.as_ref().is_some_and(|l| l.len() == 1));
        a.ask("loops.remove", json!({ "id": "L1" }), Ask::Loops);
        until(&mut a, "删掉", |a| a.loops.as_ref().is_some_and(Vec::is_empty));

        // 说话：假麦克风一直有声音，听到「你好」，念半秒；念的时候也听着
        unsafe {
            std::env::set_var("EDITH_MIC", "while head -c 640 /dev/zero; do sleep 0.02; done");
            std::env::set_var("EDITH_SPEAKER", format!("cat > '{}'", said.display()));
        }
        a.call(true, || {});
        until(&mut a, "听到", |a| a.voice["caption"] == "你好");
        let lines = || std::fs::read_to_string(&log).unwrap().lines().map(|l| l.chars().take(60).collect::<String>()).collect::<Vec<_>>();
        until(&mut a, "念完", |_| lines().iter().any(|l| l.contains(r#""playing": false"#)));
        a.hang_up();
        assert!(!a.on_call() && !a.talking());
        until(&mut a, "挂断", |_| lines().iter().any(|l| l.starts_with("voice.stop")));
        // 挂断以后才回的「接通了」不算
        a.voice = json!({ "active": true });
        assert!(!a.talking());
        let all = lines();
        let at = |what: &str| all.iter().position(|l| l.contains(what)).unwrap();
        let during = &all[at(r#""playing": true"#)..at(r#""playing": false"#)];
        assert!(during.iter().any(|l| l.starts_with("voice.feed")), "{during:?}");
        let pcm = std::fs::read(&said).unwrap();
        assert_eq!(pcm.chunks_exact(2).filter(|b| b == b"\x10\x20").count(), 12000, "该放的都放了");

        // 通着话、刚说了一句就走开：那句接着等回话，电话挂了
        a.call(true, || {});
        until(&mut a, "又接通", |a| a.talking());
        a.put("走开前说的".into(), Vec::new());
        let mut old = a.carry().unwrap();
        assert!(!a.on_call() && a.conn.is_none() && old.unsent().is_err(), "线还通着，刚交出去的不说没交到");
        until(&mut old, "交了、挂了", |a| a.words.is_empty() && lines().iter().filter(|l| l.starts_with("voice.stop")).count() == 2);
        a.conn = old.conn.take();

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
