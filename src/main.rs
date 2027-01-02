//! EDITH 桌面端：窗口、鼠标键盘、一帧怎么画。
//! 第 0 步：winit + wgpu + glyphon 画中文长对话、拼音输入框、Agent 树 2D / 3D。
//! 第 1 步：直接连 EDITH 的大脑——本机 `edith attach --stdio 目录`，远程前面加上 ssh（proto.rs、brain.rs）；
//! 一个窗口 = 一个目录 = 一个大脑。左边会话列表，中间打开的会话（增量更新、后台排版），可以新建、发话、停下、批准。
//! 第 2 步：Markdown（doc.rs）、展开工具和思考、选字复制、真的 Agent 树（timeline.rs → agents.rs）、界面里选目录和机器（places.rs）。
//! 第 5 步：模型设置、文件改动、会话搜索 / 改名 / 删除（pages.rs、diff.rs）、对话里的图（pictures.rs）、做完提醒。
//! 不动时不重画；--bench 跑脚本量帧耗时，--shot 截图。

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod abilities;
mod agents;
mod aide;
mod aidemore;
mod aloud;
mod ask;
mod board;
mod bones;
mod brain;
mod bundle;
mod bring;
mod calm;
mod chores;
#[cfg(windows)]
mod caption;
mod cards;
mod crew;
mod channels;
mod chat;
mod code;
mod codes;
mod composer;
mod context;
mod crash;
#[cfg(target_os = "linux")]
mod desktop_theme;
mod dictate;
mod diff;
mod doc;
mod doing;
#[cfg(target_os = "linux")]
mod drops;
mod ear;
#[cfg(any(windows, test))]
mod edge;
mod echo;
mod far;
mod files;
mod find;
mod fitting;
mod fleet;
mod haul;
mod folders;
mod fonts;
mod frame;
mod gfx;
mod give;
mod here;
mod icon;
mod kin;
mod improve;
mod print;
mod prompts;
mod qr;
mod start;
mod store;
mod sweep;
mod kept;
mod keys;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod kids;
mod local;
mod login;
mod hooks;
mod hunt;
mod machines;
mod marks;
mod memories;
mod menus;
mod mouth;
mod parley;
mod loops;
mod inset;
mod install;
mod leap;
mod look;
mod math;
mod net;
mod news;
mod next;
mod notify;
mod offers;
mod opened;
mod opener;
mod pages;
mod peek;
mod pictures;
mod plugins;
mod places;
mod film;
mod flow;
mod player;
mod proto;
mod quiz;
mod rail;
mod reader;
mod renew;
mod ring;
mod roster;
mod scene3d;
mod scripts;
mod servers;
mod services;
#[cfg(any(target_os = "macos", windows))]
mod setup;
mod settings;
#[cfg(target_os = "linux")]
mod shade;
mod signin;
mod side;
mod signs;
mod taste;
mod term;
mod shaper;
mod shapes;
mod shell;
mod text;
mod timbre;
mod timeline;
mod toolbox;
#[cfg(target_os = "macos")]
mod topbar;
mod tray;
mod typed;
mod update;
mod usage;
mod viewer;
mod voice;
mod web;
mod when;
mod windows;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

use agents::{fmt_t, Overview3d, Tree, Timeline2d};
use cards::Card;
use chat::{Chat, Pos, Target};
use composer::{Composer, Go};
use windows::{Post, Want};
use gfx::{rgba, Gpu, Quad, QuadRenderer, NO_CLIP};
use brain::{Attachment, Brain, Changed, Job, Pref};
use pages::Page;
use side::Side;
use pictures::Pictures;
use places::{Place, Places};
use roster::Look;
use proto::Conn;
use scene3d::Scene3d;
use shaper::Shaper;
use text::{Src, TextSys};

/// 几种权限：怎么记、叫什么、什么意思
const MODES: [(&str, &str, &str); 3] =
    [("auto", "自动", "都自动执行，删除类的先问"), ("plan", "计划", "先给计划，确认后再做；会改动系统的都问"), ("full", "完全", "包括删除都自动执行，不再问")];
/// 按着 ⌘ 多久才显示数字（随手按 ⌘C 不闪）
const HOLD: Duration = Duration::from_millis(400);
const HEADER_H: f32 = match () {
    _ if cfg!(target_os = "macos") => 52.0,
    _ if cfg!(windows) => 42.0,
    _ => 46.0,
};
/// 标题行里的按钮从哪开始（高 28，居中）
const HEAD_Y: f32 = (HEADER_H - 28.0) / 2.0;
/// 上下文那条进度条多长
const BAR: f32 = 72.0;
/// 名字后面那个 ▾ 占的
const ARROW: f32 = 13.0;
/// 输入框里发送、停下多大（圆角正方形）
/// 粘贴的字超过这么多就当附件
const LONG: usize = 20_000;
const KEY: f32 = 30.0;
/// 输入框里的字从哪开始：左边是附件按钮
/// 「连上就发」那行占多高
const UNSENT: f32 = 34.0;
const TEXT_X: f32 = 9.0 + KEY + 7.0;
const WAIT_MS: u64 = 8;
/// 模型菜单最后那项（不是模型的 id）
const MANAGE: &str = "+";
/// 「登录百炼控制台…」
const CONSOLE: &str = "+登录";
/// 刚连上远程，多久以后才算闲下来
const SETTLE: Duration = Duration::from_secs(40);
/// 多久看一次大脑、后台程序有没有新版
const UPGRADE_EVERY: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone)]
enum UserEvent {
    /// 读屏软件要按、要填
    Act(Box<accesskit::ActionRequest>),
    Wake,
    Reconnect,
    /// 系统的选文件夹窗口选好了
    Picked(String),
    /// 选好了另外加给哪段会话的目录（here.rs）
    Also(String, String),
    /// 选好了要附上的文件
    Files(Vec<PathBuf>),
    /// 要传到别的机器去的照片转好了：名字、内容
    Photo(String, Option<Vec<u8>>),
    /// 选好了要学声音的录音
    Voice(PathBuf),
    /// 装 edith 到哪一步了、装完了：给哪台装的（空的是本机）、装好的版本
    Setup(String),
    Installed(Option<String>, install::Want, Result<Option<String>, String>),
    /// 用密码登录、放公钥：哪台、成了没有
    LoggedIn(String, Result<(), String>),
    /// 加的那台机器进得去没有
    Added(machines::Machine, Result<(), String>),
    /// 这几个目录不在了
    Gone(Vec<String>),
    /// 别的机器上的会话有消息了（fleet.rs）
    Fleet,
    /// 别的目录、别的机器上的会话改好了（side.rs）
    Managed(proto::Answer),
    /// 客户端的新版本到哪一步了
    Update(update::Step),
    /// 点了菜单栏图标里的哪条
    Tray(String),
    /// 桌面换成深色 / 浅色了（别的系统走窗口事件）
    #[cfg(target_os = "linux")]
    Dark(bool),
}

#[derive(Clone, Default)]
struct Opts {
    bench: Option<String>,
    /// 记每帧花多久、显示在标题栏上（`EDITH_HUD=1`，跑分时总是记）
    hud: bool,
    frames: usize,
    shot: Option<String>,
    shot_after: usize,
    quit_after: Option<f32>,
    /// 测试用，和真的点击走同一个入口：在哪、第几秒、是不是右键
    click: Vec<(f64, f64, f32, bool)>,
    roll: Vec<(f32, f32)>,
    /// 到第几秒从哪拖到哪：x0,y0,x1,y1,秒（测试用）
    drag: Vec<[f64; 5]>,
    /// 配色,light / dark（测试用；平时按记着的、跟着系统）
    look: Option<String>,
    /// 记打开过的目录的配置放哪（测试用）
    config: Option<String>,
    /// 一开始就打开 Agent 树
    tree: bool,
    width: f64,
    height: f64,
    /// 命令行定了多大（测试用）：不照上次的，也不记
    sized: bool,
    // 连接
    dir: String,
    ssh: Option<String>,
    edith: Option<String>,
    home: Option<String>,
    open: Option<String>,
    send: Option<String>,
    at: Option<f32>,
    /// 一开始就附上的文件（测试用）
    attach: Vec<PathBuf>,
    /// 到第几秒拖进来哪个文件：秒,路径（测试用）
    drop: Vec<(f32, PathBuf)>,
    /// 到第几秒打什么字：秒,字（测试用，当输入法交来的）
    typing: Vec<(f32, String)>,
    /// 到第几秒弄坏什么：秒,gpu（显卡设备没了）/ 秒,crash（程序崩掉）（测试用）
    ruin: Vec<(f32, String)>,
    panel: Option<Look>,
    /// 请开着的那个退（安装、卸载之前）
    quit: bool,
    /// 刚才更新没换成，为什么（重启自己时带上的）
    update_failed: Option<String>,
    /// 换了新版重新打开的：回到原来在的地方
    back: bool,
}

impl Opts {
    /// 测试用的点击、打字还有没做的：得一直画着等到点。做完就照平时的，有事才画（量得准，漏了重画也看得出来）
    fn steps_left(&self) -> bool {
        !(self.click.is_empty() && self.roll.is_empty() && self.drag.is_empty() && self.drop.is_empty() && self.typing.is_empty() && self.ruin.is_empty())
    }
}

fn opts() -> Opts {
    let mut o = Opts {
        frames: 600,
        shot_after: 30,
        width: 1440.0,
        height: 900.0,
        dir: String::new(),
        ..Default::default()
    };
    let a: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < a.len() {
        let v = a.get(i + 1).cloned().unwrap_or_default();
        let mut took = true;
        match a[i].as_str() {
            "--quit" => (o.quit, took) = (true, false),
            "--back" => (o.back, took) = (true, false),
            "--update-failed" => o.update_failed = Some(v),
            "--bench" => o.bench = Some(v),
            "--frames" => o.frames = v.parse().unwrap_or(600),
            "--shot" => o.shot = Some(v),
            "--shot-after" => o.shot_after = v.parse().unwrap_or(30),
            "--quit-after" => o.quit_after = v.parse().ok(),
            "--click" | "--right" => {
                let p: Vec<f64> = v.split(',').filter_map(|x| x.parse().ok()).collect();
                if let [x, y, t] = p[..] {
                    o.click.push((x, y, t as f32, a[i] == "--right"));
                }
            }
            // 弹窗、占着对话那块的页往下滚几点：几点,第几秒
            "--drop" => o.drop.extend(v.split_once(',').and_then(|(t, f)| Some((t.parse().ok()?, f.into())))),
            "--roll" => o.roll.extend(v.split_once(',').and_then(|(d, t)| Some((d.parse().ok()?, t.parse().ok()?)))),
            "--drag" => {
                let p: Vec<f64> = v.split(',').filter_map(|x| x.parse().ok()).collect();
                o.drag.extend(<[f64; 5]>::try_from(p));
            }
            "--config" => o.config = Some(v),
            "--look" => o.look = Some(v),
            "--tree" => {
                o.tree = true;
                took = false;
            }
            "--size" => {
                o.sized = true;
                let mut p = v.split('x');
                o.width = p.next().and_then(|x| x.parse().ok()).unwrap_or(1440.0);
                o.height = p.next().and_then(|x| x.parse().ok()).unwrap_or(900.0);
            }
            "--ssh" => o.ssh = Some(v),
            "--edith" => o.edith = Some(v),
            "--home" => o.home = Some(v),
            "--open" => o.open = Some(v),
            "--send" => o.send = Some(v),
            "--attach" => o.attach.push(v.into()),
            "--type" => o.typing.extend(v.split_once(',').and_then(|(t, s)| Some((t.parse().ok()?, s.to_string())))),
            "--ruin" => o.ruin.extend(v.split_once(',').and_then(|(t, s)| Some((t.parse().ok()?, s.to_string())))),
            "--at" => o.at = v.parse().ok(),
            "--panel" => o.panel = Some(if v == "3d" { Look::Solid } else if v == "2d" { Look::Flat } else { Look::List }),
            dir if !dir.starts_with('-') => {
                o.dir = dir.to_string();
                took = false;
            }
            "--version" => {
                println!("edith-desktop {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            // macOS 从访达打开时带的；Windows 上点了以前的通知、系统把它开起来时带的
            given if given.starts_with("-psn") || given == "-Embedding" => took = false,
            other => {
                let help = "用法：edith-desktop [目录 | 主机:目录] [--open 会话标题] [--send 一句话] [--edith 那台上的 edith] [--home EDITH_HOME] [--config 配置目录] [--look 配色,深浅]";
                if other == "--help" || other == "-h" {
                    println!("{help}");
                    std::process::exit(0);
                }
                eprintln!("不认识 {other}\n{help}");
                std::process::exit(2);
            }
        }
        i += if took { 2 } else { 1 };
    }
    o.hud = o.bench.is_some() || std::env::var("EDITH_HUD").is_ok();
    o
}

#[derive(Default)]
struct Stats {
    cpu: Vec<f64>,
    frame: Vec<f64>,
    layout: Vec<f64>,
    interval: Vec<f64>,
    waiting_frames: usize,
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    s[((s.len() - 1) as f64 * p).round() as usize]
}

#[derive(Clone, Copy, PartialEq, Hash)]
enum Hit {
    /// 智能体卡片的列表（roster.rs）
    Agents(roster::Do),
    New,
    Row(usize),
    Stop,
    /// 输入框里的发送：会话的、助手那页的
    Send,
    AideSay,
    /// 撤回没轮到的第几句
    Unqueue(usize),
    /// 等连上的那句拿回来
    Recall,
    Answer(&'static str),
    Connect,
    /// 用密码登录一次：打开那个弹窗、登录
    OpenLogin,
    Login,
    /// 关掉开着的那页、系统的选文件夹窗口、添加远程机器那个弹窗里的、选远程目录那个里的
    ClosePicker,
    Browse,
    Machine(machines::Do),
    Folders(folders::Do),
    /// 最近的第几个、忘掉第几个、第几台机器、第几个输入框
    Recent(usize),
    Forget(usize),
    /// 去掉这段会话另外加的第几个目录
    DropDir(usize),
    Host(usize),
    Field(usize),
    /// Agent 树：开关、停掉选中的
    Tree,
    /// 在跑的第几件（doing.rs）
    Going(usize),
    /// 右边卡片标题栏上的（cards.rs）
    Card(cards::Do),
    StopAgent,
    /// 连下面的子会话都停下
    StopKids,
    /// 去看在等你的那段子会话
    KidWaits,
    RetryNow,
    /// 用系统的程序放：画着的第几个
    Elsewhere(usize),
    /// 设置 › 通用 › 对话内容：完整 / 精简
    Full(bool),
    /// 别的工具里有新东西时：提一句、直接导入、不管；这回的不要
    News(&'static str),
    NoNews,
    Composer,
    /// 输入框下面那排：加附件、弹出哪个菜单、菜单里的第几项
    Attach,
    Menu(Pref),
    Pick(usize),
    /// 不要第几个附件了
    DropFile(usize),
    /// 用户的话下面的：改历史第几条、原样重发、复制画着的第几条、切到前 / 后一支
    Edit(usize),
    Retry(usize),
    /// 出错停下的接着做
    GoOn,
    /// 那张卡片关掉
    StoppedDrop,
    CopyMsg(usize),
    /// 到这条回答为止另开一段
    Part(usize),
    ReadMsg(usize),
    Fork(usize, isize),
    CancelEdit,
    Update,
    AutoUpdate,
    /// 会话那行的：改名、问要不要删、真的删、不删了
    Pin(usize),
    Rename(usize),
    /// 后一个：下面的子会话一起
    Remove(usize),
    Keep,
    /// 模型那页：打开、接一家、改第几个模型的选项、照哪家填、存选项、设为默认
    Models,
    NewModel,
    EditModel(usize),
    /// 那页的一家服务（services.rs）
    Serve(services::Do),
    /// 模型的选项：哪一项改成什么
    Fine(&'static str, &'static str),
    Preset(usize),
    /// 去第几家那边拿密钥
    KeyPage(usize),
    /// 去 Claude 控制台建管理员密钥
    AdminPage,
    SaveModel,
    DefaultModel(usize),
    /// 登录这个模型那家的控制台、不等了
    Console(usize),
    LeaveConsole,
    /// 额度用完时：换一个能用的（真）、等恢复
    Fallback(bool),
    /// 可不可以自动换到第几个模型
    Auto(usize),
    /// 弹窗里（ask.rs）：做（连下面的子会话）、不做
    Sure(bool),
    Unsure,
    /// 退出；换上新版再开（真）。只在弹窗里用
    Quit(bool),
    /// 关掉这个窗口，别的还开着。只在弹窗里用
    Leave,
    /// 换到别处、断开这台，要丢东西
    Away,
    /// 文件卡片：开、收；里面的几个按钮
    Changes,
    Files(files::Do),
    /// 看第几个改动；目录里第几行；藏着的列不列
    File(usize),
    Leaf(usize),
    Hidden,
    /// 设置 › 通用 › 存储：清掉第几样里没用的
    Clear(usize),
    WholeFile(usize),
    /// 把第几个的改动复制走；省掉的第几段摆出来
    CopyDiff(usize),
    Unfold(usize),
    /// 看着的文件
    CopyFile,
    RevealFile,
    Code,
    Revert(usize),
    RevertAll,
    /// 智能体问的题：选第几个、多选选好了、跳过、上一题
    Choose(usize),
    Chosen,
    SkipAsk,
    BackAsk,
    /// 能接着做的那张卡片（next.rs）：开始、不做、选项；以后自动继续开关
    NextGo,
    /// 从卡片开出去的第几段：去看、（做完了）关掉
    KidOpen(usize),
    KidShut(usize),
    NextDrop,
    NextMore,
    AutoNext(bool),
    /// 电脑重启后也接着做；真的是连「自动继续」一起开
    AfterBoot(bool),
    /// 「/」「@」弹的单子里的第几个；查找：上 / 下一处、关掉
    Word(usize),
    Seek(isize),
    /// 回到对话最下面
    Bottom,
    Zoom(isize),
    Tray,
    /// 助手念的时候也听着你
    Listens,
    SetKey(usize),
    ResetKey(usize),
    /// 本地模型、本地能力（local.rs）：下一个、不下了、再试、用、删；装（更新）、取消、开关、删
    Fetch,
    /// 从魔搭找（不是就是 Hugging Face）、点开第几个、下它的第几档
    HuntFrom(bool),
    HuntOpen(usize),
    HuntGet(usize),
    /// 下好就用它、看它的网页；跑不了的也列、接着翻
    HuntUse(usize),
    HuntWeb(usize),
    HuntEvery,
    HuntOn,
    /// 看图、画图、语音用哪个（abilities.rs）：打开那页、念话的换声音、开关第几家、填豆包语音的密钥
    Abilities,
    AbilityOpen(usize),
    AbilityService(usize),
    AbilityKey,
    /// 念话用第几个音色、先听第几个、填别的音色
    AbilityVoice(usize),
    AbilityHear(usize),
    AbilityVoiceId,
    /// 自我改进那页（improve.rs）
    Improve(improve::Do),
    Store(store::Do),
    /// 提示词那页（prompts.rs）
    Prompts(prompts::Do),
    /// 第几项能力的选项；第几个选项改成第几样
    TunePower(usize),
    /// 点开着的那项启动、停下；看几项能力有没有新版本
    RunPower(bool),
    PowersAgain,
    Tune(usize, usize),
    StopFetch(usize),
    RetryFetch(usize),
    UseLocal(usize),
    DropLocal(usize),
    GetPower(usize),
    StopPower(usize),
    SwitchPower(usize),
    DropPower(usize),
    /// 从别的工具导入（bring.rs）：看看有什么、勾一组、展开一组、勾第几组的第几条、导入
    Bring,
    /// 把这台电脑的配置带到看着的那台
    Carry,
    Give(give::Do),
    BringGroup(usize),
    BringAll,
    BringOpen(usize),
    BringOne(usize, usize),
    BringTake,
    /// 插件、钩子（plugins.rs）
    /// 脚本工具（scripts.rs）：写一个、改、看文件、开关、删；用什么写、许它做什么、换回以前哪一版
    NewScript,
    EditScript(usize),
    ScriptFile(usize),
    SwitchScript(usize),
    RemoveScript(usize),
    ScriptIn(&'static str),
    ScriptMay(&'static str),
    ScriptBefore(usize),
    /// MCP 服务（servers.rs）：点开、改、信不信任、它的工具全开全关、填它缺的第几个密钥、复制连不上的原因
    Server(usize),
    EditServer(usize),
    TrustServer(usize),
    AllTools(bool),
    ServerSecret(usize),
    CopyWhy,
    AddPlugin,
    /// 选文件夹；真的是选打好的包
    PickPlugin(bool),
    UpdatePlugin(usize),
    SwitchPlugin(usize),
    RemovePlugin(usize),
    EditHooks,
    HookExample,
    HookFile,
    TrustHooks,
    SwitchHook(usize),
    HooksAgain,
    OpenHook(hooks::Of, usize),
    /// 语音输入：开始、说完了
    Dictate,
    /// 终端那条上：换到哪个、停掉看着的后台命令
    TerminalTab(usize),
    ShutTab(usize),
    /// 问过了、要关的那个终端（term.rs 记着是哪个）
    EndShell,
    NewTerminal,
    /// 智能体开的网页（web.rs）
    Web(web::Do),
    CloseTerminal,
    StopJob,
    /// 默认权限选第几种
    Usual(usize),
    CloseFind,
    /// 设置：打开（停在上次那页）、弹窗自己（挡住后面的）、换配色；换到哪页、存、不存了；MCP 服务：加、连一下、开关、删；看技能的文件、开关工具
    OpenSettings,
    Sheet,
    Scheme(usize),
    Settings(settings::Tab),
    SavePage,
    BackToList,
    AddServer,
    CheckServer(usize),
    SignIn(usize),
    /// 终端：开 / 收
    Terminal,
    SwitchServer(usize),
    RemoveServer(usize),
    /// 密钥：加一个、换掉第几个的、删
    NewSecret,
    SwapSecret(usize),
    Sweep(sweep::Do),
    RemoveSecret(usize),
    ReleaseSecret(usize),
    /// 技能：看文件、改、删
    Skill(usize),
    EditSkill(usize),
    RemoveSkill(usize),
    SwitchTool(usize),
    /// 点开 / 收起第几个工具的说明
    OpenTool(usize),
    /// 自带的工具里的一类：点开 / 收起、整类开关
    ToolKind(usize),
    SwitchKind(usize),
    /// 子智能体、命令、技能：加一个；前两样：改第几个、看它的文件、删
    EditOwn,
    /// 哪些事停下来交给用户：打开那页、改第几样
    Stops,
    Halt(usize),
    NewDef(brain::Made),
    EditDef(usize),
    DefFile(usize),
    RemoveDef(usize),
    /// 定时任务：暂停 / 恢复、马上跑、删
    LoopPause(usize),
    LoopRun(usize),
    LoopRemove(usize),
    /// 开机后自动开始
    Startup,
    /// 记忆：点开第几条、记一条，第几条的改、常驻、删、归档 / 恢复；看归档了的 / 在用的
    Memo(usize),
    NewMemo,
    EditMemo(usize),
    PinMemo(usize),
    RemoveMemo(usize),
    PutMemo(usize),
    AwayMemos,
    /// 助手：开 / 关、装上、再连、停下、设置里的开关（哪一项）、批不批、选第几个、说话 / 挂断、装语音
    Aide,
    AideInstall,
    AideRetry,
    AideStop,
    AideSwitch(&'static str),
    /// 设置里挑一个的（哪一项、挑了什么）、说话快慢（百分之几，0 是自动）、免打扰开关、哪头（到几点那头）挪几小时
    AideSet(&'static str, &'static str),
    AideSpeed(i64),
    /// 自动语速的一头（真是最快那头）快一点、慢一点
    AidePace(bool, i64),
    AideQuiet(bool),
    AideHour(bool, i64),
    /// 更多（aidemore.rs）：打开、改一个数、清空说过的话
    AideMore,
    AideNumber(&'static str, i64),
    /// 声纹（print.rs）：开始登记；恢复成登记时的、删掉
    PrintStart,
    PrintDo(&'static str),
    AideClear,
    /// 看着的文件交给系统的程序打开（opener.rs）
    OpenFile,
    /// 助手页右边列着的会话（board.rs）：开关、空闲的、打开第几段、直接发给第几段（None 是不直接发了）
    Board,
    BoardIdle,
    BoardOpen(usize),
    BoardTell(Option<usize>),
    /// 会话列表（side.rs）：整栏收起；第几组收起、多列几段（真：都列出来了，收回去）、在那个目录新建；怎么排
    Fold,
    Group(usize),
    MoreIn(usize, bool),
    /// 列着的第几件终端里的事、它的菜单
    Afoot(usize),
    AfootMenu(usize),
    /// 在后面做着的第几件；都列出来、收起
    Chore(usize),
    Chores,
    NewIn(usize),
    /// 第几组在的那台没连上：再连
    Again(usize),
    Sorts,
    ByTime(bool),
    /// 第几段的菜单、在它那个目录新建
    RowMenu(usize),
    NewBeside(usize),
    /// 只有键盘用（ring.rs）：正文里能点的、面板图里第几个子智能体
    Said(u64),
    Lane(usize),
    /// 把找不到了的那个目录的会话接到这里
    Adopt(usize),
    /// 收起、展开第几段会话下面的子会话
    Kin(usize),
    /// 在第几段会话下面新开一段
    Under(usize),
    AideDecide(bool),
    AideChoose(usize),
    /// 多选的这一题勾好了
    AideChosen,
    AideSkip,
    /// 菜单里第几块的第几行往旁边展开；登录第几项那家的控制台（menus.rs）
    Shop(usize, usize),
    ShopLogin(usize),
    /// 菜单里不再问的第几条：收回
    Unsay(usize),
    /// 问你的先不答：卡片收起来，接着跟助手说话
    AideLater,
    AideTalk,
    AideSpeech,
    /// 装上刚才那件事要用的（fitting.rs）
    Fit,
    /// 念话的声音：加、选第几个（0 是默认）、删第几个
    AddVoice,
    PickVoice(usize),
    /// 听听第几个（在放的那个是停）
    TryVoice(usize),
    DropVoice(usize),
    /// 聊天工具：开关第几个、点开、删、加哪种；点开的那个：要绑定码、开关哪一项、清掉证书、解绑第几个
    ChannelSwitch(usize),
    ChannelOpen(usize),
    ChannelCode,
    ChannelFlip(&'static str),
    ChannelUnpin,
    Unbind(usize),
    ChannelRemove(usize),
    ChannelAdd(&'static str),
    /// 扫码接入 SChat：开始（再来一次）、不扫了
    ChannelScan,
    ChannelUnscan,
    /// 自己画的窗口按钮
    Minimize,
    Maximize,
    CloseWindow,
    /// 放大看的图：关掉、在访达里看
    CloseView,
    RevealView,
    CopyView,
    /// 右键菜单里没有按钮的几样（context.rs）
    Context(context::Do),
}

/// 菜单的一项：值、写什么、说明
type Choice = (String, String, String);

/// 菜单里的小标题：不能选
const HEAD: &str = "#";

/// 鼠标按着在干什么
#[derive(Clone, PartialEq)]
enum Hold {
    None,
    /// 在对话里选字；没拖动、按下时点中了什么
    Chat(Option<Target>),
    Composer,
    Field(usize),
    /// 看着的文件里选字
    Code,
    /// 按着列表里的一段：哪段、从哪按下
    Row(String, (f32, f32)),
    /// 拖右边那几张卡片的边（cards.rs）
    CardEdge(usize),
    /// 拖文件卡片里单子的边、会话列表的边
    FileEdge,
    SideEdge,
    /// 终端里选字、鼠标归里面的程序
    Terminal,
    TerminalMouse(u8),
    /// 按在网页里：哪个键
    Web(MouseButton),
    /// 拖滚动条：哪根、抓在滑块的哪
    Rail(rail::Of, f32),
}

/// 打开一段会话的计时（--bench open）
#[derive(Default, Clone, Copy)]
struct OpenTiming {
    req: Option<Instant>,
    build_ms: f64,
    full_ms: Option<f64>,
}

struct Panel {
    tree: Tree,
    tl: Timeline2d,
    ov: Overview3d,
    scene: Scene3d,
    look: Look,
    /// 换过来时要选着谁
    pick: Option<String>,
    view_rect: [f32; 4],
    shown: bool,
    /// 画的是哪段会话、拼到第几版
    conv: Option<String>,
    version: u64,
}

impl Panel {
    /// 换一样看法；at：正看着谁
    fn see(&mut self, look: Look, at: Option<String>) {
        (self.look, self.version, self.pick) = (look, u64::MAX, at);
    }
}

struct State {
    /// 选的哪套配色、现在是不是深色
    scheme: String,
    dark: bool,
    window: Arc<Window>,
    #[cfg(target_os = "linux")]
    shade: Option<shade::Shade>,
    gpu: Gpu,
    /// 连着几帧崩在显卡那边（crash.rs）
    slips: u32,
    quads: QuadRenderer,
    corners: Option<gfx::Corners>,
    /// 最大化时画布最上面有多少行在屏幕外面（Windows 11，caption.rs）
    sunk: u32,
    /// 按着的是自己画的哪个窗口按钮：松手还在上面才算
    squeezed: Option<Hit>,
    /// 标题行上按着右键：松手出系统的窗口菜单
    #[cfg(windows)]
    menu_due: bool,
    text: TextSys,
    shaper: Shaper,
    chat: Chat,
    composer: Composer,
    kept: Rc<RefCell<kept::Kept>>,
    /// 别的机器上的会话，几个窗口共用
    fleet: Rc<RefCell<fleet::Fleet>>,
    /// 界面放大了多少
    zoom: f32,
    /// 会话列表收着
    folded: bool,
    terms: term::Terminals,
    files: files::Files,
    aide: aide::Aide,
    /// 正往那台带配置（bring.rs）
    carrying: Option<bring::Carrying>,
    /// 从那台取回来、正在放进「下载」的
    storing: Vec<opener::Storing>,
    /// 放着的声音；取回来就放的（哪个、在哪段里点的）；能拖着跳的进度条在哪
    player: Option<player::Player>,
    /// 在哪张卡片里点的放：智能体的记哪个，文件的记哪份；对话里点的没有
    heard: Option<(Card, String)>,
    bars: Vec<([f32; 4], String)>,
    /// 这一帧画着的声音、视频是哪几个
    stages: Vec<String>,
    /// 导入分几头：大脑搬完了还要助手搬的（bring.rs）
    rest: Option<bring::Rest>,
    /// 别的工具里有、这里没有的（bring.rs）
    news: Option<bring::News>,
    /// 会话正在带到别处的那一趟（give.rs）
    over: Option<give::Over>,
    /// 连上以后打开哪段（带过去的）
    wanted: Option<String>,
    dictation: Option<dictate::Dictation>,
    /// 缺什么：正问着装不装、正在装
    need: Option<fitting::Need>,
    fitting: Option<fitting::Fitting>,
    reading: Option<aloud::Reading>,
    /// 按着说话；正给第几个快捷键按新的（keys.rs）
    talking: Option<keys::Talking>,
    recording: Option<usize>,
    proxy: Post,
    /// 这个程序有窗口在前面（不一定是这个）
    front: bool,
    /// 只有这一段会话的窗口（没有侧边栏）
    alone: Option<String>,
    /// 单独开着窗口的那些会话
    elsewhere: HashSet<String>,
    want: Option<Want>,
    closing: bool,
    /// 关了，藏在菜单栏的图标里
    hidden: bool,
    /// 该换一个窗口了（frame::swap，只有 Wayland 要）
    anew: bool,
    /// 被别的窗口整个盖住了
    covered: bool,
    /// 刚换了配色、深浅
    dressed: bool,
    panel: Panel,
    cards: cards::Cards,
    mods: ModifiersState,
    mouse: (f32, f32),
    hits: Vec<([f32; 4], Hit)>,
    /// 键盘走到哪了（ring.rs）；要在那里点一下；滚完接着走；能滚的几块
    ring: Option<ring::Ring>,
    /// 读屏软件：报给它的门、画的时候记下的名字（reader.rs）
    reader: Option<reader::Reader>,
    names: Vec<reader::Name>,
    poke: bool,
    stepping: Option<ring::Next>,
    zones: Vec<ring::Zone>,
    /// 智能体面板的图里的，算在第几个后面
    lanes_at: Option<usize>,
    roster: roster::Roster,
    stats: Stats,
    frame_no: usize,
    last: Instant,
    started: Instant,
    bench_frames: usize,
    chat_rect: [f32; 4],
    /// 对话画在哪一块
    list_rect: [f32; 4],
    side_scroll: f32,
    /// 这一帧的滚动条；鼠标在哪根上
    rails: Vec<rail::Rail>,
    on_rail: Option<rail::Of>,
    brain: Brain,
    retries: u32,
    /// 断着的什么时候再连；好好的什么时候断的
    redial: Option<Instant>,
    cut: Option<Instant>,
    /// 换到同一台的另一个目录：接着用的那条连接；现在这条是不是这样换过来的、还没连上
    line: Option<Conn>,
    moved: bool,
    /// 什么时候连上的
    met: Option<Instant>,
    picked: bool,
    opened: OpenTiming,
    sent_at: Option<Instant>,
    stream_done_frames: usize,
    bench_ready: bool,
    dbg_poll_ms: f64,
    dbg_prep_ms: f64,
    dbg_text_ms: f64,
    /// 开着哪个目录；没有就是还没选
    place: Option<Place>,
    places: Places,
    /// 盖在对话上的一页：选目录、模型、文件改动
    page: Option<Page>,
    /// 设置盖着的那页（没有就是对话）；正在画被盖着的
    back: Option<Page>,
    behind: bool,
    /// 正在画被盖着的：它那几个输入框从几数起
    deep: usize,
    /// 正问着的（ask.rs 的弹窗）：要做哪件事、说的是哪一个
    asking: Option<(Hit, String)>,
    /// 上回报给输入法的光标位置；在 X11 上；上回在哪个框里打字
    ime_area: Cell<Option<[f32; 4]>>,
    x11: bool,
    /// 屏幕放大几倍；刚换了比例：画下一帧前把窗口挪进屏幕
    #[cfg(windows)]
    dpi: f64,
    #[cfg(windows)]
    crossed: bool,
    typing_at: (bool, Option<usize>),
    /// 设置上次停在哪页
    tab: settings::Tab,
    tabs: settings::Last,
    /// 自带的工具点开着哪几类（一类一位）
    kinds: u8,
    /// 说明展开着的那个工具
    unfolded: String,
    side: Side,
    words: find::Words,
    find: find::Find,
    /// 给子智能体补的那句、正在那里打字
    tell: Composer,
    telling: bool,
    /// 页上没有输入框时打的字落在这里，不要
    sink: Composer,
    web: web::Web,
    pictures: Pictures,
    quiz: quiz::Quiz,
    /// 「新建会话」的卡片上挑的模型；没挑就是默认的
    fresh: Option<String>,
    /// 放大看着哪张图
    viewing: Option<String>,
    /// 放大看的长截图是哪张、滚到哪了
    viewed: (String, f32),
    focused: bool,
    /// 上一次有人动鼠标、键盘
    stirred: Instant,
    /// 没配模型时自己打开过设置页了
    asked_model: bool,
    /// 命令行里要自动打开 / 发的，只管头一个目录
    autos: bool,
    /// 这段会话里展开着的工具、思考；点开时还在想、没记下的（opened.rs）
    open: HashSet<String>,
    unnoted: Vec<String>,
    hold: Hold,
    /// 连着点了几下：时刻、哪里、几下
    clicks: (Instant, (f32, f32), u32),
    /// 按住了标题行的哪儿：挪开几个像素才算拖窗口（frame.rs）
    grab: Option<(f32, f32)>,
    /// 从什么时候起按着 ⌘ 没按别的：过一会儿会话旁边显示数字
    held: Option<Instant>,
    toast: Option<(String, Instant)>,
    /// 到这时候醒来重画一次
    wake_at: Option<Instant>,
    /// 什么时候存一次草稿、按了发送还发不了的那句（kept.rs）
    keep_at: Option<Instant>,
    mine: kept::Mine,
    eager: Vec<kept::Eager>,
    /// 立体图标（shapes.rs）；在干什么那一条（doing.rs）
    shapes: shapes::Shapes,
    strip: doing::Strip,
    /// 对话里标着在等你的几步（brain 的 asks）
    asks: Vec<(String, &'static str)>,
    /// 立体图标在动：什么时候再画一遍、这一遍不用重摆；上一帧各层从哪开始、3D 总览在哪
    spin_at: Option<Instant>,
    spinning: bool,
    laid: Option<(Vec<usize>, Option<[f32; 4]>)>,
    cursor: CursorIcon,
    menu: Option<menus::Menu>,
    /// 最近的目录里不在了的（弹那个菜单时去看）
    gone: Vec<String>,
    popup: Option<context::Popup>,
    /// 正在改历史第几条、改之前输入框里的草稿和挂着的附件
    editing: Option<(usize, String, Vec<Attachment>)>,
    over_msg: Option<usize>,
    /// 鼠标下面的图标是什么、在哪；停在上面多久了（signs.rs）
    tip: Option<(String, [f32; 4])>,
    tipping: Option<(String, [f32; 4], Instant)>,
    /// 正拖着文件在窗口上
    dropping: bool,
    /// 正在给那头装 edith：到哪一步了
    setup: Option<String>,
    /// 这次开着时替哪几台装过
    installed: HashSet<Option<String>>,
    /// 上次替哪台看有没有新的 edith、什么时候
    upgraded: HashMap<Option<String>, Instant>,
    /// 哪台的助手什么时候看过新版
    refreshed: HashMap<Option<String>, (Instant, bool)>,
    /// 客户端的新版本：点了就换上重开，没点就退出时换
    update: update::Step,
    updater: Option<std::sync::mpsc::Sender<update::Ask>>,
    relaunch: bool,
    /// 要退出（换上新版再开、不用再问了）
    quits: Option<(bool, bool)>,
}

struct App {
    o: Opts,
    proxy: EventLoopProxy<(u32, UserEvent)>,
    windows: Vec<State>,
    /// 开过几个
    opened: u32,
    fleet: Rc<RefCell<fleet::Fleet>>,
    /// 有动静、还不知道该不该叫的：哪台、哪段（news.rs）
    news: Vec<(Option<String>, board::News)>,
    left: news::Left,
    tray: tray::Tray,
    #[cfg(target_os = "macos")]
    bar: topbar::Bar,
    /// 往窗口里拖的文件
    #[cfg(target_os = "linux")]
    drops: Option<drops::Drops>,
    /// 再点开时叫的是这个：记在哪个目录
    one: Option<PathBuf>,
    /// 正问着要不要退
    asks_quit: bool,
    /// 没人点、自己换新版的（update.rs）
    unasked: bool,
}

/// 窗口的图标（Windows 用程序里带着的，frame::badge；macOS 用 .app 里的）
#[cfg(target_os = "linux")]
fn icon() -> Option<winit::window::Icon> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(&include_bytes!("../assets/icon-256.png")[..])).read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    winit::window::Icon::from_rgba(rgba, info.width, info.height).ok()
}

/// 给远程 shell 的一个词；开头的 ~/ 留给它展开
fn quoted(word: &str) -> String {
    let quote = |w: &str| format!("'{}'", w.replace('\'', r"'\''"));
    match word.strip_prefix("~/") {
        Some(rest) => format!("~/{}", quote(rest)),
        None if word == "~" => word.to_string(),
        None => quote(word),
    }
}

/// 起连接的命令。--stdio 写在 attach 前面：老的 edith 不认识会直接报错，写在后面会被它当成一句话发出去
fn command_of(o: &Opts, place: &Place) -> (String, Vec<String>, Vec<(String, String)>) {
    edith_command(o, place, &["--stdio", "attach", &place.dir])
}

/// 过一会儿说一声
fn later(wait: Duration, event: UserEvent, proxy: &Post) {
    let p = proxy.clone();
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        let _ = p.send_event(event);
    });
}

/// 在那台上跑 edith
fn edith_command(o: &Opts, place: &Place, args: &[&str]) -> (String, Vec<String>, Vec<(String, String)>) {
    match &place.host {
        Some(host) => {
            let (ssh, args) = install::ssh(host, &machines::shell(host).edith(o.home.as_deref(), o.edith.as_deref(), args));
            (ssh, args, Vec::new())
        }
        None => {
            let edith = o.edith.clone().unwrap_or_else(|| install::local().map_or("edith".into(), |p| p.to_string_lossy().into_owned()));
            let (edith, args, mut envs) = shell::wrap(edith, args.iter().map(|a| a.to_string()).collect());
            envs.extend(o.home.iter().map(|h| ("EDITH_HOME".to_string(), h.clone())));
            (edith, args, envs)
        }
    }
}

/// 本机的目录：~ 展开、相对的补全
fn local(dir: &str) -> Place {
    let home = std::env::home_dir().unwrap_or_default();
    let path = match dir.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if dir == "~" => home,
        None => std::path::absolute(dir).unwrap_or_else(|_| dir.into()),
    };
    Place { host: None, dir: path.to_string_lossy().into_owned() }
}

/// 在访达 / 资源管理器里指出这个文件（不直接打开：路径可能是别人的话里带来的）
fn reveal(path: &str) {
    let path = std::path::Path::new(path);
    let command = if cfg!(target_os = "macos") {
        let mut c = net::command("open");
        c.arg("-R").arg(path);
        c
    } else if cfg!(windows) {
        let mut c = net::command("explorer");
        c.arg(format!("/select,{}", path.display()));
        c
    } else {
        let mut c = net::command("xdg-open");
        c.arg(path.parent().unwrap_or(path));
        c
    };
    launch(command, &path.display().to_string());
}

/// 起一个外面的程序，不等它做完；它结束时收掉（Unix 上没人收的会一直挂在进程表里）
fn launch(mut command: std::process::Command, what: &str) {
    match net::spawn(&mut command) {
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => eprintln!("打不开 {what}：{e}"),
    }
}

/// 在系统的浏览器里打开；只认网址（模型写的别的地址不碰）
fn open_url(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    open_with_system(url);
}

/// 用系统认的程序打开：网址、opener.rs 认可的文件
fn open_with_system(what: &str) {
    // 测试用：换个程序开（EDITH_OPEN），不动用户的浏览器
    let given = std::env::var("EDITH_OPEN").unwrap_or_default();
    #[cfg(windows)]
    if given.is_empty() {
        // 目录末尾带上斜杠：旁边有同名的 .exe 时不会当成它
        let dir = !what.contains("://") && !what.ends_with('\\') && std::path::Path::new(what).is_dir();
        return here::shell(&format!("{what}{}", if dir { "\\" } else { "" }), "", "");
    }
    let program = if !given.is_empty() { &given } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let mut command = net::command(program);
    command.arg(what);
    launch(command, what);
}

/// 用写字的程序打开（脚本这类，照平时的打开会跑起来）
fn edit_with_system(path: &str) {
    let given = std::env::var("EDITH_OPEN").unwrap_or_default();
    let (program, args): (&str, &[&str]) = if !given.is_empty() {
        (&given, &["-t"])
    } else if cfg!(windows) {
        ("notepad", &[])
    } else {
        ("open", &["-t"])
    };
    let mut command = net::command(program);
    command.args(args).arg(path);
    launch(command, path);
}

/// 输入框上面的一个附件
struct Chip {
    name: String,
    done: f32,
    /// 图：路径、画多大
    pic: Option<(String, f32, f32)>,
    r: [f32; 4],
}

/// 输入框（多宽）右边给按钮留多宽：语音、停下、发送，语音开着时还有音波（正在装语音时是装到哪了）
fn keys_w(box_w: f32, stop: bool, on: bool) -> f32 {
    KEY * 2.0 + 25.0 + if stop { KEY + 6.0 } else { 0.0 } + if on { wave_w(box_w) + 14.0 } else { 0.0 }
}

/// 音波图占多宽：窄窗口里短一点
fn wave_w(box_w: f32) -> f32 {
    (box_w * 0.25).min(dictate::WAVE)
}

fn inside(r: [f32; 4], x: f32, y: f32) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

/// 要批准的那段话按宽度折行（粗算：汉字一个字宽、别的半个多一点）
fn wrap(text: &str, size: f32, width: f32) -> Vec<String> {
    let wide = |c: char| if c.is_ascii() { size * 0.62 } else { size };
    let mut out = Vec::new();
    for line in text.lines() {
        let (mut cur, mut w) = (String::new(), 0.0);
        for c in line.chars() {
            let cw = wide(c);
            // 空格留在行尾：不让下一行空一格开头
            if w + cw > width && !cur.is_empty() && c != ' ' {
                // 英文单词不劈开：连同前半截挪到下一行（太长的一串照劈）
                let whole = |c: char| c.is_ascii() && c != ' ';
                let ends = |c: char| "，。、；：？！）」』》”…".contains(c);
                let at = match () {
                    _ if whole(c) => cur.trim_end_matches(whole).len(),
                    // 标点不放在行首：带上前面那个字
                    _ if ends(c) => cur.trim_end_matches(ends).char_indices().next_back().map_or(cur.len(), |l| l.0),
                    _ => cur.len(),
                };
                let rest = if at * 2 > cur.len() { cur.split_off(at) } else { String::new() };
                out.push(std::mem::replace(&mut cur, rest));
                w = cur.chars().map(wide).sum();
            }
            cur.push(c);
            w += cw;
        }
        out.push(cur);
    }
    out
}

impl State {
    /// 鼠标在不在这一块上
    fn over(&self, r: [f32; 4]) -> bool {
        inside(r, self.mouse.0, self.mouse.1)
    }

    fn scale(&self) -> f32 {
        // EDITH_SCALE：当成别的倍数的屏幕，看样子用
        static AS: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
        let own = *AS.get_or_init(|| std::env::var("EDITH_SCALE").ok()?.parse().ok());
        own.unwrap_or(self.window.scale_factor() as f32) * self.zoom
    }

    fn logical(&self) -> (f32, f32) {
        let s = self.scale();
        (self.gpu.config.width as f32 / s, (self.gpu.config.height - self.sunk) as f32 / s)
    }

    // ---------------- 连接 ----------------

    fn connect(&mut self, o: &Opts, proxy: &Post) {
        let p = proxy.clone();
        let wake = move || {
            let _ = p.send_event(UserEvent::Wake);
        };
        let Some(place) = &self.place else { return };
        if place.host.is_none() && o.edith.is_none() {
            install::seed();
        }
        let ((program, args, envs), far) = (command_of(o, place), place.host.is_some());
        let label = place.host.clone().unwrap_or_else(|| "本机".into());
        if matches!(o.bench.as_deref(), Some("scroll" | "scrollslow" | "jump" | "resize")) {
            self.brain.page = usize::MAX; // 量的是整段会话
        }
        self.moved = self.line.is_some();
        self.redial = None;
        self.brain.attach(match self.line.take() {
            Some(line) => Ok(line.go(&place.dir)),
            None => Conn::spawn(&program, &args, &envs, label, wake).map(|c| if far { c.watched() } else { c }),
        });
        self.aide.watched_by(self.brain.watch());
        self.install_if_missing(o, proxy);
    }

    /// 那头没有能用的 edith：装一个再连。命令行点名了用哪个的不替它装；装过还不行的不再装
    fn install_if_missing(&mut self, o: &Opts, proxy: &Post) {
        let Some(place) = self.place.as_ref().filter(|_| self.brain.missing && o.edith.is_none()) else { return };
        if self.setup.is_none() && self.installed.insert(place.host.clone()) {
            self.setup = Some("正在看那边有没有 edith…".into());
            self.install(place.host.clone(), install::Want::Install, proxy);
        }
    }

    /// 每小时看一次有没有新版：刚连上远程时先不忙，过一会儿再登录过去看（有的服务器半分钟里登录多了就挡）
    pub fn settled(&self) -> bool {
        let near = self.place.as_ref().is_none_or(|p| p.host.is_none());
        near || self.met.is_some_and(|t| t.elapsed() >= SETTLE)
    }

    /// 每台一小时看一次：有更新的 edith 就装上（窗口能一直开着，不能只在头一次连上时看）。开发时编的客户端不替人升级，除非给了包
    fn keep_new(&mut self, o: &Opts, proxy: &Post) {
        let ours = update::TAG.is_some() || std::env::var_os("EDITH_PACKAGES").is_some();
        let Some(place) = self.place.as_ref().filter(|_| ours && o.edith.is_none() && self.settled()) else { return };
        if self.upgraded.get(&place.host).is_none_or(|t| t.elapsed() > UPGRADE_EVERY) {
            let host = place.host.clone();
            self.upgraded.insert(host.clone(), Instant::now());
            self.install(host, install::Want::Upgrade, proxy);
            // 什么动静都没有的时候也到点再看
            later(UPGRADE_EVERY, UserEvent::Wake, proxy);
        }
    }

    fn install(&self, host: Option<String>, want: install::Want, proxy: &Post) {
        let (p, cache) = (proxy.clone(), self.places.dir().join("packages"));
        std::thread::spawn(move || {
            let say = |text| {
                if want == install::Want::Install {
                    let _ = p.send_event(UserEvent::Setup(text));
                }
            };
            let done = install::ensure(host.as_deref(), want, &cache, &say);
            let _ = p.send_event(UserEvent::Installed(host, want, done));
        });
    }

    fn installed(&mut self, host: Option<String>, want: install::Want, done: Result<Option<String>, String>, o: &Opts, proxy: &Post) {
        let here = self.place.as_ref().is_some_and(|p| p.host == host);
        if want == install::Want::Install {
            if !here {
                return; // 等的时候换到别处去了
            }
            self.setup = None;
            match done {
                _ if self.brain.has_conn() => {}
                Ok(_) => self.connect(o, proxy),
                Err(e) => self.brain.status = e,
            }
            return;
        }
        if matches!(done, Ok(Some(_))) {
            // 旧的可能管不到放在旁边的后台程序，或者下到一半卡住了：用新的再看一次
            self.refreshed.remove(&host);
            if here {
                self.aide.look_again();
            }
        }
        match done {
            // 正在跑的那个手上没活时自己退，退了就重连，起的是新的
            Ok(Some(tag)) if here => self.say(format!("edith 升级到 {tag} 了，等它闲下来换上")),
            Ok(_) => {}
            Err(e) => eprintln!("升级 {} 的 edith 没成功：{e}", host.as_deref().unwrap_or("本机")),
        }
    }

    /// 选好了一个目录：打开它；在带会话的，看看要带什么
    fn choose_place(&mut self, place: Place, o: &Opts, proxy: &Post) {
        if self.give_note().is_some() { self.give_to(place, o) } else { self.head_to(place, o, proxy) }
    }

    /// 要去的还是这里，只是断着：这就再连，开着的对话、没存上的都留着
    pub fn stays(&self, to: Option<&Place>) -> bool {
        to.is_some() && to == self.place.as_ref() && !self.brain.has_conn()
    }

    /// 换过去；要丢东西的先问
    fn head_to(&mut self, place: Place, o: &Opts, proxy: &Post) {
        if !self.parts(ask::Exit::To(place.clone(), None)) {
            self.go_to(place, o, proxy);
        }
    }

    /// 菜单里点了的，剩下要做的
    fn follow_menu(&mut self, after: machines::After, o: &Opts, proxy: &Post) {
        match after {
            machines::After::Nothing => {}
            machines::After::Files => self.pick_files(proxy),
            machines::After::Browse => self.browse(proxy),
            machines::After::Add(id) => self.pick_more(id, proxy),
            machines::After::Go(Some(place)) => self.head_to(place, o, proxy),
            machines::After::Go(None) => self.go_to(None, o, proxy),
            machines::After::Carry => _ = self.press_bring(Hit::Carry, o),
        }
    }

    /// 换到另一个目录：断开这边的，从头来。没给的是哪也不在了：回到选目录那页
    fn go_to(&mut self, place: impl Into<Option<Place>>, o: &Opts, proxy: &Post) {
        let place = place.into();
        if self.stays(place.as_ref()) {
            (self.menu, self.page, self.back, self.retries) = (None, None, None, 0);
            return self.connect(o, proxy);
        }
        self.put_back_said();
        self.park();
        self.wanted = None;
        self.leave_player(false);
        // 同一台机器上助手还是那个：跟它说了一半的留着
        let (from, to) = (self.place.as_ref().map(|p| p.host.clone()), place.as_ref().map(|p| p.host.clone()));
        let same = from.is_some() && from == to;
        let kept = same.then(|| self.unsaid());
        let fetch = self.brain.fetch.take_if(|_| same);
        let (owes, left) = (self.owes(), self.brain.undone());
        let (waits, fetching) = (!self.eager.is_empty() || !self.brain.unsent().is_empty() || !same && self.aide.unsent().is_ok(), self.brain.fetch.is_some());
        if !same {
            self.leave_words();
            self.park_aide();
        }
        // 列表先接着用，那边的到了再换上，不闪一下
        let (here, rows) = (self.here(), if owes { self.brain.summaries.clone() } else { Vec::new() });
        let (mut lists, mut board) = (self.brain.hand_lists(here), std::mem::take(&mut self.aide.board));
        let shells = self.aide.terminals.iter().filter(|t| t["conversationID"] == "").cloned().collect();
        self.drop_aide(same);
        let mut old = std::mem::replace(&mut self.brain, Brain::new());
        self.brain.take_fetch(fetch);
        if owes || !same && !left.is_empty() {
            old.summaries = rows;
            self.leave_behind(old, left);
        } else if same {
            (self.line, self.brain.tow) = (old.leave(), left);
        }
        if let Some((draft, files)) = kept {
            (self.aide.draft, self.brain.aside) = (draft, files);
        } else if self.alone.is_none() {
            let mut fleet = self.fleet.borrow_mut();
            if let Some(from) = from {
                fleet.keep(from.as_deref(), lists, board, shells);
            }
            self.aide.terminals = to.as_ref().map_or_else(Vec::new, |to| fleet.shells(to.as_deref()));
            (lists, board) = to.map_or_else(Default::default, |to| fleet.take(to.as_deref()));
        }
        self.aide.board = board;
        if let Some(to) = &place {
            self.brain.take_lists(lists, &to.dir);
            // 那里做完了还没看的，过去了也还标着
            let done = &self.aide.board.finished;
            self.brain.unseen = self.brain.summaries.iter().filter(|s| done.contains(&s.id.to_lowercase())).map(|s| s.id.clone()).collect();
        }
        self.chat.clear();
        self.open.clear();
        (self.menu, self.setup) = (None, None);
        (self.retries, self.picked, self.autos, self.page, self.back, self.side_scroll) = (0, false, false, None, None, 0.0);
        (self.viewing, self.asked_model) = (None, false);
        self.side.leave();
        self.side.search.take();
        self.close_find();
        self.pictures.clear();
        self.place = place;
        self.unpark();
        if self.place.is_none() {
            self.pick_place();
        }
        // 走开时留在后面做着的：在这里接着，它那条线也接着用
        let back: Vec<_> = self.fleet.borrow_mut().hauls.extract_if(.., |h| self.takes(h)).collect();
        for mut h in back {
            self.line = self.line.take().or_else(|| h.brain.leave());
            self.take_up(h);
        }
        self.connect(o, proxy);
        match (waits, fetching) {
            (true, false) => self.say("没发出去的，在后面接着发".into()),
            (false, true) => self.say("没取完的，在后面接着取".into()),
            (true, true) => self.say("没做完的，在后面接着做".into()),
            _ => {}
        }
    }

    /// 系统的选文件夹窗口：在主线程起、在别的线程等（在事件处理里等会把窗口的事件卡死）
    fn browse(&self, proxy: &Post) {
        let mut dialog = rfd::AsyncFileDialog::new().set_title("选一个目录").set_parent(&*self.window);
        if let Some(p) = self.place.as_ref().filter(|p| p.host.is_none()) {
            dialog = dialog.set_directory(&p.dir);
        }
        let (picked, proxy) = (dialog.pick_folder(), proxy.clone());
        std::thread::spawn(move || {
            if let Some(dir) = pollster::block_on(picked) {
                let _ = proxy.send_event(UserEvent::Picked(dir.path().to_string_lossy().into_owned()));
            }
        });
    }

    /// 选私钥文件
    fn pick_key(&self, proxy: &Post) {
        let ssh = std::env::home_dir().unwrap_or_default().join(".ssh");
        let dialog = rfd::AsyncFileDialog::new().set_title("选私钥文件").set_parent(&*self.window).set_directory(ssh);
        let (picked, proxy) = (dialog.pick_file(), proxy.clone());
        std::thread::spawn(move || {
            if let Some(file) = pollster::block_on(picked) {
                let _ = proxy.send_event(UserEvent::Picked(file.path().to_string_lossy().into_owned()));
            }
        });
    }

    /// 选一个打好的插件包
    fn pick_package(&self, proxy: &Post) {
        let dialog = rfd::AsyncFileDialog::new().set_title("选一个插件包").set_parent(&*self.window).add_filter("插件", &["zip", "fridayplugin"]);
        let (picked, proxy) = (dialog.pick_file(), proxy.clone());
        std::thread::spawn(move || {
            if let Some(file) = pollster::block_on(picked) {
                let _ = proxy.send_event(UserEvent::Picked(file.path().to_string_lossy().into_owned()));
            }
        });
    }

    /// 系统的选文件窗口（可以选几个）
    fn pick_files(&self, proxy: &Post) {
        let mut dialog = rfd::AsyncFileDialog::new().set_title("选要附上的文件").set_parent(&*self.window);
        if let Some(p) = self.place.as_ref().filter(|p| p.host.is_none()) {
            dialog = dialog.set_directory(&p.dir);
        }
        let (picked, proxy) = (dialog.pick_files(), proxy.clone());
        std::thread::spawn(move || {
            if let Some(files) = pollster::block_on(picked) {
                let _ = proxy.send_event(UserEvent::Files(files.iter().map(|f| f.path().to_path_buf()).collect()));
            }
        });
    }

    fn attach(&mut self, files: Vec<PathBuf>) {
        let here = self.place.as_ref().is_some_and(|p| p.host.is_none());
        for path in files {
            // iPhone 的 HEIC 照片：那边多半认不了，在这里转成 JPG 再传
            if !here && cfg!(target_os = "macos") && pictures::foreign_name(&path.to_string_lossy()) {
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let name = path.with_extension("jpg").file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let _ = proxy.send_event(UserEvent::Photo(name, std::fs::read(&path).ok().and_then(|b| pictures::to_jpeg(&b))));
                });
                continue;
            }
            self.take_file(|brain| brain.attach_file(path, here));
        }
    }

    /// 加一个附件：开着助手那页就算跟它说的那句的
    fn take_file(&mut self, add: impl FnOnce(&mut Brain) -> Result<(), String>) {
        let b = &mut self.brain;
        let aide = self.page.as_ref().is_some_and(|p| matches!(p.kind, pages::Kind::Aide));
        if aide {
            std::mem::swap(&mut b.files, &mut b.aside);
        }
        let done = add(b);
        if aide {
            std::mem::swap(&mut b.files, &mut b.aside);
        }
        if let Err(e) = done {
            self.say(e);
        }
    }

    /// 粘贴来的、转好的
    fn take_bytes(&mut self, name: &str, bytes: Result<Vec<u8>, String>) {
        let dir = self.places.dir().join("pasted");
        self.take_file(|brain| bytes.and_then(|bytes| brain.attach_bytes(name, bytes, &dir)));
    }

    /// 现在的输入框收不收附件：会话的、助手的收
    fn takes_files(&self) -> bool {
        self.asking.is_none() && self.page.as_ref().is_none_or(|p| matches!(p.kind, pages::Kind::Aide))
    }

    /// 粘贴：复制的文件、图片当附件，太长的字也是（plain：就要字），别的当字
    fn paste(&mut self, plain: bool) {
        self.drop_ring();
        self.leave_file();
        let field = self.page.is_some() || self.focus_id().is_some() || self.card_full();
        let single = field && self.field().wide.is_none();
        let field_only = field && (single || !self.takes_files());
        let files = held().is_none().then(board).and_then(Result::ok);
        if let Some(mut board) = files
            && !field_only
        {
            if let Ok(files) = board.get().file_list()
                && !files.is_empty()
            {
                return self.attach(files);
            }
            // 表格之类复制出来又有字又有图：要字
            if board.get_text().is_err()
                && let Ok(image) = board.get_image()
            {
                let bytes = gfx::png(&image.bytes, image.width as u32, image.height as u32);
                return self.take_bytes("粘贴的图片.png", bytes);
            }
        }
        let Some(t) = copied() else { return };
        let t = t.replace("\r\n", "\n");
        // 整段塞进对话的话，以后每一轮都要重新发一遍；当附件，它自己挑着读
        if !plain && !field_only && t.chars().nth(LONG).is_some() && self.brain.modern() && self.brain.connected() {
            let combo = if cfg!(target_os = "macos") { "⇧⌘V" } else { "Ctrl+Shift+V" };
            self.say(format!("太长了，当附件带上（{combo} 贴成文字）"));
            return self.take_bytes("粘贴的文字.txt", Ok(t.into_bytes()));
        }
        self.field().insert(if single { t.lines().next().unwrap_or("") } else { &t });
    }

    fn copy(&mut self, text: String) {
        if let Some(mut held) = held() {
            println!("复制：{text:?}");
            *held = text;
            return self.say("已复制".into());
        }
        let done = board().and_then(|mut c| c.set_text(text));
        self.say(match done {
            Ok(()) => "已复制".into(),
            Err(e) => format!("复制不了：{e}"),
        });
    }

    /// 放大看的那张原样放进剪贴板
    pub fn copy_picture(&mut self) {
        let Some((w, h, pixels)) = self.pictures.raw() else { return self.say("还没读到".into()) };
        if held().is_some() {
            println!("复制图片：{w}×{h}");
            return self.say("已复制".into());
        }
        let image = arboard::ImageData { width: w as usize, height: h as usize, bytes: pixels.into() };
        let done = board().and_then(|mut c| c.set_image(image));
        self.say(match done {
            Ok(()) => "已复制".into(),
            Err(e) => format!("复制不了：{e}"),
        });
    }

    fn say(&mut self, text: String) {
        // 长的多留一会儿，来得及读
        let ms = (text.chars().count() as u64 * 130).clamp(1400, 6000);
        self.toast = Some((text, Instant::now() + Duration::from_millis(ms)));
    }

    /// 收大脑说的，对话跟着变
    fn poll(&mut self, o: &Opts, proxy: &Post) {
        let t = Instant::now();
        let was = self.brain.connected();
        // 用着用着断了（断网、大脑换了新版本）：自己重连，越隔越久；只是没网、没回应的一直试下去。一开始就连不上的不重试，点状态那行再连
        let closed = self.brain.poll();
        if std::mem::take(&mut self.brain.silent) {
            self.aide.cut(); // 同一台机器：它那条也没了
        }
        let known = || install::passing(&self.brain.why) && self.place.as_ref().and_then(|p| p.host.as_ref()).is_some_and(|h| machines::known(h));
        if closed && !was && std::mem::take(&mut self.moved) {
            self.connect(o, proxy); // 接着用的那条早断了：正经连一次
        } else if closed && (self.retries < 8 || install::passing(&self.brain.why)) && (was || self.retries > 0 || known()) {
            if was {
                self.cut = Some(t);
                later(install::BLINK, UserEvent::Wake, proxy);
            } else {
                self.brain.status += "。过一会儿自己再连";
            }
            self.retry_later(proxy);
        } else if self.brain.missing {
            self.install_if_missing(o, proxy);
        } else if self.brain.connected() {
            self.retries = 0;
            if !was {
                (self.met, self.moved) = (Some(Instant::now()), false);
                if self.brain.doubt.is_some() {
                    later(brain::FADE, UserEvent::Wake, proxy);
                }
                if self.place.as_ref().is_some_and(|p| p.host.is_some()) {
                    later(SETTLE, UserEvent::Wake, proxy);
                }
                self.pictures.retry();
                self.look_page();
            }
            if !was && let Some(place) = &self.place {
                self.places.opened(place);
                if let Some(host) = &place.host {
                    machines::met(host);
                }
            }
            self.keep_new(o, proxy);
        }
        self.follow_aide(o);
        self.follow_dictation(o);
        self.follow_fitting(o);
        self.follow_tow();
        self.follow_eager();
        self.follow_reading(o);
        self.follow_brain();
        if let Some((id, offer)) = self.brain.parted.take() {
            offer.into_iter().for_each(|text| self.kept.borrow_mut().close(&id, &text));
            self.open(&id);
            self.say("另开了一段，原来那段还在".into());
        }
        if let Some(timed) = self.brain.timed.take() {
            self.aide.looping = Some(timed);
        }
        for id in std::mem::take(&mut self.brain.lost) {
            self.kept.borrow_mut().unstart(&id);
        }
        if let Some(why) = self.brain.refused.take() {
            self.say(why);
        }
        self.put_back_said();
        for (id, (text, files)) in std::mem::take(&mut self.brain.unsaid) {
            self.kept.borrow_mut().add(&id, &text, files);
        }
        // 点的是哪段早知道了，不用等列表
        if (self.brain.listed || self.brain.connected() && self.to_open().is_some()) && !self.picked && (o.attach.is_empty() || o.ssh.is_none() || self.brain.modern()) {
            // 先打开再算数：等的时候打的字跟着过去
            let opens = self.to_open();
            if let Some(id) = &opens {
                self.open(id);
            }
            (self.picked, self.wanted) = (true, None);
            let list = &self.brain.summaries;
            if opens.is_some() {
                return;
            }
            let pick = match &o.open {
                _ if !self.autos => None,
                Some(q) => list.iter().find(|s| s.title.contains(q.as_str())),
                None if o.bench.is_some() => list.first(),
                None => None,
            };
            match pick.map(|s| s.id.clone()) {
                Some(id) => {
                    self.open(&id);
                    self.attach(o.attach.clone());
                }
                None if o.bench.is_none() && self.autos => {
                    self.attach(o.attach.clone());
                    if let Some(t) = o.send.clone() {
                        self.send(t); // 没指定会话：开新对话发
                    }
                }
                None => {}
            }
        }
        self.sync_chat();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if ms > 2.0 && std::env::var("EDITH_DEBUGCHAT").is_ok() {
            eprintln!("收事件 {ms:.1} ms");
        }
    }

    fn retry_later(&mut self, proxy: &Post) {
        self.retries += 1;
        let wait = Duration::from_secs((1 << (self.retries - 1).min(6)).min(60));
        // 一连就被挡：别追着连
        let wait = if self.retries > 1 && install::turned_away(&self.brain.why) { wait.max(install::LATER) } else { wait };
        self.redial = Some(Instant::now() + wait);
        later(wait, UserEvent::Reconnect, proxy);
    }

    /// 让画着的对话和会话一致：共同的开头只换内容变了的，后面的去掉重建
    fn sync_chat(&mut self) {
        if self.aide.shown {
            return; // 画着的是助手的，回来时再补
        }
        let asks = self.brain.asks();
        if asks != self.asks {
            self.asks.clone_from(&asks);
            self.brain.changed = self.brain.changed.max(Changed::Live);
        }
        let changed = std::mem::take(&mut self.brain.changed);
        if changed == Changed::No {
            return;
        }
        if changed == Changed::Reset {
            self.chat.clear();
            self.open.clear();
            self.unnoted.clear();
        }
        self.open_again();
        let how = brain::How { open: &self.open, full: self.kept.borrow().full(), asks };
        let t = Instant::now();
        let live = self.brain.generating();
        let (msgs, from) = self.brain.messages();
        let rows = self.brain.rows();
        // 前面补上的一批：画着的不动
        let older = self.chat.msg_ids().first().and_then(|id| msgs.iter().position(|m| m.id == *id)).unwrap_or(0);
        if older > 0 {
            self.chat.prepend_messages((0..older).map(|i| brain::view(msgs[i], &rows[i], false, &how)).collect());
        }
        let same = self.chat.msg_ids().iter().zip(&msgs).take_while(|(a, m)| **a == m.id).count();
        self.chat.truncate_messages(same);
        for (i, m) in msgs.iter().enumerate() {
            let writing = live && i + 1 == msgs.len();
            if i < same && i < from && changed <= Changed::Older && i + 1 < msgs.len() && rows[i].is_empty() {
                continue;
            }
            let view = brain::view(m, &rows[i], writing, &how);
            if i >= same {
                self.chat.push_message(view, writing);
            } else {
                self.chat.update_message(i, view, writing);
            }
        }
        if !live {
            self.chat.settle();
        }
        if changed == Changed::All && self.opened.full_ms.is_none() {
            self.opened.build_ms = t.elapsed().as_secs_f64() * 1000.0;
        }
    }

    fn open(&mut self, id: &str) {
        self.menu = None;
        self.park();
        self.close_find();
        self.opened = OpenTiming { req: Some(Instant::now()), ..Default::default() };
        self.brain.open(id);
        self.unpark();
    }

    fn new_conversation(&mut self) {
        (self.page, self.back, self.menu) = (None, None, None);
        self.park();
        self.close_find();
        self.brain.new_conversation();
        self.unpark();
    }

    /// 发一句；断着的排着，附件没传完的先收着，能发了自己发
    fn send(&mut self, text: String) {
        self.send_as(text, false);
    }

    /// later：正在干就排在这一轮后面
    fn send_as(&mut self, text: String, later: bool) {
        self.drop_dictation();
        if self.hold_on(&text, later) {
            return;
        }
        // 正等着你批准：打的是「可以」「不行」，就是点了那个按钮。别的话照常发，大脑先看话、这件先不做
        let over = self.brain.asking().is_some_and(|a| self.quiz.over == Some(a.card));
        if over && !later && self.editing.is_none() && self.brain.files.is_empty() && let Some(decision) = quiz::nod(&text) {
            self.composer.take();
            self.done_with(&self.draft_key());
            return self.brain.answer(decision);
        }
        // 正在问你：打的字是这一题的回答（带着附件的、改以前的话照常发）
        if self.brain.questioned().is_some_and(|q| q.secret.is_none()) && self.brain.asking().is_none() && self.editing.is_none() && self.brain.files.is_empty() {
            if !text.trim().is_empty() {
                self.composer.take();
                self.answer_typed(&text);
            }
            return;
        }
        if self.editing.is_none() && loops::is_loop(&text) {
            return self.send_loop(text);
        }
        let key = self.draft_key();
        let sent = match self.editing.as_ref().map(|e| e.0) {
            Some(at) => self.brain.resend(at, text),
            None => self.brain.send(text, later),
        };
        if !sent {
            return;
        }
        self.composer.take();
        self.done_with(&key);
        // 改的那句发出去了：之前的草稿、附件还回来
        if let Some((_, draft, held)) = self.editing.take() {
            self.brain.files = held;
            self.composer.set(&draft);
        }
        self.chat.at_bottom = true;
        self.sent_at = Some(Instant::now());
    }

    /// 改以前说的一句：放进输入框，发出去时从那里分开
    fn edit(&mut self, at: usize) {
        let (msgs, _) = self.brain.messages();
        let Some((text, files)) = msgs.iter().find(|m| m.index == Some(at)).map(|m| (m.text().to_string(), m.files.clone())) else { return };
        if self.brain.files.iter().any(|f| f.path.is_none()) {
            return self.say("附件还没传完".into());
        }
        let (draft, held) = match self.editing.take() {
            Some((_, draft, held)) => (draft, held),
            None => (self.composer.text.clone(), std::mem::take(&mut self.brain.files)),
        };
        self.editing = Some((at, draft, held));
        self.brain.hold_files(files);
        self.chat.sel = None;
        self.composer.set(&text);
    }

    fn cancel_edit(&mut self) {
        if let Some((_, draft, held)) = self.editing.take() {
            self.composer.set(&draft);
            self.brain.files = held;
        }
    }

    // ---------------- 界面 ----------------

    /// 加号菜单里第 i 项是什么：权限或模式里的第几个（附件和两个小标题是 None）
    fn plus(&self, i: usize) -> Option<(Pref, usize)> {
        let modes = MODES.len();
        match i {
            2.. if i < 2 + modes => Some((Pref::Mode, i - 2)),
            _ => i.checked_sub(3 + modes).map(|i| (Pref::Team, i)),
        }
    }

    /// 菜单里第 i 项打着勾
    fn ticked(&self, pref: Pref, i: usize, now: usize) -> bool {
        match pref {
            Pref::Plus => self.plus(i).is_some_and(|(pref, at)| self.choices(pref).1 == at),
            _ => i == now,
        }
    }

    /// 菜单里有哪些、现在选的是第几个
    pub fn choices(&self, pref: Pref) -> (Vec<Choice>, usize) {
        let fixed = |all: &[(&str, &str, &str)]| all.iter().map(|(v, l, d)| (v.to_string(), l.to_string(), d.to_string())).collect::<Vec<Choice>>();
        let prefs = self.brain.conv.as_ref().map(|c| c.prefs.clone()).unwrap_or_default();
        let model = self.brain.model();
        let (list, now) = match pref {
            Pref::Mode => (
                fixed(&MODES),
                // 没打开会话、还没报来：说了话会按默认的
                if prefs.mode.is_empty() { self.brain.usual.clone() } else { prefs.mode },
            ),
            Pref::Team => (fixed(&[("default", "需要时派", "自己做，活多时派子智能体"), ("workflow", "工作流", "先定流程交给子智能体，回来验收")]), prefs.team),
            Pref::Engine => {
                let mut all: Vec<Choice> = self.brain.models.iter().map(|m| (m.id.clone(), self.brain.model_name(m), self.aide.usage.of(m))).collect();
                // 只有一家时写在模型后面，几家的在各自那块里（menus.rs）
                if let Some(label) = model.filter(|m| self.one_shop() && !self.aide.usage.signing(m)).and_then(|m| self.aide.usage.sign_in(m)) {
                    all.push((CONSOLE.into(), label.into(), String::new()));
                }
                if self.brain.manage && self.alone.is_none() {
                    all.push((MANAGE.into(), "加、改模型".into(), String::new()));
                }
                (all, model.map(|m| m.id.clone()).unwrap_or_default())
            }
            Pref::For(job) => self.offers(job),
            Pref::Thinking => {
                let levels = model.map_or(&[][..], |m| &m.levels);
                (levels.iter().map(|l| (l.clone(), brain::level_name(l, levels.len()).to_string(), String::new())).collect(), prefs.thinking)
            }
            Pref::Plus => {
                let mut all = vec![(String::new(), "添加附件".to_string(), String::new())];
                for (head, pref) in [("权限", Pref::Mode), ("模式", Pref::Team)] {
                    all.push((HEAD.into(), head.into(), String::new()));
                    all.extend(self.choices(pref).0);
                }
                return (all, 0);
            }
            Pref::Machine => return self.machine_choices(),
            Pref::Dir => return self.dir_choices(),
            Pref::Here => return self.here_choices(),
            Pref::Context => return (Vec::new(), usize::MAX), // 自己画（menus.rs）
        };
        let at = list.iter().position(|c| c.0 == now).unwrap_or(if matches!(pref, Pref::Thinking) { usize::MAX } else { 0 });
        (list, at)
    }

    /// 选了菜单里第 i 项
    fn pick(&mut self, mut i: usize) -> machines::After {
        let Some(mut menu) = self.menu.take() else { return machines::After::Nothing };
        match menu.pref {
            Pref::Machine => return self.choices(menu.pref).0.get(i).map_or(machines::After::Nothing, |c| self.choose_machine(&c.0)),
            Pref::Dir => return self.choices(menu.pref).0.get(i).map_or(machines::After::Nothing, |c| self.choose_dir(&c.0)),
            Pref::Here => return self.choices(menu.pref).0.get(i).map_or(machines::After::Nothing, |c| self.choose_here(&c.0)),
            Pref::Plus => match self.plus(i) {
                Some(at) => (menu.pref, i) = at,
                None => return if i == 0 { machines::After::Files } else { machines::After::Nothing },
            },
            _ => {}
        }
        self.choose(menu.pref, i);
        machines::After::Nothing
    }

    fn choose(&mut self, pref: Pref, i: usize) {
        let (list, now) = self.choices(pref);
        if list.get(i).is_some_and(|c| c.0 == MANAGE) {
            return self.open_tab(settings::Tab::Models);
        }
        if list.get(i).is_some_and(|c| c.0 == CONSOLE) {
            // 令牌是助手的程序存的
            if !self.aide.connected() {
                return self.say(brain::COMING.into());
            }
            let m = self.brain.model().cloned().unwrap_or_default();
            return self.sign_in_console(&m);
        }
        let Some((value, ..)) = list.get(i).filter(|_| i != now) else { return };
        match pref {
            Pref::Context | Pref::Machine | Pref::Dir | Pref::Here => {}
            Pref::For(job) => self.assign(job, value),
            _ => self.brain.choose(pref, value),
        }
    }

    /// 换上选着的配色、系统现在的明暗
    fn dress(&mut self) {
        let t = Instant::now();
        look::put_on(&self.scheme, self.dark);
        self.dressed = true;
        self.chat.repaint();
        if std::env::var("EDITH_DEBUGCHAT").is_ok() {
            eprintln!("换配色 {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
        }
        self.window.request_redraw();
    }

    /// 连着，或者只是闪了一下：画什么看这个，做什么看 brain.connected()
    pub fn linked(&self) -> bool {
        self.brain.connected() || install::blinks(self.cut.map(|t| t.elapsed()), self.retries)
    }

    /// 断了，自己在重连
    fn redialing(&self) -> bool {
        self.retries > 0 && !self.brain.connected() && (self.redial.is_some() || self.brain.has_conn())
    }

    /// 断着写什么，点了再连
    pub fn cut_says(&self) -> &'static str {
        if self.redialing() { "断开了，正在重连" } else { "没连着，点这里再连" }
    }

    /// 还没拿到的那里写什么：断着的是在等连上。闪了一下的、头一回正在连的照写 now
    pub fn awaiting(&self, now: &'static str) -> &'static str {
        if self.linked() || self.retries == 0 && self.brain.has_conn() { now } else { "断着，连上了就读" }
    }

    /// 输入框里面：左边加号（附件、权限、模式；助手的只有附件），右边语音，挨着停下和发送。aide：助手的，语音是直接跟它说话
    pub fn draw_box_keys(&mut self, cr: [f32; 4], stop: bool, aide: bool, quads: &mut Vec<Quad>) {
        let (word, talk, on) = match aide {
            true => (if self.aide.on_call() { "挂断" } else { "说话" }, Hit::AideTalk, self.aide.on_call()),
            false => (self.dictating(), Hit::Dictate, self.dictation.is_some()),
        };
        let note = self.fitting_note().filter(|_| !on);
        let word = note.as_deref().unwrap_or(word);
        let y = cr[1] + cr[3] - 24.0 - KEY / 2.0;
        let mic = cr[0] + cr[2] - 9.0 - KEY - (KEY + 6.0) * if stop { 2.0 } else { 1.0 };
        let w = wave_w(cr[2]);
        if let Some(wave) = self.wave(aide) {
            self.draw_wave(&wave, [mic - 8.0 - w, y + 3.0, w, KEY - 6.0], quads);
        } else if on || note.is_some() {
            // 正在装、正在打开、正在认最后一句
            let (k, w, h) = self.text.label(word, 12.5, false, Some(w));
            self.text.push(Src::Label(k), mic - 8.0 - w, y + (KEY - h) / 2.0, NO_CLIP, look::DIM);
        }
        let (plus, add) = if aide || !self.brain.modern() { ("附件", Hit::Attach) } else { ("附件、权限、模式", Hit::Menu(Pref::Plus)) };
        for (x, icon, label, hit, on) in [(cr[0] + 9.0, icon::Icon::Plus, plus, add, false), (mic, icon::Icon::Mic, word, talk, on)] {
            let r = [x, y, KEY, KEY];
            // 加号的菜单开着：加号亮着
            let over = match &self.menu {
                Some(m) => m.pref == Pref::Plus && hit == Hit::Menu(Pref::Plus),
                None => self.over(r),
            };
            #[cfg(windows)]
            if over && hit == Hit::Dictate && self.kept.borrow().offered("ear") {
                crate::edge::warm(); // 多半要点了
            }
            if over || on {
                quads.push(Quad::new(x, y, KEY, KEY, rgba(if over { look::FILL3 } else { look::FILL2 }, 1.0), 6.0, NO_CLIP));
            }
            let color = if on { look::RED } else if over { look::INK } else { look::SOFT };
            self.text.push(Src::Icon(icon, 18), x + (KEY - 18.0) / 2.0, y + (KEY - 18.0) / 2.0, NO_CLIP, color);
            self.explain(label, r, NO_CLIP);
            self.hits.push((r, hit));
        }
    }

    /// 输入框下面那排：上下文用了多少，用哪个模型
    fn draw_options(&mut self, cr: [f32; 4], quads: &mut Vec<Quad>) {
        // 断着的时候也能选：记着，连上了存
        if !self.brain.modern() {
            return;
        }
        let y = cr[1] + cr[3] + 5.0;
        let under = |st: &State, r: [f32; 4], hit: Hit, quads: &mut Vec<Quad>| {
            let open = matches!((hit, &st.menu), (Hit::Menu(p), Some(m)) if m.is_from(p, r) && p != Pref::Plus);
            if open || (st.menu.is_none() && inside(r, st.mouse.0, st.mouse.1)) {
                quads.push(Quad::fill(r, look::FILL2, 6.0, NO_CLIP));
            }
        };
        let item = |st: &mut State, quads: &mut Vec<Quad>, x: f32, label: &str, color: u32, hit: Hit, from_right: bool, max: f32| {
            let (k, lw, lh) = st.text.label(label, 12.5, false, Some(max));
            let wide = lw + 16.0;
            let r = [if from_right { x - wide } else { x }, y, wide, 26.0];
            under(st, r, hit, quads);
            st.text.push(Src::Label(k), r[0] + 8.0, y + (26.0 - lh) / 2.0, NO_CLIP, color);
            st.hits.push((r, hit));
            r[2] + 2.0
        };
        let mut x = cr[0] + 6.0;
        // 在哪个目录里干。还没说话的点了换一个（同 Friday）；说了话就不能换了，点了是打开、复制、另外加一个
        if let Some(place) = self.place.as_ref() {
            let free = self.brain.fresh() && self.brain.parent().is_none() && self.alone.is_none();
            let more = self.brain.dirs().filter(|_| !free).unwrap_or_default();
            let (dir, hit) = (place.name(), Hit::Menu(if free { Pref::Dir } else { Pref::Here }));
            let whole = [place.short()].into_iter().chain(more.iter().cloned()).collect::<Vec<_>>().join("\n");
            let plus = if more.is_empty() { String::new() } else { format!(" +{}", more.len()) };
            let (k, lw, lh) = self.text.label(&format!("{dir}{plus} ▾"), 12.5, false, Some(150.0));
            let r = [x, y, lw + 36.0, 26.0];
            under(self, r, hit, quads);
            self.text.push(Src::Icon(icon::Icon::Folder, 14), x + 8.0, y + 6.0, NO_CLIP, look::DIM);
            self.text.push(Src::Label(k), x + 28.0, y + (26.0 - lh) / 2.0, NO_CLIP, look::DIM);
            let more = if more.is_empty() { String::new() } else { format!("，另外加了 {} 个", more.len()) };
            self.name(&format!("工作目录：{dir}{more}"), r, None);
            self.hint(&whole, r, NO_CLIP);
            self.hits.push((r, hit));
            x += r[2] + 2.0;
        }
        let name = |st: &State, pref: Pref| {
            let (list, at) = st.choices(pref);
            list.get(at).map(|c| c.1.clone())
        };
        // 选模型的（同 Friday：窄的时候只压名字，▾ 一直在）；右边开着卡片时地方不够，进度条先让，只留百分比
        let engine = if self.brain.models.is_empty() { "加一个模型".into() } else { name(self, Pref::Engine).unwrap_or_default() };
        let whole = self.text.label(&engine, 12.5, false, None).1;
        let thinking = self.brain.model().is_some_and(|m| !m.levels.is_empty()).then(|| format!("思考 {} ▾", name(self, Pref::Thinking).unwrap_or("默认".into())));
        let think = thinking.as_ref().map_or(0.0, |t| self.text.label(t, 12.5, false, Some(120.0)).1 + 16.0);
        let mut right = cr[0] + cr[2] - 6.0;
        let edge = right - think - whole.min(110.0) - ARROW - 27.0;
        // 目录旁边：在 git 的哪个分支。后面那几样先占着，剩下的写不全、又看不出是哪个的就不写
        let (teams, team) = self.choices(Pref::Team);
        let mark = teams.get(team).filter(|_| team > 0).map(|c| c.1.clone());
        let part = self.brain.conv.as_ref().and_then(|c| c.usage.as_ref()).map(|u| u.percent());
        let after: Vec<String> = mark.clone().into_iter().chain((!self.brain.next_turn().is_empty()).then(|| "下一轮生效".into())).chain(part).collect();
        let room = (edge - x - after.iter().map(|label| self.text.label(label, 12.5, false, Some(120.0)).1 + 22.0).sum::<f32>()).min(180.0);
        let whole = self.brain.branch.as_ref().map(|branch| self.text.label(branch, 12.5, false, None).1 + 22.0);
        if let Some(branch) = self.brain.branch.clone().filter(|_| self.place.is_some() && (room > 90.0 || whole.is_some_and(|w| w <= room))) {
            let (k, lw, lh) = self.text.label(&branch, 12.5, false, Some(room - 22.0));
            let r = [x, y, lw + 22.0, 26.0];
            self.text.push(Src::Icon(icon::Icon::Branch, 13), x + 2.0, y + 6.5, NO_CLIP, look::DIM);
            self.text.push(Src::Label(k), x + 18.0, y + (26.0 - lh) / 2.0, NO_CLIP, look::DIM);
            self.explain(&format!("git 分支：{branch}"), r, NO_CLIP);
            x += r[2] + 6.0;
        }
        // 权限、模式收在加号里；开着工作流的写出来
        if let Some(label) = mark {
            x += item(self, quads, x, &label, look::DIM, Hit::Menu(Pref::Plus), false, 120.0);
        }
        // 在干的这一轮还用原来的（同 Friday）：停上去说是哪个
        let next = self.brain.next_turn();
        if !next.is_empty() {
            let (k, lw, lh) = self.text.label("下一轮生效", 12.0, false, None);
            let r = [x, y, lw + 16.0, 26.0];
            self.text.push(Src::Label(k), x + 8.0, y + (26.0 - lh) / 2.0, NO_CLIP, look::AMBER);
            let still = next.iter().map(|(what, was)| format!("{what}还是「{was}」")).collect::<Vec<_>>().join("，");
            self.explain(&format!("在干的这一轮{still}，做完了再换"), r, NO_CLIP);
            x += r[2] + 2.0;
        }
        let usage = self.brain.conv.as_ref().and_then(|c| c.usage.as_ref()).map(|u| (u.part(), u.percent(), u.compact.unwrap_or(u.limit) as f32 / u.limit as f32));
        if let Some((part, percent, full)) = usage {
            let (k, lw, lh) = self.text.label(&percent, 12.5, false, None);
            let bar = if x + BAR + lw + 24.0 > edge { 0.0 } else { BAR + 8.0 };
            let r = [x, y, bar + lw + 16.0, 26.0];
            under(self, r, Hit::Menu(Pref::Context), quads);
            // 快到自动压短的地方了变橙
            let color = if part > full * 0.85 { look::AMBER } else { look::ACCENT };
            for (w, color) in [(BAR, look::FILL3), ((BAR * part).max(5.0), color)].into_iter().filter(|_| bar > 0.0) {
                quads.push(Quad::new(x + 8.0, y + 10.5, w, 5.0, rgba(color, 1.0), 2.5, NO_CLIP));
            }
            self.text.push(Src::Label(k), x + bar + 8.0, y + (26.0 - lh) / 2.0, NO_CLIP, if bar == 0.0 && part > full * 0.85 { color } else { look::DIM });
            self.explain(&format!("上下文用了 {percent}"), r, NO_CLIP);
            self.hits.push((r, Hit::Menu(Pref::Context)));
            x += r[2] + 2.0;
        }
        if let Some(label) = thinking {
            right -= item(self, quads, right, &label, look::DIM, Hit::Menu(Pref::Thinking), true, 120.0);
        }
        if self.brain.models.is_empty() {
            item(self, quads, right, &engine, look::DIM, Hit::Models, true, 200.0);
            return;
        }
        self.draw_named("", &engine, [right, y, right - x - 24.0], Pref::Engine, "", quads);
    }

    /// 靠右的一个「名字 ▾」，点了出菜单：窄了只截名字，停上去看全的（about 是另外要说明的）
    pub fn draw_named(&mut self, lead: &str, name: &str, [right, y, room]: [f32; 3], pref: Pref, about: &str, quads: &mut Vec<Quad>) -> f32 {
        let model = self.brain.model_of(match pref {
            Pref::For(Job::Aide(key)) => self.aide.state["config"][key].as_str().unwrap_or(""),
            _ => self.brain.conv.as_ref().map_or("", |c| c.prefs.engine.as_str()),
        });
        let chosen = model.cloned().unwrap_or_default();
        // 额度用完了、换了一个顶着：写顶着的那个（同 Friday），停上去说是替谁
        let model = self.brain.acting(&chosen).clone();
        let stands = (model.id != chosen.id).then(|| chosen.clone());
        let named = format!("{lead}{}", if stands.is_some() { self.brain.model_name(&model) } else { name.to_string() });
        let name = named.as_str();
        self.aide.usage.stands(stands.as_ref());
        let meter = self.aide.usage.meter(&model);
        // 用完了：名字后面写什么时候恢复
        let note = meter.as_ref().filter(|m| !m.note.is_empty()).map(|m| self.text.label(&m.note, 12.5, false, None));
        // 套餐出了新模型、还没打开菜单看过
        let news = self.brain.news().then(|| self.text.label("新", 11.0, true, None));
        let gap = note.as_ref().map_or(0.0, |n| n.1 + 6.0) + news.map_or(0.0, |n| n.1 + 16.0);
        let whole = self.text.label(name, 12.5, false, None).1;
        let (k, lw, lh) = self.text.label(name, 12.5, false, Some((room - ARROW - gap).clamp(24.0, 244.0)));
        let (arrow, _, ah) = self.text.label("▾", 12.5, false, None);
        let wide = lw + gap + ARROW + 19.0;
        let r = [right - wide, y, wide, 26.0];
        let open = self.menu.as_ref().is_some_and(|m| m.pref == pref);
        if open || (self.menu.is_none() && inside(r, self.mouse.0, self.mouse.1)) {
            quads.push(Quad::fill(r, look::FILL2, 13.0, NO_CLIP));
        }
        self.draw_meter(r, meter.as_ref(), quads);
        self.wake_for_reset(&model);
        self.text.push(Src::Label(k), r[0] + 11.0, y + (26.0 - lh) / 2.0, NO_CLIP, look::DIM);
        if let Some((k, _, h)) = note {
            self.text.push(Src::Label(k), r[0] + 17.0 + lw, y + (26.0 - h) / 2.0, NO_CLIP, look::AMBER);
        }
        self.text.push(Src::Label(arrow), r[0] + 11.0 + lw + gap + ARROW - 10.0, y + (26.0 - ah) / 2.0, NO_CLIP, look::DIM);
        if let Some((_, w, _)) = news {
            self.draw_new([r[0] + 11.0 + lw + gap - w - 10.0, y + 13.0], NO_CLIP, quads);
        }
        // 问得了还剩多少的：停上去浮出来，读屏软件念出来
        if self.hover_usage(&model, r) {
            let said = [name.to_string(), about.to_string(), self.aide.usage.of(&model)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("，");
            self.name(&said, r, None);
        } else if !about.is_empty() {
            self.explain(&format!("{name}：{about}"), r, NO_CLIP);
        } else if lw + 1.0 < whole {
            self.explain(name, r, NO_CLIP);
        }
        self.hits.push((r, Hit::Menu(pref)));
        r[0]
    }

    /// 灰色的小「新」：左边、中线
    fn draw_new(&mut self, [x, mid]: [f32; 2], clip: [f32; 4], quads: &mut Vec<Quad>) {
        let (k, w, h) = self.text.label("新", 11.0, true, None);
        quads.push(Quad::fill([x, mid - 8.0, w + 10.0, 16.0], look::FILL3, 8.0, clip));
        self.text.push(Src::Label(k), x + 5.0, mid - h / 2.0, clip, look::SOFT);
    }

    /// 打开了选模型的菜单：看看套餐、Claude Code 又出了新的没有
    fn look_for_new(&mut self) {
        self.brain.glance();
        if self.aide.connected() {
            self.aide.ask("models.refresh", serde_json::json!({}), aide::Ask::Nudge);
        }
    }

    /// 每条话下面（用户的靠右，回答靠左）：分支箭头、在念的一直在，别的鼠标移上去才有
    fn draw_message_actions(&mut self, list: [f32; 4]) {
        let clip = [list[0], list[1], list[0] + list[2], list[1] + list[3]];
        let mut wanted: Vec<(bool, bool, [f32; 4], Vec<(String, Option<Hit>)>)> = Vec::new();
        // 有读屏软件在听：没画出来的也让它能按
        let heard = self.heard();
        {
            let (msgs, live) = self.brain.messages();
            // 键盘在走：露着的几句下面的按钮都摆出来
            let walking = self.ring.is_some();
            let forks = self.brain.conv.as_ref().map_or(&[][..], |c| &c.forks);
            for &(mi, r) in &self.chat.bubbles {
                let Some(m) = msgs.get(mi) else { continue };
                let can = self.brain.editable(m);
                let mut items = Vec::new();
                if !m.user {
                    // 正在写的写完了再说
                    let reading = self.reading_label(&m.id);
                    let shown = self.over_msg == Some(mi) || walking || reading.is_some();
                    if mi >= live || !(shown || heard) || aloud::answer(m).is_empty() {
                        continue;
                    }
                    items.push(("复制".to_string(), Some(Hit::CopyMsg(mi))));
                    items.push((reading.unwrap_or("念").into(), Some(Hit::ReadMsg(mi))));
                    if self.brain.cut(mi).is_some() {
                        items.push(("另开一段".into(), Some(Hit::Part(mi))));
                    }
                    items.extend(m.spent.clone().map(|s| (s, None)));
                    wanted.push((true, shown, r, items));
                    continue;
                }
                let shown = self.over_msg == Some(mi) || walking;
                if shown || heard {
                    items.push(("复制".to_string(), Some(Hit::CopyMsg(mi))));
                    if can {
                        items.push(("重发".into(), m.index.map(Hit::Retry)));
                        items.push(("编辑".into(), m.index.map(Hit::Edit)));
                    }
                }
                if let Some(f) = forks.iter().find(|f| Some(f.at) == m.index) {
                    let at = f.at;
                    items.push(("‹".into(), (can && f.index > 0).then_some(Hit::Fork(at, -1))));
                    items.push((format!("{}/{}", f.index + 1, f.count()), None));
                    items.push(("›".into(), (can && f.index + 1 < f.count()).then_some(Hit::Fork(at, 1))));
                }
                if !items.is_empty() {
                    wanted.push((false, shown, r, items));
                }
            }
        }
        for (left, shown, r, mut items) in wanted {
            let mut x = if left { r[0] - 5.0 } else { r[0] + r[2] - 2.0 };
            let y = r[1] + r[3] + 2.0;
            if !left {
                items.reverse();
            }
            for (label, hit) in items {
                if let Some((icon, _)) = signs::sign(&label, hit.unwrap_or(Hit::Keep), 0) {
                    let b = [if left { x } else { x - 25.0 }, y, 25.0, 21.0];
                    let seen = b[1] + b[3] < clip[3];
                    // 分支的左右箭头一直在
                    if shown || label.starts_with(['‹', '›']) {
                        self.small_sign(icon, &label, b, clip, if hit.is_some() { look::DIM } else { look::FILL3 });
                    } else {
                        self.name(&label, b, None);
                    }
                    self.hits.extend(hit.filter(|_| seen).map(|hit| (b, hit)));
                    x = if left { x + b[2] } else { b[0] };
                    continue;
                }
                // 这一轮用了多少：收进 ⓘ，指着才说
                if left && hit.is_none() {
                    let b = [x, y, 25.0, 21.0];
                    if shown {
                        self.small_sign(icon::Icon::Info, &label, b, clip, look::DIM);
                    } else {
                        self.name(&label, b, None);
                    }
                    continue;
                }
                let room = if left { list[0] + list[2] - x - 16.0 } else { r[2] };
                let (k, lw, lh) = self.text.label(&label, 11.5, false, Some(room.max(40.0)));
                let w = lw + 10.0;
                let b = [if left { x } else { x - w }, y, w, 21.0];
                let hot = hit.is_some() && self.over(b);
                let color = if label.starts_with('●') { look::ACCENT } else if hot { look::INK } else if hit.is_some() { look::DIM } else { look::FAINT };
                self.text.push(Src::Label(k), b[0] + 5.0, y + (21.0 - lh) / 2.0, clip, if label.contains('/') { look::DIM } else { color });
                if let Some(hit) = hit.filter(|_| b[1] + b[3] < clip[3]) {
                    self.hits.push((b, hit));
                }
                x = if left { x + w } else { b[0] };
            }
        }
    }

    /// 附件排成几行、多高：从上往下，放不下的换行。aide：跟助手说的那句带的
    fn seat_files(&mut self, width: f32, aide: bool) -> (Vec<Chip>, f32) {
        let (mut files, mut x, mut y) = (Vec::new(), 0.0, 0.0);
        for f in if aide { &self.brain.aside } else { &self.brain.files } {
            // 传完了的图带一张小的
            let pic = f.path.as_ref().filter(|p| brain::is_image(p)).and_then(|path| match self.pictures.look(path, false) {
                pictures::Look::Ready(w, h) => {
                    let s = (56.0 / w).min(44.0 / h);
                    Some((path.clone(), w * s, h * s))
                }
                _ => None,
            });
            let w = self.text.label(&f.name, 12.5, false, Some(200.0)).1 + 44.0 + pic.as_ref().map_or(0.0, |p| p.1 + 2.0);
            files.push(Chip { name: f.name.clone(), done: f.progress(), pic, r: [0.0, 0.0, w, 0.0] });
        }
        let high = if files.iter().any(|f| f.pic.is_some()) { 52.0 } else { 28.0 };
        for f in &mut files {
            if x + f.r[2] > width && x > 0.0 {
                (x, y) = (0.0, y + high + 6.0);
            }
            f.r = [x, y, f.r[2], high];
            x += f.r[2] + 6.0;
        }
        let all = if files.is_empty() { 0.0 } else { y + high + 6.0 };
        (files, all)
    }

    pub fn files_h(&mut self, width: f32, aide: bool) -> f32 {
        self.seat_files(width, aide).1
    }

    /// 输入框上面那排附件；回来的是它的上沿
    pub fn draw_chosen(&mut self, cr: [f32; 4], aide: bool, quads: &mut Vec<Quad>) -> f32 {
        let (files, all) = self.seat_files(cr[2], aide);
        let y = cr[1] - all;
        for (i, f) in files.into_iter().enumerate() {
            let [w, high] = [f.r[2], f.r[3]];
            let r = [cr[0] + f.r[0], y + f.r[1], w, high];
            quads.push(Quad::fill(r, look::FILL2, 10.0, NO_CLIP));
            if f.done < 1.0 {
                quads.push(Quad::new(r[0] + 10.0, r[1] + high - 4.0, (w - 20.0) * f.done, 2.0, rgba(look::ACCENT, 1.0), 1.0, NO_CLIP));
            }
            let mut left = r[0] + 12.0;
            if let Some((path, pw, ph)) = f.pic {
                self.pictures.push(&path, false, [r[0] + 4.0, r[1] + (high - ph) / 2.0, pw, ph], NO_CLIP, 6.0);
                left += pw + 2.0;
            }
            let (k, _, lh) = self.text.label(&f.name, 12.5, false, Some(200.0));
            self.text.push(Src::Label(k), left, r[1] + (high - lh) / 2.0, NO_CLIP, if f.done < 1.0 { look::DIM } else { look::SOFT });
            self.text.push(Src::Icon(icon::Icon::Close, 14), r[0] + w - 22.0, r[1] + (high - 14.0) / 2.0, NO_CLIP, look::DIM);
            self.hits.push(([r[0] + w - 28.0, r[1], 28.0, high], Hit::DropFile(i)));
        }
        y
    }

    /// 交出去没应的几句，写在 bottom 上面；断着的（holding）连上自己再交，不想等的拿回来。返回这行的顶
    pub fn draw_unsent(&mut self, cr: [f32; 4], bottom: f32, text: &str, holding: bool, quads: &mut Vec<Quad>) -> f32 {
        let y = bottom - UNSENT;
        quads.push(Quad::new(cr[0], y, cr[2], 30.0, rgba(look::FILL1, 1.0), 10.0, NO_CLIP));
        let lw = self.words(if holding { "连上就发" } else { "还没送到" }, 11.5, false, cr[0] + 14.0, y + 7.0, 80.0, NO_CLIP, look::AMBER);
        self.words(text, 13.0, false, cr[0] + 24.0 + lw, y + 6.0, cr[2] - lw - if holding { 110.0 } else { 40.0 }, NO_CLIP, look::SOFT);
        if holding {
            self.button(cr[0] + cr[2] - 34.0, y + 1.0, "撤回", look::FILL1, look::DIM, Hit::Recall, quads);
        }
        y
    }

    /// 输入框上面：附件、正在改哪句
    fn draw_attached(&mut self, cr: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let mut y = self.draw_chosen(cr, false, quads);
        y = self.draw_handed(cr, y, quads);
        let bar = if self.editing.is_some() {
            Some(("正在改前面的一句：发出去就从那里重新开始，原来的留着", "取消", Hit::CancelEdit))
        } else {
            self.brain.dangling().map(|at| ("后面的分出去了，这句还没发成", "切回原来的", Hit::Fork(at, -1)))
        };
        if let Some((text, label, hit)) = bar {
            y -= 34.0;
            let (k, lw, lh) = self.text.label(text, 12.5, false, Some(cr[2] - 120.0));
            self.text.push(Src::Label(k), cr[0] + 16.0, y + (28.0 - lh) / 2.0, NO_CLIP, look::AMBER);
            self.button(cr[0] + 16.0 + lw + 10.0, y, label, look::FILL2, look::SOFT, hit, quads);
        }
        // 发出去那边没应的
        match self.brain.stuck().map(|says| says.join(" ")) {
            Ok(text) => y = self.draw_unsent(cr, y, &text, self.brain.holding(), quads),
            Err(Some(at)) => self.wake_by(at),
            Err(None) => {}
        }
        // 还没轮到的几句：先轮到的在上面，放不下的只说还有几句
        let row = |w: &brain::Waiting| {
            let (said, files) = brain::split_files(&w.text);
            let said = kin::mentions(said).0.split_whitespace().collect::<Vec<_>>().join(" ");
            let files: String = files.iter().map(|f| format!("  ·  {}", places::leaf(f))).collect();
            (said + &files, w.adding, !w.item.is_empty())
        };
        let queue: Vec<(String, bool, bool)> = self.brain.waiting().iter().map(row).collect();
        let more = queue.len().saturating_sub(3);
        if more > 0 {
            y -= 22.0;
            self.words(&format!("后面还排着 {more} 句"), 12.0, false, cr[0] + 16.0, y, 200.0, NO_CLIP, look::DIM);
        }
        for (i, (text, adding, sure)) in queue.iter().enumerate().take(3).rev() {
            y -= 34.0;
            quads.push(Quad::new(cr[0], y, cr[2], 30.0, rgba(look::FILL1, 1.0), 10.0, NO_CLIP));
            let (label, about) = if *adding { ("补充", "做完手头这一步就给它看") } else { ("排着", "这一轮做完再做") };
            let lw = self.words(label, 11.5, false, cr[0] + 14.0, y + 7.0, 40.0, NO_CLIP, look::DIM);
            self.explain(about, [cr[0], y, cr[2] - 70.0, 30.0], NO_CLIP);
            self.words(text, 13.0, false, cr[0] + 24.0 + lw, y + 6.0, cr[2] - lw - 110.0, NO_CLIP, look::SOFT);
            if *sure {
                self.button(cr[0] + cr[2] - 34.0, y + 1.0, "撤回", look::FILL1, look::DIM, Hit::Unqueue(i), quads);
            }
        }
        y
    }

    /// 在对话那块里，不在右边、上面的卡片那块
    fn on_chat(&self, x: f32, y: f32) -> bool {
        x < self.chat_rect[0] + self.chat_rect[2] && y >= self.chat_rect[1]
    }

    fn composer_rect(&self) -> [f32; 4] {
        let c = self.chat_rect;
        let w = (c[2] - 48.0).min(760.0);
        let h = (self.composer.lines_h.min(chat::LINE * 8.0) + 24.0).max(48.0);
        [c[0] + (c[2] - w) / 2.0, c[1] + c[3] - h - 38.0, w, h]
    }

    fn update_ime_area(&self) {
        if self.behind {
            return; // 画完弹窗再算
        }
        if self.in_web() {
            let (x, y) = self.web_cursor();
            return self.ime_at(x, y, 18.0);
        }
        if self.in_terminal() {
            let [x, y] = self.terminal_cursor();
            self.ime_at(x, y, 18.0);
            return;
        }
        let field = self.focus_id();
        let (r, c, pad) = match field.and_then(|i| self.field_at(i).map(|c| (i, c))) {
            Some((i, c)) => {
                // 这一帧还没画到它，不知道在哪：画完再报
                let Some(h) = self.hits.iter().rev().find(|h| h.1 == Hit::Field(i)) else { return };
                (h.0, c, (10.0, 6.0))
            }
            None => (self.composer_rect(), &self.composer, (TEXT_X, 12.0)),
        };
        // 单行的长了往左挪过（draw_field）
        let off = if field.is_some() && c.wide.is_none() { (c.caret.0 - (r[2] - 24.0)).max(0.0) } else { 0.0 };
        let (x, y) = (r[0] + pad.0 + c.caret.0 - off, r[1] + pad.1 + c.caret.1 - c.scroll);
        self.ime_at(x, y, chat::LINE);
    }

    /// 候选框跟着光标；窗口的坐标不算放大
    fn ime_at(&self, x: f32, y: f32, h: f32) {
        // Wayland 上每报一次对方可能都回一句，回了又重排、又报，停不下来：没变就不报
        #[cfg(target_os = "linux")]
        if self.ime_area.replace(Some([x, y, h, self.zoom])) == Some([x, y, h, self.zoom]) {
            return;
        }
        // X11 只收一个点，候选框从那儿往下摆：给字的底下，不然盖住正在打的
        let y = if self.x11 { y + h } else { y };
        let z = self.zoom as f64;
        self.window.set_ime_cursor_area(LogicalPosition::new(x as f64 * z, y as f64 * z + self.sunk as f64 / self.window.scale_factor()), LogicalSize::new(2.0, h as f64 * z));
    }

    /// 字组到一半点了别的框：正在组的跟着过去，原来那个框里不留
    fn move_preedit(&mut self) {
        let at = (self.in_terminal(), self.focus_id());
        if std::mem::replace(&mut self.typing_at, at) == at {
            return;
        }
        let mut taken = None;
        let pages = self.page.iter_mut().chain(&mut self.back).flat_map(Page::fields);
        let rest = [&mut self.composer, &mut self.sink, &mut self.side.search, &mut self.side.key, &mut self.find.field, &mut self.tell];
        for f in pages.chain(rest).chain(self.side.rename.as_mut().map(|r| &mut r.1)).chain(&mut self.web.fields) {
            if let Some(p) = f.preedit.take() {
                f.set_preedit(String::new(), None);
                taken = Some(p);
            }
        }
        for t in self.terms.every() {
            let s = std::mem::take(&mut t.preedit);
            if !s.is_empty() {
                taken = Some((s, None));
            }
        }
        let Some((s, range)) = taken else { return };
        match at.0.then(|| self.terminal()).flatten() {
            Some(t) => t.preedit = s,
            None => self.field().set_preedit(s, range),
        }
        self.relayout_composer();
    }

    fn relayout_composer(&mut self) {
        let w = self.composer_rect()[2];
        let w = w - TEXT_X - keys_w(w, self.brain.moving(), self.dictation.is_some() || self.fitting_note().is_some());
        self.composer.layout(&mut self.text.fs, w);
        self.sink.take();
        let page = self.page.iter_mut().chain(&mut self.back).flat_map(Page::fields);
        for f in page.chain([&mut self.side.search, &mut self.side.key, &mut self.find.field, &mut self.tell]).chain(&mut self.web.fields).chain(self.side.rename.as_mut().map(|r| &mut r.1)) {
            f.layout(&mut self.text.fs, f.wide.unwrap_or(4000.0)); // 单行的不折
        }
        self.update_words();
        self.update_ime_area();
    }

    fn bench_step(&mut self, kind: &str, o: &Opts) {
        if !self.bench_ready {
            return;
        }
        let f = self.bench_frames;
        match kind {
            "scroll" | "scrollslow" => {
                if f == 0 {
                    self.chat.scroll_to_fraction(0.0);
                    self.chat.at_bottom = false;
                } else if kind == "scroll" {
                    self.chat.scroll_by(self.chat_rect[3] * 0.33); // 约 1.7 万像素/秒
                } else {
                    self.chat.scroll_by(40.0); // 约 2400 像素/秒，正常滑动
                }
            }
            "jump" => {
                let fr = (f as f32 * 0.618_034) % 1.0;
                self.chat.scroll_to_fraction(fr);
            }
            // 从最下面一直往上翻，前面的边翻边取
            "page" => {
                if f == 0 {
                    self.chat.at_bottom = true;
                } else {
                    self.chat.scroll_by(-self.chat_rect[3] * 0.33);
                }
            }
            "stream" if f == 0 => {
                let t = o.send.clone().unwrap_or_else(|| "长：把这一篇从头再讲一遍".into());
                self.send(t);
            }
            _ => {}
        }
        if kind != "resize" {
            self.bench_frames += 1;
        }
    }

    /// 输入框上面：补充交过去了的提示。返回它的上沿
    fn draw_above(&mut self, cr: [f32; 4]) -> f32 {
        if self.brain.hint.is_empty() {
            return cr[1];
        }
        let hint = self.brain.hint.clone();
        let (k, _, lh) = self.text.label(&hint, 12.0, false, Some(cr[2] - 32.0));
        self.text.push(Src::Label(k), cr[0] + 16.0, cr[1] - lh - 6.0, NO_CLIP, look::DIM);
        cr[1] - lh - 6.0
    }

    /// 一个按钮，返回它占的框
    fn button(&mut self, x: f32, y: f32, label: &str, bg: u32, fg: u32, hit: Hit, quads: &mut Vec<Quad>) -> [f32; 4] {
        self.button_in(x, y, label, bg, fg, hit, NO_CLIP, quads)
    }

    #[allow(clippy::too_many_arguments)]
    fn button_in(&mut self, x: f32, y: f32, label: &str, bg: u32, fg: u32, hit: Hit, clip: [f32; 4], quads: &mut Vec<Quad>) -> [f32; 4] {
        let r = [x, y, self.button_w(label, hit, bg), 28.0];
        quads.push(Quad::fill(r, bg, 6.0, clip));
        self.button_face(label, hit, bg, fg, r, clip);
        self.hit_in(r, clip, hit);
        r
    }

    /// 输入框右下角：发送（没什么可发是淡的）；在干活时左边多一个停下（点了还没停是淡的）
    pub fn draw_sends(&mut self, r: [f32; 4], (send, can): (Hit, bool), stop: Option<(Hit, bool)>, quads: &mut Vec<Quad>) {
        let (x, y) = (r[0] + r[2] - 9.0 - KEY, r[1] + r[3] - 24.0 - KEY / 2.0);
        let over = |st: &State, x: f32| inside([x, y, KEY, KEY], st.mouse.0, st.mouse.1);
        let bg = if can { look::ACCENT } else { look::FILL2 };
        quads.push(Quad::new(x, y, KEY, KEY, rgba(bg, if can && over(self, x) { 0.85 } else { 1.0 }), 6.0, NO_CLIP));
        self.text.push(Src::Icon(icon::Icon::Up, 18), x + (KEY - 18.0) / 2.0, y + (KEY - 18.0) / 2.0, NO_CLIP, if can { look::BG } else { look::FAINT });
        self.hits.push(([x, y, KEY, KEY], send));
        if let Some((hit, going)) = stop {
            let x = x - KEY - 6.0;
            quads.push(Quad::new(x, y, KEY, KEY, rgba(if over(self, x) { look::FILL3 } else { look::FILL2 }, 1.0), 6.0, NO_CLIP));
            let s = 10.0;
            quads.push(Quad::new(x + (KEY - s) / 2.0, y + (KEY - s) / 2.0, s, s, rgba(if going { look::FAINT } else { look::INK }, 1.0), 2.0, NO_CLIP));
            self.hits.push(([x, y, KEY, KEY], hit));
        }
    }

    /// 能点的地方；滚到外面的一截点不着
    fn hit_in(&mut self, r: [f32; 4], clip: [f32; 4], hit: Hit) {
        let (top, bottom) = (r[1].max(clip[1]), (r[1] + r[3]).min(clip[3]));
        if bottom > top {
            self.hits.push(([r[0], top, r[2], bottom - top], hit));
        }
    }

    /// 让 Agent 树和打开着的会话一致
    fn sync_tree(&mut self) {
        let ((version, moving), id) = (self.crew_moves(), self.crew_of());
        // 列表不用拼这张图
        if !self.panel.shown || self.panel.look == Look::List || (self.panel.version == version && self.panel.conv == id && !moving) {
            return;
        }
        let s = self.crew_session();
        let pn = &mut self.panel;
        pn.version = version;
        let fresh = pn.conv != id || pn.tree.s.agents.len() == 1 && pn.tree.s.agents[0].steps.is_empty();
        pn.conv = id;
        pn.tree.now = s.end;
        if fresh {
            pn.tree.sel = 0;
            pn.tree.follow = true;
            pn.tl.fit = true;
        }
        pn.tree.sel = pn.tree.sel.min(s.agents.len() - 1);
        pn.tree.s = s;
        self.on_gpu(|s| s.panel.scene.set_statics(&s.gpu.device, &s.gpu.queue, &look::at_night(|| s.panel.ov.setup(&s.panel.tree.s))));
        let pn = &mut self.panel;
        if let Some(i) = pn.pick.take().and_then(|id| pn.tree.s.agents.iter().position(|a| a.key == id)) {
            pn.tree.sel = i;
        }
        if moving {
            // 还在动：一秒画十五次就够看，不用跟着屏幕刷
            self.wake_by(Instant::now() + Duration::from_millis(66));
        }
    }

    /// Agent 树下面：选中的那个在干什么
    fn draw_agent_card(&mut self, p: [f32; 4], quads: &mut Vec<Quad>) {
        let r = &self.panel.tree;
        let Some(a) = r.s.agents.get(r.sel) else { return };
        let st = a.state(r.now);
        let state = match st {
            agents::St::Run if a.asks => "等你确认",
            agents::St::Run => "在跑",
            agents::St::Fail => "没做成",
            agents::St::Idle | agents::St::Pending => "等着",
            agents::St::Done => "做完了",
        };
        let last = if !a.reply.is_empty() { a.reply.clone() } else { a.steps.last().map(|s| s.label.clone()).unwrap_or_default() };
        let rests = self.crew().iter().position(|r| r.id == a.key).and_then(|i| Some((i, self.crew()[i].rests()?)));
        let state = rests.as_ref().map_or(state.to_string(), |r| r.1.clone());
        let (name, task, can_stop) = (format!("{} · {state} · {} 步", a.name, a.steps.len()), a.task.clone(), a.live && !a.main);
        let color = agents::agent_color(a, st);
        quads.push(Quad::fill(p, look::FILL1, 10.0, NO_CLIP));
        quads.push(Quad::new(p[0] + 14.0, p[1] + 17.0, 7.0, 7.0, rgba(color, 1.0), 3.5, NO_CLIP));
        let clip = [p[0], p[1], p[0] + p[2], p[1] + p[3]];
        let (k, _, _) = self.text.label(&name, 13.0, true, Some(p[2] - if rests.is_some() { 114.0 } else { 80.0 }));
        self.text.push(Src::Label(k), p[0] + 28.0, p[1] + 11.0, clip, look::INK);
        if can_stop {
            self.button(p[0] + p[2] - 38.0, p[1] + 7.0, "停掉", look::FILL3, look::INK, Hit::StopAgent, quads);
            if let Some((i, _)) = rests {
                self.button(p[0] + p[2] - 72.0, p[1] + 7.0, "再试", look::FILL3, look::INK, Hit::Agents(roster::Do::Retry(i)), quads);
            }
            self.draw_tell([p[0] + 10.0, p[1] + p[3] - 40.0, p[2] - 20.0, 30.0], quads);
        }
        let mut y = p[1] + 38.0;
        for (text, rows, color) in [(&task, 2, look::DIM), (&last, 3, look::SOFT)] {
            for line in wrap(text, 12.0, p[2] - 32.0).iter().filter(|l| !l.trim().is_empty()).take(rows) {
                let (k, _, _) = self.text.label(line, 12.0, false, Some(p[2] - 26.0));
                self.text.push(Src::Label(k), p[0] + 14.0, y, clip, color);
                y += 18.0;
            }
            y += 4.0;
        }
    }

    /// 在对话里选字时拖出了上下边：接着滚
    fn drag_scroll(&mut self) {
        let (_, y) = self.mouse;
        let (top, bottom) = (self.list_rect[1], self.list_rect[1] + self.list_rect[3]);
        let over = if y < top { y - top } else if y > bottom { y - bottom } else { return };
        if matches!(self.hold, Hold::Chat(_)) && self.chat.sel.is_some() {
            self.chat.scroll_by((over * 0.35).clamp(-40.0, 40.0));
            self.drag_to(self.mouse.0, y.clamp(top + 1.0, bottom - 1.0));
        }
    }

    fn drag_to(&mut self, x: f32, y: f32) {
        if let (Some(pos), Some(sel)) = (self.chat.hit(x, y), self.chat.sel.as_mut()) {
            sel.1 = pos;
        }
    }

    /// 连着哪里、连得怎么样；连好了没有
    pub fn state_line(&self) -> (String, bool) {
        let line = match &self.place {
            None => "还没打开目录".into(),
            _ if self.setup.is_some() => self.setup.clone().unwrap(),
            _ if !self.brain.status.is_empty() && !self.linked() => self.brain.status.clone(),
            _ => format!("已连接 · {}", self.brain.server.rsplit(" · ").next().unwrap_or("")),
        };
        (line, self.linked())
    }

    /// 侧边栏里块、线的颜色：底是微透的就也透一点
    fn wash(&self) -> impl Fn(u32) -> [f32; 4] + use<> {
        let clear = self.gpu.clear;
        move |fill| if clear { rgba(look::INK, look::veil(fill)) } else { rgba(fill, 1.0) }
    }

    fn draw_sidebar(&mut self, h: f32, quads: &mut Vec<Quad>) {
        let wide = self.side();
        let clip = [0.0, 0.0, wide, h];
        let wash = self.wash();
        quads.push(Quad::new(0.0, 0.0, wide, h, if self.gpu.clear { gfx::sheer(look::SIDE, look::sheer()) } else { rgba(look::SIDE, 1.0) }, 0.0, NO_CLIP));
        let hot = self.hold == Hold::SideEdge || self.hold == Hold::None && self.side_edge(self.mouse.0, self.mouse.1);
        quads.push(Quad::new(wide - 1.0, 0.0, 1.0, h, wash(look::FILL2), 0.0, NO_CLIP));
        if hot {
            quads.push(Quad::new(wide - 3.0, h / 2.0 - 25.0, 5.0, 50.0, rgba(look::ACCENT, 1.0), 2.5, NO_CLIP));
        }
        // 新对话
        let r = [wide - 41.0, HEAD_Y, 32.0, 28.0];
        if self.over(r) {
            quads.push(Quad::new(r[0], r[1], r[2], r[3], wash(look::FILL2), 6.0, clip));
        }
        self.text.push(Src::Icon(icon::Icon::Compose, signs::TOP), r[0] + 6.0, r[1] + 4.0, clip, look::SOFT);
        self.explain("新对话", r, clip);
        self.hits.push((r, Hit::New));
        // 断了：写在最下面那行上面，点了再连。自己在重连的一直摆着（一连一断的不跳），头一下就连回来的不提
        let trying = self.redialing();
        let cut = self.place.is_some() && self.setup.is_none() && if trying { self.retries > 1 } else { !self.brain.has_conn() };
        let floor = h - 36.0 - self.chores_high() - if cut { 42.0 } else { 0.0 };
        let high = self.update_high();
        let news = floor - if high > 0.0 { high + 12.0 } else { 0.0 };
        let bottom = news - if high > 0.0 { 2.0 } else { 0.0 } - if self.has_news() { 44.0 } else { 0.0 };
        self.draw_conversations(bottom, quads);
        let n = self.hits.len();
        self.zones.iter_mut().filter(|z| z.place == ring::Place::Side).for_each(|z| z.hits.end = n);
        self.draw_news(news - 40.0, quads);
        // 底部：新版本、断了、在哪台机器
        self.draw_update(floor - 8.0 - high, quads);
        if cut {
            let (k, lw, lh) = self.text.label(self.cut_says(), 12.5, false, Some(wide - 44.0));
            let r = [8.0, floor, wide - 17.0, 34.0];
            if self.over(r) {
                quads.push(Quad::new(r[0], r[1], r[2], r[3], wash(look::FILL1), 10.0, clip));
            }
            quads.push(gfx::ring(r, self.scale(), 10.0, clip));
            self.text.push(Src::Label(k), r[0] + (r[2] - lw) / 2.0, r[1] + (r[3] - lh) / 2.0, clip, look::INK);
            self.hint(&self.state_line().0, r, clip);
            self.hits.push((r, Hit::Connect));
        }
        self.draw_chores(h - 36.0 - self.chores_high(), quads);
        quads.push(Quad::new(0.0, h - 36.0, wide - 1.0, 1.0, wash(look::FILL2), 0.0, clip));
        let r = [wide - 38.0, h - 32.0, 28.0, 28.0];
        if self.over(r) {
            quads.push(Quad::new(r[0], r[1], r[2], r[3], wash(look::FILL2), 6.0, clip));
        }
        self.text.push(Src::Icon(icon::Icon::Gear, 17), r[0] + 5.5, r[1] + 5.5, clip, look::SOFT);
        self.explain("设置", r, clip);
        self.hits.push((r, Hit::OpenSettings));
        self.draw_machine(h, quads);
    }

    fn render(&mut self, o: &Opts, proxy: &Post) -> bool {
        let t_frame = Instant::now();
        if self.frame_no > 0 && o.hud && (self.bench_ready || o.bench.is_none()) {
            self.stats.interval.push((t_frame - self.last).as_secs_f64() * 1000.0);
        }
        self.last = t_frame;
        let tp = Instant::now();
        #[cfg(windows)]
        if std::mem::take(&mut self.crossed) {
            frame::bring_in(&self.window);
        }
        self.poll(o, proxy);
        self.keep_soon();
        if !self.regain() {
            return true;
        }
        self.dbg_poll_ms = tp.elapsed().as_secs_f64() * 1000.0;
        if let Some(b) = o.bench.clone() {
            self.bench_step(&b, o);
        }
        self.drag_scroll();
        self.drag_code_scroll();
        self.sync_tree();
        let scale = self.scale();
        #[cfg(windows)]
        {
            self.sunk = caption::sunk(&self.window).min(self.gpu.config.height - 1);
        }
        let (w, h) = self.logical();
        self.follow_shells();
        let [wide, low] = self.lay_cards(w, h);
        let mut cw = w - self.side() - wide;
        // 一张卡片盖着对话那块
        let cover = self.card_full();
        if o.bench.as_deref() == Some("resize") && self.bench_ready {
            cw = (cw * (0.75 + 0.25 * (self.bench_frames as f32 * 0.21).sin())).round();
            self.bench_frames += 1;
        }
        let cx = self.side();
        #[cfg(windows)]
        caption::looks(&self.window, cx * scale, self.knob().map(|v| v * scale));
        self.chat_rect = [cx, low, cw, h - low];
        self.move_preedit();
        self.text.begin();
        self.shapes.begin();
        if self.on_gpu(|s| s.pictures.begin(&s.gpu.device, &s.gpu.queue)).is_none() {
            return true;
        }
        let mut under: Vec<Quad> = Vec::new();
        let mut over: Vec<Quad> = Vec::new();
        self.hits.clear();
        self.bars.clear();
        self.stages.clear();
        if let Some(why) = self.brain.refused.take().or_else(|| self.aide.note.take()) {
            self.say(why); // 刚点的那下没做成
        }
        self.zones.clear();
        self.rails.clear();
        self.names.clear();
        self.lanes_at = None;
        // 设置开着：先把它盖着的照常画上（鼠标不算在上面），最后画它
        let (sheet, asked, mouse) = (self.in_sheet(), self.still_asked(), self.mouse);
        if sheet {
            std::mem::swap(&mut self.page, &mut self.back);
            (self.behind, self.deep) = (true, pages::BACK);
        }
        // 侧边栏上弹的菜单、右键菜单在最上面，也盖着底下的
        let roams = !sheet && self.menu.as_ref().is_some_and(menus::Menu::roams);
        if sheet || asked || roams || self.popup.is_some() {
            self.mouse = (-1.0, -1.0);
        }

        // ---- 左：会话列表 ----
        if self.side() > 0.0 {
            if self.gpu.clear {
                under.push(Quad::new(self.side(), 0.0, w, h, rgba(look::BG, 1.0), 0.0, NO_CLIP));
            }
            self.draw_sidebar(h, &mut under);
            self.draw_rails(0, &mut under);
        }

        // ---- 中：对话 ----
        let title = match self.cards.only {
            Some(Card::Term) => "终端".into(),
            // 助手页自己写着「助手」：底下那段会话叫什么不关它的事
            None if self.at_aide() => String::new(),
            _ => self.brain.title(),
        };
        let mut right = w - 16.0 - self.right();
        let only = self.cards.only.is_some();
        // 开着的那几张亮着
        let open: Vec<Card> = cards::ALL.into_iter().filter(|c| self.card_on(*c)).collect();
        let on = |c: Card| if open.contains(&c) { look::ACCENT } else { look::SOFT };
        if self.crew_known() && !only {
            let (label, busy) = self.crew_label();
            right = self.corner(right, HEAD_Y, &label, Hit::Tree, if busy > 0 { look::BLUE } else { on(Card::Tree) }, &mut under);
        }
        if self.brain.manage && !only {
            let n = if self.brain.conv.is_some() { self.brain.changes.len() } else { 0 };
            let label = if n > 0 { format!("文件 · 改了 {n}") } else { "文件".into() };
            right = self.corner(right, HEAD_Y, &label, Hit::Changes, on(Card::Files), &mut under);
        }
        if self.place.is_some() && !only {
            // 智能体开在后台的命令还在跑几个
            let busy = self.jobs().iter().filter(|j| j.running).count();
            let label = if busy > 0 { format!("终端 {busy}") } else { "终端".into() };
            right = self.corner(right, HEAD_Y, &label, Hit::Terminal, if busy > 0 { look::BLUE } else { on(Card::Term) }, &mut under);
        }
        // 网页：智能体开的、自己开的；等着人去里面做事的标出来
        if !only && self.can_web() {
            let color = if self.wants_hand() { look::AMBER } else { on(Card::Web) };
            right = self.corner(right, HEAD_Y, "网页", Hit::Web(web::Do::Toggle), color, &mut under);
        }
        // 没有列表：系统的三个按钮在这行左边
        let mut tx = if self.side() > 0.0 { cx + 12.0 } else { frame::left() / self.zoom };
        if self.alone.is_some() {
            tx += 8.0;
        } else {
            let mut keys = vec![(icon::Icon::Side, if self.folded { "展开会话列表" } else { "收起会话列表" }, Hit::Fold)];
            if self.folded && self.place.is_some() {
                keys.push((icon::Icon::Compose, "新对话", Hit::New));
            }
            for (icon, what, hit) in keys {
                let r = [tx, HEAD_Y, 32.0, 28.0];
                if self.over(r) {
                    under.push(Quad::fill(r, look::FILL2, 6.0, NO_CLIP));
                }
                self.text.push(Src::Icon(icon, signs::TOP), r[0] + 6.0, r[1] + 4.0, NO_CLIP, look::SOFT);
                if let Some(color) = self.nudge().filter(|_| self.folded && hit == Hit::Fold) {
                    under.push(Quad::new(r[0] + 24.0, r[1] + 3.0, 7.0, 7.0, rgba(color, 1.0), 3.5, NO_CLIP));
                }
                self.explain(what, r, NO_CLIP);
                self.hits.push((r, hit));
                tx += 34.0;
            }
            tx += 6.0;
        }
        if !title.is_empty() {
            if self.alone.is_some() && self.window.title() != title {
                self.window.set_title(&title);
            }
            let hud = if o.hud { 300.0 } else { f32::MAX };
            // 子会话：前面写着主会话，点一下回去
            if let Some(up) = self.above().filter(|_| self.alone.is_none() && !only) {
                let name = self.brain.summaries[up].title.clone();
                let most = ((right - tx) * 0.35).min(220.0);
                if most > 60.0 {
                    let (k, lw, lh) = self.text.label(&name, 13.5, false, Some(most));
                    let r = [tx - 6.0, HEAD_Y, lw + 12.0, 28.0];
                    let over = self.over(r);
                    if over {
                        under.push(Quad::fill(r, look::FILL2, 6.0, NO_CLIP));
                    }
                    self.text.push(Src::Label(k), tx, (HEADER_H - lh) / 2.0, NO_CLIP, if over { look::INK } else { look::DIM });
                    self.explain("回到主会话", r, NO_CLIP);
                    self.hits.push((r, Hit::Row(up)));
                    self.text.push(Src::Icon(icon::Icon::Right, 14), tx + lw + 6.0, HEADER_H / 2.0 - 7.0, NO_CLIP, look::FAINT);
                    tx += lw + 24.0;
                }
            }
            // 单独一张卡片的窗口：这一行是它的标题栏
            if !only {
                let (k, _, lh) = self.text.label(&title, 15.0, true, Some((right - tx - 16.0).clamp(40.0, hud)));
                self.text.push(Src::Label(k), tx, (HEADER_H - lh) / 2.0, NO_CLIP, look::INK);
            }
        }
        under.push(Quad::new(cx, HEADER_H - 1.0, w - cx, 1.0, rgba(look::FILL1, 1.0), 0.0, NO_CLIP));
        self.relayout_composer();
        let cr = self.composer_rect();
        let picking = self.page.is_some() || cover;
        self.follow_doing(self.at_aide());
        let above = if picking {
            cr[1]
        } else {
            let y = self.draw_attached(cr, &mut under);
            self.draw_above([cr[0], y, cr[2], cr[3]])
        };
        let head = low.max(HEADER_H);
        let area = [cx, head, cw, h - head];
        let list = if self.at_aide() { self.aide_list(area) } else { [cx, head, cw, (above - 6.0 - head).max(0.0)] };
        self.list_rect = if cover { [0.0; 4] } else { list };
        self.seat_inset(list, !cover && (!picking || self.aide.shown));
        // 后台排好的先换上
        while let Some(d) = self.shaper.try_recv() {
            self.chat.apply(d);
        }
        self.chat.mouse = if self.hold == Hold::None && self.menu.is_none() && self.popup.is_none() { self.mouse } else { (-1.0, -1.0) };
        self.chat.scale = self.scale();
        let t_layout = Instant::now();
        self.refind();
        self.chat.stats.sync_shaped = 0;
        let mut placed = self.chat.layout(list, &mut self.text.fs, &self.shaper);
        let mut waited = 0.0;
        if !self.chat.waiting().is_empty() {
            // 看得见的还没排好：最多等一会儿，等到了就不画占位条
            let tw = Instant::now();
            let deadline = tw + Duration::from_millis(WAIT_MS);
            while !self.chat.waiting().is_empty() {
                match self.shaper.recv_until(deadline) {
                    Some(d) => {
                        self.chat.apply(d);
                    }
                    None => break,
                }
            }
            waited = tw.elapsed().as_secs_f64() * 1000.0;
            placed = self.chat.layout(list, &mut self.text.fs, &self.shaper);
        }
        if std::env::var("EDITH_DEBUGCHAT").is_ok() && self.frame_no.is_multiple_of(30) {
            eprintln!("f{} at_bottom={} gen={} {}", self.frame_no, self.chat.at_bottom, self.brain.generating(), self.chat.debug_tail(&placed));
        }
        let rails = self.rails.len();
        if (!picking || self.aide.shown) && !cover {
            // 正文只到输入框上面，滚动条一直到窗口底
            let (at, total) = self.chat.progress();
            self.rail(rail::Of::Chat, [list[1], h, list[0] + list[2]], list[3], total, at);
        }
        if cover {
        } else if picking {
            if self.aide.shown {
                self.chat.emit(&placed, list, &mut self.text, &mut under, t_layout);
                let from = self.hits.len();
                self.draw_inset(list, &mut under);
                self.chat_zone(from);
                self.draw_doing(list, &mut under);
                self.draw_pictures(list, &mut under);
                self.draw_media(list, &mut under);
            }
            self.draw_page(area, &mut under);
        } else {
            if self.opening() {
                self.bones(bones::Kind::Talk, [cr[0], head, cr[2], above - head], NO_CLIP);
            }
            self.chat.emit(&placed, list, &mut self.text, &mut under, t_layout);
            self.over_msg = if self.hold == Hold::None && self.menu.is_none() && self.popup.is_none() { self.chat.bubble_at(self.mouse.0, self.mouse.1) } else { None };
            let from = self.hits.len();
            self.draw_message_actions(list);
            self.draw_inset(list, &mut under);
            self.chat_zone(from);
            self.draw_doing(list, &mut under);
            self.draw_pictures(list, &mut under);
            self.draw_media(list, &mut under);
        }
        self.draw_rails(rails, &mut under);
        // 快翻到头了、Agent 树要从头画：把前面的取来。助手页开着时 chat 里是助手的话，翻到哪和这段对话没关系
        if self.brain.has_older() {
            let all = self.panel.shown && !self.crewed() && (self.panel.look != Look::List || !self.brain.agents.is_empty()) || self.find.wants_all();
            if all || !picking && self.chat.near_top(list[3] * 2.0) {
                self.brain.load_older(all);
            }
            if !picking && self.chat.near_top(0.0) {
                let (k, lw, _) = self.text.label(self.awaiting("正在读前面的…"), 12.0, false, None);
                self.text.push(Src::Label(k), cx + (cw - lw) / 2.0, head + 4.0, NO_CLIP, look::DIM);
            }
        }
        self.chat.stats.wait_ms = waited;
        self.chat.prefetch(&placed, &mut self.text.fs, &self.shaper);
        if self.chat.stats.waiting > 0 && self.bench_ready {
            self.stats.waiting_frames += 1;
        }
        if self.opened.full_ms.is_none() && self.brain.conv.as_ref().is_some_and(|c| c.loaded) && self.opened.req.is_some() && self.chat.stats.waiting == 0 && self.chat.msg_count() > 0 {
            self.opened.full_ms = Some(self.opened.req.unwrap().elapsed().as_secs_f64() * 1000.0);
            self.bench_ready = true;
            if let Some(f) = o.at {
                self.chat.scroll_to_fraction(f);
                self.window.request_redraw();
            }
            if o.bench.is_none()
                && let Some(t) = o.send.clone()
            {
                self.send(t);
            }
        }
        // 连不上：原因整段写在中间（左下角那行放不下）
        if !picking && (self.brain.fresh() || self.brain.unread()) && !self.brain.has_conn() && !self.linked() {
            let text = self.setup.clone().unwrap_or_else(|| self.brain.status.clone());
            let lines = wrap(&text, 14.0, (cw - 80.0).min(620.0));
            if self.setup.is_none() {
                // 接下来点什么：能用密码登录的先给这个
                let mut all = vec![("再连一次", look::FILL2, Hit::Connect)];
                if self.brain.locked {
                    all.insert(0, ("用密码登录一次", look::TINT, Hit::OpenLogin));
                }
                let wide = |s: &mut Self, t| if t == "再连一次" { 28.0 } else { s.text.label(t, 13.0, false, None).1 + 22.0 };
                let mut x = cx + (cw - all.iter().map(|b| wide(self, b.0) + 8.0).sum::<f32>() + 8.0) / 2.0;
                for (label, fill, hit) in all {
                    x += self.button(x, low + (h - low) * 0.4 + lines.len() as f32 * 23.0 + 14.0, label, fill, look::INK, hit, &mut under)[2] + 8.0;
                }
            }
            for (i, line) in lines.iter().enumerate() {
                let (k, lw, _) = self.text.label(line, 14.0, false, None);
                self.text.push(Src::Label(k), cx + (cw - lw) / 2.0, low + (h - low) * 0.4 + i as f32 * 23.0, NO_CLIP, look::AMBER);
            }
        }
        if !picking && self.brain.fresh() && self.linked() {
            self.draw_empty([cx, head, cw, above - head], &mut under);
        }
        if !picking {
            under.push(Quad::fill(cr, look::FILL1, 16.0, NO_CLIP));
            let cclip = [cr[0], cr[1] + 6.0, cr[0] + cr[2] - keys_w(cr[2], self.brain.moving(), self.dictation.is_some() || self.fitting_note().is_some()), cr[1] + cr[3] - 6.0];
            let typing = self.focus_id().is_none() && !self.in_terminal() && !self.in_web() && !self.on_file();
            if self.composer.text.is_empty() && self.composer.preedit.is_none() {
                self.quiz.over = self.brain.asking().map(|a| a.card);
            }
            let hint = match self.brain.asking().is_none() && self.brain.questioned().is_some() {
                _ if self.brain.asking().is_some_and(|a| a.agent.is_some()) => "说「可以」就是批准，「不行」就是拒绝",
                _ if self.brain.asking().is_some() => "说「可以」就是批准；说别的，这件先不做，听你的",
                true if self.wants_secret().is_some() => "密钥填在上面那格；写在这里的，它看得到",
                true => "点上面的选项，或者在这里写你的回答",
                false if self.brain.generating() && cfg!(target_os = "macos") => "补充一句…  Enter 这就告诉它，⌘Enter 排到这一轮后面",
                false if self.brain.generating() => "补充一句…  Enter 这就告诉它，Ctrl+Enter 排到这一轮后面",
                false if self.brain.completes => "给 EDITH 发消息…  / 用命令，@ 引用文件、会话，Shift+Enter 换行",
                false => "给 EDITH 发消息…  Enter 发送，Shift+Enter 换行",
            };
            self.composer.draw(Src::Composer, cr[0] + TEXT_X, cr[1] + 12.0, cr[3] - 24.0, cclip, &mut self.text, &mut under, hint, typing);
            self.hits.push((cr, Hit::Composer));
            let c = &self.composer;
            let can = !self.hasty() && c.preedit.is_none() && (!c.text.trim().is_empty() || !self.brain.files.is_empty());
            let stop = (self.linked() && self.brain.moving()).then(|| (Hit::Stop, self.brain.stopping()));
            self.draw_sends(cr, (Hit::Send, can), stop, &mut under);
            self.draw_box_keys(cr, stop.is_some(), false, &mut under);
            self.draw_options(cr, &mut under);
            self.text.top = true;
            // 设置里、侧边栏上弹的在最上面那层画
            if !sheet && !roams {
                self.draw_menu(&mut over);
            }
            self.draw_words(cr, &mut over);
            if self.page.is_none() && !self.on_file() {
                self.draw_find([cx + cw - 366.0, head + 8.0, 350.0, 42.0], &mut over);
            }
            self.text.top = false;
        }
        if self.at_aide() && !self.in_sheet() && !cover {
            let r = self.aide_field(self.split_aide(area).0);
            self.text.top = true;
            if !sheet && !roams {
                self.draw_menu(&mut over);
            }
            self.draw_words(r, &mut over);
            self.text.top = false;
        }
        if self.dropping && !cover {
            let r = if picking { self.aide_field(self.split_aide(area).0) } else { cr };
            self.text.top = true;
            let (k, lw, lh) = self.text.label("松开就附上", 15.0, true, None);
            over.push(Quad::fill(r, look::TINT, 16.0, NO_CLIP));
            self.text.push(Src::Label(k), r[0] + (r[2] - lw) / 2.0, r[1] + (r[3] - lh) / 2.0, NO_CLIP, look::INK);
            self.text.top = false;
        }
        // 单独一段的窗口、列表收着时没有左下角那行：断了、连不上写在上面，点了就再连
        let (status, fine) = self.state_line();
        if self.side() == 0.0 && !fine && self.place.is_some() && (self.folded || self.brain.conv.is_some()) {
            let (k, lw, lh) = self.text.label(&status, 12.0, false, Some(cw - 60.0));
            let r = [cx + (cw - lw) / 2.0 - 12.0, HEADER_H + 8.0, lw + 24.0, lh + 10.0];
            over.push(Quad::fill(r, look::AMBER_BG, 6.0, NO_CLIP));
            self.text.top = true;
            self.text.push(Src::Label(k), r[0] + 12.0, r[1] + 5.0, NO_CLIP, look::INK);
            self.text.top = false;
            if self.alone.is_some() || !self.brain.has_conn() && self.setup.is_none() {
                self.hits.push((r, Hit::Connect));
            }
        }
        self.draw_dragged(&mut over);
        // 翻上去了：一下回到最下面（正挑 @、/ 的时候让开，列表就在那儿）
        if !self.chat.at_bottom && !self.words.open() && !cover && self.viewing.is_none() && self.chat.msg_count() > 0 && (self.page.is_none() || self.at_aide() && !self.in_sheet()) {
            let r = [list[0] + list[2] / 2.0 - 17.0, list[1] + list[3] - 44.0, 34.0, 34.0];
            let over_it = self.over(r);
            over.push(Quad::new(r[0] - 1.0, r[1] - 1.0, 36.0, 36.0, rgba(look::FILL3, 1.0), 18.0, NO_CLIP));
            over.push(Quad::fill(r, if over_it { look::FILL2 } else { look::BG }, 17.0, NO_CLIP));
            self.text.top = true;
            // 下面有张卡片等着你
            self.text.push(Src::Icon(icon::Icon::Down, 16), r[0] + 9.0, r[1] + 9.0, NO_CLIP, if self.chat.cards > 0.0 { look::AMBER } else { look::SOFT });
            self.text.top = false;
            self.hits.push((r, Hit::Bottom));
        }
        for c in [Card::Files, Card::Web, Card::Term] {
            let right = self.draw_card(c, &mut under);
            match self.card_rect(c) {
                Some(r) if c == Card::Files => self.draw_files(r, right, &mut under),
                Some(r) if c == Card::Web => self.draw_web(r, right, &mut under),
                Some(r) => self.draw_terminal(r, right, &mut under),
                None => {}
            }
        }
        self.draw_file_find(&mut over);

        // ---- 智能体那张卡片：Agent 树 ----
        let time = self.started.elapsed().as_secs_f32();
        let mut scene_u = None;
        let mut card = None;
        let right = self.draw_card(Card::Tree, &mut under);
        if let Some(p) = self.card_rect(Card::Tree) {
            let telling = self.running_agent().is_some();
            let bar = self.bar();
            let hy = p[1] + bar / 2.0 - 14.0;
            let x = self.draw_looks(self.bar_left(p) + 8.0, hy, right, &mut under);
            let list = self.panel.look == Look::List;
            let line = if list { self.roster_note() } else { format!("干了 {}", fmt_t(self.panel.tree.s.end)) };
            let room = right - x - 18.0;
            if room > 50.0 {
                self.words(&line, 12.0, false, x + 10.0, hy + 6.5, room, NO_CLIP, look::DIM);
            }
            if list {
                self.draw_roster([p[0] + 1.0, p[1] + bar, p[2] - 2.0, p[3] - bar - if only { 0.0 } else { 6.0 }], &mut under);
            }
            let pn = &mut self.panel;
            // 矮得放不下两样时只画图
            let card_h = if p[3] < 340.0 { 14.0 } else { 160.0 + if telling { 40.0 } else { 0.0 } };
            let view = if list { [0.0; 4] } else if only { [0.0, bar, p[2], p[3] - bar - card_h] } else { [p[0] + 1.0, p[1] + bar + 2.0, p[2] - 2.0, p[3] - bar - 2.0 - card_h] };
            card = (card_h > 20.0 && !list).then_some([p[0] + 12.0, p[1] + p[3] - card_h + 4.0, p[2] - 24.0, card_h - 16.0]);
            pn.view_rect = view;
            self.lanes_at = (!list).then_some(self.hits.len());
            if !only && !list {
                under.push(Quad::new(view[0], view[1] - 2.0, view[2], 2.0, rgba(look::FILL2, 1.0), 0.0, NO_CLIP));
            }
            let s = &pn.tree.s;
            if list {
            } else if s.turns.is_empty() && s.agents.len() == 1 {
                card = None;
                let why = match () {
                    _ if self.crewed() => self.crew_void(),
                    _ if self.chat.msg_count() == 0 => "发一句话，它干的每一步会画在这里".into(),
                    _ => "这段会话是旧版 EDITH 存的，没记每一步的时间".into(),
                };
                let (k, lw, _) = self.text.label(&why, 13.0, false, Some(view[2] - 20.0));
                self.text.push(Src::Label(k), view[0] + (view[2] - lw) / 2.0, view[1] + view[3] * 0.4, NO_CLIP, look::FAINT);
            } else if pn.look == Look::Solid {
                self.text.top = true; // 名字压在自己的底板上
                // 光是往上加的，浅色底上看不见：这一块一直是黑的
                look::at_night(|| {
                    if card.is_none() && !only {
                        // 只画图时一直黑到卡片的圆角
                        under.push(Quad::new(view[0], view[1] + view[3] - 32.0, view[2], card_h + 31.0, rgba(look::BG, 1.0), 15.0, NO_CLIP));
                    }
                    under.push(Quad::fill(view, look::BG, 0.0, NO_CLIP));
                    let (u, inst) = pn.ov.frame(&pn.tree, view, scale, time, &mut self.text);
                    scene_u = Some((u, inst, view));
                    pn.ov.label_plates(&self.text, &mut over);
                });
                self.text.top = false;
            } else {
                if pn.tl.fit && pn.tree.follow {
                    pn.tl.reset(view[2] - 40.0, pn.tree.s.end.max(5.0));
                }
                pn.tl.draw(view, &pn.tree, &mut self.text, &mut under);
                for (key, shape, r) in &pn.tl.signs {
                    self.shapes.keep(key, *shape, *r, [view[0], view[1], view[0] + view[2], view[1] + view[3]]);
                }
            }
        }
        if let Some(r) = card {
            self.draw_agent_card(r, &mut under);
        }

        if self.viewing.is_some() {
            // 大图盖着的图标不用说是什么
            self.tip = None;
        }
        self.draw_viewing(w, h, &mut over);
        // ---- 设置 ----
        let (mut above, mut top) = (vec![Vec::new()], Vec::new());
        self.text.sheet = 1;
        if sheet {
            std::mem::swap(&mut self.page, &mut self.back);
            self.behind = false;
            if !asked && self.popup.is_none() {
                self.mouse = mouse;
            }
            // 弹着菜单：底下的按钮不跟着鼠标亮
            if self.menu.is_some() {
                self.mouse = (-1.0, -1.0);
            }
            above = self.draw_sheets(w, h);
        }
        self.text.top = true;
        if roams || sheet && self.menu.is_some() {
            self.mouse = mouse;
            self.draw_menu(&mut top);
        }
        self.update_ime_area();
        if asked {
            self.mouse = mouse;
            self.draw_ask(w, h, &mut top);
        }
        self.draw_frame(w, &mut top);
        if let Some((text, until)) = self.toast.clone() {
            if Instant::now() < until {
                // 一行放不下的折行
                let lines: Vec<_> = wrap(&text, 13.0, (cw - 80.0).min(620.0)).iter().map(|l| self.text.label(l, 13.0, false, None)).collect();
                let (lw, lh) = lines.iter().fold((0.0f32, 0.0), |(w, h), l| (w.max(l.1), h + l.2));
                let (tx, mut ty) = (cx + (cw - lw) / 2.0, HEADER_H + 14.0);
                top.push(Quad::new(tx - 14.0, ty - 6.0, lw + 28.0, lh + 12.0, rgba(look::FILL3, 1.0), ((lh + 12.0) / 2.0).min(16.0), NO_CLIP));
                for (k, _, h) in lines {
                    self.text.push(Src::Label(k), tx, ty, NO_CLIP, look::INK);
                    ty += h;
                }
                self.wake_by(until);
            } else {
                self.toast = None;
            }
        }

        self.mouse = mouse;
        if self.popup.is_none() {
            self.draw_ring(&mut top);
        }
        self.draw_popup(w, h, &mut top);
        let words = self.text.items.len();
        self.draw_tip(w, h, &mut top);
        self.tell_reader(words);
        (self.text.top, self.text.sheet) = (false, 0);
        for path in self.pictures.wanted() {
            if player::media(&path).is_some() { self.poster(path) } else { self.brain.read_file(&path) }
        }
        self.watch_web();

        // ---- 性能读数 ----
        if o.hud {
            let n = self.stats.cpu.len();
            let recent = &self.stats.cpu[n.saturating_sub(120)..];
            let cs = self.chat.stats;
            let hud = format!(
                "CPU {:.1} ms（p95 {:.1}）· 排版 {:.2} ms · 等 {:.1} ms · 占位 {} · 后台排 {}（队列 {}）· {} 段 · {:.2}M 字",
                recent.last().copied().unwrap_or(0.0),
                pct(recent, 0.95),
                cs.layout_ms,
                cs.wait_ms,
                cs.waiting,
                self.shaper.shaped,
                self.shaper.queued(),
                self.chat.segs.len(),
                self.chat.total_chars() as f64 / 1e6
            );
            let (k, lw, lh) = self.text.label(&hud, 11.0, false, None);
            let (hx, hy2) = (right - lw - 14.0, (HEADER_H - lh) / 2.0);
            if hx > cx + 340.0 {
                self.text.push(Src::Label(k), hx, hy2, NO_CLIP, look::FAINT);
            }
        }

        // 一层一层的底板：各从哪开始
        let mut all = vec![over];
        for sheet in above {
            all.extend([sheet, Vec::new()]); // 每张上面留一层，只有最上面那张的用得上
        }
        *all.last_mut().unwrap() = top;
        let mut at = vec![under.len()];
        for layer in all {
            under.extend(layer);
            at.push(under.len());
        }
        self.on_gpu(|s| s.put_up(o, &under, &at, scene_u, t_frame, waited)).unwrap_or(true)
    }

    /// 摆好的交给显卡，画到窗口上。还接着跑吗
    fn put_up(&mut self, o: &Opts, under: &[Quad], at: &[usize], scene_u: Option<(scene3d::Uniform, Vec<scene3d::Inst>, [f32; 4])>, t_frame: Instant, waited: f64) -> bool {
        let scale = self.scale();
        let (w, h) = self.logical();
        self.quads.upload(&self.gpu.device, &self.gpu.queue, [w, h], scale, under);
        if let Some(c) = &self.corners {
            c.upload(&self.gpu.queue, [w, h], scale, self.round());
        }
        self.pictures.upload(&self.gpu.queue, [w, h], scale);
        self.shapes.upload(&self.gpu.device, &self.gpu.queue, [w, h], scale);
        if let Some(after) = self.shapes.again() {
            self.wake_by(Instant::now() + after);
        }
        if let Some((u, inst, _)) = &scene_u {
            self.panel.scene.update(&self.gpu.device, &self.gpu.queue, u, inst);
        }
        let t_prep = Instant::now();
        {
            let chat = &self.chat;
            let composer = &self.composer;
            let (page, back, side, find, tell, web) = (&self.page, &self.back, &self.side, &self.find, &self.tell, &self.web);
            let res = (self.gpu.config.width, self.gpu.config.height - self.sunk);
            self.text.prepare(&self.gpu.device, &self.gpu.queue, res, scale, |s| match s {
                Src::Piece(i, k) => chat.segs.get(i).and_then(|x| x.pieces.get(k)).map(|p| (&p.buffer, &p.maths[..])),
                Src::Field(i) => pages::field_of(page, back, side, find, tell, web, i).map(|f| (&f.buffer, &[][..])),
                Src::Composer => Some((&composer.buffer, &[])),
                Src::Label(_) | Src::Icon(..) => None,
            });
        }
        self.dbg_prep_ms = t_frame.elapsed().as_secs_f64() * 1000.0;
        self.dbg_text_ms = t_prep.elapsed().as_secs_f64() * 1000.0;
        let t_acq = Instant::now();
        let frame = match self.gpu.frame() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            // 画面连着的那头没了（设备没了也是这么说）：过一会儿从头来
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Validation => {
                self.gpu.lost.store(true, std::sync::atomic::Ordering::Relaxed);
                self.wake_by(Instant::now() + Duration::from_millis(200));
                return true;
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                let (fw, fh) = (self.gpu.config.width, self.gpu.config.height);
                self.gpu.resize(fw, fh);
                return true;
            }
            // 整个被挡住：没得画，到点了照样退
            _ => return o.quit_after.is_none_or(|t| self.started.elapsed().as_secs_f32() < t),
        };
        let acquire = t_acq.elapsed().as_secs_f64() * 1000.0;
        let view = scene_u.map(|(_, _, view)| view);
        self.laid = Some((at.to_vec(), view));
        // 刚开起来，有的着色器还没编好（gfx::Later）：先不画它，过一会儿补上
        if !self.shapes.ready() || view.is_some() && !self.panel.scene.ready() {
            self.wake_by(Instant::now() + Duration::from_millis(30));
        }
        self.paint(&frame.texture, at, view);
        let total = t_frame.elapsed().as_secs_f64() * 1000.0 - acquire;
        if total - waited > 12.0 && std::env::var("EDITH_DEBUGCHAT").is_ok() {
            eprintln!(
                "慢帧 f{} {:.1} ms：轮询+事件 {:.1}，排版 {:.1}（同步排 {} 段），等 {:.1}，提交前 {:.1}（其中文字准备 {:.1}）",
                self.frame_no,
                total - waited,
                self.dbg_poll_ms,
                self.chat.stats.layout_ms,
                self.chat.stats.sync_shaped,
                waited,
                self.dbg_prep_ms,
                self.dbg_text_ms
            );
        }
        if o.hud && (self.bench_ready || o.bench.is_none()) {
            self.stats.cpu.push(total - waited);
            self.stats.frame.push(total);
            self.stats.layout.push(self.chat.stats.layout_ms);
        }
        self.frame_no += 1;
        let mut quit = false;
        if let Some(secs) = o.quit_after {
            if self.started.elapsed().as_secs_f32() >= secs {
                if let Some(path) = &o.shot {
                    gfx::capture(&self.gpu, &frame.texture, path);
                }
                println!("输入框：{:?}　组字：{:?}", self.composer.text, self.composer.preedit);
                if std::env::var("EDITH_DUMP").is_ok() {
                    let (rows, (msgs, _)) = (self.brain.rows(), self.brain.messages());
                    let how = brain::How { open: &self.open, full: self.kept.borrow().full(), asks: self.brain.asks() };
                    for (m, r) in msgs.iter().zip(&rows) {
                        println!("--- {} 用户={}", m.id, m.user);
                        for l in brain::view(m, r, false, &how).lines {
                            println!("{}", format!("{l:?}").chars().take(160).collect::<String>());
                        }
                    }
                }
                if let Some(text) = self.chat.selected_text() {
                    println!("选中：{text:?}");
                }
                quit = true;
            }
        } else if let Some(path) = &o.shot
            && self.frame_no == o.shot_after && self.gpu.can_capture
        {
            gfx::capture(&self.gpu, &frame.texture, path);
            quit = o.bench.is_none();
        }
        #[cfg(target_os = "linux")]
        self.cast();
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        proto::mark(|| format!("画 {:.1}", total - waited));
        self.text.trim();
        self.settle_cursor();
        self.slips = 0;
        self.keep_spinning();
        if let Some(b) = o.bench.as_deref()
            && self.bench_done(b, o)
        {
            self.report(o);
            quit = true;
        }
        !quit
    }

    /// 把摆好的画上去。at：各层底板从哪开始；scene：3D 总览在哪
    fn paint(&self, texture: &wgpu::Texture, at: &[usize], scene: Option<[f32; 4]>) {
        let scale = self.scale();
        let view_tex = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        {
            // 侧边栏那一条留着透的底，别处 redraw 开头铺了一块
            let bg = if self.gpu.clear && self.side() > 0.0 { [0.0; 4] } else { rgba(look::BG, 1.0) };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_tex,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: bg[0] as f64, g: bg[1] as f64, b: bg[2] as f64, a: bg[3] as f64 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // 最大化时最上面几行在屏幕外面：都从它下面画起
            let (fw, fh, sunk) = (self.gpu.config.width, self.gpu.config.height, self.sunk as f32);
            pass.set_viewport(0.0, sunk, fw as f32, fh as f32 - sunk, 0.0, 1.0);
            self.quads.draw(&mut pass, 0..at[0]);
            if let Some(view) = &scene {
                let vx = (view[0] * scale).max(0.0);
                let vy = (view[1] * scale).max(0.0) + sunk;
                let vw = (view[2] * scale).min(fw as f32 - vx).max(1.0);
                let vh = (view[3] * scale).min(fh as f32 - vy).max(1.0);
                pass.set_viewport(vx, vy, vw, vh, 0.0, 1.0);
                pass.set_scissor_rect(vx as u32, vy as u32, vw as u32, vh as u32);
                if self.panel.scene.ready() {
                    self.panel.scene.draw(&mut pass);
                }
                pass.set_viewport(0.0, sunk, fw as f32, fh as f32 - sunk, 0.0, 1.0);
                pass.set_scissor_rect(0, 0, fw, fh);
            }
            self.pictures.draw(&mut pass, false);
            self.text.render(&mut pass, 0);
            if self.shapes.ready() {
                self.shapes.draw(&mut pass);
            }
            self.quads.draw(&mut pass, at[0]..at[1]);
            self.pictures.draw(&mut pass, true);
            self.text.render(&mut pass, 1);
            for layer in 2..at.len() {
                self.quads.draw(&mut pass, at[layer - 1]..at[layer]);
                self.text.render(&mut pass, layer);
            }
            if let Some(c) = &self.corners
                && self.round() > 0.0
            {
                c.draw(&mut pass);
            }
        }
        crash::slip();
        self.gpu.queue.submit(Some(enc.finish()));
    }

    fn bench_done(&mut self, b: &str, o: &Opts) -> bool {
        match b {
            "open" => self.opened.full_ms.is_some(),
            "stream" => {
                if self.bench_frames > 1 && self.sent_at.is_some() && !self.brain.generating() && self.brain.events > 2 {
                    self.stream_done_frames += 1;
                }
                self.stream_done_frames > 30 || self.bench_frames >= o.frames * 10
            }
            _ => self.bench_frames >= o.frames,
        }
    }

    fn report(&self, o: &Opts) {
        let s = &self.stats;
        let skip = 3.min(s.cpu.len());
        let cpu = &s.cpu[skip..];
        let fr = &s.frame[skip..];
        let lay = &s.layout[skip..];
        let iv = &s.interval[skip.min(s.interval.len())..];
        println!(
            "{{\"bench\":\"{}\",\"open_reply_ms\":{:.0},\"open_build_ms\":{:.1},\"open_full_ms\":{:.0},\"frames\":{},\"cpu_p50\":{:.2},\"cpu_p95\":{:.2},\"cpu_max\":{:.2},\"frame_p95\":{:.2},\"frame_max\":{:.2},\"layout_p95\":{:.2},\"interval_p50\":{:.2},\"interval_p95\":{:.2},\"over_16ms\":{},\"placeholder_frames\":{},\"bg_shaped\":{},\"bg_ms_avg\":{:.2},\"msgs\":{},\"segs\":{},\"chars\":{},\"events\":{},\"in_kb\":{}}}",
            o.bench.as_deref().unwrap_or(""),
            self.brain.reply_ms,
            self.opened.build_ms,
            self.opened.full_ms.unwrap_or(-1.0),
            cpu.len(),
            pct(cpu, 0.5),
            pct(cpu, 0.95),
            pct(cpu, 1.0),
            pct(fr, 0.95),
            pct(fr, 1.0),
            pct(lay, 0.95),
            pct(iv, 0.5),
            pct(iv, 0.95),
            fr.iter().filter(|x| **x > 16.0).count(),
            s.waiting_frames,
            self.shaper.shaped,
            if self.shaper.shaped > 0 { self.shaper.shape_ms / self.shaper.shaped as f64 } else { 0.0 },
            self.chat.msg_count(),
            self.chat.segs.len(),
            self.chat.total_chars(),
            self.brain.events,
            self.brain.bytes_in() / 1024
        );
    }

    // ---------------- 鼠标 ----------------

    /// 在输入框里按下：光标到那里，双击选词、三击全选
    fn press_text(&mut self, hold: Hold, x: f32, y: f32) {
        let n = self.clicked(x, y);
        let at = self.text_at(&hold, x, y);
        self.chat.sel = None;
        let shift = self.mods.shift_key();
        let c = self.field();
        match n {
            1 if shift => {
                let from = c.selection().map_or(c.cursor, |r| if r.start == c.cursor { r.end } else { r.start });
                c.select(from, at);
            }
            1 => c.select(at, at),
            2 => {
                let r = chat::word_at(&c.text, at);
                c.select(r.start, r.end);
            }
            _ => {
                let end = c.text.len();
                c.select(0, end);
            }
        }
        self.hold = hold;
        self.relayout_composer();
    }

    fn text_at(&self, hold: &Hold, x: f32, y: f32) -> usize {
        match hold {
            Hold::Field(i) if self.field_at(*i).is_some() => {
                let f = self.field_at(*i).unwrap();
                let r = self.hits.iter().rev().find(|h| h.1 == Hit::Field(*i)).map_or([0.0; 4], |h| h.0);
                if f.wide.is_some() {
                    return f.index_at(x - r[0] - 10.0, y - r[1] - 8.0 + f.scroll);
                }
                let off = (f.caret.0 - (r[2] - 24.0)).max(0.0);
                f.index_at(x - r[0] - 10.0 + off, 1.0)
            }
            _ => {
                let r = self.composer_rect();
                self.composer.index_at(x - r[0] - TEXT_X, y - r[1] - 12.0 + self.composer.scroll)
            }
        }
    }

    /// 连着点了几下（1 / 2 / 3）
    fn clicked(&mut self, x: f32, y: f32) -> u32 {
        let (t, at, n) = self.clicks;
        let again = t.elapsed() < Duration::from_millis(400) && (at.0 - x).abs() + (at.1 - y).abs() < 5.0;
        let n = if again { n % 3 + 1 } else { 1 };
        self.clicks = (Instant::now(), (x, y), n);
        n
    }

    fn press_chat(&mut self, x: f32, y: f32) {
        let n = self.clicked(x, y);
        let target = self.chat.target(x, y);
        let had: Option<(Pos, Pos)> = self.chat.sel;
        let Some(pos) = self.chat.hit(x, y).filter(|_| y > HEADER_H.max(self.chat_rect[1])) else { return };
        // 按住 Shift 点：从原来那头选到这里
        self.chat.sel = Some((had.filter(|_| self.mods.shift_key()).map_or(pos, |s| s.0), pos));
        if n > 1 {
            self.chat.select_word(pos, n == 3);
            return;
        }
        let end = self.composer.cursor;
        self.composer.select(end, end);
        self.hold = Hold::Chat(target);
    }

    /// 鼠标在这里该是什么样子
    fn cursor_at(&self, x: f32, y: f32) -> CursorIcon {
        let hit = self.hits.iter().rev().find(|h| inside(h.0, x, y));
        match hit.map(|h| h.1) {
            _ if self.edge_cursor(x, y).is_some() => self.edge_cursor(x, y).unwrap(),
            // 右键菜单盖着底下的
            Some(_) if hit.is_some_and(|h| self.in_popup(h.0)) => CursorIcon::Pointer,
            _ if self.popup.is_some() => CursorIcon::Default,
            Some(Hit::Sheet | Hit::Web(web::Do::Page)) => CursorIcon::Default,
            _ if self.side_edge(x, y) => CursorIcon::ColResize,
            _ if self.card_cursor(x, y).is_some() => self.card_cursor(x, y).unwrap(),
            _ if self.file_edge(x, y) => CursorIcon::ColResize,
            _ if self.rail_at(x, y).is_some() => CursorIcon::Default,
            Some(Hit::Composer | Hit::Field(_) | Hit::Code) => CursorIcon::Text,
            Some(_) => CursorIcon::Pointer,
            None if self.card_on(Card::Term) && inside(self.terms.rect, x, y) => CursorIcon::Text,
            None if y < HEADER_H || (self.page.is_some() && !self.aide.shown) || !inside(self.list_rect, x, y) => CursorIcon::Default,
            None if self.chat.target(x, y).is_some() => CursorIcon::Pointer,
            None if self.chat.on_words(x, y) => CursorIcon::Text,
            None => CursorIcon::Default,
        }
    }

    /// 鼠标没动、底下的东西换了（弹窗出来、收起来，翻了页）：样子跟着换
    fn settle_cursor(&mut self) {
        let icon = self.cursor_at(self.mouse.0, self.mouse.1);
        if self.hold == Hold::None && self.wear(icon) {
            self.window.request_redraw();
        }
    }

    /// 换鼠标的样子；能拖的那条线要跟着亮起来、暗下去的回 true
    fn wear(&mut self, icon: CursorIcon) -> bool {
        if icon == self.cursor {
            return false;
        }
        self.window.set_cursor(icon);
        [icon, std::mem::replace(&mut self.cursor, icon)].contains(&CursorIcon::ColResize)
    }

    /// 动了鼠标；要重画回 true
    fn moved(&mut self, x: f32, y: f32) -> bool {
        self.move_on_web(x, y);
        let icon = if self.hold != Hold::None { self.cursor } else { self.cursor_at(x, y) };
        let edge = self.wear(icon);
        let on_rail = self.rail_at(x, y).map(|r| r.of);
        let slid = on_rail != std::mem::replace(&mut self.on_rail, on_rail);
        match self.hold.clone() {
            // 菜单开着：指着哪项算哪项，不管它盖在什么上面
            Hold::None if self.menu.is_some() => {
                self.over_menu(x, y);
                true
            }
            Hold::None if self.popup.is_some() => true,
            Hold::None => slid || edge || y < HEADER_H || self.tipping.is_some() || self.card_full() || !self.on_chat(x, y) || self.page.is_some() || y > self.composer_rect()[1] || self.over_changed(x, y) || x < self.side() || self.panel.tl.drag.is_some() || self.panel.ov.drag.is_some(),
            Hold::Chat(_) => {
                let (at, clicks) = (self.clicks.1, self.clicks.2);
                if (at.0 - x).abs() + (at.1 - y).abs() > 4.0 && clicks == 1 {
                    self.hold = Hold::Chat(None);
                }
                self.drag_to(x, y);
                true
            }
            Hold::Code => {
                self.drag_code(x, y);
                true
            }
            Hold::Row(..) => {
                let icon = if self.dragging_row().is_some() { CursorIcon::Grabbing } else { self.cursor };
                self.wear(icon);
                true
            }
            Hold::Rail(..) => {
                self.drag_rail(x, y);
                true
            }
            Hold::CardEdge(i) => {
                self.drag_card_edge(i, x, y);
                true
            }
            Hold::FileEdge => {
                self.drag_file_edge(x);
                true
            }
            Hold::SideEdge => {
                self.kept.borrow_mut().widen_side(Some(x));
                true
            }
            Hold::Terminal | Hold::TerminalMouse(_) => {
                self.drag_terminal(x, y);
                true
            }
            Hold::Web(_) => false,
            hold => {
                let at = self.text_at(&hold, x, y);
                let c = self.field();
                let from = c.selection().map_or(c.cursor, |r| if r.start == c.cursor { r.end } else { r.start });
                c.select(from, at);
                self.relayout_composer();
                true
            }
        }
    }

    /// 鼠标移到（移出）哪条话、补全的哪项上了；要重画回 true
    fn over_changed(&mut self, x: f32, y: f32) -> bool {
        if self.words.holds(x, y) {
            if let Some(Hit::Word(i)) = self.hits.iter().rev().find(|h| inside(h.0, x, y)).map(|h| h.1) {
                self.words.point(i);
            }
            return true;
        }
        let over = self.chat.bubble_at(x, y);
        over.is_some() || over != self.over_msg
    }

    /// 松开：没拖动的点击在这里算
    fn release(&mut self, o: &Opts) {
        self.release_terminal();
        self.release_web();
        self.release_row();
        let Hold::Chat(Some(target)) = std::mem::replace(&mut self.hold, Hold::None) else { return };
        self.chat.sel = None;
        match target {
            Target::Toggle(key) if key.starts_with(doc::FILE) => {
                let path = &key[doc::FILE.len()..];
                if brain::is_image(path) {
                    let path = self.brain.full(path);
                    self.show_file(path);
                } else {
                    self.view_file(path);
                }
            }
            Target::Toggle(key) if key.starts_with(doc::MINE) => self.aide.was_me(&key[doc::MINE.len()..]),
            Target::Toggle(key) if self.visit_crew(&key) => {}
            Target::Toggle(key) => self.flip_row(key),
            Target::Link(url) if url.starts_with("https://") || url.starts_with("http://") => open_url(&url),
            Target::Link(url) if url.starts_with(kin::GOTO) => self.visit(&url[kin::GOTO.len()..], o),
            Target::Link(path) => {
                let path = path.strip_prefix("file://").unwrap_or(&path);
                if viewer::file_ref(path).is_some() {
                    self.view_file(path);
                }
            }
            Target::Picture(path) => self.viewing = Some(path),
            Target::Media(path) => {
                self.heard = None;
                self.play(&path);
            }
            Target::CopyCode(seg, piece) => {
                let code = self.chat.code_at(seg, piece);
                self.copy(code);
            }
        }
    }

    /// 对话里的一行：收着的展开，展开着的收起
    pub fn flip_row(&mut self, key: String) {
        if self.turn_row(&key) {
            self.chat.opened = Some(key);
        }
        // 点的那行留在原处，内容往下撑开
        self.chat.at_bottom = false;
        self.brain.changed = self.brain.changed.max(Changed::All);
        self.touch_aide();
        self.sync_chat();
    }

    /// 最晚到这时候重画一次
    pub fn wake_by(&mut self, at: Instant) {
        self.wake_at = Some(self.wake_at.map_or(at, |t| t.min(at)));
    }

    fn needs_frames(&self, o: &Opts) -> bool {
        let dragging = matches!(self.hold, Hold::Chat(_)) && self.chat.sel.is_some() && (self.mouse.1 < self.list_rect[1] || self.mouse.1 > self.list_rect[1] + self.list_rect[3]);
        dragging || self.hold == Hold::Code || o.steps_left() || o.bench.is_some() || (o.shot.is_some() && self.frame_no < o.shot_after)
    }
}

impl App {
    /// 开一个窗口。from：从哪个窗口开的（没有就是刚启动）；dir：那台机器上的哪个目录（没有就同一个）；alone：只有这一段会话；only：只有一张卡片；at：放在哪
    fn open_window(&mut self, el: &ActiveEventLoop, from: Option<usize>, to: Option<Place>, alone: Option<String>, only: Option<Card>, at: Option<PhysicalPosition<f64>>) {
        let t0 = Instant::now();
        self.opened += 1;
        let post = Post { proxy: self.proxy.clone(), win: self.opened };
        let places = Places::load(self.o.config.as_deref());
        if from.is_none() {
            machines::load(&places.dir(), &places.recent);
            self.fleet.borrow_mut().recall(&places.dir());
        }
        let kept = from.map_or_else(|| Rc::new(RefCell::new(kept::Kept::load(&places.dir()))), |i| self.windows[i].kept.clone());
        let mut o = if from.is_some() { self.o.quiet(self.opened) } else { self.o.clone() };
        if let Some(c) = only {
            (o.width, o.height) = if c == Card::Term { (860.0, 560.0) } else { (1100.0, 800.0) };
        } else if alone.is_some() {
            (o.width, o.height) = (720.0, 780.0);
        }
        let main = only.is_none() && alone.is_none();
        if !(main && o.sized) {
            (o.width, o.height) = kept.borrow().size((o.width, o.height), main, el);
        }
        // 指定了深浅色的：垫在侧边栏后面的那层跟着
        let theme = o.look.as_ref().map(|l| if l.ends_with("dark") { winit::window::Theme::Dark } else { winit::window::Theme::Light });
        let back = Some(()).filter(|_| from.is_none()).and_then(|_| kept.borrow_mut().returns()).filter(|_| o.back);
        let seat = back.as_ref().map_or(Default::default(), |b| b.seat);
        let attrs = frame::bare(Window::default_attributes().with_active(seat == update::Seat::Front)).with_title("EDITH").with_theme(theme).with_inner_size(LogicalSize::new(o.width, o.height));
        let attrs = match (from, at) {
            (None, _) if o.sized => attrs,
            (None, _) => kept.borrow().place(attrs, (o.width, o.height), el),
            (_, Some(at)) => attrs.with_position(at),
            // 从哪个窗口开的，就错开一点放
            (Some(i), None) => match kept::beside(&self.windows[i].window, (o.width, o.height)) {
                Some(p) => attrs.with_position(p),
                None => attrs,
            },
        };
        let step = proto::slow("做窗口");
        let window = Arc::new(el.create_window(attrs.with_visible(false)).expect("window"));
        #[cfg(windows)]
        frame::badge(&window);
        #[cfg(windows)]
        let dpi = window.scale_factor();
        let reader = reader::Reader::new(el, &window, &post);
        let zoom = from.map_or_else(|| kept.borrow().zoom(), |i| self.windows[i].zoom);
        let folded = from.map_or_else(|| kept.borrow().folded(), |i| self.windows[i].folded);
        let (scheme, dark) = match o.look.as_deref().and_then(|l| l.split_once(',')) {
            _ if from.is_some() => from.map(|i| (self.windows[i].scheme.clone(), self.windows[i].dark)).unwrap(),
            Some((name, mode)) => (name.to_string(), mode == "dark"),
            None => (places.scheme(), system_dark(&window)),
        };
        // 找显卡、备字体要零点几秒，窗口先露出来：底色得是对的，不然深色的先白一下
        look::put_on(&scheme, dark);
        #[cfg(windows)]
        {
            let side = if main && !folded { kept.borrow().side().unwrap_or(windows::USUAL) } else { 0.0 };
            caption::looks(&window, side * zoom * dpi as f32, [0.0; 2]);
            frame::seat(&window);
        }
        if seat != update::Seat::Hidden {
            window.set_visible(true);
        }
        // X11 上还没露出来时说「铺满」没人理：露出来再说一遍
        #[cfg(target_os = "linux")]
        if from.is_none() && !o.sized && kept.borrow().maximized() && on_x11(el) {
            window.set_maximized(true);
        }
        #[cfg(target_os = "linux")]
        if self.drops.is_none() {
            self.drops = drops::Drops::new(&window, self.proxy.clone());
        }
        #[cfg(not(windows))]
        frame::seat(&window);
        window.set_ime_allowed(true);
        let p = post.clone();
        let wake = Arc::new(move || {
            let _ = p.send_event(UserEvent::Wake);
        });
        drop(step);
        let step = proto::slow("找显卡");
        self.ungear();
        // 已经开着别的窗口的：显卡这会儿正好没了，过一会儿自己画上
        let gpu = Gpu::new(&window, el.owned_display_handle(), wake.clone()).unwrap_or_else(|e| if self.windows.is_empty() { crash::no_picture(&e) } else { Gpu::none(&window, el.owned_display_handle(), wake) });
        eprintln!("GPU：{}（{:?}），能截图：{}", gpu.adapter_name, gpu.config.format, gpu.can_capture);
        // 收着的没有大小，备好了画的地方再收
        if seat == update::Seat::Down {
            window.set_minimized(true);
        }
        drop(step);
        let step = proto::slow("备好画的");
        let quads = QuadRenderer::new(&gpu.device, gpu.config.format);
        let corners = gpu.cuts.then(|| gfx::Corners::new(&gpu.device, gpu.config.format));
        let mut shapes = shapes::Shapes::new(&gpu.device, gpu.config.format);
        shapes.soft = gpu.soft;
        drop(step);
        let step = proto::slow("备好字");
        let mut text = TextSys::new(&gpu.device, &gpu.queue, gpu.config.format, window.scale_factor() > 1.25);
        let p = post.clone();
        let shaper = Shaper::new(&text.fs, move || {
            let _ = p.send_event(UserEvent::Wake);
        });
        let composer = Composer::new(&mut text.fs, chat::FONT);
        let side = Side::new(&mut text.fs);
        let find = find::Find::new(&mut text.fs);
        let tell = Composer::new(&mut text.fs, 13.0);
        let sink = Composer::new(&mut text.fs, 14.0);
        let p = post.clone();
        let pictures = Pictures::new(&gpu.device, gpu.config.format, move || {
            let _ = p.send_event(UserEvent::Wake);
        });
        let mut scene = Scene3d::new(&gpu.device, gpu.config.format);
        let tree = Tree { s: brain::Brain::new().session(), now: 0.0, sel: 0, follow: true };
        look::put_on("", true); // 3D 的底图先画上；用哪套下面再定
        let mut ov = Overview3d::new();
        scene.set_statics(&gpu.device, &gpu.queue, &look::at_night(|| ov.setup(&tree.s)));
        let mut tl = Timeline2d::new();
        tl.reset(o.width as f32 * 0.34, tree.s.end);
        let look = o.panel.unwrap_or(kept.borrow().agents());
        let panel = Panel { tree, tl, ov, scene, look, pick: None, view_rect: [0.0; 4], shown: o.tree, conv: None, version: u64::MAX };
        drop(step);
        // 命令行给了就开那个；没给就接着开上次的
        let place = match (&o.ssh, o.dir.as_str()) {
            _ if from.is_some() => from.and_then(|i| self.windows[i].place.clone()).map(|p| to.unwrap_or(p)),
            (Some(host), dir) => Some(Place { host: Some(host.clone()), dir: if dir.is_empty() { "~".into() } else { dir.into() } }),
            (None, "") => places.recent.first().cloned(),
            // 主机:目录（C:\\ 不是主机）
            (None, dir) => Some(match dir.split_once(':') {
                Some((host, dir)) if host.len() > 1 && !host.contains(['/', '\\']) => Place { host: Some(host.into()), dir: if dir.is_empty() { "~".into() } else { dir.into() } },
                _ => local(dir),
            }),
        };
        look::put_on(&scheme, dark);
        let mut st = State {
            scheme,
            dark,
            #[cfg(target_os = "linux")]
            shade: shade::Shade::new(&window, el.owned_display_handle()),
            window,
            gpu,
            slips: 0,
            quads,
            corners,
            sunk: 0,
            squeezed: None,
            #[cfg(windows)]
            menu_due: false,
            text,
            shaper,
            chat: Chat::new(),
            composer,
            terms: Default::default(),
            files: Default::default(),
            aide: Default::default(),
            carrying: None,
            storing: Vec::new(),
            player: None,
            heard: None,
            bars: Vec::new(),
            stages: Vec::new(),
            rest: None,
            news: None,
            over: None,
            wanted: None,
            dictation: None,
            need: None,
            fitting: None,
            reading: None,
            talking: None,
            recording: None,
            proxy: post.clone(),
            panel,
            cards: cards::Cards::new(only),
            mods: ModifiersState::empty(),
            mouse: (0.0, 0.0),
            hits: Vec::new(),
            ring: None,
            reader: Some(reader),
            names: Vec::new(),
            poke: false,
            stepping: None,
            zones: Vec::new(),
            lanes_at: None,
            roster: Default::default(),
            stats: Stats::default(),
            frame_no: 0,
            last: Instant::now(),
            started: Instant::now(),
            bench_frames: 0,
            chat_rect: [0.0; 4],
            list_rect: [0.0; 4],
            side_scroll: 0.0,
            rails: Vec::new(),
            on_rail: None,
            brain: Brain::new(),
            retries: 0,
            redial: None,
            cut: None,
            line: None,
            moved: false,
            met: None,
            picked: false,
            opened: OpenTiming::default(),
            sent_at: None,
            stream_done_frames: 0,
            bench_ready: false,
            dbg_poll_ms: 0.0,
            dbg_prep_ms: 0.0,
            dbg_text_ms: 0.0,
            place,
            places,
            page: None,
            back: None,
            behind: false,
            deep: 0,
            asking: None,
            ime_area: Cell::new(None),
            x11: on_x11(el),
            #[cfg(windows)]
            dpi,
            #[cfg(windows)]
            crossed: false,
            typing_at: (false, None),
            tab: settings::Tab::General,
            tabs: Default::default(),
            kinds: 0,
            unfolded: String::new(),
            side,
            words: Default::default(),
            find,
            tell,
            telling: false,
            sink,
            web: Default::default(),
            pictures,
            viewing: None,
            viewed: Default::default(),
            quiz: quiz::Quiz::default(),
            fresh: None,
            stirred: Instant::now(),
            focused: false, // 真到了前面系统会来说；一开始就被别的窗口挡着的，什么也不会说
            asked_model: false,
            autos: from.is_none(),
            open: HashSet::new(),
            unnoted: Vec::new(),
            hold: Hold::None,
            clicks: (Instant::now(), (-9.0, -9.0), 0),
            grab: None,
            held: None,
            toast: None,
            wake_at: None,
            keep_at: None,
            mine: kept::Mine::default(),
            eager: Vec::new(),
            shapes,
            strip: Default::default(),
            asks: Vec::new(),
            spin_at: None,
            spinning: false,
            laid: None,
            cursor: CursorIcon::Default,
            menu: None,
            gone: Vec::new(),
            popup: None,
            editing: None,
            over_msg: None,
            tip: None,
            tipping: None,
            dropping: false,
            setup: None,
            installed: HashSet::new(),
            upgraded: HashMap::new(),
            refreshed: HashMap::new(),
            update: from.map_or_else(Default::default, |i| self.windows[i].update.clone()),
            updater: from.and_then(|i| self.windows[i].updater.clone()),
            relaunch: false,
            quits: None,
            zoom,
            folded,
            alone,
            elsewhere: HashSet::new(),
            want: None,
            closing: false,
            hidden: seat == update::Seat::Hidden,
            anew: false,
            covered: false,
            dressed: false,
            front: true,
            kept,
            fleet: self.fleet.clone(),
        };
        match only {
            // 里面跑着的马上搬过来（windows.rs），不先开一个空的
            Some(Card::Term) => (st.terms.shown, st.terms.focused) = (true, true),
            Some(c) => st.show_card(c),
            None => {}
        }
        st.fit_least();
        st.unpark();
        if st.place.is_none() {
            st.pick_place();
        }
        if from.is_none() {
            shell::ready(&st.places.dir());
        }
        // 远程的连上要一会儿：上次有哪些会话先列着
        if let Some(place) = st.place.clone().filter(|p| p.host.is_some() && st.alone.is_none()) {
            let (lists, _) = st.fleet.borrow_mut().take(place.host.as_deref());
            st.brain.take_lists(lists, &place.dir);
        }
        if let Some(back) = back {
            st.comes_back(back, &o);
        }
        st.brain.away = st.hidden;
        st.connect(&o, &post);
        if from.is_none() {
            if let Some(log) = crash::last(&st.places.dir()) {
                st.say(format!("上次是出错退出的，写了一半的话还在。记录：{}", log.display()));
            }
            if let Some(why) = &o.update_failed {
                // 刚打开，多留一会儿；会话列表下面、设置里也写着
                st.update = update::Step::Failed(why.clone());
                st.toast = Some((format!("新版本没换成：{why}"), Instant::now() + Duration::from_secs(8)));
            }
            let p = Post { win: 0, ..post.clone() };
            let auto = st.kept.borrow().updates();
            st.updater = update::watch(st.places.dir().join("packages"), auto, o.update_failed.clone(), move |step| {
                let _ = p.send_event(UserEvent::Update(step));
            });
        }
        eprintln!("启动到第一帧前：{:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
        st.window.request_redraw();
        self.windows.push(st);
    }
}

#[cfg(target_os = "linux")]
fn system_dark(_: &Window) -> bool {
    desktop_theme::dark()
}

#[cfg(not(target_os = "linux"))]
fn system_dark(window: &Window) -> bool {
    window.theme() == Some(winit::window::Theme::Dark)
}

impl ApplicationHandler<(u32, UserEvent)> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.windows.is_empty() {
            self.open_window(el, None, None, None, None, None);
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, (win, ev): (u32, UserEvent)) {
        let _s = proto::slow("收事件");
        if let UserEvent::Tray(id) = &ev {
            return self.picked_tray(el, id);
        }
        if let UserEvent::Fleet = &ev {
            return self.fleet.borrow_mut().poll(&self.o);
        }
        if let UserEvent::Act(req) = &ev {
            let Some(id) = self.windows.iter_mut().find(|s| s.proxy.win == win).and_then(|s| s.act(req).then(|| s.window.id())) else { return };
            for st in self.windows.iter_mut().filter(|s| s.window.id() == id) {
                st.poke = true;
            }
            self.press_there(el, id);
            self.windows.iter_mut().filter(|s| s.window.id() == id).for_each(|s| s.act_text(req));
            return;
        }
        let mut ev = Some(ev);
        for st in self.windows.iter_mut().filter(|s| win == 0 || s.proxy.win == win) {
            let (o, post) = (self.o.clone(), st.proxy.clone());
            match ev.take() {
                // 中间人回来、已经连过一次的，以前约的不算
                Some(UserEvent::Reconnect) if !st.brain.has_conn() && st.redial.is_some_and(|at| at <= Instant::now()) => st.connect(&o, &post),
                Some(UserEvent::Files(files)) => st.attach(files),
                Some(UserEvent::Photo(name, Some(bytes))) => st.take_bytes(&name, Ok(bytes)),
                Some(UserEvent::Photo(name, None)) => st.say(format!("{name} 打不开")),
                Some(UserEvent::Voice(file)) => st.new_timbre(file),
                Some(UserEvent::Update(step)) => {
                    st.update = step.clone();
                    // 等着它的：下好就换
                    if step.ready().is_some_and(|r| r.now) {
                        st.quits = Some((true, false));
                    }
                    ev = Some(UserEvent::Update(step)); // 每个窗口都知道
                }
                #[cfg(target_os = "linux")]
                Some(UserEvent::Dark(on)) if o.look.is_none() => {
                    st.dark = on;
                    st.dress();
                    ev = Some(UserEvent::Dark(on));
                }
                Some(UserEvent::Setup(text)) if st.setup.is_some() => st.setup = Some(text),
                Some(UserEvent::LoggedIn(host, done)) => {
                    if st.logged_in(&host, done) {
                        st.connect(&o, &post);
                    }
                }
                Some(UserEvent::Added(m, done)) => {
                    if let Some(place) = st.added(m, done) {
                        st.head_to(place, &o, &post);
                    }
                }
                Some(UserEvent::Gone(dirs)) => st.gone = dirs,
                Some(UserEvent::Managed(done)) => st.managed(done),
                Some(UserEvent::Installed(host, want, done)) => st.installed(host, want, done, &o, &post),
                Some(UserEvent::Picked(dir)) if st.picked_store(&dir) || st.picked_plugin(&dir) || st.picked_key(&dir) => {}
                Some(UserEvent::Picked(dir)) => st.choose_place(local(&dir), &o, &post),
                Some(UserEvent::Also(id, dir)) => st.brain.add_dir(&id, dir),
                _ => {}
            }
            st.poll(&o, &post);
            st.window.request_redraw();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, ev: WindowEvent) {
        self.ungear();
        let Some(st) = self.windows.iter_mut().find(|s| s.window.id() == id) else { return };
        let _s = proto::slow(match &ev {
            WindowEvent::RedrawRequested => "画",
            WindowEvent::Resized(_) => "改大小",
            WindowEvent::Focused(_) => "换焦点",
            WindowEvent::Occluded(_) => "挡住",
            WindowEvent::Moved(_) => "挪",
            _ => "窗口事件",
        });
        let (post, first) = (st.proxy.clone(), st.proxy.win == 1);
        let o = if first { self.o.clone() } else { self.o.quiet(post.win) };
        if let Some(r) = &mut st.reader {
            r.adapter.process_event(&st.window, &ev);
        }
        let mut redraw = true;
        if matches!(&ev, WindowEvent::MouseInput { state: ElementState::Pressed, .. } | WindowEvent::Ime(Ime::Commit(_))) || matches!(&ev, WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed) {
            proto::mark(|| "按".into());
        }
        if matches!(&ev, WindowEvent::CursorMoved { .. } | WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } | WindowEvent::KeyboardInput { .. } | WindowEvent::Ime(_) | WindowEvent::Focused(true)) {
            st.stir();
        }
        match ev {
            WindowEvent::CloseRequested => st.closing = true,
            WindowEvent::ThemeChanged(theme) if o.look.is_none() => {
                st.dark = theme == winit::window::Theme::Dark;
                st.dress();
            }
            WindowEvent::Resized(s) => {
                st.gpu.resize(s.width, s.height);
                frame::seat(&st.window);
                // 拉着边改大小时鼠标不停就一直轮不到画：当场画，新露出来的边不空着
                if cfg!(windows) && st.frame_no > 0 && !st.hidden && s.width > 0 {
                    st.render(&o, &post);
                }
            }
            #[cfg_attr(not(windows), allow(unused_mut, unused_variables))]
            WindowEvent::ScaleFactorChanged { scale_factor, mut inner_size_writer } => {
                eprintln!("屏幕放大到 {scale_factor}");
                #[cfg(windows)]
                frame::crossed(st, scale_factor, &mut inner_size_writer);
                if scale_factor > 1.25 {
                    st.on_gpu(|s| s.text.finer(&s.gpu.device, &s.gpu.queue));
                }
            }
            // 被挡住、藏着时画不了：露出来补一帧
            WindowEvent::Occluded(covered) => {
                st.covered = covered;
                st.follow_web();
                redraw = !covered;
            }
            WindowEvent::RedrawRequested if st.hidden => redraw = false, // 没人看，不画
            WindowEvent::RedrawRequested => {
                redraw = false;
                if !st.render(&o, &post) && first {
                    el.exit();
                    return;
                }
                if let Some(t) = o.quit_after {
                    st.wake_by(st.started + Duration::from_secs_f32(t));
                }
                if st.poke {
                    st.window.request_redraw();
                    return self.press_there(el, id);
                }
                if !first {
                    if st.needs_frames(&o) {
                        st.window.request_redraw();
                    }
                    return;
                }
                let (t, scale) = (st.started.elapsed().as_secs_f32(), st.scale() as f64);
                // 先移过去，移上去才出来的按钮画好了再按
                if let Some(&(x, y, ..)) = self.o.click.iter().min_by(|a, b| a.2.total_cmp(&b.2)).filter(|c| t >= c.2 - 0.15 && (st.mouse.0 - c.0 as f32).abs() + (st.mouse.1 - c.1 as f32).abs() > 0.5) {
                    st.window.request_redraw();
                    let device_id = winit::event::DeviceId::dummy();
                    self.window_event(el, id, WindowEvent::CursorMoved { device_id, position: (x * scale, y * scale).into() });
                    return;
                }
                if let Some(i) = self.o.drop.iter().position(|d| t >= d.0) {
                    let (_, file) = self.o.drop.remove(i);
                    st.attach(vec![file]);
                }
                if let Some(i) = self.o.roll.iter().position(|r| t >= r.1) {
                    let (dy, _) = self.o.roll.remove(i);
                    if st.aide.shown || st.viewing.is_some() || st.page.is_none() {
                        // 照鼠标在哪滚
                        let delta = MouseScrollDelta::PixelDelta((0.0, -dy as f64 * scale).into());
                        self.window_event(el, id, WindowEvent::MouseWheel { device_id: winit::event::DeviceId::dummy(), delta, phase: winit::event::TouchPhase::Moved });
                        return;
                    }
                    st.page.iter_mut().for_each(|p| p.scroll += dy);
                }
                if let Some(i) = self.o.click.iter().position(|c| t >= c.2) {
                    let (x, y, _, right) = self.o.click.remove(i);
                    let button = if right { MouseButton::Right } else { MouseButton::Left };
                    let device_id = winit::event::DeviceId::dummy();
                    self.window_event(el, id, WindowEvent::CursorMoved { device_id, position: (x * scale, y * scale).into() });
                    for state in [ElementState::Pressed, ElementState::Released] {
                        self.window_event(el, id, WindowEvent::MouseInput { device_id, state, button });
                    }
                    return;
                }
                if let Some(i) = self.o.ruin.iter().position(|c| t >= c.0) {
                    match self.o.ruin.remove(i).1.as_str() {
                        "gpu" => st.gpu.device.destroy(),
                        what if what.starts_with("remove") => st.gpu.remove(what[6..].parse().unwrap_or(0)),
                        what if what.starts_with("slip") => crash::SLIP.store(what[4..].parse().unwrap_or(1), std::sync::atomic::Ordering::Relaxed),
                        // 换来的那个当成靠 CPU 画的
                        "soft" => {
                            gfx::SOFT.store(true, std::sync::atomic::Ordering::Relaxed);
                            st.gpu.device.destroy();
                        }
                        what => panic!("测试：{what}"),
                    }
                }
                if let Some(i) = self.o.typing.iter().position(|c| t >= c.0) {
                    // 「\\n」当回车按
                    let text = self.o.typing.remove(i).1;
                    st.window.request_redraw();
                    if text == "\\q" {
                        let text = st.composer.text.clone();
                        st.send_as(text, true);
                    } else if let Some(key) = [("\\t", NamedKey::Tab), ("\\d", NamedKey::ArrowDown), ("\\e", NamedKey::Escape)].iter().find(|k| k.0 == text) {
                        if !st.word_key(key.1) && key.1 == NamedKey::Escape {
                            st.leave();
                        }
                    } else if let Some(s) = text.strip_prefix("\\c") {
                        // 输入法正在组的字
                        self.window_event(el, id, WindowEvent::Ime(Ime::Preedit(s.into(), None)));
                    } else if let Some(file) = text.strip_prefix("\\v").or(text.strip_prefix("\\V")) {
                        // 剪贴板里是这个文件里的字，粘贴（\\V：贴成文字）
                        if let Some(mut held) = held() {
                            *held = std::fs::read_to_string(file).expect(file);
                        }
                        st.paste(text.starts_with("\\V"));
                    } else if text == "\\f" {
                        st.open_find(None);
                    } else if text == "\\g" {
                        st.chat.seek(1);
                    } else if text == "\\n" {
                        if st.in_terminal() {
                            if let Some(t) = st.terminal() { t.write("\r") }
                        } else if st.word_key(NamedKey::Enter) {
                        } else if st.focus_id().is_some() {
                            if let Some(place) = st.enter() {
                                st.choose_place(place, &o, &post);
                            }
                        } else {
                            let text = st.composer.text.clone();
                            st.send(text);
                        }
                    } else {
                        self.window_event(el, id, WindowEvent::Ime(Ime::Commit(text)));
                    }
                    return;
                }
                if let Some(i) = self.o.drag.iter().position(|d| t >= d[4] as f32) {
                    let [x0, y0, x1, y1, _] = self.o.drag.remove(i);
                    let device_id = winit::event::DeviceId::dummy();
                    let moved = |x: f64, y: f64| WindowEvent::CursorMoved { device_id, position: (x * scale, y * scale).into() };
                    self.window_event(el, id, moved(x0, y0));
                    self.window_event(el, id, WindowEvent::MouseInput { device_id, state: ElementState::Pressed, button: MouseButton::Left });
                    self.window_event(el, id, moved((x0 + x1) / 2.0, (y0 + y1) / 2.0));
                    self.window_event(el, id, moved(x1, y1));
                    self.window_event(el, id, WindowEvent::MouseInput { device_id, state: ElementState::Released, button: MouseButton::Left });
                    return;
                }
                if st.needs_frames(&o) {
                    st.window.request_redraw();
                }
            }
            WindowEvent::HoveredFile(_) => st.dropping = st.takes_files(),
            WindowEvent::Focused(on) => {
                st.focused = on;
                st.popup = None;
                // 断着的，人回来了马上就连，没网、没回应的重新从勤的试起；被挡着的照旧等：来回切窗口别把它越连越久
                if on && st.retries > 0 && !st.brain.has_conn() && !install::turned_away(&st.brain.why) {
                    st.retries = if install::passing(&st.brain.why) { 1 } else { st.retries.min(7) };
                    st.connect(&o, &post);
                }
                // 别的目录的窗口改了模型，这边的大脑不会来说：人回来时重看一眼
                if on && st.brain.connected() {
                    st.brain.look_models();
                }
                if on {
                    st.retry_aide();
                    st.brain.list_others();
                    st.fleet.borrow_mut().nudge();
                }
                if !on {
                    st.let_go(None);
                    st.keep(!self.o.sized && st.alone.is_none()); // 断电、被强行结束也记得窗口在哪
                    st.leave_lists();
                }
                // Linux 上影子是我们画的：在后面时轻一些
                redraw = cfg!(target_os = "linux");
            }
            WindowEvent::HoveredFileCancelled => st.dropping = false,
            WindowEvent::DroppedFile(path) => {
                if std::mem::take(&mut st.dropping) || st.takes_files() {
                    st.attach(vec![path]);
                } else if !st.picked_plugin(&path.to_string_lossy()) {
                    st.new_timbre(path);
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let was = st.numbered();
                st.mods = m.state();
                st.let_go_mods();
                let alone = if cfg!(target_os = "macos") { ModifiersState::SUPER } else { ModifiersState::CONTROL };
                st.held = (st.mods == alone && !st.covered()).then(Instant::now);
                if st.held.is_some() {
                    let soon = Instant::now() + HOLD;
                    st.wake_by(soon);
                }
                redraw = was || st.dictation.is_some();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let s = st.scale();
                let (x, y) = (position.x as f32 / s, (position.y as f32 - st.sunk as f32) / s);
                if st.ring_stays((x, y)) {
                    return;
                }
                st.drop_ring();
                let (dx, dy) = (x - st.mouse.0, y - st.mouse.1);
                st.mouse = (x, y);
                redraw = st.moved(x, y);
                st.drag_frame(x, y);
                {
                    let pn = &mut st.panel;
                    if let Some(d) = pn.tl.drag.as_mut() {
                        if (x - d.0).abs() > 3.0 {
                            d.2 = true;
                            pn.tree.follow = false;
                            pn.tl.t0 = d.1 - (x - d.0) / pn.tl.pps;
                        }
                        redraw = true;
                    }
                    if let Some(d) = pn.ov.drag.as_mut() {
                        if (x - d.0).abs() + (y - d.1).abs() > 3.0 {
                            d.5 = true;
                        }
                        if d.6 {
                            pn.tree.follow = false;
                            pn.ov.tz += (dx - dy) * 0.12;
                        } else {
                            pn.ov.theta -= dx * 0.006;
                            pn.ov.phi = (pn.ov.phi - dy * 0.006).clamp(0.15, std::f32::consts::PI - 0.15);
                        }
                        redraw = true;
                    }
                }
            }
            WindowEvent::MouseWheel { .. } if st.asking.is_some() => {}
            WindowEvent::MouseWheel { delta, .. } => {
                st.drop_ring();
                st.popup = None;
                let s = st.scale();
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x * 40.0, y * 40.0),
                    MouseScrollDelta::PixelDelta(p) => (p.x as f32 / s, p.y as f32 / s),
                };
                let (mx, my) = st.mouse;
                if st.menu.is_some() {
                    st.wheel_menu(dy);
                } else if st.viewing.is_some() {
                    st.viewed.1 -= dy;
                } else if st.in_sheet() {
                    let p = st.page.as_mut().unwrap();
                    match st.hits.iter().rev().find(|h| inside(h.0, mx, my)).map(|h| h.1) {
                        Some(Hit::Field(i)) if p.fields.get(i).is_some_and(|f| f.wide.is_some()) => p.fields[i].wheel(dy),
                        _ => p.scroll -= dy,
                    }
                } else if st.words.holds(mx, my) {
                    st.words.wheel(dy);
                } else if mx < st.side() {
                    st.side_scroll -= dy;
                } else if st.wheel_files(mx, my, dx, dy) || st.wheel_terminal(mx, my, dx, dy) || st.wheel_roster(mx, my, dy) || st.wheel_web(mx, my, dx, dy) || (st.aide.shown && st.aide.board.wheel(mx, my, dy)) {
                } else if !st.card_full() && st.on_chat(mx, my) {
                    match st.page.as_mut() {
                        Some(p) if !st.aide.shown => p.scroll -= dy,
                        _ => st.chat.scroll_by(-dy),
                    }
                } else if st.card_on(Card::Tree) {
                    let pn = &mut st.panel;
                    if inside(pn.view_rect, mx, my) {
                        if pn.look == Look::Solid {
                            pn.ov.dist = (pn.ov.dist * (-dy * 0.0025).exp()).clamp(10.0, 160.0);
                        } else {
                            pn.tl.wheel(&mut pn.tree, -dx, -dy, mx);
                        }
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Pressed && !std::mem::take(&mut st.poke) {
                    st.drop_ring();
                }
                let (mx, my) = st.mouse;
                match state {
                    ElementState::Pressed => {
                        // 按过了就不用再说它是什么
                        if let Some(t) = &mut st.tipping {
                            t.2 = Instant::now() + Duration::from_secs(3600);
                        }
                        let hit = st.hits.iter().rev().find(|h| inside(h.0, mx, my)).map(|h| h.1);
                        if st.recording.is_some() && !matches!(hit, Some(Hit::SetKey(_))) {
                            st.recording = None;
                        }
                        // 正问着：只有那几个按钮和窗口自己的点得着
                        if st.asking.is_some() {
                            if !st.press_frame(hit, button, mx, my)
                                && button == MouseButton::Left
                                && let Some(hit) = st.settle(hit)
                                && !st.press_hit(hit)
                            {
                                st.press_aide(hit, &o);
                            }
                            st.window.request_redraw();
                            return;
                        }
                        // 菜单开着：点哪都先收起来
                        if st.menu.is_some() {
                            let after = st.press_menu(hit);
                            st.follow_menu(after, &o, &post);
                            st.window.request_redraw();
                            return;
                        }
                        if !st.in_sheet() && st.card_rect(Card::Web).is_none_or(|r| !inside(r, mx, my)) {
                            st.web.keys = None;
                        }
                        if st.press_on_web(mx, my, button) {
                            st.window.request_redraw();
                            return;
                        }
                        // mac 上 ⌃ 点就是右键（终端里归终端）
                        let ctrl = cfg!(target_os = "macos") && st.mods.control_key() && !(st.card_on(Card::Term) && inside(st.terms.rect, mx, my));
                        let right = button == MouseButton::Right || button == MouseButton::Left && ctrl;
                        let (hit, button) = match st.press_popup(mx, my) {
                            context::Popped::On(hit) => (Some(hit), MouseButton::Left),
                            context::Popped::Shut if !right => (hit, button),
                            context::Popped::Shut | context::Popped::Away if right => {
                                if st.press_frame(hit, button, mx, my) || st.press_right(mx, my) {
                                    st.window.request_redraw();
                                    return;
                                }
                                (None, MouseButton::Right)
                            }
                            _ => {
                                st.window.request_redraw();
                                return;
                            }
                        };
                        // 中键：关终端的标签；终端里的程序也要
                        if !matches!(button, MouseButton::Left | MouseButton::Right) {
                            match hit {
                                Some(Hit::TerminalTab(i)) if button == MouseButton::Middle => st.shut_tab(i),
                                _ if st.in_sheet() => {}
                                _ => _ = st.press_terminal(mx, my, button),
                            }
                            st.window.request_redraw();
                            return;
                        }
                        if button == MouseButton::Left && st.press_twice(mx, my) {
                            st.window.request_redraw();
                            return;
                        }
                        if button == MouseButton::Left && st.press_side_edge(mx, my) {
                            st.window.request_redraw();
                            return;
                        }
                        if st.press_frame(hit, button, mx, my) {
                            st.window.request_redraw();
                            return;
                        }
                        if st.press_rail(button, mx, my) {
                            st.window.request_redraw();
                            return;
                        }
                        if st.press_card_edge(mx, my) || st.press_file_edge(mx, my) {
                            return;
                        }
                        if !st.in_sheet() && st.press_terminal(mx, my, button) && hit.is_none() {
                            st.window.request_redraw();
                            return;
                        }
                        if st.press_page(hit) {
                            st.window.request_redraw();
                            return;
                        }
                        if hit.is_some_and(|h| st.press_aide(h, &o)) {
                            st.window.request_redraw();
                            return;
                        }
                        match hit {
                            Some(Hit::Update) => {
                                if st.press_update() {
                                    st.quits = Some((true, false));
                                }
                            }
                            Some(Hit::AutoUpdate) => st.switch_updates(),
                            Some(Hit::Attach) => st.pick_files(&post),
                            Some(Hit::Menu(pref)) => {
                                let from = st.hits.iter().rev().find(|h| h.1 == Hit::Menu(pref) && inside(h.0, mx, my)).map_or([0.0; 4], |h| h.0);
                                st.open_menu(pref, from);
                                st.retry_aide();
                            }
                            Some(Hit::DropFile(i)) => {
                                let list = if st.page.is_some() { &mut st.brain.aside } else { &mut st.brain.files };
                                if i < list.len() {
                                    list.remove(i).tidy();
                                }
                            }
                            Some(Hit::Terminal) => {
                                if st.brain.commanded() {
                                    st.retry_aide();
                                }
                                st.toggle_card(Card::Term);
                            }
                            Some(Hit::Dictate) => st.dictate(),
                            Some(Hit::TerminalTab(i)) => st.pick_terminal(i),
                            Some(Hit::ShutTab(i)) => st.shut_tab(i),
                            Some(Hit::StopJob) => st.stop_job(),
                            Some(Hit::NewTerminal) => st.open_terminal(),
                            Some(Hit::CloseTerminal) => st.close_terminal(),
                            Some(Hit::Unqueue(i)) => st.brain.unqueue(i),
                            Some(Hit::Recall) if st.at_aide() => st.aide.recall(),
                            Some(Hit::Recall) => {
                                st.brain.recall();
                                st.put_back_said();
                            }
                            Some(Hit::Edit(at)) => st.edit(at),
                            Some(Hit::StoppedDrop) => st.drop_stopped(),
                            Some(Hit::GoOn) => st.pick_up(),
                            Some(Hit::Retry(at)) => {
                                st.chat.at_bottom = true;
                                st.brain.retry(at);
                            }
                            Some(Hit::Fork(at, step)) => {
                                st.cancel_edit();
                                st.brain.switch(at, step);
                            }
                            Some(Hit::CopyMsg(i)) => {
                                if let Some(t) = st.brain.messages().0.get(i).map(|m| if m.user { m.text().to_string() } else { aloud::joined(&m.blocks) }) {
                                    st.copy(t);
                                }
                            }
                            Some(Hit::ReadMsg(i)) => st.read_aloud(i),
                            Some(Hit::Part(i)) => st.brain.part(i),
                            Some(Hit::CancelEdit) => st.cancel_edit(),
                            Some(Hit::New) if st.place.is_none() => {}
                            Some(Hit::New) => {
                                st.new_conversation();
                            }
                            Some(Hit::ClosePicker) => st.close_page(),
                            Some(Hit::Browse) => st.browse(&post),
                            Some(Hit::Give(give::Do::Follow)) => {
                                if let Some((place, id)) = st.given_place() {
                                    st.go_there(place, Some(id), &o);
                                }
                            }
                            Some(Hit::Machine(machines::Do::Key)) => st.pick_key(&post),
                            Some(Hit::Machine(what)) => st.press_machine(what),
                            Some(Hit::Folders(what)) => {
                                if let Some(place) = st.press_folders(what) {
                                    st.choose_place(place, &o, &post);
                                }
                            }
                            Some(Hit::Recent(i)) => {
                                if let Some(place) = st.places.recent.get(i).filter(|p| st.page.is_some() || st.place.as_ref() != Some(p)).cloned() {
                                    st.choose_place(place, &o, &post);
                                }
                            }
                            Some(Hit::Forget(i)) => st.places.forget(i),
                            Some(Hit::Composer) => st.press_text(Hold::Composer, mx, my),
                            Some(Hit::Tree) => st.toggle_card(Card::Tree),
                            Some(Hit::Card(what)) => st.press_card(what),
                            Some(Hit::Agents(what)) => st.press_roster(what),
                            Some(Hit::StopAgent) => {
                                if let Some(id) = st.running_agent().map(|r| r.id.clone()) {
                                    st.stop_helper(&id);
                                }
                            }
                            Some(Hit::Stop) if !st.brain.connected() => st.say(brain::COMING.into()),
                            Some(Hit::Stop) => st.brain.stop(),
                            Some(Hit::StopKids) => st.brain.stop_all(),
                            Some(Hit::RetryNow) if st.at_aide() => st.aide.tell("再试", "assistant.retry", serde_json::json!({})),
                            Some(Hit::RetryNow) => st.brain.retry_now(),
                            Some(Hit::Elsewhere(n)) => st.elsewhere(n),
                            Some(Hit::Send) => {
                                let text = st.composer.text.clone();
                                if st.composer.preedit.is_none() {
                                    st.send(text);
                                }
                            }
                            Some(Hit::Answer(decision)) => st.brain.answer(decision),
                            Some(hit @ (Hit::Choose(_) | Hit::Chosen | Hit::SkipAsk | Hit::BackAsk)) => st.press_quiz(hit),
                            Some(Hit::Connect) => {
                                // 上次没装成的，再点就再试
                                let host = st.place.as_ref().and_then(|p| p.host.clone());
                                st.installed.remove(&host);
                                st.connect(&o, &post);
                            }
                            Some(Hit::Row(i)) => st.press_row(i),
                            Some(Hit::Word(i)) => st.take_word(i, false),
                            Some(Hit::Seek(step)) => st.seek(step),
                            Some(Hit::Bottom) => st.chat.at_bottom = true,
                            Some(Hit::Zoom(step)) => st.zoom_by(step),
                            Some(Hit::Tray) => st.kept.borrow_mut().switch_tray(),
                            Some(Hit::Listens) => st.kept.borrow_mut().switch_deaf(),
                            Some(Hit::Full(on)) => {
                                st.kept.borrow_mut().show_full(on);
                                st.brain.changed = st.brain.changed.max(Changed::All);
                            }
                            Some(Hit::News(mode)) => st.set_news(mode),
                            Some(Hit::NoNews) => st.skip_news(),
                            Some(hit @ (Hit::SetKey(_) | Hit::ResetKey(_))) => st.press_key(hit),
                            Some(Hit::CloseFind) => st.close_find(),
                            other => {
                                let shift = st.mods.shift_key();
                                if other.is_none() && button == MouseButton::Left && (st.page.is_none() || st.aide.shown) && inside(st.list_rect, mx, my) {
                                    st.press_chat(mx, my);
                                }
                                {
                                    let tree_on = st.card_on(Card::Tree);
                                    let pn = &mut st.panel;
                                    let in_view = tree_on && inside(pn.view_rect, mx, my);
                                    if other.is_none() && in_view {
                                        if pn.look == Look::Solid {
                                            pn.ov.drag = Some((mx, my, 0.0, 0.0, 0.0, false, button == MouseButton::Right || shift));
                                        } else {
                                            pn.tl.drag = Some((mx, pn.tl.t0, false));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    ElementState::Released => {
                        st.grab = None;
                        st.release_frame();
                        st.release(&o);
                        {
                            let pn = &mut st.panel;
                            if let Some(d) = pn.tl.drag.take()
                                && !d.2
                                && let Some(id) = pn.tl.lane_at(my)
                            {
                                pn.tree.sel = id;
                            }
                            if let Some(d) = pn.ov.drag.take()
                                && !d.5
                                && let Some(id) = pn.ov.pick(mx, my)
                            {
                                pn.tree.sel = id;
                            }
                        }
                    }
                }
            }
            WindowEvent::Ime(ime) => {
                if std::env::var("EDITH_IME_LOG").is_ok() {
                    eprintln!("ime {ime:?}");
                }
                // 输入法吃掉的键不会当普通键报上来：在打字了，圈就该放掉
                if matches!(&ime, Ime::Commit(_)) || matches!(&ime, Ime::Preedit(s, _) if !s.is_empty()) {
                    st.drop_ring();
                    st.leave_file();
                }
                st.move_preedit();
                if st.in_web() {
                    match ime {
                        Ime::Preedit(s, _) => st.compose_web(s),
                        Ime::Commit(s) => st.type_web(s),
                        Ime::Disabled => st.compose_web(String::new()),
                        Ime::Enabled => st.ime_area.set(None),
                    }
                    return;
                }
                let term = if st.in_terminal() { st.terminal() } else { None };
                match ime {
                    Ime::Preedit(s, _) if term.is_some() => term.unwrap().preedit = s,
                    Ime::Commit(s) if term.is_some() => {
                        let t = term.unwrap();
                        t.preedit.clear();
                        t.write(s);
                    }
                    // 没在组字，又来一句空的（Wayland 上每报一次位置它就回一句）
                    Ime::Preedit(s, _) if s.is_empty() && st.field().preedit.is_none() => return,
                    Ime::Preedit(s, r) => st.field().set_preedit(s, r),
                    Ime::Commit(s) => {
                        st.field().set_preedit(String::new(), None);
                        st.field().insert(&s);
                    }
                    Ime::Disabled => st.field().set_preedit(String::new(), None),
                    Ime::Enabled => st.ime_area.set(None),
                }
                st.relayout_composer();
            }
            // 窗口到前面那一刻正按着的键，窗口库补报一次（Windows、X11）：那是在别处按下的，当真就多打一个字，是回车还会把写了一半的发出去
            WindowEvent::KeyboardInput { event, is_synthetic: true, .. } if event.state == ElementState::Pressed => {}
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    st.let_go(Some(&event));
                    if st.in_web() {
                        st.web_key(&event);
                        return;
                    }
                    st.window.request_redraw();
                    return;
                }
                if std::env::var("EDITH_IME_LOG").is_ok() {
                    eprintln!("key {:?} text={:?}", event.logical_key, event.text);
                }
                st.held = None;
                if st.popup.is_some() {
                    st.poke = st.popup_key(&event.logical_key);
                    st.window.request_redraw();
                    if st.poke {
                        self.press_there(el, id);
                    }
                    return;
                }
                if st.asking.is_some() {
                    let quits = (st.mods.super_key() || st.mods.control_key()) && matches!(&event.logical_key, Key::Character(c) if c == "q");
                    if quits {
                        st.quits = Some((false, false));
                    } else if event.logical_key == Key::Named(NamedKey::Escape) {
                        st.leave();
                    } else {
                        st.ring_key(&event.logical_key, event.repeat);
                    }
                    st.window.request_redraw();
                    if st.poke {
                        self.press_there(el, id);
                    }
                    return;
                }
                if matches!(event.logical_key, Key::Named(NamedKey::ContextMenu)) || st.mods.shift_key() && matches!(event.logical_key, Key::Named(NamedKey::F10)) && !st.in_terminal() {
                    st.pop_by_key();
                    st.window.request_redraw();
                    return;
                }
                if st.in_sheet() && st.record_key(&event) {
                    st.window.request_redraw();
                    return;
                }
                // 能改的那些（keys.rs）；设置开着时先不管
                let act = if st.in_sheet() { None } else { st.shortcut(&event) };
                // 终端里也要能收起它
                if act == Some(keys::Act::Terminal) {
                    st.run(keys::Act::Terminal, Some(&event));
                    st.window.request_redraw();
                    return;
                }
                if st.in_terminal() && st.menu.is_none() && st.viewing.is_none() && st.terminal_key(&event) {
                    st.window.request_redraw();
                    return;
                }
                if act.is_none() && st.in_web() && st.menu.is_none() && st.viewing.is_none() && st.web_key(&event) {
                    return;
                }
                if let Some(act) = act {
                    st.run(act, Some(&event));
                    st.relayout_composer();
                    st.window.request_redraw();
                    return;
                }
                // 设置开着：别的快捷键先不管
                if st.in_sheet()
                    && (st.mods.super_key() || st.mods.control_key())
                    && let Key::Character(c) = &event.logical_key
                    && !["v", "c", "x", "a", "z", "q"].contains(&c.to_lowercase().as_str())
                {
                    if c == "w" {
                        st.close_page();
                        st.window.request_redraw();
                    }
                    return;
                }
                // 「/」「@」的单子、菜单开着时这几个键归它们
                if st.menu.is_none() && !st.words.open() && st.ring_key(&event.logical_key, event.repeat) {
                    st.relayout_composer();
                    st.window.request_redraw();
                    if st.poke {
                        self.press_there(el, id);
                    }
                    return;
                }
                let (cmd, shift, alt) = (st.mods.super_key() || st.mods.control_key(), st.mods.shift_key(), st.mods.alt_key());
                let picking = st.page.is_some() || st.focus_id().is_some() || st.card_full() || st.on_file();
                let by = |plain: Go, word: Go, line: Go| if cmd { line } else if alt { word } else { plain };
                match &event.logical_key {
                    Key::Named(NamedKey::ArrowUp) if st.menu.is_some() => st.menu_go(-1),
                    Key::Named(NamedKey::ArrowDown) if st.menu.is_some() => st.menu_go(1),
                    Key::Named(NamedKey::Enter) if st.menu.is_some() => {
                        let after = st.menu_enter();
                        st.follow_menu(after, &o, &post);
                    }
                    Key::Named(key @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) if st.menu.is_some() => _ = st.menu_into(*key == NamedKey::ArrowRight),
                    Key::Named(NamedKey::Escape) if st.menu.is_some() => st.menu = None,
                    Key::Named(NamedKey::Delete | NamedKey::Backspace) if st.menu.is_some() => {
                        let after = st.menu_drop();
                        st.follow_menu(after, &o, &post);
                    }
                    Key::Named(key) if !cmd && st.picture_key(*key) => {}
                    _ if st.viewing.is_some() && !(cmd || matches!(event.logical_key, Key::Named(NamedKey::Escape))) => {}
                    Key::Named(key) if !shift && !cmd && st.word_key(*key) => {}
                    Key::Named(key) if !shift && !cmd && !alt && st.viewer_key(*key) => {}
                    Key::Named(NamedKey::Enter) if st.focus_id() == Some(find::FIND) => st.seek(if shift { -1 } else { 1 }),
                    Key::Named(NamedKey::Enter) if shift && st.focus_id() == Some(0) && st.at_aide() && !st.in_sheet() => st.field().insert("\n"),
                    // 一大段字的框里回车是换行，⌘Enter 才是存
                    Key::Named(NamedKey::Enter) if st.in_body() && cmd => st.save_page(),
                    Key::Named(NamedKey::Enter) if picking => {
                        if let Some(place) = st.enter() {
                            st.choose_place(place, &o, &post);
                        }
                    }
                    Key::Named(NamedKey::Enter) if shift => st.composer.insert("\n"),
                    Key::Named(NamedKey::Enter) => {
                        let t = st.composer.text.clone();
                        st.send_as(t, cmd);
                    }
                    Key::Named(NamedKey::Escape) if st.leave() || st.leave_full() => {}
                    Key::Named(NamedKey::Escape) if st.dictation.is_some() => st.finish_dictation(),
                    Key::Named(NamedKey::Escape) if st.reading.is_some() => st.reading = None,
                    Key::Named(NamedKey::Escape) if st.chat.selected_text().is_some() => st.chat.sel = None,
                    Key::Named(NamedKey::Escape) if st.editing.is_some() => st.cancel_edit(),
                    Key::Named(NamedKey::Escape) => st.brain.stop(),
                    Key::Named(NamedKey::Backspace) => st.field().erase(by(Go::Left, Go::WordLeft, Go::LineStart)),
                    Key::Named(NamedKey::Delete) => st.field().erase(by(Go::Right, Go::WordRight, Go::LineEnd)),
                    Key::Named(NamedKey::ArrowLeft) => st.field().go(by(Go::Left, Go::WordLeft, Go::LineStart), shift),
                    Key::Named(NamedKey::ArrowRight) => st.field().go(by(Go::Right, Go::WordRight, Go::LineEnd), shift),
                    Key::Named(NamedKey::ArrowUp) => st.field().go(if cmd { Go::Start } else { Go::Up }, shift),
                    Key::Named(NamedKey::ArrowDown) => st.field().go(if cmd { Go::End } else { Go::Down }, shift),
                    Key::Named(NamedKey::Home) => st.field().go(Go::LineStart, shift),
                    Key::Named(NamedKey::End) => st.field().go(Go::LineEnd, shift),
                    Key::Named(key @ (NamedKey::PageUp | NamedKey::PageDown)) if st.in_sheet() => st.page.as_mut().unwrap().scroll += if *key == NamedKey::PageUp { -400.0 } else { 400.0 },
                    Key::Named(NamedKey::PageUp) => st.chat.scroll_by(-(st.chat_rect[3] - 200.0).max(100.0)),
                    Key::Named(NamedKey::PageDown) => st.chat.scroll_by((st.chat_rect[3] - 200.0).max(100.0)),
                    Key::Character(c) if cmd => match c.to_lowercase().as_str() {
                        "v" => st.paste(shift),
                        "c" => st.copy_picked(),
                        "x" => st.cut_picked(),
                        "a" => {
                            let chat = !picking && (st.composer.text.is_empty() || st.chat.sel.is_some());
                            st.pick_all(chat);
                        }
                        "z" if shift => st.field().redo(),
                        "z" => st.field().undo(),
                        "y" if !cfg!(target_os = "macos") => st.field().redo(),
                        "=" | "+" => st.zoom_by(1),
                        "-" | "_" => st.zoom_by(-1),
                        "0" => st.zoom_by(0),
                        "g" => st.seek(if shift { -1 } else { 1 }),
                        // ⌘1–9：列表里从上往下第几段
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" if st.place.is_some() && st.alone.is_none() => st.open_nth(c.parse::<usize>().unwrap() - 1),
                        "w" if !event.repeat => st.closing = true,
                        "q" => st.quits = Some((false, false)),
                        _ => {}
                    },
                    _ => {
                        if let Some(t) = &event.text
                            && !cmd && t.chars().all(|c| !c.is_control())
                        {
                            st.leave_file();
                            st.field().insert(t);
                        }
                    }
                }
                st.relayout_composer();
            }
            _ => redraw = false,
        }
        if redraw {
            st.window.request_redraw();
        }
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        self.leaving();
    }

    fn new_events(&mut self, _el: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            let now = Instant::now();
            for st in &mut self.windows {
                if st.wake_at.is_some_and(|at| at <= now) {
                    st.wake_at = None;
                    st.window.request_redraw();
                } else if st.spin_at.is_some_and(|at| at <= now) {
                    st.spin_at = None;
                    st.spin();
                }
            }
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        #[allow(unused_mut)]
        let mut later = None;
        #[cfg(target_os = "linux")]
        if let Some(drops) = &mut self.drops {
            for (id, event) in drops.poll() {
                self.window_event(el, id, event);
            }
            // 没定什么时候醒，winit 就只为它自己的事叫醒我们，拖进来的听不到
            later = Some(Instant::now() + Duration::from_secs(3600));
        }
        {
            let _s = proto::slow("收拾");
            later = later.into_iter().chain(self.renews()).min();
            self.settle(el);
        }
        // 刚说了要退：Windows 上 winit 照样接着等，等到下一次有动静才走。藏在托盘里的一直没有动静
        if el.exiting() {
            return el.set_control_flow(ControlFlow::Poll);
        }
        el.set_control_flow(self.windows.iter().flat_map(|s| [s.wake_at, s.spin_at]).chain([self.fleet.borrow().due(), later]).flatten().min().map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

#[cfg(target_os = "linux")]
fn on_x11(el: &ActiveEventLoop) -> bool {
    winit::platform::x11::ActiveEventLoopExtX11::is_x11(el)
}

#[cfg(not(target_os = "linux"))]
fn on_x11(_: &ActiveEventLoop) -> bool {
    false
}

/// 剪贴板里的字
pub fn copied() -> Option<String> {
    match held() {
        Some(text) => Some(text.clone()).filter(|t| !t.is_empty()),
        None => board().and_then(|mut b| b.get_text()).ok(),
    }
}

/// 测试用（EDITH_NO_CLIPBOARD）：不动用户的剪贴板，复制的留在这里、粘贴也从这里
fn held() -> Option<std::sync::MutexGuard<'static, String>> {
    static HELD: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    std::env::var_os("EDITH_NO_CLIPBOARD").map(|_| HELD.lock().unwrap_or_else(|e| e.into_inner()))
}

/// 系统的剪贴板。Linux 上复制的东西是程序自己留着、谁粘谁来要的，全放手就没了：留一个不放
fn board() -> Result<arboard::Clipboard, arboard::Error> {
    #[cfg(target_os = "linux")]
    KEPT.with_borrow_mut(|kept| {
        if kept.is_none() {
            *kept = arboard::Clipboard::new().ok();
        }
    });
    arboard::Clipboard::new()
}

impl App {
    /// 要退了：草稿存下，有准备好的新版本就换上
    fn leaving(&mut self) {
        let ready = self.windows.iter().find_map(|s| s.update.ready().cloned());
        let again = ready.is_some() && self.windows.iter().any(|s| s.relaunch);
        // 看着的那个窗口；下面存的时候一起存上
        let mut front = true;
        if let Some(st) = self.windows.iter().filter(|s| s.alone.is_none()).max_by_key(|s| s.focused).filter(|_| again) {
            let mut back = st.leaves_from();
            if self.unasked {
                front = back.seat == update::Seat::Front;
            } else {
                back.seat = update::Seat::Front; // 人点的：换好了给人看
            }
            st.kept.borrow_mut().set_back(back);
        }
        if let Some(st) = self.windows.first() {
            self.fleet.borrow_mut().drop_hauls(&mut st.kept.borrow_mut());
        }
        for st in &mut self.windows {
            st.put_back_held();
            st.park_aide();
            st.keep(!self.o.sized && st.alone.is_none());
            st.leave_lists();
        }
        if let Some(dir) = &self.one {
            tray::hush(dir);
        }
        let Some(ready) = ready else { return };
        let failed = ready.apply().err();
        if let Some(e) = &failed {
            eprintln!("更新没成功：{e}");
        }
        if again {
            ready.relaunch(failed.as_deref(), front);
        }
    }
}

#[cfg(target_os = "linux")]
thread_local! {
    static KEPT: RefCell<Option<arboard::Clipboard>> = const { RefCell::new(None) };
}

fn main() {
    if login::answer_ssh() {
        return;
    }
    if std::env::args().nth(1).is_some_and(|a| a == "--version") {
        println!("{}", update::TAG.unwrap_or("dev"));
        return;
    }
    #[cfg(windows)]
    if let Some(code) = setup::windows::called() {
        std::process::exit(code);
    }
    proto::mark(|| "起".into());
    let o = opts();
    // 又点开了一次（没说要开哪）：叫前面那个出来
    let dir = Places::load(o.config.as_deref()).dir();
    // 请开着的那个退
    if o.quit {
        std::process::exit(if tray::leave(&dir, || false) == tray::Left::Gone { 0 } else { 1 });
    }
    crash::note(dir.clone());
    let alone = o.dir.is_empty() && o.ssh.is_none() && (!cfg!(target_os = "macos") || std::env::var("EDITH_ONE").is_ok());
    if alone && tray::called(&dir) {
        return;
    }
    fonts::start();
    codes::sweep();
    // 没有桌面（Linux 上从 ssh 里开、DISPLAY 不对）：不是崩了，说一声
    let mut maker = EventLoop::<(u32, UserEvent)>::with_user_event();
    // 自己换的新版：人在用别的，不抢到前面
    let kept = o.back.then(|| kept::Kept::load(&dir).back()).flatten();
    #[cfg(target_os = "macos")]
    winit::platform::macos::EventLoopBuilderExtMacOS::with_activate_ignoring_other_apps(&mut maker, kept.is_none_or(|b| b.seat == update::Seat::Front));
    #[cfg_attr(not(target_os = "macos"), expect(unused_mut))]
    let mut el = maker.build().unwrap_or_else(|e| {
        eprintln!("连不上桌面，开不了窗口：{e}");
        std::process::exit(1)
    });
    el.set_control_flow(ControlFlow::Wait);
    #[cfg(target_os = "macos")]
    if o.shot.is_none()
        && o.bench.is_none()
        && let Some(ask) = setup::mac::Move::needed()
        && !setup::run(&mut el, "EDITH", ask).0.stay
    {
        return;
    }
    let proxy = el.create_proxy();
    tray::listen(&proxy);
    // 截图、量速度、定时退的不弹；要试通知的加上 EDITH_NOTICE=1
    if o.shot.is_none() && o.bench.is_none() && (o.quit_after.is_none() || std::env::var_os("EDITH_NOTICE").is_some()) {
        notify::start(proxy.clone());
    }
    #[cfg(target_os = "linux")]
    {
        let p = proxy.clone();
        desktop_theme::watch(move |on| drop(p.send_event((0, UserEvent::Dark(on)))));
    }
    // 指着目录开的也等着被叫：关了窗口它一样藏在图标里
    let one = alone || !cfg!(target_os = "macos") && o.shot.is_none() && o.bench.is_none() && !tray::open(&dir);
    if one {
        let p = proxy.clone();
        if let Err(e) = tray::answer(&dir, move |what| drop(p.send_event((0, UserEvent::Tray(what.into()))))) {
            eprintln!("再点开时叫不到这个：{e}");
        }
    }
    let fleet = Rc::new(RefCell::new(fleet::Fleet::new(Post { proxy: proxy.clone(), win: 0 })));
    let mut app = App { o, proxy, windows: Vec::new(), opened: 0, fleet, news: Vec::new(), left: Default::default(), tray: Default::default(), #[cfg(target_os = "macos")] bar: Default::default(), #[cfg(target_os = "linux")] drops: None, one: one.then_some(dir), asks_quit: false, unasked: false };
    // 前面开过小窗口的，再跑一遍得这么跑（run_app 会当成已经退了）
    #[cfg(target_os = "macos")]
    let ran = winit::platform::run_on_demand::EventLoopExtRunOnDemand::run_app_on_demand(&mut el, &mut app);
    #[cfg(not(target_os = "macos"))]
    let ran = el.run_app(&mut app);
    if let Err(e) = ran {
        // Linux 上注销、关机：桌面先走了。不是崩了，该存的照样存
        eprintln!("桌面断开了：{e}");
        app.leaving();
        std::process::exit(0);
    }
    // 退出前放手：有剪贴板管理的桌面会接过去，关了窗口也还能粘
    #[cfg(target_os = "linux")]
    KEPT.take();
}
