//! 本机的终端里在跑什么、跑完了没有：每秒看一眼前台是谁，变了才叫醒窗口。
//! 规则同 edith-friday 的 mod pty（远程的由那边看，改了两处一起改）。
//! 退出之前也看这里：还有在跑的先问一声（ask.rs）。

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use alacritty_terminal::tty::Pty;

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
    job: Mutex<Job>,
    behind: Mutex<Behind>,
}

/// 最近那条跑得久的命令
pub struct Doing {
    pub name: String,
    /// 从什么时候起在跑、什么时候跑完的
    pub since: i64,
    pub running: bool,
    /// 跑完了还没看
    pub due: bool,
}

impl Peek {
    /// login：shell 是 /usr/bin/login 起的（macOS 上默认的那种），不是我们直接起的
    pub fn start(pty: &Pty, login: bool, at: String, wake: Arc<dyn Fn() + Send + Sync>) -> Option<Arc<Peek>> {
        let peek = Arc::new(Peek { id: crate::proto::new_id(), at, front: Front::of(pty, login)?, job: Default::default(), behind: Default::default() });
        let weak = Arc::downgrade(&peek);
        let mut all = ALL.lock().unwrap();
        all.retain(|p| p.strong_count() > 0);
        all.push(weak.clone());
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(LOOK);
                // 终端关了：不看了
                let Some(peek) = weak.upgrade() else { return };
                let front = peek.front.look();
                let behind = peek.behind.lock().unwrap().look(peek.front.behind());
                if peek.job.lock().unwrap().look(front, command_of, peek.front.shell()) || behind {
                    wake();
                }
            }
        });
        Some(peek)
    }

    /// 一打开还没跑过什么久的：没有
    pub fn now(&self) -> Option<Doing> {
        let job = self.job.lock().unwrap();
        (!job.name.is_empty()).then(|| Doing { name: job.name.clone(), since: job.since, running: job.busy, due: job.due })
    }

    pub fn seen(&self) {
        self.job.lock().unwrap().due = false;
    }

    /// 要关了，现看一眼在不在跑：刚开始的也算，放到后台的、Ctrl+Z 停着的也算
    pub fn check(&self) -> bool {
        let front = self.front.look();
        if let Some(front) = front {
            self.job.lock().unwrap().count(|| command_of(front));
        }
        let mut behind = self.behind.lock().unwrap();
        behind.count(self.front.behind());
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
#[derive(Clone, Debug)]
pub struct Back {
    pid: u32,
    name: String,
    paused: bool,
}

/// 名字不比：后台的循环一直在换
impl PartialEq for Back {
    fn eq(&self, other: &Back) -> bool {
        (self.pid, self.paused) == (other.pid, other.paused)
    }
}

#[derive(Default)]
struct Behind {
    last: Vec<Back>,
    said: Vec<Back>,
}

impl Behind {
    /// 连着两眼都在的才算：提示符、补全也常起一闪就没的。变了回 true
    fn look(&mut self, now: Vec<Back>) -> bool {
        let both: Vec<Back> = now.iter().filter(|b| self.last.iter().any(|l| l.pid == b.pid)).cloned().collect();
        self.last = now;
        let turned = both != self.said;
        if turned {
            self.said = both;
        }
        turned
    }

    fn count(&mut self, now: Vec<Back>) {
        (self.last, self.said) = (now.clone(), now);
    }
}

#[derive(Default)]
struct Job {
    busy: bool,
    /// 连着几眼和 busy 不一样、连着几眼是同一个进程
    turned: u8,
    front: (Option<u32>, u8),
    /// 在跑的这条叫什么还没看清
    vague: bool,
    name: String,
    since: i64,
    due: bool,
}

impl Job {
    /// 看到前台是 front（name：它的命令；shell：shell 自己的命令行）。变了回 true。两眼都一样才算：一下就完的 ls 不提
    fn look(&mut self, front: Option<u32>, name: impl Fn(u32) -> Option<String>, shell: &str) -> bool {
        self.front = (front, if front == self.front.0 { self.front.1.saturating_add(1) } else { 1 });
        self.turned = if front.is_some() == self.busy { 0 } else { self.turned + 1 };
        let turned = self.turned >= 2;
        if turned {
            (self.busy, self.turned, self.since, self.due) = (front.is_some(), 0, usage::now(), front.is_none());
            if self.busy {
                (self.vague, self.name) = (true, String::new());
            }
        }
        // 循环里一条接一条的不跟着换名字；接着跑的下一条站住了才换
        if !self.busy || !self.vague && self.front.1 != 2 {
            return turned;
        }
        // 刚分出来、还没换成那条命令的，看着和 shell 一样；shell 自己在忙（循环、read）也是：别的都没有才这么叫，看清了再换
        let Some(name) = front.and_then(name).filter(|name| name != shell || self.vague && self.front.1 >= 2) else { return turned };
        self.vague = name == shell;
        let renamed = name != self.name;
        self.name = name;
        turned || renamed
    }

    /// 不等第二眼，这会儿就算在跑；叫什么下一眼看清了再换
    fn count(&mut self, name: impl Fn() -> Option<String>) {
        if !self.busy {
            *self = Job { busy: true, vague: true, name: name().unwrap_or_else(|| "一条命令".into()), since: usage::now(), front: self.front, ..Default::default() };
        }
    }
}

/// 命令行写成一行：程序只留名字，太长的截断。打的是 ./build.sh，系统报的是 sh ./build.sh：照打的写
fn one_line(args: &[String]) -> Option<String> {
    let (program, rest) = args.split_first()?;
    let program = program.trim_start_matches('-').rsplit(['/', '\\']).next().unwrap_or(program);
    let script = rest.first().is_some_and(|arg| !arg.starts_with('-')) && ["sh", "bash", "zsh", "dash", "fish"].contains(&program);
    let (program, rest) = if script { (rest[0].as_str(), &rest[1..]) } else { (program, rest) };
    let line = std::iter::once(program).chain(rest.iter().map(String::as_str)).collect::<Vec<_>>().join(" ");
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = line.chars().take(120).collect();
    (!short.is_empty()).then_some(if short.len() < line.len() { format!("{short}…") } else { short })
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

    use super::{Back, one_line};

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
        pub fn look(&self) -> Option<u32> {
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
                self.shell.get_or_init(|| command_of(front as u32).unwrap_or_default());
                return None;
            }
            self.edits.load(Ordering::Relaxed).then_some(front as u32)
        }

        pub fn typed(&self) {
            self.before.get_or_init(|| {
                if self.lead.load(Ordering::Relaxed) == 0 {
                    self.look();
                }
                children(self.lead.load(Ordering::Relaxed))
            });
        }

        /// 不在前台、终端关了会跟着停的：shell 自己的子进程，一组（管道连着的）算一条
        pub fn behind(&self) -> Vec<Back> {
            let lead = self.lead.load(Ordering::Relaxed);
            let Some(before) = self.before.get().filter(|_| lead > 0) else { return Vec::new() };
            let group = |pid: i32| unsafe { libc::getpgid(pid) };
            let home = unsafe { libc::getsid(lead) };
            let mut seen = vec![group(lead), unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) }];
            let mut all = Vec::new();
            for pid in children(lead) {
                // 不在这个终端里的（自己另开了终端的）不管
                if before.contains(&pid) || unsafe { libc::getsid(pid) } != home || seen.contains(&group(pid)) {
                    continue;
                }
                // 不理挂断的（nohup）终端关了照跑
                let Some(paused) = state(pid).filter(|s| !s.deaf).map(|s| s.paused) else { continue };
                seen.push(group(pid));
                // 括号里的一串、后台的循环：看着和 shell 一样，说它正在跑的那条
                let name = |pid: i32| command_of(pid as u32).filter(|name| name != self.shell());
                let name = name(pid).or_else(|| children(pid).into_iter().find_map(name)).unwrap_or_else(|| "一条命令".into());
                all.push(Back { pid: pid as u32, name, paused });
            }
            all
        }
    }

    struct Now {
        paused: bool,
        /// 不理挂断
        deaf: bool,
    }

    /// 它起的，先起的在前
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
        Some(Now { paused: how.starts_with(['T', 't']), deaf })
    }

    /// kinfo_proc 里的三格（libc 没写它的样子）：p_stat、p_pid、p_sigignore
    #[cfg(target_os = "macos")]
    fn state(pid: i32) -> Option<Now> {
        let mut raw = [0u8; 648];
        let (mut size, mut which) = (raw.len(), [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid]);
        let got = unsafe { libc::sysctl(which.as_mut_ptr(), 4, raw.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
        let word = |at: usize| u32::from_ne_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
        let known = got == 0 && size == raw.len() && word(40) == pid as u32 && raw[36] != libc::SZOMB as u8;
        known.then(|| Now { paused: raw[36] == libc::SSTOP as u8, deaf: word(232) & 1 << (libc::SIGHUP - 1) != 0 })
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

    /// 别人的（sudo 起的）看不到参数：只有名字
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
    use alacritty_terminal::tty::Pty;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};

    use super::{Back, one_line};

    pub struct Front {
        child: u32,
    }

    impl Front {
        pub fn of(pty: &Pty, _login: bool) -> Option<Front> {
            Some(Front { child: pty.child_watcher().pid()?.get() })
        }

        pub fn shell(&self) -> &str {
            ""
        }

        /// shell 起过、还在的
        pub fn look(&self) -> Option<u32> {
            process(|entry| entry.th32ParentProcessID == self.child).map(|found| found.0)
        }

        /// 上面那样看，放到后台的本来就算在跑
        pub fn behind(&self) -> Vec<Back> {
            Vec::new()
        }

        pub fn typed(&self) {}
    }

    /// 问不到参数，只有程序名
    pub fn command_of(pid: u32) -> Option<String> {
        let name = process(|entry| entry.th32ProcessID == pid)?.1.to_lowercase();
        one_line(&[name.strip_suffix(".exe").unwrap_or(&name).to_string()])
    }

    /// 头一个对得上的进程：编号、程序名
    fn process(fits: impl Fn(&PROCESSENTRY32W) -> bool) -> Option<(u32, String)> {
        unsafe {
            let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(all, &mut entry).is_ok();
            let mut found = None;
            while more && found.is_none() {
                let name = entry.szExeFile;
                let end = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
                found = fits(&entry).then(|| (entry.th32ProcessID, String::from_utf16_lossy(&name[..end])));
                more = Process32NextW(all, &mut entry).is_ok();
            }
            let _ = CloseHandle(all);
            found
        }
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
        let mut look = |front: Option<u32>| (job.look(front, name, "sh"), job.busy, job.name.clone(), job.due);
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
        // 要关了现看的：停着的马上算在跑，叫什么下一眼再看清；本来在跑的不动它
        let mut job = Job { due: true, name: "以前那条".into(), ..Default::default() };
        job.count(|| Some("sh".into()));
        assert_eq!((job.busy, job.due, job.name.as_str()), (true, false, "sh"));
        assert!(job.look(Some(3), name, "sh") && job.name == "第3条");
        job.count(|| Some("别的".into()));
        assert_eq!(job.name, "第3条");
        let args = |all: &[&str]| one_line(&all.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        assert_eq!(args(&["/usr/bin/python3", "train.py", "--说明", "两\n行"]).as_deref(), Some("python3 train.py --说明 两 行"));
        assert_eq!(args(&["/bin/sh", "./build.sh", "22"]).as_deref(), Some("./build.sh 22"));
        assert_eq!(args(&["/bin/sh", "-c", "a; b"]).as_deref(), Some("sh -c a; b"));
        assert_eq!((args(&["-zsh"]).as_deref(), args(&[]), args(&[""])), (Some("zsh"), None, None));
        assert_eq!(args(&["echo", &"长".repeat(300)]).unwrap().chars().count(), 121);
    }

    #[test]
    fn what_is_behind_stays_two_looks() {
        let back = |pid: u32, name: &str, paused: bool| Back { pid, name: name.into(), paused };
        let mut all = Behind::default();
        // 一闪就没的不算；换了名字的（后台的循环）不吵
        assert!(!all.look(vec![back(1, "一闪", false)]) && !all.look(vec![back(2, "服务", false)]) && all.said.is_empty());
        assert!(all.look(vec![back(2, "服务", false), back(3, "vim", true)]));
        assert_eq!(all.said, [back(2, "服务", false)]);
        assert!(all.look(vec![back(2, "换了名字", false), back(3, "vim", true)]) && all.said.len() == 2);
        assert!(!all.look(vec![back(2, "又换了", false), back(3, "vim", true)]));
        // 停着的又跑起来、完了：马上知道
        assert!(all.look(vec![back(2, "服务", false), back(3, "vim", false)]) && !all.said[1].paused);
        assert!(all.look(vec![back(3, "vim", false)]) && all.said.len() == 1);
        // 要关了现看的：一眼就算
        all.count(vec![back(4, "刚起的", false)]);
        assert_eq!((all.said.len(), all.look(vec![back(4, "刚起的", false)])), (1, false));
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
                all.spawn(move || {
                    let options = Options { shell: Some(Shell::new(program.into(), args)), ..Default::default() };
                    let pty = crate::net::alone(|| tty::new(&options, WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 18 }, 0)).unwrap();
                    // 没人读它就写不动了
                    let (mut out, mut keys) = (pty.file().try_clone().unwrap(), pty.file().try_clone().unwrap());
                    unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&out), libc::F_SETFL, 0) };
                    std::thread::spawn(move || while out.read(&mut [0; 4096]).is_ok_and(|n| n > 0) {});
                    let woke = Arc::new(AtomicU32::new(0));
                    let peek = Peek::start(&pty, login, shell.into(), Arc::new({ let woke = woke.clone(); move || _ = woke.fetch_add(1, Ordering::Relaxed) })).unwrap();
                    let until = |what: &str, done: &dyn Fn() -> bool| {
                        let t = Instant::now();
                        while !done() {
                            assert!(t.elapsed().as_secs() < 60, "{shell} 等不到：{what}（{:?}）", peek.now().map(|d| (d.name, d.running)));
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
                    until("放到后台", &|| peek.front.look().is_none() && unix::alive(&peek.front, "sleep 401"));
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
                    keys.write_all(b"bg\r").unwrap();
                    until("接着跑", &|| went("后台：sleep 404"));
                    keys.write_all(b"fg '%?404'\r").unwrap();
                    until("回前台", &|| went("sleep 404") && !went("后台：sleep 404"));
                    keys.write_all(b"\x03").unwrap();
                    until("停了", &|| !went("sleep 404"));
                    assert!(running().contains(&format!("后台：sleep 403 · {shell}")));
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
                });
            }
        });
    }
}
