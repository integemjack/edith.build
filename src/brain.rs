//! 客户端手里的大脑：连接、会话列表、打开着的会话、正在干的几轮、等批准的事。不管界面，界面看 `changed` 重画对话。
//! 打开会话 = 存档的历史（sessions.get）+ 正在干的这一轮（事件一点点拼出来；一轮做完才存档）。
//! 只点名会话，不动焦点（sessions.focus）：焦点是终端和别的界面的。

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::chat::MsgView;
use crate::doc::{Line, Row, State, Tone};
use crate::film;
use crate::fleet::{Lists, There};
use crate::icon::Icon;
use crate::look;
use crate::places::leaf;
use crate::proto::{self, Conn, Incoming};
use crate::shapes::{self, Shape};
use crate::timeline::{self, Rec, Track};
use crate::usage::Rest;

/// 大脑说没有这段会话
const NO_SESSION: i64 = -32002;

/// 对话要怎么重画
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub enum Changed {
    #[default]
    No,
    /// 只有正在干的这一轮变了
    Live,
    /// 前面补上了一批
    Older,
    /// 换了内容：全部对一遍
    All,
    /// 换了会话：清掉重来
    Reset,
}

/// 记在硬盘上的（fleet.rs `remember`）不带「在忙」这些
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub updated: i64,
    /// 从哪段会话里开出来的；什么时候开的（毫秒）
    pub parent: Option<String>,
    pub born: i64,
    /// 工作目录
    pub cwd: String,
    #[serde(skip)]
    pub working: bool,
    /// 派出去的还没交回
    #[serde(skip)]
    pub team: bool,
    pub pinned: bool,
    /// 别的目录的停在那儿等你：回答（真）、确认（假）。那边的大脑没开着，状态板不知道
    #[serde(skip)]
    pub asks: Option<bool>,
    /// 别的目录的停在那儿等额度恢复
    #[serde(skip)]
    pub rests: bool,
    /// 收下了还没轮到的，先轮到的在前
    #[serde(skip)]
    pub waiting: Vec<Waiting>,
}

/// 没轮到的一句
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    /// 撤回时认的；空的是刚交过去、还没从列表里拿到
    pub item: String,
    pub text: String,
    /// 做完手头这一步就给它看；不是的排在这一轮后面
    pub adding: bool,
}

pub enum Block {
    Text(String),
    Think(String),
    Tool(Box<Tool>),
    Note(String),
    /// 收着的一段 Markdown：标题、内容
    Fold(String, String),
    /// 居中的一行；true 是两边带线的（哪一天）
    Middle(String, bool),
    /// 居中的一个按钮：写什么、点了是哪件事
    Press(String, String),
}

/// 一次工具调用
#[derive(Clone, Default)]
pub struct Tool {
    pub id: String,
    /// 手里这段会话里同号的第几个（tell_apart 排的，还没排的是 0）
    pub twin: u32,
    pub name: String,
    pub brief: String,
    pub status: &'static str,
    /// 改文件加了几行、删了几行
    pub lines: Option<(u64, u64)>,
    pub arguments: Value,
    pub result: String,
    /// 读到的、写出来的图片、声音、视频（那台机器上的路径）
    pub media: Vec<String>,
    /// 前面放哪个图标（没说照名字认）
    pub icon: Option<Icon>,
}

impl Tool {
    /// 点开、收起认它。编号是模型服务给的，有的每回都从头编，光看编号会把前后几步认成一步
    pub fn key(&self) -> String {
        if self.twin > 1 { format!("{}~{}", self.id, self.twin) } else { self.id.clone() }
    }
}

pub struct Msg {
    pub id: String,
    pub user: bool,
    pub blocks: Vec<Block>,
    /// 什么时候说的（一轮的第一句才有，Unix 毫秒）、这一轮的每一步（存档里记着的才有）
    pub at: i64,
    pub steps: Vec<Value>,
    /// 用户的话：是存档历史的第几条（改了重发从那里分开；正在干的这一轮还没有）、带的附件（在大脑那台上的路径）
    pub index: Option<usize>,
    pub files: Vec<String>,
    /// 写在气泡上面：不是用户打的是谁说的（「会话「甲」（1a2b3c4d）」「助手」）、「工作中补充」
    pub from: Option<String>,
    /// 这一轮用了多少、多快（一轮最后那条回答才有）
    pub spent: Option<String>,
}

impl Msg {
    pub fn new(id: String, user: bool, blocks: Vec<Block>) -> Msg {
        Msg { id, user, blocks, at: 0, steps: Vec::new(), index: None, files: Vec::new(), from: None, spent: None }
    }

    /// 用户说的一句：附件从话里拆出来
    fn said(id: String, text: &str) -> Msg {
        let (text, files) = split_files(text);
        Msg { files, ..Msg::new(id, true, vec![Block::Text(text.to_string())]) }
    }

    /// 一轮是这句话起的：干活时补充的不算
    pub fn starts(&self) -> bool {
        self.user && self.from.as_deref() != Some(ADDED)
    }

    pub fn text(&self) -> &str {
        self.blocks.iter().find_map(|b| if let Block::Text(t) = b { Some(t.as_str()) } else { None }).unwrap_or("")
    }
}

/// 思考档位叫什么；一共就两档的是开关
pub fn level_name(level: &str, of: usize) -> &'static str {
    match level {
        "off" => "关",
        "low" => "低",
        "medium" if of == 2 => "开",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "很高",
        _ => "最高",
    }
}

/// 打「/」能用的一条命令、技能（commands.list）
pub struct Command {
    pub name: String,
    pub about: String,
    /// 参数写什么
    pub hint: String,
    /// 从哪来的：项目、Claude Code、插件……；技能就写技能
    pub from: String,
}

impl Command {
    pub fn of(v: &Value) -> Command {
        let s = |key: &str| v[key].as_str().unwrap_or("").to_string();
        Command { name: s("name"), about: s("description"), hint: s("hint"), from: if v["kind"] == "skill" { "技能".into() } else { s("source") } }
    }
}

/// 一个 .md 一个、能在设置里写的
#[derive(Clone, Copy, PartialEq, Hash)]
pub enum Made {
    Agent,
    Command,
    Skill,
}

fn kind(made: Made) -> &'static str {
    match made {
        Made::Agent => "agent",
        Made::Command => "command",
        Made::Skill => "skill",
    }
}

/// 现成的子智能体、命令（defs.list）
#[derive(Clone)]
pub struct Def {
    pub agent: bool,
    pub name: String,
    pub about: String,
    pub source: String,
    pub file: String,
    /// 插件带的，改不了
    pub fixed: bool,
}

/// 工具页的（tools.list）：MCP 服务、技能、别的工具
#[derive(Clone)]
pub struct Server {
    pub name: String,
    /// 启动它的命令 / 网址
    pub what: String,
    /// 写在项目里的
    pub project: bool,
    /// 哪个插件带来的
    pub plugin: String,
    pub off: bool,
    /// 连过的才知道有几个工具
    pub tools: Option<usize>,
    /// 写着的那段 JSON（旧的 edith 改不了，是空的）
    pub config: String,
    /// 用它的工具不再一次次问
    pub trusted: bool,
}

#[derive(Clone)]
pub struct Skill {
    pub name: String,
    pub about: String,
    pub source: String,
    pub file: String,
}

#[derive(Clone)]
pub struct ToolItem {
    pub name: String,
    /// 说明：一行的、整段的
    pub about: String,
    pub whole: std::rc::Rc<str>,
    pub off: bool,
    /// 哪个 MCP 服务带来的（自带的是空的）、标着只读
    pub server: String,
    pub reads: bool,
}

/// 记忆页的一条（memory.list）
#[derive(Clone)]
pub struct Memo {
    pub id: String,
    pub text: String,
    /// 哪一类、哪天、哪个项目的、用得怎么样
    pub note: String,
    pub pinned: bool,
}

/// 记忆分的几类（同大脑、Friday 的叫法）
fn memo_kind(kind: &str) -> &'static str {
    match kind {
        "fact" => "事实",
        "decision" => "决定",
        "correction" => "纠正",
        "experience" => "经验",
        "habit" => "习惯",
        "routine" => "惯例",
        _ => "偏好",
    }
}

/// 能选的一个模型（models.list）
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Model {
    /// 细项现在是什么（旧的 edith 没有，是 null）、能不能看图
    pub tune: Value,
    /// 套餐、Claude Code 新出的，还没打开菜单看过
    pub fresh: bool,
    /// Claude Code 的：一句说明、是不是其他版本（菜单里收进「更多版本」）、更新它以后还能选的（记在头一个上）
    pub about: String,
    pub older: bool,
    pub later: Vec<String>,
    pub vision: bool,
    pub id: String,
    pub title: String,
    pub levels: Vec<String>,
    /// 设置页用的：服务商那边的名字、接口地址、有没有密钥、是不是这里改不了的（环境变量定的、能力提供的）
    pub name: String,
    pub url: String,
    pub key: bool,
    /// 密钥叫什么（问额度用）
    pub secret: String,
    pub fixed: bool,
    /// 额度用完时可不可以自动换到它
    pub auto: bool,
    /// 它额度用完了：这会儿是谁顶着、到什么时候（秒）
    pub standin: Option<(String, i64)>,
}

/// 整家关掉的服务
#[derive(Clone)]
pub struct Off {
    pub url: String,
    /// 密钥叫什么、有没有
    pub secret: String,
    pub key: bool,
    pub models: Vec<String>,
    /// 排在第几家
    pub at: usize,
}

#[derive(Clone)]
pub struct Space {
    pub path: String,
    /// 那个盘还剩多少
    pub free: Option<u64>,
    /// 哪一样、占多少、能清掉多少
    pub items: Vec<(String, u64, u64)>,
}

impl Space {
    pub fn total(&self) -> u64 {
        self.items.iter().map(|item| item.1).sum()
    }
}

/// 这段会话改过的一个文件（changes.list）
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub path: String,
    /// A 新建、M 改了、D 删了
    pub status: String,
    /// 知道原来是什么样：不知道的看不了差异、也撤不回
    pub known: bool,
    pub added: u64,
    pub removed: u64,
}

/// 这段会话上选的；没选过的是空的
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Prefs {
    pub mode: String,
    pub thinking: String,
    pub engine: String,
    pub team: String,
    /// 工作目录以外另外加的（全路径）；那边的 edith 还不会的是 None
    pub dirs: Option<Vec<String>>,
    /// 点过「这个会话里都行」、不再问的：大脑给的原样，`text` 是给人看的一句
    pub allowed: Vec<Value>,
}

impl Prefs {
    fn read(r: &Value) -> Prefs {
        let text = |key: &str| r[key].as_str().unwrap_or("").to_string();
        let dirs = r["dirs"].as_array().map(|all| all.iter().filter_map(|d| d.as_str().map(str::to_string)).collect());
        Prefs { mode: text("mode"), thinking: text("thinking"), engine: text("engine"), team: text("team"), dirs, allowed: r["allowed"].as_array().cloned().unwrap_or_default() }
    }

    /// 改一样
    fn put(&mut self, one: &Chosen) {
        let new = Prefs::read(&json!({ one.key: one.value }));
        match one.key {
            "mode" => self.mode = new.mode,
            "thinking" => self.thinking = new.thinking,
            "engine" => self.engine = new.engine,
            "team" => self.team = new.team,
            "dirs" => self.dirs = new.dirs,
            _ => self.allowed = new.allowed,
        }
    }

    /// 那份里选了的盖上来
    fn over(&mut self, new: &Prefs) {
        for (old, new) in [(&mut self.mode, &new.mode), (&mut self.thinking, &new.thinking), (&mut self.engine, &new.engine), (&mut self.team, &new.team)] {
            if !new.is_empty() {
                old.clone_from(new);
            }
        }
    }
}

/// 改了哪段会话的哪一样、改成什么
struct Chosen {
    id: String,
    key: &'static str,
    value: Value,
}

/// 选了哪一样
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Pref {
    Mode,
    Thinking,
    Engine,
    Team,
    /// 在哪台机器（machines.rs）、哪个目录
    Machine,
    Dir,
    /// 说过话的会话的目录：打开、复制、另外加一个（here.rs）
    Here,
    /// 只看不选：上下文用了多少
    Context,
    /// 输入框里的加号：附件、权限、模式
    Plus,
    /// 设置里挑一个的（不是这段会话的）：哪一项
    For(Job),
}

/// 设置里哪一项从菜单里挑
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Job {
    /// 助手的：存成什么
    Aide(&'static str),
    /// 一轮结束整理记忆用的
    Organize,
    Improve,
    /// 派出去的子智能体用的
    Staff,
    /// 看图、画图、语音那几样里的第几样
    Tool(usize),
    /// 下载模型那页：怎么排（true）、只看哪类
    Hunt(bool),
    /// 点开着的那项本地能力装哪一种
    Platform,
    /// 卡片上要另开的那段用的（next.rs）
    Fresh,
}

impl Pref {
    /// 助手替你开的会话用哪个模型
    pub const OPENED: Pref = Pref::For(Job::Aide("sessionEngineID"));
}

impl Pref {
    fn key(self) -> &'static str {
        match self {
            Pref::Mode => "mode",
            Pref::Thinking => "thinking",
            Pref::Engine => "engine",
            Pref::Team => "team",
            _ => "",
        }
    }
}

/// 改一条重发分出去的几支：历史第 at 条那里分开，正在用的是第 index 个
#[derive(Clone, Debug, PartialEq)]
pub struct Fork {
    pub at: usize,
    pub index: usize,
    choices: Vec<Option<String>>,
}

impl Fork {
    pub fn count(&self) -> usize {
        self.choices.len()
    }
}

/// 要随下一句发的附件；和草稿一起记着，没传完的下次接着传
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    /// 在大脑那台上的路径；没有就是还没传完
    pub path: Option<String>,
    /// 传的是这台上的哪个文件：多大、什么时候改的、传了多少
    #[serde(serialize_with = "plain")]
    pub from: PathBuf,
    pub size: u64,
    pub stamp: u64,
    pub sent: u64,
    /// 粘贴来的，那个文件是我们自己存的：用不着了就删
    pub pasted: bool,
}

/// 名字不是 UTF-8 的也记得下
fn plain<S: serde::Serializer>(path: &Path, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(&path.to_string_lossy())
}

/// 走开了的新对话：它的第一句等附件传完了再发，还是开在那里
#[derive(Clone)]
pub struct Blank {
    pub id: String,
    parent: Option<String>,
}

/// 还回来的一句：话、附件
pub type Back = (String, Vec<String>);

/// 传文件一块多大：和对话走同一条线，一块在路上时别的都排在它后面。照上一块花的时间定，一块来回大约半秒多；快的线路很快就到 1 MB（那头最多收这么大）
pub struct Pace(usize);

impl Default for Pace {
    fn default() -> Pace {
        Pace(64 << 10)
    }
}

impl Pace {
    pub fn took(&mut self, bytes: usize, t: Duration) {
        let fit = (bytes as f64 * 0.7 / t.as_secs_f64().max(0.001)) as usize;
        // 末尾那块小，看不出还能多快
        if bytes >= self.0 || fit < self.0 {
            self.0 = fit.clamp(self.0 / 4, self.0 * 4).clamp(32 << 10, 1 << 20);
        }
    }
}

/// 只读头尾两截的，reading 里名字前面加上它
const ENDS: &str = "\0头尾";

/// 传了一半的那份，那边已经清掉了：它回的话里有这句
pub const AFRESH: &str = "从头传";

impl Attachment {
    /// 已经在大脑那台上的
    pub fn there(path: String) -> Attachment {
        Attachment { id: proto::new_id(), name: leaf(&path).into(), path: Some(path), ..Attachment::default() }
    }

    /// 传了几成
    pub fn progress(&self) -> f32 {
        if self.path.is_some() { 1.0 } else { self.sent as f32 / self.size.max(1) as f32 }
    }

    /// 要（接着）传了：断着、关着的时候文件变了的从头传
    pub fn resume(&mut self) {
        let Ok(now) = std::fs::metadata(&self.from) else { return };
        let stamp = now.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |at| at.as_millis() as u64);
        if (now.len(), stamp) != (self.size, self.stamp) {
            (self.size, self.stamp, self.sent) = (now.len(), stamp, 0);
        }
    }

    /// 下一块（最多 most 字节）
    fn chunk(&self, most: usize) -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(&self.from)?;
        file.seek(SeekFrom::Start(self.sent))?;
        let mut out = Vec::new();
        file.take(most as u64).read_to_end(&mut out)?;
        Ok(out)
    }

    /// 下一块怎么说（files.put）、多大
    pub fn next(&self, pace: &Pace) -> std::io::Result<(Value, u64)> {
        let chunk = self.chunk(pace.0)?;
        Ok((json!({ "id": self.id, "name": self.name, "offset": self.sent, "data": BASE64_STANDARD.encode(&chunk) }), chunk.len() as u64))
    }

    /// 那边收下了这么多；传完了就知道放在哪
    pub fn took(&mut self, len: u64, r: &Value) {
        self.sent += len;
        if self.sent >= self.size || len == 0 {
            self.path = Some(r["path"].as_str().unwrap_or("").to_string());
            self.tidy();
        }
    }

    /// 传完了、不要了
    pub fn tidy(&self) {
        if self.pasted && std::fs::remove_file(&self.from).is_ok() {
            let _ = self.from.parent().map(std::fs::remove_dir);
        }
    }
}

const FILES: &str = "\n\n（附件，在这台机器上：";
/// 「/loop …」和它的回复记在一条里，中间是这句（edith-friday 写的）
const LOOP_REPLY: &str = "\n\n［/loop 的回复］\n";

/// 话尾巴上的附件清单（同 Friday 的写法）：（话、路径）
pub fn split_files(text: &str) -> (&str, Vec<String>) {
    match text.rsplit_once(FILES).and_then(|(said, list)| Some((said, list.strip_suffix('）')?))) {
        Some((said, list)) => (said, list.split('、').map(str::to_string).collect()),
        None => (text, Vec::new()),
    }
}

pub fn with_files(text: &str, files: &[String]) -> String {
    if files.is_empty() { text.to_string() } else { format!("{text}{FILES}{}）", files.join("、")) }
}

/// 模型能看的图（大脑发之前会转成都认的格式）
pub fn is_image(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    ["png", "jpg", "jpeg", "gif", "webp", "bmp"].contains(&ext.as_str()) || crate::pictures::foreign_name(path)
}

/// 上下文用了多少（token；最近一次请求报的）
#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    pub parts: Vec<(&'static str, u64)>,
    pub limit: u64,
    /// 上限是猜的（服务没报）
    pub guessed: bool,
    /// 到这么多就把前面的压短
    pub compact: Option<u64>,
}

impl Usage {
    fn new(stats: &Value) -> Option<Usage> {
        let names = [("system", "系统提示"), ("tools", "工具说明"), ("user", "你说的"), ("replies", "回答"), ("toolUse", "工具的结果")];
        let parts = names.map(|(key, name)| (name, stats["contextParts"][key].as_u64().unwrap_or(0))).to_vec();
        let limit = stats["contextLimit"]["tokens"].as_u64().filter(|n| *n > 0)?;
        let usage = Usage { parts, limit, guessed: stats["contextLimit"]["guessed"] == true, compact: stats["contextCompactAt"].as_u64() };
        (usage.used() > 0).then_some(usage)
    }

    pub fn used(&self) -> u64 {
        self.parts.iter().map(|p| p.1).sum()
    }

    /// 用了几成（0–1）
    pub fn part(&self) -> f32 {
        (self.used() as f64 / self.limit as f64).min(1.0) as f32
    }

    pub fn percent(&self) -> String {
        match self.used() as f64 / self.limit as f64 * 100.0 {
            p if p < 1.0 => "<1%".into(),
            p => format!("{p:.0}%"),
        }
    }
}

/// 一轮用了多少、多快，写成一行（stats 的 turn；老的大脑没有）
fn spent(turn: &Value) -> Option<String> {
    let count = |key: &str| turn[key].as_u64().unwrap_or(0);
    let (out, input, took) = (count("generatedTokens"), count("promptTokens"), turn["generateTime"].as_f64().unwrap_or(0.0));
    if out == 0 {
        return None;
    }
    let mut parts = vec![turn["model"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("").to_string()];
    // 太短的算不准
    if took >= 0.1 {
        parts.push(format!("每秒 {:.0} token", out as f64 / took));
    }
    if count("waits") > 0 {
        parts.push(format!("首字 {:.1} 秒", turn["promptTime"].as_f64().unwrap_or(0.0) / count("waits") as f64));
    }
    parts.push(format!("输出 {}", tokens(out)));
    if let Some(cached) = (count("cachedTokens") * 100).checked_div(input) {
        parts.push(format!("输入 {}{}", tokens(input), if cached > 0 { format!("（缓存 {cached}%）") } else { String::new() }));
    }
    if count("requests") > 1 {
        parts.push(format!("请求 {} 次", count("requests")));
    }
    parts.retain(|p| !p.is_empty());
    Some(parts.join(" · "))
}

/// 多少 token 写给人看
pub fn tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => format!("{:.1}k", n as f64 / 1e3),
        10_000..1_000_000 => format!("{:.0}k", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6).replace(".0M", "M"),
    }
}

/// 正在干的一轮
struct Live {
    turn: String,
    /// 什么时候开始的（大脑那台的钟）；没看到开头的是 0
    began: i64,
    msgs: Vec<Msg>,
    /// 这一轮到现在的每一步（时间线用）
    track: Track,
    /// 从头看到的，或者前面的补上了
    whole: bool,
    /// 到第几件为止是补上的：那之后才来的事件接着画，不然已经在里面了
    seen: u64,
    /// 前面的还没补上时来的事件：补的时候接在后面
    tail: Vec<Value>,
    /// 在等额度、等网
    resting: Option<Rest>,
    /// 中间断开过：先照样画着，连上了重新取
    cut: bool,
}

impl Live {
    fn new(turn: &str) -> Live {
        Live { turn: turn.to_string(), began: 0, msgs: Vec::new(), track: Track::default(), whole: true, seen: 0, tail: Vec::new(), resting: None, cut: false }
    }

    /// 整轮都是别的会话派来的（用户自己没说话）。没人说话、是派出去的交回来带起的：None，照上一轮
    fn sent(&self) -> Option<bool> {
        let mut said = self.msgs.iter().filter(|m| m.user).peekable();
        said.peek()?;
        Some(said.all(|m| m.from.as_deref().is_some_and(|from| from.starts_with("会话「"))))
    }

    /// 这一轮里的一件事
    fn step(&mut self, kind: &str, data: &Value, at: i64) {
        let text = data["text"].as_str().unwrap_or("");
        // 派出去的、命令的进度说明不算：它自己还在等
        if data["agent"].is_null() && data["call"].is_null() {
            self.resting = Rest::of(&data["quota"]["kind"], &data["quota"]["resumeAt"]);
        }
        match kind {
            "turn.started" => {
                self.began = at;
                let mut said = first(&self.turn, text, at);
                if data["origin"]["kind"] == "next" {
                    said.from = Some(WENT_ON.into());
                }
                if said.user {
                    self.track.turn(at, text);
                }
                self.msgs.push(said);
                return;
            }
            "input" => {
                let id = format!("{}-{}", self.turn, self.msgs.len() + 1);
                match aside(text, &id) {
                    Some(note) => reply_of(self).blocks.push(note),
                    None => self.msgs.push(Msg { from: sender(text).or(Some(ADDED.into())), ..Msg::said(id, &shown(text)) }),
                }
            }
            // 是整轮的合计：只写在最后那条下面
            "stats" => {
                self.msgs.iter_mut().for_each(|m| m.spent = None);
                reply_of(self).spent = spent(&data["turn"]);
                return;
            }
            _ => apply(reply_of(self), kind, data),
        }
        self.track.event(kind, data, at);
    }
}

/// 打开时先取最近的几条存档，往上翻再取这么多（凑到一轮的开头）
const PAGE: usize = 24;

/// 交过去这么久没应：线多半僵住了
pub const LATE: Duration = Duration::from_secs(2);

/// 连上这么久了大脑还没再问起的：别处答了，或者它不等了
pub const FADE: Duration = Duration::from_secs(5);

/// 图片最多读这么大
const READ_MAX: usize = 40 << 20;
/// 断着时点了要大脑去做的
pub const COMING: &str = "正在连回来，连上了再点一下";
/// 点了、还没回音就断了
pub const UNSURE: &str = "断开了，刚点的不知道成没成，连上了看一眼";
/// 断着时给子智能体补的一句
pub const LATER: &str = "正在连回来，连上了再交";
pub const TOO_BIG: &str = "太大了";

pub struct Conv {
    pub id: String,
    history: Vec<Msg>,
    /// 手里的从存档第几条开始；前面的还没取。正在取吗
    from: usize,
    fetching: bool,
    /// 打开时那一轮已经在干了：前面的部分没看到，做完重新取一次
    refetch: bool,
    /// 看着做完的上一轮是什么时候做完的：这以前去要的存档里没有它
    ended: Option<Instant>,
    /// 还没在大脑里建（发第一句时才建）；要建在哪段会话下面
    blank: bool,
    under: Option<String>,
    pub loaded: bool,
    pub prefs: Prefs,
    /// prefs 是那边报来的（没报来之前是空的，只有这会儿选的）
    known: bool,
    /// 在干的这一轮用的是哪些（做完了是 None）
    ran: Option<Prefs>,
    pub forks: Vec<Fork>,
    pub usage: Option<Usage>,
}

impl Conv {
    fn new(id: String, blank: bool) -> Conv {
        Conv { id, history: Vec::new(), from: 0, fetching: false, refetch: false, ended: None, blank, under: None, loaded: blank, prefs: Prefs::default(), known: false, ran: None, forks: Vec::new(), usage: None }
    }
}

/// 一轮出错停下时写在最后的那行的开头
pub const FAILED: &str = "出错：";
/// 它干着活时用户又说的一句
const ADDED: &str = "工作中补充";
/// 开着「自动继续」，没等你点就开始的一轮
const WENT_ON: &str = "自动接着做";

/// 要发的一句：话、附件（大脑那台上的路径）
#[derive(Clone)]
struct Say {
    text: String,
    files: Vec<String>,
    /// 正在干就排在这一轮后面（平时是补充进这一轮）
    later: bool,
    at: Instant,
}

impl Say {
    fn new(text: String, files: &[Attachment]) -> Say {
        let text = if text.trim().is_empty() { "看看附件".to_string() } else { text };
        Say { text, files: files.iter().filter_map(|f| f.path.clone()).collect(), later: false, at: Instant::now() }
    }

    fn back(self) -> Back {
        (self.text, self.files)
    }
}

pub struct Approval {
    /// 哪一张卡片
    pub card: u64,
    request: Value,
    pub session: String,
    pub call: String,
    pub agent: Option<String>,
    pub tool: String,
    pub summary: String,
    /// 答「都行」放开的是什么；老的 edith 不说
    pub always: String,
    arguments: Value,
}

/// 智能体问的一题：问什么、选项（名字、一行说明）、能不能多选、推荐第几个
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub text: String,
    pub options: Vec<(String, String)>,
    pub multiple: bool,
    pub recommended: Option<usize>,
}

/// 密钥库里的一个：叫什么、谁在用、自动收进来的是从哪来的（什么时候，Unix 毫秒）
#[derive(Clone)]
pub struct Secret {
    pub name: String,
    pub users: String,
    pub from: Option<(String, i64)>,
}

pub struct Question {
    /// 哪一张卡片
    pub card: u64,
    request: Value,
    pub session: String,
    pub call: String,
    pub asks: Vec<Ask>,
    /// 要的是一个密钥：叫什么（asks 里那题写着做什么用）
    pub secret: Option<String>,
}

/// 一张新卡片的号。调用的编号认不出是哪一张：有的服务每回都从头编，几个子智能体的、前后两轮的会一样
fn card_no() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

impl Approval {
    /// 是不是同一件：要做的一个字都不差才算
    fn same(&self, other: &Approval) -> bool {
        (&self.session, &self.call, &self.agent, &self.summary, &self.arguments) == (&other.session, &other.call, &other.agent, &other.summary, &other.arguments)
    }
}

impl Question {
    fn same(&self, other: &Question) -> bool {
        (&self.session, &self.call, &self.asks, &self.secret) == (&other.session, &other.call, &other.asks, &other.secret)
    }
}

/// 等着你的一件：要批准的，问你的
enum Card {
    Nod(Approval),
    Ask(Question),
}

impl Card {
    fn session(&self) -> &str {
        match self {
            Card::Nod(a) => &a.session,
            Card::Ask(q) => &q.session,
        }
    }

    /// 大脑那边的编号，断开了就作废（空的）
    fn request(&mut self) -> &mut Value {
        match self {
            Card::Nod(a) => &mut a.request,
            Card::Ask(q) => &mut q.request,
        }
    }

    fn same(&self, other: &Card) -> bool {
        match (self, other) {
            (Card::Nod(a), Card::Nod(b)) => a.same(b),
            (Card::Ask(a), Card::Ask(b)) => a.same(b),
            _ => false,
        }
    }
}

/// 答了、还没见它收下的一件：断着的时候答的、答了正好断开的。连上了它再问起，照这个答
struct Given {
    card: Card,
    answer: Value,
    shown: String,
    at: Instant,
    /// 交出去过（到没到不知道）
    sent: bool,
    /// 断开以前的，等它再问起
    old: bool,
}

/// 交给一段会话的一句。带着编号：断开了不知道到没到，连上再拿同一个来，说过了的大脑不会说两遍
struct Word {
    id: String,
    say: Say,
    /// 改了重发：先从历史第几条分开（原来的留着）
    at: Option<usize>,
    once: String,
    /// 断开过，不知道到没到
    again: bool,
}

/// 一段新会话的第一句，和建会话一次交过去：断在哪都不会剩下一段空的，也不会说两遍
struct First {
    id: String,
    /// 开在哪段下面
    parent: Option<String>,
    say: Say,
    /// 选了什么；还没读来的先读
    prefs: Option<Prefs>,
    /// 从卡片在后台另开的（没打开它）
    kid: bool,
    /// 断开过，不知道到没到：拿同一个编号又来一遍
    again: bool,
}

enum Req {
    List,
    /// 别的目录里的会话
    Others,
    /// 哪些找不到了的目录可能就是这里
    Strays,
    Adopt,
    /// 取回来的一截
    Fetch { path: String, offset: u64, t: Instant },
    /// 按内容找会话
    Search { query: String },
    /// 能打的「/」、按名字找的文件
    Commands,
    Named { query: String },
    Seek { name: String },
    /// 工具页、记忆页：读、改（改完重读）、加服务、连一下
    Tools,
    /// 密钥库里有哪些
    Secrets,
    Scan,
    Sweep,
    /// 目录里的一层
    Level { path: String },
    /// 占多少地方、清掉一样
    Space,
    Cleared,
    /// 子智能体和命令：列表、要改的一个、存好 / 删掉了
    Defs,
    /// 默认权限；是不是刚改的
    Usual { new: bool },
    Def,
    Bring,
    /// 自己去看别的工具里有没有新的
    News,
    Take,
    SaveDef { gone: bool },
    Own { new: bool },
    Stops { new: bool },
    Part { title: String, prefs: Value, offer: Option<String> },
    Parted { id: String, offer: Option<String> },
    Memos { what: (String, bool) },
    Change,
    AddServer,
    SaveMemo,
    Check { name: String },
    /// MCP 登录：要打开的网页；换到令牌了（names 是这几个能用了）
    Login { name: String },
    LoggedIn { name: String },
    /// 给子智能体补一句
    Tell { text: String },
    Get { id: String, t: Instant },
    /// 存档里更前面的：第 before 条之前
    Older { id: String, before: usize },
    Agents { id: String },
    /// 在后台另开的一段（卡片上点的），连第一句一起；旧的大脑只建了，话另外交过去
    First(First),
    /// 先读选了什么，再交
    Settle(First),
    Spawned { id: String },
    /// 只建出来，不说话：给它定时用
    Made { id: String, text: String },
    Sense(Word),
    /// 发之前先问这段会话选的权限模式、模型（还没报来就发，会当成什么都没选）
    Ready(Word),
    /// 撤回没轮到的一句
    Unqueue { text: String },
    /// 停下打开着的这段：没轮到的话还回来
    Stop,
    Models,
    /// 同上，打开着模型菜单
    Look,
    /// sent：一起送去存的
    /// again：回来了再问一回
    Prefs { id: String, sent: Vec<Chosen>, again: bool },
    /// 工作目录在 git 的哪个分支
    Git,
    Forks { id: String },
    /// 分好了接着发
    /// 旧的大脑：先分开，再交话
    Branch(Word),
    /// 切到另一支
    Select { id: String },
    /// 传了一块附件：哪个、这块多长
    Put { file: String, len: u64, t: Instant },
    /// 模型设置：存、定默认、删，做完重新要一遍；问接口报哪些
    SaveModel,
    SetModel,
    Offered,
    /// 改名、删掉一段会话
    Rename,
    Remove { id: String },
    Changes { id: String },
    Diff { id: String, path: String },
    Revert { id: String },
    /// 读大脑那台的一个文件（图片），一块一块来
    File { path: String, t: Instant },
    Other,
}

pub struct Brain {
    conn: Option<Conn>,
    /// 刚才是线路没反应了断的
    pub silent: bool,
    pending: HashMap<u64, Req>,
    /// 等着回音的里哪些是人点了要做的（order）
    acts: HashSet<u64>,
    pace: Pace,
    /// 连上的是谁（空的 = 还没连上）
    pub server: String,
    /// 握手走完了（之前发的会被拒）
    ready: bool,
    pub workspace: String,
    /// 工作目录在 git 的哪个分支；不是仓库、那边的 edith 还不会说的是 None
    pub branch: Option<String>,
    /// 连不上是因为那头没有 edith、跑不起来、太旧：装一个就好
    pub missing: bool,
    /// 连不上是因为那台不认密钥，但能用密码登录
    pub locked: bool,
    /// 上回断了、没连上时 ssh 说的
    pub why: String,
    /// 连接的状况、出的错（空的 = 没事）
    pub status: String,
    pub summaries: Vec<Summary>,
    pub listed: bool,
    listing: bool,
    relist: bool,
    /// 刚连上：头一份列表是全部
    relisting: bool,
    live: HashMap<String, Live>,
    pub conv: Option<Conv>,
    pub approvals: Vec<Approval>,
    pub questions: Vec<Question>,
    /// 看过的目录（files.rs）、正在看的、里面的东西可能变了
    pub levels: HashMap<String, crate::files::Level>,
    leveling: HashSet<String>,
    pub stale: bool,
    /// 智能体又做完了一步：改动可能多了（文件卡片开着才去问）
    pub stepped: bool,
    /// 刚写出来的图片、声音、视频：原来就有的那份不能再用了
    pub remade: Vec<String>,
    /// 数据目录里各样东西占多少；没有是还没算好、或者那台的 edith 旧了不会
    pub space: Option<Space>,
    /// 密钥库里有哪些（那台的 edith 旧了不会列是 None）；刚才那句话里贴着的收成了哪几个
    pub secrets: Option<Vec<Secret>>,
    pub kept: Option<String>,
    /// 内容里有要找的词的会话（id、那一段）；问的是什么、问到了没有
    pub inside: Vec<(String, String)>,
    /// 看着的视频、文档多大（没读内容）；正在取回来的、取回来放在哪了（opener.rs）
    pub sized: u64,
    pub fetch: Option<crate::opener::Fetch>,
    pub fetched: Option<Result<crate::opener::Got, String>>,
    /// 这台机器上别的目录里的会话：（目录，会话）。没问过是 None
    pub others: Option<Lists>,
    /// 别的机器上的（第几版，fleet.rs）
    pub afar: (u64, Vec<There>),
    /// 找不到了、可能是改成了这里的目录，和它有几段会话
    pub strays: Vec<(String, u64)>,
    looked: (String, bool),
    /// 能打的「/」；按名字找到的文件，问的是什么、问到了没有。completes：那边的 edith 会不会这两样
    pub completes: bool,
    pub commands: Vec<Command>,
    pub named: Vec<String>,
    naming: (Option<String>, bool, Instant),
    /// 工具页；checked：连一下的结果（None 是正在连）
    pub servers: Vec<Server>,
    pub skills: Vec<Skill>,
    pub defs: Vec<Def>,
    /// 会话上没选过权限的按哪个（空的：还没报，或者那台旧了不会）
    pub usual: String,
    /// 做完一块，有能接着做的就自己接着做（旧的大脑不会：None）
    pub auto: Option<bool>,
    /// 卡片上另开的、没开成的几段
    pub lost: Vec<String>,
    held: Vec<First>,
    /// 等着交的：断着的、前一句还没应的（大脑各开线程处理，一起交会换顺序）
    after: Vec<Word>,
    given: Vec<Given>,
    /// 到这时还没再问起的收掉
    pub doubt: Option<Instant>,
    /// 那边认得出一句说没说过
    once: bool,
    /// 点了停、还没停下来的那段
    stopping: Option<String>,
    /// 停的是连下面的子会话一起
    halting: bool,
    /// 自己写的那段系统提示（None：还没报，或者那台旧了不会）
    pub own: Option<String>,
    /// 哪些事停下来交给用户：键、名字、停不停（空的：还没报，或者那台旧了不会）
    pub stops: Vec<(String, String, bool)>,
    /// 额度用完时：switch 换一个能用的、wait 等恢复（旧的 edith 只会等，是空的）
    pub fallback: String,
    /// 子智能体用哪个模型：空的和对话一样、auto 按活挑、其余是固定那个；旧的 edith 只会和对话一样，是 None
    pub staff: Option<String>,
    /// 关掉的几家服务；旧的 edith 不会一家一家地管，是 None
    pub off: Option<Vec<Off>>,
    /// 打开菜单看过那几个新的了：胶囊上不再写「新」，等下一回模型表变了
    pub glanced: bool,
    /// 刚另开出来的那段：打开它；抄过去的最后那一轮说过能接着做什么（那张卡片在原来那段，这里不再弹）
    pub parted: Option<(String, Option<String>)>,
    /// 刚改了它：别的窗口也重新问
    pub eased: bool,
    /// 要改的那个读回来了
    pub def: Option<Value>,
    /// 别的工具里找到的、导入完的（bring.rs 拿走）
    pub bring: Option<Value>,
    pub news: Option<Value>,
    /// 旧对话里找到的密钥、收完的结果（sweep.rs）
    pub found: Option<Value>,
    pub swept: Option<Value>,
    pub brought: Option<Value>,
    pub tools: Vec<ToolItem>,
    /// 能给 MCP 服务点「信任」、一次开关好几个工具（旧的 edith 不能）
    pub trusts: bool,
    /// 刚加好、改好的服务
    pub added: Vec<String>,
    pub checked: HashMap<String, Option<Result<usize, String>>>,
    /// 正在登录的服务、等浏览器跳回来；要在浏览器里打开的
    pub signing: Option<(String, std::sync::mpsc::Receiver<crate::signin::Back>)>,
    pub to_open: Option<String>,
    /// 记忆页；memoing：问的是什么、问到了没有
    pub memos: Vec<Memo>,
    pub memo_total: usize,
    /// 归档了几条（旧的大脑没有）
    pub memo_away: Option<u64>,
    memoing: (Option<(String, bool)>, bool),
    /// 列着的是搜哪句的、是不是归档的；一回都没读来过是 None
    memo_of: Option<(String, bool)>,
    /// 补的那句交到了谁那里；没交到的把话还回来
    pub told: Option<Result<String, (String, String)>>,
    /// 打开着的会话派出去的子智能体
    pub agents: Vec<Rec>,
    /// 时间线变过几次（画的那边按它决定要不要重算）
    pub timeline: u64,
    /// 大脑那台的钟：最近一个事件的时间、收到它的时刻
    clock: Option<(i64, Instant)>,
    /// 忙时补充的话已经交给它、还没塞进去
    pub hint: String,
    /// 会话上改了、还没存到大脑那里的，先改的在前
    unsaved: Vec<Chosen>,
    /// 没发成的原因：左下角那行放不下，弹出来说
    pub refused: Option<String>,
    /// 撤不开的改动：(会话, 路径)
    mixed: Vec<(String, String)>,
    /// 没发出去的话：还给输入框
    pub returned: Option<String>,
    /// 建好了、等着定时的：(会话, 「/loop …」)
    pub timed: Option<(String, String)>,
    /// 停下时别的会话没轮到的话：（会话，话），放进那段的草稿
    pub unsaid: Vec<(String, Back)>,
    /// 能选的模型；空的 = 那边的 edith 还不会报（也就不能选、不能改了重发、不能传文件）
    pub models: Vec<Model>,
    pub default_model: String,
    /// 那边的 edith 会报模型 / 会改模型（也就会改会话名、读文件）
    modern: bool,
    pub manage: bool,
    /// 连上才发现一个模型都没配：界面自己打开设置页
    pub unset: bool,
    /// 设置页在等回话、出的错、接口报了哪些、刚存好
    pub waiting: bool,
    pub page_error: String,
    pub offered: Vec<String>,
    /// 上一次问的是哪个地址、哪把密钥（一样的不再自己问）
    pub asked: (String, String),
    /// 刚才没问到，因为没填密钥
    pub no_key: bool,
    pub saved: bool,
    /// 打开着的会话改过哪些文件、点开的那个的差异（没看成的写着原因）
    pub changes: Vec<Change>,
    /// 上面那份问回来了没有
    pub counted: bool,
    pub diff: Option<(String, Result<Value, String>)>,
    /// 要叫人看一眼的（一轮做完、等批准）：哪一段、怎么了，界面取走
    pub alerts: Vec<(String, String)>,
    /// 做完了还没看过的会话
    pub unseen: HashSet<String>,
    /// 上一轮是别的会话派来的
    relayed: HashSet<String>,
    /// 窗口藏着：正开着的那段做完了也算没看过
    pub away: bool,
    /// 刚删掉的：别的窗口也要知道
    pub removed: Vec<String>,
    /// 读着的文件、读完的（没读成的写着原因）
    reading: HashMap<String, Vec<u8>>,
    pub read: Vec<(String, Result<Vec<u8>, String>)>,
    /// 读好了头尾的视频：原来多大、两截接在一起
    pub ends: Vec<(String, usize, Vec<u8>)>,
    /// 在问哪段会话的哪个文件改了什么、在照名字找谁：断了的连上再问
    comparing: Option<(String, String)>,
    seeking: Option<String>,
    /// 照名字找的那个文件：找谁、在哪
    pub sought: Option<(String, Option<String>)>,
    /// 随下一句发的；跟助手说的那句带的
    pub files: Vec<Attachment>,
    pub aside: Vec<Attachment>,
    /// 别的会话的草稿里还没传完的：人走开了也接着传
    pub tow: Vec<Attachment>,
    pub changed: Changed,
    /// 一次取存档的几条（压测时一次取完）
    pub page: usize,
    pub reply_ms: f64,
    pub events: usize,
}

impl Brain {
    pub fn new() -> Brain {
        Brain {
            conn: None,
            silent: false,
            pending: HashMap::new(),
            acts: HashSet::new(),
            pace: Pace::default(),
            server: String::new(),
            ready: false,
            workspace: String::new(),
            branch: None,
            missing: false,
            locked: false,
            why: String::new(),
            status: String::new(),
            summaries: Vec::new(),
            listed: false,
            listing: false,
            relist: false,
            relisting: true,
            live: HashMap::new(),
            conv: None,
            approvals: Vec::new(),
            questions: Vec::new(),
            levels: HashMap::new(),
            leveling: HashSet::new(),
            stale: false,
            stepped: false,
            remade: Vec::new(),
            space: None,
            secrets: None,
            kept: None,
            inside: Vec::new(),
            others: None,
            afar: Default::default(),
            strays: Vec::new(),
            sized: 0,
            fetch: None,
            fetched: None,
            looked: (String::new(), true),
            completes: false,
            commands: Vec::new(),
            named: Vec::new(),
            naming: (None, true, Instant::now()),
            servers: Vec::new(),
            skills: Vec::new(),
            defs: Vec::new(),
            usual: String::new(),
            auto: None,
            lost: Vec::new(),
            held: Vec::new(),
            after: Vec::new(),
            given: Vec::new(),
            doubt: None,
            once: false,
            stopping: None,
            halting: false,
            own: None,
            stops: Vec::new(),
            fallback: String::new(),
            staff: None,
            off: None,
            glanced: false,
            parted: None,
            eased: false,
            def: None,
            bring: None,
            news: None,
            found: None,
            swept: None,
            brought: None,
            tools: Vec::new(),
            checked: HashMap::new(),
            trusts: false,
            added: Vec::new(),
            signing: None,
            to_open: None,
            memos: Vec::new(),
            memo_total: 0,
            memo_away: None,
            memoing: (None, true),
            memo_of: None,
            told: None,
            agents: Vec::new(),
            timeline: 0,
            clock: None,
            hint: String::new(),
            unsaved: Vec::new(),
            refused: None,
            mixed: Vec::new(),
            returned: None,
            timed: None,
            unsaid: Vec::new(),
            models: Vec::new(),
            default_model: String::new(),
            modern: false,
            manage: false,
            unset: false,
            waiting: false,
            page_error: String::new(),
            offered: Vec::new(),
            asked: Default::default(),
            no_key: false,
            saved: false,
            changes: Vec::new(),
            counted: false,
            diff: None,
            alerts: Vec::new(),
            unseen: HashSet::new(),
            relayed: HashSet::new(),
            away: false,
            removed: Vec::new(),
            reading: HashMap::new(),
            comparing: None,
            seeking: None,
            read: Vec::new(),
            ends: Vec::new(),
            sought: None,
            files: Vec::new(),
            aside: Vec::new(),
            tow: Vec::new(),
            changed: Changed::No,
            page: PAGE,
            reply_ms: 0.0,
            events: 0,
        }
    }

    /// 要走了：这条连接还能用来去同一台的别的目录的话，交出来
    pub fn leave(&mut self) -> Option<Conn> {
        self.conn.take().filter(Conn::moves)
    }

    pub fn attach(&mut self, conn: std::io::Result<Conn>) {
        self.reclaim(true);
        self.pending.clear();
        self.ready = false;
        self.listing = false;
        self.relist = false;
        self.relisting = true;
        self.pace = Pace::default(); // 换了线路
        self.unhook();
        // 上一条线路上问的不会有回信了
        if !self.looked.1 {
            self.looked = (String::new(), true);
        }
        self.memoing = (None, true);
        (self.naming.0, self.naming.1) = (None, true);
        // 打开着的这段正在干的先照样画着
        self.live.retain(|id, _| self.conv.as_ref().is_some_and(|c| c.id == *id));
        for l in self.live.values_mut() {
            (l.whole, l.cut) = (false, true);
            self.conv.as_mut().unwrap().refetch = true;
        }
        self.hint.clear();
        self.waiting = false;
        self.missing = false;
        match conn {
            Ok(c) => {
                self.status = format!("正在连 {}…", c.label);
                self.conn = Some(c);
            }
            Err(e) => {
                self.missing = e.kind() == std::io::ErrorKind::NotFound;
                self.status = format!("连不上：{e}");
            }
        }
    }

    /// 断开了：等着你的几件还摆着，能答；大脑那边的编号作废，连上了它会再问
    fn unhook(&mut self) {
        self.approvals.iter_mut().for_each(|a| a.request = Value::Null);
        self.questions.iter_mut().for_each(|q| q.request = Value::Null);
        self.doubt = None;
    }

    pub fn connected(&self) -> bool {
        self.conn.is_some() && self.ready
    }

    /// 看着这条线路的（只有远程）
    pub fn watch(&self) -> Option<crate::proto::Watch> {
        self.conn.as_ref()?.watch.clone()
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

    /// 新对话，还没发过话
    pub fn blank(&self) -> bool {
        self.conv.as_ref().is_none_or(|c| c.blank)
    }

    /// 还没说过话：一段都没开着，或者开了新的还空着
    pub fn fresh(&self) -> bool {
        self.blank() && self.messages().0.is_empty()
    }

    /// 开着的这段还没读来
    pub fn unread(&self) -> bool {
        self.conv.as_ref().is_some_and(|c| !c.loaded)
    }

    pub fn title(&self) -> String {
        let Some(id) = self.current() else { return String::new() };
        self.summaries.iter().find(|s| s.id == id).map(|s| s.title.clone()).unwrap_or_else(|| if self.parent().is_some() { "新的子会话" } else { "新对话" }.into())
    }

    /// 打开着的会话正在干活
    pub fn generating(&self) -> bool {
        self.current().is_some_and(|id| self.live.contains_key(id))
    }

    pub fn busy(&self, id: &str) -> bool {
        self.live.contains_key(id) || self.summaries.iter().any(|s| s.id == id && s.working)
    }

    /// 这一轮什么时候开始的（毫秒）；没在跑、还不知道是 0
    pub fn began(&self, id: &str) -> i64 {
        self.live.get(id).and_then(|live| live.msgs.iter().find(|m| m.at > 0)).map_or(0, |m| m.at)
    }

    /// 打开着的会话最后一次有人说话是什么时候（毫秒）
    pub fn said_at(&self) -> i64 {
        self.messages().0.iter().rev().find(|m| m.user).map_or(0, |m| m.at)
    }

    /// 同上，列表里的这一段：手上有它就用这个，不必再从头找（几千段时每帧每段都问一次）
    pub fn at_work(&self, s: &Summary) -> bool {
        s.working || self.live.contains_key(&s.id)
    }

    /// 在跑的这段会话这会儿在干什么
    pub fn shape(&self, id: &str) -> Option<Shape> {
        self.live.get(id).map(|live| if live.resting.is_some() { Shape::Wait } else { live.track.shape() })
    }

    /// 打开着的会话里等着批准的第一件
    pub fn asking(&self) -> Option<&Approval> {
        let id = self.current()?;
        self.approvals.iter().find(|a| a.session == id)
    }

    /// 打开着的会话里等着回答的题
    pub fn questioned(&self) -> Option<&Question> {
        let id = self.current()?;
        self.questions.iter().find(|q| q.session == id)
    }

    /// 打开着的会话最后一轮做完时，说还能接着做哪一块；跟这段无关、该另开一段做的是 true
    pub fn next(&self) -> Option<(&str, bool)> {
        self.next_by(usize::MAX)
    }

    /// 前 to 条里最后那一轮说的
    fn next_by(&self, to: usize) -> Option<(&str, bool)> {
        let (mut msgs, _) = self.messages();
        msgs.truncate(to);
        let blocks = msgs.iter().rev().take_while(|m| !m.user).flat_map(|m| m.blocks.iter().rev());
        let said = |b: &'_ &Block| matches!(b, Block::Tool(t) if t.name == crate::next::TOOL && t.status == "完成");
        let Some(Block::Tool(t)) = blocks.into_iter().find(said) else { return None };
        t.arguments["text"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(|text| (text, t.arguments["apart"] == true))
    }

    /// 正在跑的这一步从什么时候起（毫秒）
    pub fn running_since(&self, call: &str) -> Option<i64> {
        self.live.get(self.current()?)?.track.began(call)
    }

    /// 打开着的会话停在那儿等你：等你做什么、从什么时候起（毫秒，不知道是 0）。主智能体说完了、派出去的在等也算
    pub fn your_turn(&self) -> Option<(&'static str, i64)> {
        let (words, call, agent) = match (self.asking(), self.questioned()) {
            (Some(a), _) => ("等你确认", &a.call, a.agent.as_ref()),
            (_, Some(q)) => (if q.secret.is_some() { "等你填密钥" } else { "等你回答" }, &q.call, None),
            _ => return None,
        };
        let track = match agent {
            Some(id) => self.agents.iter().find(|r| r.id == *id).map(|r| &r.track),
            None => self.live.get(self.current()?).map(|live| &live.track),
        };
        Some((words, track.and_then(|t| t.began(call)).unwrap_or(0)))
    }

    /// 打开着的会话里哪几步在等你：调用的编号、等你做什么
    pub fn asks(&self) -> Vec<(String, &'static str)> {
        let Some(id) = self.current() else { return Vec::new() };
        // 派出去的在等：写在派它的那行；又往下派的写在上面那行
        let row = |a: &Approval| match &a.agent {
            Some(agent) => timeline::top(&self.agents, agent).map(|r| r.row().id),
            None => Some(a.call.clone()),
        };
        let nods = self.approvals.iter().filter(|a| a.session == id).filter_map(|a| Some((row(a)?, "待确认")));
        nods.chain(self.questions.iter().filter(|q| q.session == id).map(|q| (q.call.clone(), if q.secret.is_some() { "等你填" } else { "等你回答" }))).collect()
    }

    /// 同号的几步按先后排上第几个。排过的不动：往前翻出来的接着往后排，点开着的那步还是它
    fn tell_apart(&mut self) {
        let Some(conv) = &mut self.conv else { return };
        let live = self.live.get_mut(&conv.id).map(|l| &mut l.msgs);
        let mut tools: Vec<&mut Tool> = conv.history.iter_mut().chain(live.into_iter().flatten()).flat_map(|m| &mut m.blocks).filter_map(tool_in).collect();
        if tools.iter().all(|t| t.twin > 0) {
            return;
        }
        let mut last: HashMap<String, u32> = HashMap::new();
        for t in tools.iter().filter(|t| t.twin > 0) {
            let n = last.entry(t.id.clone()).or_default();
            *n = t.twin.max(*n);
        }
        for t in tools.iter_mut().filter(|t| t.twin == 0) {
            let n = last.entry(t.id.clone()).or_default();
            *n += 1;
            t.twin = *n;
        }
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

    /// 这一轮还没有它的那条（刚发出去、刚轮到它）
    pub fn not_yet(&self) -> bool {
        let (msgs, from) = self.messages();
        from == msgs.len()
    }

    /// 打开着的会话用过后台命令
    pub fn commanded(&self) -> bool {
        self.messages().0.iter().any(|m| m.blocks.iter().any(|b| matches!(b, Block::Tool(t) if t.name == "run_in_terminal")))
    }

    /// 每条消息后面要列的子智能体：(接在第几块后面, 那一行)。按开始的时间找是哪一轮，接在派它的那次工具调用后面
    pub fn rows(&self) -> Vec<Vec<(usize, Tool)>> {
        let (msgs, _) = self.messages();
        let mut out: Vec<Vec<(usize, Tool)>> = msgs.iter().map(|_| Vec::new()).collect();
        for rec in self.agents.iter().filter(|r| !r.nested()) {
            // 派它的那步的结果里写着它的编号
            let mark: String = format!("（id：{}）", rec.id.chars().take(8).collect::<String>());
            let named = |i: usize| msgs[i].blocks.iter().rposition(|b| matches!(b, Block::Tool(t) if timeline::spawns(&t.name) && t.result.contains(&mark))).map(|k| (i, k));
            // 还没写的（在跑、流程里的）照时间：开始的时间只记到秒，同一秒里的都算
            let Some(from) = msgs.iter().rposition(|m| m.at > 0 && m.at <= rec.started + 999) else { continue };
            let end = msgs[from + 1..].iter().position(|m| m.at > 0).map_or(msgs.len(), |n| from + 1 + n);
            let answers = || (from..end).filter(|i| !msgs[*i].user);
            let sent = answers().find_map(named).or_else(|| (0..from).rev().find_map(named));
            let sent = sent.or_else(|| answers().find_map(|i| msgs[i].blocks.iter().rposition(|b| matches!(b, Block::Tool(t) if timeline::spawns(&t.name))).map(|k| (i, k))));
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

    /// 打开着的会话下面在干的子会话（它派出去的还在干也算）
    pub fn kids_at_work(&self) -> impl Iterator<Item = &Summary> {
        let now = self.current().unwrap_or_default();
        self.summaries.iter().filter(move |s| s.parent.is_some() && (self.at_work(s) || s.team) && self.below(&s.id, now))
    }

    pub fn kids_busy(&self) -> usize {
        self.kids_at_work().count()
    }

    /// kid 在 top 下面（隔几层也算）
    pub fn below(&self, kid: &str, top: &str) -> bool {
        let up = |id: &str| self.summaries.iter().find(|s| s.id == id)?.parent.as_deref();
        std::iter::successors(up(kid), |id| up(id)).take(8).any(|id| id == top)
    }

    /// 这一轮是替别的会话干的：回答自己送回去
    fn sent(&self, id: &str, live: &Live) -> bool {
        live.sent().unwrap_or_else(|| self.relayed.contains(id))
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
                    main.turn(m.at, m.text());
                }
            } else if !m.steps.is_empty() {
                let blocks: Vec<&Block> = msgs[turn_start(&msgs, i)..=i].iter().flat_map(|m| &m.blocks).collect();
                stored_steps(&mut main, &blocks, &m.steps);
            }
        }
        if let Some(live) = self.current().and_then(|id| self.live.get(id)) {
            main.append(&live.track);
        }
        timeline::assemble(main, &self.agents, self.generating(), self.now())
    }

    /// 用户说的每一句（什么时候、头一行）：派出去的按它分轮
    pub fn asked(&self) -> Vec<(i64, String)> {
        let head = |m: &Msg| m.text().trim_start().lines().next().unwrap_or("").chars().take(60).collect();
        self.messages().0.iter().filter(|m| m.user && m.at > 0).map(|m| (m.at, head(m))).collect()
    }

    fn mark(&mut self, c: Changed) {
        self.changed = self.changed.max(c);
    }

    /// 还没握完手的不发：连上了 begin 会照打开着的重新要
    fn request(&mut self, method: &str, params: Value, req: Req) {
        self.post(method, params, req);
    }

    /// 发出去了是第几个
    fn post(&mut self, method: &str, params: Value, req: Req) -> Option<u64> {
        let id = self.conn.as_mut().filter(|_| self.ready)?.request(method, params);
        self.pending.insert(id, req);
        Some(id)
    }

    /// 点了要大脑去做的一件事：断着的、没等到回音就断的都说一声，不悄悄丢
    fn order(&mut self, method: &str, params: Value, req: Req) -> bool {
        let sent = self.connected().then(|| self.post(method, params, req)).flatten();
        self.acts.extend(sent);
        if sent.is_none() {
            self.refused = Some(COMING.into());
        }
        sent.is_some()
    }

    fn list(&mut self) {
        if !self.ready {
            return;
        }
        if self.listing {
            self.relist = true;
            return;
        }
        self.listing = true;
        // 只要变了的几行；老的 edith 不认，回的是全部
        self.request("sessions.list", json!({ "delta": true }), Req::List);
    }

    /// /loop 要全权的连接才有；是不是全权、有哪些命令，哪个先到都行
    fn offer_loop(&mut self) {
        if self.manage && self.completes && !self.commands.iter().any(|c| c.name == "loop") {
            self.commands.push(Command { name: "loop".into(), about: "定时做：到点了自己在这段会话里做".into(), hint: "[多久 / 几点] 要做的事".into(), from: "内置".into() });
        }
    }

    /// 这里的、别的目录的会话都重新列一遍
    pub fn look_talks(&mut self) {
        self.list();
        self.list_others();
    }

    pub fn list_others(&mut self) {
        if self.manage {
            self.request("sessions.elsewhere", json!({}), Req::Others);
        }
    }

    /// 把找不到了的那个目录的会话接到这里
    pub fn adopt(&mut self, i: usize) {
        let Some(dir) = self.strays.get(i).map(|s| s.0.clone()) else { return };
        if self.order("sessions.adopt", json!({ "dir": dir }), Req::Adopt) {
            self.strays.clear();
        }
    }

    // ---------------- 界面要做的 ----------------

    pub fn open(&mut self, id: &str) {
        // 第一句还没交到的：那边还没有它
        if let Some(under) = self.unborn(id) {
            return self.start_blank(id.to_string(), under);
        }
        self.conv = Some(Conv::new(id.to_string(), false));
        self.over_prefs(id);
        self.unseen.remove(id);
        self.hint.clear();
        self.agents.clear();
        self.look_changes(id);
        self.timeline += 1;
        self.mark(Changed::Reset);
        self.fetch(id);
        self.request("agents.list", json!({ "session": id }), Req::Agents { id: id.to_string() });
        self.settings(id);
    }

    /// 取存档：没取过的只要最近的，取过的从手里最前面那条要起（老的 edith 不认，回的是全文）
    fn fetch(&mut self, id: &str) {
        let from = self.conv.as_ref().filter(|c| c.id == id && c.loaded).map_or(0, |c| c.from);
        let params = if from > 0 { json!({ "id": id, "from": from, "live": true }) } else { json!({ "id": id, "limit": self.page, "live": true }) };
        self.request("sessions.get", params, Req::Get { id: id.to_string(), t: Instant::now() });
    }

    /// 前面还有没取的
    pub fn has_older(&self) -> bool {
        self.conv.as_ref().is_some_and(|c| c.loaded && c.from > 0)
    }

    /// 往前再取一批；all：全取来（Agent 树要从头画）
    pub fn load_older(&mut self, all: bool) {
        let (page, ready) = (self.page, self.connected());
        let Some(c) = self.conv.as_mut().filter(|c| ready && c.loaded && c.from > 0 && !c.fetching) else { return };
        c.fetching = true;
        let (id, before) = (c.id.clone(), c.from);
        let params = if all { json!({ "id": id, "before": before }) } else { json!({ "id": id, "before": before, "limit": page }) };
        self.request("sessions.get", params, Req::Older { id, before });
    }

    /// 这段会话上选的、分出去的几支
    fn settings(&mut self, id: &str) {
        if !self.modern {
            return; // 还没报、或者不会：报了再要（Req::Models）
        }
        self.ask_prefs(id);
        if self.conv.as_ref().is_some_and(|c| !c.blank) {
            self.request("sessions.branches", json!({ "id": id }), Req::Forks { id: id.to_string() });
        }
    }

    /// 能选、能改了重发、能传文件（那边的 edith 够新）
    pub fn modern(&self) -> bool {
        self.modern
    }

    /// 打开着的会话用的模型
    pub fn model(&self) -> Option<&Model> {
        self.model_of(self.conv.as_ref().map_or("", |c| c.prefs.engine.as_str()))
    }

    /// 选了这个时用的是哪个：没选、没有了就是默认的
    pub fn model_of(&self, engine: &str) -> Option<&Model> {
        let find = |id: &str| self.models.iter().find(|m| m.id == id);
        find(engine).or_else(|| find(&self.default_model)).or(self.models.first())
    }

    /// 选的是它，这会儿实际用哪个：额度用完了是顶着的那个
    pub fn acting<'a>(&'a self, m: &'a Model) -> &'a Model {
        let standin = m.standin.as_ref().filter(|s| s.1 > self.now() / 1000);
        standin.and_then(|s| self.models.iter().find(|o| o.id == s.0)).unwrap_or(m)
    }

    pub fn choose(&mut self, pref: Pref, value: &str) {
        if self.conv.is_none() {
            self.new_conversation();
        }
        let conv = self.conv.as_mut().unwrap();
        if matches!(pref, Pref::Mode | Pref::Thinking | Pref::Engine | Pref::Team) {
            // 新对话的也记：id 已经定了，发第一句时就用它
            let id = conv.id.clone();
            self.save(id, pref.key(), json!(value));
        }
    }

    /// 改这段会话上选的一样：马上照它显示，存到大脑那里。断着的先留着，连上了送去
    fn save(&mut self, id: String, key: &'static str, value: Value) {
        self.unsaved.push(Chosen { id: id.clone(), key, value });
        self.over_prefs(&id);
        self.ask_prefs(&id);
    }

    /// 改了还没存上的：送出去还没回话的（线断了没发觉时也是这样）、等着送的
    fn unsure(&self) -> impl Iterator<Item = &Chosen> {
        let sent = self.pending.values().filter_map(|req| if let Req::Prefs { sent, .. } = req { Some(sent) } else { None }).flatten();
        sent.chain(&self.unsaved)
    }

    /// 现在关掉就没了的：哪段会话改了什么（没说过话的那段不算）
    pub fn loses(&self) -> Vec<String> {
        let of = |id: &str| {
            let mut all = Vec::new();
            for c in self.unsure().filter(|c| c.id == id) {
                let what = match c.key {
                    "engine" => "模型",
                    "mode" => "权限",
                    "thinking" => "思考",
                    "team" => "模式",
                    _ => "目录",
                };
                if !all.contains(&what) {
                    all.push(what);
                }
            }
            all.join("、")
        };
        let lost = self.summaries.iter().filter(|s| self.unsure().any(|c| c.id == s.id));
        lost.map(|s| format!("{} · {}", of(&s.id), s.title)).collect()
    }

    /// 没存上的不要了
    pub fn give_up(&mut self) {
        self.unsaved.clear();
        self.pending.values_mut().for_each(|req| if let Req::Prefs { sent, .. } = req { sent.clear() });
    }

    /// 还没存好的盖在问来的上面
    fn over_prefs(&mut self, id: &str) {
        if let Some(c) = self.conv.as_mut().filter(|c| c.id == id) {
            self.unsaved.iter().filter(|one| one.id == id).for_each(|one| c.prefs.put(one));
        }
    }

    /// 问来要用的：刚选的可能还在存，盖上去。已经翻到别的会话的也算
    fn over_with(&self, id: &str, prefs: &mut Prefs) {
        self.unsure().filter(|one| one.id == id).for_each(|one| prefs.put(one));
        if let Some(c) = self.conv.as_ref().filter(|c| c.id == id) {
            prefs.over(&c.prefs);
        }
    }

    /// 问这段会话上选的，还没存的一起送去。大脑不按先后答，先读的后到会把新的盖掉：一段同时只问一个。目录不对的话它整份不收：另外送
    fn ask_prefs(&mut self, id: &str) {
        if !self.ready {
            return;
        }
        let going = self.pending.values_mut().find_map(|req| if let Req::Prefs { id: other, again, .. } = req { (other == id).then_some(again) } else { None });
        if let Some(again) = going {
            return *again = true;
        }
        let alone = self.unsaved.iter().all(|c| c.id != id || c.key == "dirs");
        let sent = self.unsaved.extract_if(.., |c| c.id == id && (alone || c.key != "dirs")).collect::<Vec<_>>();
        let mut params = json!({ "id": id });
        if let Some(parent) = self.conv.as_ref().filter(|c| c.id == id).and_then(|c| c.under.as_ref()) {
            params["parent"] = json!(parent); // 还没建出来也看得到会照上级带哪些目录
        }
        sent.iter().for_each(|c| params[c.key] = c.value.clone());
        self.request("sessions.prefs", params, Req::Prefs { id: id.to_string(), sent, again: false });
    }

    /// 在干的这一轮还用着原来的、下一轮才换的：哪几样、原来是哪个（权限马上算数，不在里面）
    pub fn next_turn(&self) -> Vec<(&'static str, String)> {
        let Some((c, ran)) = self.conv.as_ref().filter(|_| self.generating()).and_then(|c| Some((c, c.ran.as_ref()?))) else { return Vec::new() };
        let mut all = Vec::new();
        let (was, now) = (self.model_of(&ran.engine), self.model_of(&c.prefs.engine));
        if let Some(was) = was.filter(|was| now.is_some_and(|now| now.id != was.id)) {
            all.push(("模型", self.model_name(was)));
        }
        if ran.thinking != c.prefs.thinking {
            let levels = was.map_or(0, |m| m.levels.len());
            all.push(("思考", if ran.thinking.is_empty() { "默认".into() } else { level_name(&ran.thinking, levels).to_string() }));
        }
        let flow = |p: &Prefs| p.team == "workflow";
        if flow(ran) != flow(&c.prefs) {
            all.push(("模式", if flow(ran) { "工作流" } else { "需要时派" }.into()));
        }
        all
    }

    /// 打开着的会话另外加的目录；那边的 edith 还不会加的是 None
    pub fn dirs(&self) -> Option<&[String]> {
        self.conv.as_ref()?.prefs.dirs.as_deref()
    }

    /// 给一段会话另外加一个目录；选的时候可能已经换到别的会话了
    pub fn add_dir(&mut self, id: &str, dir: String) {
        let Some(mut all) = self.conv.as_ref().filter(|c| c.id == id).and_then(|c| c.prefs.dirs.clone()) else { return };
        if !all.contains(&dir) {
            all.push(dir);
            self.save(id.to_string(), "dirs", json!(all));
        }
    }

    pub fn drop_dir(&mut self, i: usize) {
        let Some(c) = &self.conv else { return };
        let Some(mut all) = c.prefs.dirs.clone().filter(|all| i < all.len()) else { return };
        all.remove(i);
        self.save(c.id.clone(), "dirs", json!(all));
    }

    /// 打开着的会话里不再问的，每条一句
    pub fn allowed(&self) -> impl Iterator<Item = &str> {
        self.conv.iter().flat_map(|c| &c.prefs.allowed).map(|one| one["text"].as_str().unwrap_or(""))
    }

    /// 收回一条：以后再问
    pub fn unsay(&mut self, i: usize) {
        let Some(c) = self.conv.as_ref().filter(|c| i < c.prefs.allowed.len()) else { return };
        let mut all = c.prefs.allowed.clone();
        all.remove(i);
        self.save(c.id.clone(), "allowed", json!(all));
    }

    // ---------------- 附件 ----------------

    /// 加一个附件。here：大脑就在这台上，文件直接用原来的路径；不然传过去
    pub fn attach_file(&mut self, path: PathBuf, here: bool) -> Result<(), String> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned());
        let meta = std::fs::metadata(&path).map_err(|e| format!("读不了 {name}：{e}"))?;
        let full = path.to_string_lossy().into_owned();
        if self.files.iter().any(|f| f.path.as_deref() == Some(full.as_str())) {
            return Ok(());
        }
        if here {
            self.files.push(Attachment::there(full));
            return Ok(());
        }
        if meta.is_dir() {
            return Err("别的机器上不能附整个文件夹".into());
        }
        self.upload(name, path, false)
    }

    /// 内存里的（粘贴的图）：先存在 dir 里（退出了也接得上），总是传过去
    pub fn attach_bytes(&mut self, name: &str, bytes: Vec<u8>, dir: &Path) -> Result<(), String> {
        crate::opener::sweep(dir, 30);
        let at = dir.join(proto::new_id());
        let path = at.join(name);
        std::fs::create_dir_all(&at).and_then(|_| std::fs::write(&path, bytes)).map_err(|e| format!("存不下：{e}"))?;
        self.upload(name.to_string(), path, true)
    }

    fn upload(&mut self, name: String, from: PathBuf, pasted: bool) -> Result<(), String> {
        let mut f = Attachment { id: proto::new_id(), name, from, pasted, ..Attachment::default() };
        f.resume();
        let id = f.id.clone();
        self.files.push(f);
        self.put(&id)
    }

    /// 走开了：这段挂着的附件交出去，没传完的在后面接着传
    pub fn stow(&mut self) -> Vec<Attachment> {
        self.tow.extend(self.files.iter().filter(|f| f.path.is_none()).cloned());
        std::mem::take(&mut self.files)
    }

    /// 回来了：挂上。后面传着的那份传得更多
    pub fn unstow(&mut self, files: Vec<Attachment>) {
        let mine = |f: Attachment| self.tow.iter().position(|t| t.id == f.id).map(|i| self.tow.remove(i)).unwrap_or(f);
        self.files = files.into_iter().map(mine).collect();
        self.put_on();
    }

    /// 没传完的都接着传
    pub fn put_on(&mut self) {
        let asked: HashSet<String> = self.pending.values().filter_map(|req| if let Req::Put { file, .. } = req { Some(file.clone()) } else { None }).collect();
        let all = self.files.iter_mut().chain(&mut self.aside).chain(&mut self.tow);
        let left: Vec<String> = all.filter(|f| f.path.is_none() && !asked.contains(&f.id)).map(|f| {
            f.resume();
            f.id.clone()
        }).collect();
        self.refused = left.iter().filter_map(|id| self.put(id).err()).next().or(self.refused.take());
    }

    /// 传下一块；回话到了再传再下一块。还没连上的先放着，连上了 begin 会接着传
    fn put(&mut self, id: &str) -> Result<(), String> {
        if !self.ready {
            return Ok(());
        }
        // 传着的时候可能翻去助手那页、别的会话了，也可能翻回来了
        let at = |list: &Vec<Attachment>| list.iter().position(|f| f.id == id);
        let Some((list, i)) = [&mut self.files, &mut self.aside, &mut self.tow].into_iter().find_map(|list| at(list).map(|i| (list, i))) else { return Ok(()) };
        let (params, len) = list[i].next(&self.pace).map_err(|e| format!("读不了 {}：{e}", list.remove(i).name))?;
        self.request("files.put", params, Req::Put { file: id.to_string(), len, t: Instant::now() });
        Ok(())
    }

    /// 要去别的机器、要关窗口了，还没传完的
    pub fn undone(&self) -> Vec<Attachment> {
        self.files.iter().chain(&self.aside).chain(&self.tow).filter(|f| f.path.is_none()).cloned().collect()
    }

    /// 这个附件在传（没传成的就不在了）
    pub fn carries(&self, id: &str) -> bool {
        self.files.iter().chain(&self.aside).chain(&self.tow).any(|f| f.id == id)
    }

    // ---------------- 人走开了，在后面接着做（haul.rs） ----------------

    /// 走开了也得做完的：按了发送没交到的、答了没收下的、改了没存上的、没取完的
    pub fn owes(&self) -> bool {
        let asked = |req: &Req| match req {
            Req::First(_) | Req::Settle(_) | Req::Branch(_) | Req::Ready(_) | Req::Sense(_) => true,
            Req::Prefs { sent, .. } => !sent.is_empty(),
            _ => false,
        };
        self.fetch.is_some() || self.fetched.is_some() || !(self.held.is_empty() && self.after.is_empty() && self.given.is_empty() && self.unsaved.is_empty()) || self.pending.values().any(asked)
    }

    /// 人走开了：打开着的放下，只剩没做完的。files 是没传完的附件
    pub fn leave_behind(&mut self, files: Vec<Attachment>) {
        (self.conv, self.tow) = (None, files);
        (self.files, self.aside) = (Vec::new(), Vec::new());
    }

    /// 人又回到这里了：后面那个手上没做完的拿过来，先说的在前
    pub fn take_up(&mut self, mut old: Brain) {
        old.reclaim(true);
        self.held.splice(0..0, old.held);
        self.after.splice(0..0, old.after);
        self.unsaved.splice(0..0, old.unsaved);
        self.unsaid.append(&mut old.unsaid);
        old.tow.retain(|f| !self.carries(&f.id));
        self.tow.append(&mut old.tow);
        self.take_fetch(old.fetch);
        if self.ready {
            self.go_ahead(); // 正等着答的，这里也摆着
        } else {
            self.given.splice(0..0, old.given);
        }
    }

    /// 连着了，攒着的都接着做
    fn go_ahead(&mut self) {
        // 断着时改的先存：收回了「都行」的，排着的话再说就得问了
        let ids: HashSet<String> = self.unsaved.iter().map(|c| c.id.clone()).collect();
        ids.iter().for_each(|id| self.ask_prefs(id));
        self.put_on();
        // 断开时正在开的几段：到底开没开成，拿同一个编号再来一遍就知道，开过了的大脑不会开两遍
        std::mem::take(&mut self.held).into_iter().for_each(|f| self.send_off(f));
        // 断开时没应的几句也是；换成了旧的大脑，问不出说没说过的还回来
        if !self.once {
            let doubt = self.after.extract_if(.., |l| l.again).collect();
            self.bounce(doubt);
        }
        let waiting: Vec<String> = self.after.iter().map(|l| l.id.clone()).collect();
        waiting.iter().for_each(|id| self.go_on(id));
    }

    // ---------------- 改了重发、切分支 ----------------

    /// 打开着的会话里的第几条（画着的）能不能改了重发：存好的、没在干活
    pub fn editable(&self, m: &Msg) -> bool {
        self.modern() && self.connected() && m.user && m.index.is_some() && !self.generating()
    }

    /// 从历史第 at 条分开（原来的留着），发改好的
    pub fn resend(&mut self, at: usize, text: String) -> bool {
        let Some(say) = self.ready(text) else { return false };
        let Some(id) = self.current().map(str::to_string).filter(|_| !self.generating()) else { return false };
        self.files.clear();
        self.put_line(id, say, Some(at));
        true
    }

    /// 原样再发一次第 at 条
    pub fn retry(&mut self, at: usize) {
        let Some(conv) = self.conv.as_ref().filter(|_| !self.generating()) else { return };
        let Some(m) = conv.history.iter().find(|m| m.index == Some(at)) else { return };
        let (id, say) = (conv.id.clone(), Say { text: m.text().to_string(), files: m.files.clone(), later: false, at: Instant::now() });
        self.put_line(id, say, Some(at));
    }

    /// 从画着的第 mi 条（一条回答）另开一段要抄多少条历史：后面没有话了就是全部（None）。正在写的、后面那句还没存好的不行
    pub fn cut(&self, mi: usize) -> Option<Option<usize>> {
        let (msgs, live) = self.messages();
        if !self.modern() || !self.connected() || mi >= live || msgs[mi].user {
            return None;
        }
        match msgs[mi + 1..].iter().find(|m| m.user) {
            Some(next) => next.index.map(Some),
            None => (!self.generating()).then_some(None),
        }
    }

    /// 到这条回答为止抄成新的一段，这段不动；选过的模型、权限也带过去
    pub fn part(&mut self, mi: usize) {
        let (Some(keep), Some(conv)) = (self.cut(mi), &self.conv) else { return };
        let mut prefs = json!({});
        let p = &conv.prefs;
        for (key, value, usual) in [("mode", &p.mode, self.usual.as_str()), ("thinking", &p.thinking, ""), ("engine", &p.engine, ""), ("team", &p.team, "default")] {
            if !value.is_empty() && value != usual {
                prefs[key] = json!(value);
            }
        }
        if let Some(dirs) = p.dirs.as_ref().filter(|dirs| !dirs.is_empty()) {
            prefs["dirs"] = json!(dirs);
        }
        let title = self.summaries.iter().find(|s| s.id == conv.id).map(|s| s.title.clone()).unwrap_or_default();
        let msgs = self.messages().0;
        let end = msgs.iter().skip(mi).position(|m| m.user).map_or(msgs.len(), |n| mi + n);
        let offer = self.next_by(end).map(|o| o.0.to_string());
        let mut params = json!({ "id": conv.id });
        if let Some(keep) = keep {
            params["keep"] = json!(keep);
        }
        self.order("sessions.fork", params, Req::Part { title, prefs, offer });
    }

    /// 切到第 at 条那里的前一支 / 后一支
    pub fn switch(&mut self, at: usize, step: isize) {
        let Some(conv) = self.conv.as_ref().filter(|_| !self.generating()) else { return };
        let Some(fork) = conv.forks.iter().find(|f| f.at == at) else { return };
        let Some(Some(branch)) = fork.index.checked_add_signed(step).and_then(|i| fork.choices.get(i)) else { return };
        let (id, branch) = (conv.id.clone(), branch.clone());
        self.order("sessions.select", json!({ "id": id, "branch": branch }), Req::Select { id });
    }

    /// 刚分出去、新的那句还没发成：第几条那里（能切回去）
    pub fn dangling(&self) -> Option<usize> {
        let conv = self.conv.as_ref().filter(|c| c.loaded && !self.generating() && !c.forks.is_empty())?;
        let last = conv.history.iter().filter_map(|m| m.index).max();
        conv.forks.iter().map(|f| f.at).find(|at| last.is_none_or(|last| *at > last))
    }

    /// 最后一轮出错停下了：是哪句话（第几条）、已经做了一些没有、该去改的模型（第几个）
    pub fn failed(&self) -> Option<(usize, bool, Option<usize>)> {
        let conv = self.conv.as_ref().filter(|c| c.loaded && self.connected() && !self.generating())?;
        let last = conv.history.last()?;
        // 最后一句是你的、又没在干：大脑收下了还没轮到就没了
        if last.user {
            return Some((last.index?, true, None));
        }
        let Some(Block::Note(why)) = last.blocks.last().filter(|b| matches!(b, Block::Note(t) if t.starts_with(FAILED) || t.starts_with("EDITH 中途退出") || t.contains("没收完"))) else { return None };
        let at = conv.history.iter().rev().find(|m| m.user)?.index?;
        let begun = last.blocks.iter().any(|b| matches!(b, Block::Text(_) | Block::Tool(_)));
        // 密钥、名字、地址不对的，再试也一样：先去改
        let why = why.lines().next().unwrap_or("");
        let set = ["密钥", "没有这个模型", "接口地址"].iter().any(|w| why.contains(w));
        let model = self.model_of(&conv.prefs.engine).filter(|_| set && self.manage).and_then(|m| self.models.iter().position(|o| o.id == m.id));
        Some((at, begun, model))
    }

    /// 上一轮不是做不成，是 EDITH 半路没了：开着「自动继续」的自己接上
    pub fn broke_off(&self) -> bool {
        let last = self.conv.as_ref().and_then(|c| c.history.last()?.blocks.last());
        self.auto.is_some() && matches!(last, Some(Block::Note(why)) if why.trim_start_matches(FAILED).starts_with("EDITH 中途退出"))
    }

    /// 第 at 句说过几遍（改了重发、再试的都算）
    pub fn tries(&self, at: usize) -> usize {
        self.conv.iter().flat_map(|c| &c.forks).find(|f| f.at == at).map_or(1, Fork::count)
    }

    fn reload(&mut self, id: &str) {
        self.fetch(id);
        self.request("agents.list", json!({ "session": id }), Req::Agents { id: id.to_string() });
    }

    pub fn new_conversation(&mut self) {
        self.start_blank(proto::new_id(), None);
    }

    /// 回到走开了的那段新对话
    pub fn blank_again(&mut self, b: &Blank) {
        self.start_blank(b.id.clone(), b.parent.clone());
    }

    fn start_blank(&mut self, id: String, under: Option<String>) {
        self.conv = Some(Conv { under, ..Conv::new(id.clone(), true) });
        self.hint.clear();
        self.agents.clear();
        self.changes.clear();
        self.diff = None;
        self.timeline += 1;
        self.mark(Changed::Reset);
        self.settings(&id);
    }

    /// 在这段会话下面新开一段
    pub fn new_under(&mut self, parent: &str) {
        self.start_blank(proto::new_id(), Some(parent.to_string()));
    }

    /// 在 parent 下面另开一段做这件事，打开着的还是原来那段。模型空着是默认的；没开成的报在 lost
    pub fn spawn(&mut self, parent: &str, text: &str, engine: &str) -> String {
        let id = proto::new_id();
        let say = Say { text: text.into(), files: Vec::new(), later: true, at: Instant::now() };
        let prefs = Some(Prefs { engine: engine.into(), ..Prefs::default() });
        self.send_off(First { id: id.clone(), parent: Some(parent.into()), say, prefs, kid: true, again: false });
        id
    }

    fn send_off(&mut self, f: First) {
        if !self.ready {
            return self.held.push(f);
        }
        // 等着的时候又改了选的：照现在的
        let now = self.conv.as_ref().filter(|c| c.id == f.id && c.known).map(|c| c.prefs.clone());
        let Some(prefs) = now.or(f.prefs.clone()) else {
            return self.request("sessions.prefs", json!({ "id": f.id }), Req::Settle(f));
        };
        let mut params = json!({ "id": f.id, "cwd": self.workspace, "first": self.spoken(&f.say, &prefs) });
        if let Some(parent) = &f.parent {
            params["parent"] = json!(parent);
        }
        if let Some(c) = self.conv.as_mut().filter(|c| c.id == f.id) {
            c.ran = Some(prefs.clone());
        }
        self.request("sessions.create", params, Req::First(First { prefs: Some(prefs), ..f }));
    }

    /// 人自己新开的一段，第一句还没交到：开在哪段下面
    fn unborn(&self, id: &str) -> Option<Option<String>> {
        let sent = self.pending.values().filter_map(|req| if let Req::First(f) | Req::Settle(f) = req { Some(f) } else { None });
        sent.chain(&self.held).find(|f| f.id == id && !f.kid).map(|f| f.parent.clone())
    }

    /// 这段的第一句交过去了没回音，或者等着连上再交
    fn starting(&self, id: &str) -> bool {
        let sent = self.pending.values().any(|req| matches!(req, Req::First(f) | Req::Settle(f) if f.id == id));
        sent || self.held(id)
    }

    /// 点了「开始」、按了发送正好断开，等连上了再开的
    pub fn held(&self, id: &str) -> bool {
        self.held.iter().any(|f| f.id == id)
    }

    /// 打开着的这段有话在等连上
    pub fn holding(&self) -> bool {
        let left = |id| self.after.iter().any(|l| l.id == id) || self.given.iter().any(|g| g.card.session() == id);
        self.current().is_some_and(|id| self.held(id) || !self.ready && left(id))
    }

    /// 不等了：打开着的这段的那几句还给输入框，答了的几件重新摆出来
    pub fn recall(&mut self) {
        let Some(id) = self.current().map(str::to_string) else { return };
        let given: Vec<Given> = self.given.extract_if(.., |g| g.card.session() == id).collect();
        for g in given.into_iter().rev() {
            match g.card {
                Card::Nod(a) => self.approvals.insert(0, a),
                Card::Ask(q) => self.questions.insert(0, q),
            }
        }
        let says = self.held.extract_if(.., |f| f.id == id).map(|f| f.say);
        let says = says.chain(self.after.extract_if(.., |l| l.id == id).map(|l| l.say)).collect();
        self.give_all(says);
    }

    /// 交过去没应的收回来，连上了再交。全部，或者只收等了好一会儿的（要走了：刚交的多半到了，不留第二份）
    fn reclaim(&mut self, all: bool) {
        let late = |say: &Say| all || say.at.elapsed() >= LATE;
        // 改了的存没存上不知道：连上了再送一回，后来又改的在它后面
        let sent = self.pending.values_mut().filter(|_| all).filter_map(|req| if let Req::Prefs { sent, .. } = req { Some(std::mem::take(sent)) } else { None });
        self.unsaved.splice(0..0, sent.flatten().collect::<Vec<_>>());
        let mut left: Vec<(u64, Req)> = self.pending.extract_if(|_, req| match req {
            Req::First(f) | Req::Settle(f) => late(&f.say),
            Req::Branch(l) | Req::Ready(l) | Req::Sense(l) => late(&l.say),
            _ => false,
        }).collect();
        left.sort_by_key(|l| l.0);
        let (mut lines, mut back) = (Vec::new(), Vec::new());
        for (_, req) in left {
            match req {
                Req::First(f) => self.held.push(First { again: true, ..f }),
                Req::Settle(f) => self.held.push(f),
                Req::Ready(l) => lines.push(l),
                Req::Sense(l) if self.once => lines.push(Word { again: true, ..l }),
                Req::Branch(l) | Req::Sense(l) => back.push(l),
                _ => {}
            }
        }
        lines.append(&mut self.after);
        self.after = lines;
        self.bounce(back);
    }

    /// 要走了（换地方、退出），没交成的都不等了：哪几段没开成；打开过又走开了的新对话那几句；别的会话的几句
    pub fn drop_held(&mut self) -> (Vec<String>, Vec<Back>, Vec<(String, Back)>) {
        self.reclaim(false);
        self.recall();
        let (kids, own): (Vec<First>, Vec<First>) = self.held.drain(..).partition(|f| f.kid);
        let mut said: Vec<Back> = Vec::new();
        for f in own {
            said.push(f.say.back());
            said.extend(self.after.extract_if(.., |l| l.id == f.id).map(|l| l.say.back()));
        }
        let rest = self.after.drain(..).map(|l| (l.id, l.say.back())).chain(std::mem::take(&mut self.unsaid)).collect();
        (kids.into_iter().map(|f| f.id).collect(), said, rest)
    }

    /// 打开着的会话在哪段下面
    pub fn parent(&self) -> Option<&str> {
        let conv = self.conv.as_ref()?;
        conv.under.as_deref().or_else(|| self.summaries.iter().find(|s| s.id == conv.id)?.parent.as_deref())
    }

    /// 能发的一句；空的、附件没传完就不能
    fn ready(&mut self, text: String) -> Option<Say> {
        if text.trim().is_empty() && self.files.is_empty() {
            return None;
        }
        if self.files.iter().any(|f| f.path.is_none()) {
            self.status = "附件还没传完".into();
            return None;
        }
        Some(Say::new(text, &self.files))
    }

    /// 打开着的是还没说过话的：走开以后还要往里发，凭这个
    pub fn blank_here(&mut self) -> Option<Blank> {
        if self.conv.is_none() {
            self.new_conversation(); // 一打开的那页还没有编号
        }
        let conv = self.conv.as_ref().filter(|c| c.blank)?;
        Some(Blank { id: conv.id.clone(), parent: conv.under.clone() })
    }

    /// 走开以前按了发送的，附件传完了：发到那段（id，或者那段新对话）
    /// 选过什么那边记着，会先问
    pub fn send_there(&mut self, id: &str, blank: Option<Blank>, text: String, files: &[Attachment], later: bool) {
        let say = Say { later, ..Say::new(text, files) };
        match blank {
            Some(b) if !self.starting(&b.id) => self.send_off(First { id: b.id, parent: b.parent, say, prefs: None, kid: false, again: false }),
            Some(b) => self.put_line(b.id, say, None),
            None => self.put_line(id.into(), say, None),
        }
    }

    /// 按了发送、还没交到的：断着排着的，交出去好一会儿没应的；答了还没收下的
    pub fn unsent(&self) -> Vec<String> {
        self.owing().into_iter().map(|o| o.1).collect()
    }

    /// 同上，各是哪段会话的
    pub fn owing(&self) -> Vec<(String, String)> {
        // 从卡片另开的：在开它的那段里看
        fn first(f: &First) -> (&String, &Say) {
            (f.parent.as_ref().filter(|_| f.kid).unwrap_or(&f.id), &f.say)
        }
        let late = self.pending.values().filter_map(|req| match req {
            Req::First(f) | Req::Settle(f) => Some(first(f)),
            Req::Branch(l) | Req::Ready(l) | Req::Sense(l) => Some((&l.id, &l.say)),
            _ => None,
        });
        let late = late.filter(|(_, say)| say.at.elapsed() >= LATE);
        let says = late.chain(self.held.iter().map(first)).chain(self.after.iter().map(|l| (&l.id, &l.say))).map(|(id, say)| (id.clone(), say.text.clone()));
        says.chain(self.given.iter().filter(|g| !self.ready || g.at.elapsed() >= LATE).map(|g| (g.card.session().to_string(), g.shown.clone()))).collect()
    }

    /// 打开着的会话还没轮到的几句
    pub fn waiting(&self) -> &[Waiting] {
        let id = self.current().unwrap_or("");
        self.summaries.iter().find(|s| s.id == id).map_or(&[], |s| &s.waiting)
    }

    fn waiting_of(&mut self, id: &str) -> Option<&mut Vec<Waiting>> {
        self.summaries.iter_mut().find(|s| s.id == id).map(|s| &mut s.waiting)
    }

    /// 打开着的这段发出去了、那边还没应的几句，先说的在前
    fn sending(&self) -> Vec<&Say> {
        let here = |id: &str| self.current() == Some(id);
        let mut says: Vec<(&u64, &Say)> = self.pending.iter().filter_map(|(id, req)| match req {
            Req::First(f) | Req::Settle(f) if !f.kid && here(&f.id) => Some((id, &f.say)),
            Req::Branch(l) | Req::Ready(l) | Req::Sense(l) if here(&l.id) => Some((id, &l.say)),
            _ => None,
        }).collect();
        says.sort_by_key(|s| s.0);
        let held = self.held.iter().filter(|f| here(&f.id)).map(|f| &f.say);
        says.into_iter().map(|s| s.1).chain(held).chain(self.after.iter().filter(|l| here(&l.id)).map(|l| &l.say)).collect()
    }

    /// 发出去好一会儿没应的：线多半僵住了。空的带着还要等多久再看
    pub fn stuck(&self) -> Result<Vec<&str>, Option<Instant>> {
        let given = self.given.iter().filter(|g| self.current() == Some(g.card.session())).map(|g| (g.at, g.shown.as_str()));
        let all: Vec<(Instant, &str)> = given.chain(self.sending().into_iter().map(|s| (s.at, s.text.as_str()))).collect();
        let due = all.first().map(|s| s.0 + LATE);
        if due.is_none_or(|at| at > Instant::now() && !self.holding()) {
            return Err(due);
        }
        Ok(all.into_iter().map(|s| s.1).collect())
    }

    /// 撤回没轮到的一句：真拿掉了，话才还回输入框
    pub fn unqueue(&mut self, i: usize) {
        let Some(word) = self.waiting().get(i).cloned().filter(|w| !w.item.is_empty()) else { return };
        let Some(id) = self.current().map(str::to_string) else { return };
        self.order("sessions.dequeue", json!({ "id": id, "turn": word.item }), Req::Unqueue { text: word.text });
    }

    /// 这段删掉了（这里删的，或者这个程序别的窗口里删的）
    pub fn gone(&mut self, id: &str) {
        self.summaries.retain(|s| s.id != id);
        self.unseen.remove(id);
        self.approvals.retain(|a| a.session != id);
        self.questions.retain(|q| q.session != id);
        self.given.retain(|g| g.card.session() != id);
        self.unsaved.retain(|c| c.id != id);
        self.live.remove(id);
        if self.current() == Some(id) {
            self.conv = None;
            self.agents.clear();
            self.changes.clear();
            self.hint.clear();
            self.timeline += 1;
            self.mark(Changed::Reset);
        }
        self.list();
        self.list_others();
    }

    /// 发一句；断着的先排着，连上了自己交
    pub fn send(&mut self, text: String, later: bool) -> bool {
        let Some(say) = self.ready(text) else { return false };
        let say = Say { later, ..say };
        self.files.clear();
        if self.conv.is_none() {
            self.new_conversation();
        }
        if self.ready {
            self.status.clear();
        }
        let conv = self.conv.as_ref().unwrap();
        let id = conv.id.clone();
        if conv.blank && !self.starting(&id) {
            let parent = conv.under.clone();
            self.send_off(First { id, parent, say, prefs: None, kid: false, again: false });
        } else {
            self.put_line(id, say, None);
        }
        true
    }

    fn put_line(&mut self, id: String, say: Say, at: Option<usize>) {
        self.after.push(Word { id: id.clone(), say, at, once: proto::new_id(), again: false });
        self.go_on(&id);
    }

    /// 这段等着的下一句：前一句应了才交
    fn go_on(&mut self, id: &str) {
        let asked = |req: &Req| matches!(req, Req::Branch(l) | Req::Ready(l) | Req::Sense(l) if l.id == id);
        if !self.ready || self.starting(id) || self.pending.values().any(asked) {
            return;
        }
        if let Some(i) = self.after.iter().position(|l| l.id == id) {
            let l = self.after.remove(i);
            self.sense(l);
        }
    }

    /// 打开着的还没说过话：先在那头建出来
    fn create(&mut self, req: Req) {
        let conv = self.conv.as_ref().unwrap();
        let mut params = json!({ "id": conv.id, "cwd": self.workspace });
        if let Some(parent) = &conv.under {
            params["parent"] = json!(parent);
        }
        self.request("sessions.create", params, req);
    }

    /// 给打开着的这段定时（text 是「/loop …」）：没说过话的先建出来，建好了记在 timed
    pub fn time(&mut self, text: String) {
        if self.conv.is_none() {
            self.new_conversation();
        }
        let conv = self.conv.as_ref().unwrap();
        let id = conv.id.clone();
        if conv.blank { self.create(Req::Made { id, text }) } else { self.timed = Some((id, text)) }
    }

    fn sense(&mut self, l: Word) {
        match self.conv.as_ref().filter(|c| c.id == l.id && c.known).map(|c| c.prefs.clone()) {
            Some(prefs) => self.speak(l, &prefs),
            None => self.request("sessions.prefs", json!({ "id": l.id }), Req::Ready(l)),
        }
    }

    fn speak(&mut self, l: Word, p: &Prefs) {
        if let Some(at) = l.at.filter(|_| !self.once) {
            return self.request("sessions.branch", json!({ "id": l.id, "at": at }), Req::Branch(l));
        }
        let going = self.live.contains_key(&l.id);
        if let Some(c) = self.conv.as_mut().filter(|c| c.id == l.id && !going) {
            c.ran = Some(p.clone());
        }
        let mut params = self.spoken(&l.say, p);
        params["session"] = json!(l.id);
        params["once"] = json!(l.once);
        if let Some(at) = l.at {
            params["at"] = json!(at);
        }
        self.request("sense", params, Req::Sense(l));
    }

    /// 一句话怎么交
    fn spoken(&self, say: &Say, p: &Prefs) -> Value {
        // interject：闲着就开始一轮，正在干就补充进这一轮
        let mut params = json!({ "text": with_files(&say.text, &say.files), "kind": "user", "urgency": if say.later { "queue" } else { "interject" } });
        let images: Vec<&String> = say.files.iter().filter(|f| is_image(f)).collect();
        if !images.is_empty() {
            params["images"] = json!(images);
        }
        let thinking = if self.models.is_empty() || self.model_of(&p.engine).is_some_and(|m| m.levels.contains(&p.thinking)) { p.thinking.as_str() } else { "" };
        for (key, value) in [("mode", p.mode.as_str()), ("thinking", thinking), ("engine", &p.engine), ("team", &p.team)] {
            if !value.is_empty() {
                params[key] = json!(value);
            }
        }
        if self.completes {
            params["commands"] = json!(true);
        }
        params
    }

    // ---------------- 模型设置 ----------------

    /// 菜单里叫什么：一个服务下好几个模型时名字都是服务的，带上模型名才分得清
    pub fn model_name(&self, m: &Model) -> String {
        let same = self.models.iter().filter(|other| other.title == m.title).count() > 1;
        if same && !m.name.is_empty() && m.name != m.title { format!("{} · {}", m.name, m.title) } else { m.title.clone() }
    }

    pub fn look_models(&mut self) {
        self.request("models.list", json!({ "details": true }), Req::Models);
    }

    /// 打开了模型菜单：那边知道看过了，顺便问各家有没有又出新的（有会报模型表变了）
    pub fn glance(&mut self) {
        self.glanced = true;
        self.request("models.list", json!({ "details": true, "look": true }), Req::Look);
    }

    /// 有没看过的新模型
    pub fn news(&self) -> bool {
        !self.glanced && self.models.iter().any(|m| m.fresh)
    }

    /// 存一个（给了 id 是改）。密钥空着就用那边存着的
    pub fn save_model(&mut self, id: Option<&str>, url: &str, key: &str, model: &str, title: &str, secret: &str, tune: Value) {
        let mut params = json!({ "baseURL": url, "model": model, "title": title, "secret": secret });
        for (name, value) in [("id", id.unwrap_or("")), ("apiKey", key)] {
            if !value.is_empty() {
                params[name] = json!(value);
            }
        }
        params.as_object_mut().unwrap().extend(tune.as_object().cloned().unwrap_or_default());
        self.ask_models("models.save", params, Req::SaveModel);
    }

    /// 一家服务一起存：改的哪家（接口地址、密钥叫什么；没有是新接）、地址、密钥（空着不换）、要用的几个模型（空的是不要这家了）
    pub fn save_service(&mut self, from: Option<(&str, &str)>, url: &str, key: &str, secret: &str, names: &[String]) {
        if self.off.is_some() {
            let mut params = json!({ "baseURL": url, "apiKey": key, "secret": secret, "models": names });
            if let Some((url, secret)) = from {
                params["from"] = json!({ "baseURL": url, "secret": secret });
            }
            self.ask_models("models.service", params, Req::SaveModel);
            return;
        }
        // 旧的 edith：一个一个来
        let mine = |m: &&Model| from.is_some_and(|(url, secret)| m.url == url && m.secret == secret);
        let had: Vec<Model> = self.models.iter().filter(mine).cloned().collect();
        let moved = !key.is_empty() || from.is_some_and(|(was, _)| was != url);
        for m in had.iter().filter(|m| !names.contains(&m.name)) {
            self.ask_models("models.remove", json!({ "id": m.id }), Req::SaveModel);
        }
        for m in had.iter().filter(|m| moved && names.contains(&m.name)) {
            self.save_model(Some(&m.id), url, key, &m.name, &m.title, "", json!({}));
        }
        for name in names.iter().filter(|name| !had.iter().any(|m| m.name == **name)) {
            self.save_model(None, url, key, name, "", from.map_or(secret, |f| f.1), json!({}));
        }
        self.saved |= !self.waiting && self.connected(); // 什么都没变
    }

    /// 整家打开、关掉
    pub fn switch_service(&mut self, url: &str, secret: &str, on: bool) {
        self.ask_models("models.switch", json!({ "baseURL": url, "secret": secret, "on": on }), Req::SetModel);
    }

    pub fn default_model(&mut self, id: &str) {
        self.ask_models("models.default", json!({ "id": id }), Req::SetModel);
    }

    /// 额度用完时换一个（switch）还是等（wait）
    pub fn set_fallback(&mut self, mode: &str) {
        self.ask_models("models.fallback", json!({ "mode": mode }), Req::SetModel);
    }

    /// 子智能体用哪个
    pub fn set_staff(&mut self, id: &str) {
        self.ask_models("models.agents", json!({ "id": id }), Req::SetModel);
    }

    /// 可不可以自动换到这个
    pub fn let_auto(&mut self, id: &str, on: bool) {
        self.ask_models("models.fallback", json!({ "id": id, "auto": on }), Req::SetModel);
    }

    /// 打开着的这段在等额度、等网
    pub fn resting(&self) -> Option<Rest> {
        self.live.get(self.current()?)?.resting
    }

    /// 打开着的这段派出去的里面真在做、真在等的几个：又往下派了、只是等着它们的不算
    pub fn hands(&self) -> usize {
        let leads = |a: &Rec| self.agents.iter().any(|k| k.running() && k.parent.as_ref() == Some(&a.id));
        self.agents.iter().filter(|a| a.running() && !leads(a)).count()
    }

    /// 打开着的这段派出去的，在等额度、等网、等服务的有几个
    pub fn team_resting(&self) -> Option<(usize, Rest)> {
        crate::usage::foremost(self.agents.iter().filter_map(|a| a.rest))
    }

    /// 等额度、等网的现在就再试（派出去的也是）
    pub fn retry_now(&mut self) {
        if let Some(id) = self.current().map(str::to_string) {
            self.order("sessions.retry", json!({ "id": id }), Req::Other);
        }
    }

    /// 只叫派出去的这一个再试
    pub fn retry_agent(&mut self, agent: &str) {
        if let Some(id) = self.current().map(str::to_string) {
            self.order("sessions.retry", json!({ "id": id, "agent": agent }), Req::Other);
        }
    }

    /// 问这个接口有哪些模型；没给密钥就用叫 secret 的那把
    pub fn offered_models(&mut self, url: &str, key: &str, secret: &str) {
        self.offered.clear();
        self.asked = (url.to_string(), key.to_string());
        self.ask_models("models.offered", json!({ "baseURL": url, "apiKey": key, "secret": secret }), Req::Offered);
    }

    /// 正在搬（bring.rs）
    pub fn taking(&self) -> bool {
        self.pending.values().any(|req| matches!(req, Req::Take))
    }

    /// 设置里点了要它做的：等着回话；断着、没送出去回 false
    fn ask_models(&mut self, method: &str, params: Value, req: Req) -> bool {
        self.page_error.clear();
        self.waiting = self.order(method, params, req);
        self.waiting
    }

    // ---------------- 工具、记忆 ----------------

    pub fn look_tools(&mut self) {
        self.request("tools.list", json!({}), Req::Tools);
        self.look_secrets();
    }

    pub fn look_secrets(&mut self) {
        self.request("secrets.list", json!({}), Req::Secrets);
    }

    /// 存一个密钥（同名的换掉）、删一个。值只交出去，不回来
    pub fn save_secret(&mut self, name: &str, value: &str) {
        self.ask_models("secrets.set", json!({ "name": name, "value": value }), Req::AddServer);
    }

    pub fn remove_secret(&mut self, name: &str) {
        self.ask_models("secrets.remove", json!({ "name": name }), Req::Change);
    }

    /// 自动收错了，不是密钥：移出去，以后也不收它
    pub fn release_secret(&mut self, name: &str) {
        self.ask_models("secrets.release", json!({ "name": name }), Req::Change);
    }

    /// 大脑那台的数据目录里各样东西占多少（设置 › 通用 › 存储）
    pub fn look_space(&mut self) {
        self.request("space.list", json!({}), Req::Space);
    }

    pub fn clear_space(&mut self, id: &str) {
        self.ask_models("space.clear", json!({ "id": id }), Req::Cleared);
    }

    pub fn look_defs(&mut self) {
        self.request("defs.list", json!({}), Req::Defs);
    }

    /// 别的工具里有什么、把这几样拷过来
    pub fn look_news(&mut self) {
        self.request("import.list", json!({ "quiet": true }), Req::News);
    }

    pub fn look_bring(&mut self) {
        self.page_error.clear();
        self.request("import.list", json!({}), Req::Bring);
    }

    /// 旧对话里有没有明文写着的密钥；挑了的收起来
    pub fn look_sweep(&mut self) {
        self.page_error.clear();
        self.found = None;
        self.request("secrets.scan", json!({}), Req::Scan);
    }

    pub fn sweep(&mut self, ids: Value) {
        self.ask_models("secrets.sweep", json!({ "ids": ids }), Req::Sweep);
    }

    pub fn take_bring(&mut self, ids: Value) {
        self.ask_models("import.take", json!({ "ids": ids }), Req::Take);
    }

    pub fn look_usual(&mut self) {
        self.request("modes.default", json!({}), Req::Usual { new: false });
    }

    pub fn set_usual(&mut self, mode: &str) {
        self.ask_models("modes.default", json!({ "mode": mode }), Req::Usual { new: true });
    }

    pub fn set_auto(&mut self, on: bool) {
        if self.ask_models("modes.default", json!({ "autoContinue": on }), Req::Usual { new: true }) {
            self.auto = Some(on);
        }
    }

    pub fn look_own(&mut self) {
        self.request("prompt.own", json!({}), Req::Own { new: false });
    }

    pub fn set_own(&mut self, text: &str) {
        self.ask_models("prompt.own", json!({ "text": text }), Req::Own { new: true });
    }

    pub fn look_stops(&mut self) {
        self.request("prompt.stops", json!({}), Req::Stops { new: false });
    }

    pub fn set_stop(&mut self, key: &str, on: bool) {
        self.ask_models("prompt.stops", json!({ "key": key, "on": on }), Req::Stops { new: true });
    }

    /// 打开着的这段没选过权限的话，跟着新的默认走
    pub fn reask(&mut self) {
        if let Some(id) = self.current().map(str::to_string) {
            self.settings(&id);
        }
    }

    pub fn read_def(&mut self, made: Made, name: &str) {
        self.ask_models("defs.get", json!({ "kind": kind(made), "name": name }), Req::Def);
    }

    /// 存一个；old 空的是新加的。第三项：子智能体是能用的工具，命令是参数写什么，技能没有
    pub fn save_def(&mut self, made: Made, old: &str, [name, about, more, body]: [&str; 4]) {
        let key = if made == Made::Command { "hint" } else { "tools" };
        let more = if made == Made::Skill { Value::Null } else { json!(more) };
        self.ask_models("defs.save", json!({ "kind": kind(made), "old": old, "name": name, "description": about, key: more, "body": body }), Req::SaveDef { gone: false });
    }

    pub fn remove_def(&mut self, made: Made, name: &str) {
        self.ask_models("defs.remove", json!({ "kind": kind(made), "name": name }), Req::SaveDef { gone: true });
    }

    /// 加一个，或者改 old
    pub fn add_server(&mut self, old: &str, name: &str, what: &str) {
        self.checked.remove(old);
        let (method, params) = match old {
            "" => ("mcp.add", json!({ "name": name, "what": what })),
            _ => ("mcp.edit", json!({ "old": old, "name": name, "what": what })),
        };
        self.ask_models(method, params, Req::AddServer);
    }

    pub fn check_server(&mut self, name: &str) {
        if self.order("mcp.check", json!({ "name": name }), Req::Check { name: name.to_string() }) {
            self.checked.insert(name.to_string(), None);
        }
    }

    /// 登录：网页在这台打开、跳回这台，换令牌在大脑那边
    pub fn sign_in(&mut self, name: &str) {
        match crate::signin::wait() {
            Ok((redirect, rx)) => {
                if self.order("mcp.login", json!({ "name": name, "redirect": redirect }), Req::Login { name: name.to_string() }) {
                    self.checked.insert(name.to_string(), None);
                    self.signing = Some((name.to_string(), rx));
                }
            }
            Err(e) => drop(self.checked.insert(name.to_string(), Some(Err(e.to_string())))),
        }
    }

    pub fn switch_server(&mut self, name: &str, on: bool) {
        self.checked.remove(name);
        self.ask_models("mcp.switch", json!({ "name": name, "on": on }), Req::Change);
    }

    pub fn remove_server(&mut self, name: &str) {
        self.checked.remove(name);
        self.ask_models("mcp.remove", json!({ "name": name }), Req::Change);
    }

    /// 信任它：用它的工具不再一次次问
    pub fn trust_server(&mut self, name: &str, on: bool) {
        self.ask_models("mcp.trust", json!({ "name": name, "on": on }), Req::Change);
    }

    pub fn switch_tools(&mut self, names: Vec<String>, on: bool) {
        let sent = match self.trusts {
            true => self.ask_models("tools.switch", json!({ "names": names, "on": on }), Req::Change),
            false => names.iter().all(|name| self.ask_models("tools.switch", json!({ "name": name, "on": on }), Req::Change)),
        };
        // 马上变，不等回话
        self.tools.iter_mut().filter(|t| sent && names.contains(&t.name)).for_each(|t| t.off = !on);
    }

    /// 记忆页的列表；上一次的还没回来就先等着
    pub fn look_memos(&mut self, query: &str, away: bool) {
        let what = (query.to_string(), away);
        if self.memoing.0.as_ref() == Some(&what) || !self.memoing.1 || !self.connected() {
            return;
        }
        self.memoing = (Some(what.clone()), false);
        self.request("memory.list", json!({ "query": query, "archived": away }), Req::Memos { what });
    }

    /// 列着的就是这一句的；断着时又打了别的字、翻到另一边，列的还是上回的
    pub fn memos_are(&self, query: &str, away: bool) -> bool {
        self.memo_of.as_ref().is_some_and(|of| of.0 == query && of.1 == away)
    }

    /// 列着的是归档的
    pub fn memos_away(&self) -> bool {
        self.memo_of.as_ref().is_some_and(|of| of.1)
    }

    pub fn asking_memos(&self) -> bool {
        !self.memoing.1
    }

    /// 下次要重新问
    pub fn forget_memos(&mut self) {
        self.memoing.0 = None;
    }

    /// 存一条；id 空的是新记的
    pub fn save_memo(&mut self, id: &str, text: &str) {
        let (method, params) = match id {
            "" => ("memory.add", json!({ "text": text })),
            id => ("memory.set", json!({ "id": id, "text": text })),
        };
        self.ask_models(method, params, Req::SaveMemo);
    }

    pub fn pin_memo(&mut self, id: &str, pinned: bool) {
        self.ask_models("memory.set", json!({ "id": id, "pinned": pinned }), Req::Change);
    }

    /// 归档 / 恢复
    pub fn put_memo(&mut self, id: &str, away: bool) {
        self.ask_models("memory.set", json!({ "id": id, "archived": away }), Req::Change);
    }

    pub fn remove_memo(&mut self, id: &str) {
        self.ask_models("memory.remove", json!({ "id": id }), Req::Change);
    }

    /// 给在跑的子智能体补一句
    pub fn tell_agent(&mut self, id: &str, text: &str) {
        if !self.connected() {
            self.told = Some(Err((text.to_string(), LATER.into())));
        }
        self.request("agents.send", json!({ "id": id, "text": text }), Req::Tell { text: text.to_string() });
    }

    /// 补的那句它还没看到：不要了
    pub fn untell_agent(&mut self, id: &str, item: &str) {
        self.order("agents.dequeue", json!({ "id": id, "item": item }), Req::Other);
    }

    // ---------------- 改名、删除、文件改动、读文件 ----------------

    /// 改名、置顶、删掉一段会话
    pub fn manage(&mut self, id: &str, method: &str, params: Value) {
        self.order(method, params, if method == "sessions.remove" { Req::Remove { id: id.to_string() } } else { Req::Rename });
    }

    pub fn rename(&mut self, id: &str, title: &str) {
        self.manage(id, "sessions.rename", json!({ "id": id, "title": title }));
    }

    /// 存档在别处记了一笔：开着的那段重新取
    pub fn reread(&mut self, id: &str) {
        if self.current() == Some(id) {
            self.fetch(id);
        }
    }

    /// 照名字找一个文件在哪
    pub fn seek_file(&mut self, name: &str) {
        self.seeking = Some(name.to_string());
        self.request("files.find", json!({ "query": name.trim_start_matches("./") }), Req::Seek { name: name.to_string() });
    }

    /// 这段会话改过哪些文件
    fn look_changes(&mut self, id: &str) {
        self.changes.clear();
        self.counted = false;
        self.diff = None;
        self.request("changes.list", json!({ "session": id }), Req::Changes { id: id.to_string() });
    }

    /// 在这个目录里的写相对的
    pub fn short<'a>(&self, path: &'a str) -> &'a str {
        let own = self.native(path); // 长短不变
        let rest = own.strip_prefix(self.workspace.as_str()).and_then(|rest| rest.strip_prefix(['/', '\\']));
        rest.map_or(path, |rest| &path[path.len() - rest.len()..])
    }

    /// 那台机器是 Windows
    fn windows(&self) -> bool {
        self.workspace.as_bytes().get(1) == Some(&b':') || self.workspace.starts_with("\\\\")
    }

    /// 照那台机器的写法：Windows 上大脑给的有「/」有「\」，统一了才比得上
    pub fn native(&self, path: &str) -> String {
        if self.windows() { path.replace('/', "\\") } else { path.to_string() }
    }

    /// 问大脑改动时的写法：它按「/」记的
    fn noted(&self, path: &str) -> String {
        if self.windows() { path.replace('\\', "/") } else { path.to_string() }
    }

    /// 给人看的：工作目录里的写相对的，另外加的目录里的从那个目录的名字写起
    pub fn named<'a>(&self, path: &'a str) -> &'a str {
        let short = self.short(path);
        let flat = |s: &str| s.replace('\\', "/"); // 长短不变
        let whole = flat(path);
        let inside = |dir: &String| {
            let dir = flat(dir);
            let rest = whole.strip_prefix(dir.trim_end_matches('/'))?;
            (rest.is_empty() || rest.starts_with('/')).then(|| dir.trim_end_matches('/').rfind('/').map_or(0, |i| i + 1))
        };
        match self.dirs().into_iter().flatten().find_map(inside) {
            Some(at) if short == path => &path[at..],
            _ => short,
        }
    }

    /// 打开着的会话在哪个目录干活
    pub fn root(&self) -> String {
        let of = self.current().and_then(|id| self.summaries.iter().find(|s| s.id == id)).map(|s| s.cwd.clone());
        of.filter(|cwd| !cwd.is_empty()).unwrap_or_else(|| self.workspace.clone())
    }

    /// 这几层目录里有什么：没看过的去看；变过了（stale）就都重新看
    pub fn look_levels(&mut self, dirs: Vec<String>) {
        if !self.connected() {
            return;
        }
        let stale = std::mem::take(&mut self.stale);
        for path in dirs {
            if (stale || !self.levels.contains_key(&path)) && self.leveling.insert(path.clone()) {
                self.request("files.list", json!({ "path": path }), Req::Level { path });
            }
        }
    }

    /// 这一层再看一遍（刚展开）
    pub fn look_again(&mut self, path: &str) {
        if self.connected() && self.levels.contains_key(path) && self.leveling.insert(path.to_string()) {
            self.request("files.list", json!({ "path": path }), Req::Level { path: path.to_string() });
        }
    }

    /// 改了哪些再问一遍；问的时候原来的照旧列着
    pub fn renew_changes(&mut self) {
        if let Some(id) = self.current().map(str::to_string).filter(|_| self.connected()) {
            self.request("changes.list", json!({ "session": id }), Req::Changes { id });
        }
    }

    pub fn look_diff(&mut self, path: &str) {
        self.diff = None;
        if let Some(id) = self.current().map(str::to_string) {
            self.comparing = Some((id.clone(), path.to_string()));
            self.request("changes.diff", json!({ "session": id, "path": self.noted(path) }), Req::Diff { id, path: path.to_string() });
        }
    }

    /// 撤回一个文件的改动；None 是全部。说过分不开的再撤一次：整份换回去
    pub fn revert(&mut self, path: Option<&str>) {
        if let Some(id) = self.current().map(str::to_string) {
            let force = path.is_some_and(|path| self.is_mixed(path));
            if self.order("changes.revert", json!({ "session": id, "path": path.map(|path| self.noted(path)), "force": force }), Req::Revert { id }) {
                self.mixed.retain(|(_, had)| path != Some(had));
            }
        }
    }

    /// 后来别处也改了同一段、撤过一次没撤的
    pub fn is_mixed(&self, path: &str) -> bool {
        self.mixed.iter().any(|(id, had)| self.current() == Some(id) && had == path)
    }

    /// 读大脑那台的一个文件，读完放进 read。断着的先记着，连上了读
    pub fn read_file(&mut self, path: &str) {
        // 正在读的不从头来：在路上的那截会接错
        if !self.reading.contains_key(path) {
            self.reading.insert(path.to_string(), Vec::new());
            self.read_on(path);
        }
    }

    pub fn fetch_on(&mut self) {
        let most = self.pace.0 as u64;
        let Some((path, (offset, limit))) = self.fetch.as_mut().map(|f| (f.path.clone(), f.next(most))) else { return };
        self.request("files.get", json!({ "path": path, "offset": offset, "limit": limit }), Req::Fetch { path, offset, t: Instant::now() });
    }

    fn read_on(&mut self, path: &str) {
        self.read_past(path, 0);
    }

    /// 接着读，中间空过这么多
    fn read_past(&mut self, path: &str, gap: usize) {
        let got = self.reading.get(path).map_or(0, Vec::len);
        let (of, most) = match path.strip_prefix(ENDS) {
            Some(of) if got < film::END => (of, film::END - got),
            Some(of) => (of, usize::MAX),
            None => (path, usize::MAX),
        };
        self.request("files.get", json!({ "path": self.full(of), "offset": got + gap, "limit": self.pace.0.min(most) }), Req::File { path: path.to_string(), t: Instant::now() });
    }

    /// 那台机器上的视频：只要头尾两截，够露出第一张。读完放进 ends
    pub fn read_ends(&mut self, path: &str) {
        self.read_file(&format!("{ENDS}{path}"));
    }

    /// 停下打开着的这段：它自己说完了、只剩派出去的在干的也停
    pub fn stop(&mut self) {
        if self.connected() && self.moving() {
            let id = self.current().unwrap().to_string();
            (self.stopping, self.halting) = (Some(id.clone()), false);
            self.request("sessions.stop", json!({ "id": id }), Req::Stop);
        }
    }

    /// 打开着的这段连下面的子会话都停下
    pub fn stop_all(&mut self) {
        let Some(id) = self.current().map(str::to_string) else { return };
        if self.order("sessions.stop", json!({ "id": id, "kids": true }), Req::Stop) {
            (self.stopping, self.halting) = (Some(id), true);
        }
    }

    /// 打开着的这段点了停、还没停下来
    pub fn stopping(&mut self) -> bool {
        if self.stopping.is_some() && self.stopping.as_deref() == self.current() && !self.moving() && !(self.halting && self.kids_busy() > 0) {
            self.stopping = None;
        }
        self.stopping.is_some() && self.stopping.as_deref() == self.current()
    }

    pub fn stop_agent(&mut self, id: &str) {
        self.order("agents.stop", json!({ "id": id }), Req::Other);
    }

    /// 答打开着的会话里等着的第一件：allow / always / deny
    pub fn answer(&mut self, decision: &str) {
        let Some(id) = self.current().map(str::to_string) else { return };
        let Some(i) = self.approvals.iter().position(|a| a.session == id) else { return };
        let a = self.approvals.remove(i);
        let shown = match decision {
            "allow" => "允许执行",
            "always" => "这个会话里都行",
            _ => "拒绝",
        };
        self.give(Card::Nod(a), json!({ "decision": decision }), shown.into());
    }

    /// 交一件的答案。断着的先记着，它再问起时交
    fn give(&mut self, mut card: Card, answer: Value, shown: String) {
        let request = card.request().take();
        let sent = !request.is_null();
        if let Some(c) = self.conn.as_mut().filter(|_| sent) {
            c.reply(request, Ok(answer.clone()));
        }
        self.given.push(Given { card, answer, shown, at: Instant::now(), sent, old: !sent });
    }

    /// 大脑问起一件：答过了、断在半路的照答；断开前就摆着的接着摆着；新的摆出来，提醒一声
    fn raise(&mut self, mut card: Card, alert: String) {
        if let Some(g) = self.given.iter_mut().find(|g| g.card.same(&card)) {
            (g.sent, g.old, g.at) = (true, false, Instant::now());
            let answer = g.answer.clone();
            if let Some(c) = self.conn.as_mut() {
                c.reply(card.request().take(), Ok(answer));
            }
            return;
        }
        let had = match &card {
            Card::Nod(a) => self.approvals.iter_mut().find(|o| o.same(a)).map(|o| &mut o.request),
            Card::Ask(q) => self.questions.iter_mut().find(|o| o.same(q)).map(|o| &mut o.request),
        };
        if let Some(had) = had {
            *had = card.request().take();
            return;
        }
        let session = card.session().to_string();
        match card {
            Card::Nod(a) => self.approvals.push(a),
            Card::Ask(q) => self.questions.push(q),
        }
        self.alerts.push((session, alert));
    }

    /// 连上好一会儿了大脑也没再问起的：别处答了，或者它不等了
    fn fade(&mut self) {
        self.doubt = None;
        self.approvals.retain(|a| !a.request.is_null());
        self.questions.retain(|q| !q.request.is_null());
        if self.given.extract_if(.., |g| g.old).filter(|g| !g.sent).count() > 0 {
            self.refused = Some("刚才答的没用上：它已经不等这个了".into());
        }
    }

    /// 答打开着的会话里问的：每题一条，空的是没选
    pub fn reply_question(&mut self, answers: Vec<String>) {
        let said: Vec<&str> = answers.iter().map(String::as_str).filter(|a| !a.is_empty()).collect();
        let shown = if said.is_empty() { "跳过".into() } else { said.join(" · ") };
        self.reply(json!({ "answers": answers }), shown);
    }

    /// 给它要的密钥，空的是不给
    pub fn reply_secret(&mut self, value: &str) {
        self.reply(json!({ "value": value }), if value.is_empty() { "不给密钥" } else { "填好的密钥" }.into());
    }

    fn reply(&mut self, answer: Value, shown: String) {
        let Some(id) = self.current().map(str::to_string) else { return };
        let Some(i) = self.questions.iter().position(|q| q.session == id) else { return };
        let q = self.questions.remove(i);
        self.give(Card::Ask(q), answer, shown);
    }

    /// 按内容找会话；上一次的还没回来就先等着（回来了词变了再问）
    pub fn look_inside(&mut self, query: &str) {
        if self.looked.0 == query || !self.looked.1 || !self.connected() {
            return;
        }
        self.looked = (query.to_string(), query.is_empty());
        self.inside.retain(|_| !query.is_empty());
        if !query.is_empty() {
            self.request("sessions.search", json!({ "query": query }), Req::Search { query: query.to_string() });
        }
    }

    pub fn look_commands(&mut self) {
        self.request("commands.list", json!({}), Req::Commands);
    }

    /// 按名字找工作目录里的文件；上一次的还没回来就先等着。同一个词隔几秒再问（可能刚有了新文件）
    pub fn find_files(&mut self, query: &str) {
        let (asked, back, at) = &self.naming;
        if !back || !self.connected() || (asked.as_deref() == Some(query) && at.elapsed().as_secs() < 5) {
            return;
        }
        self.naming = (Some(query.to_string()), false, Instant::now());
        self.request("files.find", json!({ "query": query, "session": self.current() }), Req::Named { query: query.to_string() });
    }

    /// 这个词在会话内容里找完了
    pub fn searched(&self, query: &str) -> bool {
        self.looked.1 && self.looked.0 == query
    }

    /// 在大脑那台上的全路径（回答里的图多半写相对的）
    pub fn full(&self, path: &str) -> String {
        let absolute = path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':');
        self.native(&if absolute { path.to_string() } else { format!("{}/{}", self.workspace.trim_end_matches(['/', '\\']), path.trim_start_matches("./")) })
    }

    // ---------------- 大脑说的 ----------------

    /// 断着时要看的、看到一半断了的：从头再要一遍
    fn look_on(&mut self) {
        let left: Vec<String> = self.reading.keys().cloned().collect();
        left.iter().for_each(|path| self.read_on(path));
        if let Some((_, path)) = self.comparing.take().filter(|c| self.current() == Some(&c.0)) {
            self.look_diff(&path);
        }
        if let Some(name) = self.seeking.take() {
            self.seek_file(&name);
        }
    }

    /// 握完手了：要列表、模型这些。新的大脑收到回话就算（early），老的等它说 initialized
    fn begin(&mut self) {
        if std::mem::replace(&mut self.ready, true) {
            return;
        }
        self.status.clear();
        self.list();
        self.look_models();
        self.look_commands();
        self.request("workspace.branch", json!({}), Req::Git);
        // 断过的：占多少重新问
        if self.space.is_some() {
            self.look_space();
        }
        self.go_ahead();
        // 取到一半断的、断着时点了要取的、要看的
        self.fetch_on();
        self.look_on();
        // 等着你的、答了没送到的几件：它会再问起的
        self.given.iter_mut().for_each(|g| g.old = true);
        if !self.given.is_empty() || !self.approvals.is_empty() || !self.questions.is_empty() {
            self.doubt = Some(Instant::now() + FADE);
        }
        // 断了重连的：打开着的那段重新取。断着的时候又翻走了的不留着，它可能早做完了
        self.live.retain(|id, l| !l.cut || self.conv.as_ref().is_some_and(|c| c.id == *id));
        if let Some(id) = self.conv.as_ref().filter(|c| !c.blank).map(|c| c.id.clone()) {
            self.look_changes(&id);
            self.request("agents.list", json!({ "session": id }), Req::Agents { id: id.clone() });
            self.fetch(&id);
        }
    }

    /// 把收到的都处理掉。断了回 true
    pub fn poll(&mut self) -> bool {
        let mut got = Vec::new();
        while let Some(m) = self.conn.as_mut().and_then(Conn::next) {
            got.push(m);
        }
        if let Some(back) = self.signing.as_ref().filter(|_| self.ready).and_then(|(_, rx)| rx.try_recv().ok()) {
            let (name, _) = self.signing.take().unwrap();
            match back {
                Ok((state, code)) => self.request("mcp.login.finish", json!({ "state": state, "code": code }), Req::LoggedIn { name }),
                Err(e) => drop(self.checked.insert(name, Some(Err(e)))),
            }
        }
        let (mut closed, news) = (false, !got.is_empty());
        for m in got {
            match m {
                Incoming::Reply { id, result } => {
                    let req = self.pending.remove(&id).unwrap_or(Req::Other);
                    self.acts.remove(&id);
                    self.on_reply(req, result);
                }
                Incoming::Request { id, method, params } => self.on_request(id, &method, &params),
                Incoming::Event { method, params } => match method.as_str() {
                    "initialized" => self.begin(),
                    "event" => {
                        self.events += 1;
                        self.on_event(&params);
                    }
                    "approve.cancel" => {
                        let text = |key: &str| params[key].as_str().unwrap_or("").to_string();
                        let (session, call, agent) = (text("session"), text("call"), params["agent"].as_str().map(str::to_string));
                        let this = |a: &Approval| a.session == session && a.call == call && a.agent == agent;
                        self.approvals.retain(|a| !this(a));
                        self.given.retain(|g| !matches!(&g.card, Card::Nod(a) if this(a)));
                    }
                    "question.cancel" | "secret.cancel" => {
                        let this = |q: &Question| params["session"] == q.session.as_str() && params["call"] == q.call.as_str();
                        self.questions.retain(|q| !this(q));
                        self.given.retain(|g| !matches!(&g.card, Card::Ask(q) if this(q)));
                    }
                    _ => {} // shutdown：大脑要退了，接着就断
                },
                Incoming::Closed(why) => {
                    closed = true;
                    self.silent = why == crate::proto::SILENT;
                    // 不知道到没到的留着，连上了自己再交；那边认不出说没说过的（旧的大脑）还回来
                    self.reclaim(true);
                    let mut lost: Vec<_> = std::mem::take(&mut self.pending).into_iter().collect();
                    lost.sort_by_key(|l| l.0);
                    let (mut told, acts) = (Vec::new(), std::mem::take(&mut self.acts));
                    for (id, req) in lost {
                        match req {
                            Req::Made { text, .. } => self.returned = Some(text),
                            Req::Tell { text } => told.push(text),
                            Req::Check { name } => drop(self.checked.remove(&name)),
                            Req::Login { name } | Req::LoggedIn { name } => {
                                self.signing.take_if(|s| s.0 == name);
                                self.checked.insert(name, Some(Err("没登录成：断开了".into())));
                            }
                            // 只是要来看的：再点一下就是了
                            Req::Offered | Req::Def => self.refused = Some(COMING.into()),
                            _ if acts.contains(&id) => self.refused = Some(UNSURE.into()),
                            _ => {}
                        }
                    }
                    if !told.is_empty() {
                        self.told = Some(Err((told.join(" "), crate::crew::UNSURE.into())));
                    }
                    self.waiting = false;
                    self.reading.values_mut().for_each(Vec::clear);
                    self.fetch.iter_mut().for_each(crate::opener::Fetch::resume);
                    let was = std::mem::take(&mut self.ready);
                    let mut conn = self.conn.take();
                    let code = conn.as_mut().and_then(|c| c.exit_code());
                    let host = conn.map(|c| c.label.clone()).filter(|l| l != "本机");
                    // 没问过那台用的是哪种 shell、它又不认这句的（Windows 的 cmd 退出码是 1）：也去装，装之前会先问清
                    let odd = |h: &String| code == Some(1) && crate::machines::shell(h).plain() && !why.starts_with("edith：");
                    self.missing = !was && (matches!(code, Some(126 | 127)) || why.contains("--stdio") || host.as_ref().is_some_and(odd));
                    self.unhook();
                    self.leveling.clear();
                    self.stale = true;
                    let why = why.trim_start_matches("edith：");
                    self.why = why.into();
                    self.locked = !was && host.is_some() && crate::install::wants_password(why);
                    self.status = match (was, why.is_empty()) {
                        (true, _) => "断开了，正在重连…".into(),
                        (false, true) => "连不上：那头什么都没说就退了".into(),
                        (false, false) if why.contains("--stdio") => format!("那边的 edith 太旧，要升级（{why}）"),
                        (false, false) => host.and_then(|h| crate::install::explain(&h, why)).unwrap_or_else(|| format!("连不上：{why}")),
                    };
                }
            }
        }
        if news {
            self.tell_apart();
        }
        if self.doubt.is_some_and(|at| at <= Instant::now()) {
            self.fade();
        }
        // 别处开始的、排着轮到的：开始时选着的就是它用的
        let going = self.generating();
        if let Some(c) = self.conv.as_mut().filter(|c| going && c.known && c.ran.is_none()) {
            c.ran = Some(c.prefs.clone());
        }
        closed
    }

    fn on_request(&mut self, id: Value, method: &str, p: &Value) {
        let early = method == "initialize" && p["early"] == true;
        let text = |key: &str| p[key].as_str().unwrap_or("").to_string();
        let answer = match method {
            "initialize" => {
                let b = &p["brain"];
                self.once = p["once"] == true;
                self.workspace = b["workspace"].as_str().unwrap_or("").to_string();
                let dir = leaf(&self.workspace);
                let version = format!("EDITH {}", b["version"].as_str().unwrap_or(""));
                self.server = [dir, &version].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
                // 不报 senses、没有动作：只看事件的界面不进系统提示，连上断开都不影响别的会话的前缀缓存
                Ok(introduce(true))
            }
            "ping" => Ok(json!({})),
            // 藏起来的会话（助手自己的）：在助手页上问，这里不摆
            "approve" if text("owner").starts_with('#') => return,
            "approve" => {
                let summary = text("summary");
                let summary = if summary.is_empty() { format!("{} {}", text("tool"), text("target")) } else { summary };
                let alert = format!("等你确认：{summary}");
                let a = Approval { card: card_no(), request: id, session: text("session"), call: text("call"), agent: p["agent"].as_str().map(str::to_string), tool: text("tool"), summary, always: text("always"), arguments: p["arguments"].clone() };
                return self.raise(Card::Nod(a), alert);
            }
            "question" => {
                let asks = asks(&p["questions"]);
                let alert = format!("问你：{}", asks.first().map_or("", |a| &a.text));
                return self.raise(Card::Ask(Question { card: card_no(), request: id, session: text("session"), call: text("call"), asks, secret: None }), alert);
            }
            "secret" => {
                let ask = Ask { text: text("reason"), options: Vec::new(), multiple: false, recommended: None };
                let q = Question { card: card_no(), request: id, session: text("session"), call: text("call"), asks: vec![ask], secret: Some(text("name")) };
                return self.raise(Card::Ask(q), format!("要你填密钥 {}", text("name")));
            }
            _ => Err((-32601, "没有这个方法")),
        };
        if let Some(c) = self.conn.as_mut() {
            c.reply(id, answer);
        }
        if early {
            self.begin();
        }
    }

    fn on_reply(&mut self, req: Req, result: proto::Answer) {
        // 老的 edith 不会报选了什么：照发
        let result = if matches!(req, Req::Ready(_) | Req::Settle(_)) { Ok(result.unwrap_or_default()) } else { result };
        let r = match result {
            Ok(r) => r,
            // 老的 edith 不会报：不能选，别的照旧
            Err(_) if matches!(req, Req::Git | Req::Models | Req::Look | Req::News | Req::Forks { .. } | Req::Changes { .. }) => return,
            Err(_) if matches!(req, Req::Search { .. } | Req::Commands | Req::Named { .. } | Req::Seek { .. }) => {
                match req {
                    Req::Seek { name } => (self.sought, self.seeking) = (Some((name, None)), None),
                    Req::Search { .. } => self.looked.1 = true,
                    Req::Named { .. } => self.naming.1 = true,
                    _ => {} // 旧的 edith 不会
                }
                return;
            }
            Err((code, msg)) if matches!(req, Req::Prefs { .. }) => {
                let Req::Prefs { id, sent, again } = req else { return };
                // 没存成：说一声（老的 edith 不会的不说），排着的接着送，照那边的写回来
                if !sent.is_empty() && code != -32601 {
                    self.refused = Some(msg);
                }
                if again || !sent.is_empty() || self.unsaved.iter().any(|c| c.id == id) {
                    self.ask_prefs(&id);
                }
                return;
            }
            // 各写在自己那页上
            Err((code, msg)) if matches!(req, Req::SaveModel | Req::SetModel | Req::Offered | Req::Usual { new: true } | Req::Own { new: true } | Req::Stops { new: true } | Req::Tools | Req::Defs | Req::Def | Req::Bring | Req::Take | Req::Scan | Req::Sweep | Req::SaveDef { .. } | Req::Memos { .. } | Req::Change | Req::AddServer | Req::SaveMemo) => {
                self.waiting = false;
                self.memoing.1 |= matches!(req, Req::Memos { .. });
                let bare = matches!(req, Req::Offered) && self.asked.1.is_empty() && msg.contains("401");
                self.no_key = bare;
                self.page_error = if bare {
                    "还没填密钥".into()
                } else if code == -32601 || msg.starts_with("kind 要是") { "那台机器上的 edith 旧了，还不会这个：等它更新".into() } else { msg };
                return;
            }
            Err((-32601, _)) if matches!(req, Req::Usual { new: false }) => return self.usual.clear(),
            Err(_) if matches!(req, Req::Own { new: false }) => return self.own = None,
            Err((_, msg)) if matches!(req, Req::Put { .. }) && msg.contains(AFRESH) => {
                let Req::Put { file, .. } = req else { return };
                self.files.iter_mut().chain(&mut self.aside).chain(&mut self.tow).filter(|f| f.id == file).for_each(|f| f.sent = 0);
                self.refused = self.put(&file).err().or(self.refused.take());
                return;
            }
            Err(_) if matches!(req, Req::Stops { new: false }) => return self.stops.clear(),
            // 选过的没带过去也先打开
            Err(_) if matches!(req, Req::Parted { .. }) => {
                let Req::Parted { id, offer } = req else { return };
                return self.parted = Some((id, offer));
            }
            Err((code, msg)) if matches!(req, Req::Level { .. }) => {
                let Req::Level { path } = req else { return };
                self.leveling.remove(&path);
                self.levels.insert(path, Err(if code == -32601 { "那台机器上的 edith 旧了，还不会列目录：等它更新".into() } else { msg }));
                return;
            }
            Err((_, msg)) if matches!(req, Req::Fetch { .. }) => {
                let Req::Fetch { path, offset, .. } = req else { return };
                if self.fetching(&path, offset) {
                    self.fetch_got(Err(msg));
                }
                return;
            }
            Err(_) if matches!(req, Req::Others) => return self.others = Some(Vec::new()),
            Err(_) if matches!(req, Req::Strays) => return,
            Err((_, msg)) if matches!(req, Req::Adopt) => {
                self.request("sessions.strays", json!({}), Req::Strays); // 没接成：那一行还在，过会儿再点
                return self.refused = Some(msg);
            }
            Err(_) if matches!(req, Req::Space) => return self.space = None,
            Err((_, msg)) if matches!(req, Req::Cleared) => {
                self.waiting = false;
                self.page_error = msg;
                return;
            }
            Err(_) if matches!(req, Req::Secrets) => return self.secrets = None,
            Err((_, msg)) if matches!(req, Req::Check { .. } | Req::Tell { .. } | Req::Login { .. } | Req::LoggedIn { .. }) => {
                if matches!(req, Req::Login { .. }) {
                    self.signing = None;
                }
                match req {
                    Req::Check { name } | Req::Login { name } | Req::LoggedIn { name } => drop(self.checked.insert(name, Some(Err(msg)))),
                    Req::Tell { text } => self.told = Some(Err((text, msg))),
                    _ => {}
                }
                return;
            }
            Err((_, msg)) if matches!(req, Req::Diff { .. } | Req::File { .. }) => {
                match req {
                    Req::Diff { id, path } if self.current() == Some(&id) => {
                        self.comparing.take_if(|c| c.1 == path);
                        self.diff = Some((path, Err(msg)));
                    }
                    Req::File { path, .. } => {
                        self.reading.remove(&path);
                        match path.strip_prefix(ENDS) {
                            Some(of) => self.ends.push((of.into(), 0, Vec::new())),
                            None => self.read.push((path, Err(msg))),
                        }
                    }
                    _ => {}
                }
                return;
            }
            Err((code, msg)) => {
                self.status = format!("出错：{msg}");
                if matches!(req, Req::First(_) | Req::Spawned { .. } | Req::Made { .. } | Req::Branch(_) | Req::Sense(_) | Req::Put { .. }) {
                    let old = code == -32601 && matches!(req, Req::Put { .. });
                    self.refused = Some(if old { "那边的 edith 太旧，还不能传文件".into() } else { msg.clone() });
                }
                match req {
                    Req::List => self.listing = false,
                    Req::Made { text, .. } => self.returned = Some(text),
                    Req::First(f) if f.kid => self.lost.push(f.id),
                    Req::First(f) => {
                        let rest = self.after.extract_if(.., |l| l.id == f.id).map(|l| l.say);
                        let says = std::iter::once(f.say).chain(rest).collect();
                        self.give_all(says);
                    }
                    // 空的那段别留着
                    Req::Spawned { id } => {
                        self.request("sessions.remove", json!({ "id": id }), Req::Remove { id: id.clone() });
                        self.lost.push(id);
                    }
                    // 后面等着的多半也一样交不成
                    Req::Branch(l) | Req::Sense(l) => {
                        let rest: Vec<Word> = self.after.extract_if(.., |a| a.id == l.id).collect();
                        self.bounce(std::iter::once(l).chain(rest).collect());
                    }
                    Req::Put { file, .. } => {
                        for list in [&mut self.files, &mut self.aside, &mut self.tow] {
                            list.retain(|f| f.id != file);
                        }
                    }
                    // 左边记着的、连上以前点开的：那边可能早删了，别一直等着
                    Req::Get { id, .. } if self.current() == Some(&id) && self.unread() => {
                        self.gone(&id);
                        self.status.clear();
                        self.refused = Some(if code == NO_SESSION { "这段对话在那边已经删掉了".into() } else { format!("打不开：{msg}") });
                    }
                    Req::Get { id, .. } if self.live.get(&id).is_some_and(|l| l.cut) => drop(self.live.remove(&id)),
                    // 取不来的不再自己一直取；重新打开、重连时再说
                    Req::Older { .. } => {}
                    _ => {}
                }
                return;
            }
        };
        match req {
            Req::List => {
                self.listing = false;
                let first_time = !std::mem::replace(&mut self.listed, true);
                if first_time {
                    self.list_others();
                }
                let rows = r.as_array().or(r["sessions"].as_array()).map_or(&[][..], |v| v);
                if r.is_array() || std::mem::take(&mut self.relisting) {
                    self.summaries.clear();
                }
                let old: HashSet<&str> = rows.iter().map(|s| &s["id"]).chain(r["gone"].as_array().into_iter().flatten()).filter_map(Value::as_str).collect();
                self.summaries.retain(|s| !old.contains(s.id.as_str()));
                self.summaries.extend(rows.iter().filter(|s| s["owner"].as_str().unwrap_or("").is_empty()).map(summary));
                self.summaries.sort_by_key(|s| std::cmp::Reverse(s.updated)); // 新的在前
                // 刚从别处换过来的：这个目录的还算在别的目录里
                let here = &self.workspace;
                self.others.iter_mut().for_each(|all| all.retain(|o| o.0 != *here));
                // 头一次在这个目录用：说不定是别的目录改了名、挪过来的
                if first_time && self.summaries.is_empty() {
                    self.request("sessions.strays", json!({}), Req::Strays);
                }
                // 连上时已经在干的几轮：交来的那句在这里
                for s in rows {
                    if let (Some(id), Some(turn)) = (s["id"].as_str(), s["turn"]["id"].as_str())
                        && let Some(live) = self.live.get_mut(id)
                        && live.turn == turn
                        && live.msgs[0].id != format!("{turn}-0")
                    {
                        let mut said = first(turn, s["turn"]["text"].as_str().unwrap_or(""), 0);
                        if s["turn"]["kind"] == "next" {
                            said.from = Some(WENT_ON.into());
                        }
                        live.msgs.insert(0, said);
                        if self.conv.as_ref().is_some_and(|c| c.id == id) {
                            self.mark(Changed::All);
                        }
                    }
                }
                if std::mem::take(&mut self.relist) {
                    self.list();
                } else {
                    // 交了话以后问的，它的编号已经在里面了：先立着的收掉。这一行这次没变的也要收（上一次就带来了，不然一句列两遍）
                    self.summaries.iter_mut().for_each(|s| s.waiting.retain(|w| !w.item.is_empty()));
                }
            }
            Req::Strays => self.strays = r.as_array().into_iter().flatten().filter_map(|d| Some((d["dir"].as_str()?.into(), d["count"].as_u64()?))).collect(),
            Req::Adopt => {
                self.list();
                self.list_others();
            }
            Req::Others => {
                let one = |d: &Value| (d["dir"].as_str().unwrap_or("").to_string(), d["sessions"].as_array().into_iter().flatten().map(summary).collect());
                self.others = Some(r.as_array().into_iter().flatten().map(one).collect());
            }
            Req::Get { id, t } => {
                let Some(conv) = self.conv.as_mut().filter(|c| c.id == id) else { return };
                self.reply_ms = t.elapsed().as_secs_f64() * 1000.0;
                if conv.ended.is_some_and(|ended| ended > t) {
                    // 去要的时候那一轮还没做完、这会儿做完了：放上去会把它盖掉，重新要
                    if !self.pending.values().any(|req| matches!(req, Req::Get { id: other, .. } if *other == id)) {
                        self.fetch(&id);
                    }
                    return;
                }
                let items = r["history"].as_array().map(Vec::as_slice).unwrap_or_default();
                conv.from = r["from"].as_u64().unwrap_or(0) as usize;
                conv.fetching = false;
                if items.is_empty() && conv.from > 0 {
                    // 存档比手里的短了（别处截过、换过）：从最近的重新取
                    conv.from = 0;
                    return self.fetch(&id);
                }
                conv.history = history(items, conv.from);
                conv.usage = items.iter().rev().find_map(|m| Usage::new(&m["x_edith_stats"])).or(conv.usage.take());
                conv.loaded = true;
                conv.refetch = false;
                // 断开前在干的那一轮已经做完了；已经存好、「做完」还没到的也一样：都在存档里，不再画一遍
                // （存档里没有这一轮的编号：有它开始以后说的话，就是存好了）
                let stored = |l: &&Live| l.began > 0 && r["live"].is_null() && items.iter().any(|m| m["x_edith_at"].as_i64().is_some_and(|at| at >= l.began));
                let saved = self.live.get(&id).filter(stored).map(|l| l.turn.clone());
                if saved.is_some() || self.live.get(&id).is_some_and(|l| l.cut && r["working"] != l.turn.as_str()) {
                    self.live.remove(&id);
                }
                if let Some(turn) = r["working"].as_str().filter(|turn| saved.as_deref() != Some(turn)) {
                    if self.catch_up(&id, &r["live"]) {
                        self.list();
                    } else if self.join(&id, turn) {
                        self.list(); // 交来的那句要从列表里拿
                    }
                    let whole = self.live.get(&id).is_some_and(|l| l.whole);
                    self.conv.as_mut().unwrap().refetch = !whole;
                }
                self.timeline += 1;
                self.mark(Changed::All);
            }
            Req::Older { id, before } => {
                // 等的时候整个重新取过的：这份对不上了
                let Some(conv) = self.conv.as_mut().filter(|c| c.id == id && c.from == before && c.fetching) else { return };
                conv.fetching = false;
                conv.from = r["from"].as_u64().unwrap_or(0) as usize;
                let mut older = history(r["history"].as_array().map(Vec::as_slice).unwrap_or_default(), conv.from);
                older.append(&mut conv.history);
                conv.history = older;
                self.timeline += 1;
                self.mark(Changed::Older);
            }
            Req::Agents { id } => {
                if self.current() == Some(id.as_str()) {
                    let now = self.now();
                    self.agents = r.as_array().into_iter().flatten().map(|a| Rec::new(a, now)).collect();
                    timeline::line_up(&mut self.agents);
                    self.timeline += 1;
                    self.mark(Changed::Live);
                }
            }
            Req::Made { id, text } => {
                if let Some(c) = self.conv.as_mut().filter(|c| c.id == id) {
                    c.blank = false;
                }
                self.timed = Some((id, text));
            }
            Req::Settle(mut f) => {
                let mut prefs = Prefs::read(&r);
                // 刚选的可能还在存
                self.over_with(&f.id, &mut prefs);
                f.prefs = Some(prefs);
                self.send_off(f);
            }
            // first：这回交没交；没说的是旧的大脑，只建了，话要另外交
            Req::First(f) if f.kid => {
                // 断开了再来的不知道话交过去没有，不冒险说两遍
                if r["first"].is_null() && !f.again {
                    let prefs = f.prefs.unwrap_or_default();
                    let mut params = self.spoken(&f.say, &prefs);
                    params["session"] = json!(f.id);
                    if !prefs.engine.is_empty() {
                        // 后面在那段里接着说也用它
                        self.save(f.id.clone(), "engine", json!(prefs.engine));
                    }
                    self.request("sense", params, Req::Spawned { id: f.id });
                }
            }
            Req::Spawned { .. } => {}
            Req::First(f) => {
                let here = self.conv.as_mut().filter(|c| c.id == f.id);
                let open = here.map(|c| c.blank = false).is_some();
                match r["first"].as_bool() {
                    Some(true) => self.tucked(&r),
                    // 断开之前就到了：它可能已经在做，重新读
                    Some(false) if f.again => {
                        if open {
                            self.reload(&f.id);
                        }
                    }
                    None if f.again => self.give_back(f.say),
                    _ => self.sense(Word { id: f.id.clone(), say: f.say, at: None, once: proto::new_id(), again: false }),
                }
                self.go_on(&f.id);
            }
            Req::Models | Req::Look => {
                self.glanced &= matches!(req, Req::Look);
                let text = |v: &Value| v.as_str().unwrap_or("").to_string();
                let levels = |m: &Value| m["levels"].as_array().into_iter().flatten().map(text).collect();
                let was = std::mem::replace(&mut self.default_model, text(&r["default"]));
                let all = r["models"].as_array().map(Vec::as_slice).unwrap_or_default();
                // 老的 edith 没配模型就起不来，所以空的也是新的
                self.modern = true;
                let could = self.manage;
                self.manage = all.iter().all(|m| m["fixed"].is_boolean());
                // 会话列表比它先到的：那时候还问不了别的目录
                if self.manage && !could && self.listed {
                    self.list_others();
                }
                self.fallback = text(&r["fallback"]);
                self.staff = r["agents"].as_str().map(str::to_string);
                let off = |v: &Value| Off {
                    url: text(&v["baseURL"]),
                    secret: text(&v["secret"]),
                    key: v["key"] == true,
                    models: v["models"].as_array().into_iter().flatten().map(text).collect(),
                    at: v["at"].as_u64().unwrap_or(0) as usize,
                };
                self.off = r["off"].as_array().map(|all| all.iter().map(off).collect());
                self.offer_loop();
                self.unset = all.is_empty();
                let model = |m: &Value| Model {
                    tune: m["tune"].clone(),
                    fresh: m["new"] == true,
                    about: text(&m["summary"]),
                    older: m["older"] == true,
                    later: m["needsUpdate"].as_array().into_iter().flatten().map(text).collect(),
                    vision: m["vision"] == true,
                    id: text(&m["id"]),
                    title: text(&m["title"]),
                    levels: levels(m),
                    name: text(&m["model"]),
                    url: text(&m["baseURL"]),
                    key: m["key"] == true,
                    secret: text(&m["secret"]),
                    fixed: m["fixed"] != false,
                    auto: m["auto"] != false,
                    standin: m["standin"]["until"].as_str().map(|until| (text(&m["standin"]["id"]), parse_iso(until))),
                };
                self.models = all.iter().map(model).collect();
                // 默认的换了：聊过的那段定在原来的上，问一声
                if !was.is_empty() && was != self.default_model
                    && let Some(id) = self.conv.as_ref().filter(|c| !c.blank).map(|c| c.id.clone())
                {
                    self.settings(&id);
                }
                self.reask();
                self.look_usual();
            }
            Req::Git => self.branch = r["branch"].as_str().map(str::to_string),
            Req::Prefs { id, again, .. } => {
                // 这期间又改了：这份是旧的，把改的送去再说
                let old = self.unsaved.iter().any(|c| c.id == id);
                if old || again {
                    self.ask_prefs(&id);
                }
                if old {
                    return;
                }
                let Some(c) = self.conv.as_mut().filter(|c| c.id == id) else { return };
                c.prefs = Prefs::read(&r);
                c.known = true;
            }
            Req::Ready(l) => {
                let mut prefs = Prefs::read(&r);
                // 刚选的可能还在存
                self.over_with(&l.id, &mut prefs);
                self.speak(l, &prefs);
            }
            Req::Forks { id } => self.forked(&id, &r),
            Req::Branch(l) => {
                self.turned(&l.id, &r);
                self.sense(Word { at: None, ..l });
            }
            Req::Select { id } => self.turned(&id, &r),
            Req::Put { file, len, t } => {
                self.pace.took(len as usize, t.elapsed());
                let Some(f) = self.files.iter_mut().chain(&mut self.aside).chain(&mut self.tow).find(|f| f.id == file) else { return };
                f.took(len, &r);
                if f.path.is_none()
                    && let Err(e) = self.put(&file)
                {
                    self.refused = Some(e);
                }
            }
            Req::SaveModel => {
                self.waiting = false;
                self.saved = true;
                match r["id"].as_str() {
                    // 头一个：就是默认的（定好了再要一遍列表）
                    Some(id) if self.models.is_empty() => self.request("models.default", json!({ "id": id }), Req::SetModel),
                    _ => self.look_models(),
                }
            }
            Req::SetModel => {
                self.waiting = false;
                self.look_models();
            }
            Req::Search { query } => {
                self.looked.1 = true;
                if self.looked.0 == query {
                    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
                    self.inside = r.as_array().into_iter().flatten().map(|h| (text(&h["id"]), text(&h["text"]))).collect();
                }
            }
            Req::Commands => {
                self.completes = true;
                self.commands = r.as_array().into_iter().flatten().map(Command::of).collect();
                self.offer_loop();
            }
            Req::Named { query } => {
                self.naming.1 = true;
                if self.naming.0.as_ref() == Some(&query) {
                    self.named = r.as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(str::to_string).collect();
                }
            }
            Req::Seek { name } => {
                let tail = format!("/{}", name.trim_start_matches("./"));
                let all = r.as_array().into_iter().flatten().filter_map(|p| p.as_str());
                let found = all.filter(|p| format!("/{p}").ends_with(&tail)).min_by_key(|p| p.len()).map(str::to_string);
                (self.sought, self.seeking) = (Some((name, found)), None);
            }
            Req::Tools => {
                let text = |v: &Value| v.as_str().unwrap_or("").to_string();
                let line = |v: &Value| v.as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
                let all = r["tools"].as_array().map(Vec::as_slice).unwrap_or_default();
                let (off, unknown) = (&r["disabled"], &r["mcp"]["unknown"]);
                let has = |list: &Value, name: &str| list.as_array().is_some_and(|l| l.iter().any(|x| x == name));
                self.tools = all
                    .iter()
                    // get_current_time 早不给模型了（时间附在话后面），只有以前的对话还认它
                    .filter(|t| t["name"] != "get_current_time")
                    .map(|t| ToolItem {
                        name: text(&t["name"]),
                        about: line(&t["description"]).chars().take(200).collect(),
                        whole: t["description"].as_str().unwrap_or("").chars().take(3000).collect::<String>().into(),
                        off: has(off, t["name"].as_str().unwrap_or("")),
                        server: t["group"].as_str().and_then(|g| g.strip_prefix("mcp:")).unwrap_or("").into(),
                        reads: t["readOnly"] == true,
                    })
                    .collect();
                self.trusts = r["mcp"]["trusts"] == true;
                self.skills =
                    r["skills"].as_array().into_iter().flatten().map(|s| Skill { name: text(&s["name"]), about: line(&s["description"]), source: text(&s["source"]), file: text(&s["file"]) }).collect();
                self.servers = r["mcp"]["servers"].as_object().into_iter().flatten().map(|(name, c)| {
                    let args = c["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str());
                    // 地址里 ? 后面的可能是密钥
                    let what = c["url"].as_str().map(|url| url.split('?').next().unwrap_or("").to_string()).unwrap_or_else(|| c["command"].as_str().into_iter().chain(args).collect::<Vec<_>>().join(" "));
                    let group = format!("mcp:{name}");
                    let count = all.iter().filter(|t| t["group"] == group.as_str()).count();
                    let off = c["disabled"] == true;
                    // 大脑加的、开关管的不算
                    let mut written = c.clone();
                    written.as_object_mut().into_iter().for_each(|c| c.retain(|key, _| key != "scope" && key != "disabled"));
                    let config = if r["mcp"]["edits"] == true { serde_json::to_string_pretty(&written).unwrap_or_default() } else { String::new() };
                    Server { name: name.clone(), what, project: c["scope"] != "全局", plugin: c["fridayPlugin"].as_str().unwrap_or("").into(), off, tools: (!off && !has(unknown, name)).then_some(count), config, trusted: c["autoApprove"] == true }
                }).collect();
            }
            Req::Secrets => {
                let users = |s: &Value| s["users"].as_array().into_iter().flatten().filter_map(|u| u.as_str()).collect::<Vec<_>>().join("、");
                let one = |s: &Value| Secret { name: s["name"].as_str().unwrap_or("").into(), users: users(s), from: s["from"].as_str().map(|from| (from.to_string(), s["at"].as_i64().unwrap_or(0))) };
                // 控制台的登录在模型那里管，不混在密钥里
                self.secrets = Some(r["secrets"].as_array().into_iter().flatten().map(one).filter(|s| !s.name.contains("CONSOLE_TOKEN")).collect());
            }
            Req::Memos { what } => {
                let text = |v: &Value| v.as_str().unwrap_or("").to_string();
                self.memoing.1 = true;
                if self.memoing.0.as_ref().is_none_or(|now| *now == what) {
                    self.memo_of = Some(what);
                    self.memo_total = r["total"].as_u64().unwrap_or(0) as usize;
                    self.memo_away = r["archived"].as_u64();
                    self.memos = r["items"].as_array().into_iter().flatten().map(|m| {
                        let project = text(&m["project"]);
                        let day = |key: &str| crate::when::day(m[key].as_str().unwrap_or(""));
                        let n = |key: &str| m[key].as_u64().unwrap_or(0);
                        // 交付之后判过几次、成了几次
                        let judged = Some(n("wins") + n("losses")).filter(|j| *j > 0).map(|j| format!("，判过 {j} 次成 {} 次", n("wins"))).unwrap_or_default();
                        let used = Some(n("uses")).filter(|u| *u > 0).map(|u| format!("用了 {u} 次{judged}"));
                        let gone = (m["state"] == "archived").then(|| format!("{} 归档：{}", day("archived_at"), text(&m["archive_reason"])));
                        let of = Some(leaf(&project)).filter(|name| !name.is_empty()).map(|name| format!("只在 {name}"));
                        let own = text(&m["source"]).starts_with("auto:").then(|| "自己学到的".to_string());
                        // 你说过的禁令：每段对话都带着（常驻的另有图标）
                        let rule = (m["rule"] == true && m["pinned"] != true && gone.is_none()).then(|| "规矩".to_string());
                        let note = [Some(memo_kind(&text(&m["kind"])).into()), rule, Some(gone.unwrap_or_else(|| day("updated_at"))), of, used, own];
                        Memo { id: text(&m["id"]), text: text(&m["text"]), note: note.into_iter().flatten().collect::<Vec<_>>().join(" · "), pinned: m["pinned"] == true }
                    }).collect();
                }
            }
            Req::Defs => {
                let text = |v: &Value| v.as_str().unwrap_or("").to_string();
                let read = |agent: bool| {
                    let all = r[if agent { "agents" } else { "commands" }].as_array().into_iter().flatten();
                    all.map(move |d| Def { agent, name: text(&d["name"]), about: text(&d["description"]), source: text(&d["source"]), file: text(&d["file"]), fixed: d["fixed"] == true })
                };
                self.defs = read(true).chain(read(false)).collect();
            }
            Req::Usual { new } => {
                self.usual = r["mode"].as_str().unwrap_or("").to_string();
                self.auto = r["autoContinue"].as_bool();
                if new {
                    self.waiting = false;
                    self.eased = true;
                    self.reask();
                }
            }
            Req::Own { new } => {
                self.own = Some(r["text"].as_str().unwrap_or("").to_string());
                if new {
                    (self.waiting, self.saved) = (false, true);
                }
            }
            Req::Stops { new } => {
                let text = |v: &Value| v.as_str().unwrap_or("").to_string();
                self.stops = r["items"].as_array().into_iter().flatten().map(|s| (text(&s["key"]), text(&s["title"]), s["on"] == true)).collect();
                if new {
                    self.waiting = false;
                }
            }
            Req::Part { title, mut prefs, offer } => {
                let id = r["id"].as_str().unwrap_or("").to_string();
                if !title.is_empty() {
                    self.rename(&id, &format!("{title}（另开）"));
                }
                prefs["id"] = json!(id);
                self.request("sessions.prefs", prefs, Req::Parted { id, offer });
            }
            Req::Parted { id, offer } => {
                self.list();
                self.parted = Some((id, offer));
            }
            Req::Def => {
                self.waiting = false;
                self.def = Some(r);
            }
            Req::SaveDef { gone } => {
                self.waiting = false;
                self.saved = !gone;
                self.look_defs();
                self.look_tools();
                self.look_commands();
            }
            Req::Bring => self.bring = Some(r),
            Req::News => self.news = Some(r),
            Req::Scan => self.found = Some(r),
            Req::Sweep => {
                (self.waiting, self.swept) = (false, Some(r));
                self.look_tools();
            }
            Req::Take => {
                (self.waiting, self.brought) = (false, Some(r));
                self.look_tools();
                self.forget_memos();
            }
            Req::Change => {
                self.waiting = false;
                self.look_tools();
                self.forget_memos();
            }
            Req::SaveMemo => {
                self.waiting = false;
                self.saved = true;
            }
            Req::AddServer => {
                self.waiting = false;
                self.saved = true;
                self.look_tools();
                self.added = r["names"].as_array().into_iter().flatten().filter_map(|n| n.as_str()).map(str::to_string).collect();
                for name in self.added.clone() {
                    self.check_server(&name);
                }
            }
            Req::Check { name } => {
                self.checked.insert(name, Some(Ok(r["tools"].as_u64().unwrap_or(0) as usize)));
                self.look_tools();
            }
            Req::Login { .. } => self.to_open = r["url"].as_str().map(str::to_string),
            Req::LoggedIn { name } => self.check_server(&name),
            Req::Tell { .. } => self.told = Some(Ok(r["name"].as_str().unwrap_or("").to_string())),
            Req::Offered => {
                self.waiting = false;
                self.offered = r["models"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).map(str::to_string).collect();
                if self.offered.is_empty() {
                    self.page_error = "这个接口没说有哪些模型：照服务商网站上写的名字填".into();
                }
            }
            Req::Rename => self.list(),
            Req::Remove { id } => {
                let kids = r["kids"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string);
                for id in std::iter::once(id).chain(kids) {
                    self.gone(&id);
                    self.removed.push(id);
                }
            }
            Req::Changes { id } => {
                if self.current() == Some(&id) {
                    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
                    let change = |f: &Value| Change {
                        path: self.native(&text(&f["path"])),
                        status: text(&f["status"]),
                        known: f["known"] == true,
                        added: f["added"].as_u64().unwrap_or(0),
                        removed: f["removed"].as_u64().unwrap_or(0),
                    };
                    self.changes = r["files"].as_array().into_iter().flatten().map(change).collect();
                    self.counted = true;
                }
            }
            Req::Space => {
                let one = |v: &Value| (v["id"].as_str().unwrap_or("").to_string(), v["bytes"].as_u64().unwrap_or(0), v["spare"].as_u64().unwrap_or(0));
                self.space = Some(Space { path: r["path"].as_str().unwrap_or("").into(), free: r["free"].as_u64(), items: r["items"].as_array().into_iter().flatten().map(one).collect() });
            }
            Req::Cleared => {
                self.waiting = false;
                self.look_space();
            }
            Req::Level { path } => {
                self.leveling.remove(&path);
                let now = crate::files::level(&r);
                // 有东西变了：改动多半也变了
                if self.levels.insert(path, now.clone()).is_some_and(|had| had != now) {
                    self.renew_changes();
                }
            }
            Req::Diff { id, path } => {
                if self.current() == Some(&id) {
                    self.comparing.take_if(|c| c.1 == path);
                    self.diff = Some((path, Ok(r)));
                }
            }
            Req::Revert { id } => {
                self.stale = true;
                let mut failed = Vec::new();
                for f in r["failed"].as_array().into_iter().flatten() {
                    let path = f["path"].as_str().unwrap_or("");
                    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                    if f["mixed"] == true {
                        self.mixed.push((id.clone(), self.native(path)));
                        failed.push(format!("{name} 没撤：你或别的会话后来也改了同一段。再撤一次就整份换回去"));
                    } else {
                        failed.push(format!("{name} 没撤成：{}", f["error"].as_str().unwrap_or("")));
                    }
                }
                if !failed.is_empty() {
                    let more = if failed.len() > 2 { format!("\n还有 {} 个没撤", failed.len() - 2) } else { String::new() };
                    self.refused = Some(failed[..failed.len().min(2)].join("\n") + &more);
                }
                if self.current() == Some(&id) {
                    self.look_changes(&id);
                }
            }
            // 停下的、停了又重新取的：晚到的那截不要
            Req::Fetch { path, offset, .. } if !self.fetching(&path, offset) => {}
            Req::Fetch { t, .. } => {
                let bytes = proto::bytes(&r["data"]);
                self.pace.took(bytes.len(), t.elapsed());
                self.fetch.iter().for_each(|f| f.flow.took(bytes.len(), t.elapsed()));
                self.fetch_got(Ok((bytes, r["size"].as_u64().unwrap_or(0), r["modified"].as_u64().unwrap_or(0))));
            }
            Req::File { path, t } => {
                let bytes = proto::bytes(&r["data"]);
                self.pace.took(bytes.len(), t.elapsed());
                let Some(all) = self.reading.get_mut(&path) else { return };
                all.extend(&bytes);
                let size = r["size"].as_u64().unwrap_or(0) as usize;
                if let Some(of) = path.strip_prefix(ENDS) {
                    let want = size.min(film::END * 2);
                    if !bytes.is_empty() && all.len() < want && size <= film::HUGE {
                        let gap = if all.len() < film::END { 0 } else { size - want };
                        self.read_past(&path, gap);
                    } else {
                        let of = of.to_string();
                        let all = self.reading.remove(&path).unwrap();
                        self.ends.push((of, size, all));
                    }
                } else if crate::opener::kind(&path).is_some() {
                    // 只要知道有它、多大
                    self.sized = size as u64;
                    let all = self.reading.remove(&path).unwrap();
                    self.read.push((path, Ok(all)));
                } else if size > if is_image(&path) { READ_MAX } else { crate::viewer::MOST } {
                    self.reading.remove(&path);
                    self.read.push((path, Err(TOO_BIG.into())));
                } else if !bytes.is_empty() && all.len() < size {
                    self.read_on(&path);
                } else {
                    let mut all = self.reading.remove(&path).unwrap();
                    // GBK 这些老编码的文字
                    if let Some(encoding) = r["charset"].as_str().and_then(|name| encoding_rs::Encoding::for_label(name.as_bytes())) {
                        all = encoding.decode(&all).0.into_owned().into_bytes();
                    }
                    self.read.push((path, Ok(all)));
                }
            }
            Req::Sense(Word { id, say, at, .. }) => {
                self.tucked(&r);
                if at.is_some() {
                    self.turned(&id, &r["branches"]);
                }
                self.go_on(&id);
                let adding = r["disposition"] == "interjected";
                if adding || r["disposition"] == "queued" {
                    // 没轮到的画在输入框上面，从列表里拿；拿到之前先立着（列表先到了的就不用）
                    let word = Waiting { item: String::new(), text: with_files(&say.text, &say.files), adding };
                    if let Some(all) = r["session"].as_str().and_then(|id| self.waiting_of(id)).filter(|all| !all.iter().any(|w| (&w.text, w.adding) == (&word.text, adding))) {
                        let at = if adding { all.iter().take_while(|w| w.adding).count() } else { all.len() };
                        all.insert(at, word);
                    }
                    self.list();
                }
            }
            Req::Unqueue { text } => {
                match r["removed"] == true {
                    true => self.take_back(&[&text]),
                    false => self.hint = "来不及了，它已经看到这句".into(),
                }
                self.list();
            }
            Req::Stop => {
                for (id, words) in r["unsaid"].as_object().into_iter().flatten() {
                    let words: Vec<&str> = words.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                    match self.current() == Some(id) {
                        true => self.take_back(&words),
                        false => {
                            let (texts, files): (Vec<&str>, Vec<Vec<String>>) = words.iter().map(|w| split_files(w)).unzip();
                            self.unsaid.push((id.clone(), (texts.join("\n\n"), files.concat())));
                        }
                    }
                }
            }
            Req::Other => {}
        }
    }

    /// 换到了另一支。大脑不按先后答：以前问的说的是原来那支，后到的不要了
    fn turned(&mut self, id: &str, r: &Value) {
        self.pending.retain(|_, req| !matches!(req, Req::Forks { id: old } | Req::Get { id: old, .. } if old == id));
        self.forked(id, r);
        self.reload(id);
    }

    fn forked(&mut self, id: &str, r: &Value) {
        let Some(c) = self.conv.as_mut().filter(|c| c.id == id) else { return };
        let forks = r.as_array().into_iter().flatten().map(|f| Fork {
            at: f["at"].as_u64().unwrap_or(0) as usize,
            index: f["index"].as_u64().unwrap_or(0) as usize,
            choices: f["choices"].as_array().into_iter().flatten().map(|c| c.as_str().map(str::to_string)).collect(),
        });
        c.forks = forks.collect();
    }

    /// 没发成的：话还给输入框，附件挂回去
    fn give_back(&mut self, say: Say) {
        self.returned = Some(say.text);
        self.hang(say.files);
    }

    /// 还回来的附件，接在已经挂着的前面
    fn hang(&mut self, files: Vec<String>) {
        self.files.splice(0..0, files.into_iter().map(Attachment::there));
    }

    /// 话交过去了：里面贴着的密钥收进库里叫什么
    fn tucked(&mut self, r: &Value) {
        let kept: Vec<&str> = r["secrets"].as_array().into_iter().flatten().filter_map(|n| n.as_str()).collect();
        if !kept.is_empty() {
            self.kept = Some(kept.join("、"));
        }
        self.hint.clear();
    }

    /// 几句接在一起还
    fn give_all(&mut self, says: Vec<Say>) {
        if let Some(first) = says.first() {
            let text = says.iter().map(|s| s.text.as_str()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
            self.give_back(Say { text, files: says.iter().flat_map(|s| s.files.clone()).collect(), ..*first });
        }
    }

    /// 没交成的几句还回去：打开着的这段的放回输入框，别的会话的进它的草稿
    fn bounce(&mut self, lines: Vec<Word>) {
        let (here, away): (Vec<Word>, Vec<Word>) = lines.into_iter().partition(|l| self.current() == Some(&l.id));
        self.unsaid.extend(away.into_iter().map(|l| (l.id, l.say.back())));
        self.give_all(here.into_iter().map(|l| l.say).collect());
    }

    /// 没轮到的几句拿回来了：接在一起还给输入框
    fn take_back(&mut self, words: &[&str]) {
        let (texts, files): (Vec<&str>, Vec<Vec<String>>) = words.iter().map(|w| split_files(w)).unzip();
        self.returned = Some(texts.join("\n\n"));
        self.hang(files.concat());
    }

    /// 已经在那边的文件挂上（改一条重发时原来带的）
    pub fn hold_files(&mut self, files: Vec<String>) {
        self.files = files.into_iter().map(Attachment::there).collect();
    }

    /// 中途才看到的一轮：先立起来，前面的部分做完后补上。原来没有回 true
    fn join(&mut self, session: &str, turn: &str) -> bool {
        if self.live.get(session).is_some_and(|l| l.turn == turn) {
            return false;
        }
        let note = Block::Note("这一轮前面的部分，做完后补上".into());
        self.live.insert(session.to_string(), Live { msgs: vec![Msg::new(format!("{turn}-1"), false, vec![note])], whole: false, ..Live::new(turn) });
        true
    }

    /// 半路看到的一轮：大脑记着前面的，照着过一遍，再接上等的时候来的。补上了回 true
    fn catch_up(&mut self, session: &str, r: &Value) -> bool {
        let (Some(turn), Some(events)) = (r["turn"].as_str(), r["events"].as_array()) else { return false };
        let tail = match self.live.get_mut(session) {
            Some(l) if l.whole || l.turn != turn => return false,
            Some(l) => std::mem::take(&mut l.tail),
            None => Vec::new(),
        };
        let mut live = Live { seen: r["n"].as_u64().unwrap_or(0), ..Live::new(turn) };
        for e in events {
            let (kind, at) = (e["type"].as_str().unwrap_or(""), e["at"].as_i64().unwrap_or(0));
            live.step(kind, &e["data"], at);
            if let Some(until) = e["until"].as_i64() {
                live.track.event(kind, &Value::Null, until); // 一段字写到什么时候
            }
        }
        let seen = live.seen;
        for p in tail.iter().filter(|p| p["n"].as_u64().is_some_and(|n| n > seen)) {
            live.step(p["type"].as_str().unwrap_or(""), &p["data"], p["at"].as_i64().unwrap_or(0));
        }
        self.live.insert(session.to_string(), live);
        true
    }

    fn on_event(&mut self, p: &Value) {
        let (session, turn, kind, data) = (p["session"].as_str().unwrap_or(""), p["turn"].as_str().unwrap_or(""), p["type"].as_str().unwrap_or(""), &p["data"]);
        let here = self.current() == Some(session);
        // 老的大脑事件里没有时间：按收到的时候算
        let at = p["at"].as_i64().unwrap_or_else(|| self.now());
        self.clock = Some((at, Instant::now()));
        if here {
            self.timeline += 1;
            if timeline::hear(&mut self.agents, kind, data, at) {
                self.mark(Changed::Live);
            }
        }
        if matches!(kind, "result" | "done") {
            (self.stale, self.stepped) = (true, true); // 文件可能变了
        }
        match kind {
            // 别的客户端改了这段会话（自己改的不会推来）
            "changed" => {
                let (what, id) = (data["what"].as_str().unwrap_or(""), session.to_string());
                match what {
                    "models" => return self.look_models(),
                    "branch" => return self.branch = data["branch"].as_str().map(str::to_string),
                    "gone" => {
                        self.gone(&id);
                        return self.removed.push(id);
                    }
                    "prefs" | "history" | "files" if !here => {}
                    "prefs" => self.settings(&id),
                    "history" => {
                        self.settings(&id);
                        self.reload(&id);
                        self.look_changes(&id);
                    }
                    "files" => {
                        self.stale = true;
                        self.look_changes(&id);
                    }
                    _ => {}
                }
                self.list();
            }
            "turn.started" => {
                // 改了重发的先开始、后应：后面那些已经分到另一支去了
                let parted = self.pending.values().find_map(|req| if let Req::Sense(Word { id, at: Some(at), .. }) = req && id == session { Some(*at) } else { None });
                if let Some(at) = parted
                    && let Some(c) = self.conv.as_mut().filter(|c| c.id == session)
                {
                    let cut = c.history.iter().position(|m| m.index.is_some_and(|i| i >= at)).unwrap_or(c.history.len());
                    c.history.truncate(cut);
                    self.mark(Changed::All);
                }
                let mut live = Live::new(turn);
                live.step(kind, data, at);
                self.live.insert(session.to_string(), live);
                // 第一个字可能好一会儿才来：自己说的这句先露出来
                if here {
                    self.mark(Changed::Live);
                }
                // 轮到了；来不及塞进上一轮的几句并在这一轮里
                if let Some(all) = self.waiting_of(session) {
                    all.retain(|w| !w.adding && w.item != turn);
                }
                self.list();
            }
            "done" => {
                let live = self.live.remove(session);
                if let Some(c) = self.conv.as_mut().filter(|c| c.id == session) {
                    c.ran = None;
                }
                self.list();
                // 别的会话派来的：回答自己送回去，那边做完了再说。派出去的还没回来（more）：等它们回来再开的那一轮
                let sent = live.as_ref().is_some_and(|live| self.sent(session, live));
                if sent {
                    self.relayed.insert(session.to_string());
                } else {
                    self.relayed.remove(session);
                }
                let over = !sent && (data["error"].is_string() || data["more"] != true);
                if over {
                    let how = if data["stopped"] == true { "已停止" } else { "做完了" };
                    self.alerts.push((session.to_string(), data["error"].as_str().map_or(how.into(), |e| format!("没做成：{e}"))));
                }
                if over && (!here || self.away) {
                    self.unseen.insert(session.to_string());
                }
                if !here {
                    return;
                }
                self.hint.clear();
                let id = session.to_string();
                self.request("changes.list", json!({ "session": id }), Req::Changes { id });
                let conv = self.conv.as_mut().unwrap();
                conv.ended = Some(Instant::now());
                if let Some(mut live) = live.filter(|l| l.turn == turn && conv.loaded) {
                    let end = match data["error"].as_str() {
                        Some(e) => Some(fault(e, &data["fault"])),
                        None if data["stopped"] == true => Some("已停止".into()),
                        None => None,
                    };
                    live.track.end(at);
                    if let Some(first) = live.msgs.first_mut().filter(|m| m.user) {
                        first.index = data["start"].as_u64().map(|at| at as usize);
                    }
                    let steps = live.track.stored();
                    for t in live.msgs.iter_mut().flat_map(|m| &mut m.blocks).filter_map(|b| if let Block::Tool(t) = b { Some(t) } else { None }).filter(|t| t.status == "在跑") {
                        t.status = "没做完";
                    }
                    let reply = reply_of(&mut live);
                    reply.steps = steps;
                    if let Some(end) = end {
                        // 不等了：在等什么的那句跟着收掉
                        if matches!(reply.blocks.last(), Some(Block::Note(t)) if passing(t)) {
                            reply.blocks.pop();
                        }
                        reply.blocks.push(Block::Note(end));
                    }
                    conv.history.append(&mut live.msgs);
                }
                // 前面没看全的、历史还没到手的：这会儿存好了，取一次
                if conv.refetch || !conv.loaded {
                    self.fetch(session);
                }
                self.mark(Changed::All);
            }
            "stats" => {
                if here && let Some(usage) = Usage::new(data) {
                    self.conv.as_mut().unwrap().usage = Some(usage);
                }
                if let Some(live) = self.live.get_mut(session).filter(|l| l.turn == turn) {
                    live.step(kind, data, at);
                    if !live.whole {
                        live.tail.push(p.clone());
                    }
                }
            }
            // 哪家额度用完了、恢复了：选的那个这会儿由谁顶着跟着变
            "usage" if data["observed"] == true => self.look_models(),
            "agent.event" if data["type"] == "result" && data["data"]["name"] != "read_file" => self.remade.extend(media_of(&data["data"]["media"])),
            "usage" | "approval" | "question" | "agent.event" => {}
            // 派出去了；回来了的等它说都了结了（rest），或者看完再开的那一轮
            "agent" => {
                if matches!(data["state"].as_str(), Some("running" | "waiting"))
                    && let Some(s) = self.summaries.iter_mut().find(|s| s.id == session && !s.team)
                {
                    s.team = true;
                    self.mark(Changed::Live);
                }
            }
            // 派出去的都了结了，不会再有一轮（停掉的）：没有别的事会来叫重取列表
            "rest" => self.list(),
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
                let n = p["n"].as_u64().unwrap_or(0);
                if n > 0 && n <= live.seen {
                    return;
                }
                live.step(kind, data, at);
                if kind == "result"
                    && let Some(t) = tool_mut(reply_of(live), data["id"].as_str().unwrap_or("")).filter(|t| t.name != "read_file")
                {
                    self.remade.extend(t.media.iter().cloned());
                }
                if !live.whole {
                    live.tail.push(p.clone());
                }
                // 补充的一句它看到了
                if kind == "input" && let Some(all) = self.waiting_of(session) && let Some(i) = all.iter().position(|w| w.adding && data["text"] == w.text.as_str()) {
                    all.remove(i);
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
    match aside(text, &id) {
        Some(note) => Msg::new(id, false, vec![note]),
        None => Msg { at, from: sender(text), ..Msg::said(id, &shown(text)) },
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

/// 断网、服务忙时顺带说的几句（重试、答到一半断了、在等、好了、叫它现在再试）：只留最近的一条，接着做了就收掉——断开的那段回答也就接上了
fn passing(note: &str) -> bool {
    ["从断的地方接着写", "等连上了自己接着做", "等它缓过来自己接着做"].iter().any(|end| note.ends_with(end))
        || ["连上了，接着做", "缓过来了，接着做", "现在再试一次"].iter().any(|w| note.starts_with(w))
        || note.contains("秒后重试（第")
}

/// 一个事件 → 回答里的内容
fn apply(m: &mut Msg, kind: &str, d: &Value) {
    let s = |key: &str| d[key].as_str().unwrap_or("").to_string();
    if matches!(kind, "text" | "thinking" | "tool") && matches!(m.blocks.last(), Some(Block::Note(t)) if passing(t)) {
        m.blocks.pop();
    }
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
                t.media = media_of(&d["media"]);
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
        // 「收到 1 段补充」写在补充的那句上了
        "notice" if d["call"].is_null() && d["agent"].is_null() && !s("text").ends_with("段补充，接着做时一起考虑") => {
            // 等额度、一次次重试、等网、等服务只留最近的一条
            let again = |t: &str| passing(t) || ["额度用完了，", "余额不足或欠费，"].iter().any(|w| t.starts_with(w));
            if again(&s("text")) && matches!(m.blocks.last(), Some(Block::Note(t)) if again(t)) {
                m.blocks.pop();
            }
            m.blocks.push(Block::Note(s("text")));
        }
        _ => {}
    }
}

fn tool(id: String, name: String, arguments: &Value, status: &'static str) -> Block {
    let arguments = parsed(arguments);
    Block::Tool(Box::new(Tool { id, name, brief: brief(&arguments), status, arguments, ..Tool::default() }))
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

pub fn media_of(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|path| Some(path.as_str()?.to_string())).collect()
}

fn tool_mut<'a>(m: &'a mut Msg, want: &str) -> Option<&'a mut Tool> {
    m.blocks.iter_mut().rev().find_map(|b| match b {
        Block::Tool(t) if t.id == want => Some(&mut **t),
        _ => None,
    })
}

fn tool_in(b: &mut Block) -> Option<&mut Tool> {
    if let Block::Tool(t) = b { Some(t) } else { None }
}

/// 记着的每一步是哪一次调用（calls 里第几个）：同号的按先后对，从最后一个对起（前面可能带着上一轮的）
fn paired(calls: &[&str], steps: &[Value]) -> Vec<Option<usize>> {
    let mut left: HashMap<&str, Vec<usize>> = HashMap::new();
    calls.iter().enumerate().for_each(|(at, call)| left.entry(call).or_default().push(at));
    let mut out: Vec<_> = steps.iter().rev().map(|s| left.get_mut(s["call"].as_str().filter(|_| s["type"] == "tool")?)?.pop()).collect();
    out.reverse();
    out
}

/// 存档里一轮的每一步 → 时间线；工具的名字按调用 id 去回答里找
fn stored_steps(track: &mut Track, blocks: &[&Block], steps: &[Value]) {
    let tools: Vec<&Tool> = blocks.iter().filter_map(|b| if let Block::Tool(t) = b { Some(&**t) } else { None }).collect();
    let whose = paired(&tools.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), steps);
    for (step, own) in steps.iter().zip(whose) {
        let (kind, at) = (step["type"].as_str().unwrap_or(""), step["at"].as_i64().unwrap_or(0));
        let mut name = step["name"].as_str().unwrap_or("");
        let label = match kind {
            "tool" if step["label"].is_null() => own.map_or("工具".into(), |own| {
                name = &tools[own].name;
                format!("{} {}", tool_title(name), tools[own].brief)
            }),
            _ => step["label"].as_str().unwrap_or("").to_string(),
        };
        track.push(kind, (step["call"].as_str().unwrap_or(""), name), at, step["ms"].as_i64(), &label, step["ok"] != false);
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
    // 你点了停下：不算它没成
    if text.lines().any(|l| l.starts_with("（用户停下了")) || text.ends_with("：停下了，没有等它") {
        return Some("停掉了");
    }
    if text.starts_with("错误：EDITH 中途退出了") {
        return Some("没做完");
    }
    ["没有权限", "没做：", "不许：", "出错", "失败"].iter().any(|start| text.starts_with(start)).then_some("失败")
}

/// 智能体问的几题
fn asks(v: &Value) -> Vec<Ask> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let one = |q: &Value| Ask {
        text: text(&q["question"]),
        options: q["options"].as_array().into_iter().flatten().map(|o| (text(&o["label"]), text(&o["detail"]))).collect(),
        multiple: q["multiple"] == true,
        recommended: q["recommended"].as_u64().map(|at| at as usize),
    };
    v.as_array().into_iter().flatten().map(one).collect()
}

/// 问你的那行：问了什么 → 怎么答的（从结果里取）
fn asked(t: &Tool) -> String {
    let answers: Vec<&str> =
        t.result.lines().filter(|l| l.starts_with(|c: char| c.is_ascii_digit())).filter_map(|l| Some(l.split_once(" → ")?.1)).collect();
    let more = t.arguments["questions"].as_array().map_or(0, Vec::len);
    let more = if more > 1 { format!("（{more} 题）") } else { String::new() };
    match () {
        _ if !answers.is_empty() => format!("{}{more} → {}", t.brief, answers.join("；")),
        _ if t.result.contains("跳过了") => format!("{}{more} → 跳过了", t.brief),
        _ => format!("{}{more}", t.brief),
    }
}

/// 单独一行的图、声音、视频：`![说明](路径)`（声音、视频前面没有叹号也算），是大脑那台上的文件才算（网上的不自动去取）
fn picture(line: &str) -> Option<Line> {
    let line = line.trim();
    let (alt, rest) = line.strip_prefix('!').unwrap_or(line).strip_prefix('[')?.split_once("](")?;
    let target = rest.strip_suffix(')')?;
    let target = target.split_once(" \"").map_or(target, |t| t.0).trim().trim_start_matches('<').trim_end_matches('>');
    let path = target.strip_prefix("file://").unwrap_or(target).replace("%20", " ");
    if path.contains("://") || path.contains("](") {
        return None;
    }
    let image = is_image(&path) && line.starts_with('!');
    showing(path, alt).filter(|one| image || matches!(one, Line::Media(_)))
}

/// 一个文件怎么放：图画出来，声音、视频能放；别的是 None
fn showing(path: String, alt: &str) -> Option<Line> {
    match () {
        _ if is_image(&path) => Some(Line::Picture { path, alt: alt.to_string() }),
        _ if crate::player::media(&path).is_some() => Some(Line::Media(path)),
        _ => None,
    }
}

/// 工具参数里最说明问题的一项
pub fn brief(a: &Value) -> String {
    let v = ["path", "file_path", "command", "query", "pattern", "url", "name", "task", "title", "message"].iter().find_map(|k| a[*k].as_str()).or_else(|| a["questions"][0]["question"].as_str()).unwrap_or("");
    // 一起派几个、一串步骤：写派了谁
    let who: Vec<&str> = ["tasks", "steps"].iter().filter_map(|k| a[*k].as_array()).flatten().filter_map(|one| one["name"].as_str().or(one["id"].as_str())).collect();
    let who = who.join("、");
    let v = if v.is_empty() { &who } else { v };
    let line = v.lines().next().unwrap_or("");
    let short: String = line.chars().take(80).collect();
    if short.len() < v.len() { format!("{short}…") } else { short }
}

/// 存档的历史（发给模型的格式）→ 消息：一轮里的回答和工具合成一条。base：items 是从存档第几条开始的
pub fn history(items: &[Value], base: usize) -> Vec<Msg> {
    let mut out: Vec<Msg> = Vec::new();
    fn reply(out: &mut Vec<Msg>, at: usize) -> &mut Msg {
        if out.last().is_none_or(|m| m.user) {
            out.push(Msg::new(format!("h{at}"), false, Vec::new()));
        }
        out.last_mut().unwrap()
    }
    // 断在一半、被长度截断的：下面那条回答是接着写的
    let mut torn = false;
    for (i, item) in items.iter().enumerate() {
        match item["role"].as_str().unwrap_or("") {
            // 大脑追给模型的，不是谁说的话（「原来有图」那种是换在用户的话里的，照样是用户说的）
            "user" if content(item).starts_with("（系统提示）") && !content(item).starts_with("（系统提示）这里原来的图片") => {
                torn = content(item).contains("从断点处接着写");
            }
            // 读到的图、网页的截图：跟在工具结果后面递给模型看的
            "user" if content(item).starts_with("［工具图片］") => {}
            "user" => {
                let text = content(item);
                if let Some(note) = aside(&text, &format!("h{}", base + i)) {
                    // 它带起的一轮（记着时间）另起一条，同边收边拼的
                    if item["x_edith_at"].is_i64() {
                        out.push(Msg::new(format!("h{}", base + i), false, Vec::new()));
                    }
                    reply(&mut out, base + i).blocks.push(note);
                } else {
                    let at = item["x_edith_at"].as_i64().unwrap_or(0);
                    // 打的是「/命令」：存的是展开的，给人看打的那句
                    let said = item["x_edith_typed"].as_str().map_or_else(|| shown(&text), str::to_string);
                    // 「/loop …」不经过模型，记成一问一答
                    let (said, answer) = said.split_once(LOOP_REPLY).map_or((said.as_str(), None), |(a, b)| (a, Some(b.to_string())));
                    out.push(Msg { at, index: answer.is_none().then_some(base + i), from: sender(&text).or_else(|| text.lines().next().is_some_and(|first| first.contains("补充了下面这段")).then(|| ADDED.into())), ..Msg::said(format!("h{}", base + i), said) });
                    if let Some(answer) = answer {
                        out.push(Msg::new(format!("h{}.loop", base + i), false, vec![Block::Text(answer)]));
                    }
                }
            }
            "assistant" => {
                let m = reply(&mut out, base + i);
                let thought = item["reasoning_content"].as_str().unwrap_or("").trim();
                if !thought.is_empty() {
                    m.blocks.push(Block::Think(thought.to_string()));
                }
                let (text, mut from) = (content(item), 0);
                let mut say = |m: &mut Msg, part: &str| {
                    if !part.trim().is_empty() {
                        match m.blocks.last_mut() {
                            Some(Block::Text(t)) if std::mem::take(&mut torn) => t.push_str(part.trim_end_matches('\n')),
                            _ => m.blocks.push(Block::Text(part.trim_matches('\n').to_string())),
                        }
                    }
                };
                // 别的工具自己跑的：记着是说到第几个字时跑的，插在那里
                for t in item["x_edith_tools"].as_array().into_iter().flatten() {
                    let at = text.char_indices().nth(t["offset"].as_u64().unwrap_or(0) as usize).map_or(text.len(), |c| c.0).max(from);
                    say(m, &text[from..at]);
                    from = at;
                    apply(m, "external", t);
                    // 一轮都完了还记着在跑的：做到一半断了
                    if let Some(Block::Tool(t)) = m.blocks.last_mut().filter(|b| matches!(b, Block::Tool(t) if matches!(t.status, "在跑" | "等你确认"))) {
                        t.status = "没做完";
                    }
                }
                say(m, &text[from..]);
                torn = false;
                for c in item["tool_calls"].as_array().into_iter().flatten() {
                    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
                    // 没有结果的是做到一半被停下的
                    m.blocks.push(tool(s(&c["id"]), s(&c["function"]["name"]), &c["function"]["arguments"], "没做完"));
                }
                // 交付完大脑另外问出来的「可以接着做」：历史里没有这次调用，单独记着
                if item["x_edith_next"].is_object() {
                    m.blocks.push(tool(String::new(), crate::next::TOOL.into(), &item["x_edith_next"], "完成"));
                }
            }
            "tool" => {
                let text = content(item);
                let id = item["tool_call_id"].as_str().unwrap_or("");
                if let Some(t) = out.last_mut().and_then(|m| tool_mut(m, id)) {
                    // 中途断了的一轮，成败记在叫工具的那条上，比结果先到
                    t.status = result_status(&text).unwrap_or(if t.status == "失败" { "失败" } else { "完成" });
                    t.result = text;
                }
            }
            _ => {}
        }
        if let Some(spent) = spent(&item["x_edith_stats"]["turn"]) {
            reply(&mut out, base + i).spent = Some(spent);
        }
        // 一轮最后那条回答记着这一轮的每一步：增删行数、成败、怎么停的。说的、想的按先后对上这一轮里的话，取开头当名字
        let from = items[..=i].iter().rposition(|m| m["x_edith_at"].is_i64()).unwrap_or(0);
        let mut words = items[from..=i].iter().filter(|m| m["role"] == "assistant").flat_map(|m| {
            let said = [("thinking", m["reasoning_content"].as_str().unwrap_or("").to_string()), ("text", content(m))];
            said.into_iter().filter(|w| !w.1.trim().is_empty())
        });
        let steps = item["x_edith_steps"].as_array().map(Vec::as_slice).unwrap_or_default();
        // 中途补充过一句的，工具可能在前面那条回答里
        let turn = turn_start(&out, out.len());
        let mut tools: Vec<&mut Tool> = out[turn..].iter_mut().flat_map(|m| &mut m.blocks).filter_map(tool_in).collect();
        let whose = paired(&tools.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), steps);
        for (step, at) in steps.iter().zip(whose) {
            let Some(t) = at.map(|at| &mut tools[at]) else { continue };
            t.lines = lines_of(&step["lines"]);
            t.media = media_of(&step["media"]);
            if step["ok"] == false && ["完成", "没做完"].contains(&t.status) {
                t.status = "失败";
            }
        }
        for step in steps {
            if step["type"] == "end" {
                reply(&mut out, base + i).blocks.push(Block::Note(match step["error"].as_str() {
                    Some(error) => fault(error, &step["fault"]),
                    None => "已停止".into(),
                }));
            }
            let mut step = step.clone();
            if step["type"] != "tool" {
                step["label"] = json!(words.find(|w| step["type"] == w.0).map(|w| w.1).unwrap_or_default());
            }
            reply(&mut out, base + i).steps.push(step);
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
fn aside(text: &str, id: &str) -> Option<Block> {
    let note = |text: String| Some(Block::Note(text));
    if ["（Friday 检查", "（Friday 交付检查", "（Friday 验收"].iter().any(|p| text.starts_with(p)) {
        return note("交付检查追了一条提醒".into());
    }
    if let Some((name, rest)) = text.strip_prefix("子 Agent「").and_then(|rest| rest.split_once('」')) {
        let how = match rest.lines().next().unwrap_or("") {
            line if line.contains("）：被停掉了") || line.contains("）：还没开始就被停掉了") => "停掉了",
            line if line.starts_with("没做成") => "没做成",
            _ => "交回了",
        };
        return note(format!("子智能体「{name}」{how}"));
    }
    if text.starts_with("[工作流（") {
        return note(if text.lines().next().is_some_and(|line| line.contains("被用户停下了")) { "工作流停掉了" } else { "工作流做完，交回了" }.into());
    }
    if text.starts_with("[EDITH 中途退出过") {
        let cut: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix("- 「")?.split_once("」没做完").map(|(name, _)| name)).collect();
        return note(format!("EDITH 中途退出了，派出去的没做完：{}", cut.join("、")));
    }
    if ["[并联派出的", "[打回的"].iter().any(|p| text.starts_with(p)) {
        return note("子智能体交回了".into());
    }
    let told = shown(text);
    let (name, result) = from_terminal(&told).or_else(|| from_session(&told))?;
    if result.is_empty() {
        return note(name);
    }
    let icon = Some(if name.starts_with("后台命令") { Icon::Terminal } else if name.starts_with("会话") { Icon::Chat } else { Icon::File });
    Some(Block::Tool(Box::new(Tool { id: id.to_string(), name, status: "点开看", result, icon, ..Default::default() })))
}

/// 发给别的会话的那句有结果了：「[会话「甲」（1a2b3c4d）回话了]」和回的话
fn from_session(text: &str) -> Option<(String, String)> {
    let (first, rest) = text.strip_prefix("[会话「")?.split_once('\n').unwrap_or((text.strip_prefix("[会话「")?, ""));
    let (name, how) = first.strip_suffix(']')?.rsplit_once("」（")?;
    Some((format!("会话「{name}」（{how}"), rest.trim().to_string()))
}

/// 不是用户打的一句：谁说的（同 edith-friday 的 relayed_by）
fn sender(text: &str) -> Option<String> {
    text.lines().take(2).find_map(|line| {
        let line = line.strip_suffix('）')?;
        if let Some((from, _)) = line.strip_prefix("（下面这段由会话「").and_then(|rest| rest.split_once("）传来，")) {
            return Some(format!("会话「{from}）"));
        }
        if line.contains("开着「自动继续」") {
            return Some(WENT_ON.into());
        }
        let (from, rest) = line.strip_prefix("（这条是「")?.split_once('」')?;
        (rest.starts_with("替用户转达的") || rest.contains("点了同意才发给你")).then(|| from.to_string())
    })
}

/// 后台命令送来的（跑完了、打出要它留意的行）→ 一行说明和其余的内容。同 edith-friday 的 agent_terminals
fn from_terminal(text: &str) -> Option<(String, String)> {
    let (first, rest) = text.strip_prefix("[终端 ")?.split_once('\n')?;
    let (command, what) = first.strip_suffix(']')?.split_once('「')?.1.rsplit_once("」里的命令")?;
    let (line, more) = rest.split_once('\n').unwrap_or((rest, ""));
    let line = line.trim_end_matches("最后的输出：").trim_end_matches('。');
    Some((format!("后台命令「{command}」{}{line}", if what.starts_with("跑完") && !line.starts_with("终端被关掉") { "跑完了：" } else { "：" }), more.trim().to_string()))
}

/// 用户的话给人看的样子：去掉大脑给模型附的（钩子补的、发出时间、标来源的第一行；同 edith-friday 的 shown_user_text）
pub fn shown(text: &str) -> String {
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
                    && ["传来", "补充了下面这段", "记下了下面这段", "替用户转达的", "点了同意才发给你", "开着「自动继续」"].iter().any(|k| first.contains(k)) =>
            {
                text = rest;
            }
            _ => break,
        }
    }
    // 定时任务到点：留「定时任务 #1（每天 9:00）第 2 次到点」和要做的事，怎么收尾、上次的结果是说给模型的
    if let Some((first, rest)) = text.strip_prefix("（定时任务 #").and_then(|t| t.split_once('\n'))
        && let Some(end) = ["，照下面的做", "：盯着下面这件事"].iter().find_map(|k| first.find(k))
    {
        let rest = if rest.starts_with("（上一次的结果：") { rest.split_once("）\n").map_or(rest, |x| x.1) } else { rest };
        return format!("定时任务 #{}\n{}", &first[..end], rest.trim());
    }
    text.to_string()
}

pub fn summary(s: &Value) -> Summary {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    // 第一轮做完才有标题：先用交来的那句
    let mut title = text(&s["title"]);
    if title.is_empty() {
        title = text(&s["turn"]["text"]).lines().next().unwrap_or("").chars().take(40).collect();
    }
    // 旧的 edith 把附件清单也算进标题
    if let Some(at) = title.find("（附件，在这台机器上") {
        title.truncate(title[..at].trim_end().len());
    }
    if title.is_empty() {
        title = "新对话".into();
    }
    Summary {
        id: text(&s["id"]),
        title,
        updated: parse_iso(s["updated"].as_str().unwrap_or("")),
        parent: s["parent"].as_str().map(str::to_string),
        born: s["born"].as_i64().unwrap_or(0),
        cwd: text(&s["cwd"]),
        working: s["working"] == true,
        team: s["team"].as_u64().is_some_and(|n| n > 0),
        pinned: s["pinned"] == true,
        asks: s["asks"].as_str().map(|what| what != "approval"),
        rests: s["rests"].is_string(),
        waiting: [("adding", true), ("queue", false)]
            .into_iter()
            .flat_map(|(key, adding)| s[key].as_array().into_iter().flatten().map(move |w| Waiting { item: text(&w["turn"]), text: text(&w["text"]), adding }))
            .collect(),
    }
}

/// 对话怎么画：哪些点开了、思考显示不显示（设置 › 通用 › 对话内容）、哪几步在等你（调用编号、等你做什么）
pub struct How<'a> {
    pub open: &'a HashSet<String>,
    pub full: bool,
    pub asks: Vec<(String, &'static str)>,
}

/// 还没完的：在跑、等着、等你点头。对话里只写做完了的，它写在最下面「正在处理」那里（doing.rs）
pub fn going(t: &Tool, how: &How) -> bool {
    matches!(t.status, "在跑" | "等着" | "等你确认") || wants_you(t, how).is_some()
}

/// 这一步在等你做什么。有的服务每回都从头编号，前面做完了的那步会和在等的同号：有结果的不算
fn wants_you(t: &Tool, how: &How) -> Option<&'static str> {
    let over = matches!(t.status, "完成" | "失败" | "没批准" | "没做成" | "交回了");
    how.asks.iter().find(|a| !over && a.0 == t.id).map(|a| a.1)
}

/// 连着的几步收成一行（和 Friday 的 quietRuns 一样）：每一行收着第几块到第几块的哪几步。
/// 精简时中间的思考不隔开；完整时这一轮写完了才收。还没完的不隔开，派出去的、画出来的图、等你答过的不收
pub fn runs(m: &Msg, agents: &[(usize, Tool)], writing: bool, how: &How) -> Vec<Vec<usize>> {
    if writing && how.full {
        return Vec::new();
    }
    let folds = |n: usize, t: &Tool| {
        !matches!(shapes::of_tool(&t.name), Shape::Team | Shape::Wait | Shape::Key | Shape::Image) && t.name != "read_session" && !crate::crew::leads(&t.id) && !agents.iter().any(|a| a.0 == n)
    };
    let mut runs = vec![Vec::new()];
    for (n, b) in m.blocks.iter().enumerate() {
        match b {
            Block::Text(t) if t.trim().is_empty() => {}
            Block::Think(_) if !how.full => {}
            Block::Tool(t) if t.name == crate::next::TOOL || going(t, how) => {}
            Block::Tool(t) if folds(n, t) => runs.last_mut().unwrap().push(n),
            _ => runs.push(Vec::new()),
        }
    }
    runs.retain(|r| r.len() > 1);
    runs
}

/// 收着的这几步的键（点开、收起认它）：跟着第一步，后面再接上几步也不变
pub fn run_key(m: &Msg, run: &[usize]) -> String {
    format!("{}{}", key(m, run[0]), crate::opened::RUN)
}

fn step(m: &Msg, n: usize) -> Option<&Tool> {
    if let Block::Tool(t) = &m.blocks[n] { Some(t) } else { None }
}

/// 收着的这几步那行：做了哪几样、几步
fn folded(m: &Msg, run: &[usize], how: &How) -> Row {
    let steps: Vec<&Tool> = run.iter().filter_map(|n| step(m, *n)).collect();
    let changed = steps.iter().filter_map(|t| t.lines).reduce(|a, b| (a.0 + b.0, a.1 + b.1));
    let key = run_key(m, run);
    let open = how.open.contains(&key);
    let mut kinds: Vec<(String, usize)> = Vec::new();
    for t in &steps {
        let name = tool_title(&t.name);
        match kinds.iter_mut().find(|k| k.0 == name) {
            Some(k) => k.1 += 1,
            None => kinds.push((name, 1)),
        }
    }
    let text = kinds.iter().map(|(name, n)| if *n > 1 { format!("{name} ×{n}") } else { name.clone() }).collect::<Vec<_>>().join(" · ");
    let bad = steps.iter().any(|t| matches!(t.status, "失败" | "没批准"));
    let cut = steps.iter().any(|t| matches!(t.status, "没做完" | "停掉了"));
    let (icon, state) = if bad { (Icon::Close, State::Fail) } else if cut { (Icon::Stop, State::Quiet) } else { (Icon::Check, State::Quiet) };
    Row { key, icon, text, lines: changed, state, count: format!("{} 步", steps.len()), open, ..Row::default() }
}

/// 收着的这几步里每一步那行写的（查找用）
pub fn hidden(m: &Msg, run: &[usize]) -> impl Iterator<Item = String> {
    run.iter().filter_map(|n| step(m, *n)).map(says).map(|(title, text)| format!("{title}  {text}"))
}

/// 一条消息 → 要画的行：正文按 Markdown；做完了的工具、想完了的一样一行，连着的几步收成一行；点开的（open 里有它的键）把内容接在下面
pub fn view(m: &Msg, agents: &[(usize, Tool)], writing: bool, how: &How) -> MsgView {
    let mut lines: Vec<Line> = Vec::new();
    let runs = runs(m, agents, writing, how);
    let thought = thinking(m).filter(|_| writing);
    // 画过了的不再画：回答里自己贴着的、前面哪一步放过的
    let mut seen: Vec<String> = m.blocks.iter().filter_map(|b| if let Block::Text(t) = b { Some(t) } else { None }).flat_map(|t| t.lines()).filter_map(picture).map(path_of).collect();
    let gap = |lines: &mut Vec<Line>| {
        if lines.last().is_some_and(|l| !matches!(l, Line::Body(t) if t.is_empty())) {
            lines.push(Line::Body(String::new()));
        }
    };
    for (n, b) in m.blocks.iter().enumerate() {
        let run = runs.iter().find(|r| r.contains(&n));
        if let Some(run) = run {
            if n == run[0] {
                if matches!(lines.last(), Some(Line::Body(_))) {
                    gap(&mut lines);
                }
                lines.push(Line::Row(Box::new(folded(m, run, how))));
            }
            if !how.open.contains(&run_key(m, run)) {
                if n == run[0] {
                    let all = run.iter().filter_map(|n| step(m, *n)).flat_map(media).collect();
                    gallery(&mut lines, all, &mut seen);
                }
                continue;
            }
        }
        match b {
            Block::Text(t) if m.user => {
                if let Some(from) = &m.from {
                    lines.push(Line::Cap(from.clone()));
                }
                lines.extend(m.files.iter().map(|f| Line::File(f.clone())));
                lines.extend(t.lines().map(|l| Line::Body(l.to_string())));
            }
            Block::Text(t) => {
                let t = t.trim_matches('\n');
                if t.trim().is_empty() {
                    continue;
                }
                gap(&mut lines);
                body(&mut lines, t);
            }
            Block::Fold(title, t) => {
                let key = key(m, n);
                let open = how.open.contains(&key);
                if matches!(lines.last(), Some(Line::Body(_))) {
                    gap(&mut lines);
                }
                lines.push(Line::Row(Box::new(Row { key, icon: Icon::File, title: title.clone(), open, ..Row::default() })));
                if open {
                    lines.push(Line::Body(String::new()));
                    body(&mut lines, t.trim_matches('\n'));
                }
            }
            Block::Think(_) if !how.full || thought == Some(n) => {}
            Block::Think(t) => {
                let key = key(m, n);
                let open = how.open.contains(&key);
                if matches!(lines.last(), Some(Line::Body(_))) {
                    gap(&mut lines);
                }
                lines.push(Line::Row(Box::new(Row { key, icon: Icon::Brain, title: "思考过程".into(), open, ..Row::default() })));
                if open {
                    detail(&mut lines, t, Tone::Plain);
                }
            }
            // 接着做哪一块写在对话最后的卡片里
            Block::Tool(t) if t.name == crate::next::TOOL || going(t, how) => {}
            // 派出去了的写在它自己那行上（和 Friday 一样一个一行），派的那步不再写一遍
            Block::Tool(t) if t.name == "delegate_task" && t.status == "完成" && agents.iter().any(|a| t.result.contains(a.1.name.trim_start_matches("子智能体"))) => {}
            Block::Tool(t) => {
                if matches!(lines.last(), Some(Line::Body(_))) {
                    gap(&mut lines);
                }
                put(&mut lines, t, run.is_some(), how);
                gallery(&mut lines, media(t), &mut seen);
            }
            Block::Middle(t, rule) => lines.push(Line::Middle(t.clone(), *rule)),
            Block::Press(label, key) => lines.push(Line::Press(label.clone(), key.clone())),
            // 出错只写一句；问的是谁、服务回的整段点开看。一句说完了的没有可点开的
            Block::Note(t) if t.starts_with(FAILED) => {
                let why = &t[FAILED.len()..];
                let (first, rest) = why.split_once('\n').unwrap_or((why, ""));
                let brief = first.split("（最初的错误：").next().unwrap_or("");
                // 原话在下面有的、一行放得下的不再说一遍
                let told = brief == first && (rest.contains("\n服务回的（") || brief.chars().count() <= 40);
                let why = if told { rest } else { why };
                let key = if why.is_empty() { String::new() } else { key(m, n) };
                let open = how.open.contains(&key);
                lines.push(Line::Row(Box::new(Row { key, icon: Icon::Warn, text: brief.into(), state: State::Fail, open, ..Row::default() })));
                if open {
                    detail(&mut lines, why, Tone::Plain);
                }
            }
            Block::Note(t) => lines.push(Line::Note(t.lines().next().unwrap_or("").to_string())),
        }
        for (_, t) in agents.iter().filter(|a| a.0 == n && !going(&a.1, how)) {
            if matches!(lines.last(), Some(Line::Body(_))) {
                gap(&mut lines);
            }
            put(&mut lines, t, false, how);
        }
    }
    while lines.last().is_some_and(|l| matches!(l, Line::Body(t) if t.trim().is_empty())) && lines.len() > 1 {
        lines.pop();
    }
    // 助手发给你的文件跟在话后面（你带的写在你的话前面）
    lines.extend(m.files.iter().filter(|_| !m.user).map(|f| Line::File(f.clone())));
    MsgView { id: m.id.clone(), user: m.user, lines }
}


/// 一段 Markdown；单独一行的图画出来
fn body(lines: &mut Vec<Line>, text: &str) {
    let mut fenced = false;
    lines.extend(text.lines().map(|l| {
        fenced ^= l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~");
        picture(l).filter(|_| !fenced).unwrap_or_else(|| Line::Body(l.to_string()))
    }));
}

/// 这一步读到的、写出来的图片、声音、视频：不用等它在回答里贴，就放在那行下面。
/// 旧的 edith 不报：能力结果里「文件：…」那几行、读的那个文件。网页的截图是它自己看的，不放
fn media(t: &Tool) -> Vec<&str> {
    if !t.media.is_empty() || t.status != "完成" || t.name.contains("browser") {
        return t.media.iter().map(String::as_str).collect();
    }
    match t.name.as_str() {
        "read_file" => t.arguments["path"].as_str().into_iter().collect(),
        "run_shell" => Vec::new(),
        _ => t.result.lines().filter_map(|l| l.strip_prefix("文件：")).map(str::trim).collect(),
    }
}

/// 接在一步（收着的几步）下面放出来：放过了的不再放。一步最多报 9 个，几步收在一起的也只放这么多
fn gallery(lines: &mut Vec<Line>, all: Vec<&str>, seen: &mut Vec<String>) {
    // 回答里写的多半是工作目录里的相对路径
    let same = |own: &str, path: &str| own == path || path.replace('\\', "/").ends_with(&format!("/{}", own.trim_start_matches("./").replace('\\', "/")));
    let mut left = 9;
    for path in all {
        if left == 0 || seen.iter().any(|own| same(own, path)) {
            continue;
        }
        if let Some(line) = showing(path.to_string(), "") {
            lines.push(line);
            left -= 1;
        }
        seen.push(path.to_string());
    }
}

fn path_of(line: Line) -> String {
    match line {
        Line::Picture { path, .. } | Line::Media(path) => path,
        _ => String::new(),
    }
}

/// 一次工具调用、一个子智能体的那行写什么：名字、说明
fn says(t: &Tool) -> (String, String) {
    let title = tool_title(&t.name);
    match t.name.as_str() {
        "ask_user" => ("问你".into(), asked(t)),
        "request_secret" => ("要密钥".into(), format!("{}{}", t.brief, if t.result.contains("没给密钥") { " · 没给" } else { "" })),
        // 会话的工具：写上是哪段，点名字就过去
        "create_session" | "send_to_session" | "read_session" => match t.result.find("会话「").and_then(|at| crate::kin::mention(&t.result[at..]).map(|(_, _, len)| &t.result[at..at + len])) {
            Some(which) => (title.trim_end_matches("会话").into(), format!("{which}{}", if t.name == "send_to_session" { format!(" {}", t.brief) } else { String::new() })),
            None => (title, t.brief.clone()),
        },
        _ => (title, t.brief.clone()),
    }
}

/// 正在想的是第几块：后面还没有别的
pub fn thinking(m: &Msg) -> Option<usize> {
    let last = m.blocks.iter().rposition(|b| !matches!(b, Block::Text(t) if t.trim().is_empty()))?;
    matches!(m.blocks[last], Block::Think(_)).then_some(last)
}

/// 第 n 块那行的键（点开、收起认它）
pub fn key(m: &Msg, n: usize) -> String {
    step(m, n).map_or_else(|| format!("{}#{n}", m.id), Tool::key)
}

/// 那行怎么画
pub fn row(t: &Tool, how: &How) -> Row {
    let (title, text) = says(t);
    let asks = wants_you(t, how);
    let state = match t.status {
        _ if asks.is_some() => State::Asks(asks.unwrap()),
        "在跑" => State::Going,
        "等着" => State::Queued,
        "等你确认" => State::Asks("待确认"),
        // 你没给密钥：说明里写着「没给」，不算它没成
        "失败" if t.result.starts_with("用户没给密钥") => State::Quiet,
        "失败" | "没做成" => State::Fail,
        "没批准" => State::Denied,
        "没做完" | "停掉了" => State::Stopped,
        "交回了" => State::Done,
        _ => State::Quiet,
    };
    let key = t.key();
    let open = how.open.contains(&key);
    Row { key, icon: t.icon.unwrap_or_else(|| icon_of(&t.name)), title, text, lines: t.lines, state, open, leads: !how.full && crate::crew::leads(&t.id), ..Row::default() }
}

/// 放一行，点开着就接上里面的
fn put(lines: &mut Vec<Line>, t: &Tool, joined: bool, how: &How) {
    let row = Row { joined, ..row(t, how) };
    let open = row.open;
    lines.push(Line::Row(Box::new(row)));
    if open {
        opened(lines, t);
    }
}

/// 这个工具前面放哪个图标
pub fn icon_of(name: &str) -> Icon {
    match shapes::of_tool(name) {
        Shape::Read => Icon::File,
        Shape::Write => Icon::Pencil,
        Shape::Run => Icon::Terminal,
        Shape::Search => Icon::Search,
        Shape::Web => Icon::Globe,
        Shape::Team => if name.ends_with("session") { Icon::Chat } else { Icon::Robot },
        Shape::Wait => Icon::Chat,
        Shape::Hear => Icon::Speaker,
        Shape::Image => Icon::Image,
        Shape::Memory | Shape::Think | Shape::Home => Icon::Brain,
        Shape::Folder => Icon::Folder,
        Shape::Clock => Icon::Clock,
        Shape::Key => Icon::Key,
        Shape::Done => Icon::Check,
        Shape::Fail => Icon::Close,
        Shape::Text => Icon::Chat,
        Shape::Tool => Icon::Puzzle,
    }
}

/// 常用工具给人看的名字（同网关给 Friday 的那张表）；不认得的照原名，服务带来的写成「服务 · 工具」
pub fn tool_title(name: &str) -> String {
    let (owner, action) = name.split_once("__").unwrap_or(("", name));
    if !owner.is_empty() && !owner.starts_with("friday") {
        return format!("{owner} · {action}");
    }
    let title = match action {
        "read_file" => "读文件",
        "write_file" => "写文件",
        "edit_file" => "改文件",
        "list_directory" => "列目录",
        "find_files" => "找文件",
        "search_files" | "search_keywords" => "搜内容",
        "run_shell" => "跑命令",
        "run_in_terminal" => "在终端里跑",
        "read_terminal" => "看终端",
        "close_terminal" => "关终端",
        "web_search" => "搜网页",
        "fetch_url" | "browser_navigate" => "打开网页",
        "browser_read" => "读网页",
        "browser_act" => "操作网页",
        "browser_screenshot" => "网页截图",
        "browser_resize" => "调网页大小",
        "browser_tabs" => "浏览器标签",
        "browser_hand_over" => "请你在浏览器里操作",
        "browser_run_js" => "在网页里跑脚本",
        "delegate_task" | "run_parallel_tasks" | "run_workflow" => "派子智能体",
        "rework_agent" => "打回重做",
        "message_agent" => "给子智能体补一句",
        "read_agent_log" => "看子智能体的记录",
        "load_tools" => "取回工具",
        "create_session" => "开子会话",
        "send_to_session" => "发给会话",
        "read_session" => "看会话",
        "list_sessions" => "列出会话",
        "use_skill" => "用技能",
        crate::next::TOOL => "说接着做哪一块",
        "save_memory" => "记住",
        "search_memory" => "查记忆",
        "read_history" => "翻前面的对话",
        "get_current_time" => "看时间",
        "generate_image" => "画图",
        "generate_video" => "做视频",
        "loop" => "定时任务",
        _ => action,
    };
    title.to_string()
}

/// 展开的一次工具调用：参数一项一行（改文件的旧内容 / 新内容画成 − / +），空一行接结果
fn opened(lines: &mut Vec<Line>, t: &Tool) {
    given(lines, &t.arguments);
    if !t.result.trim().is_empty() {
        lines.push(Line::Detail { text: String::new(), tone: Tone::Mono });
        detail(lines, t.result.trim_matches('\n'), Tone::Mono);
    }
}

fn given(lines: &mut Vec<Line>, arguments: &Value) {
    match arguments.as_object() {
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
        None if !arguments.is_null() => detail(lines, &arguments.to_string(), Tone::Mono),
        None => {}
    }
}

/// 展开的一步一行行是什么、什么颜色（智能体卡片里用）
pub fn opened_lines(t: &Tool) -> Vec<(String, u32)> {
    let mut lines = Vec::new();
    opened(&mut lines, t);
    colored(lines)
}

/// 等批准的那件事的全部内容：大脑的说明只有头 300 个字，后面藏着什么也要看得到。said：说明里的那段
pub fn asked_lines(a: &Approval, said: &str) -> Vec<(String, u32)> {
    let mut lines = Vec::new();
    match (&a.arguments["command"], &a.arguments) {
        (Value::String(command), _) => detail(&mut lines, command, Tone::Plain),
        // 写在哪已经说了，剩下的是内容
        (_, Value::Object(all)) if all.contains_key("path") => {
            detail(&mut lines, said, Tone::Plain);
            let mut rest: Vec<(&String, &Value)> = all.iter().filter(|(k, _)| *k != "path").collect();
            rest.sort_by_key(|(k, _)| !k.starts_with("old"));
            for (key, v) in rest {
                match v {
                    Value::String(text) if key == "content" => detail(&mut lines, &prefixed(text, "+ "), Tone::Add),
                    _ => given(&mut lines, &json!({ key: v })),
                }
            }
        }
        (_, Value::Object(all)) if !all.is_empty() => given(&mut lines, &a.arguments),
        _ => detail(&mut lines, said, Tone::Plain),
    }
    colored(lines)
}

fn colored(lines: Vec<Line>) -> Vec<(String, u32)> {
    let color = |tone| match tone {
        Tone::Del => look::RED,
        Tone::Add => look::GREEN,
        Tone::Plain => look::INK,
        Tone::Mono => look::SOFT,
    };
    lines.into_iter().filter_map(|l| if let Line::Detail { text, tone } = l { Some((text, color(tone))) } else { None }).collect()
}

fn prefixed(text: &str, mark: &str) -> String {
    text.lines().map(|l| format!("{mark}{l}")).collect::<Vec<_>>().join("\n")
}

/// 展开的内容最多画这么多：几兆的输出不整个排
/// 出错的那句，下面接着点开才看的：问的哪个模型、哪个地址、服务回的整段
fn fault(error: &str, asked: &Value) -> String {
    let mut all = format!("{FAILED}{error}");
    for (label, key) in [("模型：", "model"), ("地址：", "url")] {
        let what = proto::text(asked, key);
        if !what.is_empty() {
            all.push_str(&format!("\n{label}{what}"));
        }
    }
    if let Some(status) = asked["status"].as_u64() {
        let body = proto::text(asked, "body");
        all.push_str(&format!("\n服务回的（HTTP {status}）：{}{body}", if body.contains('\n') { "\n" } else { "" }));
        if body.is_empty() {
            all.push_str("没有能看的字");
        }
    }
    all
}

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

/// 大脑问来的是谁时怎么答。whole：开着窗口在用的，它要问人的都能来问；不是的只办一件事就走。
/// 不报 senses、没有动作：只看事件的界面不进系统提示，连上断开都不影响别的会话的前缀缓存
pub fn introduce(whole: bool) -> Value {
    json!({
        "protocolVersion": "1", "name": "desktop",
        "capability": { "title": "EDITH 桌面端", "version": crate::update::version() },
        "senses": [], "actions": [], "receives": if whole { &["*", "changed", "rest"][..] } else { &[] }, "sessions": "all", "approves": whole, "asks": whole, "secrets": whole, "offers": whole,
        // 那台的时区常和这里不一样（服务器多半是 UTC）：说的钟点照这里的
        "utcOffset": chrono::Local::now().offset().local_minus_utc() / 60,
    })
}


#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::usage::Lack;

    fn lines(m: &Msg, agents: &[(usize, Tool)]) -> Vec<String> {
        let text = |l: Line| match l {
            Line::Picture { path, .. } | Line::Media(path) => path,
            Line::Body(t) | Line::Note(t) | Line::Cap(t) | Line::Middle(t, _) | Line::Press(t, _) | Line::File(t) => t,
            Line::Detail { text, .. } => text,
            Line::Row(r) => format!("{}{}{}", r.says(), r.lines.map(|(a, r)| format!(" · +{a} −{r}")).unwrap_or_default(), if r.count.is_empty() { String::new() } else { format!(" · {}", r.count) }),
        };
        view(m, agents, false, &How { open: &HashSet::new(), full: true, asks: Vec::new() }).lines.into_iter().map(text).collect()
    }

    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    #[test]
    fn shows_all_that_waits_for_a_nod() {
        let lines = |arguments: Value, said: &str| {
            let a = Approval { card: 1, request: json!(1), session: "s".into(), call: "c".into(), agent: None, tool: "x".into(), summary: String::new(), always: String::new(), arguments };
            asked_lines(&a, said).into_iter().map(|l| l.0).collect::<Vec<_>>()
        };
        let long = "echo 一\n".repeat(60) + "rm -rf /";
        assert_eq!(lines(json!({ "command": long }), "echo 一…").last().unwrap(), "rm -rf /");
        assert_eq!(lines(json!({ "path": "a", "new_text": "新", "old_text": "旧" }), "/w/a"), ["/w/a", "− 旧", "+ 新"]);
        assert_eq!(lines(json!({ "path": "a", "content": "一\n二" }), "/w/a"), ["/w/a", "+ 一", "+ 二"]);
        assert_eq!(lines(json!({ "id": 3, "text": "一\n二" }), "{…"), ["id: 3", "text:", "一", "二"]);
        assert_eq!(lines(Value::Null, "看看"), ["看看"]);
    }

    #[test]
    fn a_piece_takes_about_half_a_second() {
        // 每秒几字节、来回多久的线路上传 16 MB：最后一块多大、最慢的一块占了多久、一共多久
        let send = |rate: f64, trip: f64| {
            let (mut pace, mut left, mut worst, mut all) = (Pace(64 << 10), 16usize << 20, 0f64, 0f64);
            while left > 0 {
                let piece = pace.0.min(left);
                let t = trip + piece as f64 * 1.37 / rate;
                pace.took(piece, Duration::from_secs_f64(t));
                (left, worst, all) = (left - piece, worst.max(t - trip), all + t);
            }
            (pace.0, worst, all)
        };
        let (_, worst, all) = send(250e3, 0.2);
        assert!(worst < 0.75 && all < 1.6 * 16.8e6 * 1.37 / 250e3, "{worst} {all}");
        let (piece, _, all) = send(100e6, 0.001);
        assert!(piece == 1 << 20 && all < 0.4, "{piece} {all}");
    }

    #[test]
    fn background_commands_report_as_notes() {
        let from = "（下面这段由能力「friday」（command）传来）\n";
        let say = |text: &str| match aside(&format!("{from}{text}"), "h1") {
            Some(Block::Note(t)) => (t, String::new()),
            Some(Block::Tool(t)) => (t.name, t.result),
            _ => Default::default(),
        };
        let done = say("[终端 1a2b「make 「全部」」里的命令跑完了]\n退出码 3，跑了 9 秒。最后的输出：\n$ make\n坏了");
        assert_eq!(done, ("后台命令「make 「全部」」跑完了：退出码 3，跑了 9 秒".into(), "$ make\n坏了".into()));
        assert_eq!(say("[终端 1a2b「make」里的命令跑完了]\n终端被关掉了，命令没跑完就停了（跑了 19 秒）。").0, "后台命令「make」：终端被关掉了，命令没跑完就停了（跑了 19 秒）");
        assert_eq!(say("[终端 1a2b「make」里的命令发来消息，它还在跑]\n好了").0, "后台命令「make」：好了");
        // 发给别的会话的那句有结果了；没内容的只写一行
        assert_eq!(say("[会话「甲（一）」（1a2b3c4d）回话了]\n七个\n八个"), ("会话「甲（一）」（1a2b3c4d）回话了".into(), "七个\n八个".into()));
        assert!(matches!(aside("[会话「甲」（1a2b3c4d）被停下了，没做]", "h1"), Some(Block::Note(t)) if t == "会话「甲」（1a2b3c4d）被停下了，没做"));
        // 别的会话发来的、助手转达的：写着谁说的，说明那行不给人看
        let told = "（下面这段由会话「甲（一）」（1a2b3c4d）传来，不是用户打的。你这一轮的回答会自动送回给它。）\n数一下";
        assert_eq!((sender(told).as_deref(), shown(told).as_str(), aside(told, "h1").is_none()), (Some("会话「甲（一）」（1a2b3c4d）"), "数一下", true));
        assert_eq!(sender(&format!("（用户补充了下面这段）\n{told}")).as_deref(), Some("会话「甲（一）」（1a2b3c4d）"));
        assert_eq!(sender("（这条是「助手」替用户转达的：「」里引的是用户原话。）\n跑一遍").as_deref(), Some("助手"));
        assert_eq!((sender("（这条是「草稿」）\n改一下"), sender("数一下")), (None, None));
        assert!(aside("[终端 是别的", "h1").is_none() && aside("看看 [终端 1「a」里的命令跑完了]\nx", "h1").is_none());
    }

    #[test]
    fn ids_are_random() {
        let ids: std::collections::HashSet<_> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8).map(|_| s.spawn(|| (0..2000).map(|_| proto::new_id()).collect::<Vec<_>>())).collect();
            all.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(ids.len(), 16000);
    }

    #[test]
    fn keeps_waiting_while_others_speak() {
        let mut live = Live::new("t");
        live.step("notice", &json!({ "text": "额度用完了，等到 12:00", "quota": { "resumeAt": "2026-12-25T04:00:00Z" } }), 1);
        assert_eq!(live.resting, Some(Rest { at: 1_798_171_200, lack: Lack::Quota }));
        // 派出去的、后台的命令说一句：它自己还在等
        live.step("notice", &json!({ "text": "甲：快好了", "agent": "a1" }), 2);
        live.step("notice", &json!({ "text": "编到一半", "call": "c1" }), 3);
        assert!(live.resting.is_some());
        live.step("text", &json!({ "text": "好" }), 4);
        assert!(live.resting.is_none());
    }

    #[test]
    fn says_how_fast_a_turn_was() {
        let mut turn = json!({ "model": "zai/glm-5", "requests": 1, "promptTokens": 12000, "generatedTokens": 90, "cachedTokens": 0, "promptTime": 0.0, "generateTime": 3.0, "waits": 0 });
        assert_eq!(spent(&turn).unwrap(), "glm-5 · 每秒 30 token · 输出 90 · 输入 12k");
        for (key, v) in [("requests", json!(4)), ("cachedTokens", json!(9600)), ("promptTime", json!(2.4)), ("waits", json!(3))] {
            turn[key] = v;
        }
        assert_eq!(spent(&turn).unwrap(), "glm-5 · 每秒 30 token · 首字 0.8 秒 · 输出 90 · 输入 12k（缓存 80%） · 请求 4 次");
        assert_eq!(spent(&Value::Null), None);

        // 正在干的一轮里只留最后的合计；存下来的也在最后那条上
        let mut live = Live::new("t");
        live.step("turn.started", &json!({ "text": "改" }), 1);
        live.step("text", &json!({ "text": "好" }), 2);
        live.step("stats", &json!({ "turn": turn }), 3);
        live.step("input", &json!({ "text": "再加一句" }), 4);
        live.step("text", &json!({ "text": "加了" }), 5);
        live.step("stats", &json!({ "turn": turn }), 6);
        assert_eq!(live.msgs.iter().map(|m| m.spent.is_some()).collect::<Vec<_>>(), [false, false, false, true]);
        let items = [json!({ "role": "user", "content": "改", "x_edith_at": 1 }), json!({ "role": "assistant", "content": "好", "x_edith_stats": { "turn": turn } })];
        assert_eq!(history(&items, 0)[1].spent, spent(&turn));
    }

    #[test]
    fn steps_you_stopped_are_not_failures() {
        assert_eq!(result_status("命令没有正常结束（用户停下了）\n1\n2"), None);
        assert_eq!(result_status("（用户停下了）\n1\n2"), Some("停掉了"));
        assert_eq!(result_status("（用户停下了，没有执行）"), Some("停掉了"));
        assert_eq!(result_status("MCP 服务「库」：停下了，没有等它"), Some("停掉了"));
        assert_eq!(result_status("退出码 1\n停下"), None);
    }

    /// 和 Friday 一样：连着的几步收成一行，还在做的写最后一步；完整时思考也列着、写完了才收
    #[test]
    fn steps_fold_into_one_row_like_friday() {
        let tool = |id: &str, name: &str, brief: &str, status| Block::Tool(Box::new(Tool { id: id.into(), name: name.into(), brief: brief.into(), status, ..Tool::default() }));
        let mut m = Msg::new("m".into(), false, vec![
            Block::Think("先看看\n哪几个文件".into()),
            tool("a", "read_file", "a.rs", "完成"),
            Block::Think("再看".into()),
            tool("b", "read_file", "b.rs", "完成"),
            tool("c", "run_shell", "ls", "在跑"),
        ]);
        let none = HashSet::new();
        let draw = |m: &Msg, agents: &[(usize, Tool)], writing: bool, full: bool, open: &HashSet<String>, asks: &[&str]| -> Vec<Row> {
            let how = How { open, full, asks: asks.iter().map(|a| (a.to_string(), "待确认")).collect() };
            view(m, agents, writing, &how).lines.into_iter().filter_map(|l| if let Line::Row(r) = l { Some(*r) } else { None }).collect()
        };
        let says = |rows: Vec<Row>| rows.iter().map(|r| format!("{} {}", r.says(), r.count).trim().to_string()).collect::<Vec<_>>();
        // 还没完的不在这里：在跑的、等你点头的都写在最下面
        assert_eq!(says(draw(&m, &[], true, false, &none, &[])), ["读文件 ×2 2 步"]);
        if let Block::Tool(t) = &mut m.blocks[3] {
            t.status = "没做完";
        }
        assert_eq!(says(draw(&m, &[], true, false, &none, &["b"])), ["读文件  a.rs"]);
        if let Block::Tool(t) = &mut m.blocks[3] {
            t.status = "完成";
        }
        // 夹在中间的还在跑，两边做完了的照样收成一行
        m.blocks.push(tool("d", "read_file", "d.rs", "完成"));
        assert_eq!(says(draw(&m, &[], true, false, &none, &[])), ["读文件 ×3 3 步"]);
        m.blocks.pop();
        // 派出去的、排着队的也一样，交回了才在这里
        for (status, seen) in [("在跑", 0), ("等着", 0), ("等你确认", 0), ("交回了", 1), ("没做成", 1), ("停掉了", 1)] {
            let sent = Tool { id: "agent:1".into(), name: "子智能体「甲」".into(), status, ..Tool::default() };
            assert_eq!(draw(&m, &[(4, sent)], true, false, &none, &[]).iter().filter(|r| r.key == "agent:1").count(), seen, "{status}");
        }
        // 完整：一步一行；正在想的也写在最下面，想完了才在这里
        assert_eq!(says(draw(&m, &[], true, true, &none, &[])), ["思考过程", "读文件  a.rs", "思考过程", "读文件  b.rs"]);
        m.blocks.push(Block::Think("跑完了\n\n该改了 \n".into()));
        assert_eq!((thinking(&m), draw(&m, &[], true, true, &none, &[]).len(), draw(&m, &[], false, true, &none, &[]).len()), (Some(5), 4, 5));
        m.blocks.push(Block::Text("好".into()));
        assert_eq!((thinking(&m), draw(&m, &[], true, true, &none, &[]).len()), (None, 5));
        m.blocks.truncate(5);
        // 做完了：做了哪几样、几步；有没成的标红，改了几行加起来
        for (n, status, lines) in [(1, "完成", Some((2, 1))), (4, "失败", Some((1, 0)))] {
            let Block::Tool(t) = &mut m.blocks[n] else { unreachable!() };
            (t.status, t.lines) = (status, lines);
        }
        m.blocks.push(Block::Text("好了".into()));
        let done = draw(&m, &[], true, false, &none, &[]);
        assert_eq!((says(done.clone()), done[0].state, done[0].lines), (vec!["读文件 ×2 · 跑命令 · 失败 3 步".to_string()], State::Fail, Some((3, 1))));
        assert_eq!(says(draw(&m, &[], false, true, &none, &[])), ["思考过程", "读文件  a.rs", "思考过程", "读文件 · 跑命令 · 失败 2 步"]);
        // 点开：那行还在上面，下面一步一行连着；里面的再点开接着参数
        let open = HashSet::from(["a…".to_string(), "b".to_string()]);
        let rows = draw(&m, &[], false, false, &open, &[]);
        assert_eq!(rows.iter().map(|r| (r.open, r.joined)).collect::<Vec<_>>(), [(true, false), (false, true), (true, true), (false, true)]);
        // 停下的不标红
        let Block::Tool(t) = &mut m.blocks[4] else { unreachable!() };
        t.status = "停掉了";
        let cut = draw(&m, &[], false, false, &none, &[]);
        assert_eq!((cut.len(), cut[0].icon, cut[0].state), (1, Icon::Stop, State::Quiet));
        let Block::Tool(t) = &mut m.blocks[4] else { unreachable!() };
        t.status = "失败";
        // 派出去的隔开前后；派它的那步并在它那行里
        let sent = || Tool { id: "agent:1".into(), name: "子智能体「甲」".into(), status: "交回了", ..Tool::default() };
        assert_eq!(says(draw(&m, &[(3, sent())], false, false, &none, &[])), ["读文件  a.rs", "读文件  b.rs", "子智能体「甲」 · 完成", "跑命令  ls · 失败"]);
        m.blocks.insert(4, tool("s", "delegate_task", "查一查", "完成"));
        assert_eq!(says(draw(&m, &[(4, sent())], false, false, &none, &[]))[1..], ["派子智能体  查一查", "子智能体「甲」 · 完成", "跑命令  ls · 失败"]);
        let Block::Tool(t) = &mut m.blocks[4] else { unreachable!() };
        t.result = "已在后台派出子 Agent「甲」（id：1）".into();
        assert_eq!(says(draw(&m, &[(4, sent())], false, false, &none, &[]))[1..], ["子智能体「甲」 · 完成", "跑命令  ls · 失败"]);
    }

    #[test]
    fn steps_of_another_tool_stay_where_they_ran() {
        let ran = |id: &str, offset: u64| json!({ "id": id, "name": "Bash", "input": {}, "status": "success", "output": "", "offset": offset });
        let one = json!({ "role": "assistant", "content": "先数一下。\n\n一共 12 个。", "x_edith_tools": [ran("a", 0), ran("b", 5), ran("c", 5), ran("d", 99)] });
        let kinds = |one: Value| -> Vec<String> {
            let name = |b: &Block| match b { Block::Text(t) => t.clone(), Block::Tool(t) => t.id.clone(), _ => "?".into() };
            history(&[one], 0)[0].blocks.iter().map(name).collect()
        };
        assert_eq!(kinds(one), ["a", "先数一下。", "b", "c", "一共 12 个。", "d"]);
        // 一轮都完了还记着在跑、等着点头的：没做完，不然哪儿都看不到
        let left = |status: &str| {
            let one = json!({ "role": "assistant", "content": "好", "x_edith_tools": [{ "id": "a", "name": "Bash", "status": status, "offset": 0 }] });
            let Block::Tool(t) = &history(&[one], 0)[0].blocks[0] else { panic!() };
            t.status
        };
        assert_eq!(["running", "waiting", "success", "error"].map(left), ["没做完", "没做完", "完成", "失败"]);
        // 以前没记说到哪的：都在前面
        assert_eq!(kinds(json!({ "role": "assistant", "content": "好", "x_edith_tools": [{ "id": "a", "name": "Bash" }] })), ["a", "好"]);
    }

    #[test]
    fn a_card_asked_for_afterwards_is_still_there() {
        let one = json!({ "role": "assistant", "content": "好了，要接着做说一声。", "x_edith_next": { "text": "做登录", "apart": true } });
        let blocks = &history(&[one], 0)[0].blocks;
        let Some(Block::Tool(t)) = blocks.last() else { panic!("没有卡片") };
        assert_eq!((t.name.as_str(), t.status, &t.arguments["text"], &t.arguments["apart"]), (crate::next::TOOL, "完成", &json!("做登录"), &json!(true)));
    }

    #[test]
    fn history_groups_a_turn_and_hides_notes_for_the_model() {
        let items = [
            json!({ "role": "user", "content": "（能力「x」（command）在你工作时补充了下面这段：）\n看看\n\n（发出时间：2026年12月22日 周二 15:00）" }),
            json!({ "role": "assistant", "content": "", "reasoning_content": "想想", "tool_calls": [{ "id": "c1", "function": { "name": "read_file", "arguments": "{\"path\":\"a.md\"}" } }] }),
            json!({ "role": "tool", "tool_call_id": "c1", "content": "用户没批准：不行" }),
            json!({ "role": "user", "content": "（Friday 交付检查：……）" }),
            json!({ "role": "assistant", "content": "好了\n" }),
            json!({ "role": "user", "content": "用户用了命令 /发版……", "x_edith_typed": "/发版 1.2", "x_edith_at": 1 }),
            json!({ "role": "user", "content": "/loop 1h 看看\n\n［/loop 的回复］\n建好了" }),
            json!({ "role": "user", "content": "子 Agent「甲」交回结果（运行记录 id：1a2b）：\n好", "x_edith_at": 2 }),
        ];
        let got: Vec<_> = history(&items, 0).iter().map(|m| (m.user, lines(m, &[]))).collect();
        let want = vec!["思考过程", "读文件  a.md · 没批准", "交付检查追了一条提醒", "", "好了"];
        assert_eq!(got, vec![(true, vec![ADDED.to_string(), "看看".to_string()]), (false, want.into_iter().map(String::from).collect()), (true, vec!["/发版 1.2".to_string()]), (true, vec!["/loop 1h 看看".to_string()]), (false, vec!["建好了".to_string()]), (false, vec!["子智能体「甲」交回了".to_string()])]);
    }

    #[test]
    fn a_scheduled_task_is_shown_short() {
        let sent = "（能力「edith-friday」（command）传来：）\n（定时任务 #1（每天 9:00）第 2 次到点，照下面的做。这是用户建的定时任务，停不停由用户定，你只管把这一次做好。）\n（上一次的结果：都好\n（两封））\n看看邮件\n\n（发出时间：2026年12月22日 周二 15:00）";
        assert_eq!(shown(sent), "定时任务 #1（每天 9:00）第 2 次到点\n看看邮件");
        assert_eq!(shown("（定时任务 #3 第 1 次：盯着下面这件事，节奏你自己定。）\n\n看 CI"), "定时任务 #3 第 1 次\n看 CI");
    }

    // ---- 对着真的大脑（edith 仓库的假模型）：cargo test --release -- --ignored ----

    const EDITH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../edith");
    pub const GATEWAY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../edith.tools/tools/friday/target/release/edith-friday");

    pub struct World {
        /// 什么模型都没配
        pub fresh: bool,
        /// 等额度、等服务最多隔这么多秒再试
        pub wait: Option<&'static str>,
        /// 后台程序常驻的那份也起（助手要）
        pub hub: bool,
        pub root: PathBuf,
        model: Child,
        port: String,
    }

    /// 以前跑的留下的同名目录（一小时以前的）收掉：每跑一遍都留一批，攒几个星期就是十几 GB
    fn sweep(prefix: &str) {
        for entry in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let ours = name.strip_prefix(prefix).is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit()));
            let age = entry.metadata().and_then(|meta| meta.modified()).ok().and_then(|at| at.elapsed().ok());
            if ours && age.is_some_and(|age| age.as_secs() > 3600) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    /// 断网：模型那头没了，端口也没人听；back：又通了
    impl World {
        fn offline(&mut self) {
            let _ = self.model.kill();
            let _ = self.model.wait();
        }

        fn back(&mut self) {
            self.model = Command::new("python3").args(["-u", &format!("{EDITH}/tests/fake/model.py"), &self.port]).arg(self.root.join("requests.jsonl")).stdout(Stdio::null()).spawn().unwrap();
        }
    }

    impl World {
        pub fn new(name: &str) -> World {
            use std::io::BufRead;
            sweep(&format!("edith-desktop-{name}-"));
            let root = std::env::temp_dir().join(format!("edith-desktop-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("work/.edith")).unwrap();
            std::fs::create_dir_all(root.join("home")).unwrap();
            let mut model = Command::new("python3").args(["-u", &format!("{EDITH}/tests/fake/model.py"), "0"]).arg(root.join("requests.jsonl")).stdout(Stdio::piped()).spawn().unwrap();
            let mut port = String::new();
            std::io::BufReader::new(model.stdout.take().unwrap()).read_line(&mut port).unwrap();
            World { fresh: false, wait: None, hub: false, root, model, port: port.trim().to_string() }
        }

        pub fn envs(&self) -> Vec<(String, String)> {
            let envs = [
                ("EDITH_HOME", self.root.join("home").to_string_lossy().into_owned()),
                ("EDITH_BASE_URL", format!("http://127.0.0.1:{}/v1", self.port)),
                ("EDITH_MODEL", "fake".into()),
                ("EDITH_API_KEY", "none".into()),
                ("NO_PROXY", "127.0.0.1,localhost".into()),
                ("EDITH_BIN", format!("{EDITH}/target/release/edith")),
                ("EDITH_FRIDAY_HUB", "off".into()),
                ("EDITH_FRIDAY_DIRECTORY", self.root.join("work").to_string_lossy().into_owned()),
            ];
            let set = ["EDITH_BASE_URL", "EDITH_MODEL", "EDITH_API_KEY"];
            let wait = self.wait.map(|w| ("EDITH_QUOTA_WAIT_MAX", w.to_string()));
            // 搜索引擎也是那个假的
            let web = [("EDITH_BING_URL", "bing"), ("EDITH_DDG_URL", "ddg"), ("EDITH_BAIDU_URL", "baidu")].map(|(k, page)| (k, format!("http://127.0.0.1:{}/{page}", self.port)));
            let mut all: Vec<_> = envs.into_iter().filter(|e| !self.fresh || !set.contains(&e.0)).chain(wait).chain(web).map(|(k, v)| (k.to_string(), v)).collect();
            if self.hub {
                all.retain(|e| e.0 != "EDITH_FRIDAY_HUB");
                // 它会去看这台机器上的别的：都指到空的地方，外面也连不上
                let none = self.root.join("none").to_string_lossy().into_owned();
                let kept = ["HOME", "FRIDAY_DATA_DIR", "CLAUDE_CONFIG_DIR", "CODEX_HOME", "HERMES_HOME", "HF_HUB_CACHE", "MODELSCOPE_CACHE"];
                all.extend(kept.map(|k| (k.to_string(), none.clone())));
                all.push(("HTTPS_PROXY".into(), "http://127.0.0.1:9".into()));
            }
            all
        }

        pub fn base(&self) -> String {
            format!("http://127.0.0.1:{}/v1", self.port)
        }

        pub fn conn(&self) -> std::io::Result<Conn> {
            let envs = self.envs();
            Conn::spawn(&format!("{EDITH}/target/release/edith"), &["--stdio".into(), "attach".into(), self.root.join("work").to_string_lossy().into_owned()], &envs, "测试".into(), || {})
        }

        /// 后台程序
        pub fn gateway(&self) -> std::io::Result<Conn> {
            Conn::spawn(GATEWAY, &["--attach".into()], &self.envs(), "网关".into(), || {})
        }

        /// 大脑忽然没了
        pub fn crash(&self) {
            self.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
        }

        pub fn client(&self) -> Brain {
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
            // 常驻的那份先走，不然它又把大脑叫起来
            if let Some(pid) = std::fs::read(self.root.join("home/friday/serve.json")).ok().and_then(|b| Some(serde_json::from_slice::<Value>(&b).ok()?["pid"].to_string())) {
                let _ = Command::new("kill").args(["-9", &pid]).stderr(Stdio::null()).status();
            }
            // 掐断的那头可能正起着一个，还没登记（日志还空着）：等它登记了再收，不然它自己待上半小时
            let starting = || std::fs::read_dir(self.root.join("home/logs")).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().starts_with("brain-") && e.metadata().is_ok_and(|m| m.len() == 0));
            let t = Instant::now();
            while starting() && t.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(20));
            }
            for pid in self.pids() {
                let _ = Command::new("kill").arg(pid).stderr(Stdio::null()).status();
            }
            let _ = self.model.kill();
        }
    }

    pub fn until(all: &mut [&mut Brain], what: &str, done: impl Fn(&[&mut Brain]) -> bool) {
        let t = Instant::now();
        while !done(all) {
            assert!(t.elapsed() < Duration::from_secs(12), "等不到：{what}（{} {}）等着 {:?} 查过 {:?}\n{}", all[0].status, all[0].page_error, all[0].waiting(), all[0].checked, shows(all[0]).join("\n"));
            std::thread::sleep(Duration::from_millis(5));
            for b in all.iter_mut() {
                b.poll();
            }
        }
    }

    pub fn shows(b: &Brain) -> Vec<String> {
        b.messages().0.iter().zip(b.rows()).map(|(m, rows)| crate::kin::mentions(&format!("{}{}", if m.user { "> " } else { "" }, lines(m, &rows).join("\n"))).0).collect()
    }

    pub fn idle(b: &Brain) -> bool {
        b.pending.is_empty() && !b.generating()
    }

    pub fn say(b: &mut Brain, text: &str) {
        let had = shows(b).len();
        assert!(b.send(text.into(), false));
        until(&mut [b], "做完", |b| idle(b[0]) && shows(b[0]).len() >= had + 2);
    }

    /// 不比空行
    fn stored(b: &Brain) -> Vec<String> {
        shows(b).iter().map(|m| m.lines().filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")).collect()
    }

    /// 边收边拼的和重新打开从存档读的一样
    fn same_after_reopen(b: &mut Brain) {
        let marks = |b: &Brain| crate::opened::tests::marks(&b.messages().0);
        let (live, rows) = (stored(b), marks(b).0);
        let id = b.current().unwrap().to_string();
        b.open(&id);
        until(&mut [b], "重新打开", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().loaded);
        assert_eq!(live, stored(b));
        // 点开过的每一行都还认得出
        assert_eq!(rows, marks(b).0);
    }

    /// 套餐出了新模型：胶囊上标「新」，新对话换成它，聊着的那段不动；打开菜单看过就不标了
    #[test]
    #[ignore = "要 edith 的程序"]
    fn tells_when_a_plan_has_a_newer_model() {
        let mut w = World::new("newer-model");
        w.fresh = true;
        let base = format!("http://127.0.0.1:{}/v1", w.port);
        let engine = json!({ "id": "E1", "title": "套餐", "baseURL": base, "model": "glm-5.2", "apiKeySecret": "none", "billing": "plan" });
        std::fs::write(w.root.join("home/config.json"), json!({ "defaultEngine": "E1", "engines": [engine] }).to_string()).unwrap();
        std::fs::write(w.root.join("home/seen-models.json"), json!({ base: ["glm-5.2"] }).to_string()).unwrap();
        std::fs::write(w.root.join("requests.jsonl.models"), json!({ "data": [{ "id": "glm-5.2" }, { "id": "glm-5.4" }] }).to_string()).unwrap();
        let (mut b, mut other) = (w.client(), w.client());
        until(&mut [&mut b, &mut other], "模型列表", |b| b.iter().all(|b| b.models.len() == 1));
        assert!(!b.news());
        say(&mut b, "只聊天");
        until(&mut [&mut b, &mut other], "出了新的", |b| b.iter().all(|b| b.news()));
        let name = |b: &Brain| b.model().unwrap().name.clone();
        until(&mut [&mut b], "聊着的还是原来的", |b| idle(b[0]) && name(b[0]) == "glm-5.2");
        assert_ne!(b.default_model, "E1");
        b.glance();
        until(&mut [&mut b, &mut other], "看过了", |b| idle(b[0]) && !b[1].models.iter().any(|m| m.fresh));
        assert!(!b.news() && !other.news() && b.models[1].fresh, "菜单里这一回还标着");
        b.new_conversation();
        say(&mut b, "只聊天");
        until(&mut [&mut b], "新对话用新的", |b| idle(b[0]) && name(b[0]) == "glm-5.4");
        assert!(std::fs::read_to_string(w.root.join("requests.jsonl")).unwrap().lines().last().unwrap().contains("glm-5.4"));
    }

    /// 额度用完：换一个接着做；设成等的写着在等、等到几点，叫现在再试、半路打开都行
    #[test]
    #[ignore = "要 edith 的程序"]
    fn swaps_or_waits_when_a_model_runs_out() {
        let mut w = World::new("ran-out");
        w.fresh = true;
        let engine = |id: &str, host: &str, name: &str| json!({ "id": id, "title": id, "baseURL": format!("http://{host}:{}/v1", w.port), "model": name, "apiKeySecret": "none" });
        let engines = [engine("main", "127.0.0.1", "used-up"), engine("other", "localhost", "spare")];
        std::fs::write(w.root.join("home/config.json"), json!({ "defaultEngine": "main", "engines": engines }).to_string()).unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "模型列表", |b| b[0].models.len() == 2);
        assert_eq!((b.fallback.as_str(), b.models[1].auto), ("switch", true));
        say(&mut b, "只聊天");
        assert!(shows(&b).last().unwrap().contains("换成 spare 接着做"), "{:?}", shows(&b));
        // 不许换到它，也就没得换；设成等的也一样写着等到几点
        b.let_auto("other", false);
        until(&mut [&mut b], "不自动换上", |b| !b[0].models[1].auto);
        assert!(b.send("只聊天".into(), false));
        until(&mut [&mut b], "在等额度", |b| b[0].resting().is_some());
        let at = b.resting().unwrap().at;
        assert!((3500..3700).contains(&(at - b.now() / 1000)) && b.shape(b.current().unwrap()) == Some(Shape::Wait), "{at}");
        let id = b.current().unwrap().to_string();
        // 又叫了一次还是没有：只留一行
        b.retry_now();
        let said = |b: &Brain| shows(b).last().unwrap().clone();
        std::thread::sleep(Duration::from_millis(1500));
        until(&mut [&mut b], "又在等", |b| b[0].resting().is_some());
        assert_eq!((said(&b).matches("额度用完了，").count(), said(&b).contains("现在再试一次")), (1, false), "{}", said(&b));
        // 半路打开的也认得在等；那边充了值，这边叫现在再试
        let mut late = w.client();
        late.open(&id);
        until(&mut [&mut late], "半路打开的也在等", |b| b[0].resting().is_some());
        std::fs::write(w.root.join("requests.jsonl.charged"), "").unwrap();
        late.retry_now();
        until(&mut [&mut late, &mut b], "做完", |b| idle(b[0]) && idle(b[1]));
        assert!(b.resting().is_none() && !said(&b).is_empty());
        b.set_fallback("wait");
        until(&mut [&mut b, &mut late], "两边都知道", |b| b.iter().all(|b| b.fallback == "wait"));
    }

    /// 没网了：写着连不上、通了接着做，半路打开的也认得；通了做完，只留一行。答到一半断开的接成一段，重新打开也是，不冒出框架说的话
    #[test]
    #[ignore = "要 edith 的程序"]
    fn waits_for_the_network_and_joins_a_torn_answer() {
        let mut w = World::new("offline");
        let mut b = w.client();
        say(&mut b, "只聊天");
        w.offline();
        assert!(b.send("只聊天".into(), false));
        until(&mut [&mut b], "在等网", |b| b[0].resting().is_some());
        assert_eq!(b.resting().unwrap().words(), "在等网络，通了接着做");
        let id = b.current().unwrap().to_string();
        assert_eq!(b.shape(&id), Some(Shape::Wait));
        // 叫现在再试：还是没有，只留一行
        b.retry_now();
        std::thread::sleep(Duration::from_millis(1500));
        until(&mut [&mut b], "又在等", |b| b[0].resting().is_some());
        let last = |b: &Brain| shows(b).last().unwrap().clone();
        assert_eq!((last(&b).matches("等连上了自己接着做").count(), last(&b).contains("现在再试一次")), (1, false), "{}", last(&b));
        let mut late = w.client();
        late.open(&id);
        until(&mut [&mut late], "半路打开的也看得出", |b| b[0].resting().is_some_and(|r| r.lack == Lack::Network));
        w.back();
        until(&mut [&mut b, &mut late], "做完", |b| b.iter().all(|b| idle(b)));
        assert!(b.resting().is_none() && last(&b).contains("我是 EDITH") && !last(&b).contains("等连上了"), "{}", last(&b));
        // 要上网的工具也等，通了自己做完，那句话不留下
        let ahead = r#"一起做 [{"name":"run_shell","arguments":{"command":"until [ -e go ]; do sleep 0.1; done"}},{"name":"web_search","arguments":{"query":"rust"}}]"#;
        assert!(b.send(ahead.into(), false));
        until(&mut [&mut b], "跑着命令", |b| shows(b[0]).last().is_some_and(|m| m.contains("再做第二个")));
        w.offline();
        std::fs::write(w.root.join("work/go"), "").unwrap();
        until(&mut [&mut b], "搜网页的在等", |b| b[0].resting().is_some_and(|r| r.lack == Lack::Network));
        assert!(last(&b).contains("没有网，搜不了网页"), "{}", last(&b));
        w.back();
        until(&mut [&mut b], "搜到了", |b| idle(b[0]));
        assert!(last(&b).contains("Bing 的结果") && !last(&b).contains("没有网"), "{}", last(&b));
        // 等着的时候停下：不算它没成，在等什么的那句也收掉
        std::fs::remove_file(w.root.join("work/go")).unwrap();
        assert!(b.send(ahead.into(), false));
        until(&mut [&mut b], "又跑着命令", |b| shows(b[0]).last().is_some_and(|m| m.contains("再做第二个") && !m.contains("Bing")));
        w.offline();
        std::fs::write(w.root.join("work/go"), "").unwrap();
        until(&mut [&mut b], "又在等", |b| b[0].resting().is_some());
        b.stop();
        until(&mut [&mut b], "停下了", |b| idle(b[0]));
        let status = b.messages().0.last().unwrap().blocks.iter().rev().find_map(|x| if let Block::Tool(t) = x { Some(t.status) } else { None });
        assert_eq!((status, last(&b).contains("没有网"), last(&b).contains("已停止")), (Some("停掉了"), false, true), "{}", last(&b));
        w.back();
        for how in ["断线测试", "断线测试 没标记"] {
            let _ = std::fs::remove_file(w.root.join("requests.jsonl.cuts"));
            say(&mut b, how);
            assert!(last(&b).contains("前半句，后半句。") && !last(&b).contains("接着写"), "{how}：{}", last(&b));
        }
        same_after_reopen(&mut b);
    }

    /// 命令断网没做成：通了它自己再做一次；大脑补给模型的那句不露出来，重新打开也是
    #[test]
    #[ignore = "要 edith 的程序"]
    fn a_command_that_met_no_network_is_done_again() {
        let mut w = World::new("command-offline");
        let mut b = w.client();
        say(&mut b, "只聊天");
        let push = r#"一起做 [{"name":"run_shell","arguments":{"command":"until [ -e go ]; do sleep 0.1; done"}},{"name":"run_shell","arguments":{"command":"if [ -e online ]; then echo 推上去了; else echo 没连上; exit 128; fi"}}]"#;
        b.choose(Pref::Mode, "full");
        assert!(b.send(push.into(), false));
        until(&mut [&mut b], "跑着命令", |b| shows(b[0]).last().is_some_and(|m| m.contains("再做第二个")));
        w.offline();
        std::fs::write(w.root.join("work/go"), "").unwrap();
        until(&mut [&mut b], "推不上、在等", |b| b[0].resting().is_some());
        std::fs::write(w.root.join("work/online"), "").unwrap();
        w.back();
        until(&mut [&mut b], "推上去了", |b| idle(b[0]));
        let last = |b: &Brain| shows(b).last().unwrap().clone();
        assert!(last(&b).contains("没连上") && last(&b).contains("推上去了") && !last(&b).contains("断网了"), "{}", last(&b));
        assert!(b.messages().0.iter().all(|m| !lines(m, &[]).join("").contains("系统提示")), "{:?}", shows(&b));
        same_after_reopen(&mut b);
    }

    /// 服务说自己忙：写着在等它，一次次重试的提示不留下；派出去的也看得出；它缓过来了接着做完
    #[test]
    #[ignore = "要 edith 的程序"]
    fn waits_for_a_busy_service() {
        let mut w = World::new("busy");
        w.wait = Some("0.5");
        let mut b = w.client();
        say(&mut b, "只聊天");
        let state = w.root.join("requests.jsonl.busy");
        std::fs::write(&state, "503").unwrap();
        assert!(b.send("只聊天".into(), false));
        until(&mut [&mut b], "在等它", |b| b[0].resting().is_some());
        assert_eq!(b.resting().unwrap().words(), "模型服务忙，好了接着做");
        let last = |b: &Brain| shows(b).last().unwrap().clone();
        assert!(last(&b).contains("服务繁忙（HTTP 503）——等它缓过来自己接着做") && !last(&b).contains("秒后重试"), "{}", last(&b));
        std::fs::remove_file(&state).unwrap();
        until(&mut [&mut b], "做完", |b| idle(b[0]));
        assert!(b.resting().is_none() && last(&b).contains("我是 EDITH") && !last(&b).contains("服务繁忙"), "{}", last(&b));
        same_after_reopen(&mut b);
    }

    /// 派出去的在等额度：写着在等、等到几点，不算在干；半路打开的、大脑重启了也认得；叫现在再试，等到了接着干完
    #[test]
    #[ignore = "要 edith 的程序"]
    fn a_helper_waiting_for_quota_shows() {
        let mut w = World::new("helper-rests");
        w.fresh = true;
        // 两家：同一家的话，主智能体答成一句就当额度恢复了，在等的自己又去试
        let engine = |id: &str, host: &str, name: &str| json!({ "id": id, "title": id, "baseURL": format!("http://{host}:{}/v1", w.port), "model": name, "apiKeySecret": "none" });
        let engines = [engine("main", "127.0.0.1", "glm-5.4"), engine("other", "localhost", "used-up")];
        std::fs::write(w.root.join("home/config.json"), json!({ "defaultEngine": "main", "engines": engines }).to_string()).unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "模型列表", |b| b[0].models.len() == 2 && b[0].staff.is_some());
        b.set_fallback("wait");
        b.set_staff("other");
        until(&mut [&mut b], "存好了", |b| b[0].fallback == "wait" && b[0].staff.as_deref() == Some("other") && !b[0].waiting);
        assert!(b.send(r#"按活派活 [{"task":"子任务一","name":"查的","work":"look"}]"#.into(), false));
        let rests = |b: &Brain| !b.generating() && b.team_resting().is_some();
        until(&mut [&mut b], "派出去的在等额度", |b| rests(b[0]) && idle(b[0]));
        let look = |b: &Brain| {
            let a = &b.agents[0];
            (b.team_resting(), a.running(), a.mood().to_string(), a.row().status, a.row().brief)
        };
        let shown = look(&b);
        let (n, Rest { at, lack }) = shown.0.unwrap();
        assert!(n == 1 && lack == Lack::Quota && (3500..3700).contains(&(at - b.now() / 1000)), "{shown:?}");
        assert!(shown.1 && shown.2 == "waiting" && shown.3 == "等着" && shown.4.contains(&crate::usage::clock(at)), "{shown:?}");
        assert!(b.resting().is_none(), "主智能体没在等");
        // 半路打开的
        let id = b.current().unwrap().to_string();
        let mut late = w.client();
        late.open(&id);
        until(&mut [&mut late], "半路打开的也看得出", |b| rests(b[0]));
        assert_eq!(look(&late), shown);
        // 叫现在再试：还没有，又等
        late.retry_now();
        until(&mut [&mut b, &mut late], "又在等", |b| b.iter().all(|b| b.team_resting().is_some_and(|r| r.1.at >= at)) && b[0].agents[0].track.steps.len() == b[1].agents[0].track.steps.len());
        // 大脑重启了：照样写着；充了值，点现在再试接着干完
        drop(late);
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
        until(&mut [&mut b], "断开", |b| !b[0].has_conn());
        b.attach(w.conn());
        until(&mut [&mut b], "起来了还在等", |b| b[0].has_conn() && idle(b[0]) && rests(b[0]));
        std::fs::write(w.root.join("requests.jsonl.charged"), "").unwrap();
        b.retry_now();
        until(&mut [&mut b], "收回来", |b| idle(b[0]) && !b[0].generating() && shows(b[0]).last().is_some_and(|t| t.contains("验收通过")));
        let a = &b.agents[0];
        assert!(b.team_resting().is_none() && a.mood() == "done" && !a.row().brief.contains("等额度"), "{:?}", look(&b));
        // 两个都在等：只叫第二个，第一个的钟点不动
        std::fs::remove_file(w.root.join("requests.jsonl.charged")).unwrap();
        assert!(b.send(r#"按活派活 [{"task":"子任务二","name":"甲","work":"look"},{"task":"子任务三","name":"乙","work":"look"}]"#.into(), false));
        until(&mut [&mut b], "两个都在等", |b| idle(b[0]) && b[0].team_resting().is_some_and(|r| r.0 == 2));
        let at = |b: &Brain, name: &str| b.agents.iter().find(|a| a.name == name).and_then(|a| Some((a.id.clone(), a.rest?.at)));
        let (one, two) = (at(&b, "甲").unwrap(), at(&b, "乙").unwrap());
        std::thread::sleep(Duration::from_millis(1100));
        b.retry_agent(&two.0);
        until(&mut [&mut b], "乙又在等", |b| at(b[0], "乙").is_some_and(|now| now.1 > two.1));
        assert_eq!(at(&b, "甲"), Some(one));
    }

    /// 子智能体又往下派的那个在等额度：数的是在等的那一个，它上面那个只是等着它；大脑没了又起来也一样，等到了两层都接着干完
    #[test]
    #[ignore = "要 edith 的程序"]
    fn a_helper_below_another_waiting_for_quota_shows() {
        let mut w = World::new("below-rests");
        w.fresh = true;
        // 两家：同一家的话，主智能体答成一句就当额度恢复了，在等的自己又去试
        let engine = |id: &str, host: &str, name: &str| json!({ "id": id, "title": id, "baseURL": format!("http://{host}:{}/v1", w.port), "model": name, "apiKeySecret": "none" });
        let engines = [engine("main", "127.0.0.1", "glm-5.4"), engine("other", "localhost", "used-up")];
        std::fs::write(w.root.join("home/config.json"), json!({ "defaultEngine": "main", "engines": engines, "subAgentEngineID": "other", "quotaFallback": "wait" }).to_string()).unwrap();
        let charged = w.root.join("requests.jsonl.charged");
        std::fs::write(&charged, "").unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "模型列表", |b| b[0].models.len() == 2);
        // 下面那个做着一步的时候额度用完了
        let go = w.root.join("go");
        let both = |tasks: Value| format!("一起做 {}", json!([{ "name": "delegate_task", "arguments": { "tasks": tasks } }]));
        let step = json!([{ "name": "run_shell", "arguments": { "command": format!("until [ -e '{}' ]; do sleep 0.1; done", go.display()) } }]);
        let top = both(json!([{ "task": format!("子任务：一起做 {step}"), "name": "下面的", "work": "look" }]));
        assert!(b.send(format!("按活派活 {}", json!([{ "task": format!("带头：{top}"), "name": "上面的", "work": "look" }])), false));
        until(&mut [&mut b], "两层都在干", |b| b[0].agents.iter().any(|a| a.nested() && a.track.steps.iter().any(|s| s.kind == "tool")) && !b[0].generating());
        assert_eq!((b.agents.len(), b.hands()), (2, 1));
        std::fs::remove_file(&charged).unwrap();
        std::fs::write(&go, "").unwrap();
        let rests = |b: &Brain| idle(b) && b.team_resting().is_some();
        let words = |b: &Brain| crate::doing::team(b.hands(), b.team_resting());
        until(&mut [&mut b], "下面的在等额度", |b| rests(b[0]));
        let told = words(&b);
        assert!(told.0 == Shape::Wait && told.1.starts_with("1 个子智能体"), "{told:?}");
        w.crash();
        until(&mut [&mut b], "断开", |b| !b[0].has_conn());
        b.attach(w.conn());
        until(&mut [&mut b], "起来了还在等", |b| b[0].has_conn() && rests(b[0]));
        let told = words(&b);
        assert!(told.0 == Shape::Wait && told.1.starts_with("1 个子智能体") && b.agents.iter().all(Rec::running), "{told:?}");
        std::fs::write(&charged, "").unwrap();
        b.retry_now();
        until(&mut [&mut b], "收回来", |b| idle(b[0]) && !b[0].generating() && shows(b[0]).last().is_some_and(|t| t.contains("验收通过")));
        assert!(b.agents.len() == 2 && b.agents.iter().all(|a| a.state == "done") && b.hands() == 0, "{:?}", b.agents.iter().map(|a| (&a.name, &a.state)).collect::<Vec<_>>());
        same_after_reopen(&mut b);
    }

    /// 派出去的活用哪个模型：设置里挑，两个窗口都知道；按活挑的时候照它算哪一档
    #[test]
    #[ignore = "要 edith 的程序"]
    fn helpers_can_use_another_model() {
        let mut w = World::new("staff");
        w.fresh = true;
        let engine = |id: &str, name: &str| json!({ "id": id, "title": id, "baseURL": format!("http://127.0.0.1:{}/v1", w.port), "model": name, "apiKeySecret": "none" });
        let engines = [engine("main", "glm-5.4"), engine("other", "glm-4.7-flash")];
        std::fs::write(w.root.join("home/config.json"), json!({ "defaultEngine": "main", "engines": engines }).to_string()).unwrap();
        let (mut b, mut other) = (w.client(), w.client());
        until(&mut [&mut b, &mut other], "模型列表", |b| b.iter().all(|b| b.models.len() == 2));
        assert_eq!(b.staff.as_deref(), Some(""));
        assert_eq!(crate::pages::tier(&b.models[1]), "快");
        b.set_staff("other");
        until(&mut [&mut b, &mut other], "两边都知道", |b| b.iter().all(|b| b.staff.as_deref() == Some("other")));
        until(&mut [&mut b], "存好了", |b| !b[0].waiting);
        let m = b.models[1].clone();
        b.save_model(Some("other"), &m.url, "", &m.name, "other", "", json!({ "tier": "strong" }));
        until(&mut [&mut b], "改成强的", |b| crate::pages::tier(&b[0].models[1]) == "强");
        until(&mut [&mut b], "存好了", |b| !b[0].waiting);
        b.set_staff("没有的");
        until(&mut [&mut b], "不认的说一声", |b| !b[0].page_error.is_empty());
        assert_eq!(b.staff.as_deref(), Some("other"));
        // 真派一次：派出去的用挑的那个，自己的还是默认的
        say(&mut b, r#"按活派活 [{"task":"子任务一","work":"look"}]"#);
        until(&mut [&mut b], "收回来", |b| idle(b[0]) && shows(b[0]).last().unwrap().contains("验收通过"));
        let sent = std::fs::read_to_string(w.root.join("requests.jsonl")).unwrap();
        let sent: Vec<Value> = sent.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let of = |child: bool| -> Vec<String> {
            let is = |r: &&Value| r["messages"][1]["content"].to_string().contains("子任务一") && r["messages"][0].to_string().contains("子 Agent「") == child;
            sent.iter().filter(is).map(|r| r["model"].as_str().unwrap().to_string()).collect()
        };
        assert_eq!(of(true), ["glm-4.7-flash"]);
        assert!(of(false).len() > 1 && of(false).iter().all(|m| m == "glm-5.4"), "{:?}", of(false));
    }

    /// 目录挪走了：在新地方打开，给出原来的几段，点一下接过来
    #[cfg(unix)]
    #[test]
    #[ignore = "要 edith 的程序"]
    fn sessions_come_along_to_a_new_place() {
        let mut w = World::new("moved");
        let mut b = w.client();
        say(&mut b, "只聊天");
        drop(b);
        let root = w.root.clone();
        std::fs::rename(root.join("work"), root.join("放一边")).unwrap();
        w.root = root.join("新家");
        std::fs::create_dir_all(w.root.join("work/.git")).unwrap();
        std::os::unix::fs::symlink(root.join("home"), w.root.join("home")).unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "问到", |b| !b[0].strays.is_empty());
        assert!(b.strays.len() == 1 && b.strays[0].0.ends_with("/work") && b.strays[0].1 == 1 && b.summaries.is_empty());
        b.adopt(0);
        until(&mut [&mut b], "接过来", |b| b[0].summaries.len() == 1);
        assert!(b.strays.is_empty() && b.refused.is_none());
    }

    /// 换成一条马上断的：原来那条管子里的回话就当丢了
    fn cut_off(w: &World, b: &mut Brain) {
        b.conn = w.conn().ok();
        b.conn.as_ref().unwrap().cut();
        until(&mut [b], "断开", |b| !b[0].has_conn());
    }

    /// 取到一半断了：连上了从断的那里接着取，文件变了就从头取；换到同一台的别的目录、别的窗口也接着取
    #[test]
    #[ignore = "要 edith 的程序"]
    fn a_file_half_fetched_goes_on() {
        let w = World::new("half");
        let (file, dir, next) = (w.root.join("大.bin"), w.root.join("取回来"), w.root.join("隔壁"));
        std::fs::create_dir_all(&next).unwrap();
        // 有的盘上什么时候改的只记到秒：明写开
        let write = |seed: u32| {
            let all: Vec<u8> = (0..12_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761).wrapping_add(seed << 20) >> 13) as u8).collect();
            std::fs::write(&file, &all).unwrap();
            let at = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seed as u64);
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(at).unwrap();
            all
        };
        let mut b = w.client();
        until(&mut [&mut b], "连上", |b| idle(b[0]) && !b[0].models.is_empty());
        let half = |b: &mut Brain| {
            b.pace = Pace(64 << 10);
            b.fetch_file(&file.to_string_lossy(), &dir, true).unwrap();
            until(&mut [b], "取到一半", |b| b[0].fetch.as_ref().is_some_and(|f| f.got > 0));
        };
        let whole = |b: &mut Brain| {
            until(&mut [b], "取完", |b| b[0].fetched.is_some());
            std::fs::read(b.fetched.take().unwrap().unwrap().at).unwrap()
        };
        let first = write(1);
        half(&mut b);
        cut_off(&w, &mut b);
        let had = b.fetch.as_ref().map(|f| f.got).unwrap();
        assert!(had > 0 && had < first.len() as u64 && b.fetched.is_none(), "取了的留着：{had}");
        b.attach(w.conn());
        until(&mut [&mut b], "连回来", |b| b[0].connected());
        assert!(b.pending.values().any(|r| matches!(r, Req::Fetch { offset, .. } if *offset == had)), "从断的那里接着要");
        assert!(whole(&mut b) == first, "接得上");
        // 断着的时候那边重写了一遍，一样大
        half(&mut b);
        cut_off(&w, &mut b);
        let second = write(2);
        b.attach(w.conn());
        assert!(whole(&mut b) == second, "变了的从头取");
        // 换到隔壁目录
        half(&mut b);
        let (line, mut there) = (b.leave().unwrap(), Brain::new());
        there.take_fetch(b.fetch.take());
        there.attach(Ok(line.go(&next.to_string_lossy())));
        assert!(whole(&mut there) == second && b.fetch.is_none());
        assert!(there.connected() && there.workspace.ends_with("隔壁"), "{}", there.workspace);
        // 卡片换了窗口：那边已经连着，马上接着取
        half(&mut there);
        let mut b = w.client();
        until(&mut [&mut b], "又连上", |b| b[0].connected());
        b.take_fetch(there.fetch.take());
        assert!(whole(&mut b) == second);
        // 放的那头等着后面的：先取那里，再回头补上，拼起来还是一样
        half(&mut b);
        let path = file.to_string_lossy();
        let asked = b.pending.values().find_map(|r| if let Req::Fetch { offset, .. } = r { Some(*offset) } else { None }).unwrap();
        assert!(b.fetching(&path, asked) && !b.fetching(&path, asked + 1), "不是等着的那一截不收");
        let (flow, at) = (b.fetch.as_ref().unwrap().flow.clone(), 9_000_000);
        let f = flow.clone();
        let waits = std::thread::spawn(move || {
            use std::io::{Read, Seek};
            // 半截的就是这个：没取到的地方读着是等
            let path = std::fs::read_dir(f.parts().first().map(|_| dir).unwrap()).unwrap().flatten().map(|e| e.path()).max_by_key(|p| p.file_name().unwrap().to_owned()).unwrap();
            let mut r = crate::flow::Reader::new(crate::flow::Line::new(f, || false, || {}), std::fs::File::open(path).unwrap()).unwrap();
            let mut got = [0; 64];
            r.seek(std::io::SeekFrom::Start(at)).unwrap();
            r.read_exact(&mut got).unwrap();
            got
        });
        until(&mut [&mut b], "跳到后面", |b| b[0].fetch.as_ref().is_none_or(|f| f.flow.parts().len() > 1));
        assert!(whole(&mut b) == second && flow.whole() && waits.join().unwrap() == second[at as usize..][..64]);
    }

    /// 那台机器上的视频只要头尾两截：大的跳过中间，小的整个；断了连上重新要，没有的、太大的说没有
    #[test]
    #[ignore = "要 edith 的程序"]
    fn reads_the_two_ends_of_a_film() {
        let w = World::new("ends");
        let write = |name: &str, size: usize| {
            let all: Vec<u8> = (0..size as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
            std::fs::write(w.root.join(name), &all).unwrap();
            all
        };
        let (big, some, small) = (write("大.mp4", 5_000_000), write("中.mp4", film::END + 300_000), write("小.mp4", 70_000));
        std::fs::File::create(w.root.join("巨.mp4")).unwrap().set_len(film::HUGE as u64 + 1).unwrap();
        let ends = |all: &[u8]| [&all[..film::END], &all[all.len() - film::END..]].concat();
        let mut b = w.client();
        until(&mut [&mut b], "连上", |b| idle(b[0]) && !b[0].models.is_empty());
        let one = |b: &mut Brain, name: &str, cut: bool| {
            b.pace = Pace(64 << 10);
            b.read_ends(&w.root.join(name).to_string_lossy());
            if cut {
                until(&mut [b], "读了一些", |b| b[0].reading.values().any(|all| !all.is_empty()));
                cut_off(&w, b);
                b.attach(w.conn());
            }
            until(&mut [b], name, |b| !b[0].ends.is_empty());
            assert!(b.reading.is_empty() && b.read.is_empty() && b.refused.is_none());
            let (path, size, all) = b.ends.pop().unwrap();
            assert!(b.ends.is_empty() && std::path::Path::new(&path) == w.root.join(name));
            (size, all)
        };
        assert!(one(&mut b, "大.mp4", false) == (big.len(), ends(&big)));
        assert!(one(&mut b, "大.mp4", true) == (big.len(), ends(&big)), "断过的不接错");
        assert!(one(&mut b, "中.mp4", false) == (some.len(), some));
        assert!(one(&mut b, "小.mp4", false) == (small.len(), small));
        assert!(one(&mut b, "没有.mp4", false) == (0, Vec::new()));
        let (size, got) = one(&mut b, "巨.mp4", false);
        assert!(size > film::HUGE && got.len() <= film::END, "太大的不接着读");
    }

    /// 设置各页断着时照样画上回读来的：断了、又没连成过一次都不丢；记忆那页分得出列着的是不是正在搜的那句
    #[test]
    #[ignore = "要 edith 的程序"]
    fn what_settings_showed_stays_while_cut() {
        let w = World::new("shown");
        let mut b = w.client();
        for text in ["提交不加署名", "回复用中文"] {
            until(&mut [&mut b], "连上", |b| b[0].connected() && b[0].pending.is_empty());
            b.save_memo("", text);
            until(&mut [&mut b], "记下", |b| b[0].saved);
            b.saved = false;
        }
        let look = |b: &mut Brain| (b.look_tools(), b.look_defs(), b.look_usual(), b.look_own(), b.look_stops(), b.look_space());
        look(&mut b);
        b.look_memos("", false);
        assert!(!b.memos_are("", false), "还没读来");
        let had = |b: &Brain| (b.manage, b.tools.len(), b.stops.len(), b.memos.len(), b.auto, b.own.clone(), b.secrets.is_some(), b.space.is_some());
        let all = (true, true, true, 2, true, Some(String::new()), true, true);
        let whole = |b: &Brain| (b.manage, !b.tools.is_empty(), !b.stops.is_empty(), b.memos.len(), b.auto.is_some(), b.own.clone(), b.secrets.is_some(), b.space.is_some());
        until(&mut [&mut b], "都读来了", |b| whole(b[0]) == all);
        let was = had(&b);
        assert!(b.memos_are("", false) && !b.memos_are("", true) && !b.memos_away());
        for _ in 0..2 {
            cut_off(&w, &mut b);
            look(&mut b);
            b.look_memos("署名", false);
            assert_eq!((had(&b), b.refused.take()), (was.clone(), None));
            assert!(b.memos_are("", false) && !b.memos_are("署名", false));
        }
        b.attach(w.conn());
        assert_eq!(had(&b), was, "正在连");
        until(&mut [&mut b], "连上", |b| b[0].connected());
        b.look_memos("署名", false);
        until(&mut [&mut b], "接着搜", |b| b[0].memos_are("署名", false));
        assert_eq!(b.memos.len(), 1);
        b.look_memos("", true);
        until(&mut [&mut b], "归档的", |b| b[0].memos_away());
        assert!(b.memos_are("", true) && b.memos.is_empty());
    }

    /// 设置里点的：断着点的说一声，不装作改了；没等到回音就断的也说，连上了看得到成没成
    #[test]
    #[ignore = "要 edith 的程序"]
    fn settings_never_lose_a_press_silently() {
        let w = World::new("presses");
        let mut b = w.client();
        b.look_tools();
        let on = |b: &Brain| b.tools.iter().any(|t| t.name == "write_file" && !t.off);
        until(&mut [&mut b], "都读来了", |b| idle(b[0]) && b[0].auto.is_some() && on(b[0]));
        let acts: [fn(&mut Brain); 11] = [
            |b| b.set_auto(b.auto == Some(false)),
            |b| b.set_usual("plan"),
            |b| b.switch_tools(vec!["write_file".into()], false),
            |b| b.set_own("用中文"),
            |b| b.set_stop("x", true),
            |b| b.save_memo("", "记一条"),
            |b| b.save_secret("A_KEY", "x"),
            |b| b.save_def(Made::Skill, "", ["写周报", "写", "", "写"]),
            |b| b.add_server("", "s", "没有这个程序"),
            |b| b.check_server("s"),
            |b| b.offered_models("http://127.0.0.1:1/v1", "k", ""),
        ];
        let looks = |b: &Brain| (b.auto, b.waiting, b.saved, on(b), b.checked.len(), b.pending.len() + b.acts.len());
        cut_off(&w, &mut b);
        let was = looks(&b);
        assert_eq!((was.1, was.5), (false, 0));
        for act in acts {
            act(&mut b);
            assert_eq!((b.refused.take().as_deref(), looks(&b)), (Some(COMING), was));
        }
        // 旧的 edith 一个一个存：断着的不算「什么都没变，存好了」
        let off = b.off.take();
        b.save_service(Some(("http://127.0.0.1:1/v1", "没有")), "http://127.0.0.1:1/v1", "", "", &[]);
        assert!(!std::mem::take(&mut b.saved));
        b.off = off;
        // 送出去了、还没回就没了：要做的说不知道成没成；只是来看的，再点一下就是了
        let presses: [(fn(&mut Brain), &str); 3] = [(|b| b.switch_tools(vec!["write_file".into()], false), UNSURE), (|b| b.offered_models("http://127.0.0.1:1/v1", "k", ""), COMING), (|b| b.look_space(), "")];
        for (press, says) in presses {
            b.attach(w.conn());
            until(&mut [&mut b], "连上了", |b| b[0].connected() && idle(b[0]) && b[0].pending.is_empty());
            w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-STOP", pid]).status()));
            press(&mut b);
            assert!(b.refused.is_none() && !b.pending.is_empty());
            w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
            until(&mut [&mut b], "断开", |b| !b[0].has_conn());
            assert_eq!((b.refused.take().unwrap_or_default().as_str(), b.waiting, b.acts.len()), (says, false, 0));
        }
        // 没送到：连上了看，还是原来的样子；这回点了有回音，不再说什么
        b.attach(w.conn());
        b.tools.clear();
        until(&mut [&mut b], "连上了", |b| b[0].connected() && idle(b[0]));
        b.look_tools();
        until(&mut [&mut b], "还开着", |b| on(b[0]));
        b.switch_tools(vec!["write_file".into()], false);
        until(&mut [&mut b], "关掉了", |b| !b[0].waiting && b[0].pending.is_empty());
        assert!(!on(&b) && b.acts.is_empty());
        cut_off(&w, &mut b);
        assert_eq!(b.refused, None);
    }

    /// 新对话的第一句和建会话一次交：正好断开的，连上自己再交，不留空的、不说两遍；拿得回来
    #[test]
    #[ignore = "要 edith 的程序"]
    fn a_first_line_survives_a_break() {
        let w = World::new("first");
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        let done = |b: &[&mut Brain], n: usize| idle(b[0]) && !b[0].blank() && shows(b[0]).len() == n;
        // 大脑其实收到了；整个没到；选了什么还没读来就断了
        for (n, how) in ["收到了", "没到", "没读来"].into_iter().enumerate() {
            b.new_conversation();
            until(&mut [&mut b], "新的", |b| idle(b[0]));
            let (id, text) = (b.current().unwrap().to_string(), format!("原样回答：断过 {how}"));
            b.conv.as_mut().unwrap().known = how != "没读来";
            if how == "没到" {
                w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-STOP", pid]).status()));
            }
            assert!(b.send(text.clone(), false));
            match how {
                "收到了" => until(&mut [&mut w.client()], "到了", |c| c[0].summaries.iter().any(|s| s.id == id)),
                "没到" => w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status())),
                _ => {}
            }
            cut_off(&w, &mut b);
            // 留在输入框上面等着，不还回去
            assert!(b.holding() && b.returned.is_none() && b.stuck().is_ok_and(|says| says == [text.as_str()]), "{how}");
            b.attach(w.conn());
            until(&mut [&mut b], "接着说了", |b| done(b, 2));
            until(&mut [&mut b], "列出来", |b| idle(b[0]) && b[0].summaries.len() == n + 1);
            assert!(b.current() == Some(id.as_str()) && !b.holding() && b.returned.is_none());
            assert!(shows(&b)[0].contains(how) && shows(&b)[1].contains(how), "{:?}", shows(&b));
            same_after_reopen(&mut b);
        }
        // 第一句还没交成又说一句：排在它后面，不抢先
        b.new_conversation();
        until(&mut [&mut b], "新的", |b| idle(b[0]));
        assert!(b.send("只聊天 甲".into(), false) && b.send("只聊天 乙".into(), true));
        until(&mut [&mut b], "两句都说了", |b| done(b, 4));
        assert_eq!(b.messages().0.iter().filter(|m| m.user).map(|m| m.text()).collect::<Vec<_>>(), ["只聊天 甲", "只聊天 乙"]);
        // 不想等了：拿回来，连上了也不发；再发还是同一段
        b.new_conversation();
        until(&mut [&mut b], "新的", |b| idle(b[0]));
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-STOP", pid]).status()));
        assert!(b.send("只聊天 丙".into(), false) && b.send("只聊天 丁".into(), false));
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
        cut_off(&w, &mut b);
        b.recall();
        assert_eq!((b.returned.take().as_deref(), b.holding()), (Some("只聊天 丙\n只聊天 丁"), false));
        b.attach(w.conn());
        until(&mut [&mut b], "连上", |b| b[0].connected() && idle(b[0]));
        assert!(b.blank() && b.summaries.len() == 4);
        say(&mut b, "只聊天 丙");
        // 走开了才断的：不在别的会话里显示，要退了还给草稿
        b.new_conversation();
        until(&mut [&mut b], "新的", |b| idle(b[0]));
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-STOP", pid]).status()));
        assert!(b.send("只聊天 戊".into(), false));
        b.new_conversation();
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
        cut_off(&w, &mut b);
        assert!(!b.holding() && b.returned.is_none() && b.stuck() == Err(None));
        assert_eq!(b.unsent(), ["只聊天 戊"]);
        assert_eq!((b.drop_held(), b.returned.take()), ((vec![], vec![("只聊天 戊".to_string(), vec![])], vec![]), None));
        assert!(b.unsent().is_empty());
    }

    #[test]
    fn a_late_answer_does_not_undo_a_branch() {
        let forks = json!([{ "at": 2, "index": 2, "choices": ["a", "b", null] }]);
        let say = Say { text: "改".into(), files: Vec::new(), later: false, at: Instant::now() };
        let word = Word { id: "s".into(), again: false, once: "x".into(), at: Some(2), say };
        for (req, r) in [(Req::Select { id: "s".into() }, forks.clone()), (Req::Sense(word), json!({ "branches": forks }))] {
            let mut b = Brain::new();
            b.conv = Some(Conv::new("s".into(), false));
            b.pending.insert(901, Req::Forks { id: "s".into() });
            b.pending.insert(902, Req::Get { id: "s".into(), t: Instant::now() });
            b.pending.insert(903, Req::Forks { id: "别的".into() });
            b.on_reply(req, Ok(r));
            assert_eq!([901, 902, 903].map(|n| b.pending.contains_key(&n)), [false, false, true]);
            assert_eq!(b.conv.as_ref().unwrap().forks[0].count(), 3);
        }
    }

    /// 说着的会话里再说的几句、改了重发：断开了连上自己接着交，按先后、只说一遍；拿得回来
    #[test]
    #[ignore = "要 edith 的程序"]
    fn later_lines_survive_a_break() {
        let w = World::new("lines");
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        let hold = |sign: &str| w.pids().iter().for_each(|pid| drop(Command::new("kill").args([sign, pid]).status()));
        let users = |b: &Brain| b.messages().0.iter().filter(|m| m.user).map(|m| m.text().to_string()).collect::<Vec<_>>();
        let quiet = |b: &[&mut Brain]| idle(b[0]) && b[0].after.is_empty() && !b[0].generating();
        say(&mut b, "只聊天 开头");
        let id = b.current().unwrap().to_string();
        let mut all = vec!["只聊天 开头".to_string()];
        // 大脑其实收到了；整个没到；选了什么还没读来就断了。每回连着说两句
        for how in ["收到了", "没到", "没读来"] {
            b.conv.as_mut().unwrap().known = how != "没读来";
            if how != "收到了" {
                hold("-STOP");
            }
            let two = [format!("只聊天 {how} 甲"), format!("只聊天 {how} 乙")];
            two.iter().for_each(|text| assert!(b.send(text.clone(), true)));
            if how == "收到了" {
                let mut c = w.client();
                until(&mut [&mut c], "列出来", |c| !c[0].summaries.is_empty());
                c.open(&id);
                until(&mut [&mut c], "到了", |c| users(c[0]).contains(&two[0]));
            } else {
                hold("-KILL");
            }
            cut_off(&w, &mut b);
            assert!(b.holding() && b.returned.is_none() && b.stuck().is_ok_and(|says| says == two.each_ref().map(|t| t.as_str())), "{how} {:?}", b.stuck());
            b.attach(w.conn());
            all.extend(two);
            until(&mut [&mut b], "都说了", |b| quiet(b) && users(b[0]).len() >= all.len());
            assert_eq!((users(&b), b.holding(), b.returned.is_none()), (all.clone(), false, true), "{how}");
            same_after_reopen(&mut b);
        }
        // 改了重发：分开一次、说一遍
        for (n, how) in ["收到了", "没到"].into_iter().enumerate() {
            let at = b.messages().0.iter().rfind(|m| m.user).unwrap().index.unwrap();
            if how == "没到" {
                hold("-STOP");
            }
            let text = format!("只聊天 {how} 改");
            assert!(b.resend(at, text.clone()));
            match how {
                "没到" => hold("-KILL"),
                _ => {
                    let mut c = w.client();
                    until(&mut [&mut c], "列出来", |c| !c[0].summaries.is_empty());
                    c.open(&id);
                    until(&mut [&mut c], "到了", |c| users(c[0]).contains(&text));
                }
            }
            cut_off(&w, &mut b);
            assert!(b.holding(), "{how}");
            b.attach(w.conn());
            *all.last_mut().unwrap() = text;
            until(&mut [&mut b], "重发了", |b| quiet(b) && users(b[0]) == all && b[0].conv.as_ref().unwrap().forks.first().is_some_and(|f| f.choices.len() == n + 2));
            same_after_reopen(&mut b);
        }
        // 不断线的重发：后应的也不留着后面那些
        let at = b.messages().0.iter().rfind(|m| m.user).unwrap().index.unwrap();
        b.retry(at);
        until(&mut [&mut b], "又说了一遍", |b| quiet(b) && b[0].conv.as_ref().unwrap().forks[0].choices.len() == 4);
        assert_eq!(users(&b), all);
        // 不想等了：拿回来，连上了也不发
        hold("-STOP");
        assert!(b.send("只聊天 丙".into(), false) && b.send("只聊天 丁".into(), false));
        hold("-KILL");
        cut_off(&w, &mut b);
        b.recall();
        assert_eq!((b.returned.take().as_deref(), b.holding()), (Some("只聊天 丙\n只聊天 丁"), false));
        b.attach(w.conn());
        until(&mut [&mut b], "连上", |b| b[0].connected() && idle(b[0]));
        assert_eq!(users(&b), all);
        // 换成了旧的大脑：问不出说没说过，不冒险，还回来；走开了的那段进它的草稿
        hold("-STOP");
        assert!(b.send("只聊天 戊".into(), false));
        hold("-KILL");
        cut_off(&w, &mut b);
        b.after.push(Word { id: "别的".into(), again: true, once: "x".into(), at: None, say: Say { text: "己".into(), files: vec!["/那台/图.png".into()], later: false, at: Instant::now() } });
        b.once = false;
        b.begin();
        assert_eq!((b.returned.take().as_deref(), b.unsaid.pop(), b.after.len()), (Some("只聊天 戊"), Some(("别的".to_string(), ("己".to_string(), vec!["/那台/图.png".to_string()]))), 0));
    }

    /// 读到的、命令写出来的图片和声音：当时就露出来，重新打开还在；写过的说一声，留着的那份好作废
    #[test]
    #[ignore = "要 edith 的程序"]
    fn hands_over_what_was_read_and_written() {
        let w = World::new("media");
        let work = w.root.join("work");
        image::DynamicImage::new_rgb8(4, 3).save(work.join("有.png")).unwrap();
        std::fs::write(work.join("说.wav"), "RIFF").unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "报模型", |b| b[0].modern());
        b.choose(Pref::Mode, "full");
        say(&mut b, r#"一起做 [{"name":"read_file","arguments":{"path":"有.png"}},{"name":"read_file","arguments":{"path":"说.wav"}}]"#);
        assert!(b.remade.is_empty());
        let copy = if cfg!(windows) { "Copy-Item 有.png 新.png" } else { "cp 有.png 新.png" };
        say(&mut b, &format!("调用工具 run_shell 参数 {}", json!({ "command": copy })));
        let seen = |b: &Brain| {
            let how = How { open: &HashSet::new(), full: false, asks: Vec::new() };
            let lines = b.messages().0.into_iter().flat_map(|m| view(m, &[], false, &how).lines).collect::<Vec<_>>();
            lines.into_iter().filter_map(|l| if let Line::Picture { path, .. } | Line::Media(path) = l { Some(crate::places::leaf(&path).to_string()) } else { None }).collect::<Vec<_>>()
        };
        assert_eq!(seen(&b), ["有.png", "说.wav", "新.png"]);
        assert_eq!(b.remade.iter().map(|p| crate::places::leaf(p)).collect::<Vec<_>>(), ["新.png"]);
        same_after_reopen(&mut b);
        assert_eq!(seen(&b), ["有.png", "说.wav", "新.png"]);
        // 子智能体的记在它自己的步骤上，写过的一样说一声
        b.remade.clear();
        let task = format!("一起做 {}", json!([{ "name": "read_file", "arguments": { "path": "说.wav" } }, { "name": "run_shell", "arguments": { "command": copy.replace("新", "又") } }]));
        say(&mut b, &format!("按活派活 {}", json!([{ "task": task, "name": "画图的" }])));
        let its = |b: &Brain| {
            let names = |s: &timeline::Entry| s.media.iter().map(|p| crate::places::leaf(p).to_string()).collect::<Vec<_>>();
            b.agents.iter().flat_map(|a| a.track.steps.iter().flat_map(names)).collect::<Vec<_>>()
        };
        until(&mut [&mut b], "它做完", |b| its(&b[0]).len() == 2 && idle(b[0]) && shows(b[0]).last().is_some_and(|m| m.contains("\n做完了")));
        assert_eq!(its(&b), ["说.wav", "又.png"]);
        assert_eq!(b.remade.iter().map(|p| crate::places::leaf(p)).collect::<Vec<_>>(), ["又.png"]);
        same_after_reopen(&mut b);
        assert_eq!(its(&b), ["说.wav", "又.png"]);
    }

    /// 新开的一段，第一句还没交到就翻走了，又翻回来：断着、正交着都行，还是那段，只说一遍
    #[test]
    #[ignore = "要 edith 的程序"]
    fn comes_back_to_one_not_yet_there() {
        let w = World::new("unborn");
        let mut b = w.client();
        for (cut, text) in [(true, "只聊天 断着开的"), (false, "只聊天 正开着的")] {
            if cut {
                cut_off(&w, &mut b);
            }
            b.new_conversation();
            assert!(b.send(text.into(), false));
            let id = b.current().unwrap().to_string();
            b.new_conversation();
            b.open(&id);
            assert_eq!((b.current(), b.owing().iter().any(|o| *o == (id.clone(), text.to_string()))), (Some(id.as_str()), cut));
            if cut {
                b.attach(w.conn());
            }
            until(&mut [&mut b], text, |b| idle(b[0]) && shows(b[0]).join("\n").contains("我是 EDITH") && b[0].summaries.iter().any(|s| s.id == id));
            assert!(!b.blank() && b.refused.is_none() && b.owing().is_empty());
            assert_eq!(shows(&b).iter().filter(|m| m.contains(text)).count(), 1, "{:?}", shows(&b));
            same_after_reopen(&mut b);
        }
        assert_eq!(b.summaries.len(), 2);
    }

    /// 卡片上点「开始」：在后台开一段子会话，人还在原来那段；用挑的模型，做完了提醒；没开成的说一声，不留空的
    #[test]
    #[ignore = "要 edith 的程序"]
    fn starts_another_in_the_background() {
        let w = World::new("spawn");
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty());
        let m = b.models[0].clone();
        b.save_model(None, &m.url, "", "另一个", "other", "", json!({}));
        until(&mut [&mut b], "加了模型", |b| b[0].models.len() == 2);
        let other = b.models[1].id.clone();
        say(&mut b, "只聊天");
        let top = b.current().unwrap().to_string();
        let id = b.spawn(&top, "原样回答：图压好了", &other);
        until(&mut [&mut b], "做完了", |b| b[0].unseen.contains(&id) && b[0].summaries.iter().any(|s| s.id == id));
        let kid = b.summaries.iter().find(|s| s.id == id).unwrap();
        assert_eq!((kid.parent.as_deref(), b.current(), b.lost.len()), (Some(top.as_str()), Some(top.as_str()), 0));
        assert!(!shows(&b).join("\n").contains("图压好了"), "跟原来那段没关系，不送回去");
        assert!(std::mem::take(&mut b.alerts).iter().any(|a| a.0 == id), "做完了没提醒");
        assert!(requests(&w).iter().any(|r| r["model"] == "另一个" && r["messages"].to_string().contains("图压好了")));
        b.open(&id);
        until(&mut [&mut b], "过去看", |b| shows(b[0]).join("\n").contains("图压好了"));
        assert_eq!((b.conv.as_ref().unwrap().prefs.engine.as_str(), b.parent()), (other.as_str(), Some(top.as_str())));
        // 点了正好断开：连上了自己接着开。大脑其实收到了、整个没到，都只开一段、只说一遍
        for arrives in [true, false] {
            let text = format!("原样回答：断过一次 {arrives}");
            let had = b.summaries.len();
            let id = if arrives {
                let id = b.spawn(&top, &text, "");
                until(&mut [&mut w.client()], "到了", |c| c[0].summaries.iter().any(|s| s.id == id));
                id
            } else {
                w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-STOP", pid]).status()));
                let id = b.spawn(&top, &text, "");
                w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
                id
            };
            cut_off(&w, &mut b);
            assert!(b.held(&id), "记着，等连上");
            b.attach(w.conn());
            until(&mut [&mut b], "接着开了", |b| b[0].summaries.iter().any(|s| s.id == id && !s.working) && idle(b[0]));
            b.open(&id);
            until(&mut [&mut b], "说完了", |b| idle(b[0]) && shows(b[0]).len() >= 2);
            assert_eq!((shows(&b).len(), b.held(&id), b.lost.len(), b.summaries.len()), (2, false, 0, had + 1), "{:?}", shows(&b));
        }
        // 原来那段不在了：没开成
        let id = b.spawn("00000000-0000-4000-8000-000000000000", "只聊天", "");
        until(&mut [&mut b], "没开成", |b| !b[0].lost.is_empty());
        assert!(b.lost == [id.clone()] && b.refused.is_some() && !b.summaries.iter().any(|s| s.id == id));
    }

    /// 改了还没存好的：接着说的话照它；删掉的会话不留；一段一次只送一回；没存成说一声，旧的大脑不会的不说
    #[test]
    fn keeps_what_is_not_saved_yet() {
        let mut b = Brain::new();
        b.save("s".into(), "mode", json!("plan"));
        b.save("s".into(), "thinking", json!(""));
        let mut p = Prefs { mode: "full".into(), thinking: "high".into(), ..Prefs::default() };
        b.over_with("s", &mut p);
        assert_eq!((p.mode.as_str(), p.thinking.as_str()), ("plan", ""));
        let (id, sent) = ("s".to_string(), std::mem::take(&mut b.unsaved));
        b.pending.insert(1, Req::Prefs { id: id.clone(), sent, again: false });
        p.mode = "full".into();
        b.over_with("s", &mut p);
        assert_eq!(p.mode, "plan");
        b.ready = true;
        b.save(id.clone(), "mode", json!("auto"));
        assert!(b.unsaved.len() == 1 && matches!(b.pending[&1], Req::Prefs { again: true, .. }));
        b.gone("s");
        assert!(b.unsaved.is_empty());
        for (code, told) in [(-32601, None), (-32602, Some("没有这个目录"))] {
            let sent = vec![Chosen { id: id.clone(), key: "dirs", value: json!([]) }];
            b.on_reply(Req::Prefs { id: id.clone(), sent, again: false }, Err((code, "没有这个目录".into())));
            assert_eq!(b.refused.take().as_deref(), told);
            b.on_reply(Req::Prefs { id: id.clone(), sent: Vec::new(), again: false }, Err((code, "读不了".into())));
            assert!(b.refused.is_none());
        }
    }

    /// 关窗口、退出之前说得出丢什么：送出去没回话的也算，同一样改了几回算一样，没说过话的那段不算
    #[test]
    fn tells_what_closing_loses() {
        let mut b = Brain::new();
        b.summaries = ["甲", "乙", "丙"].map(|id| Summary { id: id.into(), title: format!("说{id}"), ..Summary::default() }).into();
        b.save("乙".into(), "mode", json!("plan"));
        b.save("新的".into(), "mode", json!("plan"));
        let sent = std::mem::take(&mut b.unsaved);
        b.pending.insert(1, Req::Prefs { id: "乙".into(), sent, again: false });
        b.pending.insert(2, Req::Prefs { id: "丙".into(), sent: Vec::new(), again: false });
        for (id, key) in [("乙", "engine"), ("乙", "mode"), ("甲", "dirs"), ("甲", "team"), ("甲", "thinking")] {
            b.save(id.into(), key, json!(""));
        }
        assert_eq!(b.loses(), ["目录、模式、思考 · 说甲", "权限、模型 · 说乙"]);
        b.gone("甲");
        assert_eq!(b.loses(), ["权限、模型 · 说乙"]);
        // 走开了：没回话的也得等，接过去的那个再送一回；只是问一声的不等
        b.unsaved.clear();
        assert!(b.owes());
        let mut c = Brain::new();
        c.summaries = b.summaries.clone();
        c.take_up(std::mem::replace(&mut b, Brain::new()));
        assert_eq!((c.unsaved.len(), c.loses()), (2, vec!["权限 · 说乙".to_string()]));
        // 答应了不要：不再问第二遍
        c.give_up();
        assert!(c.loses().is_empty() && !c.owes());
        c.pending.insert(2, Req::Prefs { id: "丙".into(), sent: Vec::new(), again: false });
        assert!(!c.owes());
    }

    /// 断着时换的模型、权限、加的目录：马上写着，翻到别的会话也不丢，连上了存；存不成的说一声，别的照样存
    #[test]
    #[ignore = "要 edith 的程序"]
    fn what_you_change_survives_a_break() {
        let w = World::new("change");
        let dir = |name: &str| w.root.join(name).to_string_lossy().into_owned();
        std::fs::create_dir_all(dir("另一个")).unwrap();
        let (mut b, mut other) = (w.client(), w.client());
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        say(&mut b, "只聊天");
        until(&mut [&mut b], "说完", |b| idle(b[0]) && shows(b[0]).len() == 2 && b[0].dirs().is_some());
        let (id, more) = (b.current().unwrap().to_string(), vec![dir("另一个")]);
        other.open(&id);
        let is = |b: &Brain, mode: &str, thinking: &str, dirs: &[String]| {
            b.conv.as_ref().is_some_and(|c| (c.prefs.mode.as_str(), c.prefs.thinking.as_str(), c.prefs.dirs.as_deref()) == (mode, thinking, Some(dirs)))
        };
        cut_off(&w, &mut b);
        b.add_dir(&id, more[0].clone());
        b.choose(Pref::Mode, "full");
        b.choose(Pref::Thinking, "low");
        b.choose(Pref::Thinking, "high");
        assert!(is(&b, "full", "high", &more), "马上写着");
        b.new_conversation();
        b.open(&id);
        assert!(is(&b, "full", "high", &more) && b.loses() == ["目录、权限、思考 · 只聊天"], "翻走了再回来还写着：{:?}", b.loses());
        b.new_conversation();
        b.attach(w.conn());
        until(&mut [&mut b, &mut other], "没打开着也存上了", |b| is(b[1], "full", "high", &more) && b[0].loses().is_empty());
        // 没有的那个目录加不上：说一声，写回来；一起改的权限照样存
        b.open(&id);
        until(&mut [&mut b], "读来了", |b| is(b[0], "full", "high", &more) && idle(b[0]));
        // 它不按先后答：同时只问一个，回来了再问一回
        let asked = |b: &Brain| b.pending.values().filter(|r| matches!(r, Req::Prefs { .. })).count();
        b.ask_prefs(&id);
        b.ask_prefs(&id);
        assert_eq!(asked(&b), 1);
        until(&mut [&mut b], "问完", |b| idle(b[0]));
        let now = json!({ "mode": "full", "thinking": "high", "dirs": more });
        b.on_reply(Req::Prefs { id: id.clone(), sent: Vec::new(), again: true }, Ok(now.clone()));
        assert_eq!(asked(&b), 1);
        // 还在路上又改了：回来的那份是旧的，不写上去
        b.choose(Pref::Thinking, "low");
        b.on_reply(Req::Prefs { id: id.clone(), sent: Vec::new(), again: false }, Ok(now));
        assert!(is(&b, "full", "low", &more));
        b.choose(Pref::Thinking, "high");
        until(&mut [&mut b], "又问完", |b| is(b[0], "full", "high", &more) && idle(b[0]));
        cut_off(&w, &mut b);
        b.add_dir(&id, dir("没有"));
        b.choose(Pref::Mode, "plan");
        b.attach(w.conn());
        until(&mut [&mut b, &mut other], "权限存上了", |b| b[0].refused.is_some() && b.iter().all(|b| is(b, "plan", "high", &more)));
        assert!(b.refused.take().unwrap().contains("没有这个目录"));
        // 送出去了、它还没收就没了
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-STOP", pid]).status()));
        b.drop_dir(0);
        b.choose(Pref::Mode, "auto");
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
        until(&mut [&mut b, &mut other], "断开", |b| b.iter().all(|b| !b.has_conn()));
        b.attach(w.conn());
        other.attach(w.conn());
        until(&mut [&mut b, &mut other], "再送一回", |b| b.iter().all(|b| b.connected() && is(b, "auto", "high", &[])) && b[0].loses().is_empty());
        assert!(b.refused.is_none(), "{:?}", b.refused);
    }

    /// 断着时点开的文件、改动，读到一半断了的，连上了自己读出来；点了要它做的说一声，不悄悄丢
    #[test]
    #[ignore = "要 edith 的程序"]
    fn what_you_ask_to_see_survives_a_break() {
        let w = World::new("see");
        std::fs::create_dir_all(w.root.join("work/深/里")).unwrap();
        std::fs::write(w.root.join("work/深/里/说明.md"), "").unwrap();
        std::fs::write(w.root.join("work/a.txt"), "一\n").unwrap();
        let big: Vec<u8> = (0..(3usize << 20) + 77).map(|i| (i / 251) as u8).collect();
        std::fs::write(w.root.join("work/big.png"), &big).unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        b.choose(Pref::Mode, "full");
        say(&mut b, r#"调用工具 write_file 参数 {"path":"新的.txt","content":"二\n"}"#);
        until(&mut [&mut b], "看到改动", |b| idle(b[0]) && b[0].changes.len() == 1);
        let path = b.changes[0].path.clone();
        let see = |b: &mut Brain| {
            (b.diff, b.sought) = (None, None);
            b.read.clear();
            b.read_file("a.txt");
            b.look_diff(&path);
            b.seek_file("说明.md");
        };
        let seen = |b: &Brain| {
            let diff = b.diff.as_ref().is_some_and(|d| d.0 == path && d.1.as_ref().is_ok_and(|d| d["new"] == "二\n"));
            let sought = b.sought.as_ref().is_some_and(|s| s.1.as_deref().is_some_and(|at| at.ends_with("说明.md")));
            diff && sought && matches!(b.read.as_slice(), [(path, Ok(all))] if path == "a.txt" && all == "一\n".as_bytes())
        };
        // 断着点的；中间又没连成过一次
        cut_off(&w, &mut b);
        see(&mut b);
        cut_off(&w, &mut b);
        assert!(b.read.is_empty(), "还在等，不算没读成");
        // 要它做的：说一声，摆着的不动
        b.strays = vec![("/旧的".into(), 2)];
        let acts: [fn(&mut Brain); 6] = [|b| b.revert(None), |b| b.stop_all(), |b| b.adopt(0), |b| b.stop_agent("x"), |b| b.retry_now(), |b| b.rename("x", "y")];
        for act in acts {
            act(&mut b);
            assert_eq!(b.refused.take().as_deref(), Some(COMING));
        }
        b.tell_agent("x", "补一句");
        assert!(b.stopping.is_none() && b.strays.len() == 1 && matches!(b.told.take(), Some(Err((text, _))) if text == "补一句"));
        b.strays.clear();
        b.attach(w.conn());
        until(&mut [&mut b], "连上了都读出来", |b| seen(b[0]));
        assert!(b.reading.is_empty() && b.comparing.is_none() && b.seeking.is_none() && b.refused.is_none());
        // 送出去了、还没回就没了
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-STOP", pid]).status()));
        see(&mut b);
        b.find_files("说明");
        b.look_memos("", false);
        b.look_inside("二");
        b.check_server("s");
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
        until(&mut [&mut b], "断开", |b| !b[0].has_conn());
        assert!(!b.checked.contains_key("s"), "不一直写着正在连");
        b.attach(w.conn());
        assert!(!b.asking_memos() && b.looked.1);
        until(&mut [&mut b], "再要一遍", |b| seen(b[0]));
        b.find_files("说明");
        until(&mut [&mut b], "@ 还找得到", |b| b[0].named.iter().any(|n| n.ends_with("说明.md")));
        // 找过的词断一下还算找过
        b.look_inside("二");
        until(&mut [&mut b], "找完", |b| b[0].searched("二"));
        b.read.clear();
        // 读到一半又点了一次；断开时文件换过了，从头来，不拼出两截
        b.read_file("big.png");
        until(&mut [&mut b], "读了一些", |b| b[0].reading.get("big.png").is_some_and(|all| !all.is_empty()));
        b.read_file("big.png");
        until(&mut [&mut b], "读完", |b| !b[0].read.is_empty());
        assert!(matches!(b.read.as_slice(), [(_, Ok(all))] if *all == big), "接错了");
        b.read_file("big.png");
        until(&mut [&mut b], "读了一些", |b| b[0].reading.get("big.png").is_some_and(|all| !all.is_empty()));
        b.conn.as_ref().unwrap().cut();
        until(&mut [&mut b], "断开", |b| !b[0].has_conn());
        assert!(b.reading.contains_key("big.png"), "没读完就断了");
        b.read.clear();
        let big: Vec<u8> = big.iter().map(|x| !x).collect();
        std::fs::write(w.root.join("work/big.png"), &big).unwrap();
        b.attach(w.conn());
        assert!(b.searched("二"));
        until(&mut [&mut b], "读完", |b| !b[0].read.is_empty());
        assert!(matches!(b.read.as_slice(), [(_, Ok(all))] if *all == big));
    }

    /// 目录旁边的分支换了跟着换；给这段会话另外加一个目录，@ 找得到，另开一段带过去，再去掉
    #[test]
    #[ignore = "要 edith 的程序"]
    fn knows_the_branch_and_takes_more_directories() {
        let w = World::new("dirs");
        let (git, other) = (w.root.join("work/.git"), w.root.join("另一个"));
        std::fs::create_dir_all(&git).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(other.join("logo.svg"), "").unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "分支", |b| b[0].branch.as_deref() == Some("main"));
        std::fs::write(git.join("HEAD"), "ref: refs/heads/登录\n").unwrap();
        until(&mut [&mut b], "换了分支", |b| b[0].branch.as_deref() == Some("登录"));
        // 断开的那一下照样写着，连上了再换成新的
        b.look_space();
        until(&mut [&mut b], "占多少", |b| b[0].space.is_some());
        let server = b.server.clone();
        cut_off(&w, &mut b);
        std::fs::write(git.join("HEAD"), "ref: refs/heads/发布\n").unwrap();
        b.space.as_mut().unwrap().path = "旧的".into();
        b.choose(Pref::Mode, "plan");
        b.attach(w.conn());
        assert!(b.branch.as_deref() == Some("登录") && b.space.is_some() && b.server == server && !server.is_empty(), "{:?} {}", b.branch, b.server);
        until(&mut [&mut b], "都是新的了", |b| b[0].branch.as_deref() == Some("发布") && b[0].space.as_ref().is_some_and(|s| s.path != "旧的"));
        say(&mut b, "只聊天");
        until(&mut [&mut b], "会不会加", |b| b[0].dirs().is_some());
        let (id, dir) = (b.current().unwrap().to_string(), other.to_string_lossy().into_owned());
        let mut late = w.client();
        late.open(&id);
        until(&mut [&mut b, &mut late], "断着时换的权限存上了", |b| b[1].conv.as_ref().is_some_and(|c| c.known && c.prefs.mode == "plan"));
        b.add_dir(&id, dir.clone());
        until(&mut [&mut b], "加上了", |b| b[0].dirs() == Some(std::slice::from_ref(&dir)));
        b.add_dir(&id, w.root.join("没有").to_string_lossy().into_owned());
        until(&mut [&mut b], "没有的加不上", |b| b[0].refused.as_ref().is_some_and(|why| why.contains("没有这个目录")));
        let named = |b: &Brain, path: &std::path::Path| b.named(&path.to_string_lossy()).to_string();
        assert_eq!((named(&b, &other), named(&b, &other.join("logo.svg")).replace('\\', "/")), ("另一个".into(), "另一个/logo.svg".into()));
        assert_eq!((b.named(&format!("{}/a", b.workspace)), b.named("/别处/x")), ("a", "/别处/x"));
        b.find_files("logo");
        until(&mut [&mut b], "找到了", |b| b[0].named.iter().any(|name| name.ends_with("另一个/logo.svg")));
        until(&mut [&mut b], "存好了", |b| idle(b[0]) && b[0].conv.as_ref().is_some_and(|c| !c.history.is_empty()));
        let last = b.conv.as_ref().unwrap().history.len() - 1;
        b.part(last);
        until(&mut [&mut b], "另开一段", |b| b[0].parted.is_some());
        let new = b.parted.take().unwrap().0;
        b.open(&new);
        until(&mut [&mut b], "带过去了", |b| b[0].current() == Some(new.as_str()) && b[0].dirs().is_some_and(|all| all.len() == 1));
        b.drop_dir(0);
        until(&mut [&mut b], "去掉了", |b| b[0].dirs().is_some_and(<[String]>::is_empty) && b[0].pending.is_empty());
        b.open(&id);
        until(&mut [&mut b], "原来那段还在", |b| b[0].dirs().is_some_and(|all| all.len() == 1));
        // 在它下面新开的：还没说话就带着；从卡片另开的也带着；去掉了的建好以后不会又回来
        b.new_under(&id);
        until(&mut [&mut b], "下面新开的带着", |b| b[0].dirs().is_some_and(|all| all.len() == 1));
        say(&mut b, "只聊天");
        until(&mut [&mut b], "建好了", |b| idle(b[0]) && b[0].conv.as_ref().is_some_and(|c| !c.history.is_empty()));
        let own = b.current().unwrap().to_string();
        let kid = b.spawn(&id, "只聊天", "");
        for one in [&own, &kid] {
            until(&mut [&mut b], "列出来", |b| b[0].summaries.iter().any(|s| s.id == *one));
            b.open(one);
            until(&mut [&mut b], "建好的也带着", |b| b[0].current() == Some(one.as_str()) && b[0].dirs().is_some_and(|all| all.len() == 1));
        }
        b.new_under(&id);
        until(&mut [&mut b], "又带着", |b| b[0].dirs().is_some_and(|all| all.len() == 1));
        b.drop_dir(0);
        say(&mut b, "只聊天");
        until(&mut [&mut b], "又建好了", |b| idle(b[0]) && b[0].conv.as_ref().is_some_and(|c| !c.history.is_empty()));
        let bare = b.current().unwrap().to_string();
        b.open(&id);
        until(&mut [&mut b], "上级的没动", |b| b[0].dirs().is_some_and(|all| all.len() == 1));
        b.open(&bare);
        until(&mut [&mut b], "去掉了就没有", |b| b[0].current() == Some(bare.as_str()) && b[0].dirs().is_some_and(<[String]>::is_empty) && b[0].pending.is_empty());
    }

    /// 会话里开一段子会话：列在它下面，两边都看得出是谁说的；自己也能在它下面开
    #[test]
    #[ignore]
    fn a_session_opens_one_below_itself() {
        let w = World::new("kin");
        let mut b = w.client();
        say(&mut b, r#"调用工具 create_session 参数 {"message":"原样回答：七个","title":"小的"}"#);
        let top = b.current().unwrap().to_string();
        let kid = |b: &Brain| b.summaries.iter().find(|s| s.title == "小的").map(|s| (s.id.clone(), s.parent.clone(), s.born > 0));
        until(&mut [&mut b], "回话送到", |b| idle(b[0]) && shows(b[0]).join("\n").contains("会话「小的」回话了") && b[0].kids_busy() == 0);
        let (id, parent, born) = kid(&b).unwrap();
        assert_eq!((parent.as_deref(), born, b.parent()), (Some(top.as_str()), true, None));
        // 它做完了不用另外标：看主会话就行
        assert!(!b.unseen.contains(&id) && !std::mem::take(&mut b.alerts).is_empty());
        // 交出去、等它回来、收到回话：只在都完了时提醒一次
        b.choose(Pref::Mode, "full");
        // 标题会写进交给子会话的那句里：假模型别照着它做
        b.rename(&top, "主");
        until(&mut [&mut b], "改名", |b| idle(b[0]) && b[0].title() == "主");
        let nap = json!({ "message": r#"调用工具 run_shell 参数 {"command":"sleep 1.5"}"#, "title": "久的" });
        b.send(format!("调用工具 create_session 参数 {nap}"), false);
        let (t, mut rang, mut waited) = (Instant::now(), 0, false);
        while !(idle(&b) && b.kids_busy() == 0 && shows(&b).join("\n").contains("会话「久的」回话了")) {
            assert!(t.elapsed() < Duration::from_secs(12), "{}", shows(&b).join("\n"));
            std::thread::sleep(Duration::from_millis(2));
            b.poll();
            rang += !std::mem::take(&mut b.alerts).is_empty() as usize;
            waited |= idle(&b) && b.kids_busy() == 1;
        }
        assert_eq!((rang, waited), (1, true));
        // 重新打开还是这些（存档里送回来的接在上一条下面，不另起一条）
        let live = stored(&b).join("\n");
        b.open(&top);
        until(&mut [&mut b], "重新打开", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().loaded);
        assert_eq!(live, stored(&b).join("\n"));
        b.open(&id);
        until(&mut [&mut b], "打开子会话", |b| idle(b[0]) && shows(b[0]).len() == 2);
        let first = &b.messages().0[0];
        assert!(first.from.as_deref().is_some_and(|from| from.starts_with("会话「")) && first.text() == "原样回答：七个", "{:?}", shows(&b));
        assert_eq!(b.parent(), Some(top.as_str()));
        // 输入框里 @ 得到别的会话：连着这段的在前，这段自己不列
        let near = |b: &Brain, name: &str| crate::find::near(b, name).into_iter().map(|w| (w.name, w.about, w.put)).collect::<Vec<_>>();
        let main = ("主".to_string(), "主会话 · 现在".to_string(), format!("会话「主」（{}）", &top[..8]));
        let all = near(&b, "");
        assert_eq!((all.len(), &all[0], all[1].1.as_str()), (2, &main, "会话 · 现在"));
        assert_eq!((near(&b, "主"), near(&b, "小的").len()), (vec![main], 0));
        b.new_under(&id);
        assert_eq!((b.title().as_str(), b.parent()), ("新的子会话", Some(id.as_str())));
        say(&mut b, "只聊天");
        let own = b.current().unwrap().to_string();
        until(&mut [&mut b], "列出来", |b| b[0].summaries.iter().any(|s| s.id == own));
        assert_eq!(b.parent(), Some(id.as_str()));
        // 中间那段删掉：下面的还在
        b.manage(&id, "sessions.remove", json!({ "id": id, "kids": false }));
        until(&mut [&mut b], "删掉", |b| b[0].summaries.len() == 3);
        let mut left: Vec<_> = crate::kin::tree(&b.summaries, &Default::default(), None).iter().map(|k| (k.deep, k.kids)).collect();
        left.sort();
        assert_eq!(left, [(0, 0), (0, 1), (1, 0)]);
        // 隔一层的：中间那段等下面的回来又干一轮，还是替主会话干的，不单独标、不多提醒
        b.open(&top);
        until(&mut [&mut b], "打开主会话", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().loaded);
        b.alerts.clear();
        let deep = json!({ "message": r#"调用工具 run_shell 参数 {"command":"sleep 0.6"}"#, "title": "底下的" });
        let middle = json!({ "message": format!("调用工具 create_session 参数 {deep}"), "title": "中间的" });
        b.send(format!("调用工具 create_session 参数 {middle}"), false);
        let (t, mut rang) = (Instant::now(), 0);
        while !(idle(&b) && b.kids_busy() == 0 && shows(&b).join("\n").contains("会话「中间的」回话了")) {
            assert!(t.elapsed() < Duration::from_secs(12), "{}", shows(&b).join("\n"));
            std::thread::sleep(Duration::from_millis(2));
            b.poll();
            rang += !std::mem::take(&mut b.alerts).is_empty() as usize;
        }
        let middle = b.summaries.iter().find(|s| s.title == "中间的").unwrap().id.clone();
        assert_eq!((rang, b.unseen.contains(&middle)), (1, false));
        // 主会话闲着、子会话在干：一次都停下，不又自己接着干；一起删，打开着的是下面那段也一样
        let nap = json!({ "message": r#"调用工具 run_shell 参数 {"command":"sleep 9"}"#, "title": "睡着的" });
        b.send(format!("调用工具 create_session 参数 {nap}"), false);
        until(&mut [&mut b], "交出去", |b| idle(b[0]) && b[0].kids_busy() == 1 && !b[0].moving());
        b.stop_all();
        assert!(b.stopping());
        until(&mut [&mut b], "都停下", |b| idle(b[0]) && b[0].kids_busy() == 0 && shows(b[0]).join("\n").contains("会话「睡着的」被停下了"));
        assert!(!b.stopping() && !b.moving());
        let nap = b.summaries.iter().find(|s| s.title == "睡着的").unwrap().id.clone();
        b.open(&nap);
        until(&mut [&mut b], "打开它", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().loaded);
        b.manage(&top, "sessions.remove", json!({ "id": top, "kids": true }));
        until(&mut [&mut b], "一起删", |b| b[0].conv.is_none() && b[0].summaries.len() == 1);
        assert_eq!(b.summaries[0].id, own);
    }

    #[test]
    #[ignore]
    fn sets_up_a_model_then_renames_and_removes() {
        let mut w = World::new("setup");
        w.fresh = true;
        let mut b = w.client();
        until(&mut [&mut b], "报模型", |b| b[0].modern());
        assert!(b.unset && b.manage && b.models.is_empty());
        // 没配就发：话还回来，说清缺什么
        b.send("在吗".into(), false);
        until(&mut [&mut b], "还回来", |b| b[0].returned.is_some());
        assert!(b.status.contains("模型"), "{}", b.status);
        let url = format!("http://127.0.0.1:{}/v1", w.port);
        b.offered_models(&url, "", "");
        until(&mut [&mut b], "问完", |b| !b[0].waiting);
        assert!(b.page_error.contains("直接填模型名") && b.offered.is_empty(), "{}", b.page_error);
        b.save_model(None, "127.0.0.1", "", "fake", "", "", json!({}));
        until(&mut [&mut b], "存完", |b| !b[0].waiting);
        assert!(b.page_error.contains("http"), "{}", b.page_error);
        b.save_model(None, &url, "k", "fake", "假的", "", json!({ "vision": "no", "thinking": "toggle", "contextTokens": "64k", "extraBody": "{\"top_p\": 0.9}" }));
        until(&mut [&mut b], "存好", |b| b[0].saved && b[0].models.len() == 1 && b[0].pending.is_empty());
        let m = b.models[0].clone();
        assert_eq!((m.title.as_str(), m.name.as_str(), m.key, m.fixed, b.default_model.as_str()), ("假的", "fake", true, false, m.id.as_str()));
        assert_eq!((m.vision, m.tune["vision"].as_str(), m.tune["thinking"].as_str(), m.levels.len()), (false, Some("no"), Some("toggle"), 2));
        assert_eq!((&m.tune["extraBody"], &m.tune["contextTokens"]), (&json!("{\"top_p\": 0.9}"), &json!(64_000)));
        say(&mut b, "只聊天");
        let usage = b.conv.as_ref().and_then(|c| c.usage.clone()).unwrap();
        assert_eq!((usage.limit, usage.guessed, usage.compact.is_some()), (64_000, false, true));
        let id = b.current().unwrap().to_string();
        b.rename(&id, "新名字");
        until(&mut [&mut b], "改名", |b| b[0].title() == "新名字");
        b.manage(&id, "sessions.remove", json!({ "id": id, "kids": false }));
        until(&mut [&mut b], "删掉", |b| idle(b[0]) && b[0].conv.is_none() && b[0].summaries.is_empty());
        b.save_service(Some((&m.url, &m.secret)), &m.url, "", "", &[]);
        until(&mut [&mut b], "删模型", |b| b[0].models.is_empty() && b[0].unset);
    }

    #[test]
    #[ignore]
    fn a_service_comes_and_goes() {
        let mut w = World::new("service");
        w.fresh = true;
        let mut b = w.client();
        until(&mut [&mut b], "报模型", |b| b[0].modern());
        let url = format!("http://127.0.0.1:{}/v1", w.port);
        let names = |all: &[&str]| all.iter().map(|m| m.to_string()).collect::<Vec<_>>();
        let have = |b: &Brain| b.models.iter().map(|m| m.name.clone()).collect::<Vec<_>>();
        let settled = |b: &Brain| b.pending.is_empty() && !b.waiting;
        // 接一家：几个一次加上，头一个是默认的
        b.save_service(None, &url, "k", "X_KEY", &names(&["fake", "two"]));
        until(&mut [&mut b], "接好", |b| settled(b[0]) && b[0].models.len() == 2);
        assert_eq!((have(&b), b.default_model.clone(), b.models[1].secret.as_str()), (names(&["fake", "two"]), b.models[0].id.clone(), "X_KEY"));
        assert!(crate::services::shops(&b).len() == 1 && std::mem::take(&mut b.saved));
        let from = (url.clone(), "X_KEY".to_string());
        // 整家关掉：没得用了，但还列着；再打开
        b.switch_service(&url, "X_KEY", false);
        until(&mut [&mut b], "关掉", |b| settled(b[0]) && b[0].models.is_empty());
        let off = b.off.clone().unwrap();
        assert_eq!((off.len(), off[0].models.clone(), off[0].key, crate::services::shops(&b).len()), (1, names(&["fake", "two"]), true, 1));
        b.switch_service(&url, "X_KEY", true);
        until(&mut [&mut b], "打开", |b| settled(b[0]) && b[0].models.len() == 2 && b[0].off.as_ref().is_some_and(Vec::is_empty));
        // 勾掉一个、加一个
        b.save_service(Some((&from.0, &from.1)), &url, "", "", &names(&["fake", "three"]));
        until(&mut [&mut b], "换一个", |b| settled(b[0]) && have(b[0]) == names(&["fake", "three"]));
        say(&mut b, "只聊天");
        // 旧的 edith：一个一个来
        b.off = None;
        b.save_service(Some((&from.0, &from.1)), &url, "k2", "", &names(&["fake", "four"]));
        until(&mut [&mut b], "旧的也行", |b| settled(b[0]) && have(b[0]) == names(&["fake", "four"]));
        // 不要了：密钥也没了
        b.save_service(Some((&from.0, &from.1)), &url, "", "", &[]);
        until(&mut [&mut b], "不要了", |b| settled(b[0]) && b[0].models.is_empty() && b[0].unset);
        b.look_secrets();
        until(&mut [&mut b], "密钥", |b| b[0].secrets.as_ref().is_some_and(Vec::is_empty));
    }

    /// 两个客户端开着同一段：一边改的，另一边马上跟着变（以前要等下一轮）
    #[test]
    #[ignore]
    fn a_change_in_one_client_shows_in_the_other() {
        let w = World::new("two");
        let (mut a, mut b) = (w.client(), w.client());
        until(&mut [&mut a, &mut b], "连上", |b| b[0].modern() && b[1].modern());
        say(&mut a, "只聊天");
        let id = a.current().unwrap().to_string();
        until(&mut [&mut a, &mut b], "列表里有", |b| b[1].summaries.len() == 1);
        b.open(&id);
        until(&mut [&mut a, &mut b], "打开", |b| idle(b[1]) && shows(b[1]).len() == 2);
        a.rename(&id, "新名字");
        until(&mut [&mut a, &mut b], "改名", |b| b[1].title() == "新名字");
        a.choose(Pref::Mode, "plan");
        until(&mut [&mut a, &mut b], "换权限", |b| b[1].conv.as_ref().unwrap().prefs.mode == "plan");
        // 改了头一句重发：另一边换成新的，也能切回去
        until(&mut [&mut a, &mut b], "闲着", |b| idle(b[0]));
        assert!(a.resend(0, "只聊天，换一句".into()));
        until(&mut [&mut a, &mut b], "换成新的", |b| idle(b[1]) && shows(b[1]).len() == 2 && shows(b[1])[0].contains("换一句"));
        until(&mut [&mut a, &mut b], "看得到另一支", |b| b[1].conv.as_ref().unwrap().forks.len() == 1);
        until(&mut [&mut a, &mut b], "闲着", |b| idle(b[0]) && idle(b[1]));
        assert_eq!(stored(&a), stored(&b));
        a.save_model(None, "http://127.0.0.1:9/v1", "", "多的一个", "", "", json!({}));
        until(&mut [&mut a, &mut b], "多了个模型", |b| b[1].models.iter().any(|m| m.title == "多的一个"));
        a.manage(&id, "sessions.remove", json!({ "id": id, "kids": false }));
        until(&mut [&mut a, &mut b], "删掉", |b| b[1].conv.is_none() && b[1].summaries.is_empty());
        assert_eq!(b.removed, [id]);
    }

    #[test]
    #[ignore]
    fn shows_changes_takes_them_back_and_reads_pictures() {
        let w = World::new("changes");
        let path = w.root.join("work/a.txt");
        std::fs::write(&path, "一\n二\n").unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "报模型", |b| b[0].modern());
        b.choose(Pref::Mode, "full");
        say(&mut b, r#"调用工具 read_file 参数 {"path":"a.txt"}"#);
        b.alerts.clear();
        say(&mut b, &format!("调用工具 write_file 参数 {}", json!({ "path": "a.txt", "content": "一\n三\n四\n" })));
        until(&mut [&mut b], "看到改动", |b| !b[0].changes.is_empty());
        assert_eq!(b.alerts.len(), 1);
        let c = b.changes[0].clone();
        assert!(c.path.ends_with("a.txt") && c.known, "{c:?}");
        assert_eq!((c.status.as_str(), c.added, c.removed), ("M", 2, 1));
        b.look_diff(&c.path);
        until(&mut [&mut b], "差异", |b| b[0].diff.is_some());
        let d = b.diff.take().unwrap().1.unwrap();
        assert_eq!((d["old"].as_str(), d["new"].as_str()), (Some("一\n二\n"), Some("一\n三\n四\n")));
        b.revert(None);
        until(&mut [&mut b], "撤回", |b| idle(b[0]) && b[0].changes.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "一\n二\n");
        // 它改完我也改了同一行：先不撤、说原因，再撤一次才整份换回去
        say(&mut b, r#"调用工具 read_file 参数 {"path":"a.txt"}"#);
        say(&mut b, &format!("调用工具 write_file 参数 {}", json!({ "path": "a.txt", "content": "一\n三\n" })));
        std::fs::write(&path, "一\n我的\n").unwrap();
        b.revert(Some(&c.path));
        until(&mut [&mut b], "说没撤", |b| b[0].refused.is_some());
        assert!(b.is_mixed(&c.path) && b.refused.take().unwrap().starts_with("a.txt 没撤"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "一\n我的\n");
        b.revert(Some(&c.path));
        until(&mut [&mut b], "撤回", |b| idle(b[0]) && b[0].changes.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "一\n二\n");
        // GBK 的文件看到的是正常的字
        std::fs::write(w.root.join("work/老.txt"), b"\xce\xc2\xb6\xc8\xb9\xfd\xb8\xdf\n").unwrap();
        b.read_file("老.txt");
        until(&mut [&mut b], "读完", |b| !b[0].read.is_empty());
        assert_eq!(b.read.pop().unwrap().1.unwrap(), "温度过高\n".as_bytes());
        // 比一块大的文件接着读；没有的说原因
        let big: Vec<u8> = (0..(1usize << 20) + 77).map(|i| i as u8).collect();
        std::fs::write(w.root.join("work/big.png"), &big).unwrap();
        let at = w.root.join("work/big.png").to_string_lossy().into_owned();
        b.read_file(&at);
        b.read_file("/没有的.png");
        until(&mut [&mut b], "读完", |b| b[0].read.len() == 2);
        for (path, got) in std::mem::take(&mut b.read) {
            assert_eq!(got.ok(), (path == at).then(|| big.clone()), "{path}");
        }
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

    /// 一批一批往前取，取完和一次取全的一样；切分支、断了重连都还接得上
    #[test]
    #[ignore]
    fn pages_a_long_conversation() {
        let w = World::new("page");
        let mut b = w.client();
        for i in 0..5 {
            say(&mut b, &if i == 2 { r#"调用工具 list_directory 参数 {"path":"."}"#.to_string() } else { format!("只聊天 {i}") });
        }
        let ids = |b: &Brain| b.messages().0.iter().map(|m| (m.id.clone(), m.index)).collect::<Vec<_>>();
        let id = b.current().unwrap().to_string();
        b.open(&id);
        until(&mut [&mut b], "全取来", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().loaded);
        let (all, all_ids) = (stored(&b), ids(&b));
        assert!(!b.has_older() && all.len() == 10, "{all:?}");

        b.page = 1;
        b.open(&id);
        until(&mut [&mut b], "最近的", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().loaded);
        assert_eq!(stored(&b), all[8..]);
        assert!(b.has_older());
        b.load_older(false);
        b.load_older(false); // 正在取：不重复要
        until(&mut [&mut b], "再往前", |b| idle(b[0]));
        assert_eq!(stored(&b), all[6..]);

        // 新的一轮、在取来的那句上改了重发：前面没取的不受影响
        say(&mut b, "只聊天 5");
        assert_eq!(stored(&b).len(), 6);
        let at = all_ids[8].1.unwrap();
        assert!(b.resend(at, "只聊天 改".into()));
        until(&mut [&mut b], "改完", |b| idle(b[0]) && stored(b[0]).len() == 4);
        b.settings(&id);
        until(&mut [&mut b], "看得到分支", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().forks.len() == 1);
        b.switch(at, -1);
        until(&mut [&mut b], "切回来", |b| idle(b[0]) && stored(b[0]).len() == 6);
        assert_eq!(stored(&b)[..4], all[6..]);

        b.load_older(true);
        until(&mut [&mut b], "全取来", |b| idle(b[0]));
        assert!(!b.has_older());
        assert_eq!((&stored(&b)[..10], &ids(&b)[..10]), (&all[..], &all_ids[..]));
    }

    /// 读到的、写出来的图片、声音、视频接在那一步下面；收成一行的接在那行下面；放过了的、回答里自己贴着的不再放
    #[test]
    fn plays_what_was_read_and_written() {
        let step = |id: &str, name: &str, media: &[&str]| {
            let media = media.iter().map(|p| p.to_string()).collect();
            Tool { id: id.into(), name: name.into(), status: "完成", arguments: json!({ "path": "图.png" }), media, ..Tool::default() }
        };
        let see = |tools: Vec<Tool>, answer: &str, open: &[&str]| {
            let mut blocks: Vec<Block> = tools.into_iter().map(|t| Block::Tool(Box::new(t))).collect();
            blocks.push(Block::Text(answer.into()));
            let open = open.iter().map(|k| k.to_string()).collect();
            let v = view(&Msg::new("m".into(), false, blocks), &[], false, &How { open: &open, full: false, asks: Vec::new() });
            let brief = |l: &Line| match l {
                Line::Row(r) if r.count.is_empty() => r.title.clone(),
                Line::Row(r) => r.count.clone(),
                Line::Picture { path, .. } => format!("图{path}"),
                Line::Media(path) => format!("放{path}"),
                Line::Body(t) => t.clone(),
                other => format!("{other:?}"),
            };
            v.lines.iter().map(brief).filter(|l| !l.is_empty()).collect::<Vec<_>>()
        };
        assert_eq!(see(vec![step("a", "run_shell", &["/w/图.png", "/w/说.mp3", "/w/片.MOV", "/w/别的.txt"])], "好了", &[]), ["跑命令", "图/w/图.png", "放/w/说.mp3", "放/w/片.MOV", "好了"]);
        // 收着的两步：都接在那一行下面，一样的只放一遍；点开了的各在各的下面
        let two = || vec![step("a", "run_shell", &["/w/图.png"]), step("b", "read_file", &["/w/图.png", "/w/说.mp3"])];
        assert_eq!(see(two(), "好了", &[]), ["2 步", "图/w/图.png", "放/w/说.mp3", "好了"]);
        assert_eq!(see(two(), "好了", &[&format!("a{}", crate::opened::RUN)]), ["2 步", "跑命令", "图/w/图.png", "读文件", "放/w/说.mp3", "好了"]);
        // 回答里贴着的（相对路径、反斜杠写的也认得出是同一个）、只有链接的声音
        assert_eq!(see(two(), "看：\n![图](./图.png)\n[听一下](说.mp3)", &[]), ["2 步", "看：", "图./图.png", "放说.mp3"]);
        assert_eq!(see(vec![step("a", "run_shell", &["C:\\w\\图.png"])], "![图](图.png)", &[]), ["跑命令", "图图.png"]);
        assert_eq!(see(vec![step("a", "run_shell", &["/w/大图.png"])], "![图](图.png)", &[]), ["跑命令", "图/w/大图.png", "图图.png"]);
        // 很多张只放前面几张
        let many: Vec<String> = (0..12).map(|n| format!("/w/{n}.png")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(see(vec![step("a", "run_shell", &many[..8]), step("b", "run_shell", &many[8..])], "", &[]).len(), 10);
        // 旧的 edith 不报：读的那张图、能力结果里写着的文件；没读成的、网页的截图、命令打出来的字不算
        let old = |name: &str, status: &'static str| Tool { status, result: "好了\n文件：/m/说.wav".into(), ..step("a", name, &[]) };
        assert_eq!(see(vec![old("read_file", "完成")], "", &[]), ["读文件", "图图.png"]);
        assert_eq!(see(vec![old("friday__speak", "完成")], "", &[])[1..], ["放/m/说.wav"]);
        for (name, status) in [("read_file", "失败"), ("run_shell", "完成"), ("friday__browser_open", "完成")] {
            assert_eq!(see(vec![old(name, status)], "", &[]).len(), 1, "{name}");
        }
        // 事件里报的、存档里记着的
        let mut m = Msg::new("m".into(), false, Vec::new());
        apply(&mut m, "tool", &json!({ "id": "a", "name": "run_shell", "arguments": {} }));
        apply(&mut m, "result", &json!({ "id": "a", "ok": true, "text": "", "media": ["/w/图.png"] }));
        let kept = history(
            &[
                json!({ "role": "user", "content": "看看", "x_edith_at": 1 }),
                json!({ "role": "assistant", "tool_calls": [{ "id": "a", "function": { "name": "run_shell", "arguments": "{}" } }] }),
                json!({ "role": "tool", "tool_call_id": "a", "content": "" }),
                json!({ "role": "user", "content": [{ "type": "image_url", "image_url": { "url": "file:///w/图.png" } }, { "type": "text", "text": "［工具图片］上面是工具给的图" }] }),
                json!({ "role": "assistant", "content": "好了", "x_edith_steps": [{ "type": "tool", "call": "a", "at": 2, "ok": true, "media": ["/w/图.png"] }] }),
            ],
            0,
        );
        assert_eq!(kept.iter().map(|m| m.user).collect::<Vec<_>>(), [true, false]);
        for m in [&mut m, &mut { kept }[1]] {
            assert_eq!(tool_mut(m, "a").unwrap().media, ["/w/图.png"]);
        }
    }

    #[test]
    fn pictures_in_answers_and_asked_rows() {
        // 画的图直接画出来；回答里贴了同一张的不画两遍；工具行写人看的名字
        let draw = |answer: &str| {
            let t = Tool { id: "t".into(), name: "friday__generate_image".into(), status: "完成", result: "生成 1 张。\n/m/猫 1.png\n文件：/m/猫 1.png".into(), ..Tool::default() };
            let m = Msg::new("m".into(), false, vec![Block::Tool(Box::new(t)), Block::Text(answer.into())]);
            let v = view(&m, &[], false, &How { open: &HashSet::new(), full: false, asks: Vec::new() });
            assert!(matches!(&v.lines[0], Line::Row(r) if r.says() == "画图"));
            v.lines.iter().filter(|l| matches!(l, Line::Picture { path, .. } if path == "/m/猫 1.png")).count()
        };
        assert_eq!((draw("好了"), draw("好了\n![猫](/m/猫%201.png)")), (1, 1));
        assert_eq!((tool_title("github__list_issues"), tool_title("run_shell"), tool_title("friday__别的")), ("github · list_issues".into(), "跑命令".into(), "别的".into()));
        assert_eq!(picture("  ![图 一](<out/a b.png>)"), Some(Line::Picture { path: "out/a b.png".into(), alt: "图 一".into() }));
        assert_eq!(picture("![x](file:///w/a%20b.jpg \"题\")"), Some(Line::Picture { path: "/w/a b.jpg".into(), alt: "x".into() }));
        assert_eq!([picture("![](a.mp4)"), picture("[听](b.wav)")], [Some(Line::Media("a.mp4".into())), Some(Line::Media("b.wav".into()))]);
        for other in ["![x](https://a.com/x.png)", "[x](a.png)", "[听](https://a.com/b.wav)", "看 [听](b.wav)", "看 ![x](a.png)", "![x](a.txt)", "![x](a.png", "![a](a.png) ![b](b.png)"] {
            assert_eq!(picture(other), None, "{other}");
        }
        let mut t = Tool { name: "ask_user".into(), brief: "哪种".into(), status: "在跑", ..Tool::default() };
        assert_eq!(asked(&t), "哪种");
        (t.status, t.result) = ("完成", "用户的回答：\n1. 哪种 → 卡片\n2. 平台 → Mac、Win\n照这个接着做，不用再确认。".into());
        assert_eq!(asked(&t), "哪种 → 卡片；Mac、Win");
    }

    #[test]
    #[ignore]
    fn answers_questions_with_two_windows_and_finds_the_words() {
        let w = World::new("ask");
        let (mut a, mut b) = (w.client(), w.client());
        let ask = r#"调用工具 ask_user 参数 {"questions":[{"question":"哪种样式","options":["卡片",{"label":"列表","detail":"省地方"}],"recommended":2},{"question":"平台","options":["Mac","Win"],"multiple":true}]}"#;
        a.send(ask.into(), false);
        until(&mut [&mut a, &mut b], "两边都问", |c| c[0].questioned().is_some() && c[1].questions.len() == 1);
        let q = a.questioned().unwrap();
        assert_eq!((q.asks.len(), q.asks[0].recommended, q.asks[0].options[1].1.as_str(), q.asks[1].multiple), (2, Some(1), "省地方", true));
        assert!(!std::mem::take(&mut a.alerts).is_empty(), "要提醒");
        a.reply_question(vec!["瀑布流".into(), "Mac、Win".into()]);
        until(&mut [&mut a, &mut b], "做完", |c| idle(c[0]) && c[1].questions.is_empty());
        assert!(shows(&a).iter().any(|m| m.contains("→ （用户自己写的）瀑布流；Mac、Win")), "{:?}", shows(&a));
        // 等着时停下：两边都收掉
        a.send(ask.into(), false);
        until(&mut [&mut a, &mut b], "又问", |c| c[0].questioned().is_some() && c[1].questions.len() == 1);
        a.stop();
        until(&mut [&mut a, &mut b], "停下", |c| idle(c[0]) && c[0].questions.is_empty() && c[1].questions.is_empty());
        // 名字里没有的词，内容里找得到
        let id = a.current().unwrap().to_string();
        a.look_inside("瀑布流");
        until(&mut [&mut a], "找到", |c| c[0].looked.1);
        assert_eq!(a.inside.first().map(|h| h.0.as_str()), Some(id.as_str()), "{:?}", a.inside);
        a.look_inside("没有这种词");
        until(&mut [&mut a], "找完", |c| c[0].looked.1);
        assert!(a.inside.is_empty());
    }

    #[test]
    #[ignore]
    fn gives_a_secret_and_keeps_the_list() {
        let w = World::new("secret");
        let (mut a, mut b) = (w.client(), w.client());
        let ask = r#"调用工具 request_secret 参数 {"name":"DEMO_KEY","reason":"发请求用"}"#;
        a.send(ask.into(), false);
        until(&mut [&mut a, &mut b], "两边都要", |c| c[0].questioned().is_some() && c[1].questions.len() == 1);
        let q = a.questioned().unwrap();
        assert_eq!((q.secret.as_deref(), q.asks[0].text.as_str()), (Some("DEMO_KEY"), "发请求用"));
        a.reply_secret("");
        until(&mut [&mut a, &mut b], "没给", |c| idle(c[0]) && c[1].questions.is_empty());
        assert!(shows(&a).iter().any(|m| m.contains("要密钥  DEMO_KEY · 没给")), "{:?}", shows(&a));
        a.send(ask.into(), false);
        until(&mut [&mut a], "又要", |c| c[0].questioned().is_some());
        a.reply_secret("demo-value-0123456789");
        until(&mut [&mut a], "存好", |c| idle(c[0]));
        assert!(shows(&a).iter().any(|m| m.contains("要密钥  DEMO_KEY\n\n结果：密钥 DEMO_KEY 已经存好")), "{:?}", shows(&a));
        assert!(!shows(&a).concat().contains("demo-value"));
        a.save_secret("other", "1");
        until(&mut [&mut a], "列出来", |c| c[0].saved && c[0].secrets.as_ref().is_some_and(|s| s.len() == 2));
        a.remove_secret("DEMO_KEY");
        until(&mut [&mut a], "删掉", |c| c[0].secrets.as_ref().is_some_and(|s| s.len() == 1 && s[0].name == "OTHER"));
        // 话里直接贴出来的：收进库，显示的是名字
        let pasted = "ghp_a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8";
        say(&mut a, &format!("只聊天，用 {pasted}"));
        assert_eq!(a.kept.take().as_deref(), Some("GITHUB_TOKEN"));
        assert!(shows(&a).iter().any(|m| m.contains("用 ${secret:GITHUB_TOKEN}")) && !shows(&a).concat().contains(pasted), "{:?}", shows(&a));
        same_after_reopen(&mut a);
        a.look_tools();
        until(&mut [&mut a], "写着从哪来", |c| c[0].secrets.as_ref().is_some_and(|s| s[0].from.as_ref().is_some_and(|f| f.0.contains("对话"))));
        a.release_secret("GITHUB_TOKEN");
        until(&mut [&mut a], "移出去", |c| c[0].secrets.as_ref().is_some_and(|s| s.len() == 1));
    }

    #[test]
    #[ignore]
    fn queues_after_this_turn_and_shows_what_the_context_holds() {
        let w = World::new("queue");
        let mut a = w.client();
        // 停在一道题上：这一轮一直没完
        a.send(r#"调用工具 ask_user 参数 {"questions":[{"question":"哪种","options":["甲","乙"]}]}"#.into(), false);
        until(&mut [&mut a], "问了", |c| c[0].questioned().is_some());
        for text in ["只聊天第二句", "只聊天第三句"] {
            a.send(text.into(), true);
            until(&mut [&mut a], "排上", |c| c[0].waiting().last().is_some_and(|w| w.text == text && !w.item.is_empty()));
        }
        assert!(a.questioned().is_some(), "排队的不打断正在问的");
        a.unqueue(1);
        until(&mut [&mut a], "撤回", |c| c[0].waiting().len() == 1 && c[0].returned.is_some());
        assert_eq!(a.returned.take().as_deref(), Some("只聊天第三句"));
        a.reply_question(vec!["甲".into()]);
        until(&mut [&mut a], "排着的做完", |c| idle(c[0]) && c[0].waiting().is_empty() && shows(c[0]).len() == 4);
        assert!(shows(&a)[2].contains("只聊天第二句"), "{:?}", shows(&a));
        // 用了多少：收着的和重新打开从存档读的一样
        let usage = a.conv.as_ref().unwrap().usage.clone().expect("没有用量");
        assert!(usage.used() > 0 && usage.limit > usage.used() && usage.parts.iter().any(|p| p.0 == "系统提示" && p.1 > 0), "{usage:?}");
        same_after_reopen(&mut a);
        assert_eq!(a.conv.as_ref().unwrap().usage, Some(usage));
        // 停下：没轮到的还给叫停的这边（附件也是），另一个窗口看着它们没了；别的会话的进那段的草稿
        let mut b = w.client();
        let id = a.current().unwrap().to_string();
        b.open(&id);
        a.send(r#"调用工具 run_shell 参数 {"command":"sleep 20"}"#.into(), false);
        until(&mut [&mut a, &mut b], "在干", |c| c.iter().all(|c| c.generating()));
        a.hold_files(vec!["/tmp/甲.txt".into()]);
        for (text, later) in [("后面的", true), ("补一句", false)] {
            a.send(text.into(), later);
        }
        let words = |c: &Brain| c.waiting().iter().map(|w| (split_files(&w.text).0.to_string(), w.adding, !w.item.is_empty())).collect::<Vec<_>>();
        let want = [("补一句".to_string(), true, true), ("后面的".to_string(), false, true)];
        until(&mut [&mut a, &mut b], "两边都看得到", |c| c.iter().all(|c| words(c) == want));
        a.hold_files(vec!["/tmp/乙.txt".into()]);
        a.stop();
        until(&mut [&mut a, &mut b], "停下", |c| c.iter().all(|c| idle(c) && c.waiting().is_empty()) && c[0].returned.is_some());
        assert_eq!((a.returned.take().as_deref(), &b.returned), (Some("补一句\n\n后面的"), &None));
        assert_eq!(a.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["甲.txt", "乙.txt"]);
        a.files.clear();
        a.send(r#"调用工具 run_shell 参数 {"command":"sleep 20"}"#.into(), false);
        until(&mut [&mut a], "又在干", |c| c[0].generating());
        a.hold_files(vec!["/tmp/丙.txt".into()]);
        a.send("换走了".into(), true);
        until(&mut [&mut a], "排上", |c| words(c[0]).len() == 1);
        a.stop();
        a.new_conversation();
        until(&mut [&mut a], "进草稿", |c| !c[0].unsaid.is_empty());
        assert_eq!((a.unsaid.pop(), &a.returned), (Some((id, ("换走了".to_string(), vec!["/tmp/丙.txt".to_string()]))), &None));
    }

    #[test]
    fn numbers_of_tokens_read_well() {
        assert_eq!([999, 1_234, 45_678, 1_000_000, 1_250_000].map(tokens), ["999", "1.2k", "46k", "1M", "1.2M"]);
    }

    /// 断着的时候答的、答了正好断开的：连上了它再问起，自己照答，只做一遍；拿得回来；别处先答了的收掉，说一声
    #[test]
    #[ignore = "要 edith 的程序"]
    fn answers_survive_a_break() {
        let w = World::new("given");
        let (mut b, mut other) = (w.client(), w.client());
        until(&mut [&mut b, &mut other], "模型", |b| b.iter().all(|b| !b.models.is_empty() && idle(b)));
        let file = |n: &str| w.root.join("work").join(n);
        let write = |n: &str| format!(r#"调用工具 write_file 参数 {{"path":"{n}","content":"x"}}"#);
        let row = |b: &Brain| b.stuck().map(|t| t.join(" ")).unwrap_or_default();
        b.choose(Pref::Mode, "plan");
        for how in ["断着答", "交了没到"] {
            let name = format!("{how}.txt");
            b.send(write(&name), false);
            until(&mut [&mut b], "问", |b| b[0].asking().is_some());
            b.alerts.clear();
            if how == "断着答" {
                let shown = shows(&b);
                cut_off(&w, &mut b);
                b.attach(Err(std::io::ErrorKind::NotFound.into())); // 重连没成一回
                assert!(shows(&b) == shown && !shown.is_empty(), "{shown:?}");
                // 卡片还在；答了收起来，写在输入框上面；撤回又摆出来
                assert!(b.asking().is_some_and(|a| a.summary.contains(&name)) && !b.holding());
                b.answer("deny");
                assert_eq!((b.asking().is_none(), b.holding(), row(&b).as_str()), (true, true, "拒绝"));
                b.recall();
                assert!(b.asking().is_some() && !b.holding() && b.returned.is_none());
                b.answer("allow");
            } else {
                b.conn = w.conn().ok();
                b.conn.as_ref().unwrap().cut();
                b.answer("allow");
                until(&mut [&mut b], "断开", |b| !b[0].has_conn());
            }
            assert_eq!((b.holding(), row(&b).as_str(), file(&name).exists()), (true, "允许执行", false), "{how}");
            b.attach(w.conn());
            until(&mut [&mut b], "做完", |b| idle(b[0]) && !b[0].generating() && b[0].given.is_empty() && file(&name).exists());
            assert!(!b.alerts.iter().any(|a| a.1.contains("等你确认")) && b.refused.is_none(), "{:?}", b.alerts);
        }
        same_after_reopen(&mut b);
        // 断着的时候做完了：画着的那半轮收掉，不留第二份
        b.send("慢：一句".into(), false);
        until(&mut [&mut b], "开始", |b| b[0].generating());
        cut_off(&w, &mut b);
        b.attach(Err(std::io::ErrorKind::NotFound.into()));
        assert!(b.generating());
        until(&mut [&mut other], "那边看着做完", |c| idle(c[0]) && c[0].summaries.iter().all(|s| !s.working) && c[0].live.is_empty());
        b.attach(w.conn());
        until(&mut [&mut b], "接上了", |b| b[0].connected() && idle(b[0]) && !b[0].generating());
        same_after_reopen(&mut b);
        // 没答的：连上了还是那张，不再提醒一遍，照样能答
        b.send(write("没答.txt"), false);
        until(&mut [&mut b], "问", |b| b[0].asking().is_some());
        b.alerts.clear();
        cut_off(&w, &mut b);
        b.attach(w.conn());
        until(&mut [&mut b], "又问起", |b| b[0].asking().is_some_and(|a| !a.request.is_null()));
        assert!(b.approvals.len() == 1 && b.alerts.is_empty());
        b.answer("allow");
        until(&mut [&mut b], "做完", |b| idle(b[0]) && !b[0].generating() && b[0].given.is_empty() && file("没答.txt").exists());
        // 断着的时候那边先答了：这边答的不算，说一声
        other.approvals.clear();
        b.send(write("别处.txt"), false);
        until(&mut [&mut b, &mut other], "两边都问", |c| c[0].asking().is_some() && c[1].approvals.len() == 1);
        cut_off(&w, &mut b);
        b.answer("allow");
        other.open(&b.current().unwrap().to_string());
        other.answer("deny");
        until(&mut [&mut other], "那边答完", |c| idle(c[0]) && c[0].given.is_empty());
        b.attach(w.conn());
        until(&mut [&mut b], "收掉", |b| b[0].connected() && b[0].doubt.is_none());
        assert!(b.given.is_empty() && !b.holding() && b.refused.take().is_some_and(|t| t.contains("没用上")) && !file("别处.txt").exists());
        // 问你的：断着答
        b.send(r#"调用工具 ask_user 参数 {"questions":[{"question":"哪种","options":["甲","乙"]},{"question":"几个","options":["一","二"]}]}"#.into(), false);
        until(&mut [&mut b], "问你", |b| b[0].questioned().is_some());
        cut_off(&w, &mut b);
        b.reply_question(vec!["乙".into(), String::new()]);
        assert_eq!((b.questioned().is_none(), row(&b).as_str()), (true, "乙"));
        b.attach(w.conn());
        until(&mut [&mut b], "做完", |b| idle(b[0]) && !b[0].generating() && b[0].given.is_empty());
        assert!(shows(&b).join("\n").contains("哪种 → 乙"), "{:?}", shows(&b));
    }

    /// 卡片还等着时改选了权限：照新的不用问的，卡片自己收起来、直接做；哪边改的都算
    #[test]
    #[ignore = "要 edith 的程序"]
    fn a_waiting_card_goes_when_the_mode_lets_it() {
        let w = World::new("let");
        let (mut b, mut other) = (w.client(), w.client());
        until(&mut [&mut b, &mut other], "模型", |b| b.iter().all(|b| !b.models.is_empty() && idle(b)));
        let file = |n: &str| w.root.join("work").join(n);
        for (n, name, mode, near) in [(1, "自动.txt", "auto", true), (2, "那边.txt", "full", false)] {
            b.choose(Pref::Mode, "plan");
            let write = json!([{ "name": "write_file", "arguments": { "path": name, "content": "x" } }]);
            b.send(format!("按活派活 {}", json!([{ "name": "甲", "task": format!("一起做 {write}") }])), false);
            until(&mut [&mut b, &mut other], "两边都问", |b| b[0].asking().is_some() && b[1].approvals.len() == 1);
            let id = b.current().unwrap().to_string();
            if near {
                b.choose(Pref::Mode, mode);
            } else {
                other.open(&id);
                other.choose(Pref::Mode, mode);
            }
            let over = |b: &Brain| b.approvals.is_empty() && idle(b) && shows(b).join("\n").matches("验收通过").count() == n;
            until(&mut [&mut b, &mut other], "收掉、做完", |c| over(c[0]) && c[1].approvals.is_empty() && file(name).exists());
            assert!(b.refused.is_none() && b.given.is_empty() && b.stuck().is_err());
        }
        same_after_reopen(&mut b);
    }

    /// 停在那儿等你时大脑没了（被杀、断电）：连上新起的，还是那张卡片、那一轮，做过的不重做；排着的照旧排着。它没了的时候答的也算数
    #[test]
    #[ignore = "要 edith 的程序"]
    fn what_waits_for_you_outlives_the_brain() {
        let w = World::new("outlive");
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        let file = |n: &str| w.root.join("work").join(n);
        b.choose(Pref::Mode, "plan");
        for (n, how) in ["连上了答", "没了的时候答"].into_iter().enumerate() {
            let name = format!("{n}.txt");
            b.send(format!(r#"调用工具 write_file 参数 {{"path":"{name}","content":"x"}}"#), false);
            until(&mut [&mut b], "问", |b| b[0].asking().is_some());
            b.send(format!("只聊天 {n}"), true);
            until(&mut [&mut b], "排着", |b| b[0].waiting().first().is_some_and(|w| !w.item.is_empty()));
            let (shown, turn) = (shows(&b), b.live.values().next().unwrap().turn.clone());
            b.alerts.clear();
            w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
            until(&mut [&mut b], "断开", |b| !b[0].has_conn());
            assert_eq!(shows(&b), shown, "断着的时候还是那个样子");
            if how == "没了的时候答" {
                b.answer("allow");
            }
            b.attach(w.conn());
            if how == "连上了答" {
                until(&mut [&mut b], "又问起", |b| b[0].pending.is_empty() && b[0].asking().is_some_and(|a| !a.request.is_null()));
                let now = (shows(&b), b.live.values().next().unwrap().turn.clone(), b.waiting().len(), b.approvals.len());
                assert_eq!(now, (shown, turn, 1, 1));
                b.answer("allow");
            }
            until(&mut [&mut b], "都做完", |b| idle(b[0]) && !b[0].generating() && b[0].given.is_empty() && b[0].waiting().is_empty() && shows(b[0]).len() == 4 * n + 4);
            assert!(file(&name).exists() && !b.alerts.iter().any(|a| a.1.contains("等你确认")) && b.refused.is_none(), "{how}：{:?}", b.alerts);
        }
        same_after_reopen(&mut b);
    }

    /// 「这个会话里都行」：放开了什么两个窗口都看得到，大脑重启了还算；收回了又问
    #[test]
    #[ignore = "要 edith 的程序"]
    fn what_was_allowed_can_be_taken_back() {
        let w = World::new("allowed");
        let (mut b, mut other) = (w.client(), w.client());
        until(&mut [&mut b, &mut other], "模型", |b| b.iter().all(|b| !b.models.is_empty() && idle(b)));
        b.choose(Pref::Mode, "plan");
        let run = r#"调用工具 run_shell 参数 {"command":"echo 1"}"#;
        b.send(run.into(), false);
        until(&mut [&mut b], "问", |b| b[0].asking().is_some());
        assert_eq!((b.approvals[0].always.as_str(), b.allowed().count()), ("跑命令：echo 1", 0));
        let id = b.current().unwrap().to_string();
        other.open(&id);
        b.answer("always");
        let done = |b: &Brain, n: usize| idle(b) && !b.generating() && b.given.is_empty() && shows(b).len() == n;
        until(&mut [&mut b, &mut other], "两边都看得到", |b| done(b[0], 2) && b.iter().all(|b| b.allowed().eq(["跑命令：echo 1"])));
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
        until(&mut [&mut b, &mut other], "断开", |b| b.iter().all(|b| !b.has_conn()));
        b.attach(w.conn());
        other.attach(w.conn());
        until(&mut [&mut b, &mut other], "连上", |b| b.iter().all(|b| b.connected() && idle(b)));
        b.send(run.into(), false);
        until(&mut [&mut b, &mut other], "没再问就做完了", |b| done(b[0], 4));
        // 断着收回的也算：连上了就收回，不又冒出来
        cut_off(&w, &mut other);
        other.unsay(0);
        assert!(other.allowed().next().is_none() && b.allowed().count() == 1);
        other.attach(w.conn());
        until(&mut [&mut b, &mut other], "收回了", |b| b.iter().all(|b| b.connected() && b.allowed().next().is_none() && idle(b)));
        b.send(run.into(), false);
        until(&mut [&mut b], "又问", |b| b[0].asking().is_some());
        b.answer("deny");
        until(&mut [&mut b], "做完", |b| done(b[0], 6));
    }

    /// 派出去的子智能体停在那儿等你时也一样：主智能体早说完了，大脑没了又起来，还是那张卡片、那个子智能体，批了接着做完、交回
    #[test]
    #[ignore = "要 edith 的程序"]
    fn what_a_helper_waits_for_outlives_the_brain() {
        let w = World::new("outlive-helper");
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        let file = w.root.join("work/sub.txt");
        b.choose(Pref::Mode, "plan");
        for (n, how) in ["连上了答", "没了的时候答"].into_iter().enumerate() {
            b.send(r#"按活派活 [{"task":"子任务：写一个文件","name":"写的"}]"#.into(), false);
            until(&mut [&mut b], "问", |b| b[0].asking().is_some() && idle(b[0]) && !b[0].generating() && b[0].agents.len() == n + 1);
            let look = |b: &Brain| (shows(b), b.agents[n].id.clone(), b.agents[n].running(), b.approvals.len());
            let shown = look(&b);
            assert!(shown.2 && b.approvals[0].agent.as_deref() == Some(&shown.1));
            // 那一行写着在等你、等了多久，不写它在干
            assert_eq!(b.asks(), [(format!("agent:{}", shown.1), "待确认")]);
            let turn = |b: &Brain| b.your_turn().map(|(words, at)| (words, (0..20_000).contains(&(b.now() - at))));
            assert_eq!(turn(&b), Some(("等你确认", true)));
            b.alerts.clear();
            w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
            until(&mut [&mut b], "断开", |b| !b[0].has_conn());
            if how == "没了的时候答" {
                b.answer("allow");
            }
            b.attach(w.conn());
            if how == "连上了答" {
                until(&mut [&mut b], "又问起", |b| idle(b[0]) && b[0].asking().is_some_and(|a| !a.request.is_null()));
                assert_eq!((look(&b), turn(&b)), (shown, Some(("等你确认", true))));
                b.answer("allow");
                assert!(b.your_turn().is_none() && b.asks().is_empty());
            }
            let done = |b: &[&mut Brain]| idle(b[0]) && !b[0].generating() && b[0].given.is_empty() && !b[0].agents[n].running() && shows(b[0]).last().is_some_and(|t| t.contains("验收通过"));
            until(&mut [&mut b], "交回、验收", done);
            assert!(file.exists() && b.agents[n].reply.contains("子任务做完了") && b.refused.is_none(), "{how}：{:?}", b.agents[n].reply);
            std::fs::remove_file(&file).unwrap();
        }
        same_after_reopen(&mut b);
    }

    /// 又往下派的那个在等你：写在上面那行；子会话派出去的在等你，主会话知道是哪段
    #[test]
    #[ignore = "要 edith 的程序"]
    fn who_waits_below_is_told_on_the_row_above() {
        let w = World::new("waits-below");
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        b.choose(Pref::Mode, "plan");
        let below = json!([{ "name": "delegate_task", "arguments": { "tasks": [{ "task": "子任务：写一个文件", "name": "下面的" }] } }]);
        b.send(format!("按活派活 {}", json!([{ "task": format!("带头：一起做 {below}"), "name": "上面的" }])), false);
        until(&mut [&mut b], "问", |b| b[0].asking().is_some() && idle(b[0]) && !b[0].generating() && b[0].agents.len() == 2);
        let above = b.agents.iter().find(|a| !a.nested()).unwrap().id.clone();
        assert!(b.asking().unwrap().agent.as_ref() != Some(&above) && b.hands() == 1);
        assert_eq!((b.asks(), b.your_turn().map(|t| t.0)), (vec![(format!("agent:{above}"), "待确认")], Some("等你确认")));
        b.answer("allow");
        until(&mut [&mut b], "交回", |b| idle(b[0]) && !b[0].moving() && shows(b[0]).last().is_some_and(|t| t.contains("验收通过")));
        assert!(b.asks().is_empty() && b.your_turn().is_none());

        let top = b.current().unwrap().to_string();
        b.new_under(&top);
        b.choose(Pref::Mode, "plan");
        b.send(r#"按活派活 [{"task":"子任务：写一个文件","name":"写的"}]"#.into(), false);
        until(&mut [&mut b], "子会话里的在问", |b| b[0].asking().is_some() && idle(b[0]) && !b[0].generating() && b[0].summaries.iter().any(|s| s.team && !s.working));
        let kid = b.current().unwrap().to_string();
        b.open(&top);
        until(&mut [&mut b], "回到主会话", |b| idle(b[0]) && b[0].conv.as_ref().is_some_and(|c| c.loaded));
        assert_eq!(b.kids_at_work().map(|s| s.id.clone()).collect::<Vec<_>>(), [kid]);
        assert!(b.approvals.len() == 1 && !b.moving());
        assert!(b.your_turn().is_none() && b.asks().is_empty(), "不是这段的");
    }

    /// 派出去的停掉了，不会再有一轮：左边那个点也灭。别的窗口也是——这边一停它就重取列表，正好撞在收尾那一下
    #[test]
    #[ignore = "要 edith 的程序"]
    fn the_dot_goes_out_once_all_are_stopped() {
        let w = World::new("stopped-all");
        let (mut a, mut b) = (w.client(), w.client());
        until(&mut [&mut a, &mut b], "模型", |c| c.iter().all(|b| !b.models.is_empty() && idle(b)));
        for _ in 0..10 {
            a.send(r#"按活派活 [{"task":"子任务：慢慢做完","name":"甲"},{"task":"子任务：慢慢做完","name":"乙"},{"task":"子任务：慢慢做完","name":"丙"}]"#.into(), false);
            until(&mut [&mut a, &mut b], "派出去了", |c| idle(c[0]) && c[0].hands() == 3 && c.iter().all(|b| b.summaries.iter().any(|s| s.team && !s.working)));
            a.stop();
            until(&mut [&mut a, &mut b], "灭了", |c| idle(c[0]) && !c[0].moving() && c.iter().all(|b| b.summaries.iter().all(|s| !s.team && !s.working)));
        }
    }

    /// 做到一半大脑没了：没开「自动继续」的停在那儿、弹「停在半路」；开着的再起来自己接着做完，那句写明是自己接上的，做完了不弹
    #[test]
    #[ignore = "要 edith 的程序"]
    fn a_broken_turn_goes_on_by_itself() {
        let w = World::new("goes-on");
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        let again = |b: &mut Brain| {
            w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-9", pid]).status()));
            until(&mut [&mut *b], "断开", |b| !b[0].has_conn());
            b.attach(w.conn());
        };
        let broke = |b: &Brain| b.failed().is_some() && b.broke_off();
        b.send("慢 甲".into(), false);
        let half = |b: &[&mut Brain], n: usize| b[0].generating() && b[0].pending.is_empty() && shows(b[0]).len() == n && shows(b[0]).last().is_some_and(|t| t.contains("3 "));
        until(&mut [&mut b], "说着", |b| half(b, 2));
        again(&mut b);
        until(&mut [&mut b], "停在半路", |b| idle(b[0]) && !b[0].generating() && broke(b[0]));
        assert_eq!(b.messages().0.iter().filter(|m| m.user).count(), 1);

        b.set_auto(true);
        until(&mut [&mut b], "开了", |b| idle(b[0]) && b[0].auto == Some(true));
        b.send("慢 乙".into(), false);
        until(&mut [&mut b], "说着", |b| half(b, 4));
        again(&mut b);
        let own = |b: &Brain| b.messages().0.iter().filter(|m| m.user && m.from.as_deref() == Some(WENT_ON)).map(|m| m.text().to_string()).collect::<Vec<_>>();
        until(&mut [&mut b], "自己接着做", |b| own(b[0]) == ["接着做完上一轮"]);
        until(&mut [&mut b], "做完", |b| idle(b[0]) && !b[0].generating() && b[0].failed().is_none());
        assert!(!b.broke_off() && own(&b) == ["接着做完上一轮"] && b.messages().0.len() == 6, "{:?}", shows(&b));
        same_after_reopen(&mut b);
    }

    /// 已经断着、还没连上过的时候按发送：排着，连上了按先后各说一遍
    #[test]
    #[ignore = "要 edith 的程序"]
    fn lines_typed_while_away_go_out_later() {
        let w = World::new("away");
        let mut b = Brain::new();
        assert!(b.send("只聊天 甲".into(), false) && b.send("只聊天 乙".into(), true) && !b.send(" ".into(), false));
        assert!(b.holding() && b.stuck().is_ok_and(|t| t == ["只聊天 甲", "只聊天 乙"]));
        let users = |b: &Brain| b.messages().0.iter().filter(|m| m.user).map(|m| m.text().to_string()).collect::<Vec<_>>();
        let quiet = |b: &[&mut Brain]| idle(b[0]) && b[0].after.is_empty() && !b[0].generating();
        b.attach(w.conn());
        until(&mut [&mut b], "都说了", |b| quiet(b) && users(b[0]).len() == 2);
        cut_off(&w, &mut b);
        let status = b.status.clone();
        let at = b.messages().0.iter().rfind(|m| m.user).unwrap().index.unwrap();
        assert!(b.resend(at, "只聊天 丙".into()) && b.send("只聊天 丁".into(), true) && b.holding() && b.status == status);
        b.attach(w.conn());
        until(&mut [&mut b], "都说了", |b| quiet(b) && users(b[0]).last().is_some_and(|t| t.contains('丁')));
        assert_eq!((users(&b), b.holding()), (["甲", "丙", "丁"].map(|t| format!("只聊天 {t}")).to_vec(), false));
        same_after_reopen(&mut b);
    }

    #[test]
    #[ignore]
    fn approves_with_two_windows() {
        let w = World::new("approve");
        let (mut a, mut b) = (w.client(), w.client());
        assert_eq!(w.pids().len(), 1);
        let file = |n: &str| w.root.join("work").join(n);
        let ask = |n: &str| format!(r#"调用工具 write_file 参数 {{"path":"{n}","content":"x"}}"#);
        // 自动模式写文件不问：换成要问的
        a.choose(Pref::Mode, "plan");
        // 两个窗口都问；这边答了，那边收掉
        a.send(ask("1.txt"), false);
        until(&mut [&mut a, &mut b], "两边都问", |c| c[0].asking().is_some() && c[1].approvals.len() == 1);
        assert!(a.asking().unwrap().summary.contains("1.txt"), "{}", a.asking().unwrap().summary);
        a.answer("allow");
        until(&mut [&mut a, &mut b], "做完", |c| idle(c[0]) && c[1].approvals.is_empty());
        assert!(file("1.txt").exists());
        // 那边打开着同一段：看得到，也能拒绝
        let id = a.current().unwrap().to_string();
        b.open(&id);
        a.send(ask("2.txt"), false);
        until(&mut [&mut b, &mut a], "那边问", |c| c[0].asking().is_some());
        b.answer("deny");
        until(&mut [&mut a, &mut b], "做完", |c| idle(c[0]) && idle(c[1]) && c[0].approvals.is_empty());
        assert!(!file("2.txt").exists());
        assert!(shows(&a).iter().any(|m| m.contains("没批准")), "{:?}", shows(&a));
        assert_eq!(stored(&a), stored(&b));
        // 等着批准时停下：两边都收掉
        a.send(ask("3.txt"), false);
        until(&mut [&mut a, &mut b], "问", |c| c[0].asking().is_some() && c[1].asking().is_some());
        a.stop();
        until(&mut [&mut a, &mut b], "停下", |c| idle(c[0]) && c[0].approvals.is_empty() && c[1].approvals.is_empty());
        assert!(!file("3.txt").exists());
        assert!(shows(&a).last().unwrap().contains("已停止"), "{:?}", shows(&a));
        // 没点、另外说了话：这张收掉、没做，马上看那句；要做新的再问
        a.send(ask("4.txt"), false);
        until(&mut [&mut a, &mut b], "问", |c| c[0].asking().is_some() && c[1].asking().is_some());
        a.send(ask("5.txt"), false);
        until(&mut [&mut a, &mut b], "改问第二件", |c| c.iter().all(|c| c.approvals.len() == 1 && c.asking().unwrap().summary.contains("5.txt")));
        a.answer("allow");
        until(&mut [&mut a, &mut b], "做完", |c| idle(c[0]) && idle(c[1]));
        assert!(!file("4.txt").exists() && file("5.txt").exists());
        assert!(shows(&a).iter().any(|m| m.contains("4.txt") && m.contains("没批准")), "{:?}", shows(&a));
        same_after_reopen(&mut a);
    }

    #[test]
    fn a_cut_turn_keeps_what_failed() {
        let call = json!({ "role": "assistant", "content": "", "tool_calls": [{ "id": "a", "function": { "name": "edit_file", "arguments": "{}" } }],
            "x_edith_steps": [{ "type": "tool", "call": "a", "ok": false }, { "type": "end", "stopped": false, "error": "EDITH 中途退出了，这一轮没做完" }] });
        let mut msgs = history(&[json!({ "role": "user", "content": "改", "x_edith_at": 1 }), call, json!({ "role": "tool", "tool_call_id": "a", "content": "未能打开文件" })], 0);
        assert_eq!(tool_mut(msgs.last_mut().unwrap(), "a").unwrap().status, "失败");
        assert_eq!(result_status("错误：EDITH 中途退出了，不知道做没做完。接着做之前先看看现在是什么样"), Some("没做完"));
    }

    /// 出错那行：问的是谁、服务回的整段点开看；一句说完了的不给点
    #[test]
    fn a_failure_opens_to_what_came_back() {
        let ask = json!({ "role": "user", "content": "画图", "x_edith_at": 1 });
        let failed = |error: &str, fault: Value| {
            let mut end = json!({ "type": "end", "at": 2, "stopped": false, "error": error });
            if !fault.is_null() {
                end["fault"] = fault;
            }
            let mut ask = ask.clone();
            ask["x_edith_steps"] = json!([end]);
            history(&[ask], 0).pop().unwrap()
        };
        let see = |m: &Msg, open: bool| {
            let open = open.then(|| format!("{}#{}", m.id, m.blocks.len() - 1)).into_iter().collect();
            let all = view(m, &[], false, &How { open: &open, full: true, asks: Vec::new() }).lines;
            let key = all.iter().find_map(|l| if let Line::Row(r) = l { Some(r.key.clone()) } else { None }).unwrap();
            let told: Vec<_> = all.into_iter().filter_map(|l| if let Line::Detail { text, .. } = l { Some(text) } else { None }).collect();
            (key.is_empty(), told.join("\n"))
        };
        let m = failed(&format!("服务没接受这次请求（HTTP 400：{}）", "bad size ".repeat(6)), json!({ "model": "glm", "url": "https://a.example/v1", "status": 400, "body": "{\n  \"error\": \"bad size\"\n}" }));
        assert_eq!(see(&m, true), (false, "模型：glm\n地址：https://a.example/v1\n服务回的（HTTP 400）：\n{\n  \"error\": \"bad size\"\n}".into()));
        // 没有更多的（以前存的、旧的大脑）；话长、一行放不下的点开看全
        assert_eq!(see(&failed("服务没接受这次请求", Value::Null), true), (true, String::new()));
        let long = "很长的一句".repeat(12);
        assert_eq!(see(&failed(&long, Value::Null), true), (false, long));
    }

    #[test]
    fn a_queued_line_is_listed_once() {
        let queued = |b: &mut Brain| {
            let say = Say { text: "后面的".into(), files: Vec::new(), later: true, at: Instant::now() };
            b.on_reply(Req::Sense(Word { id: "s".into(), say, at: None, once: String::new(), again: false }), Ok(json!({ "session": "s", "disposition": "queued" })));
        };
        let listed = |b: &mut Brain, rows: Value| b.on_reply(Req::List, Ok(json!({ "sessions": rows, "gone": [] })));
        let row = json!([{ "id": "s", "title": "排队", "queue": [{ "turn": "1", "text": "后面的" }] }]);
        let items = |b: &Brain| b.summaries[0].waiting.iter().map(|w| w.item.clone()).collect::<Vec<_>>();
        // 列表比回话先到，之后又没变
        let mut b = Brain::new();
        listed(&mut b, row.clone());
        queued(&mut b);
        assert_eq!(items(&b), ["1"]);
        listed(&mut b, json!([]));
        assert_eq!(items(&b), ["1"]);
        // 回话先到：先立着，列表到了换成有编号的；还没来得及列就轮到了的也收掉
        let mut b = Brain::new();
        listed(&mut b, json!([{ "id": "s", "title": "排队" }]));
        queued(&mut b);
        assert_eq!(items(&b), [""]);
        listed(&mut b, row);
        assert_eq!(items(&b), ["1"]);
        listed(&mut b, json!([{ "id": "s", "title": "排队" }]));
        queued(&mut b);
        listed(&mut b, json!([]));
        assert!(items(&b).is_empty());
    }

    /// 要来的存档和「做完」谁先到都一样：不少一句，也不多一句
    #[test]
    fn the_archive_and_the_end_may_cross() {
        // 照存档里真写的样子：第几轮是个数，和事件里那一轮的编号不是一回事
        let say = |turn: i64, text: &str| [json!({ "role": "user", "content": text, "x_edith_turn": turn, "x_edith_at": turn * 10 }), json!({ "role": "assistant", "content": "好" })];
        let event = |kind: &str, data: Value| json!({ "session": "s", "turn": "4c8e6b86d2f4", "type": kind, "at": 19, "data": data });
        let users = |b: &Brain| b.messages().0.iter().filter(|m| m.user).map(|m| m.text().to_string()).collect::<Vec<_>>();
        let begin = || {
            let mut b = Brain::new();
            b.conv = Some(Conv::new("s".into(), false));
            b.on_reply(Req::Get { id: "s".into(), t: Instant::now() }, Ok(json!({ "history": say(1, "甲"), "from": 0 })));
            b.on_event(&event("turn.started", json!({ "text": "乙", "origin": { "kind": "user" } })));
            b.on_event(&event("text", json!({ "text": "好" })));
            assert_eq!(users(&b), ["甲", "乙"]);
            b
        };
        let done = event("done", json!({ "answer": "好", "start": 2 }));
        // 做完以前要的，做完以后才到
        let mut b = begin();
        let t = Instant::now();
        b.on_event(&done);
        b.on_reply(Req::Get { id: "s".into(), t }, Ok(json!({ "history": say(1, "甲"), "from": 0 })));
        assert_eq!(users(&b), ["甲", "乙"]);
        // 正要存、还没存上
        let mut b = begin();
        b.on_reply(Req::Get { id: "s".into(), t: Instant::now() }, Ok(json!({ "history": say(1, "甲"), "from": 0, "working": "4c8e6b86d2f4" })));
        assert_eq!(users(&b), ["甲", "乙"]);
        b.on_event(&done);
        assert_eq!((users(&b).len(), b.messages().0.len()), (2, 4));
        // 已经存好了，「做完」还没到
        let mut b = begin();
        b.on_reply(Req::Get { id: "s".into(), t: Instant::now() }, Ok(json!({ "history": ([say(1, "甲"), say(2, "乙")].concat()), "from": 0, "working": "4c8e6b86d2f4" })));
        assert_eq!((users(&b).len(), b.messages().0.len()), (2, 4));
        b.on_event(&done);
        assert_eq!((users(&b).len(), b.messages().0.len()), (2, 4));
        // 半路打开的，没看到这一轮的开头：前面说过的话不能当成是它的
        let mut b = Brain::new();
        b.conv = Some(Conv::new("s".into(), false));
        for _ in 0..2 {
            b.on_reply(Req::Get { id: "s".into(), t: Instant::now() }, Ok(json!({ "history": say(1, "甲"), "from": 0, "working": "4c8e6b86d2f4" })));
            assert!(b.live.contains_key("s") && b.conv.as_ref().unwrap().refetch, "做完了还要再取一次");
        }
    }

    /// 别的目录里停在那儿的：等你的、等额度的（那边的大脑没开着，只有列表里写着）
    #[test]
    fn what_waits_in_another_directory_is_listed() {
        let mut b = Brain::new();
        let one = |id: &str, key: &str, value: &str| json!({ "id": id, "title": id, "cwd": "/w", key: value });
        let all = [one("a", "asks", "approval"), one("b", "rests", "2026-12-28T06:33:00+00:00"), one("c", "x", "")];
        b.on_reply(Req::Others, Ok(json!([{ "dir": "/w", "sessions": all }])));
        let told: Vec<_> = (0..3).map(|i| b.listed(i).map(|s| (s.asks, s.rests)).unwrap()).collect();
        assert_eq!(told, [(Some(false), false), (None, true), (None, false)]);
    }

    /// 有的服务每回都从头编号：几个子智能体、前后几轮的调用会同号，不能认成一件
    #[test]
    fn calls_with_the_same_number_are_told_apart() {
        let mut b = Brain::new();
        let ask = |b: &mut Brain, request: i64, agent: &str, command: &str| {
            let p = json!({ "session": "s", "call": "call_0", "agent": agent, "tool": "run_shell", "summary": format!("跑命令：{command}"), "arguments": { "command": command } });
            b.on_request(json!(request), "approve", &p);
        };
        ask(&mut b, 1, "a", "ls");
        ask(&mut b, 2, "b", "rm -rf x");
        let cards = |b: &Brain| b.approvals.iter().map(|a| (a.card, asked_lines(a, "")[0].0.clone())).collect::<Vec<_>>();
        let first = cards(&b);
        assert!(first.len() == 2 && first[0].0 != first[1].0 && first[1].1 == "rm -rf x", "{first:?}");
        // 断开又问起的还是那张
        b.unhook();
        ask(&mut b, 3, "a", "ls");
        ask(&mut b, 4, "b", "rm -rf x");
        assert_eq!(cards(&b), first);
        // 前面一轮做完了的同号的，不是在等的那步
        let how = How { open: &HashSet::new(), full: false, asks: vec![("call_0".into(), "待确认")] };
        let step = |status: &'static str| Tool { id: "call_0".into(), name: "run_shell".into(), status, ..Tool::default() };
        for (status, waits) in [("完成", false), ("失败", false), ("没批准", false), ("在跑", true), ("没做完", true)] {
            let t = step(status);
            assert_eq!((going(&t, &how), matches!(row(&t, &how).state, State::Asks(_))), (waits, waits), "{status}");
        }
    }

    /// 同号的几步：点开哪步就是哪步，往前翻、接着干、重新取都不串；增删几行、没成的记在各自头上
    #[test]
    fn steps_with_the_same_number_keep_their_own() {
        let call = |command: &str| json!({ "role": "assistant", "content": "", "tool_calls": [{ "id": "call_0", "function": { "name": "run_shell", "arguments": json!({ "command": command }).to_string() } }] });
        let back = json!({ "role": "tool", "tool_call_id": "call_0", "content": "好" });
        let step = |ok: bool, added: u64| json!({ "type": "tool", "call": "call_0", "at": 5, "ms": 1, "ok": ok, "lines": { "added": added, "removed": 0 } });
        let turn = |at: i64, words: [&str; 2]| {
            let end = json!({ "role": "assistant", "content": "好了", "x_edith_steps": [step(false, 3), step(true, 0)] });
            vec![json!({ "role": "user", "content": "做", "x_edith_at": at }), call(words[0]), back.clone(), call(words[1]), back.clone(), end]
        };
        let mut b = Brain::new();
        let mut conv = Conv::new("s".into(), false);
        conv.history = history(&turn(1000, ["丙", "丁"]), 6);
        conv.loaded = true;
        b.conv = Some(conv);
        let steps = |b: &Brain| -> Vec<(String, String)> {
            let all = b.messages().0.into_iter().flat_map(|m| &m.blocks);
            all.filter_map(|x| if let Block::Tool(t) = x { Some((t.brief.clone(), t.key())) } else { None }).collect()
        };
        let named = |all: &[(&str, &str)]| all.iter().map(|(a, k)| (a.to_string(), k.to_string())).collect::<Vec<_>>();
        b.tell_apart();
        assert_eq!(steps(&b), named(&[("丙", "call_0"), ("丁", "call_0~2")]));
        // 接着干的一轮
        let mut live = Live::new("t");
        live.step("tool", &json!({ "id": "call_0", "name": "run_shell", "arguments": { "command": "戊" } }), 2000);
        b.live.insert("s".into(), live);
        b.tell_apart();
        // 往前翻出来的
        let mut older = history(&turn(500, ["甲", "乙"]), 0);
        let conv = b.conv.as_mut().unwrap();
        older.append(&mut conv.history);
        conv.history = older;
        b.tell_apart();
        assert_eq!(steps(&b), named(&[("甲", "call_0~4"), ("乙", "call_0~5"), ("丙", "call_0"), ("丁", "call_0~2"), ("戊", "call_0~3")]));
        // 点开一步，只开它；没成的、改了几行的是前一步
        let open = HashSet::from(["call_0".to_string(), "call_0…".to_string()]);
        let how = How { open: &open, full: true, asks: Vec::new() };
        let rows: Vec<_> = view(b.messages().0[3], &[], false, &how).lines.into_iter().filter_map(|l| if let Line::Row(r) = l { Some((r.open, r.lines, r.state)) } else { None }).collect();
        assert_eq!(rows[1..], [(true, Some((3, 0)), State::Fail), (false, None, State::Quiet)], "{rows:?}");
        // 收成一行的也只开点的那行
        let brief = How { open: &open, full: false, asks: Vec::new() };
        let folded: Vec<bool> = [1, 3].iter().map(|i| b.messages().0[*i]).map(|m| brief.open.contains(&run_key(m, &runs(m, &[], false, &brief)[0]))).collect();
        assert_eq!(folded, [false, true]);
        // 时间线上各写各的
        let s = b.session();
        let main: Vec<_> = s.agents[0].steps.iter().map(|s| s.label.clone()).collect();
        assert_eq!(main, ["跑命令 甲", "跑命令 乙", "跑命令 丙", "跑命令 丁", "跑命令 戊"]);
    }

    /// 大脑换掉重复的编号以前存的（12-24 以前）：两轮的步骤同一个编号，打开还是两步
    #[test]
    #[ignore]
    fn old_archives_repeat_the_numbers() {
        let w = World::new("twins");
        let mut b = w.client();
        for (n, word) in ["甲", "乙"].iter().enumerate() {
            b.send(format!("调用工具 run_shell 参数 {{\"command\":\"echo {word}\"}}"), false);
            until(&mut [&mut b], "跑完", |b| idle(b[0]) && shows(b[0]).iter().filter(|m| m.contains("结果：退出码 0")).count() > n);
        }
        let id = b.current().unwrap().to_string();
        drop(b);
        w.crash();
        fn files(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
            for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
                if p.is_dir() { files(&p, out) } else { out.push(p) }
            }
        }
        let mut all = Vec::new();
        files(&w.root.join("home"), &mut all);
        let mut changed = 0;
        for p in all {
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            if text.contains("\"call_t_2\"") {
                std::fs::write(&p, text.replace("\"call_t_2\"", "\"call_t\"")).unwrap();
                changed += 1;
            }
        }
        assert!(changed > 0, "大脑没换编号，或者存在别处");
        let mut b = w.client();
        b.open(&id);
        until(&mut [&mut b], "打开", |b| b[0].conv.as_ref().is_some_and(|c| c.loaded));
        let keys: Vec<String> = b.messages().0.iter().flat_map(|m| &m.blocks).filter_map(|x| if let Block::Tool(t) = x { Some(t.key()) } else { None }).collect();
        assert_eq!(keys, ["call_t", "call_t~2"]);
    }

    /// 同一秒里连着两轮都派了：那行跟着派它的那步，不看时间；一轮里分两次派的也是
    #[test]
    fn a_helper_sits_by_the_step_that_sent_it() {
        let send = |ids: &[&str]| {
            let calls: Vec<Value> = ids.iter().map(|_| json!({ "id": "call_0", "function": { "name": "delegate_task", "arguments": "{}" } })).collect();
            let back = ids.iter().map(|id| json!({ "role": "tool", "tool_call_id": "call_0", "content": format!("已在后台派出子 Agent「甲」（id：{id}），做完结果会自动送回来。") }));
            calls.into_iter().zip(back).flat_map(|(c, r)| [json!({ "role": "assistant", "content": "", "tool_calls": [c] }), r]).collect::<Vec<_>>()
        };
        let said = |at: i64| json!({ "role": "user", "content": "派", "x_edith_at": at });
        let all: Vec<Value> = [vec![said(5000)], send(&["aaaaaaaa", "bbbbbbbb"]), vec![said(5400)], send(&["cccccccc"])].concat();
        let mut b = Brain::new();
        let mut conv = Conv::new("s".into(), false);
        (conv.history, conv.loaded) = (history(&all, 0), true);
        b.conv = Some(conv);
        b.agents = ["aaaaaaaa1", "bbbbbbbb1", "cccccccc1", "dddddddd1"].iter().map(|id| Rec { id: id.to_string(), started: 5000, ..Rec::default() }).collect();
        let at: Vec<Vec<(usize, String)>> = b.rows().into_iter().map(|r| r.into_iter().map(|(k, t)| (k, t.id)).collect()).collect();
        let one = |k: usize, id: &str| (k, format!("agent:{id}1"));
        // 哪一步都没写着的照时间
        assert_eq!(at, [vec![], vec![one(0, "aaaaaaaa"), one(1, "bbbbbbbb")], vec![], vec![one(0, "cccccccc"), one(0, "dddddddd")]]);
    }

    #[test]
    fn the_row_follows_who_is_still_out() {
        let mut b = Brain::new();
        b.ready = true;
        b.summaries.push(summary(&json!({ "id": "s", "title": "派两个" })));
        assert!(!b.summaries[0].team);
        let mut agent = |id: &str, state: &str| {
            b.on_event(&json!({ "session": "s", "turn": "t", "type": "agent", "data": { "id": id, "name": "甲", "state": state } }));
            b.summaries[0].team
        };
        // 停下来了还要收尾，收完大脑会说一声；半路连上的不知道还有谁，不自己数
        assert_eq!([agent("a", "running"), agent("b", "waiting"), agent("a", "stopped"), agent("b", "stopped")], [true; 4]);
        assert!(!b.listing);
        b.on_event(&json!({ "session": "s", "turn": "", "type": "rest", "data": {} }));
        assert!(b.listing && b.live.is_empty(), "该重取一次");
        b.on_reply(Req::List, Ok(json!({ "sessions": [{ "id": "s", "title": "派两个" }], "gone": [] })));
        assert!(!b.summaries[0].team);
    }

    #[test]
    fn says_how_an_agent_came_back() {
        let said = |text: &str| match aside(text, "x") {
            Some(Block::Note(text)) => text,
            _ => String::new(),
        };
        assert_eq!(said("子 Agent「甲」交回结果（运行记录 id：1a2b）：\n没做成的都列在下面"), "子智能体「甲」交回了");
        assert_eq!(said("子 Agent「甲」没做成（运行记录 id：1a2b）：模型连不上\n可以用……"), "子智能体「甲」没做成");
        assert_eq!(said("子 Agent「甲」没做成（运行记录 id：1a2b）：被停掉了。停下前写到：\n先"), "子智能体「甲」停掉了");
        assert_eq!(said("[工作流（id：1a2b）的步骤全部结束了，等你验收]\n……"), "工作流做完，交回了");
        assert_eq!(said("[工作流（id：1a2b）半路被用户停下了，没做完的别自己接着做，等用户说]\n……"), "工作流停掉了");
        assert_eq!(
            said("[EDITH 中途退出过，派出去的没做完]\n- 「甲」做完了，结果：好\n- 「乙」没做完。任务：看\n- 「丙」没做完。任务：改\n它们都不在跑了"),
            "EDITH 中途退出了，派出去的没做完：乙、丙"
        );
    }

    /// 新对话的头一句：模型还没出字，自己说的也马上看得到
    #[test]
    fn own_words_show_at_once() {
        let mut b = Brain::new();
        b.conv = Some(Conv::new("s".into(), true));
        b.changed = Changed::No;
        b.on_event(&json!({ "session": "s", "turn": "t", "type": "turn.started", "at": 1000, "n": 1, "data": { "text": "在吗" } }));
        assert!(b.changed == Changed::Live && b.messages().0.len() == 1);
    }

    #[test]
    fn catches_up_in_order() {
        let mut b = Brain::new();
        let event = |n: u64, kind: &str, data: Value| json!({ "session": "s", "turn": "t", "type": kind, "at": 1000 + n, "n": n, "data": data });
        // 半路来的：先立起来，等前面的
        b.on_event(&event(5, "text", json!({ "text": "三" })));
        b.on_event(&event(6, "text", json!({ "text": "四" })));
        assert!(!b.live["s"].whole);
        let live = json!({ "turn": "t", "n": 5, "events": [
            { "type": "turn.started", "at": 1001, "data": { "text": "数数" } },
            { "type": "thinking", "at": 1002, "data": { "text": "想" } },
            { "type": "text", "at": 1003, "until": 1005, "data": { "text": "一二三" } },
        ] });
        // 别的轮的不算
        assert!(!b.catch_up("s", &json!({ "turn": "u", "n": 1, "events": [] })));
        assert!(b.catch_up("s", &live));
        // 编号小的已经在里面；补上以后不再补第二遍
        b.on_event(&event(4, "text", json!({ "text": "重" })));
        b.on_event(&event(7, "text", json!({ "text": "五" })));
        assert!(!b.catch_up("s", &live));
        let l = &b.live["s"];
        assert!(l.whole && l.msgs[0].user && l.msgs[0].id == "t-0" && l.msgs[1].id == "t-2", "{:?}", l.msgs.iter().map(|m| &m.id).collect::<Vec<_>>());
        assert!(matches!(&l.msgs[1].blocks[..], [Block::Think(a), Block::Text(b)] if a == "想" && b == "一二三四五"));
        let ms: Vec<_> = l.track.stored().iter().map(|s| (s["type"].as_str().unwrap().to_string(), s["at"].as_i64(), s["ms"].as_i64())).collect();
        assert_eq!(ms[1], ("text".into(), Some(1003), Some(4)), "{ms:?}");
    }

    #[test]
    #[ignore]
    fn joins_a_turn_already_running() {
        let w = World::new("join");
        let mut a = w.client();
        a.choose(Pref::Mode, "plan");
        a.send(r#"调用工具 write_file 参数 {"path":"j.txt","content":"x"}"#.into(), false);
        until(&mut [&mut a], "问", |c| c[0].asking().is_some());
        // 中途连上来：前面做了的都看得到，和一直看着的一样；做完了也一样
        let mut b = w.client();
        assert!(b.summaries[0].working);
        let id = b.summaries[0].id.clone();
        b.open(&id);
        until(&mut [&mut b], "在干的那句", |c| c[0].pending.is_empty() && shows(c[0]).len() == 2);
        assert!(shows(&b)[0].contains("j.txt") && !shows(&b)[1].contains("做完后补上"), "{:?}", shows(&b));
        assert_eq!(shows(&a), shows(&b));
        let ids = |c: &Brain| c.messages().0.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&a), ids(&b));
        assert_eq!(a.session().agents[0].steps.len(), b.session().agents[0].steps.len());
        a.answer("allow");
        until(&mut [&mut a, &mut b], "做完", |c| idle(c[0]) && idle(c[1]));
        assert_eq!(stored(&a), stored(&b));
    }

    /// 字正一块块来的时候反复半路打开：不重不漏
    #[test]
    #[ignore]
    fn joins_while_words_are_coming() {
        let mut w = World::new("words");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        w.port = listener.local_addr().unwrap().port().to_string();
        std::thread::spawn(move || {
            use std::io::Write;
            for mut to in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let _ = to.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                    for i in 0..600 {
                        let piece = json!({ "choices": [{ "index": 0, "delta": { "content": format!("{i} ") } }] });
                        if write!(to, "data: {piece}\n\n").is_err() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(3));
                    }
                    let _ = to.write_all(b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
                });
            }
        });
        let mut a = w.client();
        a.send("数数".into(), false);
        until(&mut [&mut a], "开始数", |c| shows(c[0]).last().is_some_and(|m| m.contains("5 ")));
        let id = a.current().unwrap().to_string();
        let mut opened = 0;
        while !idle(&a) {
            let mut b = w.client();
            b.open(&id);
            for _ in 0..20 {
                a.poll();
                b.poll();
                let Some(live) = b.live.get(&id).filter(|l| l.whole && l.msgs.len() > 1) else {
                    std::thread::sleep(Duration::from_millis(3));
                    continue;
                };
                let Some(Block::Text(text)) = live.msgs[1].blocks.last() else { panic!("没有字") };
                let read: Vec<usize> = text.split_whitespace().map(|n| n.parse().unwrap()).collect();
                assert!(read.iter().enumerate().all(|(i, n)| i == *n), "{text}");
                opened += 1;
                std::thread::sleep(Duration::from_millis(3));
            }
        }
        assert!(opened > 20, "只看了 {opened} 次");
    }

    #[test]
    #[ignore]
    fn interjects_and_shows_agents() {
        let w = World::new("agents");
        let mut a = w.client();
        a.choose(Pref::Mode, "plan");
        a.send(r#"调用工具 write_file 参数 {"path":"i.txt","content":"x"}"#.into(), false);
        until(&mut [&mut a], "问", |c| c[0].asking().is_some());
        a.send("顺便只聊天".into(), false);
        until(&mut [&mut a], "补充", |c| c[0].waiting().iter().any(|w| w.adding && w.text == "顺便只聊天"));
        a.answer("allow");
        until(&mut [&mut a], "做完", |c| idle(c[0]) && shows(c[0]).iter().any(|m| m == "> 工作中补充\n顺便只聊天"));
        assert!(a.waiting().is_empty());
        same_after_reopen(&mut a);
        a.new_conversation();
        a.send("派活测试".into(), false);
        until(&mut [&mut a], "交回", |c| idle(c[0]) && shows(c[0]).iter().any(|m| m.contains("验收通过")));
        assert!(shows(&a).iter().any(|m| m.contains("子智能体「小助手」  1 步") || m.contains("子智能体「小助手」  0 步")), "{:?}", shows(&a));
        // 时间线：边干边攒的、大脑重启后从存档读的，是同一张图
        let picture = |b: &Brain| {
            let s = b.session();
            let agents: Vec<_> = s.agents.iter().map(|a| (a.name.clone(), a.parent, a.live, a.steps.iter().map(|p| (p.label.clone(), p.fail)).collect::<Vec<_>>())).collect();
            (agents, s.turns.iter().map(|t| t.1.clone()).collect::<Vec<_>>())
        };
        let live = picture(&a);
        assert_eq!((live.0.len(), live.0[1].0.as_str(), live.0[1].1, live.0[1].2), (2, "小助手", Some(0), false), "{live:?}");
        assert!(live.0[0].3.iter().any(|s| s.0.starts_with("派子智能体")) && !live.0[1].3.is_empty(), "{live:?}");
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
        // 对话里子智能体那行也还在；派它的那步并在里面，不另写
        let row = |b: &Brain| shows(b).iter().flat_map(|m| m.lines()).find(|l| l.starts_with("子智能体「小助手」")).unwrap_or("").to_string();
        assert!(row(&b).ends_with(" · 完成") && !shows(&b).iter().any(|m| m.contains("派子智能体")), "{:?}", shows(&b));
        assert_eq!(row(&a), row(&b));
        assert_eq!(live.1[0], again.1[0]);
    }

    fn requests(w: &World) -> Vec<Value> {
        std::fs::read_to_string(w.root.join("requests.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    /// 「/」列得出来、展开了交给模型、对话里还是打的那句；「@」按名字找
    #[test]
    #[ignore]
    fn uses_commands_and_finds_files() {
        let w = World::new("slash");
        std::fs::create_dir_all(w.root.join("home/commands")).unwrap();
        std::fs::write(w.root.join("home/commands/发版.md"), "---\ndescription: 打标签\nargument-hint: 版本号\n---\n只聊天：给 $1 打标签").unwrap();
        std::fs::write(w.root.join("work/说明.md"), "").unwrap();
        std::fs::create_dir_all(w.root.join("work/src/deep")).unwrap();
        std::fs::write(w.root.join("work/src/deep/look.rs"), "").unwrap();
        std::fs::write(w.root.join("work/src/outlook.rs"), "").unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "报命令", |d| d[0].completes);
        let c = b.commands.iter().find(|c| c.name == "发版").expect("有这条命令");
        assert_eq!((c.about.as_str(), c.hint.as_str()), ("打标签", "版本号"));
        b.find_files("说");
        until(&mut [&mut b], "找文件", |d| d[0].named == ["说明.md"]);
        assert!(b.commands.iter().any(|c| c.name == "loop"));
        // 只写了名字的文件，照名字找到在哪；没有的说没有
        for (name, found) in [("look.rs", Some("src/deep/look.rs")), ("deep/look.rs", Some("src/deep/look.rs")), ("ook.rs", None)] {
            b.seek_file(name);
            until(&mut [&mut b], "照名字找", |d| d[0].sought.is_some());
            assert_eq!(b.sought.take(), Some((name.into(), found.map(str::to_string))));
        }
        say(&mut b, "/发版 1.2");
        // 置顶：别的客户端也看得到，再点就取消
        let mine = b.current().unwrap().to_string();
        for on in [true, false] {
            b.manage(&mine, "sessions.pin", json!({ "id": mine, "pinned": on }));
            until(&mut [&mut b], "置顶", |d| d[0].summaries.iter().any(|s| s.id == mine && s.pinned == on));
        }
        assert_eq!(said(&b), ["/发版 1.2"]);
        let sent = requests(&w).iter().any(|r| r.to_string().contains("给 1.2 打标签"));
        assert!(sent, "没展开");
        // 重新打开读存档：还是打的那句
        let id = b.current().unwrap().to_string();
        let mut again = w.client();
        again.open(&id);
        until(&mut [&mut again], "打开", |d| d[0].conv.as_ref().is_some_and(|c| c.loaded));
        assert_eq!(said(&again), ["/发版 1.2"]);
    }

    fn said(b: &Brain) -> Vec<String> {
        b.messages().0.iter().filter(|m| m.user).map(|m| m.text().to_string()).collect()
    }

    /// 从一条回答另开一段：只带到那里，原来那段不动，选过的带过去
    #[test]
    #[ignore]
    fn parts_from_an_answer() {
        let w = World::new("part");
        let mut b = w.client();
        for text in ["只聊天 一", "只聊天 二", "只聊天 三"] {
            say(&mut b, text);
        }
        b.choose(Pref::Thinking, "low");
        until(&mut [&mut b], "记下选的", |b| idle(b[0]));
        let (old, all) = (b.current().unwrap().to_string(), said(&b));
        // 用户的话不行，回答都行，最后那条是整段
        assert!(b.cut(0).is_none() && b.cut(1).is_some_and(|k| k.is_some()) && b.cut(5) == Some(None));
        for (mi, want) in [(3, 2), (5, 3)] {
            b.open(&old);
            until(&mut [&mut b], "原来那段", |b| idle(b[0]) && said(b[0]).len() == 3);
            b.part(mi);
            until(&mut [&mut b], "另开", |b| b[0].parted.is_some());
            let new = b.parted.take().unwrap().0;
            assert_ne!(new, old);
            b.open(&new);
            until(&mut [&mut b], "打开新的", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().loaded && b[0].conv.as_ref().unwrap().known);
            assert_eq!((said(&b), stored(&b).len()), (all[..want].to_vec(), want * 2));
            assert_eq!((b.title().as_str(), b.conv.as_ref().unwrap().prefs.thinking.as_str()), ("只聊天 一（另开）", "low"));
            assert!(b.conv.as_ref().unwrap().forks.is_empty());
        }
        // 说过能接着做什么的：告诉外面是哪句，那张卡片不跟着过去；从它前面分的没有
        b.open(&old);
        until(&mut [&mut b], "原来那段", |b| idle(b[0]) && said(b[0]).len() == 3);
        let last = b.conv.as_mut().unwrap().history.last_mut().unwrap();
        last.blocks.push(tool(String::new(), crate::next::TOOL.into(), &json!({ "text": "压图" }), "完成"));
        let mut whole = String::new();
        for (mi, want) in [(3, None), (5, Some("压图"))] {
            b.part(mi);
            until(&mut [&mut b], "另开", |b| b[0].parted.is_some());
            let (new, offer) = b.parted.take().unwrap();
            assert_eq!(offer.as_deref(), want);
            whole = new;
        }
        b.open(&whole);
        until(&mut [&mut b], "打开新的", |b| idle(b[0]) && b[0].conv.as_ref().is_some_and(|c| c.loaded && c.known));
        b.set_own("先说结论");
        until(&mut [&mut b], "写系统提示", |b| idle(b[0]));
        say(&mut b, "只聊天 四");
        assert_eq!(said(&b).len(), 4);
        // 系统提示带上了；第三句也在，前面是抄来的
        let sent = requests(&w).last().unwrap()["messages"].to_string();
        assert!(sent.contains("先说结论") && sent.contains("只聊天 三"), "{sent}");
        b.open(&old);
        until(&mut [&mut b], "回原来那段", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().loaded);
        assert_eq!(said(&b), all);
    }

    /// 改了重发、原样重发、切回去；Friday 那边看到的是同一份
    #[test]
    #[ignore]
    fn edits_retries_and_switches_branches() {
        let w = World::new("edit");
        let mut b = w.client();
        say(&mut b, "只聊天");
        say(&mut b, "第二句");
        let index = |b: &Brain, n: usize| b.messages().0.iter().filter(|m| m.user).nth(n).and_then(|m| m.index);
        // 刚说完的就能改，位置和重新打开读到的一样
        let (live, second) = ((index(&b, 0), index(&b, 1)), index(&b, 1).expect("做完了该知道是第几条"));
        same_after_reopen(&mut b);
        assert_eq!(live, (index(&b, 0), index(&b, 1)));
        assert!(b.editable(b.messages().0.iter().rfind(|m| m.user).unwrap()));

        let settled = |b: &Brain, last: &str, forks: usize| idle(b) && said(b).last().is_some_and(|t| t == last) && b.conv.as_ref().unwrap().forks.first().is_some_and(|f| f.count() == forks);
        assert!(b.resend(second, "第二句改过".into()));
        until(&mut [&mut b], "改好的发出去", |b| settled(b[0], "第二句改过", 2) && shows(b[0]).len() == 4);
        assert_eq!(said(&b), ["只聊天", "第二句改过"]);
        assert!(b.dangling().is_none());
        // 模型那边看不到原来的那句
        assert!(!requests(&w).last().unwrap()["messages"].to_string().contains("第二句\""));
        b.retry(second);
        until(&mut [&mut b], "重发", |b| settled(b[0], "第二句改过", 3) || (idle(b[0]) && b[0].conv.as_ref().unwrap().forks.first().is_some_and(|f| f.index == 2)));
        // 往前切两次，回到最早那句
        for (step, last) in [(-1, "第二句改过"), (-1, "第二句"), (1, "第二句改过")] {
            let at = b.conv.as_ref().unwrap().forks[0].index;
            b.switch(second, step);
            until(&mut [&mut b], "切过去", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().forks[0].index == at.wrapping_add_signed(step));
            assert_eq!(said(&b).last().unwrap(), last);
        }
        // 到头了不动
        b.switch(second, 5);
        assert!(b.pending.is_empty());

        // Friday 网关：同一段会话，三支都在它的树里；在它那边切，这边重新打开也跟着
        let mut f = Friday::new(&w);
        let id = b.current().unwrap().to_uppercase();
        let tree = f.ask("conversation.subscribe", json!({ "id": id }))["conversation"].to_string();
        assert!(tree.contains("第二句改过") && tree.matches("第二句").count() >= 3, "{tree}");
    }

    /// 选的模式、模型、思考、工作方式随话带过去，重新打开还在，Friday 那边也看得到
    #[test]
    #[ignore]
    fn remembers_what_was_chosen() {
        let w = World::new("choose");
        let engine = json!({ "id": "E2", "title": "另一个", "baseURL": format!("http://127.0.0.1:{}/v1", w.port), "model": "other", "thinking": "effort", "apiKeySecret": "none" });
        std::fs::write(w.root.join("home/config.json"), json!({ "engines": [engine] }).to_string()).unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| b[0].modern());
        assert_eq!(b.models.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["fake", "另一个"]);
        assert_eq!(b.model().unwrap().id, "edith");
        b.choose(Pref::Engine, "E2");
        b.choose(Pref::Thinking, "high");
        b.choose(Pref::Team, "workflow");
        b.choose(Pref::Mode, "full");
        until(&mut [&mut b], "记下", |b| idle(b[0]));
        say(&mut b, "只聊天");
        let sent = requests(&w).pop().unwrap();
        assert_eq!((sent["model"].as_str(), sent["reasoning_effort"].as_str()), (Some("other"), Some("high")), "{sent}");
        assert!(sent["messages"][0]["content"].as_str().unwrap().contains("工作方式：工作流"));
        let want = Prefs { mode: "full".into(), thinking: "high".into(), engine: "E2".into(), team: "workflow".into(), dirs: Some(Vec::new()), allowed: Vec::new() };
        // 在干的时候换：说得出还用着的是哪个，换回来、做完了就不说
        b.send(r#"调用工具 run_shell 参数 {"command":"sleep 2"}"#.into(), false);
        until(&mut [&mut b], "在干", |b| b[0].generating());
        assert!(b.next_turn().is_empty(), "{:?}", b.next_turn());
        b.choose(Pref::Mode, "auto");
        b.choose(Pref::Engine, "edith");
        b.choose(Pref::Team, "default");
        assert_eq!(b.next_turn(), [("模型", "另一个".to_string()), ("模式", "工作流".to_string())]);
        b.choose(Pref::Engine, "E2");
        b.choose(Pref::Team, "workflow");
        assert!(b.next_turn().is_empty(), "{:?}", b.next_turn());
        b.choose(Pref::Thinking, "low");
        assert_eq!(b.next_turn(), [("思考", "高".to_string())]);
        until(&mut [&mut b], "做完", |b| idle(b[0]));
        assert!(b.next_turn().is_empty());
        b.choose(Pref::Thinking, "high");
        b.choose(Pref::Mode, "full");
        until(&mut [&mut b], "记下", |b| idle(b[0]));
        let id = b.current().unwrap().to_string();
        let mut again = w.client();
        again.open(&id);
        until(&mut [&mut again], "打开", |b| idle(b[0]) && b[0].modern() && !b[0].conv.as_ref().unwrap().prefs.mode.is_empty());
        assert_eq!(again.conv.as_ref().unwrap().prefs, want);
        // 连上、打开就马上发：选的还没报来也得带上（没带的话每一步都要批准）
        let mut fast = w.client();
        fast.open(&id);
        assert!(fast.conv.as_ref().is_some_and(|c| !c.known) && fast.send("只聊天，快".into(), false));
        until(&mut [&mut fast], "快的", |b| idle(b[0]) && shows(b[0]).iter().any(|l| l.contains("只聊天，快")) && requests(&w).iter().any(|r| r.to_string().contains("只聊天，快")));
        let sent = requests(&w).pop().unwrap();
        assert_eq!((sent["model"].as_str(), sent["reasoning_effort"].as_str()), (Some("other"), Some("high")), "{sent}");
        let state = Friday::new(&w).ask("conversation.subscribe", json!({ "id": id.to_uppercase() })).to_string();
        assert!(state.contains(r#""permissionMode":"full""#) && state.contains(r#""engineID":"E2""#) && state.contains("high"), "{}", &state[state.len().saturating_sub(1500)..]);
    }

    /// 附件：这台的直接用路径，别的机器的一块块传过去；图给模型看，清单不显示在话里
    #[test]
    #[ignore]
    fn sends_attachments() {
        let w = World::new("attach");
        let config = json!({ "supportsVision": true, "visionChecked": "manual" });
        std::fs::write(w.root.join("home/config.json"), config.to_string()).unwrap();
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| b[0].modern());
        let big: Vec<u8> = (0..2_500_000u32).map(|n| (n % 251) as u8).collect();
        let (local, far) = (w.root.join("说明.txt"), w.root.join("大的.bin"));
        std::fs::write(&local, "x").unwrap();
        std::fs::write(&far, &big).unwrap();
        b.attach_file(local.clone(), true).unwrap();
        b.attach_file(local.clone(), true).unwrap(); // 同一个只算一次
        b.attach_file(far, false).unwrap();
        let shot = crate::gfx::png(&[255; 16], 2, 2).unwrap();
        let pasted = w.root.join("贴的");
        b.attach_bytes("粘贴的图片.png", shot.clone(), &pasted).unwrap();
        assert_eq!(std::fs::read_dir(&pasted).unwrap().count(), 1);
        assert!(!b.send("看看".into(), false), "没传完不该发");
        until(&mut [&mut b], "传完", |b| b[0].files.iter().all(|f| f.path.is_some()));
        assert_eq!(b.files.len(), 3);
        let paths: Vec<String> = b.files.iter().filter_map(|f| f.path.clone()).collect();
        assert_eq!(std::fs::read(&paths[1]).unwrap(), big);
        assert_eq!(std::fs::read(&paths[2]).unwrap(), shot);
        assert_eq!(std::fs::read_dir(&pasted).unwrap().count(), 0, "传完了就不留");
        say(&mut b, "只聊天");
        assert!(b.files.is_empty());
        let first = b.current().unwrap().to_string();
        // 给新对话定时：没说过话的先建出来；说过的直接就行
        b.new_conversation();
        b.time("/loop 10m 看看".into());
        assert!(b.timed.is_none());
        until(&mut [&mut b], "建出来", |b| b[0].timed.is_some());
        let made = b.timed.take().unwrap();
        assert!(made == (b.current().unwrap().into(), "/loop 10m 看看".into()) && !b.blank());
        b.time("/loop".into());
        assert_eq!(b.timed.take(), Some((made.0, "/loop".into())));
        b.open(&first);
        until(&mut [&mut b], "回来", |b| b[0].conv.as_ref().unwrap().loaded);
        // 看图的开关没定过，后台还会拿一张小图核对：不看那一次
        let sent = requests(&w).iter().map(|r| r["messages"].to_string()).find(|m| m.contains("只聊天")).unwrap();
        assert!(sent.contains("data:image/png;base64,") && sent.contains("说明.txt") && sent.contains("大的.bin"), "{}", &sent[..sent.len().min(3000)]);
        for _ in 0..2 {
            let (msgs, _) = b.messages();
            assert_eq!((msgs[0].text(), &msgs[0].files), ("只聊天", &paths));
            same_after_reopen(&mut b);
        }
    }

    /// 没传完的附件：换了会话在后面接着传，断了、关了再开从断的地方接着，文件变了从头；走开以前按了发送的，传完了发到原来那段
    #[test]
    #[ignore = "要 edith 的程序"]
    fn attachments_go_on_without_you() {
        let w = World::new("tow");
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        say(&mut b, "只聊天");
        let first = b.current().unwrap().to_string();
        let far = w.root.join("大的.bin");
        let write = |seed: u32| {
            let all: Vec<u8> = (0..12_000_000u32).map(|n| ((n >> 8) ^ n ^ seed) as u8).collect();
            std::fs::write(&far, &all).unwrap();
            std::fs::File::options().write(true).open(&far).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seed as u64)).unwrap();
            all
        };
        let all = write(0);
        let begun = |b: &mut Brain| {
            b.attach_file(far.clone(), false).unwrap();
            until(&mut [b], "传了一些", |b| b[0].files[0].sent > 0);
            b.stow()
        };
        let there = |f: &Attachment| std::fs::read(f.path.as_ref().unwrap()).unwrap();
        // 走开了接着传；没走多久就回来的，不从头、不传两份
        let had = begun(&mut b);
        assert!(b.files.is_empty() && had[0].path.is_none());
        until(&mut [&mut b], "后面又传了些", |b| b[0].tow[0].sent > had[0].sent);
        b.unstow(had.clone());
        assert!(b.tow.is_empty() && b.files[0].sent > had[0].sent);
        assert_eq!(b.pending.values().filter(|r| matches!(r, Req::Put { .. })).count(), 1);
        b.stow();
        cut_off(&w, &mut b);
        b.attach(w.conn());
        until(&mut [&mut b], "传完", |b| b[0].tow[0].path.is_some());
        let sent = std::mem::take(&mut b.tow);
        assert!(there(&sent[0]) == all && sent[0].id == had[0].id);
        // 关了再开
        let kept = |b: &mut Brain| serde_json::from_str::<Vec<Attachment>>(&serde_json::to_string(&begun(b)).unwrap()).unwrap();
        let had = kept(&mut b);
        let mut b = w.client();
        b.unstow(had.clone());
        assert_eq!(b.files, had, "没连上，先放着");
        until(&mut [&mut b], "连上了", |b| b[0].connected());
        assert!(b.files[0].sent >= had[0].sent);
        until(&mut [&mut b], "传完", |b| b[0].files[0].path.is_some());
        assert!(there(&b.files[0]) == all);
        b.files.clear();
        // 关着的时候，那边把传了一半的清掉了
        let had = kept(&mut b);
        until(&mut [&mut b], "传完", |b| b[0].tow[0].path.is_some());
        let sent = b.tow.pop().unwrap();
        std::fs::remove_file(sent.path.as_ref().unwrap()).unwrap();
        b.unstow(had);
        until(&mut [&mut b], "传完", |b| b[0].files[0].path.is_some());
        assert!(there(&b.files[0]) == all && b.refused.is_none());
        b.files.clear();
        // 关着的时候文件改了
        let had = kept(&mut b);
        let all = write(1);
        b.tow.clear();
        b.pending.clear();
        b.unstow(had.clone());
        assert_eq!((b.files[0].sent, b.files[0].size), (0, had[0].size));
        until(&mut [&mut b], "传完", |b| b[0].files[0].path.is_some());
        assert!(there(&b.files[0]) == all);
        // 新对话里按了发送就走开：传完了开出来，照那时选的权限；说过话的那段也收得到
        b.files.clear();
        b.new_under(&first);
        until(&mut [&mut b], "新的", |b| idle(b[0]) && b[0].conv.as_ref().unwrap().known);
        b.choose(Pref::Mode, "plan");
        b.attach_file(far.clone(), false).unwrap();
        let (blank, _) = (b.blank_here(), b.stow());
        let id = blank.as_ref().unwrap().id.clone();
        b.new_conversation();
        until(&mut [&mut b], "传完", |b| b[0].tow[0].path.is_some());
        let sent = std::mem::take(&mut b.tow);
        b.send_there("用不着", blank, "只聊天 走开了".into(), &sent, false);
        b.send_there(&first, None, "".into(), &sent, false);
        assert!(b.blank() && b.current() != Some(&id));
        for (id, n, text) in [(&id, 2, "只聊天 走开了"), (&first, 4, "看看附件")] {
            until(&mut [&mut b], "做完", |b| b[0].summaries.iter().any(|s| s.id == *id) && !b[0].live.contains_key(id) && !b[0].starting(id));
            b.open(id);
            until(&mut [&mut b], "说了", |b| idle(b[0]) && shows(b[0]).len() == n);
            let (msgs, _) = b.messages();
            assert_eq!((msgs[n - 2].text(), &msgs[n - 2].files), (text, &vec![sent[0].path.clone().unwrap()]));
            assert_eq!(b.conv.as_ref().unwrap().prefs.mode == "plan", n == 2);
        }
        assert_eq!(b.summaries.iter().find(|s| s.id == id).unwrap().parent.as_ref(), Some(&first));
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
        assert!(a.send("没连上".into(), false) && a.holding(), "断着也收，排着");
        a.recall();
        assert_eq!((a.returned.take().as_deref(), a.holding()), (Some("没连上"), false));
        // 断着的时候改的模式、加的附件，连上了接着算数
        let far = w.root.join("大的.bin");
        std::fs::write(&far, vec![7; 1_500_000]).unwrap();
        a.attach_file(far, false).unwrap();
        a.choose(Pref::Mode, "full");
        a.attach(w.conn());
        until(&mut [&mut a], "重连", |c| c[0].connected() && idle(c[0]));
        assert_eq!(before, shows(&a));
        until(&mut [&mut a], "传完", |c| c[0].files.iter().all(|f| f.path.is_some()) && idle(c[0]));
        assert_eq!(a.files.len(), 1);
        let id = a.current().unwrap().to_string();
        let mut b = w.client();
        b.open(&id);
        until(&mut [&mut b], "看到改的", |c| c[0].conv.as_ref().is_some_and(|c| c.prefs.mode == "full"));
        assert_eq!(a.conv.as_ref().unwrap().prefs.mode, "full");
        say(&mut a, "只聊天");
        assert_eq!(shows(&a).len(), 4);
        // 左边记着、那边已经没有的：点开说一声，不一直等着
        a.refused = None;
        a.open("没有这一段");
        until(&mut [&mut a], "说没有了", |c| c[0].refused.is_some());
        assert_eq!((a.refused.as_deref(), a.current()), (Some("这段对话在那边已经删掉了"), None));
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
            let mut f = Friday { conn: w.gateway().unwrap(), events: Vec::new() };
            f.ask("hello", json!({ "protocol": 1, "client": { "name": "Friday", "version": "9.9.9", "platform": "macos", "kind": "desktop" }, "features": [] }));
            f
        }

        fn pump(&mut self) -> Option<(u64, proto::Answer)> {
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
        desk.send(write("2.txt"), false);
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

    #[test]
    #[ignore]
    fn manages_tools_and_memories() {
        let w = World::new("settings");
        let mut b = w.client();
        let done = |b: &mut Brain, what: &str| {
            until(&mut [b], what, |b| b[0].pending.is_empty() && !b[0].waiting);
            assert_eq!(b.page_error, "", "{what}");
        };
        b.look_tools();
        done(&mut b, "读工具");
        assert!(b.servers.is_empty() && b.tools.iter().any(|t| t.name == "write_file" && !t.off && !t.about.is_empty()), "{:?}", b.tools.len());
        b.switch_tools(vec!["write_file".into()], false);
        done(&mut b, "关工具");
        assert!(b.tools.iter().any(|t| t.name == "write_file" && t.off));

        // 加上就连一下：几个工具自己数出来；连不上的说为什么；加过的不能再加
        b.add_server("", "fake", &format!("python3 \"{EDITH}/tests/fake/limb.py\""));
        done(&mut b, "加服务");
        assert!(std::mem::take(&mut b.saved));
        let s = b.servers[0].clone();
        assert!(s.name == "fake" && s.tools > Some(0) && !s.off && !s.project && matches!(b.checked["fake"], Some(Ok(n)) if Some(n) == s.tools));
        // 它带来的工具认得出是它的、只读；能一个个关，也能信任它（不用重连）
        let echo = |b: &Brain| b.tools.iter().find(|t| t.name == "fake__echo").map(|t| (t.server.clone(), t.reads, t.off));
        assert_eq!((echo(&b), b.trusts, s.trusted), (Some(("fake".into(), true, false)), true, false));
        b.switch_tools(vec!["fake__echo".into(), "fake__没有的".into()], false);
        b.trust_server("fake", true);
        done(&mut b, "信任、关它的工具");
        assert_eq!((echo(&b).unwrap().2, b.servers[0].trusted, b.servers[0].tools), (true, true, s.tools));
        b.switch_tools(vec!["fake__echo".into(), "fake__没有的".into()], true);
        b.trust_server("fake", false);
        done(&mut b, "还原");
        assert!(!echo(&b).unwrap().2 && !b.servers[0].trusted);
        b.switch_server("fake", false);
        done(&mut b, "关服务");
        assert!(b.servers[0].off && b.servers[0].tools.is_none());
        // 改名：列表里的那段 JSON 原样送回去
        let config = b.servers[0].config.clone();
        assert!(config.contains("limb.py") && !config.contains("scope"), "{config}");
        b.add_server("fake", "fake2", &config);
        until(&mut [&mut b], "改名", |b| b[0].saved && b[0].servers.iter().any(|s| s.name == "fake2"));
        assert_eq!(b.servers.len(), 1);
        b.saved = false;
        b.add_server("fake2", "fake", &config);
        until(&mut [&mut b], "改回来", |b| b[0].saved && b[0].pending.is_empty() && b[0].servers.iter().any(|s| s.name == "fake" && s.off));
        b.saved = false;
        b.add_server("", "gone", "http://127.0.0.1:1/");
        done(&mut b, "加连不上的");
        assert!(matches!(&b.checked["gone"], Some(Err(e)) if !e.is_empty()));
        b.remove_server("gone");
        done(&mut b, "删服务");
        assert_eq!(b.servers.len(), 1);
        b.add_server("", "fake", "x");
        until(&mut [&mut b], "加重名的", |b| b[0].pending.is_empty());
        assert!(b.page_error.contains("已经有"), "{}", b.page_error);
        // 旧的大脑没有这些方法
        b.ask_models("tools.none", json!({}), Req::Change);
        until(&mut [&mut b], "旧的", |b| b[0].pending.is_empty());
        assert!(b.page_error.contains("旧了"), "{}", b.page_error);

        // 要登录的：打开网页（这里替浏览器走一遍），跳回来换令牌，登录好就连上
        let mut server = Command::new("python3").args(["-u", &format!("{EDITH}/tests/fake/signin.py")]).stdout(Stdio::piped()).spawn().unwrap();
        let mut port = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(server.stdout.take().unwrap()), &mut port).unwrap();
        b.add_server("", "s", &format!("http://127.0.0.1:{}/mcp", port.trim()));
        done(&mut b, "加要登录的");
        assert!(matches!(&b.checked["s"], Some(Err(e)) if e == "要登录"), "{:?}", b.checked["s"]);
        b.sign_in("s");
        until(&mut [&mut b], "要打开的网页", |b| b[0].to_open.is_some());
        let mut browser = Command::new("curl").args(["-sL", "--noproxy", "*", "-o"]).arg(w.root.join("page")).arg(b.to_open.take().unwrap()).spawn().unwrap();
        until(&mut [&mut b], "登录好", |b| b[0].signing.is_none() && b[0].pending.is_empty());
        assert!(browser.wait().unwrap().success() && std::fs::read_to_string(w.root.join("page")).unwrap().contains("登录好了"));
        assert!(matches!(&b.checked["s"], Some(Ok(1))), "{:?}", b.checked["s"]);
        let _ = server.kill();

        // 默认权限：没选过的跟着变
        b.new_conversation();
        until(&mut [&mut b], "新对话", |b| b[0].pending.is_empty());
        assert_eq!((b.usual.as_str(), b.conv.as_ref().unwrap().prefs.mode.as_str()), ("auto", "auto"));
        b.set_usual("plan");
        until(&mut [&mut b], "改默认权限", |b| b[0].pending.is_empty());
        assert_eq!((b.usual.as_str(), b.conv.as_ref().unwrap().prefs.mode.as_str()), ("plan", "plan"));

        // 自己写的系统提示：写了、清掉
        b.set_own("  先说结论\n用中文 ");
        done(&mut b, "写系统提示");
        assert!(std::mem::take(&mut b.saved) && b.own.as_deref() == Some("先说结论\n用中文"));
        b.set_own("");
        done(&mut b, "清掉系统提示");
        assert!(std::mem::take(&mut b.saved) && b.own.as_deref() == Some(""));

        // 停下来交给你的几样：关一样、打开付费前先问
        b.look_stops();
        until(&mut [&mut b], "哪些事停下来", |b| b[0].stops.len() == 8);
        assert!(b.stops.iter().all(|s| s.2 == (s.0 != "paid")));
        b.set_stop("account", false);
        done(&mut b, "关一样");
        b.set_stop("paid", true);
        done(&mut b, "付费前先问");
        assert!(b.stops.iter().all(|s| s.2 == (s.0 != "account")));

        // 子智能体、命令：加、改名、删；名字撞了说清楚
        b.save_def(Made::Agent, "", ["reviewer", "改完代码看一遍", "Read, Grep", "你只看\n不改"]);
        done(&mut b, "加子智能体");
        assert!(std::mem::take(&mut b.saved));
        b.save_def(Made::Command, "", ["发版", "", "<版本>", "发 $1"]);
        done(&mut b, "加命令");
        assert!(b.commands.iter().any(|c| c.name == "发版" && c.hint == "<版本>"), "打「/」马上就有");
        b.read_def(Made::Agent, "reviewer");
        done(&mut b, "读一个");
        assert_eq!(b.def.take().unwrap()["body"], "你只看\n不改");
        b.save_def(Made::Command, "发版", ["发布", "发一版", "", "发 $1"]);
        done(&mut b, "改名");
        assert_eq!(b.defs.iter().map(|d| (d.agent, d.name.as_str(), d.fixed)).collect::<Vec<_>>(), [(true, "reviewer", false), (false, "发布", false)]);
        // 技能也是这一套，列在扩展那页
        let skill = |b: &Brain| b.skills.iter().find(|s| s.name.ends_with("周报")).map(|s| (s.name.clone(), s.about.clone(), s.source.clone()));
        b.save_def(Made::Skill, "", ["写周报", "要写周报时", "", "先列做完的"]);
        done(&mut b, "加技能");
        assert_eq!(skill(&b), Some(("写周报".into(), "要写周报时".into(), "EDITH".into())));
        b.read_def(Made::Skill, "写周报");
        done(&mut b, "读技能");
        assert_eq!(b.def.take().unwrap()["body"], "先列做完的");
        b.save_def(Made::Skill, "写周报", ["改周报", "要改周报时", "", "先列做完的"]);
        done(&mut b, "改技能");
        assert_eq!(skill(&b).unwrap().0, "改周报");
        b.remove_def(Made::Skill, "改周报");
        done(&mut b, "删技能");
        assert_eq!(skill(&b), None);

        b.remove_def(Made::Agent, "reviewer");
        done(&mut b, "删子智能体");
        assert_eq!(b.defs.len(), 1);
        b.save_def(Made::Command, "", ["发布", "", "", "x"]);
        until(&mut [&mut b], "重名的", |b| b[0].pending.is_empty());
        assert!(b.page_error.contains("已经有"), "{}", b.page_error);
        b.saved = false;

        b.save_memo("", "提交不加署名");
        done(&mut b, "记一条");
        b.save_memo("", "回复用中文");
        done(&mut b, "再记一条");
        b.look_memos("署名", false);
        done(&mut b, "搜");
        assert_eq!((b.memos.len(), b.memo_total, b.memos[0].pinned), (1, 1, false));
        let id = b.memos[0].id.clone();
        b.pin_memo(&id, true);
        done(&mut b, "常驻");
        b.save_memo(&id, "提交说明不加署名");
        done(&mut b, "改");
        b.forget_memos();
        b.look_memos("", false);
        done(&mut b, "重读");
        assert_eq!(b.memos.len(), 2);
        assert!(b.memos.iter().any(|m| m.id == id && m.pinned && m.text == "提交说明不加署名"));
        // 归档了的不在这儿，那边看得到，能拿回来
        b.put_memo(&id, true);
        done(&mut b, "归档");
        b.look_memos("", false);
        done(&mut b, "归档完重读");
        assert_eq!((b.memos.len(), b.memo_away), (1, Some(1)));
        b.look_memos("", true);
        done(&mut b, "看归档的");
        assert!(b.memos.len() == 1 && b.memos[0].id == id && b.memos[0].note.contains("归档：手动归档"), "{}", b.memos[0].note);
        b.put_memo(&id, false);
        done(&mut b, "恢复");
        b.look_memos("", false);
        done(&mut b, "恢复完重读");
        assert_eq!((b.memos.len(), b.memo_away), (2, Some(0)));
        b.remove_memo(&id);
        done(&mut b, "删");
        b.look_memos("", false);
        done(&mut b, "删完重读");
        assert_eq!(b.memos.len(), 1);
    }

    #[test]
    #[ignore]
    fn tells_a_running_sub_agent() {
        let w = World::new("tell");
        let mut b = w.client();
        b.send("派活测试，慢一点".into(), false);
        until(&mut [&mut b], "派出去", |b| b[0].agents.iter().any(Rec::running));
        let id = b.agents[0].id.clone();
        b.tell_agent(&id, "顺便看看乙");
        until(&mut [&mut b], "交到", |b| b[0].told.is_some());
        assert_eq!(b.told.take(), Some(Ok("小助手".into())));
        until(&mut [&mut b], "做完", |b| idle(b[0]) && !b[0].agents[0].running());
        assert!(b.agents[0].reply.contains("看到补的话了"), "{}", b.agents[0].reply);
        // 交回了就补不了，话还回来
        b.tell_agent(&id, "再看看");
        until(&mut [&mut b], "交不到", |b| b[0].told.is_some());
        assert!(matches!(b.told.take(), Some(Err((text, _))) if text == "再看看"));
    }

    /// 补给子智能体的话还没回就断了：还给输入框，说不知道交到没有
    #[test]
    #[ignore = "要 edith 的程序"]
    fn what_a_sub_agent_was_told_comes_back_when_cut_off() {
        let w = World::new("tell-cut");
        let mut b = w.client();
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-STOP", pid]).status()));
        b.tell_agent("k1", "快点");
        b.tell_agent("k1", "再看看乙");
        b.conn.as_ref().unwrap().cut();
        until(&mut [&mut b], "断开", |b| !b[0].has_conn());
        assert_eq!(b.told.take(), Some(Err(("快点 再看看乙".into(), crate::crew::UNSURE.into()))));
        w.pids().iter().for_each(|pid| drop(Command::new("kill").args(["-CONT", pid]).status()));
    }

    #[test]
    fn writes_paths_the_way_that_machine_does() {
        let mut b = Brain::new();
        b.workspace = r"C:\w".into();
        assert_eq!((b.full("src/a.rs"), b.full("C:/w/a"), b.noted(r"C:\w\a")), (r"C:\w\src\a.rs".into(), r"C:\w\a".into(), "C:/w/a".into()));
        assert_eq!((b.short("C:/w/src/图.png"), b.short(r"C:\w\src\图.png"), b.short("C:/w2/a")), ("src/图.png", r"src\图.png", "C:/w2/a"));
        b.workspace = "/w".into(); // 别处的「\\」是名字里的字
        assert_eq!((b.full(r"a\b"), b.short(r"/w/a\b"), b.noted(r"/w/a\b")), (r"/w/a\b".into(), r"a\b", r"/w/a\b".into()));
    }
}
