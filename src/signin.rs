//! 在浏览器里登录，这台的 127.0.0.1 上等结果：
//! - MCP 服务：登录好了跳回来，带着授权码。换令牌是大脑的事（它可能在别的机器上）；
//! - 百炼控制台（查套餐还剩多少，同 Friday 和官方命令行）：确认以后那个网页把令牌 POST 过来，只认它、只认这一次的。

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
    std::thread::spawn(move || listen(listener, tx, 5, answer));
    Ok((redirect, rx))
}

/// 登录百炼控制台：回 (要打开的网页, 等到的令牌)。origin 是那个控制台，最多等十五分钟
pub fn console(origin: &str) -> std::io::Result<(String, Receiver<Result<String, String>>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let state = crate::proto::new_id();
    let page = format!("{origin}/console-login?notice=127.0.0.1:{}?state={state}", listener.local_addr()?.port());
    let (tx, rx) = channel();
    let origin = origin.to_string();
    std::thread::spawn(move || listen(listener, tx, 15, |stream| take_token(stream, &origin, &state)));
    Ok((page, rx))
}

fn listen<T>(listener: TcpListener, tx: Sender<Result<T, String>>, minutes: u64, answer: impl Fn(TcpStream) -> Option<Result<T, String>>) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(minutes * 60) {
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
    let _ = tx.send(Err(format!("等了 {minutes} 分钟没登录，再点一次「登录」")));
}

/// 控制台那页发来的：浏览器先问一声让不让（OPTIONS），再 POST 令牌。别的网页发来的、不是这一次的都不收
fn take_token(mut stream: TcpStream, origin: &str, state: &str) -> Option<Result<String, String>> {
    let got = read(&mut stream);
    let (head, body) = got.split_once("\r\n\r\n")?;
    let mut lines = head.lines();
    let mut first = lines.next()?.split_whitespace();
    let (method, query) = (first.next()?, first.next()?.split_once('?').map_or("", |q| q.1));
    let field = |name: &str| lines.clone().filter_map(|l| l.split_once(':')).find(|l| l.0.eq_ignore_ascii_case(name)).map(|l| l.1.trim());
    let from = field("origin");
    let token = token(query, body);
    let (status, token) = match () {
        _ if from.is_some_and(|f| f != origin) => ("403 Forbidden", None),
        _ if method == "OPTIONS" => ("204 No Content", None),
        _ if pick(query, "state").as_deref() != Some(state) || token.is_none() => ("400 Bad Request", None),
        _ => ("200 OK", token),
    };
    let mut reply = format!("HTTP/1.1 {status}\r\nCache-Control: no-store\r\nVary: Origin, Access-Control-Request-Private-Network\r\nContent-Length: 0\r\nConnection: close\r\n");
    if from == Some(origin) {
        reply += &format!("Access-Control-Allow-Origin: {origin}\r\n");
        if method == "OPTIONS" {
            reply += "Access-Control-Allow-Methods: GET, POST, PUT, PATCH, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\n";
            if field("access-control-request-private-network") == Some("true") {
                reply += "Access-Control-Allow-Private-Network: true\r\n";
            }
        }
    }
    let _ = stream.write_all((reply + "\r\n").as_bytes());
    token.map(Ok)
}

/// 令牌写在地址里、JSON 里（外面可能套一层 data）、表单里都认
fn token(query: &str, body: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let names = ["access_token", "accessToken"];
    let json = || [&json, &json["data"]].into_iter().flat_map(|v| names.map(|n| v[n].as_str().map(str::to_string))).flatten().next();
    let found = names.iter().find_map(|n| pick(query, n)).or_else(json).or_else(|| names.iter().find_map(|n| pick(body, n)))?;
    Some(found.trim().to_string()).filter(|t| !t.is_empty())
}

/// 「a=1&b=2」里的一个
fn pick(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')).map(decode).filter(|v| !v.is_empty())
}

/// 收一个请求：头收全了，正文也收够它说的那么长
fn read(stream: &mut TcpStream) -> String {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let (mut got, mut part) = (Vec::new(), [0u8; 4096]);
    let whole = |got: &[u8]| {
        let end = got.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
        let head = String::from_utf8_lossy(&got[..end]).to_lowercase();
        let long = head.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok()).unwrap_or(0);
        Some(got.len() >= end + long)
    };
    while whole(&got) != Some(true) && got.len() < 64 * 1024 {
        match stream.read(&mut part) {
            Ok(n) if n > 0 => got.extend_from_slice(&part[..n]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&got).into_owned()
}

/// 回一页话；不是跳回来的（浏览器要图标之类）回 None
fn answer(mut stream: TcpStream) -> Option<Back> {
    let back = parse(&read(&mut stream));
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
    let get = |key: &str| pick(query, key);
    match (get("state"), get("code"), get("error_description").or(get("error"))) {
        (Some(state), Some(code), None) => Some(Ok((state, code))),
        (_, _, Some(why)) => Some(Err(format!("没登录成：{why}"))),
        _ => None,
    }
}

fn decode(text: &str) -> String {
    String::from_utf8_lossy(&unhex(text.replace('+', " ").as_bytes())).into_owned()
}

/// 网址里写成 %E5 的变回来
pub fn unhex(bytes: &[u8]) -> Vec<u8> {
    let (mut out, mut i) = (Vec::new(), 0);
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok().and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    out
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

    #[test]
    fn takes_the_token_from_the_console_only() {
        let origin = "https://bailian.console.aliyun.com";
        let (page, rx) = console(origin).unwrap();
        // https://…/console-login?notice=127.0.0.1:端口?state=…
        let (at, state) = page.strip_prefix(&format!("{origin}/console-login?notice=")).unwrap().split_once("?state=").unwrap();
        let ask = |method: &str, path: &str, more: &str, body: &str| {
            let mut s = TcpStream::connect(at).unwrap();
            write!(s, "{method} {path} HTTP/1.1\r\nHost: x\r\n{more}Content-Length: {}\r\n\r\n", body.len()).unwrap();
            // 正文晚一点到也等得到
            std::thread::sleep(Duration::from_millis(20));
            s.write_all(body.as_bytes()).unwrap();
            let mut page = String::new();
            s.read_to_string(&mut page).unwrap();
            page
        };
        let (path, from) = (format!("/?state={state}"), format!("Origin: {origin}\r\n"));
        let said = r#"{"data":{"access_token":" t-1 "}}"#;
        assert!(ask("POST", &path, "Origin: https://evil.example\r\n", said).starts_with("HTTP/1.1 403"));
        assert!(ask("POST", "/?state=x", &from, said).starts_with("HTTP/1.1 400"));
        assert!(ask("POST", &path, &from, "{}").starts_with("HTTP/1.1 400"));
        let may = ask("OPTIONS", &path, &format!("{from}Access-Control-Request-Private-Network: true\r\n"), "");
        assert!(may.starts_with("HTTP/1.1 204") && may.contains(&format!("Access-Control-Allow-Origin: {origin}\r\n")) && may.contains("Allow-Private-Network: true"), "{may}");
        assert!(rx.try_recv().is_err());
        assert!(ask("POST", &path, &from, said).starts_with("HTTP/1.1 200"));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Ok("t-1".into()));
        assert_eq!((token("accessToken=a%2Bb", ""), token("", "access_token=c"), token("", "x")), (Some("a+b".into()), Some("c".into()), None));
    }
}
