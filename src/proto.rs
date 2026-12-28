//! 和大脑的连接：EDITH 能力协议（edith 仓库 docs/CAPABILITY-PROTOCOL.md），一条双向字节流，每行一条 JSON-RPC。
//! 传输只有一种——子进程的标准输入 / 输出：本机 `edith attach --stdio 目录`，远程前面加上 ssh。找大脑、起大脑、报令牌都在那头做。
//! 读、写都在后台线程：解析好的 JSON 经通道交给主线程、顺便叫醒事件循环；要写的排着，线路堵住了界面不跟着卡。

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use base64::prelude::*;
use serde_json::{json, Value};

/// 对象里的一个字：没有就是空的
pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// base64 的一段：读不懂就是空的
pub fn bytes(v: &Value) -> Vec<u8> {
    BASE64_STANDARD.decode(v.as_str().unwrap_or("")).unwrap_or_default()
}

/// 回来的：结果，或者（错误码, 说明）
pub type Answer = Result<Value, (i64, String)>;

pub enum Incoming {
    Reply { id: u64, result: Answer },
    /// 大脑问的，要回（reply）
    Request { id: Value, method: String, params: Value },
    Event { method: String, params: Value },
    /// 断了：原因（那头最后说的一句，如「目录不存在」）
    Closed(String),
}

/// 记下什么时候怎么了（EDITH_TRACE=1）：收的、发的、按的、画完的，看一下操作慢在哪（tools/speed_steps.py）。最前面是开起来多少毫秒
pub fn mark(what: impl FnOnce() -> String) {
    static START: LazyLock<Option<Instant>> = LazyLock::new(|| std::env::var_os("EDITH_TRACE").map(|_| Instant::now()));
    if let Some(start) = *START {
        eprintln!("{:.1} {}", start.elapsed().as_secs_f64() * 1000.0, what());
    }
}

/// 占住主线程的一步：过了 15 毫秒就记一笔（同 mark）
pub struct Slow(&'static str, Instant);

pub fn slow(what: &'static str) -> Slow {
    Slow(what, Instant::now())
}

impl Drop for Slow {
    fn drop(&mut self) {
        let took = self.1.elapsed().as_secs_f64() * 1000.0;
        if took > 15.0 {
            mark(|| format!("占 {took:.0} {}", self.0));
        }
    }
}

/// 能带到别的线程去的一头：只发不用回的（麦克风的声音）。后面是第几条连接
#[derive(Clone)]
pub struct Sender(std::sync::mpsc::Sender<String>, u64);

impl Sender {
    pub fn tell(&self, method: &str, params: Value) {
        self.write(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn write(&self, message: Value) {
        let line = message.to_string();
        mark(|| format!("{}→ {}", self.1, line.chars().take(300).collect::<String>()));
        // 写不进去就是断了：读的那头会报
        let _ = self.0.send(line + "\n");
    }
}

/// 数着读了多少字节：慢的线路上一行要读很久，字节在动就是活着
struct Counted<R>(R, Arc<AtomicU64>);

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(buf)?;
        self.1.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// 发了请求多久没动静就问一声（大脑马上会答）、再多久没动静就当线路死了；正传着文件的，路上那块过得慢，多等几倍
const QUIET: (Duration, Duration) = (Duration::from_secs(3), Duration::from_secs(7));
const HEAVY: u32 = 3;
/// 隔这么久看一眼钟：中间多过了一大截，就是电脑睡过
const NAP: Duration = Duration::from_secs(5);
/// 换目录时多久没应就算线路早断了；正传着文件的，要等路上那块先过去
const DEAF: Duration = Duration::from_secs(2);
const LADEN: Duration = Duration::from_secs(10);
/// 这样断开的说的话
pub const SILENT: &str = "线路没反应了";

/// 看着一条线路。同一台的另一条连接可以借它看（发请求时看的是这条）
#[derive(Clone)]
pub struct Watch {
    bytes: Arc<AtomicU64>,
    /// 发请求时收到了多少字节
    mark: Arc<AtomicU64>,
    /// 发的是文件
    heavy: Arc<AtomicBool>,
    wake: SyncSender<()>,
}

pub struct Conn {
    stdin: Sender,
    child: Arc<Mutex<Child>>,
    /// 那头最后说的一句
    said: Arc<Mutex<String>>,
    pub watch: Option<Watch>,
    next: u64,
    pub rx: Receiver<Incoming>,
    /// 那头能换目录（`go`）；换了几回，那头还没应
    moves: bool,
    stale: u32,
    /// 上回传文件是什么时候
    laden: Option<Instant>,
    pub bytes_in: Arc<AtomicU64>,
    pub label: String,
}

impl Conn {
    /// 起子进程连上。`wake` 在读到每条消息后调（让事件循环醒来处理）
    pub fn spawn(program: &str, args: &[String], envs: &[(String, String)], label: String, wake: impl Fn() + Send + 'static) -> std::io::Result<Conn> {
        let mut cmd = crate::net::command(program);
        cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.envs(envs.iter().map(|(k, v)| (k, v)));
        let mut child = crate::net::spawn(&mut cmd).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => std::io::Error::new(e.kind(), format!("找不到 {program} 这个程序")),
            std::io::ErrorKind::PermissionDenied => std::io::Error::new(e.kind(), format!("系统不让运行 {program}")),
            _ => e,
        })?;
        let mut pipe = child.stdin.take().unwrap();
        let (stdin, lines) = channel::<String>();
        std::thread::Builder::new().name("proto-write".into()).spawn(move || {
            for line in lines {
                if pipe.write_all(line.as_bytes()).and_then(|_| pipe.flush()).is_err() {
                    return;
                }
            }
        })?;
        static COUNT: AtomicU64 = AtomicU64::new(1);
        let nth = COUNT.fetch_add(1, Ordering::Relaxed);
        let stdin = Sender(stdin, nth);
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, rx) = channel();
        let bytes_in = Arc::new(AtomicU64::new(0));
        let stdout = Counted(stdout, bytes_in.clone());
        let told = Arc::new(Mutex::new(String::new()));
        let (said, last_said) = (told.clone(), told.clone());
        let most = if std::env::var("EDITH_TRACE").as_deref() == Ok("full") { usize::MAX } else { 300 };
        std::thread::Builder::new()
            .name("proto-read".into())
            .spawn(move || {
                let mut r = BufReader::with_capacity(1 << 20, stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match r.read_line(&mut line) {
                        Ok(0) => {
                            std::thread::sleep(Duration::from_millis(100)); // 等它把原因说完（标准错误在另一个线程读）
                            let _ = tx.send(Incoming::Closed(last_said.lock().unwrap().clone()));
                            wake();
                            return;
                        }
                        Ok(_) if line.trim_end().is_empty() => {}
                        Ok(_) => {
                            let v: Value = match serde_json::from_str(line.trim_end()) {
                                Ok(v) => v,
                                Err(e) => {
                                    eprintln!("协议：读不懂的一行（{e}）：{}", line.chars().take(200).collect::<String>());
                                    continue;
                                }
                            };
                            mark(|| format!("{nth}← {}", line.chars().take(most).collect::<String>().trim_end()));
                            let params = || v.get("params").cloned().unwrap_or(Value::Null);
                            let msg = if let (Some(method), Some(id)) = (v["method"].as_str(), v.get("id")) {
                                Incoming::Request { id: id.clone(), method: method.to_string(), params: params() }
                            } else if let Some(id) = v.get("id").and_then(Value::as_u64) {
                                let result = match v.get("error") {
                                    Some(e) => Err((e["code"].as_i64().unwrap_or(0), e["message"].as_str().unwrap_or("").to_string())),
                                    None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                                };
                                Incoming::Reply { id, result }
                            } else {
                                Incoming::Event { method: v["method"].as_str().unwrap_or("").to_string(), params: params() }
                            };
                            if tx.send(msg).is_err() {
                                return;
                            }
                            wake();
                        }
                        Err(e) => {
                            let _ = tx.send(Incoming::Closed(format!("读出错：{e}")));
                            wake();
                            return;
                        }
                    }
                }
            })?;
        std::thread::Builder::new().name("proto-stderr".into()).spawn(move || {
            let show = std::env::var("EDITH_TRACE").is_ok();
            // 不是 UTF-8 的（中文 Windows 的 cmd）照样要
            for l in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let l = crate::install::legible(&l).trim_end().to_string();
                if show {
                    eprintln!("[那头] {l}");
                }
                if !l.trim().is_empty() {
                    *said.lock().unwrap() = l;
                }
            }
        })?;
        Ok(Conn { stdin, child: Arc::new(Mutex::new(child)), said: told, watch: None, next: 1, rx, moves: false, stale: 0, laden: None, bytes_in, label })
    }

    /// 看着线路：合上盖子再打开、换了网，连接其实已经没了，ssh 自己要半分钟才发现，这段时间说的话石沉大海。
    /// 发了请求没动静的、电脑刚睡醒的，问一声；还没动静就断开（重连由上面管）
    pub fn watched(self) -> Conn {
        self.watched_for(QUIET, SystemTime::now)
    }

    /// clock：现在几点
    fn watched_for(mut self, (quiet, dead): (Duration, Duration), clock: impl Fn() -> SystemTime + Send + 'static) -> Conn {
        let (tx, rx) = sync_channel(1);
        let (mark, heavy) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        self.watch = Some(Watch { bytes: self.bytes_in.clone(), mark: mark.clone(), heavy: heavy.clone(), wake: tx });
        let (bytes, child, said, stdin) = (self.bytes_in.clone(), self.child.clone(), self.said.clone(), self.stdin.clone());
        std::thread::spawn(move || {
            loop {
                let last = clock();
                let asked = match rx.recv_timeout(NAP) {
                    Ok(()) => true,
                    Err(RecvTimeoutError::Timeout) => false,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                let slept = clock().duration_since(last).is_ok_and(|gap| gap > NAP * 3);
                if !asked && !slept {
                    continue;
                }
                let moved = |had: u64, wait: Duration| {
                    let step = wait / 20;
                    (0..20).any(|_| {
                        let moved = bytes.load(Ordering::Relaxed) != had;
                        if !moved {
                            std::thread::sleep(step);
                        }
                        moved
                    })
                };
                // 睡过的不用先等：睡着以前就在路上的，这时候来了不算
                if !slept && moved(mark.load(Ordering::Relaxed), quiet) {
                    heavy.store(false, Ordering::Relaxed);
                    continue;
                }
                let had = bytes.load(Ordering::Relaxed);
                stdin.write(json!({"jsonrpc": "2.0", "id": 0, "method": "ping"}));
                if !moved(had, if heavy.swap(false, Ordering::Relaxed) { dead * HEAVY } else { dead }) {
                    *said.lock().unwrap() = SILENT.into();
                    let _ = child.lock().unwrap().kill();
                    return;
                }
            }
        });
        self
    }

    /// 收到的下一条。换了目录以后，前一个大脑没说完的不要
    pub fn next(&mut self) -> Option<Incoming> {
        loop {
            match self.rx.try_recv().ok()? {
                Incoming::Event { method, .. } if method == "here" => (self.moves, self.stale) = (true, self.stale.saturating_sub(1)),
                message if self.stale == 0 || matches!(message, Incoming::Closed(_)) => return Some(message),
                _ => {}
            }
        }
    }

    /// 能不能换到同一台的另一个目录去
    pub fn moves(&self) -> bool {
        self.moves
    }

    /// 换到同一台的另一个目录，不用再登录一次。那头马上会应一声；这么久一个字都没来的，线路早断了（合过盖子、换了网）：
    /// 掐掉，上面正经连一次
    pub fn go(self, dir: &str) -> Conn {
        let laden = self.laden.is_some_and(|t| t.elapsed() < LADEN);
        self.go_within(dir, if laden { LADEN } else { DEAF })
    }

    fn go_within(mut self, dir: &str, deaf: Duration) -> Conn {
        self.stale += 1;
        let (bytes, child, said) = (self.bytes_in.clone(), self.child.clone(), self.said.clone());
        let had = bytes.load(Ordering::Relaxed);
        self.write(json!({"jsonrpc": "2.0", "method": "attach", "params": {"dir": dir}}));
        std::thread::spawn(move || {
            std::thread::sleep(deaf);
            if bytes.load(Ordering::Relaxed) == had {
                *said.lock().unwrap() = SILENT.into();
                let _ = child.lock().unwrap().kill();
            }
        });
        self
    }

    /// 掐断（读的那头会报断了）
    pub fn cut(&self) {
        let _ = self.child.lock().unwrap().kill();
    }

    /// 断开之后：那头是怎么退的（126 / 127 是 shell 说没有这个程序、跑不起来）
    pub fn exit_code(&mut self) -> Option<i32> {
        for _ in 0..20 {
            if let Ok(Some(status)) = self.child.lock().unwrap().try_wait() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    /// 发一个请求，返回 id（回复按 id 对）
    pub fn request(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        if method == "files.put" {
            self.laden = Some(Instant::now());
            self.watch.iter().for_each(|w| w.heavy.store(true, Ordering::Relaxed));
        }
        if let Some(w) = &self.watch {
            w.mark.store(w.bytes.load(Ordering::Relaxed), Ordering::Relaxed);
            let _ = w.wake.try_send(());
        }
        self.write(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    /// 连上去办一件事就走。hello：大脑问来的是谁时怎么答
    pub fn once(self, hello: Value, method: &str, params: Value) -> Answer {
        self.all(hello, &[(method, params)])?.remove(0)
    }

    /// 连上去一件一件办完就走
    pub fn all(mut self, hello: Value, what: &[(&str, Value)]) -> Result<Vec<Answer>, (i64, String)> {
        let (until, mut asked, mut done) = (Instant::now() + Duration::from_secs(60), None, Vec::new());
        loop {
            match self.rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Incoming::Request { id, method, params }) if method == "initialize" => {
                    self.reply(id, Ok(hello.clone()));
                    if params["early"] == true {
                        asked = Some(self.request(what[0].0, what[0].1.clone()));
                    }
                }
                Ok(Incoming::Request { id, .. }) => self.reply(id, Err((-32601, "没有这个方法"))),
                Ok(Incoming::Event { method, .. }) if method == "initialized" && asked.is_none() && done.is_empty() => asked = Some(self.request(what[0].0, what[0].1.clone())),
                Ok(Incoming::Reply { id, result }) if Some(id) == asked => {
                    done.push(result);
                    match what.get(done.len()) {
                        Some((method, params)) => asked = Some(self.request(method, params.clone())),
                        None => return Ok(done),
                    }
                }
                Ok(Incoming::Closed(why)) => return Err((0, why)),
                Ok(_) => {}
                Err(_) => return Err((0, "那边没回应".into())),
            }
        }
    }

    /// 回大脑问的
    pub fn reply(&mut self, id: Value, result: Result<Value, (i64, &str)>) {
        self.write(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        });
    }

    fn write(&mut self, message: Value) {
        self.stdin.write(message);
    }

    pub fn sender(&self) -> Sender {
        self.stdin.clone()
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// 新会话的 UUID
pub fn new_id() -> String {
    use std::hash::{BuildHasher, RandomState};
    // RandomState 的种子来自系统随机数，每次 new 都不一样
    let n = ((RandomState::new().hash_one(1u8) as u128) << 64) | RandomState::new().hash_one(2u8) as u128;
    let mut b = n.to_le_bytes();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|v| format!("{v:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// 线路死了自己断开；慢吞吞、但在动的不断；不发请求、没睡过的不断
    #[test]
    fn a_dead_line_is_noticed() {
        let start = |script: &str| start_at(script, SystemTime::now);
        let closed = |c: &Conn, ms: u64| match c.rx.recv_timeout(Duration::from_millis(ms)) {
            Ok(Incoming::Closed(why)) => Some(why),
            Ok(_) => panic!("不该有别的"),
            Err(_) => None,
        };
        let mut dead = start("exec sleep 30");
        assert_eq!(closed(&dead, 1200), None, "没发请求");
        let t = Instant::now();
        dead.request("files.put", json!("长".repeat(1 << 20)));
        assert!(t.elapsed() < Duration::from_secs(2), "堵着的线路把界面卡住了");
        assert_eq!(closed(&dead, 20_000).as_deref(), Some(SILENT));
        assert!(t.elapsed() > Duration::from_millis(1900), "传着文件的该多等一会儿");
        // 一行慢慢来：读不成一行，字节在动
        let mut slow = start("read x; for i in 1 2 3 4 5 6 7 8 9; do printf ' '; sleep 0.3; done; echo '{\"id\":1,\"result\":1}'; exec sleep 30");
        slow.request("sessions.get", Value::Null);
        assert!(matches!(slow.rx.recv_timeout(Duration::from_secs(6)), Ok(Incoming::Reply { id: 1, result: Ok(_) })));
        // 自己不说话、问了会答的
        let mut busy = start("read x; read y; echo '{\"id\":0,\"result\":{}}'; sleep 1; echo '{\"id\":1,\"result\":1}'; exec sleep 30");
        busy.request("mcp.check", Value::Null);
        let ids: Vec<u64> = (0..2).filter_map(|_| match busy.rx.recv_timeout(Duration::from_secs(6)) { Ok(Incoming::Reply { id, .. }) => Some(id), _ => None }).collect();
        assert_eq!(ids, [0, 1]);
    }

    fn start_at(script: &str, clock: impl Fn() -> SystemTime + Send + 'static) -> Conn {
        Conn::spawn("sh", &["-c".into(), script.into()], &[], "测试".into(), || {}).unwrap().watched_for((Duration::from_millis(200), Duration::from_millis(600)), clock)
    }

    /// 电脑睡醒了：没人说话也马上看一眼线路，死了的断开，活着的不动
    #[test]
    fn a_line_is_looked_at_after_a_sleep() {
        // 每看一次钟过了一小时
        let start = |script: &str| {
            let times = AtomicU64::new(0);
            start_at(script, move || SystemTime::UNIX_EPOCH + Duration::from_secs(3600 * times.fetch_add(1, Ordering::Relaxed)))
        };
        let alive = start("while read x; do echo '{\"id\":0,\"result\":{}}'; done");
        let awake = start_at("exec sleep 60", SystemTime::now);
        let (dead, t) = (start("exec sleep 60"), Instant::now());
        assert!(matches!(dead.rx.recv_timeout(NAP * 3), Ok(Incoming::Closed(why)) if why == SILENT));
        assert!(t.elapsed() < NAP * 2, "{:?}", t.elapsed());
        assert!(matches!(alive.rx.recv_timeout(NAP * 2), Ok(Incoming::Reply { id: 0, .. })));
        std::thread::sleep(Duration::from_secs(1));
        assert!(alive.rx.try_recv().is_err(), "活着的断开了");
        assert!(awake.rx.try_recv().is_err(), "没睡过的去问了");
    }

    /// 换目录：前一个大脑剩下没说完的不要；早断了的线路马上发现
    #[test]
    fn moves_to_another_directory() {
        let start = |script: &str| Conn::spawn("sh", &["-c".into(), script.into()], &[], "测试".into(), || {}).unwrap();
        let next = |c: &mut Conn| {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                match c.next() {
                    Some(Incoming::Event { method, .. }) => return method,
                    Some(Incoming::Closed(why)) => return format!("断了：{why}"),
                    Some(_) => return "别的".into(),
                    None if Instant::now() > until => return "没有".into(),
                    None => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        };
        let here = r#"echo '{"method":"here","params":{"moves":true}}'"#;
        let mut c = start(&format!(r#"{here}; echo '{{"method":"甲"}}'; read a; read b; echo '{{"method":"甲没说完的"}}'; echo; {here}; echo '{{"method":"乙的"}}'; echo; {here}; echo '{{"method":"丙"}}'; exec sleep 30"#));
        assert!(!c.moves());
        assert_eq!(next(&mut c), "甲");
        assert!(c.moves());
        // 连着换两回：中间那个的也不要
        c = c.go("乙").go("丙");
        assert_eq!(next(&mut c), "丙");
        let mut deaf = start(&format!("{here}; exec sleep 30"));
        assert_eq!(next(&mut deaf), "没有");
        deaf = deaf.go_within("乙", Duration::from_millis(200));
        assert_eq!(next(&mut deaf), format!("断了：{SILENT}"));
    }
}
