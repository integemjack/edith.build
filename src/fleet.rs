//! 别的机器上的会话，和这台的一起列在左边（同 Friday）：加过的每台后台连着，不用先换机器才看得到，点了就过去。
//! 一台两件事：那台的助手程序推来谁在跑、谁在等人（没装就不知道）；有哪些会话连上去问一次就走——刚连上时、有一段开始忙或忙完时。
//! 没连上的越隔越久再试，不追着连。窗口自己在的那台归它自己的连接管，都在那台时这里就不连。

use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::ask::{self, Loose};
use crate::board::{Board, News};
use crate::brain::{Attachment, Summary, introduce, summary};
use crate::chores::{self, Chore};
use crate::far::HELLO;
use crate::haul::{Haul, Words};
use crate::kept::Kept;
use crate::opener::Got;
use crate::places::{Place, Places};
use crate::proto::{Answer, Conn, Incoming};
use crate::windows::Post;
use crate::{Opts, UserEvent, install, machines};

/// 哪个目录、里面有哪几段
pub type Lists = Vec<(String, Vec<Summary>)>;

/// 有一段忙完了、又开始忙：最多这么久去问一次列表
const GAP: Duration = Duration::from_secs(3);
/// 远程的每问一次要登录一次，隔得久些：有的服务器半分钟里登录多了就挡，连人自己开的 ssh 也进不去
const FAR_GAP: Duration = Duration::from_secs(12);
/// 人回到窗口来：上次问过这么久了就再问一次
const STALE: Duration = Duration::from_secs(60);

/// 记到硬盘上的：每台最多几个目录、每个目录最多几段（最近的）
const LISTS: &str = "lists.json";
const DIRS: usize = 20;
const EACH: usize = 50;

pub const BARE: &str = "还没装 EDITH";

/// 看着那几台的线多久没动静就问一声，两次没回就是断了：平时没人在上面说话，早点知道。只有状态在上面走，不怕堵
const ASK: &str = "ServerAliveInterval=5";
/// 没网、没回应的没登录进去过，多试几次不会被挡：最多隔这么久，网通了早点连回来
const OFFLINE: Duration = Duration::from_secs(60);

/// 第几次没连上：隔多久再试
pub fn later(tries: u32) -> Duration {
    Duration::from_secs((5 << tries.min(7)).min(600))
}

/// 断了、没连上：什么时候再试。不是没网、没回应的，试过 most 次就算了
pub fn next_try(why: &str, tries: u32, most: u32) -> Option<Instant> {
    let passing = install::passing(why);
    let longest = if passing && !install::turned_away(why) { OFFLINE } else { Duration::MAX };
    (passing || tries < most).then(|| Instant::now() + later(tries).min(longest))
}

/// 一台上有什么：各个窗口照着画
#[derive(Clone, Default)]
pub struct There {
    /// 哪台（空的是本机）
    pub host: Option<String>,
    /// 里面的编号都带着是哪台的（`tagged`）
    pub dirs: Rc<Lists>,
    pub board: Rc<Board>,
    /// 人自己在那里开的终端（term.rs 的 own）
    pub shells: Rc<Vec<Value>>,
    /// 为什么没连上；连着的、还没试过的是空的
    pub trouble: String,
    /// 人不管就好不了的（不认密钥、那台没装 EDITH）：不再自己试
    pub stuck: bool,
    /// 人点了再连，还没连出结果
    pub trying: bool,
}

impl There {
    /// 没连着写什么；连着的是空的
    pub fn lost(&self) -> &str {
        match self.trouble.as_str() {
            "" => "",
            _ if self.trying => "正在连…",
            BARE => BARE,
            _ => "没连上",
        }
    }
}

/// 别的机器上的会话编号后面写上是哪台：带到别的机器去的那段两边编号一样
pub fn tagged(id: &str, host: Option<&str>) -> String {
    format!("{id}@{}", host.unwrap_or(""))
}

/// 那台自己认的编号
pub fn raw(id: &str) -> &str {
    id.split('@').next().unwrap_or(id)
}

fn name_all(dirs: Lists, name: impl Fn(&str) -> String) -> Lists {
    let one = |s: Summary| Summary { id: name(&s.id), parent: s.parent.as_deref().map(&name), ..s };
    dirs.into_iter().map(|(dir, all)| (dir, all.into_iter().map(one).collect())).collect()
}

#[derive(Default)]
struct Line {
    there: There,
    /// 有窗口要看它
    on: bool,
    /// 那台的助手程序；没装的是 bare：只列会话
    conn: Option<Conn>,
    bare: bool,
    /// 这回连上后说过那台在干什么了
    heard: bool,
    /// 正在问有哪些会话、上次什么时候问完的（没连上也算：不能人一回来就连一次）
    asking: bool,
    looked: Option<Instant>,
    /// 什么时候（再）去问；一连几次没连上了
    due: Option<Instant>,
    tries: u32,
}

type Told = (Option<String>, bool, Result<Lists, String>);

#[derive(Default)]
pub struct Fleet {
    lines: Vec<Line>,
    /// 点了「断开」的：这次运行里不再自己连
    away: HashSet<String>,
    /// 变过几次：窗口看它换没换
    pub rev: u64,
    told: Option<(Sender<Told>, Receiver<Told>)>,
    /// 人走开了，那台没传完的附件
    pub hauls: Vec<Haul>,
    /// 跟那几台的助手说了、还没交到的
    pub words: Vec<Words>,
    /// 走开以后取回来的、没取成的：交给眼前的窗口
    pub fetched: Vec<Result<Got, String>>,
    /// 在后面把话发出去了的那几台：在那台的窗口重取一次列表
    pub landed: Vec<Option<String>>,
    /// 有消息时叫醒界面用。留着一份：macOS 上复制它就会把事件循环叫醒，每圈都复制的话一直转
    post: Option<Post>,
}

/// 连上去问有哪些会话就走；first 是先办的一件事。dir 没了的话从家目录问
fn visit(o: &Opts, host: &Option<String>, dir: &str, first: Option<(&str, Value)>) -> Result<(Option<Answer>, Lists), String> {
    let mut what: Vec<(&str, Value)> = first.into_iter().collect();
    let own = what.len();
    what.extend([("sessions.list", json!({})), ("sessions.elsewhere", json!({}))]);
    let ask = |dir: &str| {
        let (program, args, envs) = crate::command_of(o, &Place { host: host.clone(), dir: dir.into() });
        Conn::spawn(&program, &args, &envs, String::new(), || {}).map_err(|e| e.to_string())?.all(introduce(false), &what).map_err(|e| e.1)
    };
    let home = if host.is_some() { "~".to_string() } else { std::env::home_dir().unwrap_or_default().to_string_lossy().into_owned() };
    let mut all = ask(dir).or_else(|why| if own == 0 && dir != home && why.contains(dir) { ask(&home) } else { Err(why) })?;
    let far = all.pop().unwrap_or(Ok(Value::Null)).unwrap_or_default();
    let near = all.pop().unwrap_or(Ok(Value::Null)).map_err(|e| e.1)?;
    let rows = |v: &Value| v.as_array().into_iter().flatten().filter(|s| s["owner"].as_str().unwrap_or("").is_empty()).map(summary).collect::<Vec<_>>();
    let mut lists: Lists = far.as_array().into_iter().flatten().map(|d| (d["dir"].as_str().unwrap_or("").to_string(), rows(&d["sessions"]))).collect();
    let near = rows(if near.is_array() { &near } else { &near["sessions"] });
    if let Some(dir) = near.first().map(|s| s.cwd.clone()).filter(|d| !d.is_empty()) {
        lists.insert(0, (dir, near));
    }
    Ok((all.pop(), lists))
}

/// 接那台的助手程序
fn aide_of(o: &Opts, place: &Place, label: &str, post: Post) -> std::io::Result<Conn> {
    let (program, mut args, envs) = crate::edith_command(o, place, &["tools", "run", "edith-friday", "--attach"]);
    if place.host.is_some() {
        args.splice(0..0, ["-o".into(), ASK.into()]); // ssh 只认头一个
    }
    Conn::spawn(&program, &args, &envs, label.into(), move || _ = post.send_event(UserEvent::Fleet))
}

/// 那台有变化：隔开一会儿再去问
fn soon(there: &There, looked: Option<Instant>) -> Instant {
    looked.map_or(Instant::now(), |t| t + if there.host.is_some() { FAR_GAP } else { GAP })
}

impl Line {
    fn look(&mut self, o: &Opts, post: &Post, tx: &Sender<Told>) {
        (self.due, self.asking) = (None, true);
        let (o, post, tx, host) = (o.clone(), post.clone(), tx.clone(), self.there.host.clone());
        std::thread::spawn(move || {
            let recent = Places::load(o.config.as_deref()).recent;
            let dir = recent.into_iter().find(|p| p.host == host).map_or_else(String::new, |p| p.dir);
            let dir = if !dir.is_empty() { dir } else if host.is_some() { "~".into() } else { std::env::home_dir().unwrap_or_default().to_string_lossy().into_owned() };
            let mut done = visit(&o, &host, &dir, None);
            // 以前记下的机器，没问过登录 shell 是哪种：说的它不认就先问清，再来一次
            if let (Some(h), Err(why)) = (&host, &done)
                && machines::shell(h).plain()
                && install::lacking(why)
                && install::there(&machines::find(h), &HELLO, None, None).is_ok()
                && !machines::shell(h).plain()
            {
                done = visit(&o, &host, &dir, None);
            }
            let _ = tx.send((host, true, done.map(|d| d.1)));
            let _ = post.send_event(UserEvent::Fleet);
        });
    }

    /// 接上那台的助手程序：只要状态板
    fn attach(&mut self, o: &Opts, post: Post) {
        self.heard = false;
        self.conn = aide_of(o, &Place { host: self.there.host.clone(), dir: String::new() }, "别的机器", post).ok();
        if let Some(c) = &mut self.conn {
            c.request("hello", crate::aide::greeting());
            c.request("assistant.subscribe", json!({ "count": 1 }));
        }
    }

    /// 助手程序说了什么；有要重画的回 true
    fn hear(&mut self) -> bool {
        let mut changed = false;
        while let Some(message) = self.conn.as_ref().and_then(|c| c.rx.try_recv().ok()) {
            let mut board = |v: &Value, first: bool| {
                let b = Rc::make_mut(&mut self.there.board);
                b.set(v);
                // 刚连上时的列表才问过
                if std::mem::take(&mut b.moved) && !first {
                    self.due = Some(soon(&self.there, self.looked));
                }
                changed = true;
            };
            match message {
                Incoming::Reply { result: Ok(v), .. } if v["board"].is_object() => {
                    board(&v["board"], true);
                    (self.tries, self.heard) = (0, true);
                }
                Incoming::Event { method, params } if method == "assistant.board" => board(&params["board"], false),
                Incoming::Reply { result: Ok(v), .. } if v["state"]["terminals"].is_object() => changed |= self.shells(crate::term::own(&v["state"]["terminals"])),
                Incoming::Event { method, params } if method == "terminals" => changed |= self.shells(crate::term::own(&params)),
                Incoming::Closed(why) => {
                    self.conn = None;
                    // 多半几秒就连回来：在跑的先照断之前的列着，不挪过去又挪回来。再连没连上（poll）、连上了什么都没说又断，才当不知道了
                    if !self.heard {
                        self.forget();
                    }
                    changed = true;
                    self.bare = why.contains("没装 edith-friday") || why.contains("[install <工具>");
                    if !self.bare {
                        self.fail(&why);
                    }
                    // 线断了马上说；程序自己退的（换新版），过几秒连回来就好
                    if let Some(host) = self.there.host.as_ref().filter(|_| install::passing(&why)) {
                        self.there.trouble = install::explain(host, &why).unwrap_or(why);
                    }
                }
                _ => {}
            }
        }
        changed
    }

    fn shells(&mut self, now: Vec<Value>) -> bool {
        let new = *self.there.shells != now;
        if new {
            self.there.shells = Rc::new(now);
        }
        new
    }

    /// 那台在干什么不知道了
    fn forget(&mut self) {
        self.shells(Vec::new());
        Rc::make_mut(&mut self.there.board).clear();
    }

    fn fail(&mut self, why: &str) {
        self.due = next_try(why, self.tries, u32::MAX);
        self.tries += 1;
    }
}

impl Fleet {
    pub fn new(post: Post) -> Fleet {
        Fleet { post: Some(post), ..Fleet::default() }
    }

    fn line(&mut self, host: Option<&str>) -> &mut Line {
        let at = self.lines.iter().position(|l| l.there.host.as_deref() == host).unwrap_or_else(|| {
            self.lines.push(Line { there: There { host: host.map(str::to_string), ..There::default() }, ..Line::default() });
            self.lines.len() - 1
        });
        &mut self.lines[at]
    }

    fn told(&mut self) -> &(Sender<Told>, Receiver<Told>) {
        self.told.get_or_insert_with(channel)
    }

    /// 每批事件之后：hosts 是各个完整的窗口在哪台。有窗口不在的那几台都连着，别的放手；到时候了的去问
    pub fn follow(&mut self, hosts: &[Option<&str>], o: &Opts) {
        let known = machines::all();
        let had = self.lines.len();
        self.lines.retain(|l| l.there.host.as_ref().is_none_or(|h| known.iter().any(|m| m.host == *h)));
        self.rev += (self.lines.len() != had) as u64;
        for host in std::iter::once(None).chain(known.iter().map(|m| Some(m.host.as_str()))) {
            let on = hosts.iter().any(|h| *h != host) && !host.is_some_and(|h| self.away.contains(h));
            if !on && !self.lines.iter().any(|l| l.on && l.there.host.as_deref() == host) {
                continue;
            }
            let line = self.line(host);
            if on != std::mem::replace(&mut line.on, on) {
                // 窗口刚从那台走开的，可能在那里装好了助手程序
                (line.conn, line.tries, line.there.trouble, line.there.stuck, line.bare) = (None, 0, String::new(), false, false);
                line.due = on.then(Instant::now);
                self.rev += 1;
            }
        }
        let now = Instant::now();
        if self.due().is_none_or(|at| at > now) {
            return;
        }
        let tx = self.told().0.clone();
        let Some(post) = &self.post else { return };
        for line in &mut self.lines {
            if line.on && !line.asking && line.due.is_some_and(|at| at <= now) {
                line.look(o, post, &tx);
            }
        }
    }

    /// 那几台说了什么
    pub fn poll(&mut self, o: &Opts) {
        while let Ok((host, look, done)) = self.told().1.try_recv() {
            let post = self.post.clone();
            let line = self.line(host.as_deref());
            line.asking &= !look;
            line.there.trying &= !look;
            match done {
                Ok(lists) => {
                    let lists = name_all(lists, |id| tagged(id, host.as_deref()));
                    (line.looked, line.there.stuck) = (Some(Instant::now()), false);
                    let same = *line.there.dirs == lists && line.there.trouble.is_empty();
                    line.there.trouble.clear();
                    line.there.dirs = Rc::new(lists);
                    if line.on
                        && line.conn.is_none()
                        && !line.bare
                        && let Some(post) = post
                    {
                        line.attach(o, post);
                    }
                    self.rev += !same as u64;
                }
                Err(why) if look => {
                    line.fail(&why);
                    line.looked = Some(Instant::now());
                    // 看着那台的线还通着，只是这回没登进去（登录多了被挡）：不算没连上
                    if line.conn.is_some() {
                        continue;
                    }
                    line.forget();
                    let host = host.unwrap_or_default();
                    let lacking = install::lacking(&why);
                    line.there.trouble = if lacking { BARE.into() } else { install::explain(&host, &why).unwrap_or(why) };
                    // 不认密钥、主机密钥对不上：再试也一样，试多了那台还会把人挡在外面。没装的（从 Friday 搬来的常这样）等人过去装
                    line.there.stuck = lacking || line.there.trouble.contains(install::DENIED) || line.there.trouble.contains("known_hosts");
                    if line.there.stuck {
                        line.due = None;
                    }
                    self.rev += 1;
                }
                Err(_) => {}
            }
        }
        for line in &mut self.lines {
            self.rev += line.hear() as u64;
        }
    }

    /// 最早什么时候该醒
    pub fn due(&self) -> Option<Instant> {
        self.lines.iter().filter(|l| l.on && !l.asking).filter_map(|l| l.due).chain(self.hauls.iter().filter_map(Haul::due)).chain(self.words.iter().filter_map(Words::due)).min()
    }

    /// 每批事件之后：后面做着的往下做，有要跟人说的回一句。own 是各个窗口自己在传的（又打开那段草稿了）；点了「断开」的、去掉了的那台不做了
    pub fn haul_on(&mut self, o: &Opts, kept: &mut Kept, own: impl Iterator<Item = Attachment>) -> Option<String> {
        if self.hauls.is_empty() && self.words.is_empty() {
            return None;
        }
        own.for_each(|f| self.hauls.iter_mut().for_each(|h| h.drop_file(&f.id)));
        let post = || self.post.clone().ok_or(std::io::ErrorKind::NotConnected);
        let connect = |place: &Place| {
            let post = post()?;
            let (program, args, envs) = crate::command_of(o, place);
            let conn = Conn::spawn(&program, &args, &envs, "后面的".into(), move || _ = post.send_event(UserEvent::Fleet))?;
            Ok(if place.host.is_some() { conn.watched() } else { conn })
        };
        let gone = |at: &Place| at.host.as_ref().is_some_and(|host| self.away.contains(host) || !machines::known(host));
        let mut told = None;
        let mut say = |at: &Place, said: Option<String>| told = said.map(|why| format!("{}：{why}", at.host.as_deref().map_or("本机".into(), machines::title))).or(told.take());
        for h in &mut self.hauls {
            let said = if gone(&h.place) { h.put_back(kept) } else { h.follow(connect, kept) };
            say(&h.place, said);
            self.fetched.extend(h.brain.fetched.take());
        }
        for w in &mut self.words {
            let said = if gone(&w.place) { w.put_back(kept) } else { w.follow(|at| aide_of(o, at, "后面的助手", post()?), kept) };
            say(&w.place, said);
        }
        self.words.retain(|w| !w.aide.idle());
        for host in self.hauls.extract_if(.., |h| h.idle()).filter(|h| h.talks).map(|h| h.place.host) {
            if let Some(l) = self.lines.iter_mut().find(|l| l.on && l.there.host == host) {
                l.due = Some(soon(&l.there, l.looked));
            }
            self.landed.push(host);
        }
        told
    }

    /// 退出就没了的（only：只看这台上的）
    pub fn at_stake(&self, only: Option<&str>) -> Loose {
        let mut all = Loose::default();
        let on = |at: &Place| only.is_none() || at.host.as_deref() == only;
        self.hauls.iter().filter(|h| on(&h.place)).for_each(|h| ask::add(&mut all, h.at_stake()));
        all[1].extend(self.words.iter().filter(|w| on(&w.place)).filter_map(|w| w.aide.unsent().ok()));
        all
    }

    /// 后面还在做的
    pub fn chores(&self, kept: &Kept) -> Vec<Chore> {
        let words = self.words.iter().filter_map(|w| Some(Chore::aide(w.place.host.clone(), &w.aide.unsent().ok()?, w.aide.connected())));
        self.hauls.iter().flat_map(|h| chores::all(&h.place, &h.brain, &h.eager, kept, h.brain.connected(), &[])).chain(words).collect()
    }

    /// 要退了：没发出去的都放回草稿
    pub fn drop_hauls(&mut self, kept: &mut Kept) {
        self.hauls.drain(..).for_each(|mut h| _ = h.put_back(kept));
        self.words.drain(..).for_each(|mut w| _ = w.put_back(kept));
    }

    /// 人回到窗口来了：没连上的再试；没有助手程序推来的，隔久了再问一次
    pub fn nudge(&mut self) {
        for l in self.lines.iter_mut().filter(|l| l.on && !l.asking && !l.there.stuck) {
            let old = l.looked.is_none_or(|t| t.elapsed() > STALE);
            if old && (l.bare || !l.there.trouble.is_empty()) {
                l.due = Some(Instant::now());
            }
        }
    }

    /// 在 host 那台的窗口看得到的
    pub fn seen(&self, host: Option<&str>) -> Vec<There> {
        self.lines.iter().filter(|l| l.on && l.there.host.as_deref() != host).map(|l| l.there.clone()).collect()
    }

    /// 又有动静的：哪台、哪段
    pub fn news(&mut self) -> Vec<(Option<String>, News)> {
        let mut out = Vec::new();
        for l in self.lines.iter_mut().filter(|l| !l.there.board.news.is_empty()) {
            let host = &l.there.host;
            out.extend(std::mem::take(&mut Rc::make_mut(&mut l.there.board).news).into_iter().map(|n| (host.clone(), n)));
        }
        out
    }

    /// 在哪个窗口里看过了那台的这一段
    pub fn saw(&mut self, host: Option<&str>, id: &str) {
        let id = id.to_lowercase();
        if let Some(l) = self.lines.iter_mut().find(|l| l.there.host.as_deref() == host && l.there.board.finished.contains(&id)) {
            Rc::make_mut(&mut l.there.board).saw(&id);
            self.rev += 1;
        }
    }

    /// 各台做完了还没看的；换新版重开前记着，开了再放回来
    pub fn finished(&self) -> Vec<(Option<String>, HashSet<String>)> {
        self.lines.iter().map(|l| (l.there.host.clone(), l.there.board.finished.clone())).collect()
    }

    pub fn left(&mut self, host: Option<String>, ids: HashSet<String>) {
        Rc::make_mut(&mut self.line(host.as_deref()).there.board).finished = ids;
        self.rev += 1;
    }

    /// 那台没连着写什么（There::lost）
    pub fn lost(&self, host: &str) -> &str {
        self.lines.iter().find(|l| l.on && l.there.host.as_deref().unwrap_or("") == host).map_or("", |l| l.there.lost())
    }

    /// 点了「没连上」：马上再连一次。再连也一样的回 false，要人过去办
    pub fn again(&mut self, host: Option<&str>) -> bool {
        let line = self.line(host);
        if line.there.stuck {
            return false;
        }
        line.there.trying = true;
        if !line.asking {
            line.due = Some(Instant::now());
        }
        self.rev += 1;
        true
    }

    /// 点了「断开」
    pub fn leave(&mut self, host: &str) {
        self.away.insert(host.into());
    }

    /// 远程各台上次有哪些会话：连上要一两秒，一打开先照它列着
    pub fn recall(&mut self, dir: &Path) {
        let all: Vec<(String, Lists)> = std::fs::read(dir.join(LISTS)).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
        for (host, lists) in all {
            self.know(Some(&host), lists);
        }
    }

    pub fn remember(&self, dir: &Path) {
        let some = |all: &Lists| -> Lists { all.iter().take(DIRS).map(|(dir, all)| (dir.clone(), all.iter().take(EACH).cloned().collect())).collect() };
        let far = self.lines.iter().filter(|l| !l.there.dirs.is_empty());
        let all: Vec<(&str, Lists)> = far.filter_map(|l| Some((l.there.host.as_deref()?, name_all(some(&l.there.dirs), |id| raw(id).to_string())))).collect();
        let had = std::fs::read(dir.join(LISTS)).ok();
        if had.as_ref().map_or(!all.is_empty(), |had| serde_json::to_vec_pretty(&all).is_ok_and(|now| now != *had)) {
            crate::places::write(&dir.join(LISTS), &all);
        }
    }

    /// 窗口离开了这台：它手上的列表先接着用
    pub fn keep(&mut self, host: Option<&str>, lists: Lists, board: Board, shells: Vec<Value>) {
        self.know(host, lists);
        let line = self.line(host);
        (line.there.board, line.there.shells) = (Rc::new(board), Rc::new(shells));
        self.rev += 1;
    }

    /// 那台有哪些会话
    pub fn know(&mut self, host: Option<&str>, lists: Lists) {
        self.line(host).there.dirs = Rc::new(name_all(lists, |id| tagged(id, host)));
    }

    /// 窗口过去这台：知道的先给它用
    pub fn take(&mut self, host: Option<&str>) -> (Lists, Board) {
        host.map(|h| self.away.remove(h));
        let there = &self.line(host).there;
        (name_all((*there.dirs).clone(), |id| raw(id).to_string()), (*there.board).clone())
    }

    /// 那台上人自己开的终端：窗口过去时先给它用
    pub fn shells(&self, host: Option<&str>) -> Vec<Value> {
        self.lines.iter().find(|l| l.there.host.as_deref() == host).map(|l| (*l.there.shells).clone()).unwrap_or_default()
    }

    /// 别的机器各有哪些
    pub fn all_shells(&self) -> impl Iterator<Item = (&str, &[Value])> {
        self.lines.iter().filter_map(|l| Some((l.there.host.as_deref()?, &l.there.shells[..])))
    }

    /// 跟那台的助手程序说一句（终端里的事），不等它回。没连着回 false
    pub fn pass(&mut self, host: Option<&str>, method: &str, params: Value) -> bool {
        let Some(conn) = self.lines.iter_mut().find(|l| l.there.host.as_deref() == host).and_then(|l| l.conn.as_mut()) else { return false };
        conn.request(method, params);
        true
    }

    /// 在那台上办一件事（改名、置顶、删）：顺路把列表也问回来
    pub fn tell(&mut self, place: Place, method: &'static str, params: Value, o: &Opts, post: &Post) {
        let (o, post, tx) = (o.clone(), post.clone(), self.told().0.clone());
        std::thread::spawn(move || {
            let (said, lists) = match visit(&o, &place.host, &place.dir, Some((method, params))) {
                Ok((said, lists)) => (said.unwrap_or(Ok(Value::Null)), Ok(lists)),
                Err(why) => (Err((0, why.clone())), Err(why)),
            };
            let _ = tx.send((place.host, false, lists));
            let _ = post.send_event(UserEvent::Managed(said));
            let _ = post.proxy.send_event((0, UserEvent::Fleet));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aide::Aide;
    use crate::brain::Brain;
    use crate::kept::Eager;

    fn list(id: &str, parent: Option<&str>) -> Lists {
        vec![("/w".into(), vec![summary(&json!({ "id": id, "title": "一段", "cwd": "/w", "parent": parent }))])]
    }

    fn on(host: &str) -> Line {
        Line { on: true, asking: true, there: There { host: Some(host.into()), ..There::default() }, ..Line::default() }
    }

    #[test]
    fn names_whose_it_is() {
        // 两台上同一个编号（会话带过去的）也分得开；子会话跟着换
        assert_eq!((tagged("a", Some("me@x")), tagged("a", None)), ("a@me@x".into(), "a@".into()));
        assert_eq!((raw("a@me@x"), raw("a@"), raw("a")), ("a", "a", "a"));
        let named = name_all(list("a", Some("b")), |id| tagged(id, Some("x")));
        assert_eq!((named[0].1[0].id.as_str(), named[0].1[0].parent.as_deref()), ("a@x", Some("b@x")));
        assert!(name_all(named, |id| raw(id).into()) == list("a", Some("b")));
    }

    #[test]
    fn hands_over_what_was_not_seen_yet() {
        let ids = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<HashSet<_>>();
        let mut old = Fleet { lines: vec![on("甲"), on("乙")], ..Fleet::default() };
        Rc::make_mut(&mut old.lines[1].there.board).finished = ids(&["b"]);
        let mut new = Fleet::default();
        old.finished().into_iter().for_each(|(host, ids)| new.left(host, ids));
        // 窗口过去那台时还标着；看过了就没了
        assert!(new.take(Some("乙")).1.finished == ids(&["b"]) && new.take(Some("甲")).1.finished.is_empty());
        new.saw(Some("乙"), "B");
        assert!(new.take(Some("乙")).1.finished.is_empty());
    }

    #[test]
    fn says_when_it_cannot_pass_a_word() {
        let mut f = Fleet { lines: vec![on("甲")], ..Fleet::default() };
        assert!(!f.pass(Some("甲"), "term.close", json!({})) && !f.pass(Some("没有"), "term.close", json!({})) && f.lines.len() == 1);
    }

    #[test]
    fn waits_longer_each_time() {
        assert_eq!([0, 1, 2, 6, 7, 99].map(|n| later(n).as_secs()), [5, 10, 20, 320, 600, 600]);
    }

    #[test]
    fn keeps_what_it_knows() {
        let mut f = Fleet { lines: vec![on("x"), on("y")], ..Fleet::default() };
        let o = Opts::default();
        let say = |f: &mut Fleet, host: &str, what: Result<Lists, String>| f.told().0.send((Some(host.into()), true, what)).unwrap();
        // 问到了：编号带上是哪台的，在那台的窗口看不到自己
        say(&mut f, "x", Ok(list("a", None)));
        f.poll(&o);
        assert_eq!((f.rev, f.seen(Some("y"))[0].dirs[0].1[0].id.as_str(), f.seen(Some("x")).len()), (1, "a@x", 1));
        // 一样的不算变
        say(&mut f, "x", Ok(list("a", None)));
        f.poll(&o);
        assert_eq!(f.rev, 1);
        // 连不上：列表留着，过一会儿再试
        say(&mut f, "x", Err("ssh: connect to host x port 22: Operation timed out".into()));
        f.poll(&o);
        assert!(f.due().is_some() && f.lost("x") == "没连上" && f.seen(None)[0].lost() == "没连上" && f.seen(None)[0].dirs.len() == 1);
        // 不认密钥：不再试，人回来了也不试
        say(&mut f, "y", Err("me@y: Permission denied (publickey).".into()));
        f.poll(&o);
        assert!(f.lines[1].there.stuck && f.lines[1].due.is_none());
        f.lines[0].looked = None; // 隔久了
        f.nudge();
        assert!(f.lines[1].due.is_none() && f.lines[0].due.is_some_and(|at| at <= Instant::now()));
        // 刚试过没连上：人来回切窗口不追着连
        say(&mut f, "x", Err("ssh: connect to host x port 22: Operation timed out".into()));
        f.poll(&o);
        let later = f.lines[0].due;
        f.nudge();
        assert!(f.lines[0].due == later);
        // 点了「没连上」：马上再连，连出结果以前写「正在连…」。不认密钥的再连也一样，要人过去
        let rev = f.rev;
        assert!(f.again(Some("x")) && !f.again(Some("y")));
        assert!(f.lines[0].due.is_some_and(|at| at <= Instant::now()) && f.lines[1].due.is_none());
        assert_eq!((f.lost("x"), f.lost("y"), f.rev), ("正在连…", "没连上", rev + 1));
        say(&mut f, "x", Err("ssh: connect to host x port 22: Operation timed out".into()));
        f.poll(&o);
        assert_eq!(f.lost("x"), "没连上");
        // 正在问的等它问完，不再问一遍
        let later = f.lines[0].due;
        f.lines[0].asking = true;
        assert!(f.again(Some("x")) && f.lines[0].due == later && f.lost("x") == "正在连…");
        f.lines[0].asking = false;
        // 那台没装 EDITH：等人过去装，不自己试
        say(&mut f, "x", Err("bash: line 1: /root/.edith/bin/edith: No such file or directory".into()));
        f.poll(&o);
        f.lines[0].looked = None;
        f.nudge();
        assert_eq!((f.lost("x"), f.lines[0].due), (BARE, None));
        // 断开的：窗口再过去才又连
        f.leave("x");
        assert!(f.away.contains("x"));
        let (lists, _) = f.take(Some("x"));
        assert!(lists == list("a", None) && f.away.is_empty());
    }

    /// 哪个窗口又拿回去自己传的附件，后面不传了；去掉了的、断开了的那台不做了，没发出去的放回草稿；退出会丢什么只看还在做的
    #[test]
    fn hauls_what_nobody_holds() {
        let at = |host: Option<&str>| Place { host: host.map(str::to_string), dir: "/w".into() };
        let half = || Attachment { path: None, ..Attachment::there("录像.mp4".into()) };
        let dir = std::env::temp_dir().join(format!("edith-hauls-{}", crate::proto::new_id()));
        let (mut f, mut kept, o) = (Fleet::default(), Kept::load(&dir), Opts::default());
        let files = [half(), half()];
        kept.hold("甲", &files);
        assert!(f.haul_on(&o, &mut kept, std::iter::empty()).is_none() && f.due().is_none());
        let pressed = Eager { of: "乙".into(), blank: None, text: "还没发的".into(), files: 0, later: false };
        kept.put("乙", "还没发的");
        f.hauls.push(Haul::new(at(None), Brain::new(), files.to_vec(), Vec::new()));
        f.hauls.push(Haul::new(at(Some("去掉了的那台")), Brain::new(), Vec::new(), vec![pressed]));
        assert!(f.due().is_some_and(|at| at <= Instant::now()), "没有线的这就去连");
        let stake = |f: &Fleet, only| f.at_stake(only)[1].iter().cloned().collect::<Vec<_>>();
        assert_eq!((stake(&f, None), stake(&f, Some("去掉了的那台")), stake(&f, Some("别的"))), (vec!["还没发的".to_string()], vec!["还没发的".to_string()], Vec::new()));
        assert_eq!(f.haul_on(&o, &mut kept, [files[0].clone()].into_iter()).as_deref(), Some("去掉了的那台：没发出去的放回草稿里了"));
        assert!(f.hauls.len() == 1 && f.hauls[0].place == at(None) && f.at_stake(None) == Loose::default() && kept.draft("乙") == "还没发的");
        assert_eq!(f.hauls[0].brain.tow, files[1..]);
        assert_eq!(std::mem::take(&mut f.landed), [Some("去掉了的那台".to_string())]);
        assert!(f.haul_on(&o, &mut kept, [files[1].clone()].into_iter()).is_none() && f.hauls.is_empty());
        assert!(f.landed.is_empty() && f.due().is_none(), "只是传附件的，列表不用重取");
        // 看着那台的，发出去了就去问一次有哪些会话
        f.line(Some("那台")).on = true;
        f.hauls.push(Haul::new(at(Some("那台")), Brain::new(), Vec::new(), Vec::new()));
        f.hauls[0].talks = true;
        assert!(f.haul_on(&o, &mut kept, std::iter::empty()).is_none() && f.due().is_some() && f.landed.len() == 1);
        // 跟助手说的、正取着的也算；取回来的交出去才算完
        let words = |host: Option<&str>, text: &str| {
            let mut a = Aide::default();
            a.say_line(text);
            Words::new(at(host), a.carry().unwrap())
        };
        (f.hauls, f.landed, f.lines) = Default::default();
        assert!(f.due().is_none());
        f.words = vec![words(Some("去掉了的那台"), "跟助手说的"), words(None, "本机的")];
        assert!(f.due().is_some_and(|at| at <= Instant::now()));
        assert_eq!((stake(&f, Some("去掉了的那台")), stake(&f, None).len()), (vec!["跟助手说的".to_string()], 2));
        f.hauls.push(Haul::new(at(Some("那台")), Brain::new(), files.to_vec(), Vec::new()));
        let said: Vec<String> = f.chores(&kept).iter().map(Chore::says).collect();
        assert_eq!(said, ["附件连上接着传，和草稿一起留着：录像.mp4 等 2 个 · 0%\n那台 · /w", "连上就跟助手说：跟助手说的\n去掉了的那台", "连上就跟助手说：本机的\n本机"]);
        f.hauls.clear();
        assert_eq!(f.haul_on(&o, &mut kept, std::iter::empty()).as_deref(), Some("去掉了的那台：没发出去的放回草稿里了"));
        assert!(f.words.len() == 1 && f.words[0].place == at(None) && kept.draft("@去掉了的那台") == "跟助手说的");
        let mut b = Brain::new();
        b.fetched = Some(Err("读不了".into()));
        f.hauls.push(Haul::new(at(None), b, Vec::new(), Vec::new()));
        assert!(f.haul_on(&o, &mut kept, std::iter::empty()).is_none() && f.hauls.is_empty() && f.fetched.len() == 1);
        f.drop_hauls(&mut kept);
        assert!(f.words.is_empty() && kept.draft("@") == "本机的");
        let _ = std::fs::remove_dir_all(&dir);
        // 没网、没回应的一直试，最多隔一分钟；别的试几次就算了
        let wait = |why: &str, tries| next_try(why, tries, 3).map(|at| (at - Instant::now()).as_secs_f64().round());
        assert_eq!((wait("connect to host x port 22: Operation timed out", 0), wait("connect to host x port 22: Operation timed out", 9)), (Some(5.0), Some(60.0)));
        assert_eq!((wait("Connection refused", 9), wait("", 2), wait("", 3)), (Some(600.0), Some(20.0), None));
    }

    #[test]
    fn remembers_for_next_time() {
        let dir = std::env::temp_dir().join(format!("edith-lists-{}", crate::proto::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        Fleet::default().remember(&dir);
        assert!(!dir.join(LISTS).exists(), "没有远程的不写");
        let mut f = Fleet::default();
        let mut busy = list("a", Some("b"));
        busy[0].1[0].working = true;
        busy[0].1.extend((0..90).map(|n| Summary { id: format!("n{n}"), ..Summary::default() }));
        f.keep(Some("x"), busy, Board::default(), vec![json!(1)]);
        f.keep(None, list("本机的", None), Board::default(), Vec::new());
        assert_eq!((f.shells(Some("x")), f.shells(None)), (vec![json!(1)], Vec::new()));
        f.remember(&dir);
        let mut g = Fleet::default();
        g.recall(&dir);
        let (lists, _) = g.take(Some("x"));
        assert!(lists[0].1[0] == list("a", Some("b"))[0].1[0], "编号照那台自己的，在忙不记");
        assert_eq!((g.lines.len(), lists[0].1.len()), (1, EACH));
        // 那台不要了：下次就没有了
        g.lines.clear();
        g.remember(&dir);
        let mut h = Fleet::default();
        h.recall(&dir);
        assert!(h.lines.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 那台的终端里在跑什么：一连上就知道，变了跟着变；会话的后台命令不算
    #[cfg(unix)]
    #[test]
    fn hears_what_runs_there() {
        let list = |ids: &[&str]| {
            let one = |id: &&str| json!({ "id": id, "conversationID": if id.starts_with('S') { "S" } else { "" } });
            json!({ "terminals": ids.iter().map(one).collect::<Vec<_>>() })
        };
        let hello = json!({ "jsonrpc": "2.0", "id": 1, "result": { "state": { "terminals": list(&["甲", "S1"]) } } });
        let then = json!({ "jsonrpc": "2.0", "method": "terminals", "params": list(&["S1", "甲", "乙"]) });
        let mut line = on("x");
        let mut conn = Conn::spawn("sh", &["-c".into(), format!("read a; echo '{hello}'; read a; echo '{then}'; read a")], &[], "那台".into(), || {}).unwrap();
        assert_eq!(conn.request("hello", json!({})), 1);
        line.conn = Some(conn);
        let until = |line: &mut Line, count: usize| {
            let t = Instant::now();
            while line.there.shells.len() != count {
                assert!(t.elapsed().as_secs() < 10, "{:?}", line.there.shells);
                std::thread::sleep(Duration::from_millis(5));
                assert_eq!(line.hear(), line.there.shells.len() == count);
            }
        };
        until(&mut line, 1);
        line.conn.as_mut().unwrap().request("x", json!({}));
        until(&mut line, 2);
        assert_eq!(line.there.shells[1]["id"], "乙");
        // 说过在干什么的断了先照旧列着；没说过就断的，不知道了
        line.heard = true;
        line.conn.as_mut().unwrap().request("x", json!({}));
        let t = Instant::now();
        while line.conn.is_some() {
            assert!(t.elapsed().as_secs() < 10);
            std::thread::sleep(Duration::from_millis(5));
            line.hear();
        }
        assert_eq!(line.there.shells.len(), 2);
        line.conn = Some(Conn::spawn("sh", &["-c".into(), "exit 1".into()], &[], "那台".into(), || {}).unwrap());
        line.heard = false;
        until(&mut line, 0);
    }

    /// 断一下就连回来的，在跑的一直列着；再连也没连上才不知道了。线还通着、只是没问成列表的不算断
    #[cfg(unix)]
    #[test]
    fn a_blink_moves_nothing() {
        let board = json!({ "machines": [{ "entries": [{ "conversationID": "a", "title": "一段", "status": "running" }] }] });
        let sub = json!({ "jsonrpc": "2.0", "id": 1, "result": { "board": board, "state": {} } });
        let script = format!("read a; echo '{sub}'; read a; echo 换了新版本 >&2");
        let mut f = Fleet { lines: vec![on("x")], ..Fleet::default() };
        let o = Opts::default();
        let until = |f: &mut Fleet, what: &str, is: &dyn Fn(&Line) -> bool| {
            let t = Instant::now();
            while !is(&f.lines[0]) {
                assert!(t.elapsed().as_secs() < 10, "{what}");
                std::thread::sleep(Duration::from_millis(5));
                f.poll(&o);
            }
        };
        let join = |f: &mut Fleet, script: &str| {
            let mut conn = Conn::spawn("sh", &["-c".into(), script.into()], &[], "那台".into(), || {}).unwrap();
            conn.request("assistant.subscribe", json!({}));
            (f.lines[0].conn, f.lines[0].heard) = (Some(conn), false);
        };
        let busy = |f: &Fleet| f.seen(None)[0].board.working().0;
        let fail = |f: &mut Fleet| {
            f.told().0.send((Some("x".into()), true, Err("Connection closed by 10.0.0.1 port 22".into()))).unwrap();
            f.poll(&Opts::default());
        };
        join(&mut f, &script);
        until(&mut f, "在跑", &|l| l.there.board.working().0 == 1);
        fail(&mut f);
        assert_eq!((busy(&f), f.lost("x"), f.due().is_some()), (1, "", true));
        for _ in 0..2 {
            f.lines[0].conn.as_mut().unwrap().request("x", json!({}));
            until(&mut f, "断开", &|l| l.conn.is_none());
            assert_eq!((busy(&f), f.lost("x")), (1, ""));
            join(&mut f, &script);
            until(&mut f, "又连上", &|l| l.heard);
        }
        assert!(f.news().is_empty(), "一直在跑，没有动静");
        // 再连没连上
        f.lines[0].conn = None;
        fail(&mut f);
        assert_eq!((busy(&f), f.lost("x")), (0, "没连上"));
        // 连上了什么都没说又断了
        join(&mut f, &script);
        until(&mut f, "在跑", &|l| l.there.board.working().0 == 1);
        join(&mut f, "exit 1");
        until(&mut f, "断开", &|l| l.conn.is_none());
        assert_eq!(busy(&f), 0);
    }

    /// 线断了马上写「没连上」，连回来就去掉；那头自己退的（换新版）先不说
    #[cfg(unix)]
    #[test]
    fn says_when_the_line_is_gone() {
        let gone = |why: &str, tries| {
            let conn = Conn::spawn("sh", &["-c".into(), format!("echo '{why}' >&2")], &[], "那台".into(), || {}).unwrap();
            let mut f = Fleet { lines: vec![Line { conn: Some(conn), tries, asking: false, ..on("x") }], ..Fleet::default() };
            let t = Instant::now();
            while f.lines[0].conn.is_some() {
                assert!(t.elapsed().as_secs() < 10);
                std::thread::sleep(Duration::from_millis(5));
                f.poll(&Opts::default());
            }
            f
        };
        let wait = |f: &Fleet| f.due().unwrap().duration_since(Instant::now()).as_secs_f32().round();
        let mut f = gone("Timeout, server x not responding.", 0);
        assert_eq!((f.lost("x"), wait(&f), f.rev), ("没连上", 5.0, 1));
        assert!(f.seen(None)[0].trouble.contains("没回应"), "{}", f.seen(None)[0].trouble);
        f.told().0.send((Some("x".into()), true, Ok(Lists::new()))).unwrap();
        f.lines[0].bare = true; // 不真的去连
        f.poll(&Opts::default());
        assert_eq!((f.lost("x"), f.rev), ("", 2));
        let f = gone("换了新版本", 0);
        assert_eq!((f.lost("x"), wait(&f)), ("", 5.0));
        // 没回应的试多少次都不过隔一分钟；被那台挡掉的越隔越久
        assert_eq!(wait(&gone("client_loop: send disconnect: Broken pipe", 9)), 60.0);
        let f = gone("Connection closed by 10.0.0.1 port 22", 9);
        assert_eq!((f.lost("x"), wait(&f)), ("没连上", 600.0));
    }

    /// 窗口在那台时装好了助手程序：走开以后重新问一遍，不当它还没装
    #[test]
    fn looks_again_after_a_visit() {
        let (mut f, o) = (Fleet::default(), Opts::default());
        f.follow(&[Some("x")], &o); // 窗口在别处：本机在旁边看着
        f.lines[0].bare = true;
        f.follow(&[None], &o);
        f.follow(&[Some("x")], &o);
        assert!(f.lines[0].on && !f.lines[0].bare && f.lines[0].due.is_some());
    }
}
