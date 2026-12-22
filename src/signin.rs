//! MCP 服务的登录：浏览器登录好了会跳回这台的 127.0.0.1，在这里等它，把授权码拿到手。换令牌是大脑的事（它可能在别的机器上）。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// 跳回来带着的 (state, code)，或者没成的原因
pub type Back = Result<(String, String), String>;

/// 开始等；回 (跳回来的地址, 等到的)。最多等五分钟，回头不要了就把 Receiver 丢掉
pub fn wait() -> std::io::Result<(String, Receiver<Back>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let redirect = format!("http://127.0.0.1:{}/back", listener.local_addr()?.port());
    let (tx, rx) = channel();
    std::thread::spawn(move || listen(listener, tx));
    Ok((redirect, rx))
}

fn listen(listener: TcpListener, tx: Sender<Back>) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(300) {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(back) = answer(stream) {
                    let _ = tx.send(back);
                    return;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    let _ = tx.send(Err("等了五分钟没登录，再点一次「登录」".into()));
}

/// 回一页话；不是跳回来的（浏览器要图标之类）回 None
fn answer(mut stream: TcpStream) -> Option<Back> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let (mut got, mut part) = (Vec::new(), [0u8; 4096]);
    while !got.windows(4).any(|w| w == b"\r\n\r\n") && got.len() < 64 * 1024 {
        match stream.read(&mut part) {
            Ok(n) if n > 0 => got.extend_from_slice(&part[..n]),
            _ => break,
        }
    }
    let back = parse(&String::from_utf8_lossy(&got));
    let (status, said) = match &back {
        Some(Ok(_)) => ("200 OK", "登录好了，可以关掉这一页，回到 EDITH。"),
        Some(Err(_)) => ("200 OK", "没有登录成。回到 EDITH 再点一次「登录」。"),
        None => ("404 Not Found", ""),
    };
    let page = format!("<!doctype html><meta charset=utf-8><title>EDITH</title><p style=\"font:16px system-ui;margin:3em\">{said}</p>");
    let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
    back
}

fn parse(request: &str) -> Option<Back> {
    let query = request.strip_prefix("GET /back?")?.split_whitespace().next()?;
    let get = |key: &str| query.split('&').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')).map(decode).filter(|v| !v.is_empty());
    match (get("state"), get("code"), get("error_description").or(get("error"))) {
        (Some(state), Some(code), None) => Some(Ok((state, code))),
        (_, _, Some(why)) => Some(Err(format!("没登录成：{why}"))),
        _ => None,
    }
}

fn decode(text: &str) -> String {
    let (bytes, mut out, mut i) = (text.as_bytes(), Vec::new(), 0);
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(if bytes[i] == b'+' { b' ' } else { bytes[i] }));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_code_from_the_browser() {
        let (redirect, rx) = wait().unwrap();
        let visit = |path: &str| {
            let mut s = TcpStream::connect(redirect.trim_start_matches("http://").trim_end_matches("/back")).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut page = String::new();
            s.read_to_string(&mut page).unwrap();
            page
        };
        assert!(visit("/favicon.ico").starts_with("HTTP/1.1 404"));
        assert!(visit("/back?code=a%2Fb&state=s+1").contains("登录好了"));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Ok(("s 1".into(), "a/b".into())));
        assert_eq!(parse("GET /back?error=access_denied&error_description=%E4%B8%8D%E8%A6%81 HTTP/1.1"), Some(Err("没登录成：不要".into())));
        assert_eq!(decode("%E4%B8%8D%"), "不%");
    }
}
