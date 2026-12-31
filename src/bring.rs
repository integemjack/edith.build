//! 设置 › 通用 › 从别的工具导入：Friday 里的对话、模型、记忆这些，Claude Code、Codex、Xcode、Hermes 里的记忆、MCP 服务、技能，按哪来的、哪一类、哪个项目分成几组，
//! 默认全选，能展开一条条挑。找和拷都在大脑那台（`import.list` / `import.take`）。
//! Friday 的还有两份接在后面：定时任务、助手、聊天工具、脚本工具、钩子、声纹、本地能力归助手那头管（`bring.list` / `bring.take`，两个目录是大脑说的），
//! 等大脑搬完再搬——定时任务要认得那段对话，助手的设置要认得那个模型；远程机器、配色这些（taste.rs）记在这个窗口的配置里，看着本机时自己加上。
//! 看着远程时还能把这台电脑上的配置带过去：同一张单子，本机的 `edith --pack` 接到那台的 `edith --unpack` 上，密钥不经过这里。

use std::collections::HashSet;
use std::io::{Read, Write};
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::machines::{self, Machine};
use crate::places::leaf;
use crate::taste::Taste;
use crate::{Hit, Opts, State, UserEvent, install, look, net};

const GROUP: f32 = 52.0;
const ONE: f32 = 42.0;

/// 找到的：各组、不要的那几条、展开着的那几组
#[derive(Default)]
pub struct Bring {
    groups: Vec<Group>,
    off: HashSet<String>,
    /// 勾上就换掉这里的
    risky: HashSet<String>,
    /// 上一份单子里有哪些、哪些没勾：重新列的照着勾
    was: (HashSet<String>, HashSet<String>),
    open: HashSet<String>,
    /// 从这台电脑带到那台
    carry: bool,
    /// Friday 的数据、助手各在哪个目录（没有是空的）；归助手那头管的看到哪了，它列的是哪几条
    friday: Value,
    aide: Aide,
    theirs: HashSet<String>,
    /// 远程机器：编号就是地址
    machines: Vec<Machine>,
    /// 归这个窗口管的设置
    own: Vec<(String, Taste)>,
}

/// 勾着的，各归各的搬
struct Picked {
    brain: Vec<String>,
    aide: Vec<String>,
    machines: Vec<Machine>,
    own: Vec<Taste>,
}

#[derive(Default, PartialEq)]
enum Aide {
    /// 要问，还没问（没连上）
    #[default]
    Wait,
    Asked,
    /// 问完了、不用问；没问成为什么
    Done(String),
}

/// 大脑搬完以后还要助手搬的（空的是没有），已经搬好的；交给助手了，在等
pub struct Rest {
    take: Value,
    had: Value,
    sent: bool,
}

struct Group {
    title: String,
    count: String,
    /// id、第一行、第二行
    items: Vec<(String, String, String)>,
}

/// 按先后分组
fn groups(found: &Value) -> Vec<Group> {
    let mut all: Vec<((String, String, String), Group)> = Vec::new();
    for v in found["items"].as_array().into_iter().flatten() {
        let s = |key: &str| v[key].as_str().unwrap_or("").to_string();
        let (from, kind, project) = (s("from"), s("kind"), s("project"));
        let flat = s("text").split_whitespace().collect::<Vec<_>>().join(" ");
        // 从这台电脑带的没写从哪来
        let one = if kind == "memory" && from.is_empty() {
            (s("id"), flat, String::new())
        } else if kind == "memory" {
            (s("id"), flat, leaf(&s("file")).into())
        } else if kind == "journal" {
            (s("id"), format!("{} · {flat}", s("name")), String::new())
        } else if ["assistant", "voiceprint"].contains(&&*kind) && !flat.is_empty() {
            // 名字标题里有了：写里面是什么
            (s("id"), flat, String::new())
        } else if kind == "setting" && v["careful"] == true {
            (s("id"), s("name"), format!("{flat} · 这里也改过，勾上就换掉"))
        } else {
            (s("id"), s("name"), flat)
        };
        let key = (from, kind, project);
        let at = all.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
            let what = match key.1.as_str() {
                "session" => "对话",
                "secret" => "别的密钥（MCP 服务、脚本用的）",
                "memory" => "记忆",
                "mcp" => " MCP 服务",
                "model" => "模型（带密钥）",
                "service" => "在线服务（语音、生图这些，带密钥）",
                "key" if key.0.is_empty() => "密钥和那台不一样的 · 勾上就换成这台的",
                "key" => "密钥和这里不一样的 · 勾上就换成它的",
                "command" => "命令",
                "agent" => "子智能体",
                "plugin" => "插件",
                "loop" => "定时任务 · 搬过来先停着",
                "script" => "脚本工具",
                "hook" => "钩子",
                "assistant" if v["careful"] == true => "助手 · 勾上就换掉这里改过的设置",
                "assistant" => "助手的设置",
                "journal" => "助手聊过的",
                "channel" => "聊天工具 · 搬过来先关着",
                "voiceprint" => "声纹",
                "voice" => "音色",
                "power" => "本地能力（语音、大模型这些，连下好的模型）",
                "machine" => "远程机器",
                "setting" => "设置",
                _ => "技能",
            };
            let of = if key.2.is_empty() { String::new() } else { format!(" · 只在 {}", leaf(&key.2)) };
            let title = if key.0.is_empty() { what.trim().to_string() } else { format!("{} 的{what}{of}", key.0) };
            all.push((key, Group { title, count: String::new(), items: Vec::new() }));
            all.len() - 1
        });
        all[at].1.items.push(one);
    }
    // 几个目录最后一段一样：多写上面一段，分得出来
    let titles: Vec<String> = all.iter().map(|(_, g)| g.title.clone()).collect();
    for (key, g) in all.iter_mut().filter(|(key, g)| !key.2.is_empty() && titles.iter().filter(|t| **t == g.title).count() > 1) {
        let parts: Vec<&str> = key.2.split(['/', '\\']).filter(|part| !part.is_empty()).collect();
        let what = g.title.rsplit_once(" · 只在 ").map_or("", |(what, _)| what);
        g.title = format!("{what} · 只在 {}", parts[parts.len().saturating_sub(2)..].join("/"));
    }
    all.into_iter().map(|((_, kind, _), g)| Group { count: format!("{} {}", g.items.len(), match kind.as_str() { "memory" => "条", "session" => "段", "machine" => "台", "setting" => "样", "assistant" | "journal" => "份", _ => "个" }), ..g }).collect()
}

fn ids(found: &Value) -> HashSet<String> {
    found["items"].as_array().into_iter().flatten().filter_map(|v| v["id"].as_str()).map(str::to_string).collect()
}

/// 会盖掉那台的（换密钥、换助手的设置）：先不勾
fn changed(found: &Value) -> HashSet<String> {
    let all = found["items"].as_array().into_iter().flatten().filter(|v| v["kind"] == "key" || v["careful"] == true);
    all.filter_map(|v| v["id"].as_str()).map(str::to_string).collect()
}

/// 两头各搬了几个加起来，没成的接在一起
fn sum(mut a: Value, b: &Value) -> Value {
    let Some(all) = a.as_object_mut() else { return b.clone() };
    for (key, v) in b.as_object().into_iter().flatten() {
        let had = all.entry(key).or_insert(json!(null));
        *had = match (&*had, v) {
            (Value::Array(x), Value::Array(y)) => json!([&x[..], &y[..]].concat()),
            (Value::Null, v) => v.clone(),
            (x, y) => json!(x.as_u64().unwrap_or(0) + y.as_u64().unwrap_or(0)),
        };
    }
    a
}

/// 拷完说一句；没成的另外写
fn done(v: &Value, carry: bool) -> (String, String) {
    let n = |key: &str| v[key].as_u64().unwrap_or(0);
    let all = [("session", "段对话"), ("model", "个模型"), ("service", "个在线服务"), ("key", "个新密钥"), ("secret", "个密钥"), ("memory", "条记忆"), ("mcp", "个 MCP 服务"), ("plugin", "个插件"), ("skill", "个技能"), ("command", "个命令"), ("agent", "个子智能体"),
        ("loop", "个定时任务"), ("script", "个脚本工具"), ("hook", "个钩子"), ("channel", "个聊天工具"), ("machine", "台远程机器"), ("voice", "个音色"), ("power", "个本地能力"), ("setting", "样设置")];
    // 只有一份的不数
    let whole = [("assistant", "助手的设置"), ("journal", "助手聊过的"), ("voiceprint", "声纹")];
    let did = if carry { "带过去了" } else { "导入了" };
    let all = all.iter().filter(|(key, _)| n(key) > 0).map(|(key, what)| format!("{} {what}", n(key)));
    let all: Vec<String> = all.chain(whole.iter().filter(|(key, _)| n(key) > 0).map(|(_, what)| what.to_string())).collect();
    let failed = v["failed"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("；");
    if all.is_empty() {
        return (format!("没有{}新的", did.trim_end_matches('了')), failed);
    }
    // 会自己动手的先停着：Friday 还开着的话一件事会做两遍
    let held: Vec<&str> = [("loop", "定时任务"), ("channel", "聊天工具")].iter().filter(|(key, _)| n(key) > 0).map(|(_, what)| *what).collect();
    let held = if held.is_empty() { String::new() } else { format!("；{}先停着，在设置里打开", held.join("、")) };
    // 在后台装：拷模型、下缺的要一会儿
    let held = held + if n("power") > 0 { "；本地能力正在装，好没好在设置的「模型 › 能力」里看" } else { "" };
    (format!("{did} {}{held}", all.join("、")), failed)
}

impl Bring {
    /// 归助手管的、归这个窗口的：接在大脑找到的 Friday 那几组后面；已经有那一组的（设置三处都有）并进去
    fn add(&mut self, found: &Value) {
        let mut at = self.groups.iter().rposition(|g| g.title.starts_with("Friday 的")).map_or(0, |i| i + 1);
        for g in groups(found) {
            if let Some(had) = self.groups.iter_mut().find(|had| had.title == g.title) {
                had.items.extend(g.items);
                had.count = format!("{} {}", had.items.len(), g.count.split(' ').next_back().unwrap_or(""));
            } else {
                self.groups.insert(at, g);
                at += 1;
            }
        }
        let risky = changed(found);
        self.off.extend(risky.iter().cloned());
        self.risky.extend(risky);
        self.as_before();
    }

    fn split(&self) -> Picked {
        let mut picked = Picked { brain: Vec::new(), aide: Vec::new(), machines: Vec::new(), own: Vec::new() };
        for id in self.ids() {
            if let Some(m) = self.machines.iter().find(|m| m.host == id) {
                picked.machines.push(m.clone());
            } else if let Some((_, taste)) = self.own.iter().find(|one| one.0 == id) {
                picked.own.push(taste.clone());
            } else {
                if self.theirs.contains(id) { &mut picked.aide } else { &mut picked.brain }.push(id.into());
            }
        }
        picked
    }

    fn ids(&self) -> Vec<&str> {
        self.groups.iter().flat_map(|g| &g.items).map(|i| i.0.as_str()).filter(|id| !self.off.contains(*id)).collect()
    }

    /// 勾上几条
    fn on(&self, g: &Group) -> usize {
        g.items.iter().filter(|i| !self.off.contains(&i.0)).count()
    }

    fn turn(&mut self, ids: Vec<String>, on: bool) {
        for id in ids {
            if on { self.off.remove(&id) } else { self.off.insert(id) };
        }
    }

    /// 上一份单子里有的照那时勾的
    fn as_before(&mut self) {
        let known: Vec<String> = self.groups.iter().flat_map(|g| &g.items).map(|i| i.0.clone()).filter(|id| self.was.0.contains(id)).collect();
        let (off, on) = known.into_iter().partition(|id| self.was.1.contains(id));
        self.turn(off, false);
        self.turn(on, true);
    }

    /// 接着用上一份单子的勾
    fn after(&mut self, old: Bring) {
        self.was = (old.groups.iter().flat_map(|g| &g.items).map(|i| i.0.clone()).collect(), old.off);
        self.open = old.open;
        self.as_before();
    }

    /// 有勾着的就都去掉；一样没勾就都勾上，会盖掉这里的那几样照旧要自己勾
    fn turn_all(&mut self) {
        let on = self.ids().is_empty();
        let all = self.groups.iter().flat_map(|g| &g.items).map(|i| i.0.clone());
        self.off = if on { self.risky.clone() } else { all.collect() };
    }
}

/// 别的工具里有、这里还没有的：哪几样、写什么；一样也没有的是说自己导入了什么
pub struct News {
    host: Option<String>,
    ids: Vec<String>,
    label: String,
    /// 能从哪搬几个模型过来（没有是空的）：一个模型都没接时第一眼就给
    models: String,
}

/// 提过的不算
fn fresh(found: &Value, offered: impl Fn(&str) -> bool) -> Option<News> {
    let new: Vec<&Value> = found["items"].as_array()?.iter().filter(|v| v["id"].as_str().is_some_and(|id| !offered(id))).collect();
    let from = new.first()?["from"].as_str()?;
    let more = if new.iter().any(|v| v["from"] != from) { "等" } else { "" };
    let models: Vec<_> = new.iter().filter(|v| v["kind"] == "model").collect();
    let models = models.first().map_or(String::new(), |v| format!("这台上的 {} 里接好了 {} 个模型，连同对话、记忆、设置都能搬过来", v["from"].as_str().unwrap_or(""), models.len()));
    Some(News { host: None, models, label: format!("{from} {more}有 {} 样能导入", new.len()), ids: new.iter().filter_map(|v| v["id"].as_str()).map(str::to_string).collect() })
}

/// 说错的那行；太旧的不认识这两个选项
fn why((ok, stdout, stderr): (bool, Vec<u8>, Vec<u8>), whose: &str) -> Result<Vec<u8>, String> {
    if ok {
        return Ok(stdout);
    }
    let said = String::from_utf8_lossy(&stderr);
    let said = said.trim().lines().last().unwrap_or("什么都没说").trim_start_matches("edith：").to_string();
    if install::lacking(&said) {
        return Err(format!("{whose}还没装 EDITH：先打开一次那台上的目录，会自己装"));
    }
    Err(if said.contains("不认识的选项") { format!("{whose}的 edith 旧了，还不会这个：等它更新") } else { format!("{whose}：{said}") })
}

/// 传着的那一趟：过去了多少字节；要停下
#[derive(Default)]
pub struct Flow {
    pub sent: AtomicU64,
    pub stop: AtomicBool,
}

pub const STOPPED: &str = "停下了";

/// 在另一个线程里读完
fn drain(from: Option<impl Read + Send + 'static>) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = from.map(|mut from| from.read_to_end(&mut all));
        all
    })
}

/// 一头的 edith 接到另一头的 edith 上，从这里过一道，数过去了多少；ids 给前面那头的标准输入，tick 隔一会儿叫一次。回的是后面那头说的
pub fn pipe(from: Command, ids: Option<Value>, to: Command, flow: &Arc<Flow>, tick: &dyn Fn()) -> Result<Value, String> {
    let ((program, args, envs), (there, there_args, there_envs)) = (from, to);
    let mut here = net::spawn(net::command(program).args(args).envs(envs).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())).map_err(|e| format!("起不了这台的 edith：{e}"))?;
    let there = net::spawn(net::command(there).args(there_args).envs(there_envs).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()));
    let mut there = there.map_err(|e| {
        let _ = here.kill();
        format!("跑不了 ssh：{e}")
    })?;
    let (mut read, mut write, count) = (here.stdout.take().unwrap(), there.stdin.take().unwrap(), flow.clone());
    let (mine, said, wrong) = (drain(here.stderr.take()), drain(there.stdout.take()), drain(there.stderr.take()));
    // 写不过去就松手：前面那头跟着写不出去
    std::thread::spawn(move || {
        let mut some = vec![0; 256 << 10];
        while let Ok(n @ 1..) = read.read(&mut some) {
            if write.write_all(&some[..n]).is_err() {
                break;
            }
            count.sent.fetch_add(n as u64, Ordering::Relaxed);
        }
    });
    if let (Some(mut input), Some(ids)) = (here.stdin.take(), ids) {
        let _ = input.write_all(ids.to_string().as_bytes());
    }
    let (mut ended, mut arrived, mut stopped, mut told) = (None, None, None::<Instant>, Instant::now());
    while ended.is_none() || arrived.is_none() {
        ended = ended.or(here.try_wait().map_err(|e| e.to_string())?);
        arrived = arrived.or(there.try_wait().map_err(|e| e.to_string())?);
        // 停：先停送的，收的那头自己收拾写到一半的；它不理再停它
        match stopped {
            None if flow.stop.load(Ordering::Relaxed) => {
                let _ = here.kill();
                stopped = Some(Instant::now());
            }
            Some(at) if at.elapsed() > Duration::from_secs(5) => drop(there.kill()),
            _ => {}
        }
        if told.elapsed() > Duration::from_millis(250) {
            tick();
            told = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let ok = |status: Option<ExitStatus>| status.is_some_and(|s| s.success());
    // 收完了才点的停：当没点
    if stopped.is_some() && !ok(arrived) {
        return Err(STOPPED.into());
    }
    let said = why((ok(arrived), said.join().unwrap_or_default(), wrong.join().unwrap_or_default()), "那台");
    let sent = why((ok(ended) || stopped.is_some(), Vec::new(), mine.join().unwrap_or_default()), "这台");
    match (said, sent) {
        (Ok(said), Ok(_)) => serde_json::from_slice(&said).map_err(|_| "那台回的看不懂".into()),
        (Err(e), Ok(_)) => Err(e),
        // 两头都没成：没收到东西是这台没给
        (Err(e), Err(mine)) => Err(if e.contains("没有收") { mine } else { e }),
        (Ok(_), Err(mine)) => Err(mine),
    }
}

/// 程序、参数、环境变量
type Command = (String, Vec<String>, Vec<(String, String)>);

/// 在途的那一趟：回来的是单子、带完了的数
pub type Carrying = Receiver<(bool, Result<Value, String>)>;

impl State {
    /// Friday 归助手那头管的：连上了就问它，回来了接在单子后面
    fn ask_rest(&mut self) {
        let came = self.aide.bring.take();
        let connected = self.aide.connected();
        let Some(Kind::Bring { found: Some(b), .. }) = self.page.as_mut().map(|p| &mut p.kind) else { return };
        if b.aide == Aide::Wait && connected {
            b.aide = Aide::Asked;
            let friday = b.friday.clone();
            self.aide.ask("bring.list", friday, Ask::Bring);
        } else if let (Some(came), Aide::Asked) = (came, &b.aide) {
            b.aide = Aide::Done(match came {
                Ok(v) => {
                    b.theirs = ids(&v);
                    b.add(&v);
                    String::new()
                }
                Err((-32601, _)) => "定时任务、助手这几样还搬不了：那台的助手程序旧了，等它自己更新".into(),
                Err((_, e)) => format!("定时任务、助手这几样没列出来：{e}"),
            });
        }
    }

    /// 勾好的搬过来：大脑先搬，搬完了 `follow_rest` 再叫助手搬
    fn take_bring(&mut self) {
        let Some(Kind::Bring { found: Some(b), .. }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let picked = b.split();
        let mut take = Value::Null;
        if !picked.aide.is_empty() {
            take = b.friday.clone();
            take["ids"] = json!(picked.aide);
        }
        let had = json!({ "machine": picked.machines.len(), "setting": picked.own.len() });
        let mine = (!picked.brain.is_empty()).then(|| json!(picked.brain));
        picked.machines.into_iter().for_each(machines::keep);
        picked.own.into_iter().for_each(|taste| self.take_taste(taste));
        self.rest = Some(Rest { take, had, sent: false });
        match mine {
            Some(ids) => self.brain.take_bring(ids),
            None => self.brain.brought = Some(json!({})),
        }
    }

    /// 大脑搬完了：还有要助手搬的就交给它，等它也完了再一起说
    fn follow_rest(&mut self) {
        let said = self.aide.brought.take();
        let Some(rest) = self.rest.take() else { return };
        if let Some(v) = said {
            self.brain.waiting = false;
            self.brain.brought = Some(sum(rest.had, &v.unwrap_or_else(|(_, e)| json!({ "failed": [e] }))));
        } else if rest.sent || self.brain.taking() {
            self.rest = Some(rest);
        } else if let Some(v) = self.brain.brought.take() {
            let had = sum(rest.had, &v);
            if rest.take.is_null() {
                self.brain.brought = Some(had);
            } else if self.aide.connected() {
                self.brain.waiting = true;
                self.aide.ask("bring.take", rest.take, Ask::Brought);
                self.rest = Some(Rest { take: Value::Null, had, sent: true });
            } else {
                self.brain.brought = Some(sum(had, &json!({ "failed": ["定时任务、助手这几样：助手断开了，等它连上再试一次"] })));
            }
        }
        // 大脑那头没成：剩下的也不搬，单子还在，能再点
    }

    /// 本机的 --pack 接到那台的 --unpack 上；ids 是空的只看缺什么
    fn carry(&mut self, o: &Opts, ids: Option<Value>) {
        self.brain.page_error.clear();
        let Some(place) = self.place.clone().filter(|p| p.host.is_some()) else { return };
        let Some(edith) = install::local() else {
            self.brain.page_error = "这台电脑还没装 EDITH：打开一个这台上的目录就会装".into();
            return;
        };
        let (from, to): (&[&str], &[&str]) = if ids.is_some() { (&["--pack", "--pick"], &["--unpack"]) } else { (&["--pack", "--list"], &["--unpack", "--list"]) };
        let (program, args, envs) = crate::edith_command(o, &place, to);
        let from: Vec<String> = from.iter().map(|a| a.to_string()).collect();
        let (tx, rx) = channel();
        let proxy = self.proxy.clone();
        let take = ids.is_some();
        std::thread::spawn(move || {
            let here = (edith.to_string_lossy().into_owned(), from, Vec::new());
            let _ = tx.send((take, pipe(here, ids, (program, args, envs), &Arc::default(), &|| ())));
            let _ = proxy.send_event(UserEvent::Wake);
        });
        self.brain.waiting = take;
        self.carrying = Some(rx);
    }

    /// 带的那一趟回来了
    fn carried(&mut self) {
        let Some((take, result)) = self.carrying.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        self.carrying = None;
        self.brain.waiting &= !take;
        match result {
            Ok(v) if take => {
                self.brain.brought = Some(v);
                self.brain.look_tools();
                self.brain.forget_memos();
            }
            Ok(v) => self.brain.bring = Some(v),
            Err(e) => self.brain.page_error = e,
        }
    }

    /// 连上一台头一回：看看别的工具里有没有新的。等第一屏的都要到了再问，不跟它们抢
    fn look_news(&mut self) {
        let mode = self.kept.borrow().news().to_string();
        if let Some(found) = self.brain.news.take() {
            let host = self.place.as_ref().and_then(|p| p.host.clone());
            self.news = fresh(&found, |id| self.kept.borrow().offered(id)).filter(|_| mode != "off").map(|news| News { host, ..news });
            // 直接导入：没成的也只试这一回
            if mode == "auto" && !self.brain.waiting && let Some(news) = self.news.take() {
                self.brain.take_bring(json!(news.ids));
                self.kept.borrow_mut().offer(news.ids);
            }
        }
        let ready = mode != "off" && self.alone.is_none() && self.brain.manage && self.brain.listed;
        if let Some(place) = self.place.as_ref().filter(|_| ready) {
            let host = place.host.clone().unwrap_or_default();
            if self.kept.borrow_mut().looked.insert(host) {
                self.brain.look_news();
            }
        }
    }

    /// 说的是开着的这台
    pub fn has_news(&self) -> bool {
        self.news.as_ref().zip(self.place.as_ref()).is_some_and(|(news, place)| news.host == place.host)
    }

    /// 看过了、不要：这几样不再提
    pub fn skip_news(&mut self) {
        if let Some(news) = self.news.take() {
            self.kept.borrow_mut().offer(news.ids);
        }
    }

    pub fn set_news(&mut self, mode: &str) {
        let mut kept = self.kept.borrow_mut();
        kept.set_news(mode);
        kept.looked.clear();
        drop(kept);
        self.news = None;
    }

    /// 一个模型都没接：别的工具里接好的能搬过来
    pub fn ready_models(&self) -> Option<String> {
        self.news.as_ref().filter(|news| self.brain.unset && self.has_news() && !news.models.is_empty()).map(|news| news.models.clone())
    }

    /// 会话列表下面的一行
    pub fn draw_news(&mut self, y: f32, quads: &mut Vec<Quad>) {
        let Some((label, did)) = self.news.as_ref().filter(|_| self.has_news()).map(|news| (news.label.clone(), news.ids.is_empty())) else { return };
        let r = [8.0, y, self.side() - 17.0, 34.0];
        let (wash, close) = (self.wash(), [r[0] + r[2] - 32.0, y + 3.0, 28.0, 28.0]);
        quads.push(Quad::new(r[0], r[1], r[2], r[3], wash(if self.over(r) && !self.over(close) { look::FILL3 } else { look::FILL2 }), 10.0, NO_CLIP));
        self.words(&label, 12.5, false, r[0] + 12.0, y + 9.0, r[2] - 46.0, NO_CLIP, look::INK);
        self.hits.push((r, Hit::Bring));
        self.small_sign(crate::icon::Icon::Close, if did { "知道了" } else { "不用，别再提这几样" }, close, NO_CLIP, look::DIM);
        self.hits.push((close, Hit::NoNews));
    }

    pub fn follow_bring(&mut self, o: &Opts) {
        self.look_news();
        self.carried();
        self.follow_rest();
        let carry = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Bring { carry: true, .. }));
        let news = (self.brain.bring.take(), self.brain.brought.take());
        let looking = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Bring { .. }));
        if let (Some(mut v), true) = (news.0, looking) {
            let friday = v["friday"].take();
            let mut b = Bring { groups: groups(&v), off: changed(&v), risky: changed(&v), carry, ..Bring::default() };
            if let Some(Kind::Bring { found, .. }) = self.page.as_mut().map(|p| &mut p.kind)
                && let Some(old) = found.take()
            {
                b.after(old);
            }
            if friday.is_null() {
                b.aide = Aide::Done(String::new());
            } else if self.place.as_ref().is_some_and(|p| p.host.is_none()) {
                b.machines = machines::theirs(friday["data"].as_str().unwrap_or("").as_ref());
                let one = |m: &Machine| json!({ "id": m.host, "from": "Friday", "kind": "machine", "name": m.title(), "text": if m.name.is_empty() { "" } else { &m.host } });
                b.add(&json!({ "items": b.machines.iter().map(one).collect::<Vec<_>>() }));
                for (id, taste, item) in self.tastes(&friday["prefs"]) {
                    b.own.push((id, taste));
                    b.add(&json!({ "items": [item] }));
                }
            }
            b.friday = friday;
            self.page.as_mut().unwrap().kind = Kind::Bring { carry, found: Some(b) };
            self.retry_aide();
        }
        self.ask_rest();
        if let Some(v) = news.1 {
            let (said, failed) = done(&v, carry);
            self.skip_news();
            self.brain.look_models();
            self.brain.reask();
            self.brain.look_talks();
            // 在线服务是助手那边管的：问一声它就重读
            // 声纹也可能是刚搬来的：再问一声登记过没有
            self.aide.printed = false;
            if self.aide.connected() {
                self.aide.ask("capabilities.state", json!({}), Ask::Do("看在线服务"));
                // 插件也是：列一遍就把它的 MCP 服务、子智能体、钩子接上
                self.aide.ask("plugins.list", json!({}), Ask::Plugins);
            }
            if !looking && self.kept.borrow().news() == "auto" {
                // 自己导入的：刚打开时闪一下多半看不到，留着，点掉才收
                let host = self.place.as_ref().and_then(|p| p.host.clone());
                let label = if failed.is_empty() { said } else { format!("{said}，有的没成") };
                self.news = Some(News { host, ids: Vec::new(), label, models: String::new() });
                return;
            }
            self.say(said);
            if looking && failed.is_empty() && self.brain.unset && v["model"].as_u64() > Some(0) {
                // 头一回，模型有了：能说话了
                self.shut_page();
            } else if looking && failed.is_empty() {
                // 从「接一家服务」来的也不用填了
                self.open_tab(self.tab);
            } else if looking {
                // 没成的还在单子里：重新列，勾着哪些不变
                if carry {
                    self.carry(o, None);
                } else {
                    self.brain.look_bring();
                }
                self.brain.page_error = failed;
            }
        }
    }

    fn look_bring(&mut self, o: &Opts, carry: bool) {
        self.carrying = None;
        if !self.in_sheet() {
            self.open_tab(crate::settings::Tab::General);
        }
        self.sheet(Page::new(Kind::Bring { carry, found: None }));
        if carry {
            self.carry(o, None);
        } else {
            self.look_page();
        }
    }

    pub fn press_bring(&mut self, hit: Hit, o: &Opts) -> bool {
        if matches!(hit, Hit::Bring | Hit::Carry) {
            // 列出来看过就算提过；还一个模型都没有的，退回去要看得到
            if hit == Hit::Bring && self.has_news() && self.ready_models().is_none() {
                self.skip_news();
            }
            self.look_bring(o, hit == Hit::Carry);
            return true;
        }
        let Some(Kind::Bring { found: Some(b), .. }) = self.page.as_mut().map(|p| &mut p.kind) else { return false };
        match hit {
            Hit::BringAll => b.turn_all(),
            Hit::BringGroup(i) => {
                if let Some(g) = b.groups.get(i) {
                    let on = b.on(g) == 0;
                    b.turn(g.items.iter().map(|i| i.0.clone()).collect(), on);
                }
            }
            Hit::BringOpen(i) => {
                if let Some(g) = b.groups.get(i)
                    && !b.open.remove(&g.title)
                {
                    b.open.insert(g.title.clone());
                }
            }
            Hit::BringOne(i, k) => {
                if let Some(id) = b.groups.get(i).and_then(|g| g.items.get(k)).map(|i| i.0.clone()) {
                    let on = b.off.contains(&id);
                    b.turn(vec![id], on);
                }
            }
            Hit::BringTake if !self.brain.waiting && self.rest.is_none() => {
                if b.carry {
                    let ids = json!(b.ids());
                    self.carry(o, Some(ids));
                } else {
                    self.take_bring();
                }
            }
            Hit::BringTake => {}
            _ => return false,
        }
        true
    }

    /// 打勾的框：全勾、勾了几条、没勾
    pub fn tick(&mut self, x: f32, y: f32, all: bool, some: bool, clip: [f32; 4], quads: &mut Vec<Quad>) {
        quads.push(Quad::new(x, y, 18.0, 18.0, rgba(if some { look::TINT } else { look::FILL3 }, 1.0), 5.0, clip));
        if some {
            self.words(if all { "✓" } else { "–" }, 13.0, true, x + if all { 3.5 } else { 5.0 }, y + 1.0, 18.0, clip, look::INK);
        }
    }

    pub fn draw_bring(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let carry = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Bring { carry: true, .. }));
        let host = self.place.as_ref().and_then(|p| p.host.clone()).unwrap_or_default();
        let (title, note) = if carry {
            (format!("从这台电脑带到 {}", crate::machines::title(&host)), "拷一份过去，那台已经有的不盖。密钥也存到那台，能登录那个账号的人都读得到；MCP 服务、插件要的程序那台也得有")
        } else {
            ("从别的工具导入".into(), "拷一份过来，原来的不动；这里已经有的不列。Friday、Claude Code 的技能和命令本来就能用，不用导入")
        };
        let (x, w, y) = self.draw_head(area, 640.0, &title, note, quads);
        // 借出来画，画完放回去
        let Some(p) = self.page.as_mut() else { return };
        let Kind::Bring { found, .. } = &mut p.kind else { return };
        let Some(b) = found.take() else {
            if self.brain.page_error.is_empty() {
                self.words(self.awaiting(if carry { "正在比两边缺什么…" } else { "正在找…" }), 13.0, false, x, y, w, NO_CLIP, look::FAINT);
            }
            self.draw_page_error(x, y, w);
            return;
        };
        // 归助手管的还没列出来、列不出来
        let more = match &b.aide {
            _ if carry => "",
            Aide::Done(why) => why,
            _ if self.aide.absent() => "还有定时任务、助手的设置这几样归后台程序管，还没装（四十多 MB）",
            _ if self.aide.installing.is_some() => "正在装后台程序，装好接着列定时任务、助手的设置这几样",
            _ => "还在看定时任务、助手这几样",
        }
        .to_string();
        if b.groups.is_empty() && more.is_empty() {
            self.words(if carry { "没有要带的：这台有的那台都有了，密钥也一样" } else { "没有新的：Friday、Claude Code、Codex、Xcode、Hermes 里有的这里都有了，或者那台没装它们" }, 13.0, false, x, y, w, NO_CLIP, look::FAINT);
        }
        let total: f32 = b.groups.iter().map(|g| GROUP + 6.0 + if b.open.contains(&g.title) { g.items.len() as f32 * ONE } else { 0.0 }).sum();
        let bottom = crate::settings::foot(area, y, total, 84.0);
        let clip = [area[0], y, area[0] + area[2], bottom];
        let mut ly = y - self.scrolled(y, bottom, total);
        for (i, g) in b.groups.iter().enumerate() {
            let (on, open) = (b.on(g), b.open.contains(&g.title));
            if ly + GROUP > y && ly < bottom {
                let r = [x, ly, w, GROUP];
                quads.push(Quad::fill(r, if self.over(r) { look::FILL2 } else { look::FILL1 }, 10.0, clip));
                self.hit_in(r, clip, Hit::BringGroup(i));
                self.name("", crate::bones::clip_rect(r, clip), Some(on == g.items.len()));
                self.tick(x + 14.0, ly + 17.0, on == g.items.len(), on > 0, clip, quads);
                let left = self.buttons(x + w - 10.0, ly + 12.0, &[(if open { "收起" } else { "展开" }, look::FILL3, Hit::BringOpen(i))], clip, quads);
                let count = if on == 0 || on == g.items.len() { g.count.clone() } else { format!("{on} / {}", g.count) };
                let edge = self.text_right(&count, left - 12.0, ly + 18.0, clip, look::DIM);
                self.words(&g.title, 14.0, false, x + 44.0, ly + 7.0, edge - x - 56.0, clip, look::INK);
                // 不展开也看得出有些什么
                let names: Vec<&str> = g.items.iter().take(6).map(|i| i.1.as_str()).collect();
                self.words(&(names.join("、") + if g.items.len() > 6 { "…" } else { "" }), 11.5, false, x + 44.0, ly + 28.0, edge - x - 56.0, clip, look::FAINT);
            }
            ly += GROUP;
            if open {
                for (k, (id, name, note)) in g.items.iter().enumerate() {
                    if ly + ONE > y && ly < bottom {
                        let r = [x + 4.0, ly + 1.0, w - 8.0, ONE - 2.0];
                        if self.over(r) {
                            quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
                        }
                        self.hit_in(r, clip, Hit::BringOne(i, k));
                        let on = !b.off.contains(id);
                        self.name("", crate::bones::clip_rect(r, clip), Some(on));
                        self.tick(x + 44.0, ly + 12.0, true, on, clip, quads);
                        self.words(name, 13.0, false, x + 74.0, ly + if note.is_empty() { 12.0 } else { 3.0 }, w - 90.0, clip, if on { look::INK } else { look::DIM });
                        self.words(note, 11.5, false, x + 74.0, ly + 22.0, w - 90.0, clip, look::FAINT);
                    }
                    ly += ONE;
                }
            }
            ly += 6.0;
        }
        let (n, many) = (b.ids().len(), b.groups.len() > 1);
        if let Some(Kind::Bring { found, .. }) = self.page.as_mut().map(|p| &mut p.kind) {
            *found = Some(b);
        }
        let label = match (carry, self.brain.waiting || self.rest.is_some()) {
            (false, true) => "正在导入…".into(),
            (true, true) => "正在带过去…".into(),
            (false, false) => format!("导入 {n} 项"),
            (true, false) => format!("带过去 {n} 项"),
        };
        self.draw_foot([x, bottom, w], (n > 0).then_some((&label, Hit::BringTake)), quads);
        if many && !self.brain.waiting && self.rest.is_none() {
            self.buttons(x + w, bottom + 18.0, &[(if n > 0 { "都不勾" } else { "都勾上" }, look::FILL2, Hit::BringAll)], NO_CLIP, quads);
        }
        if self.brain.page_error.is_empty() && !more.is_empty() {
            self.draw_lack(&more, [x, bottom + 52.0, w], NO_CLIP, quads);
        }
    }

    /// 勾好几样以后最下面那行：做、取消；一样没勾的只有「好」
    pub fn draw_foot(&mut self, [x, y, w]: [f32; 3], go: Option<(&str, Hit)>, quads: &mut Vec<Quad>) {
        quads.push(Quad::new(x, y + 6.0, w, 1.0, rgba(look::FILL3, 1.0), 0.0, NO_CLIP));
        if let Some((label, hit)) = go {
            let r = self.button(x, y + 18.0, label, look::TINT, look::INK, hit, quads);
            self.button(x + r[2] + 8.0, y + 18.0, "取消", look::FILL2, look::SOFT, Hit::BackToList, quads);
        } else {
            self.button(x, y + 18.0, "好", look::TINT, look::INK, Hit::BackToList, quads);
        }
        self.draw_page_error(x, y + 56.0, w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_and_picks() {
        let one = |id: &str, from: &str, kind: &str, name: &str, project: &str| json!({ "id": id, "from": from, "kind": kind, "name": name, "text": "一\n二", "project": project, "file": "/a/b.md" });
        let found = json!({ "items": [one("1", "Claude Code", "memory", "", ""), one("2", "Claude Code", "memory", "", "/w/站点"), one("3", "Claude Code", "memory", "", ""),
            one("4", "Codex", "mcp", "docs", "")] });
        let news = |known: &[&str]| fresh(&found, |id| known.contains(&id)).map(|n| (n.label, n.ids.len()));
        assert_eq!(news(&[]), Some(("Claude Code 等有 4 样能导入".into(), 4)));
        assert_eq!(news(&["1", "2", "3"]), Some(("Codex 有 1 样能导入".into(), 1)));
        assert_eq!(fresh(&found, |_| false).unwrap().models, "");
        let friday = json!({ "items": [{ "id": "1", "from": "Friday", "kind": "session" }, { "id": "2", "from": "Friday", "kind": "model" }] });
        assert_eq!(fresh(&friday, |_| false).unwrap().models, "这台上的 Friday 里接好了 1 个模型，连同对话、记忆、设置都能搬过来");
        assert_eq!((news(&["1", "2", "3", "4"]), fresh(&json!({}), |_| false).is_none()), (None, true));
        let mut b = Bring { groups: groups(&found), ..Bring::default() };
        let titles: Vec<_> = b.groups.iter().map(|g| (g.title.as_str(), g.count.as_str())).collect();
        assert_eq!(titles, [("Claude Code 的记忆", "2 条"), ("Claude Code 的记忆 · 只在 站点", "1 条"), ("Codex 的 MCP 服务", "1 个")]);
        assert_eq!((b.groups[0].items[0].1.as_str(), b.groups[0].items[0].2.as_str(), b.groups[2].items[0].1.as_str()), ("一 二", "b.md", "docs"));
        let same = json!({ "items": [one("1", "Friday", "memory", "", "C:\\w\\甲\\站点"), one("2", "Friday", "memory", "", "/w/乙/站点/"), one("3", "Friday", "memory", "", "/w/别的")] });
        assert_eq!(groups(&same).iter().map(|g| g.title.as_str()).collect::<Vec<_>>(), ["Friday 的记忆 · 只在 甲/站点", "Friday 的记忆 · 只在 乙/站点", "Friday 的记忆 · 只在 别的"]);
        b.turn(vec!["3".into(), "4".into()], false);
        assert_eq!((b.ids(), b.on(&b.groups[0])), (vec!["1", "2"], 1));
        b.turn(vec!["3".into()], true);
        assert_eq!(b.ids().len(), 3);
        assert_eq!(done(&json!({ "memory": 12, "mcp": 0, "skill": 1, "failed": ["x：太大"] }), false), ("导入了 12 条记忆、1 个技能".into(), "x：太大".into()));
        let friday = json!({ "items": [{ "id": "1", "from": "Friday", "kind": "session", "name": "改配置", "text": "2026-10-01 · /w" }, { "id": "2", "from": "Friday", "kind": "key", "name": "深" }] });
        assert_eq!(groups(&friday).iter().map(|g| (g.title.as_str(), g.count.as_str())).collect::<Vec<_>>(), [("Friday 的对话", "1 段"), ("Friday 的密钥和这里不一样的 · 勾上就换成它的", "1 个")]);
        assert_eq!(done(&json!({ "session": 3, "secret": 1 }), false).0, "导入了 3 段对话、1 个密钥");
        assert_eq!(done(&json!({ "model": 1, "command": 2 }), true).0, "带过去了 1 个模型、2 个命令");
        assert_eq!(done(&json!({ "key": 1 }), true).0, "带过去了 1 个新密钥");
        let keys = json!({ "items": [{ "id": "1", "kind": "model" }, { "id": "2", "kind": "key", "name": "深" }] });
        assert_eq!((changed(&keys), groups(&keys).len()), (HashSet::from(["2".to_string()]), 2));
        assert_eq!(done(&json!({}), true).0, "没有带过去新的");
        let all = json!({ "session": 1, "loop": 2, "journal": 1, "channel": 0, "machine": 1 });
        assert_eq!(done(&all, false).0, "导入了 1 段对话、2 个定时任务、1 台远程机器、助手聊过的；定时任务先停着，在设置里打开");
        assert_eq!(done(&json!({ "power": 2, "channel": 1 }), false).0, "导入了 1 个聊天工具、2 个本地能力；聊天工具先停着，在设置里打开；本地能力正在装，好没好在设置的「模型 › 能力」里看");
        let power = groups(&json!({ "items": [{ "id": "1", "from": "Friday", "kind": "power", "name": "本地语音", "text": "0.5.2 · 1.9 GB，不用再下" }] }));
        assert_eq!((power[0].title.as_str(), power[0].count.as_str(), power[0].items[0].2.as_str()), ("Friday 的本地能力（语音、大模型这些，连下好的模型）", "1 个", "0.5.2 · 1.9 GB，不用再下"));
        let carried = groups(&json!({ "items": [{ "id": "1", "kind": "model", "name": "深", "text": "m · a.com" }, { "id": "2", "kind": "memory", "name": "", "text": "用中文" }] }));
        assert_eq!(carried.iter().map(|g| (g.title.as_str(), g.items[0].1.as_str(), g.items[0].2.as_str())).collect::<Vec<_>>(), [("模型（带密钥）", "深", "m · a.com"), ("记忆", "用中文", "")]);
    }

    /// 归助手管的、远程机器接在 Friday 那几组后面；搬的时候各归各的
    #[test]
    fn the_rest_of_friday() {
        let one = |id: &str, from: &str, kind: &str, careful: bool| json!({ "id": id, "from": from, "kind": kind, "name": id, "text": "", "careful": careful });
        let first = json!({ "items": [one("1", "Friday", "session", false), one("2", "Codex", "mcp", false)] });
        let rest = json!({ "items": [one("3", "Friday", "loop", false), one("4", "Friday", "assistant", true)] });
        let mut b = Bring { groups: groups(&first), theirs: ids(&rest), machines: vec![Machine { host: "u@h".into(), ..Machine::default() }], ..Bring::default() };
        b.add(&json!({ "items": [one("u@h", "Friday", "machine", false)] }));
        b.add(&rest);
        let titles: Vec<_> = b.groups.iter().map(|g| (g.title.as_str(), g.count.as_str())).collect();
        assert_eq!(titles, [("Friday 的对话", "1 段"), ("Friday 的远程机器", "1 台"), ("Friday 的定时任务 · 搬过来先停着", "1 个"), ("Friday 的助手 · 勾上就换掉这里改过的设置", "1 份"), ("Codex 的 MCP 服务", "1 个")]);
        let split = |b: &Bring| (b.split().brain.join(" "), b.split().aide.join(" "), b.split().machines.len(), b.split().own);
        assert_eq!(split(&b), ("1 2".into(), "3".into(), 1, vec![]));
        b.turn(vec!["4".into(), "u@h".into()], true);
        b.turn(vec!["u@h".into()], false);
        assert_eq!(split(&b), ("1 2".into(), "3 4".into(), 0, vec![]));
        // 设置三处都有，列成一组
        b.add(&json!({ "items": [one("5", "Friday", "setting", false)] }));
        b.add(&json!({ "items": [one("6", "Friday", "setting", true)] }));
        b.own.push(("6".into(), Taste::ByTime));
        assert_eq!((b.groups[4].title.as_str(), b.groups[4].count.as_str()), ("Friday 的设置", "2 样"));
        assert_eq!(split(&b), ("1 5 2".into(), "3 4".into(), 0, vec![]));
        assert_eq!((b.groups[4].items[0].2.as_str(), b.groups[4].items[1].2.as_str()), ("", " · 这里也改过，勾上就换掉"));
        b.turn(vec!["6".into()], true);
        assert_eq!(b.split().own, [Taste::ByTime]);
        // 都去掉；再都勾上：会盖掉这里的（4 和 6）不跟着勾
        b.turn_all();
        assert!(b.ids().is_empty());
        b.turn(vec!["1".into()], true);
        b.turn_all();
        assert!(b.ids().is_empty());
        b.turn_all();
        assert_eq!(b.ids(), ["1", "u@h", "3", "5", "2"]);
        // 有没搬成的，重新列一份：勾着哪些照旧（要盖掉的也是），新冒出来的才照平常的
        b.turn_all();
        b.turn(vec!["2".into(), "4".into()], true);
        let mut next = Bring { groups: groups(&first), ..Bring::default() };
        next.after(b);
        next.add(&rest);
        next.add(&json!({ "items": [one("7", "Friday", "loop", false), one("8", "Friday", "key", true)] }));
        assert_eq!(next.ids(), ["7", "4", "2"]);
        let both = sum(json!({ "session": 2, "failed": ["甲"] }), &json!({ "loop": 1, "session": 1, "failed": ["乙"] }));
        assert_eq!(both, json!({ "session": 3, "loop": 1, "failed": ["甲", "乙"] }));
        assert_eq!(sum(json!({ "machine": 1 }), &json!({ "failed": ["丙"] })), json!({ "machine": 1, "failed": ["丙"] }));
    }
}
