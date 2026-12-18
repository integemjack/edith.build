//! 和 EDITH 网关（edith-friday --attach）的连接，协议是 Friday 仓库 qt/docs/REMOTE.md 那套：一条双向字节流，每行一条 JSON-RPC。
//! 传输是一个子进程的标准输入 / 输出——本机直接起 `edith-friday --attach`，远程是 `ssh … ~/.edith/bin/edith-friday --attach`，两者一样。
//! 读在后台线程（解析好的 JSON 经通道交给主线程、顺便叫醒事件循环），写在主线程（请求都很小）。

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use serde_json::{json, Value};

pub enum Incoming {
    Reply { id: u64, result: Result<Value, (i64, String)> },
    Event { method: String, params: Value },
    Closed(String),
}

pub struct Conn {
    stdin: ChildStdin,
    child: Child,
    next: u64,
    pub rx: Receiver<Incoming>,
    pub bytes_in: Arc<AtomicU64>,
    pub label: String,
}

impl Conn {
    /// 起子进程连上。`wake` 在读到每条消息后调（让事件循环醒来处理）
    pub fn spawn(program: &str, args: &[String], envs: &[(String, String)], label: String, wake: impl Fn() + Send + 'static) -> std::io::Result<Conn> {
        let mut cmd = Command::new(program);
        cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, rx) = channel();
        let bytes_in = Arc::new(AtomicU64::new(0));
        let counter = bytes_in.clone();
        let trace = std::env::var("EDITH_TRACE").is_ok();
        std::thread::Builder::new()
            .name("proto-read".into())
            .spawn(move || {
                let mut r = BufReader::with_capacity(1 << 20, stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match r.read_line(&mut line) {
                        Ok(0) => {
                            let _ = tx.send(Incoming::Closed("连接断开了".into()));
                            wake();
                            return;
                        }
                        Ok(n) => {
                            counter.fetch_add(n as u64, Ordering::Relaxed);
                            let v: Value = match serde_json::from_str(line.trim_end()) {
                                Ok(v) => v,
                                Err(e) => {
                                    eprintln!("协议：读不懂的一行（{e}）：{}", &line.chars().take(200).collect::<String>());
                                    continue;
                                }
                            };
                            if trace {
                                if std::env::var("EDITH_TRACE").as_deref() == Ok("full") { eprintln!("← {}", line.trim_end()) } else { eprintln!("← {}", line.chars().take(300).collect::<String>().trim_end()) }
                            }
                            let msg = if let Some(id) = v.get("id").and_then(Value::as_u64) {
                                let result = match v.get("error") {
                                    Some(e) => Err((e["code"].as_i64().unwrap_or(0), e["message"].as_str().unwrap_or("").to_string())),
                                    None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                                };
                                Incoming::Reply { id, result }
                            } else {
                                Incoming::Event { method: v["method"].as_str().unwrap_or("").to_string(), params: v.get("params").cloned().unwrap_or(Value::Null) }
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
            for l in BufReader::new(stderr).lines().map_while(Result::ok) {
                if show {
                    eprintln!("[服务端] {l}");
                }
            }
        })?;
        Ok(Conn { stdin, child, next: 1, rx, bytes_in, label })
    }

    /// 发一个请求，返回 id（回复按 id 对）
    pub fn request(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        if std::env::var("EDITH_TRACE").is_ok() {
            eprintln!("→ {}", line.chars().take(300).collect::<String>());
        }
        let _ = self.stdin.write_all(line.as_bytes()).and_then(|_| self.stdin.write_all(b"\n")).and_then(|_| self.stdin.flush());
        id
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 新的 UUID（大写，协议里的 id 都这样）
pub fn new_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let mut x = n ^ ((std::process::id() as u128) << 64);
    let mut b = [0u8; 16];
    for v in b.iter_mut() {
        // xorshift 混一下，够用（只是给新会话编号）
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *v = (x >> 40) as u8;
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|v| format!("{v:02X}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}
