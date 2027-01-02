//! 本机的终端里在跑什么、跑完了没有：每秒看一眼前台是谁，变了才叫醒窗口。
//! 规则同 edith-friday 的 mod pty（远程的由那边看，改了两处一起改）。
//! 退出之前也看这里：还有在跑的先问一声（ask.rs）。

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use alacritty_terminal::tty::Pty;

use crate::codes::{Codes, On};
use crate::typed::{self, Typed};
use crate::usage;

const LOOK: Duration = Duration::from_secs(1);

/// 这个程序里（哪个窗口都算）本机开着的
static ALL: Mutex<Vec<Weak<Peek>>> = Mutex::new(Vec::new());

pub struct Peek {
    /// 左边列着的、通知点的认它
    pub id: String,
    /// 开在哪个目录
    at: String,
    front: Front,
    /// 记着打了什么、每条命令退出码的：不认识的 shell 没有
    codes: Option<Codes>,
    job: Mutex<Job>,
    behind: Mutex<Behind>,
}

/// 最近那条跑得久的命令；放到后台的各是一条
pub struct Doing {
    /// 哪一组进程；0 是前台的那条
    pub group: u32,
    pub name: String,
    /// 从什么时候起在跑、什么时候跑完的
    pub since: i64,
    pub running: bool,
    /// 跑完了还没看
    pub due: bool,
    /// 退出码
    pub code: Option<i32>,
}

impl Peek {
    /// login：shell 是 /usr/bin/login 起的（macOS 上默认的那种），不是我们直接起的
    pub fn start(pty: &Pty, login: bool, codes: Option<Codes>, at: String, wake: Arc<dyn Fn() + Send + Sync>) -> Option<Arc<Peek>> {
        let peek = Arc::new(Peek { id: crate::proto::new_id(), at, front: Front::of(pty, login)?, codes, job: Default::default(), behind: Default::default() });
        let weak = Arc::downgrade(&peek);
        let mut all = ALL.lock().unwrap();
        all.retain(|p| p.strong_count() > 0);
        all.push(weak.clone());
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(LOOK);
                // 终端关了：不看了
                let Some(peek) = weak.upgrade() else { return };
                let at = usage::now();
                // 先看记到哪了：前台还有东西的话，它的还没记上
                let told = peek.told();
                let on = peek.on();
                let front = peek.front.look(on);
                let back = peek.back(on);
                let mut job = peek.job.lock().unwrap();
                let line = |since| peek.line(since);
                let (mut behind, idle) = (peek.behind.lock().unwrap(), job.idle);
                let changed = behind.look(back, at, job.front(), peek.started(idle));
                let turned = job.look((at, told), front, command_of, peek.front.shell(), line);
                if turned {
                    job.hear(told, |at| peek.codes.as_ref()?.after(at));
                    behind.take(&mut job, idle);
                }
                drop((job, behind));
                if peek.hear() || turned || changed {
                    wake();
                }
            }
        });
        Some(peek)
    }

    fn told(&self) -> u64 {
        self.codes.as_ref().map_or(0, Codes::len)
    }

    fn on(&self) -> On {
        self.codes.as_ref().and_then(Codes::on)
    }

    fn line(&self, since: i64) -> Option<Typed> {
        self.codes.as_ref()?.line(since)
    }

    /// 不在前台的，和前台现在是哪组；各记着成没成要问哪个进程
    fn back(&self, on: On) -> Option<(Vec<Back>, u32)> {
        let (mut all, front) = self.front.behind(on)?;
        for b in all.iter_mut().filter(|b| b.key.is_none()) {
            b.key = self.codes.as_ref().and_then(|c| c.last(b.group));
        }
        Some((all, front))
    }

    /// 放到后台的跑完了，成没成：shell 记下的就是，没记下的问它一声、等一会儿，没答的下一眼再问。停在提示符上才问：
    /// 正跑着 wait 的会被吵醒，提早回来；一直没停下来的先说跑完了，停下来再补。
    /// 变了回 true
    fn hear(&self) -> bool {
        let Some(codes) = &self.codes else { return false };
        let mut heard = false;
        for n in 0..10 {
            let mut behind = self.behind.lock().unwrap();
            heard |= behind.hear(|key| codes.apart(key));
            let left = behind.left();
            drop(behind);
            if left.is_empty() || n == 0 && self.front.look(self.on()).is_some() {
                break;
            }
            match n {
                0 => {
                    codes.ask(&left);
                    self.front.ask(false);
                    self.behind.lock().unwrap().tried(&left);
                }
                4 if codes.drowsy() => self.front.ask(true),
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        self.behind.lock().unwrap().publish() || heard
    }

    /// 放到后台的那条是哪行打的：上一眼以后打的。Start-Job 起得慢，那行一直在跑：停着（idle）以后打的都算
    fn started(&self, idle: i64) -> impl Fn(i64) -> Option<Typed> {
        move |since| self.line(if cfg!(windows) { idle } else { since })
    }

    /// 一打开还没跑过什么久的：没有
    pub fn now(&self) -> Option<Doing> {
        let job = self.job.lock().unwrap();
        (!job.name.is_empty()).then(|| Doing { group: 0, name: job.name.clone(), since: job.since, running: job.busy, due: job.due, code: job.code })
    }

    /// 放到后台的：在跑的，最近跑完的几条
    pub fn behind(&self) -> Vec<Doing> {
        let behind = self.behind.lock().unwrap();
        let one = |b: &Back, running: bool| Doing { group: b.group, name: b.name.clone(), since: b.since, running, due: b.due, code: b.code };
        behind.said.iter().filter(|b| !b.paused).map(|b| one(b, true)).chain(behind.done.iter().map(|b| one(b, b.over.is_some()))).collect()
    }

    pub fn seen(&self) {
        self.job.lock().unwrap().due = false;
        self.behind.lock().unwrap().done.iter_mut().for_each(|b| b.due = false);
    }

    /// 让放到后台的这一组停下；完了不用再提
    pub fn stop(&self, group: u32) {
        if self.back(self.on()).is_some_and(|(all, _)| all.iter().any(|b| b.group == group)) {
            self.behind.lock().unwrap().told.push(group);
            self.front.stop(group);
        }
    }

    /// 要关了，现看一眼在不在跑：刚开始的也算，放到后台的、Ctrl+Z 停着的也算
    pub fn check(&self) -> bool {
        let at = usage::now();
        let told = self.told();
        let on = self.on();
        let front = self.front.look(on);
        let line = |since| self.line(since);
        let mut job = self.job.lock().unwrap();
        let was = job.front();
        let started = self.started(job.idle);
        if let Some(front) = front {
            job.count(told, || Some(plain(command_of(front)?, self.front.shell())), line);
        }
        drop(job);
        let mut behind = self.behind.lock().unwrap();
        behind.count(self.back(on), at, was, started);
        front.is_some() || !behind.said.is_empty()
    }

    /// 关了就停的都有什么
    pub fn going(&self) -> Vec<String> {
        let now = self.now().filter(|d| d.running).map(|d| d.name);
        now.into_iter().chain(self.behind.lock().unwrap().said.iter().map(|b| said(&b.name, b.paused))).collect()
    }

    /// 往里打了一行：头一回之前就有的是配置文件自己起的（提示符的小帮手），不算人放到后台的
    pub fn typed(&self) {
        self.front.typed();
    }
}

/// 不在前台的这一条怎么写
pub fn said(name: &str, paused: bool) -> String {
    format!("{}：{name}", if paused { "停着" } else { "后台" })
}

/// 开着终端没有（在不在跑都算）
pub fn any() -> bool {
    !all().is_empty()
}

/// 现看一眼，有没有在跑的
pub fn check() -> bool {
    all().iter().filter(|p| p.check()).count() > 0
}

/// 在跑的各是什么、在哪个目录
pub fn running() -> Vec<String> {
    all().iter().flat_map(|p| p.going().into_iter().map(|name| format!("{name} · {}", p.at))).collect()
}

fn all() -> Vec<Arc<Peek>> {
    ALL.lock().unwrap().iter().filter_map(Weak::upgrade).collect()
}

/// 不在前台的一条：`命令 &` 放到后台的，按 Ctrl+Z 停着的
#[derive(Clone, Debug, Default)]
pub struct Back {
    /// 哪一组进程
    group: u32,
    name: String,
    /// 名字是人打的那一行：不跟着里面跑到哪条换
    whole: bool,
    paused: bool,
    /// 什么时候起的；完了的是什么时候完的
    since: i64,
    /// 跑完了还没看
    due: bool,
    /// 成没成要问 shell 哪个进程（PowerShell：什么时候起的，毫秒）；不知道的问不了
    key: Option<i64>,
    /// 还能问几回
    asks: u8,
    code: Option<i32>,
    /// 这时完了，正问它成没成：问到了、再看这么几眼还没问到，再说它完了
    over: Option<(i64, u8)>,
    /// 完了还能问系统退出码的
    #[cfg(windows)]
    held: Option<Arc<crate::kids::Open>>,
}

/// 问不到叫什么的
pub const VAGUE: &str = "一条命令";
/// 跑完的后台命令最多记几条
const DONE: usize = 4;
/// 成没成最多问几回
const ASKS: u8 = 3;

impl Back {
    /// 这时完了。成没成有处问的先问
    fn done(&self, at: i64) -> Back {
        #[cfg(windows)]
        let code = self.held.as_ref().and_then(|h| h.code());
        #[cfg(unix)]
        let code = None;
        let asks = self.key.is_some() && code.is_none();
        let b = Back { due: true, code, asks: if asks { ASKS } else { 0 }, ..self.clone() };
        if asks { Back { over: Some((at, ASKS)), ..b } } else { Back { since: at, ..b } }
    }
}

/// 名字不比：后台的循环一直在换
impl PartialEq for Back {
    fn eq(&self, other: &Back) -> bool {
        (self.group, self.paused) == (other.group, other.paused)
    }
}

#[derive(Default)]
struct Behind {
    last: Vec<Back>,
    said: Vec<Back>,
    /// 最近跑完的几条
    done: Vec<Back>,
    /// 让它停的那几组：完了不用再提
    told: Vec<u32>,
    /// 上一眼是什么时候
    at: i64,
}

impl Behind {
    /// 看到不在前台的有 now 这些、前台是 front 那组。连着两眼都在的才算：提示符、补全也常起一闪就没的。变了回 true。
    /// 没有了的就是跑完了；叫回前台的不是；停着时没有的是人结束的，不提。
    /// was：上一眼的前台是哪组、叫什么；line：这个时刻以后打的那一行
    fn look(&mut self, now: Option<(Vec<Back>, u32)>, at: i64, was: Option<(u32, String)>, line: impl Fn(i64) -> Option<Typed>) -> bool {
        let Some((mut now, front)) = now else { return false };
        let has = |all: &[Back], group: u32| all.iter().any(|b| b.group == group);
        let alone = now.iter().filter(|b| !has(&self.last, b.group)).count() == 1;
        let since = std::mem::replace(&mut self.at, at);
        for b in &mut now {
            // Linux 上什么时候起的是算出来的，每次会差一秒：头一回的为准。循环里正换下一条、问不到名字的：上一眼的为准
            if let Some(last) = self.last.iter().find(|l| l.group == b.group) {
                (b.since, b.whole, b.key) = (last.since, last.whole, last.key.or(b.key));
                if b.name == VAGUE || b.whole {
                    b.name.clone_from(&last.name);
                }
                continue;
            }
            // 刚多出来的：按 Ctrl+Z 停下的还叫原来的（还没看到它在前台、只看到 shell 自己在忙就停了的也是）；刚打的那行是「… &」，多出来的又只有它。PowerShell 放到后台的不靠 &
            let typed = || line(since).and_then(|l| l.behind().or(cfg!(windows).then_some(l))).filter(|l| alone && l.fits(&b.name)).map(|l| l.short());
            let stopped = was.as_ref().filter(|w| w.0 == b.group || b.paused && alone && w.0 == front).map(|w| w.1.clone());
            if let Some(name) = stopped.or_else(typed) {
                (b.name, b.whole) = (name, true);
            }
        }
        // 先起的在前。进程号用到头会从小的重新来，不能照它排
        now.sort_by_key(|b| b.since);
        let over = self.said.iter().filter(|b| !b.paused && b.group != front && !has(&now, b.group));
        // 该问谁，和前台的写在同一行的要等停下来才知道：照最后一眼的
        let ask = |b: &Back| self.last.iter().find(|l| l.group == b.group).and_then(|l| l.key);
        self.done.extend(over.filter(|b| !self.told.contains(&b.group)).map(|b| Back { key: ask(b), ..b.clone() }.done(at)));
        self.done.drain(..self.done.len().saturating_sub(DONE));
        let both: Vec<Back> = now.iter().filter(|b| has(&self.last, b.group)).cloned().collect();
        self.last = now;
        self.told.retain(|group| has(&self.last, *group));
        let named = |(b, s): (&Back, &Back)| s.name == VAGUE && b.name != VAGUE;
        let turned = both != self.said || both.iter().zip(&self.said).any(named);
        if turned {
            self.said = both;
        }
        turned
    }

    /// 前台那行完了，可它是把一条放到后台（Start-Job 自己就要一两秒）、或者按 Ctrl+Z 停下的：还在这儿，不说它跑完了。
    /// idle：那行是这以后打的
    fn take(&self, job: &mut Job, idle: i64) {
        // 什么时候起的可能差一秒
        if !job.busy && self.last.iter().any(|b| b.whole && b.name == job.name && b.since >= idle - 1) {
            (job.name, job.due, job.code) = (String::new(), false, None);
        }
    }

    /// 还不知道成没成的，要问哪几个
    fn left(&self) -> Vec<i64> {
        self.done.iter().filter(|b| b.asks > 0).filter_map(|b| b.key).collect()
    }

    /// shell 说了没有（told：说了可说不准的是 Some(None)）。多知道一个回 true
    fn hear(&mut self, told: impl Fn(i64) -> Option<Option<i32>>) -> bool {
        let mut heard = false;
        for b in &mut self.done {
            if let Some(code) = b.key.and_then(&told) {
                (b.code, b.key, b.asks) = (code, None, 0);
                heard |= code.is_some();
            }
        }
        heard
    }

    /// 这几个问过一回了
    fn tried(&mut self, all: &[i64]) {
        self.done.iter_mut().filter(|b| b.asks > 0 && b.key.is_some_and(|key| all.contains(&key))).for_each(|b| b.asks -= 1);
    }

    /// 又看了一眼：问到了的、等够了的，可以说跑完了
    fn publish(&mut self) -> bool {
        let mut some = false;
        for b in &mut self.done {
            if let Some((at, left)) = b.over {
                b.over = (b.key.is_some() && left > 1).then_some((at, left - 1));
                if b.over.is_none() {
                    (b.since, some) = (at, true);
                }
            }
        }
        some
    }

    /// 不等第二眼
    fn count(&mut self, now: Option<(Vec<Back>, u32)>, at: i64, was: Option<(u32, String)>, line: impl Fn(i64) -> Option<Typed>) {
        for _ in 0..2 {
            self.look(now.clone(), at, was.clone(), &line);
        }
    }
}

#[derive(Default)]
struct Job {
    busy: bool,
    /// 连着几眼和 busy 不一样、连着几眼是同一个进程
    turned: u8,
    front: (Option<u32>, u8),
    /// 上一眼记到哪了
    told: u64,
    /// 在跑的这条叫什么还没看清
    vague: bool,
    name: String,
    since: i64,
    due: bool,
    /// 起这条的时候记到哪了；它完了记的
    from: u64,
    code: Option<i32>,
    /// 最近一次看到停在提示符上：这以后打的那一行才是在跑的
    idle: i64,
}

impl Job {
    /// 前台现在是哪组、叫什么
    fn front(&self) -> Option<(u32, String)> {
        self.front.0.filter(|_| self.busy && !self.name.is_empty()).map(|front| (front, self.name.clone()))
    }

    /// at 这时、退出码记到 told 时看到前台是 front（name：它的命令；shell：shell 自己的命令行；line：这个时刻以后打的那一行）。变了回 true。
    /// 两眼都一样才算：一下就完的 ls 不提
    fn look(&mut self, (at, told): (i64, u64), front: Option<u32>, name: impl Fn(u32) -> Option<String>, shell: &str, line: impl Fn(i64) -> Option<Typed>) -> bool {
        let same = front == self.front.0 && told == self.told;
        (self.front, self.told) = ((front, if same { self.front.1.saturating_add(1) } else { 1 }), told);
        self.turned = if front.is_some() == self.busy { 0 } else { self.turned + 1 };
        let turned = self.turned >= 2;
        if turned {
            (self.busy, self.turned, self.since, self.due) = (front.is_some(), 0, at, front.is_none());
            if self.busy {
                (self.vague, self.name) = (true, String::new());
            }
        }
        // 头一眼看到有东西在跑时不算：那行是在这之前打的
        if !self.busy && front.is_none() {
            self.idle = at;
        }
        // 又记了一个，还有东西在跑、站住了：是接着打的下一条（粘进来的几行，中间没看到停下来）
        let next = self.busy && !turned && self.front.1 == 2 && told > self.from;
        if next {
            (self.since, self.vague) = (at, true);
        }
        let turned = turned || next;
        // 循环里一条接一条的不跟着换名字；接着跑的下一条站住了才换
        if !self.busy || !self.vague && self.front.1 != 2 {
            return turned;
        }
        let seen = front.and_then(name);
        // 照人打的那一行写：里面跑到哪条都是它，接着又打了一行才换
        if let Some(line) = line(self.idle).filter(|l| l.fits(seen.as_deref().unwrap_or(VAGUE))) {
            self.vague = false;
            let was = std::mem::replace(&mut self.name, line.short());
            return turned || was != self.name;
        }
        // 刚分出来、还没换成那条命令的，看着和 shell 一样；shell 自己在忙（循环、read）也是：别的都没有才这么叫，看清了再换
        let Some(name) = seen.filter(|name| name != shell || self.vague && self.front.1 >= 2) else {
            // 一直问不到：先这么叫，问到了再换
            let nameless = self.name.is_empty() && self.front.1 > 2;
            if nameless {
                self.name = VAGUE.into();
            }
            return turned || nameless;
        };
        self.vague = name == shell;
        let name = plain(name, shell);
        let renamed = name != self.name;
        self.name = name;
        turned || renamed
    }

    /// 变了：起了一条的，从这儿往后头一个是它的；完了的去拿来
    fn hear(&mut self, told: u64, code: impl Fn(u64) -> Option<i32>) {
        if self.busy {
            (self.from, self.code) = (told, None);
        } else {
            self.code = code(self.from);
        }
    }

    /// 不等第二眼，这会儿就算在跑；叫什么下一眼看清了再换
    fn count(&mut self, told: u64, name: impl Fn() -> Option<String>, line: impl Fn(i64) -> Option<Typed>) {
        if !self.busy {
            let name = name().unwrap_or_else(|| VAGUE.into());
            let name = line(self.idle).filter(|l| l.fits(&name)).map_or(name, |l| l.short());
            *self = Job { busy: true, vague: true, name, since: usage::now(), front: self.front, from: told, idle: self.idle, ..Default::default() };
        }
    }
}

/// 看到的是 shell 自己：只写它的名字，起它带的那些不写
fn plain(name: String, shell: &str) -> String {
    if name == shell { name.split(' ').next().unwrap_or_default().into() } else { name }
}

/// 命令行写成一行：程序只留名字，太长的截断。打的是 ./build.sh，系统报的是 sh ./build.sh：照打的写
fn one_line(args: &[String]) -> Option<String> {
    let (program, rest) = args.split_first()?;
    let program = program.trim_start_matches('-').rsplit(['/', '\\']).next().unwrap_or(program);
    let script = rest.first().is_some_and(|arg| !arg.starts_with('-')) && ["sh", "bash", "zsh", "dash", "fish"].contains(&program);
    let (program, rest) = if script { (rest[0].as_str(), &rest[1..]) } else { (program, rest) };
    let line = std::iter::once(program).chain(rest.iter().map(String::as_str)).collect::<Vec<_>>().join(" ");
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then(|| typed::short(&line))
}

#[cfg(unix)]
pub use unix::{Front, command_of};
#[cfg(windows)]
pub use windows::{Front, command_of};

#[cfg(unix)]
mod unix {
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

    use alacritty_terminal::tty::Pty;

    use super::{Back, On, one_line};

    pub struct Front {
        master: File,
        child: i32,
        login: bool,
        /// shell 是哪个进程。0：还没看到
        lead: AtomicI32,
        /// 头一回打一行时它已经有的子进程
        before: OnceLock<Vec<i32>>,
        /// 停在提示符上时自己管每个键（bash、zsh 这些；dash 不管）
        edits: AtomicBool,
        shell: OnceLock<String>,
    }

    impl Front {
        pub fn of(pty: &Pty, login: bool) -> Option<Front> {
            Some(Front { master: pty.file().try_clone().ok()?, child: pty.child().id() as i32, login, lead: Default::default(), before: Default::default(), edits: Default::default(), shell: Default::default() })
        }

        pub fn shell(&self) -> &str {
            self.shell.get().map_or("", String::as_str)
        }

        /// 在跑的是哪个进程；停在提示符上是 None
        pub fn look(&self, _on: On) -> Option<u32> {
            let fd = self.master.as_raw_fd();
            let front = unsafe { libc::tcgetpgrp(fd) };
            if front <= 0 {
                return None;
            }
            // 前台那组不是 shell 自己：它的头一个
            if front != self.child && !(self.login && parent(front) == self.child) {
                return Some(front as u32);
            }
            self.lead.store(front, Ordering::Relaxed);
            // 是 shell 自己：停在提示符上，还是循环里正换下一条
            let mut mode: libc::termios = unsafe { std::mem::zeroed() };
            if unsafe { libc::tcgetattr(fd, &mut mode) } != 0 {
                return None;
            }
            if mode.c_lflag & libc::ICANON == 0 {
                self.edits.store(true, Ordering::Relaxed);
                // 这一眼没问到的，下一眼再问
                if let Some(line) = self.shell.get().is_none().then(|| command_of(front as u32)).flatten() {
                    self.shell.get_or_init(|| line);
                }
                return None;
            }
            self.edits.load(Ordering::Relaxed).then_some(front as u32)
        }

        pub fn typed(&self) {
            self.before.get_or_init(|| {
                if self.lead.load(Ordering::Relaxed) == 0 {
                    self.look(None);
                }
                children(self.lead.load(Ordering::Relaxed))
            });
        }

        /// 不在前台、终端关了会跟着停的，和前台现在是哪一组：shell 自己的子进程，一组（管道连着的）算一条。shell 没了是 None
        pub fn behind(&self, _on: On) -> Option<(Vec<Back>, u32)> {
            let lead = self.lead.load(Ordering::Relaxed);
            let front = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
            let Some(before) = self.before.get().filter(|_| lead > 0) else { return Some((Vec::new(), front as u32)) };
            state(lead)?;
            let home = unsafe { libc::getsid(lead) };
            let mut seen = vec![unsafe { libc::getpgid(lead) }, front];
            let mut all = Vec::new();
            // 一组里领头的先看，名字写它的
            let mut kids = children(lead);
            kids.sort_by_key(|pid| unsafe { libc::getpgid(*pid) } != *pid);
            for pid in kids {
                // 不在这个终端里的（自己另开了终端的）不管
                let group = unsafe { libc::getpgid(pid) };
                if before.contains(&pid) || unsafe { libc::getsid(pid) } != home || group <= 1 || seen.contains(&group) {
                    continue;
                }
                // 不理挂断的（nohup）终端关了照跑
                let Some(s) = state(pid).filter(|s| !s.deaf) else { continue };
                seen.push(group);
                // 括号里的一串、后台的循环：看着和 shell 一样，说它正在跑的那条
                let name = |pid: i32| command_of(pid as u32).filter(|name| name != self.shell());
                let name = name(pid).or_else(|| children(pid).into_iter().find_map(name)).unwrap_or_else(|| super::VAGUE.into());
                all.push(Back { group: group as u32, name, paused: s.paused, since: s.since, ..Default::default() });
            }
            Some((all, front as u32))
        }

        /// 叫 shell 来看问的是什么。本来谁都不理的两个信号：没人接也没事，换成别的程序了也没事。wake：光叫不理的再推一下
        pub fn ask(&self, wake: bool) {
            let lead = self.lead.load(Ordering::Relaxed);
            if lead > 1 {
                unsafe { libc::kill(lead, if wake { libc::SIGWINCH } else { libc::SIGURG }) };
            }
        }

        /// 停着的先得接着跑才理会。0、1 是「自己这组」「所有进程」，不能发
        pub fn stop(&self, group: u32) {
            let Some(group) = i32::try_from(group).ok().filter(|group| *group > 1) else { return };
            for signal in [libc::SIGTERM, libc::SIGCONT] {
                unsafe { libc::kill(-group, signal) };
            }
        }
    }

    struct Now {
        paused: bool,
        /// 不理挂断
        deaf: bool,
        /// 什么时候起的
        since: i64,
    }

    /// 它起的，按号排（不一定是先后）
    #[cfg(target_os = "macos")]
    fn children(pid: i32) -> Vec<i32> {
        let mut all = vec![0i32; 1024];
        let got = if pid > 0 { unsafe { libc::proc_listchildpids(pid, all.as_mut_ptr().cast(), size_of_val(&all[..]) as i32) } } else { 0 };
        all.truncate(got.max(0) as usize);
        all.sort_unstable();
        all
    }

    /// 内核没带那份清单的（老的、裁过的）：一个个翻
    #[cfg(target_os = "linux")]
    fn children(pid: i32) -> Vec<i32> {
        if pid <= 0 {
            return Vec::new();
        }
        let mut all: Vec<i32> = match std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")) {
            Ok(list) => list.split_whitespace().filter_map(|p| p.parse().ok()).collect(),
            Err(_) => {
                let every = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok());
                every.filter(|p: &i32| field(*p, "PPid:").is_some_and(|of| of.parse() == Ok(pid))).collect()
            }
        };
        all.sort_unstable();
        all
    }

    #[cfg(target_os = "linux")]
    fn field(pid: i32, name: &str) -> Option<String> {
        let all = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        all.lines().find_map(|line| line.strip_prefix(name)).map(|rest| rest.trim().to_string())
    }

    /// 完了、等着收的不算
    #[cfg(target_os = "linux")]
    fn state(pid: i32) -> Option<Now> {
        let how = field(pid, "State:").filter(|s| !s.starts_with(['Z', 'X']))?;
        let deaf = u64::from_str_radix(&field(pid, "SigIgn:")?, 16).is_ok_and(|bits| bits & 1 << (libc::SIGHUP - 1) != 0);
        // 起的时候是开机以后第几格（第 22 项；名字里可能有空格，从括号后面数）
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let began: f64 = stat.rsplit(')').next()?.split_whitespace().nth(19)?.parse().ok()?;
        let up: f64 = std::fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse().ok()?;
        let age = up - began / unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
        Some(Now { paused: how.starts_with(['T', 't']), deaf, since: crate::usage::now() - age as i64 })
    }

    /// 内核里记的一个进程（kinfo_proc，libc 没写它的样子）；没有这个进程、完了等着收的是 None
    #[cfg(target_os = "macos")]
    fn record(pid: i32) -> Option<[u8; 648]> {
        let mut raw = [0u8; 648];
        let (mut size, mut which) = (raw.len(), [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid]);
        let got = unsafe { libc::sysctl(which.as_mut_ptr(), 4, raw.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
        (got == 0 && size == raw.len() && word(&raw, 40) == pid as u32 && raw[36] != libc::SZOMB as u8).then_some(raw)
    }

    #[cfg(target_os = "macos")]
    fn word(raw: &[u8], at: usize) -> u32 {
        u32::from_ne_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]])
    }

    /// 用到的几格：p_starttime 0、p_stat 36、p_pid 40、p_sigignore 232、cr_uid 420
    #[cfg(target_os = "macos")]
    fn state(pid: i32) -> Option<Now> {
        let raw = record(pid)?;
        let since = i64::from_ne_bytes(raw[..8].try_into().unwrap());
        Some(Now { paused: raw[36] == libc::SSTOP as u8, deaf: word(&raw, 232) & 1 << (libc::SIGHUP - 1) != 0, since })
    }

    #[cfg(target_os = "macos")]
    fn parent(pid: i32) -> i32 {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
        if got == size { info.pbi_ppid as i32 } else { 0 }
    }

    #[cfg(not(target_os = "macos"))]
    fn parent(_: i32) -> i32 {
        0
    }

    /// 这个进程的命令行
    #[cfg(target_os = "linux")]
    pub fn command_of(pid: u32) -> Option<String> {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        one_line(&raw.split(|byte| *byte == 0).filter(|arg| !arg.is_empty()).map(|arg| String::from_utf8_lossy(arg).into_owned()).collect::<Vec<_>>())
    }

    /// 别人的（sudo 起的）看不到参数：只有名字。自己的看不到，是正在换成那条命令：等下一眼
    #[cfg(target_os = "macos")]
    pub fn command_of(pid: u32) -> Option<String> {
        let mut size: libc::size_t = 1 << 20;
        let mut raw = vec![0u8; size];
        let mut which = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        let got = unsafe { libc::sysctl(which.as_mut_ptr(), 3, raw.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
        if got == 0 && size > 4 {
            // 几个参数、程序在哪、几个 0、一个个参数，后面是环境变量
            let count = i32::from_ne_bytes([raw[0], raw[1], raw[2], raw[3]]).max(0) as usize;
            let path = raw[4..size].iter().position(|byte| *byte == 0).map_or(size, |at| 4 + at);
            let start = raw[path..size].iter().position(|byte| *byte != 0).map_or(size, |at| path + at);
            let args: Vec<String> = raw[start..size].split(|byte| *byte == 0).take(count).map(|arg| String::from_utf8_lossy(arg).into_owned()).collect();
            if let Some(line) = one_line(&args) {
                return Some(line);
            }
        }
        if word(&record(pid as i32)?, 420) == unsafe { libc::geteuid() } {
            return None;
        }
        let mut name = [0u8; 64];
        let count = unsafe { libc::proc_name(pid as libc::c_int, name.as_mut_ptr().cast(), name.len() as u32) };
        one_line(&[String::from_utf8_lossy(&name[..count.max(0) as usize]).into_owned()])
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn command_of(_: u32) -> Option<String> {
        None
    }

    #[cfg(test)]
    pub fn alive(front: &Front, name: &str) -> bool {
        children(front.lead.load(Ordering::Relaxed)).into_iter().any(|pid| command_of(pid as u32).is_some_and(|n| n == name))
    }

    /// 测试里起的都收掉
    #[cfg(test)]
    pub fn end(front: &Front) {
        children(front.lead.load(Ordering::Relaxed)).into_iter().for_each(|pid| _ = unsafe { libc::kill(-libc::getpgid(pid), libc::SIGKILL) });
    }
}

#[cfg(windows)]
mod windows {
    use std::sync::OnceLock;

    use alacritty_terminal::tty::Pty;

    use super::{Back, On, one_line};
    use crate::kids;

    pub struct Front {
        child: u32,
        shell: OnceLock<String>,
        /// 头一回打一行时它已经有的子进程
        before: OnceLock<Vec<u32>>,
    }

    impl Front {
        pub fn of(pty: &Pty, _login: bool) -> Option<Front> {
            Some(Front { child: pty.child_watcher().pid()?.get(), shell: Default::default(), before: Default::default() })
        }

        pub fn shell(&self) -> &str {
            self.shell.get_or_init(|| command_of(self.child).unwrap_or_default())
        }

        /// 在跑的是哪个进程；停在提示符上是 None。shell 自己说不出来的，看它有没有子进程
        pub fn look(&self, on: On) -> Option<u32> {
            let kids = kids::all(self.child);
            match on {
                Some(on) => kids::sort(kids, on, self.child, &[]).0,
                None => kids.iter().find(|k| !k.apart).map(|k| k.pid),
            }
        }

        /// 放到后台的，和前台现在是哪个。shell 自己说不出来的分不出放没放到后台，都算在跑
        pub fn behind(&self, on: On) -> Option<(Vec<Back>, u32)> {
            let Some(before) = self.before.get() else { return on.map(|_| (Vec::new(), 0)) };
            let (front, all) = kids::sort(kids::all(self.child), on?, self.child, before);
            let one = |k: kids::Kid| {
                let began = k.began.duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_millis() as i64);
                // Start-Job 的完了是被收走的，成没成只有 shell 知道
                let (key, held) = if k.job { (Some(began), None) } else { (None, k.held) };
                Back { group: k.pid, name: k.name, since: began / 1000, key, held, ..Default::default() }
            };
            Some((all.into_iter().map(one).collect(), front.unwrap_or(0)))
        }

        pub fn stop(&self, group: u32) {
            kids::stop(self.child, group);
        }

        /// 不用叫：停在提示符上时它自己看着
        pub fn ask(&self, _wake: bool) {}

        pub fn typed(&self) {
            self.before.get_or_init(|| kids::all(self.child).iter().map(|k| k.pid).collect());
        }
    }

    /// 只写程序名
    pub fn command_of(pid: u32) -> Option<String> {
        one_line(&[kids::name(pid)?])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_what_is_running() {
        // 0 是 shell 自己（刚分出来的也像它）
        let name = |pid: u32| Some(if pid == 0 { "sh".to_string() } else { format!("第{pid}条") });
        let mut job = Job::default();
        let mut look = |front: Option<u32>| (job.look((100, 0), front, name, "sh", |_| None), job.busy, job.name.clone(), job.due);
        let was = |told: bool, busy: bool, name: &str, due: bool| (told, busy, name.to_string(), due);
        // 一下就完的不提
        assert_eq!([Some(1), None, None].map(&mut look), [(); 3].map(|_| was(false, false, "", false)));
        assert_eq!([Some(2), Some(2), Some(2)].map(&mut look), [was(false, false, "", false), was(true, true, "第2条", false), was(false, true, "第2条", false)]);
        // 接着跑下一条：站住了才换名字；shell 自己忙一阵不换
        assert_eq!([Some(3), Some(3)].map(&mut look), [was(false, true, "第2条", false), was(true, true, "第3条", false)]);
        assert_eq!([Some(4), None, Some(5), Some(0), Some(0)].map(&mut look), [(); 5].map(|_| was(false, true, "第3条", false)));
        assert_eq!([None, None, None].map(&mut look), [was(false, true, "第3条", false), was(true, false, "第3条", true), was(false, false, "第3条", true)]);
        // 循环：碰上刚分出来的，等看清了再说
        assert_eq!(
            [Some(6), Some(0), Some(7), Some(8)].map(&mut look),
            [was(false, false, "第3条", true), was(true, true, "", false), was(true, true, "第7条", false), was(false, true, "第7条", false)]
        );
        assert_eq!([None, None].map(&mut look), [was(false, true, "第7条", false), was(true, false, "第7条", true)]);
        // 一直是 shell 自己：先这么叫，看清了就换，换过的不再改回去
        assert_eq!([Some(0), Some(0), Some(0)].map(&mut look).map(|l| l.2), ["第7条", "sh", "sh"]);
        assert_eq!([Some(9), Some(0), Some(0)].map(&mut look).map(|l| (l.0, l.2)), [true, false, false].map(|told| (told, "第9条".to_string())));
        // 一直问不到名字的也有个叫法，问到了就换
        let mut job = Job::default();
        let known = |pid: u32| (pid != 9).then(|| "看清了".to_string());
        assert_eq!([9, 9, 9, 9, 8, 8].map(|pid| (job.look((100, 0), Some(pid), known, "sh", |_| None), job.name.clone())), [(false, ""), (true, ""), (true, VAGUE), (false, VAGUE), (true, "看清了"), (false, "看清了")].map(|(told, name)| (told, name.to_string())));
        // 要关了现看的：停着的马上算在跑，叫什么下一眼再看清；本来在跑的不动它
        let mut job = Job { due: true, name: "以前那条".into(), ..Default::default() };
        job.count(0, || Some("sh".into()), |_| None);
        assert_eq!((job.busy, job.due, job.name.as_str()), (true, false, "sh"));
        assert!(job.look((100, 0), Some(3), name, "sh", |_| None) && job.name == "第3条");
        job.count(0, || Some("别的".into()), |_| None);
        assert_eq!(job.name, "第3条");
        let args = |all: &[&str]| one_line(&all.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        assert_eq!(args(&["/usr/bin/python3", "train.py", "--说明", "两\n行"]).as_deref(), Some("python3 train.py --说明 两 行"));
        assert_eq!(args(&["/bin/sh", "./build.sh", "22"]).as_deref(), Some("./build.sh 22"));
        assert_eq!(args(&["/bin/sh", "-c", "a; b"]).as_deref(), Some("sh -c a; b"));
        assert_eq!((args(&["-zsh"]).as_deref(), args(&[]), args(&[""])), (Some("zsh"), None, None));
        assert_eq!(args(&["echo", &"长".repeat(300)]).unwrap().chars().count(), 121);
    }

    /// 粘进来的几行：中间没看到停下来，在跑的又一直是 shell 自己，靠多记的那个退出码认出是下一条
    #[test]
    fn tells_the_next_one_apart() {
        let mut job = Job::default();
        let codes = [0, 3, 0];
        let mut look = |at: i64, told: u64, front: Option<u32>, line: &str| {
            let turned = job.look((at, told), front, |_| Some("powershell".into()), "powershell", |_| Typed::of(line, true));
            if turned {
                job.hear(told, |at| codes.get(at as usize).copied());
            }
            (turned, job.name.clone(), job.since, job.code)
        };
        let was = |turned: bool, name: &str, since: i64, code: Option<i32>| (turned, name.to_string(), since, code);
        look(1, 1, None, "");
        look(2, 1, Some(7), "Start-Sleep 3");
        assert_eq!(look(3, 1, Some(7), "Start-Sleep 3"), was(true, "Start-Sleep 3", 3, None));
        // 一眼的不算；同名的也是另一件，从它起的时候算，完了拿它自己的
        assert_eq!(look(6, 2, Some(7), "Start-Sleep 3"), was(false, "Start-Sleep 3", 3, None));
        assert_eq!(look(7, 2, Some(7), "Start-Sleep 3"), was(true, "Start-Sleep 3", 7, None));
        assert_eq!(look(8, 2, Some(7), "Start-Sleep 3"), was(false, "Start-Sleep 3", 7, None));
        assert_eq!([look(9, 3, None, ""), look(10, 3, None, "")], [was(false, "Start-Sleep 3", 7, None), was(true, "Start-Sleep 3", 10, Some(0))]);
        // 完了以后一闪而过的一条：记着的还是前一条的
        look(11, 1, Some(7), "make");
        look(12, 1, Some(7), "make");
        look(13, 2, Some(7), "dir");
        look(14, 3, None, "");
        assert_eq!(look(15, 3, None, ""), was(true, "make", 15, Some(3)));
        // 下一条说不出打了什么（空格开头的）：不接着叫上一条的名字
        for (at, told, line) in [(16, 1, "make"), (17, 1, "make"), (18, 2, " x")] {
            look(at, told, Some(7), line);
        }
        assert_eq!(look(19, 2, Some(7), " x"), was(true, "powershell", 19, None));
    }

    /// 照人打的那一行写
    #[test]
    fn writes_what_was_typed() {
        let name = |pid: u32| Some(if pid == 0 { "sh".to_string() } else { format!("sleep {pid}") });
        let typed = |line: &str, sure: bool| Typed::of(line, sure);
        let mut job = Job::default();
        let mut look = |front: Option<u32>, line: Option<Typed>| (job.look((100, 0), front, name, "sh", |_| line.clone()), job.name.clone());
        let was = |told: bool, name: &str| (told, name.to_string());
        // 一眼的不算；一串里跑到哪条、shell 自己在忙，都不改名
        let all = typed("sleep 1 && sleep 2; read x", true);
        assert_eq!(look(Some(1), all.clone()), was(false, ""));
        assert_eq!(look(Some(1), all.clone()), was(true, "sleep 1 && sleep 2; read x"));
        assert_eq!([Some(2), Some(2), Some(2), Some(0), Some(0)].map(|front| look(front, all.clone())), [(); 5].map(|_| was(false, "sleep 1 && sleep 2; read x")));
        // 完了马上又打了一行，中间没看到停下来：站住了就换
        assert_eq!([Some(3), Some(3)].map(|front| look(front, typed("A=1 sleep 3", true))), [was(false, "sleep 1 && sleep 2; read x"), was(true, "A=1 sleep 3")]);
        // 没有那一行的（又开了一层、叫回来的）：写看到的
        assert_eq!([Some(4), Some(4)].map(|front| look(front, None)), [was(false, "A=1 sleep 3"), was(true, "sleep 4")]);
        look(None, None);
        look(None, None);
        // 拿不准的：在跑的得真在里面。先看到 shell 自己的，等看清
        for (pid, line, want) in [(5, "sleep 5; x", "sleep 5; x"), (6, "sleep 5; x", "sleep 6")] {
            assert_eq!([Some(0), Some(pid), Some(pid)].map(|front| look(front, typed(line, false)).1), [if pid == 5 { "sleep 4" } else { "sleep 5; x" }, want, want]);
            look(None, None);
            look(None, None);
        }
        // 只问停下来以后打的；要关了现看的也一样
        let mut job = Job::default();
        job.look((9, 0), None, name, "sh", |_| None);
        job.look((20, 0), Some(7), name, "sh", |_| None);
        assert!(job.front().is_none());
        job.count(0, || Some("sleep 7".into()), |since| typed("a; sleep 7", true).filter(|_| since == 9));
        assert_eq!((job.name.as_str(), job.idle), ("a; sleep 7", 9));

        // 还不知道叫什么的、上一条完了又只看到一眼的，不拿来叫停下来的那条
        let mut job = Job::default();
        for front in [Some(8), Some(8)] {
            job.look((100, 0), front, |_| None, "sh", |_| None);
        }
        assert!(job.busy && job.front().is_none());
        for front in [Some(8), Some(8), None, None, Some(9)] {
            job.look((100, 0), front, name, "sh", |_| None);
        }
        assert!(job.name == "sleep 8" && job.front().is_none());

        // 放到后台的
        let back = |group: u32| Back { group, name: format!("sleep {group}"), since: group as i64, ..Default::default() };
        let mut all = Behind::default();
        let mut look = |now: &[u32], was: Option<(u32, String)>, line: Option<Typed>| {
            all.count(Some((now.iter().map(|g| back(*g)).collect(), 90)), 100, was, |_| line.clone());
            all.said.iter().map(|b| b.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(look(&[1], None, typed("while :; do sleep 1; done &", true)), ["while :; do sleep 1; done"]);
        // 之后打的不是说它；停下来的那条还叫原来的
        let second = if cfg!(windows) { "make" } else { "sleep 2" };
        assert_eq!(look(&[1, 2], None, typed("make", true)), ["while :; do sleep 1; done", second]);
        assert_eq!(look(&[1, 2, 3], Some((3, "A=1 make".into())), typed("vim &", true)), ["while :; do sleep 1; done", second, "A=1 make"]);
        // 上一眼只看到 shell 自己在忙：停着的才是它
        for (paused, want) in [(true, "A=1 sleep 8"), (false, "sleep 8")] {
            let mut all = Behind::default();
            all.count(Some((vec![Back { paused, ..back(8) }], 90)), 100, Some((90, "A=1 sleep 8".into())), |_| None);
            assert_eq!(all.said[0].name, want);
        }
        // 前台那行起的它：不另说那行跑完了。还在跑的、以前起的、不是照打的写的不算
        for (busy, idle, whole, want) in [(false, 9, true, ""), (true, 9, true, "make"), (false, 10, true, "make"), (false, 9, false, "make")] {
            let mut job = Job { busy, name: "make".into(), due: true, code: Some(0), ..Default::default() };
            Behind { last: vec![Back { name: "make".into(), whole, ..back(8) }], ..Default::default() }.take(&mut job, idle);
            assert_eq!((job.name.as_str(), job.due, job.code), (want, !want.is_empty(), (!want.is_empty()).then_some(0)));
        }
        let mut job = Job { name: "ls".into(), ..Default::default() };
        Behind { last: vec![Back { whole: true, ..back(8) }], ..Default::default() }.take(&mut job, 0);
        assert_eq!(job.name, "ls");
        // 一下多出两条：分不出是哪条；拿不准的也得真在里面
        assert_eq!(look(&[1, 4, 5], None, typed("a & b &", true)), ["while :; do sleep 1; done", "sleep 4", "sleep 5"]);
        assert_eq!(look(&[1, 6], None, typed("sleep 7 &", false)), ["while :; do sleep 1; done", "sleep 6"]);
        assert_eq!(look(&[1, 7], None, typed("A=1 sleep 7 &", false)), ["while :; do sleep 1; done", "A=1 sleep 7"]);
        assert_eq!((look(&[], None, None).len(), all.done.last().map(|b| b.name.clone()).as_deref()), (0, Some("A=1 sleep 7")));
        // 上一眼以前打的不是它
        all.look(Some((vec![back(8)], 90)), 200, None, |since| typed("x &", since != 100));
        assert_eq!(all.last[0].name, "sleep 8");
    }

    #[test]
    fn hears_how_it_went() {
        let mut job = Job::default();
        // 记到了哪几个；看之前的长度、前台是谁
        let mut look = |codes: &[i32], front: Option<u32>| {
            if job.look((100, 0), front, |pid| Some(format!("第{pid}条")), "sh", |_| None) {
                job.hear(codes.len() as u64, |at| codes.get(at as usize).copied());
            }
            (job.name.clone(), job.busy, job.code)
        };
        let was = |n: u32, busy: bool, code: Option<i32>| (format!("第{n}条"), busy, code);
        look(&[0], Some(1));
        assert_eq!([look(&[0], Some(1)), look(&[0], None)], [was(1, true, None), was(1, true, None)]);
        // 完了以后又打了别的：头一个才是它的
        assert_eq!([look(&[0, 2, 0], None), look(&[0, 2, 0, 5], None)].map(|l| l.2), [Some(2); 2]);
        // 接着起的一条：上一条的不算它的；中间插了一条很快的，还是上一条的
        look(&[0, 2, 0, 5], Some(2));
        look(&[0, 2, 0, 5, 6], Some(3));
        assert_eq!([Some(3), Some(4), None, None].map(|front| look(&[0, 2, 0, 5, 6], front)), [was(3, true, None), was(3, true, None), was(3, true, None), was(3, false, None)]);
        look(&[1], Some(5));
        look(&[1], Some(5));
        // 站住了的下一条
        assert_eq!([Some(6), Some(6), None].map(|front| look(&[1, 7], front)), [was(5, true, None), was(6, true, None), was(6, true, None)]);
        assert_eq!(look(&[1, 7, 8], None), was(6, false, Some(8)));
        // 要关了现看的那条也从那会儿往后找
        let mut job = Job::default();
        job.count(2, || Some("刚起".into()), |_| None);
        for _ in 0..2 {
            if job.look((100, 0), None, |_| None, "sh", |_| None) {
                job.hear(9, |at| Some(at as i32));
            }
        }
        assert_eq!((job.busy, job.code), (false, Some(2)));
        assert_eq!((plain("bash --rcfile /x".into(), "bash --rcfile /x"), plain("bash a.sh".into(), "bash")), ("bash".into(), "bash a.sh".into()));
    }

    /// 放到后台的成没成：问到了才说跑完了，几眼都没问到的不再等；之后问到了再补上
    #[test]
    fn waits_for_how_it_went() {
        let over = |key: Option<i64>| {
            let mut all = Behind::default();
            // 头几眼还不知道该问谁；正重写着，这一眼没读到的照上一眼的
            for key in [None, None, key, None] {
                all.look(Some((vec![Back { group: 7, name: "make".into(), key, since: 10, ..Default::default() }], 90)), 100, None, |_| None);
            }
            all.look(Some((vec![], 90)), 200, None, |_| None);
            all
        };
        // 在不在跑、什么时候完的、成没成
        let now = |all: &Behind| (all.done[0].over.is_some(), all.done[0].since, all.done[0].code);
        // 不知道问谁的：马上说
        let mut all = over(None);
        assert_eq!((all.left(), all.publish(), now(&all)), (vec![], false, (false, 200, None)));
        // 说了的、说了可说不准的：不再问
        for (code, sure) in [(Some(5), true), (None, false)] {
            let mut all = over(Some(9));
            assert_eq!((all.left(), all.hear(|_| None), now(&all)), (vec![9], false, (true, 10, None)));
            assert_eq!((all.hear(|key| (key == 9).then_some(code)), all.left(), all.publish(), now(&all)), (sure, vec![], true, (false, 200, code)));
            assert!(!all.hear(|_| Some(Some(1))) && !all.publish());
        }
        // 一直不答：再看几眼就说；问够几回不再问，它自己想起来说了再补
        let mut all = over(Some(9));
        assert_eq!([(); 4].map(|_| all.publish()), [false, false, true, false]);
        for _ in 0..ASKS {
            assert_eq!(all.left(), [9]);
            all.tried(&[8]);
            all.tried(&[9]);
        }
        assert!(all.left().is_empty() && now(&all) == (false, 200, None));
        assert!(all.hear(|_| Some(Some(3))) && now(&all) == (false, 200, Some(3)));
    }

    #[test]
    fn what_is_behind_stays_two_looks() {
        let back = |group: u32, name: &str, paused: bool| Back { group, name: name.into(), paused, since: 10, ..Default::default() };
        // 前台是 90 那组
        let mut all = Behind::default();
        let mut at = 100;
        let mut look = |all: &mut Behind, now: &[Back]| {
            at += 1;
            all.look(Some((now.to_vec(), 90)), at, None, |_| None)
        };
        // 一闪就没的不算；换了名字的（后台的循环）不吵
        assert!(!look(&mut all, &[back(1, "一闪", false)]) && !look(&mut all, &[back(2, "服务", false)]) && all.said.is_empty());
        assert!(look(&mut all, &[back(2, "服务", false), back(3, "vim", true)]));
        assert_eq!(all.said, [back(2, "服务", false)]);
        assert!(look(&mut all, &[back(2, "换了名字", false), back(3, "vim", true)]) && all.said.len() == 2);
        assert!(!look(&mut all, &[Back { since: 11, ..back(2, "又换了", false) }, back(3, "vim", true)]));
        assert!(all.done.is_empty());
        // 先起的在前，不看号大号小
        let mut two = Behind::default();
        for _ in 0..2 {
            two.look(Some((vec![Back { since: 20, ..back(3, "后", false) }, back(98, "先", false)], 90)), 100, None, |_| None);
        }
        assert_eq!(two.said.iter().map(|b| b.group).collect::<Vec<_>>(), [98, 3]);
        // 问不到名字的那一眼不改名；之前没问到的，问到了就补上
        all.count(Some((vec![back(2, VAGUE, false), back(7, VAGUE, false)], 90)), 103, None, |_| None);
        assert_eq!(all.said.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["又换了", VAGUE]);
        assert!(look(&mut all, &[back(2, "服务", false), back(7, "有了", false)]) && all.said[1].name == "有了");
        look(&mut all, &[back(2, "服务", false), back(7, "有了", true), back(3, "vim", true)]);
        look(&mut all, &[back(2, "服务", false), back(3, "vim", true)]);
        assert!(all.said.len() == 2 && all.done.is_empty());
        // 停着的又跑起来、完了：马上知道；记着什么时候完的
        assert!(look(&mut all, &[Back { since: 9, ..back(2, "服务", false) }, back(3, "vim", false)]) && !all.said[1].paused && all.said[0].since == 10);
        assert!(look(&mut all, &[back(3, "vim", false)]) && all.said.len() == 1);
        assert_eq!(all.done.iter().map(|b| (b.group, b.name.as_str(), b.since, b.due)).collect::<Vec<_>>(), [(2, "服务", 110, true)]);
        // shell 没了、问不到：什么也不说
        assert!(!all.look(None, 200, None, |_| None) && all.said.len() == 1);
        // 叫回前台的、停着时结束的、让它停的：没了不算跑完
        for (group, paused, told) in [(90, false, false), (4, true, false), (5, false, true)] {
            all.count(Some((vec![back(group, "它", paused)], 0)), 200, None, |_| None);
            all.told.extend(told.then_some(group));
            all.done.clear();
            assert!(look(&mut all, &[]) && all.said.is_empty() && all.done.is_empty() && all.told.is_empty(), "{group}");
        }
        // 要关了现看的：一眼就算
        all.count(Some((vec![back(6, "刚起的", false)], 90)), 300, None, |_| None);
        assert_eq!((all.said.len(), look(&mut all, &[back(6, "刚起的", false)])), (1, false));
        // 只记最近几条
        for group in 10..20 {
            all.count(Some((vec![back(group, "一条", false)], 90)), 300, None, |_| None);
        }
        assert_eq!(all.done.iter().map(|b| b.group).collect::<Vec<_>>(), [15, 16, 17, 18]);
        assert_eq!((said("npm run dev", false), said("vim a", true)), ("后台：npm run dev".into(), "停着：vim a".into()));
    }

    /// 真的 shell：直接起的，macOS 上经 login 起的
    #[cfg(unix)]
    #[test]
    fn watches_a_real_shell() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Instant;

        use alacritty_terminal::event::WindowSize;
        use alacritty_terminal::tty::{self, Options, Shell};

        let mut ways = vec![(false, "/bin/bash", ["--norc", "-i"].map(str::to_string).to_vec(), "bash")];
        if let Ok(user) = std::env::var("USER").and_then(|user| if cfg!(target_os = "macos") { Ok(user) } else { Err(std::env::VarError::NotPresent) }) {
            ways.push((true, "/usr/bin/login", ["-qflp", &user, "/bin/zsh", "-fc", "exec -a -zsh /bin/zsh -f"].map(str::to_string).to_vec(), "zsh"));
        }
        std::thread::scope(|all| {
            for (login, program, args, shell) in ways {
                let watch = move |said: Arc<Mutex<String>>| {
                    let options = Options { shell: Some(Shell::new(program.into(), args.clone())), ..Default::default() };
                    let pty = crate::net::alone(|| tty::new(&options, WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 18 }, 0)).unwrap();
                    // 没人读它就写不动了
                    let (mut out, mut keys) = (pty.file().try_clone().unwrap(), pty.file().try_clone().unwrap());
                    unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&out), libc::F_SETFL, 0) };
                    let words = said.clone();
                    std::thread::spawn(move || {
                        let mut some = [0; 4096];
                        while let Some(n) = out.read(&mut some).ok().filter(|n| *n > 0) {
                            words.lock().unwrap().push_str(&String::from_utf8_lossy(&some[..n]));
                        }
                    });
                    let woke = Arc::new(AtomicU32::new(0));
                    let peek = Peek::start(&pty, login, None, shell.into(), Arc::new({ let woke = woke.clone(); move || _ = woke.fetch_add(1, Ordering::Relaxed) })).unwrap();
                    let until = |what: &str, done: &dyn Fn() -> bool| {
                        let t = Instant::now();
                        while !done() {
                            if t.elapsed().as_secs() >= 60 || said.lock().unwrap().contains(TORN) {
                                let ps = crate::net::output(std::process::Command::new("ps").args(["-axo", "pid,ppid,pgid,tpgid,stat,command"])).unwrap();
                                let lead = peek.front.behind(None).map_or(0, |b| b.1).to_string();
                                let ps = String::from_utf8_lossy(&ps.stdout).lines().filter(|l| l.split_whitespace().nth(3) == Some(&lead)).collect::<Vec<_>>().join("\n");
                                let said = said.lock().unwrap().clone();
                                panic!("{shell} 等不到：{what}（{:?}，{:?}）\n{said}\n{ps}", peek.now().map(|d| (d.name, d.running)), peek.going());
                            }
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    };
                    let on = |name: &str| peek.now().is_some_and(|d| d.running && d.name == name);
                    let over = || peek.now().is_some_and(|d| !d.running && d.due);
                    until("提示符", &|| peek.front.shell().starts_with(shell));
                    assert!(peek.now().is_none() && !peek.check() && peek.now().is_none());
                    // 要关了现看的一眼：不等第二眼就算
                    keys.write_all(b"sleep 4\r").unwrap();
                    let t = Instant::now();
                    while !peek.check() {
                        assert!(t.elapsed().as_secs() < 3);
                    }
                    assert!(peek.now().is_some_and(|d| d.running));
                    until("在跑", &|| on("sleep 4"));
                    let listed = || running().contains(&format!("sleep 4 · {shell}"));
                    assert!(listed() && check());
                    until("跑完", &over);
                    assert!(!listed());
                    assert!(!peek.check() && peek.now().is_some_and(|d| !d.running));
                    assert!((peek.now().unwrap().since - usage::now()).abs() < 20);
                    peek.seen();
                    assert!(peek.now().is_some_and(|d| !d.running && !d.due));
                    // shell 自己在忙（等着读一行）：也算在跑
                    keys.write_all(b"read x\r").unwrap();
                    until("read", &|| peek.now().is_some_and(|d| d.running && d.name.starts_with(shell)));
                    keys.write_all(b"\r").unwrap();
                    until("读完", &over);
                    // 循环里换下一条不算跑完
                    keys.write_all(b"while :; do sleep 0.3; done\r").unwrap();
                    until("循环", &|| on("sleep 0.3"));
                    let had = woke.load(Ordering::Relaxed);
                    for _ in 0..200 {
                        assert!(on("sleep 0.3"), "{:?}", peek.now().map(|d| (d.name, d.running)));
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    assert_eq!(woke.load(Ordering::Relaxed), had);
                    // 正赶上 shell 换下一条时，这一下会丢：没停就再按
                    let t = Instant::now();
                    while !over() {
                        assert!(t.elapsed().as_secs() < 60, "{shell} 停不下来");
                        keys.write_all(b"\x03").unwrap();
                        (0..150).take_while(|_| !over()).for_each(|_| std::thread::sleep(Duration::from_millis(20)));
                    }
                    // 打第一行之前就有的（配置文件里起的）不算：这时还没说打过字
                    let went = |name: &str| peek.going().iter().any(|g| g == name);
                    keys.write_all(b"sleep 401 &\r").unwrap();
                    until("放到后台", &|| peek.front.look(None).is_none() && unix::alive(&peek.front, "sleep 401"));
                    peek.typed();
                    assert!(!peek.check() && peek.going().is_empty(), "{:?}", peek.going());
                    // 人放到后台的：一组算一条；nohup 的终端关了照跑，不算
                    keys.write_all(b"nohup sleep 402 >/dev/null 2>&1 &\r").unwrap();
                    until("nohup", &|| unix::alive(&peek.front, "sleep 402"));
                    keys.write_all(b"sleep 403 | cat &\r").unwrap();
                    until("后台的管道", &|| went("后台：sleep 403"));
                    assert!(peek.check() && peek.going().len() == 1 && peek.now().is_some_and(|d| !d.running), "{:?}", peek.going());
                    keys.write_all(b"while :; do sleep 0.4; done &\r").unwrap();
                    until("后台的循环", &|| went("后台：sleep 0.4"));
                    // Ctrl+Z 停着的，又放到后台接着跑的，叫回前台的
                    keys.write_all(b"sleep 404\r").unwrap();
                    until("在跑", &|| on("sleep 404"));
                    keys.write_all(b"\x1a").unwrap();
                    until("停着", &|| went("停着：sleep 404") && !peek.now().is_some_and(|d| d.running));
                    assert!(peek.behind().iter().all(|d| d.name != "sleep 404"), "停着的不列");
                    keys.write_all(b"bg\r").unwrap();
                    until("接着跑", &|| went("后台：sleep 404"));
                    keys.write_all(b"fg '%?404'\r").unwrap();
                    until("回前台", &|| went("sleep 404") && !went("后台：sleep 404"));
                    keys.write_all(b"\x03").unwrap();
                    until("停了", &|| !went("sleep 404"));
                    assert!(running().contains(&format!("后台：sleep 403 · {shell}")));
                    // 单独停一条：完了不提；自己完的记着，看过就不算没看
                    let behind = |name: &str| peek.behind().into_iter().filter(|d| d.name == name).map(|d| (d.group, d.running, d.due)).collect::<Vec<_>>();
                    assert!((peek.behind()[0].since - usage::now()).abs() < 120, "{}", peek.behind()[0].since);
                    let (group, ..) = behind("sleep 403")[0];
                    peek.stop(group);
                    until("单独停了", &|| behind("sleep 403").is_empty());
                    until("那个循环还在", &|| went("后台：sleep 0.4"));
                    keys.write_all(b"sleep 3 &\r").unwrap();
                    until("短的", &|| behind("sleep 3").iter().any(|d| d.1));
                    until("自己完了", &|| behind("sleep 3").iter().any(|d| !d.1 && d.2));
                    peek.seen();
                    assert!(behind("sleep 3").iter().all(|d| !d.1 && !d.2) && !went("后台：sleep 3"));
                    // 停着的也停得掉
                    keys.write_all(b"sleep 405\r").unwrap();
                    until("又在跑", &|| on("sleep 405"));
                    keys.write_all(b"\x1a").unwrap();
                    until("又停着", &|| went("停着：sleep 405"));
                    let group = peek.behind.lock().unwrap().said.iter().find(|b| b.paused).unwrap().group;
                    peek.stop(group);
                    until("停着的停掉了", &|| !went("停着：sleep 405"));
                    unix::end(&peek.front);
                    until("都完了", &|| peek.going().is_empty());
                    assert!(!peek.check());
                    // 终端没了：不再看
                    let left = Arc::downgrade(&peek);
                    drop(peek);
                    let t = Instant::now();
                    while left.strong_count() > 0 {
                        assert!(t.elapsed().as_secs() < 10);
                        std::thread::sleep(Duration::from_millis(20));
                    }
                };
                all.spawn(move || untorn(watch));
            }
        });
    }

    /// macOS 上忙的时候 bash 偶尔分不出进程组，那条命令留在 shell 自己那组，Ctrl+Z、Ctrl+C 都管不到：整个重来
    #[cfg(unix)]
    const TORN: &str = "child setpgid";

    #[cfg(unix)]
    fn untorn(watch: impl Fn(Arc<Mutex<String>>)) {
        for last in [false, false, true] {
            let said = Arc::new(Mutex::new(String::new()));
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| watch(said.clone()))) {
                Ok(()) => return,
                Err(_) if !last && said.lock().unwrap().contains(TORN) => {}
                Err(why) => std::panic::resume_unwind(why),
            }
        }
    }

    /// 真的 shell：放到后台的跑完了说得出成没成，打了一半的字、它自己那句 Exit、你自己的 wait 都不受影响
    #[cfg(unix)]
    #[test]
    fn hears_how_the_ones_behind_went() {
        use std::io::{Read, Write};
        use std::time::Instant;

        use alacritty_terminal::event::{OnResize, WindowSize};
        use alacritty_terminal::tty::{self, Options, Shell};

        let watch = |program: &'static str, said: Arc<Mutex<String>>| {
            let home = std::env::temp_dir().join(format!("edith-behind-{}", crate::proto::new_id())).join(program.rsplit('/').next().unwrap());
            std::fs::create_dir_all(&home).unwrap();
            // 自己挂着 DEBUG 陷阱的（bash-preexec 这些）：不能惊动它
            std::fs::write(home.join(".bashrc"), "trap 'builtin echo \"$BASH_COMMAND\" >>~/debug' DEBUG\nset -o noclobber\n").unwrap();
            std::fs::write(home.join(".zshrc"), "setopt no_clobber ksh_arrays\n").unwrap();
            let kit = crate::codes::kit(program, false).unwrap();
            let mut env: std::collections::HashMap<String, String> = [("HOME", home.to_str().unwrap()), ("PS1", "$ "), ("LC_ALL", "C"), ("skip_global_compinit", "1"), ("TERM", "xterm-256color"), ("XDG_CONFIG_HOME", home.join(".config").to_str().unwrap())].map(|(k, v)| (k.into(), v.into())).into();
            env.extend(kit.env.clone());
            let options = Options { shell: Some(Shell::new(program.into(), kit.args.clone())), working_directory: Some(home.clone()), env, ..Default::default() };
            let size = |cols: u16| WindowSize { num_lines: 24, num_cols: cols, cell_width: 8, cell_height: 18 };
            let mut pty = crate::net::alone(|| tty::new(&options, size(120), 0)).unwrap();
            let (mut out, mut keys) = (pty.file().try_clone().unwrap(), pty.file().try_clone().unwrap());
            unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&out), libc::F_SETFL, 0) };
            let words = said.clone();
            std::thread::spawn(move || {
                let mut some = [0; 4096];
                while let Some(n) = out.read(&mut some).ok().filter(|n| *n > 0) {
                    let got = String::from_utf8_lossy(&some[..n]);
                    // fish 4 问是什么终端，不答它要等两秒
                    if got.contains("\x1b[c") || got.contains("\x1b[0c") {
                        out.write_all(b"\x1b[?6c").unwrap();
                    }
                    words.lock().unwrap().push_str(&got);
                }
            });
            let peek = Peek::start(&pty, false, Some(kit.codes), program.into(), Arc::new(|| {})).unwrap();
            let text = || said.lock().unwrap().clone();
            let until = |what: &str, done: &dyn Fn() -> bool| {
                let t = Instant::now();
                while !done() {
                    let all: Vec<_> = peek.behind().into_iter().map(|d| (d.name, d.group, d.running, d.code)).collect();
                    assert!(t.elapsed().as_secs() < 60 && !text().contains(TORN), "{program} 等不到：{what}（{all:?}）\n{}", text());
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            let fish = program.ends_with("fish");
            // fish 打过一行才开始记
            if fish {
                keys.write_all(b"true\r").unwrap();
            }
            until("提示符", &|| peek.told() > 0 && peek.front.look(None).is_none());
            peek.typed();
            let one = |running: bool| peek.behind().into_iter().find(|d| d.running == running && d.due != running);
            let debug = || std::fs::read_to_string(home.join("debug")).unwrap_or_default();
            // 管道看最后一个；它早就完了的也是
            for (line, code) in [("sleep 1 | sh -c 'sleep 3.5; exit 5' &", 5), ("sleep 3.5 | sh -c 'exit 6' &", 6), ("sh -c 'sleep 3.5; exit 0' &", 0)] {
                keys.write_all(format!("{line}\r").as_bytes()).unwrap();
                until("放到后台", &|| one(true).is_some());
                keys.write_all(b"echo h").unwrap();
                std::thread::sleep(Duration::from_millis(300));
                let was = debug().len();
                until("跑完", &|| one(false).is_some());
                // 一说跑完就带着，不先说一遍不知道的
                assert_eq!(one(false).unwrap().code, Some(code), "{program} {line}\n{}", text());
                // 忙的时候提示符自己的那几句这会儿才走到，那不算
                let since = debug()[was..].to_string();
                assert!(!["_edith_ask", "_edith_apart", "read ", "wait"].iter().any(|w| since.contains(w)), "{program}：惊动了 DEBUG {since}");
                let had = text().len();
                let sum = if fish { "(math 40+2)" } else { "$((40+2))" };
                keys.write_all(format!("alf-{sum}\r").as_bytes()).unwrap();
                until("接着打的", &|| text()[had..].contains("half-42"));
                peek.seen();
                if !fish && code > 0 {
                    until("它自己的那句", &|| text().to_lowercase().contains(&format!("exit {code}")));
                    keys.write_all(b"wait ${!} ; echo own-$?\r").unwrap();
                    until("自己的 wait", &|| text().contains(&format!("own-{code}\r")));
                }
            }
            // 前台正忙着时完的：先说跑完了，闲下来再补上
            keys.write_all(b"sh -c 'sleep 4; exit 7' &\r").unwrap();
            until("放到后台", &|| one(true).is_some());
            keys.write_all(b"sleep 11\r").unwrap();
            until("前台忙时跑完", &|| one(false).is_some());
            assert!(peek.front.look(None).is_some(), "{program}");
            until("补上", &|| one(false).is_some_and(|d| d.code == Some(7)));
            peek.seen();
            // 和前台的写在同一行
            keys.write_all(b"sh -c 'sleep 4; exit 4' & sleep 1\r").unwrap();
            until("放到后台", &|| one(true).is_some());
            until("跑完", &|| one(false).is_some());
            assert_eq!(one(false).unwrap().code, Some(4), "{program}\n{}", text());
            peek.seen();
            // 人自己停掉的不算出错
            keys.write_all(b"sleep 60 &\r").unwrap();
            until("放到后台", &|| one(true).is_some());
            let group = one(true).unwrap().group as i32;
            assert!(group > 1);
            unsafe { libc::kill(-group, libc::SIGTERM) };
            until("停掉了", &|| one(false).is_some());
            assert!(one(false).unwrap().code == Some(143) && !crate::codes::failed(143), "{program} {:?}", one(false).unwrap().code);
            // 拖窗口、里面哪个先完了，都打断不了 wait
            if !fish {
                let t = Instant::now();
                keys.write_all(b"sh -c 'sleep 3; exit 3' & sleep 6 &\r").unwrap();
                until("放到后台", &|| one(true).is_some());
                keys.write_all(b"wait; echo waited-$((40+2))\r").unwrap();
                until("在等", &|| peek.front.look(None).is_some());
                pty.on_resize(size(100));
                until("等完", &|| text().contains("waited-42"));
                assert!(t.elapsed().as_secs() >= 6, "{program}：wait 提早回来了");
            }
            keys.write_all(b"exit\rexit\r").unwrap();
            drop((peek, keys, pty));
            let _ = std::fs::remove_dir_all(home.parent().unwrap());
        };
        std::thread::scope(|all| {
            for program in ["/bin/zsh", "/bin/bash", "/usr/bin/fish"].into_iter().filter(|p| std::path::Path::new(p).exists()) {
                let watch = &watch;
                all.spawn(move || untorn(|said| watch(program, said)));
            }
        });
    }
}
