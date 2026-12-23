//! 和大脑的连接：EDITH 能力协议（edith 仓库 docs/CAPABILITY-PROTOCOL.md），一条双向字节流，每行一条 JSON-RPC。
//! 传输只有一种——子进程的标准输入 / 输出：本机 `edith attach --stdio 目录`，远程前面加上 ssh。找大脑、起大脑、报令牌都在那头做。
//! 读在后台线程（解析好的 JSON 经通道交给主线程、顺便叫醒事件循环），写在主线程（请求都很小）。

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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

/// 能带到别的线程去的一头：只发不用回的（麦克风的声音）
#[derive(Clone)]
pub struct Sender(Arc<Mutex<ChildStdin>>);

impl Sender {
    pub fn tell(&self, method: &str, params: Value) {
        self.write(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn write(&self, message: Value) {
        let line = message.to_string();
        if std::env::var("EDITH_TRACE").is_ok() {
            eprintln!("→ {}", line.chars().take(300).collect::<String>());
        }
        // 写不进去就是断了：读的那头会报
        let mut stdin = self.0.lock().unwrap();
        let _ = stdin.write_all(line.as_bytes()).and_then(|_| stdin.write_all(b"\n")).and_then(|_| stdin.flush());
    }
}

pub struct Conn {
    stdin: Sender,
    child: Child,
    next: u64,
    pub rx: Receiver<Incoming>,
    pub bytes_in: Arc<AtomicU64>,
    pub label: String,
}

impl Conn {
    /// 起子进程连上。`wake` 在读到每条消息后调（让事件循环醒来处理）
    pub fn spawn(program: &str, args: &[String], envs: &[(String, String)], label: String, wake: impl Fn() + Send + 'static) -> std::io::Result<Conn> {
        let mut cmd = crate::net::command(program);
        cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn()?;
        let stdin = Sender(Arc::new(Mutex::new(child.stdin.take().unwrap())));
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, rx) = channel();
        let bytes_in = Arc::new(AtomicU64::new(0));
        let counter = bytes_in.clone();
        let trace = std::env::var("EDITH_TRACE").is_ok();
        let said = Arc::new(Mutex::new(String::new()));
        let last_said = said.clone();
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
                        Ok(n) => {
                            counter.fetch_add(n as u64, Ordering::Relaxed);
                            let v: Value = match serde_json::from_str(line.trim_end()) {
                                Ok(v) => v,
                                Err(e) => {
                                    eprintln!("协议：读不懂的一行（{e}）：{}", line.chars().take(200).collect::<String>());
                                    continue;
                                }
                            };
                            if trace {
                                if std::env::var("EDITH_TRACE").as_deref() == Ok("full") { eprintln!("← {}", line.trim_end()) } else { eprintln!("← {}", line.chars().take(300).collect::<String>().trim_end()) }
                            }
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
            // 不是 UTF-8 的（shell 报错里截断的汉字）照样要
            for l in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let l = String::from_utf8_lossy(&l).trim_end().to_string();
                if show {
                    eprintln!("[那头] {l}");
                }
                if !l.trim().is_empty() {
                    *said.lock().unwrap() = l;
                }
            }
        })?;
        Ok(Conn { stdin, child, next: 1, rx, bytes_in, label })
    }

    /// 断开之后：那头是怎么退的（126 / 127 是 shell 说没有这个程序、跑不起来）
    pub fn exit_code(&mut self) -> Option<i32> {
        for _ in 0..20 {
            if let Ok(Some(status)) = self.child.try_wait() {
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
        self.write(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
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
        let _ = self.child.kill();
        let _ = self.child.wait();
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
