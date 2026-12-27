//! Windows 上系统自带的语音识别：后台开一个不露面的 Edge（每台 Windows 都有），用它给网页用的那套听写。
//! 网页是自己的（edge.html，只在这台机器上开），麦克风也是自己开的：声音喂给它，字边说边回来，没有窗口，也不用授权。
//! 认字的是微软的服务器。它起来要一会儿，这时说的先攒着；用完留三分钟，再说马上就听。
//! 「语音键入」（Win+H）要弹一条、给程序调的那套不给没上架的程序用，见 docs/FINDINGS-209.md。

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::ear::{Said, Tell, join};
use crate::proto::mark;
use crate::voice::HEARD;

/// 起来、收尾最多等这么久；没人说话了留这么久
const LATE: Duration = Duration::from_secs(12);
const IDLE: Duration = Duration::from_secs(180);

/// 说完了、不要了都由它管；扔掉就停
pub struct Ear(Arc<Turn>);

/// 听一回
struct Turn {
    n: u64,
    tell: Tell,
    live: Mutex<Live>,
    more: Condvar,
}

#[derive(Default)]
struct Live {
    /// 还没喂给它的
    sound: Vec<u8>,
    /// 说完了、不要了：从什么时候起等它收尾
    closed: Option<Instant>,
    /// 不再往外说
    done: bool,
    /// 网页说连不上认字的服务器；听到有人说了多久（采样）、来过字了
    lost: bool,
    spoke: usize,
    heard: bool,
}

/// 说了这么久还没有字，那边又连不上：不等它自己认输了
const ENOUGH: usize = HEARD as usize;
const LOST: &str = "连不上微软认字的服务器";

/// 开着的那个 Edge
struct Edge {
    port: u16,
    /// 网页的地址里带着的暗号：别的程序、别的网页猜不到
    path: String,
    lang: &'static str,
    turns: Mutex<Turns>,
    more: Condvar,
}

struct Turns {
    waiting: VecDeque<Arc<Turn>>,
    now: Option<Arc<Turn>>,
    /// 网页来要过几次：只有最近的那次算数
    asks: u64,
    /// 上回有动静
    used: Instant,
    gone: bool,
}

/// 问它还在不在（true 是关掉它）
type Life = Box<dyn FnMut(bool) -> bool + Send>;

impl Turn {
    fn close(&self, done: bool) {
        let mut l = self.live.lock().unwrap();
        l.closed.get_or_insert_with(Instant::now);
        l.done |= done;
        self.more.notify_all();
    }

    fn over(&self, why: Option<String>) {
        if !std::mem::replace(&mut self.live.lock().unwrap().done, true) {
            (self.tell)(Said::Over(why));
        }
        self.more.notify_all();
    }

    /// 听不了了就说一声
    fn check(&self) {
        let l = self.live.lock().unwrap();
        let hopeless = l.lost && !l.heard && l.spoke >= ENOUGH;
        drop(l);
        if hopeless {
            self.over(Some(LOST.into()));
        }
    }

    fn done(&self) -> bool {
        self.live.lock().unwrap().done
    }
}

impl Ear {
    fn at(edge: &Mutex<Option<Arc<Edge>>>, tell: Tell, open: impl FnOnce() -> Option<Arc<Edge>>) -> Option<Ear> {
        static COUNT: AtomicU64 = AtomicU64::new(1);
        let turn = Arc::new(Turn { n: COUNT.fetch_add(1, Relaxed), tell, live: Mutex::default(), more: Condvar::new() });
        let mut edge = edge.lock().unwrap();
        if !edge.as_ref().is_some_and(|e| e.take(&turn)) {
            let new = open()?;
            new.take(&turn);
            *edge = Some(new);
        }
        (turn.tell)(Said::Ready);
        Some(Ear(turn))
    }

    pub fn hear(&self, pcm: &[i16]) {
        let mut l = self.0.live.lock().unwrap();
        if l.closed.is_none() {
            l.sound.extend(pcm.iter().flat_map(|v| v.to_le_bytes()));
            l.spoke += if crate::print::loud(pcm) > 0.05 { pcm.len() } else { 0 };
            self.0.more.notify_all();
            drop(l);
            self.0.check();
        }
    }

    /// 说完了：最后几个字还会来，来齐了说一声 Over
    pub fn finish(&self) {
        self.0.close(false);
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        self.0.close(true);
    }
}

impl Edge {
    /// start：打开这个网址
    fn open(lang: &'static str, start: impl FnOnce(&str) -> Option<Life>) -> Option<Arc<Edge>> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
        let port = listener.local_addr().ok()?.port();
        let turns = Turns { waiting: VecDeque::new(), now: None, asks: 0, used: Instant::now(), gone: false };
        let edge = Arc::new(Edge { port, path: format!("/{}/", crate::proto::new_id()), lang, turns: Mutex::new(turns), more: Condvar::new() });
        mark(|| "Edge 开".into());
        let life = start(&format!("http://127.0.0.1:{port}{}", edge.path))?;
        let (e, w) = (edge.clone(), edge.clone());
        std::thread::spawn(move || {
            for to in listener.incoming().flatten() {
                if e.turns.lock().unwrap().gone {
                    return;
                }
                let e = e.clone();
                std::thread::spawn(move || e.answer(to));
            }
        });
        std::thread::spawn(move || w.watch(life));
        Some(edge)
    }

    /// 交给它听；它不在了的是 false
    fn take(&self, turn: &Arc<Turn>) -> bool {
        let mut t = self.turns.lock().unwrap();
        if t.gone {
            return false;
        }
        if t.waiting.is_empty() && t.now.is_none() {
            t.used = Instant::now();
        }
        t.waiting.push_back(turn.clone());
        self.more.notify_all();
        true
    }

    /// 起不来、自己没了、收不了尾、闲久了：关掉，还等着它的说一声
    fn watch(&self, mut life: Life) {
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let here = life(false);
            let mut t = self.turns.lock().unwrap();
            t.waiting.retain(|t| !t.done());
            let late = match &t.now {
                Some(now) => now.live.lock().unwrap().closed.is_some_and(|at| at.elapsed() > LATE),
                None if t.waiting.is_empty() => t.used.elapsed() > IDLE,
                None => t.used.elapsed() > LATE,
            };
            if here && !late {
                continue;
            }
            t.gone = true;
            let left: Vec<_> = t.now.take().into_iter().chain(std::mem::take(&mut t.waiting)).collect();
            drop(t);
            self.more.notify_all();
            life(true);
            left.iter().for_each(|t| t.over(Some("Edge 的语音识别没起来".into())));
            let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)); // 等着连接的那个线程醒过来，收工
            return;
        }
    }

    fn answer(&self, mut to: TcpStream) -> Option<()> {
        let (path, body) = request(&to)?;
        let what = path.strip_prefix(&self.path).unwrap_or("没有");
        match what.split_once('?').unwrap_or((what, "")) {
            ("", "") => reply(&mut to, "200 OK", include_str!("edge.html")),
            ("next", _) => self.play(to)?,
            ("said", n) => {
                self.said(n, &body);
                reply(&mut to, "200 OK", "");
            }
            _ => reply(&mut to, "404 Not Found", ""),
        }
        Some(())
    }

    /// 等有人说话，把声音一路送过去
    fn play(&self, mut to: TcpStream) -> Option<()> {
        let mut t = self.turns.lock().unwrap();
        t.asks += 1;
        let mine = t.asks;
        self.more.notify_all();
        // 上一回没听完就又来要：那一回出了岔子
        if let Some(turn) = t.now.take() {
            drop(t);
            turn.over(Some("Edge 的语音识别断了".into()));
            t = self.turns.lock().unwrap();
        }
        let turn = loop {
            if t.gone || t.asks != mine {
                return None;
            }
            if t.now.is_none() && let Some(turn) = t.waiting.pop_front() {
                if turn.done() {
                    continue;
                }
                break t.now.insert(turn).clone();
            }
            t = self.more.wait(t).unwrap();
        };
        drop(t);
        mark(|| format!("Edge 来要第 {} 回的声音", turn.n));
        to.set_nodelay(true).ok()?;
        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nX-Turn: {}\r\nX-Lang: {}\r\nConnection: close\r\n\r\n", turn.n, self.lang);
        to.write_all(head.as_bytes()).ok()?;
        loop {
            let mut l = turn.live.lock().unwrap();
            while l.sound.is_empty() && l.closed.is_none() && !l.done {
                l = turn.more.wait(l).unwrap();
            }
            let (sound, end) = (std::mem::take(&mut l.sound), l.closed.is_some() || l.done);
            drop(l);
            to.write_all(&sound).ok()?;
            if end {
                return Some(());
            }
        }
    }

    fn said(&self, n: &str, body: &str) {
        let Ok(v) = serde_json::from_str::<Value>(body) else { return eprintln!("Edge 那一页：{body}") };
        let over = v["over"] == true;
        let mut t = self.turns.lock().unwrap();
        let Some(turn) = t.now.clone().filter(|t| t.n.to_string() == n) else { return };
        t.used = Instant::now();
        if over {
            t.now = None;
            self.more.notify_all();
        }
        drop(t);
        let text = v["parts"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::trim).filter(|p| !p.is_empty()).fold(String::new(), join);
        mark(|| format!("Edge 第 {n} 回 {text} {}", if over { "完" } else { "" }));
        if let Some(lost) = v["lost"].as_bool() {
            mark(|| format!("Edge 第 {n} 回 {}", if lost { LOST } else { "又连上了" }));
            turn.live.lock().unwrap().lost = lost;
            turn.check();
        }
        if !text.is_empty() && !turn.done() {
            turn.live.lock().unwrap().heard = true;
            (turn.tell)(Said::Text(text));
        }
        if over {
            turn.over(match v["why"].as_str().unwrap_or("") {
                "" => None,
                "network" => Some(LOST.into()),
                "not-allowed" | "service-not-allowed" => Some("这台的 Edge 不让用语音识别".into()),
                "language-not-supported" => Some("Edge 听不了这种话".into()),
                other => Some(format!("Edge 的语音识别停了：{other}")),
            });
        }
    }
}

/// 请求的地址、正文。连上了半天不说话的也留着：它先备好的连接，关了的话它正好拿去用，那一次就没送到
fn request(from: &TcpStream) -> Option<(String, String)> {
    let mut from = BufReader::new(from);
    let (mut first, mut long) = (String::new(), 0);
    from.read_line(&mut first).ok()?;
    loop {
        let mut line = String::new();
        from.read_line(&mut line).ok()?;
        let Some((name, value)) = line.split_once(':') else { break };
        if name.eq_ignore_ascii_case("content-length") {
            long = value.trim().parse().ok().filter(|n| *n < 4_000_000)?;
        }
    }
    let mut body = vec![0; long];
    from.read_exact(&mut body).ok()?;
    Some((first.split(' ').nth(1)?.into(), String::from_utf8(body).ok()?))
}

fn reply(to: &mut TcpStream, status: &str, body: &str) {
    let _ = to.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
}

#[cfg(windows)]
mod here {
    use std::io::ErrorKind;
    use std::os::windows::{io::AsRawHandle, process::CommandExt};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, LazyLock, Mutex};

    use super::{Ear, Edge, Life};
    use crate::ear::{Tell, tongue};

    static OPEN: Mutex<Option<Arc<Edge>>> = Mutex::new(None);

    /// Edge 在哪（EDITH_EDGE：测试时换一个）
    static AT: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        if let Some(at) = std::env::var_os("EDITH_EDGE") {
            return Some(PathBuf::from(at)).filter(|p| p.is_file());
        }
        let roots = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"].into_iter().filter_map(std::env::var_os);
        roots.map(|r| PathBuf::from(r).join("Microsoft\\Edge\\Application\\msedge.exe")).find(|p| p.is_file())
    });

    impl Ear {
        pub fn new(tell: Tell) -> Option<Ear> {
            Ear::at(&OPEN, tell, || Edge::open(mine(), start))
        }
    }

    pub fn able() -> bool {
        AT.is_some()
    }

    /// 先叫起来：它要两三秒，等真开口了再叫，头几个字就来得晚
    pub fn warm() {
        let mut edge = OPEN.lock().unwrap();
        if able() && edge.as_ref().is_none_or(|e| e.turns.lock().unwrap().gone) {
            *edge = Edge::open(mine(), start);
        }
    }

    /// 不用问。要接着听好多句的（跟助手说话）先叫起来，头一句就不用等
    pub fn allow(then: impl Fn(bool) + 'static) -> bool {
        if able() {
            warm();
            then(true);
        }
        able()
    }

    pub fn refused() -> bool {
        false
    }

    /// 说哪种话：照这台的地区
    fn mine() -> &'static str {
        let mut name = [0u16; 85];
        let n = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut name) }.max(1) as usize;
        tongue(&[String::from_utf16_lossy(&name[..n - 1])])
    }

    /// 它的东西放哪：一个目录只能给一个 Edge 用（同时开着几个 EDITH），正用着的删不掉它的锁
    fn room() -> PathBuf {
        let mut rooms = (1..).map(|n| std::env::temp_dir().join(format!("edith-ear-{n}")));
        let free = |at: &PathBuf| std::fs::remove_file(at.join("lockfile")).err().is_none_or(|e| e.kind() == ErrorKind::NotFound);
        rooms.find(|at| free(at)).unwrap()
    }

    fn start(url: &str) -> Option<Life> {
        let mut child = Command::new(AT.as_ref()?)
            .args(["--headless=new", "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-sync", "--mute-audio"])
            .arg(format!("--user-data-dir={}", room().display()))
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .map_err(|e| eprintln!("Edge 起不来：{e}"))
            .ok()?;
        tie(&child);
        Some(Box::new(move |kill| {
            if kill {
                let _ = child.kill();
                let _ = child.wait();
            }
            matches!(child.try_wait(), Ok(None))
        }))
    }

    /// 我们没了它也跟着没：不管是退了还是崩了
    fn tie(child: &Child) {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::*;
        static JOB: LazyLock<Option<usize>> = LazyLock::new(|| unsafe {
            let job = CreateJobObjectW(None, None).ok()?;
            let mut how = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            how.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const how).cast(), size_of_val(&how) as u32).ok()?;
            Some(job.0 as usize)
        });
        if let Some(job) = *JOB {
            let _ = unsafe { AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(child.as_raw_handle())) };
        }
    }
}

#[cfg(windows)]
pub use here::{able, allow, refused, warm};

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use super::*;

    /// 网页那边：要一样东西，正文读到底
    fn ask(url: &str, what: &str, body: &str) -> (String, Vec<u8>) {
        let (host, path) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
        let mut to = TcpStream::connect(host).unwrap();
        write!(to, "POST /{path}{what} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut all = Vec::new();
        to.read_to_end(&mut all).unwrap();
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        (String::from_utf8_lossy(&all[..at]).into(), all[at..].to_vec())
    }

    /// 假的 Edge：来一回听一回，听到多少声音就说多少
    fn page(url: String) {
        loop {
            let (head, sound) = ask(&url, "next", "");
            let Some(n) = head.lines().find_map(|l| l.strip_prefix("X-Turn: ")) else { return };
            assert!(head.contains("X-Lang: zh-CN"));
            ask(&url, &format!("said?{n}"), r#"{"parts":["听到了",""]}"#);
            // 三个的：没听完就断了
            if sound.len() == 6 {
                continue;
            }
            let why = if sound.len() == 2 { "network" } else { "" };
            ask(&url, &format!("said?{n}"), &format!(r#"{{"parts":["听到了","{} 个。"],"over":true,"why":"{why}"}}"#, sound.len() / 2));
        }
    }

    fn listen(edge: &Mutex<Option<Arc<Edge>>>, opened: &Arc<Mutex<Vec<String>>>, answers: bool) -> (Ear, Receiver<Said>) {
        let (tx, rx) = channel();
        let opened = opened.clone();
        let start = move |url: &str| {
            opened.lock().unwrap().push(url.into());
            let url = url.to_string();
            if answers {
                std::thread::spawn(move || page(url));
            }
            Some(Box::new(move |_| answers) as Life)
        };
        (Ear::at(edge, Box::new(move |said| drop(tx.send(said))), || Edge::open("zh-CN", start)).unwrap(), rx)
    }

    fn rest(rx: Receiver<Said>) -> Vec<String> {
        let mut all = Vec::new();
        while let Ok(said) = rx.recv_timeout(Duration::from_secs(5)) {
            let over = matches!(said, Said::Over(_));
            all.push(match said {
                Said::Ready => "好了".into(),
                Said::Text(t) => t,
                Said::Over(why) => format!("完：{}", why.unwrap_or_default()),
            });
            if over {
                break;
            }
        }
        all
    }

    #[test]
    fn hears_through_a_page_kept_open() {
        let (edge, opened) = (Mutex::new(None), Arc::default());
        // 网页还没来要就说了的也在；一个 Edge 听了一回又一回
        let (ear, rx) = listen(&edge, &opened, true);
        ear.hear(&[1, 2, 3]);
        ear.hear(&[4]);
        ear.finish();
        ear.hear(&[5]);
        assert_eq!(rest(rx), ["好了", "听到了", "听到了4 个。", "完："]);
        let (ear, rx) = listen(&edge, &opened, true);
        ear.hear(&[1]);
        ear.finish();
        assert_eq!(rest(rx), ["好了", "听到了", "听到了1 个。", "完：连不上微软认字的服务器"]);
        let (ear, rx) = listen(&edge, &opened, true);
        ear.hear(&[1, 2, 3]);
        ear.finish();
        assert_eq!(rest(rx), ["好了", "听到了", "完：Edge 的语音识别断了"]);
        // 不要了的不再说话，也不挡着后面的
        let (ear, dropped) = listen(&edge, &opened, true);
        drop(ear);
        let (ear, rx) = listen(&edge, &opened, true);
        ear.finish();
        assert_eq!(rest(rx).last().unwrap(), "完：");
        assert_eq!(rest(dropped), ["好了"]);
        let opened = opened.lock().unwrap();
        assert_eq!(opened.len(), 1);
        // 不知道暗号的什么都问不到
        let bare = &opened[0][..opened[0].trim_end_matches('/').rfind('/').unwrap() + 1];
        assert!(ask(bare, "next", "").0.contains("404") && ask(&opened[0], "", "").0.contains("200 OK"));
    }

    /// 连不上微软的服务器：说了一秒还没有字就算了；来过字的接着听
    #[test]
    fn gives_up_soon_when_the_server_is_out_of_reach() {
        for (says, end) in [(&["{\"lost\":true}"][..], "完：连不上微软认字的服务器"), (&["{\"parts\":[\"听到了\"]}", "{\"lost\":true}"], "听到了")] {
            let (tx, rx) = channel();
            let start = move |url: &str| {
                let url = url.to_string();
                std::thread::spawn(move || {
                    let (host, path) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
                    let mut to = TcpStream::connect(host).unwrap();
                    write!(to, "POST /{path}next HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\n\r\n").unwrap();
                    let mut from = BufReader::new(to);
                    let mut line = String::new();
                    while !line.starts_with("X-Turn: ") {
                        line.clear();
                        assert!(from.read_line(&mut line).unwrap() > 0);
                    }
                    says.iter().for_each(|body| drop(ask(&url, &format!("said?{}", line[8..].trim()), body)));
                    drop(from.read_to_end(&mut Vec::new()));
                });
                Some(Box::new(|_| true) as Life)
            };
            let ear = Ear::at(&Mutex::new(None), Box::new(move |said| drop(tx.send(said))), || Edge::open("zh-CN", start)).unwrap();
            assert!(matches!(rx.recv().unwrap(), Said::Ready));
            // 没出声的不算
            ear.hear(&[0; 32000]);
            let mut last = String::new();
            for _ in 0..20 {
                ear.hear(&[9000; 1600]);
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Said::Text(t)) => last = t,
                    Ok(Said::Over(why)) => last = format!("完：{}", why.unwrap_or_default()),
                    _ => {}
                }
            }
            assert_eq!(last, end);
        }
    }

    #[test]
    fn says_so_when_the_browser_is_gone() {
        let (edge, opened) = (Mutex::new(None), Arc::default());
        let (ear, rx) = listen(&edge, &opened, false);
        ear.hear(&[1]);
        assert_eq!(rest(rx), ["好了", "完：Edge 的语音识别没起来"]);
        // 下一回再开一个
        let (_ear, _rx) = listen(&edge, &opened, false);
        assert_eq!(opened.lock().unwrap().len(), 2);
    }
}
