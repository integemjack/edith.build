//! EDITH 桌面端技术验证。
//! 第 0 步：winit + wgpu + glyphon 画中文长对话、拼音输入框、Agent 树 2D / 3D（--replay 打开回放面板）。
//! 第 1 步：只接 EDITH——经 edith-friday 网关（说 qt/docs/REMOTE.md 的协议）：本机起 edith-friday --attach，
//! 或经 ssh 跑那台的 ~/.edith/bin/edith-friday --attach；不接 Friday 的 friday-server；
//! 左边会话列表，中间打开的会话（按消息增量更新、后台排版），可以新建、发话、看流式回复。
//! 不动时不重画；--bench 跑脚本量帧耗时，--shot 截图。

mod agents;
mod chat;
mod composer;
mod gfx;
mod proto;
mod remote;
mod scene3d;
mod shaper;
mod text;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use agents::{Overview3d, Replay, Timeline2d};
use chat::Chat;
use composer::Composer;
use gfx::{rgba, Gpu, Quad, QuadRenderer, NO_CLIP};
use proto::{Conn, Incoming};
use remote::{Conv, Summary};
use scene3d::Scene3d;
use shaper::Shaper;
use text::{Src, TextSys};

const BG: u32 = 0x16171A;
const SIDE: u32 = 0x1B1D21;
const PANEL: u32 = 0x1E2024;
const SIDEBAR_W: f32 = 256.0;
const ROW_H: f32 = 54.0;
const HEADER_H: f32 = 46.0;
const WAIT_MS: u64 = 8;

#[derive(Debug, Clone, Copy)]
enum UserEvent {
    Wake,
}

#[derive(Clone, Default)]
struct Opts {
    bench: Option<String>,
    frames: usize,
    shot: Option<String>,
    shot_after: usize,
    quit_after: Option<f32>,
    width: f64,
    height: f64,
    // 连接
    ssh: Option<String>,
    remote_cmd: String,
    attach: String,
    home: String,
    edith_bin: String,
    open: Option<String>,
    send: Option<String>,
    at: Option<f32>,
    // 回放面板（第 0 步的 Agent 树）
    replay: bool,
    data: String,
    panel3d: bool,
    session: usize,
    t: Option<f32>,
}

fn opts() -> Opts {
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut o = Opts {
        frames: 600,
        shot_after: 30,
        width: 1440.0,
        height: 900.0,
        remote_cmd: r#"exec "$HOME/.edith/bin/edith-friday" --attach"#.into(), // Friday 连远程 EDITH 时装的位置（RemoteEdith.swift）
        attach: "/Volumes/My Disk/edith.tools/tools/friday/target/release/edith-friday".into(),
        home: cwd.join("data/edith-home").to_string_lossy().into(),
        edith_bin: "/Volumes/My Disk/edith/target/release/edith".into(),
        data: "data/sessions.json".into(),
        ..Default::default()
    };
    let a: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < a.len() {
        let v = a.get(i + 1).cloned().unwrap_or_default();
        let mut took = true;
        match a[i].as_str() {
            "--bench" => o.bench = Some(v),
            "--frames" => o.frames = v.parse().unwrap_or(600),
            "--shot" => o.shot = Some(v),
            "--shot-after" => o.shot_after = v.parse().unwrap_or(30),
            "--quit-after" => o.quit_after = v.parse().ok(),
            "--size" => {
                let mut p = v.split('x');
                o.width = p.next().and_then(|x| x.parse().ok()).unwrap_or(1440.0);
                o.height = p.next().and_then(|x| x.parse().ok()).unwrap_or(900.0);
            }
            "--ssh" => o.ssh = Some(v),
            "--remote-cmd" => o.remote_cmd = v,
            "--attach" => o.attach = v,
            "--home" => o.home = v,
            "--open" => o.open = Some(v),
            "--send" => o.send = Some(v),
            "--at" => o.at = v.parse().ok(),
            "--data" => o.data = v,
            "--panel" => o.panel3d = v == "3d",
            "--session" => o.session = v.parse().unwrap_or(0),
            "--t" => o.t = v.parse().ok(),
            "--replay" => {
                o.replay = true;
                took = false;
            }
            _ => took = false,
        }
        i += if took { 2 } else { 1 };
    }
    o
}

#[derive(Default)]
struct Stats {
    cpu: Vec<f64>,
    frame: Vec<f64>,
    layout: Vec<f64>,
    interval: Vec<f64>,
    waiting_frames: usize,
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    s[((s.len() - 1) as f64 * p).round() as usize]
}

fn fmt_t(t: f32) -> String {
    let t = t.max(0.0) as u32;
    format!("{}:{:02}", t / 60, t % 60)
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Panel2d,
    Panel3d,
    Play,
    Speed,
    Session,
    New,
    Row(usize),
}

enum Req {
    Hello,
    Subscribe { id: String, t: Instant },
    Create { id: String, text: String },
    Submit,
    Other,
}

/// 打开一段会话的计时（--bench open）
#[derive(Default, Clone, Copy)]
struct OpenTiming {
    req: Option<Instant>,
    reply_ms: f64,
    build_ms: f64,
    full_ms: Option<f64>,
}

struct Panel {
    replay: Replay,
    tl: Timeline2d,
    ov: Overview3d,
    scene: Scene3d,
    panel3d: bool,
    view_rect: [f32; 4],
}

struct State {
    window: Arc<Window>,
    gpu: Gpu,
    quads: QuadRenderer,
    text: TextSys,
    shaper: Shaper,
    chat: Chat,
    composer: Composer,
    panel: Option<Panel>,
    mods: ModifiersState,
    mouse: (f32, f32),
    hits: Vec<([f32; 4], Hit)>,
    stats: Stats,
    frame_no: usize,
    last: Instant,
    started: Instant,
    bench_frames: usize,
    chat_rect: [f32; 4],
    side_scroll: f32,
    // 协议
    conn: Option<Conn>,
    pending: HashMap<u64, Req>,
    status: String,
    server: String,
    summaries: Vec<Summary>,
    generating: HashSet<String>,
    current: Option<String>,
    conv: Option<Conv>,
    blank: Option<String>,
    opened: OpenTiming,
    events: usize,
    message_events: usize,
    sent_at: Option<Instant>,
    stream_done_frames: usize,
    bench_ready: bool,
    dbg_poll_ms: f64,
    dbg_prep_ms: f64,
    dbg_text_ms: f64,
}

struct App {
    o: Opts,
    proxy: EventLoopProxy<UserEvent>,
    st: Option<State>,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

impl State {
    fn scale(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    fn logical(&self) -> (f32, f32) {
        let s = self.scale();
        (self.gpu.config.width as f32 / s, self.gpu.config.height as f32 / s)
    }

    // ---------------- 协议 ----------------

    fn connect(&mut self, o: &Opts, proxy: &EventLoopProxy<UserEvent>) {
        let p = proxy.clone();
        let wake = move || {
            let _ = p.send_event(UserEvent::Wake);
        };
        let r = match &o.ssh {
            Some(host) => {
                let args = vec!["-T".into(), "-o".into(), "BatchMode=yes".into(), "-o".into(), "ServerAliveInterval=15".into(), host.clone(), o.remote_cmd.clone()];
                Conn::spawn("ssh", &args, &[], format!("ssh {host}"), wake)
            }
            None => {
                let work = std::path::Path::new(&o.home).parent().map(|p| p.join("work")).unwrap_or_default();
                let envs = vec![
                    ("EDITH_HOME".to_string(), o.home.clone()),
                    ("EDITH_BIN".to_string(), o.edith_bin.clone()),
                    ("EDITH_FRIDAY_HUB".to_string(), "off".to_string()),
                    ("EDITH_FRIDAY_DIRECTORY".to_string(), work.to_string_lossy().to_string()),
                ];
                Conn::spawn(&o.attach, &["--attach".to_string()], &envs, "本机 EDITH".into(), wake)
            }
        };
        match r {
            Ok(mut c) => {
                let id = c.request(
                    "hello",
                    json!({"protocol": 1, "client": {"name": "EDITH", "version": env!("CARGO_PKG_VERSION"), "platform": std::env::consts::OS, "kind": "desktop"}, "features": []}),
                );
                self.pending.insert(id, Req::Hello);
                self.status = format!("正在连 {}…", c.label);
                self.conn = Some(c);
            }
            Err(e) => self.status = format!("连不上：{e}"),
        }
    }

    fn request(&mut self, method: &str, params: Value, req: Req) {
        if let Some(c) = self.conn.as_mut() {
            let id = c.request(method, params);
            self.pending.insert(id, req);
        }
    }

    /// 把收到的都处理掉
    fn poll(&mut self, o: &Opts) {
        let mut got = Vec::new();
        if let Some(c) = &self.conn {
            while let Ok(m) = c.rx.try_recv() {
                got.push(m);
            }
        }
        for m in got {
            match m {
                Incoming::Reply { id, result } => {
                    let req = self.pending.remove(&id).unwrap_or(Req::Other);
                    self.on_reply(req, result, o);
                }
                Incoming::Event { method, params } => {
                    self.events += 1;
                    let t = Instant::now();
                    self.on_event(&method, &params);
                    let ms = t.elapsed().as_secs_f64() * 1000.0;
                    if ms > 2.0 && std::env::var("EDITH_DEBUGCHAT").is_ok() {
                        eprintln!("事件 {method} 处理 {ms:.1} ms");
                    }
                }
                Incoming::Closed(why) => {
                    self.status = why;
                    self.conn = None;
                }
            }
        }
    }

    fn on_reply(&mut self, req: Req, result: Result<Value, (i64, String)>, o: &Opts) {
        let r = match result {
            Ok(r) => r,
            Err((code, msg)) => {
                self.status = format!("出错（{code}）：{msg}");
                return;
            }
        };
        match req {
            Req::Hello => {
                let s = &r["server"];
                // 只接 EDITH（经 edith-friday 网关）：不是 EDITH 的服务端（Friday 的 friday-server）不连
                let Some(edith) = s["edith"].as_str() else {
                    self.status = format!("连上的不是 EDITH（{} {}），这个客户端只接 EDITH", s["name"].as_str().unwrap_or("服务端"), s["version"].as_str().unwrap_or(""));
                    self.conn = None;
                    return;
                };
                self.server = format!("EDITH {edith} · {}@{}", s["user"].as_str().unwrap_or(""), s["hostname"].as_str().unwrap_or(""));
                self.status = String::new();
                self.summaries = remote::summaries(&r["state"]["summaries"]);
                self.set_runner(&r["state"]["runner"]);
                let pick = match &o.open {
                    Some(q) => self.summaries.iter().find(|s| s.title.contains(q.as_str())).map(|s| s.id.clone()),
                    None if o.bench.is_some() => self.summaries.first().map(|s| s.id.clone()),
                    None => None,
                };
                match pick {
                    Some(id) => self.open(&id),
                    None if o.bench.is_none() => {
                        if let Some(t) = o.send.clone() {
                            self.send(t); // 没指定会话：开新对话发
                        }
                    }
                    None => {}
                }
            }
            Req::Subscribe { id, t } => {
                if self.current.as_deref().is_some_and(|c| same(c, &id)) {
                    let t1 = Instant::now();
                    self.opened.reply_ms = (t1 - t).as_secs_f64() * 1000.0;
                    self.conv = Some(Conv::from_json(&r["conversation"]));
                    self.chat.clear();
                    self.sync_chat(None);
                    self.opened.build_ms = t1.elapsed().as_secs_f64() * 1000.0;
                }
            }
            Req::Create { id, text } => {
                self.blank = None;
                self.request("conversation.subscribe", json!({"id": id}), Req::Subscribe { id: id.clone(), t: Instant::now() });
                self.request("runner.submit", json!({"conversationID": id, "text": text, "attachments": []}), Req::Submit);
            }
            Req::Submit | Req::Other => {}
        }
    }

    fn set_runner(&mut self, r: &Value) {
        let was = self.is_generating();
        self.generating = r["generating"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if was && !self.is_generating() {
            self.chat.settle();
        }
    }

    fn on_event(&mut self, method: &str, p: &Value) {
        match method {
            "summaries" => self.summaries = remote::summaries(&p["summaries"]),
            "runner" => self.set_runner(p),
            "conversation" => {
                let c = &p["conversation"];
                let id = c["id"].as_str().unwrap_or("");
                if self.current.as_deref().is_some_and(|cur| same(cur, id)) {
                    let changed = match self.conv.as_mut() {
                        Some(conv) => conv.replace(c),
                        None => {
                            self.conv = Some(Conv::from_json(c));
                            HashSet::new()
                        }
                    };
                    self.sync_chat(Some(&changed));
                }
            }
            "message" => {
                self.message_events += 1;
                let cid = p["conversationID"].as_str().unwrap_or("");
                if !self.current.as_deref().is_some_and(|cur| same(cur, cid)) {
                    return;
                }
                let m = &p["message"];
                let Some(conv) = self.conv.as_mut() else { return };
                let fresh = conv.set_message(m);
                let mid = m["id"].as_str().unwrap_or("").to_string();
                if std::env::var("EDITH_DEBUGCHAT").is_ok() {
                    eprintln!("message {} fresh={} found={:?} msgs={} path_len={} gen={}", &mid[..8], fresh, self.chat.find_msg(&mid), self.chat.msg_count(), conv.path().len(), self.generating.len());
                }
                if fresh {
                    let mut ch = HashSet::new();
                    ch.insert(mid);
                    self.sync_chat(Some(&ch));
                } else if let Some(i) = self.chat.find_msg(&mid) {
                    let live = self.is_generating();
                    self.chat.update_message(i, remote::view(m), live);
                }
            }
            _ => {}
        }
    }

    fn is_generating(&self) -> bool {
        self.current.as_ref().is_some_and(|c| self.generating.iter().any(|g| same(g, c)))
    }

    /// 让对话和会话的当前分支一致：共同的开头只换内容变了的，后面的去掉重建
    fn sync_chat(&mut self, changed: Option<&HashSet<String>>) {
        let Some(conv) = self.conv.as_ref() else { return };
        let path = conv.path();
        let live = self.is_generating();
        let have: Vec<String> = self.chat.msg_ids().iter().map(|s| s.to_string()).collect();
        let p = have.iter().zip(path.iter()).take_while(|(a, b)| same(a, b)).count();
        for (i, id) in path.iter().enumerate().take(p) {
            if changed.is_none_or(|c| c.contains(id)) {
                let v = remote::view(&conv.nodes[id]);
                self.chat.update_message(i, v, live && i + 1 == path.len());
            }
        }
        self.chat.truncate_messages(p);
        for (i, id) in path.iter().enumerate().skip(p) {
            let v = remote::view(&conv.nodes[id]);
            self.chat.push_message(v, live && i + 1 == path.len());
        }
    }

    fn leave_current(&mut self) {
        if let Some(old) = self.current.take() {
            if self.blank.as_deref() != Some(old.as_str()) {
                self.request("conversation.unsubscribe", json!({"id": old}), Req::Other);
            }
        }
        self.blank = None;
        self.chat.clear();
        self.conv = None;
    }

    fn open(&mut self, id: &str) {
        self.leave_current();
        self.current = Some(id.to_string());
        let t = Instant::now();
        self.opened = OpenTiming { req: Some(t), ..Default::default() };
        self.request("conversation.subscribe", json!({"id": id}), Req::Subscribe { id: id.to_string(), t });
    }

    fn new_conversation(&mut self) {
        self.leave_current();
        let id = proto::new_id();
        self.conv = Some(Conv::from_json(&json!({"id": id, "nodes": []})));
        self.current = Some(id.clone());
        self.blank = Some(id);
    }

    fn send(&mut self, text: String) {
        if text.trim().is_empty() || self.conn.is_none() {
            return;
        }
        if self.current.is_none() {
            self.new_conversation();
        }
        let id = self.current.clone().unwrap();
        self.chat.at_bottom = true;
        self.sent_at = Some(Instant::now());
        if self.blank.as_deref() == Some(id.as_str()) {
            self.request("conversation.create", json!({"id": id}), Req::Create { id: id.clone(), text });
        } else {
            self.request("runner.submit", json!({"conversationID": id, "text": text, "attachments": []}), Req::Submit);
        }
    }

    // ---------------- 界面 ----------------

    fn composer_rect(&self) -> [f32; 4] {
        let c = self.chat_rect;
        let w = (c[2] - 48.0).min(760.0);
        let h = (self.composer.lines_h.min(chat::LINE * 8.0) + 24.0).max(48.0);
        [c[0] + (c[2] - w) / 2.0, c[1] + c[3] - h - 16.0, w, h]
    }

    fn update_ime_area(&self) {
        let r = self.composer_rect();
        let (x, y) = (r[0] + 16.0 + self.composer.caret.0, r[1] + 12.0 + self.composer.caret.1);
        self.window.set_ime_cursor_area(LogicalPosition::new(x as f64, y as f64), LogicalSize::new(2.0, chat::LINE as f64));
    }

    fn relayout_composer(&mut self) {
        let w = self.composer_rect()[2] - 32.0;
        self.composer.layout(&mut self.text.fs, w);
        self.update_ime_area();
    }

    fn bench_step(&mut self, kind: &str, o: &Opts) {
        if !self.bench_ready {
            return;
        }
        let f = self.bench_frames;
        match kind {
            "scroll" | "scrollslow" => {
                if f == 0 {
                    self.chat.scroll_to_fraction(0.0);
                    self.chat.at_bottom = false;
                } else if kind == "scroll" {
                    self.chat.scroll_by(self.chat_rect[3] * 0.33); // 约 1.7 万像素/秒
                } else {
                    self.chat.scroll_by(40.0); // 约 2400 像素/秒，正常滑动
                }
            }
            "jump" => {
                let fr = (f as f32 * 0.618_034) % 1.0;
                self.chat.scroll_to_fraction(fr);
            }
            "stream" if f == 0 => {
                let t = o.send.clone().unwrap_or_else(|| "长：把这一篇从头再讲一遍".into());
                self.send(t);
            }
            _ => {}
        }
        if kind != "resize" {
            self.bench_frames += 1;
        }
    }

    fn draw_sidebar(&mut self, h: f32, quads: &mut Vec<Quad>) {
        let clip = [0.0, 0.0, SIDEBAR_W, h];
        quads.push(Quad::new(0.0, 0.0, SIDEBAR_W, h, rgba(SIDE, 1.0), 0.0, NO_CLIP));
        quads.push(Quad::new(SIDEBAR_W - 1.0, 0.0, 1.0, h, rgba(0x2C2F35, 1.0), 0.0, NO_CLIP));
        let (k, _, lh) = self.text.label("EDITH", 15.0, true, None);
        self.text.push(Src::Label(k), 16.0, (HEADER_H - lh) / 2.0, clip, 0xE9E6DF);
        let (k, lw, lh) = self.text.label("新对话", 13.0, false, None);
        let r = [SIDEBAR_W - lw - 36.0, 9.0, lw + 22.0, 28.0];
        quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(0x2A2D33, 1.0), 6.0, clip));
        self.text.push(Src::Label(k), r[0] + 11.0, r[1] + (28.0 - lh) / 2.0, clip, 0xCFCCC5);
        self.hits.push((r, Hit::New));
        // 列表
        let top = HEADER_H + 4.0;
        let bottom = h - 36.0;
        let list = [0.0, top, SIDEBAR_W, bottom];
        let max_scroll = (self.summaries.len() as f32 * ROW_H - (bottom - top)).max(0.0);
        self.side_scroll = self.side_scroll.clamp(0.0, max_scroll);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let first = (self.side_scroll / ROW_H).floor() as usize;
        let rows = ((bottom - top) / ROW_H).ceil() as usize + 1;
        for i in first..(first + rows).min(self.summaries.len()) {
            let y = top + i as f32 * ROW_H - self.side_scroll;
            let s = self.summaries[i].clone();
            let sel = self.current.as_deref().is_some_and(|c| same(c, &s.id));
            if sel {
                quads.push(Quad::new(8.0, y + 2.0, SIDEBAR_W - 16.0, ROW_H - 4.0, rgba(0x2A2E35, 1.0), 10.0, list));
            }
            let busy = self.generating.iter().any(|g| same(g, &s.id));
            let tw = SIDEBAR_W - 36.0 - if busy { 14.0 } else { 0.0 };
            let (k, _, _) = self.text.label(&s.title, 13.5, sel, Some(tw));
            self.text.push(Src::Label(k), 18.0, y + 9.0, list, if sel { 0xF2EFE8 } else { 0xCFCCC5 });
            let sub = if s.dir.is_empty() { remote::ago(s.updated, now) } else { format!("{} · {}", s.dir, remote::ago(s.updated, now)) };
            let (k, _, _) = self.text.label(&sub, 11.5, false, Some(tw));
            self.text.push(Src::Label(k), 18.0, y + 30.0, list, 0x7A7E86);
            if busy {
                quads.push(Quad::new(SIDEBAR_W - 26.0, y + 15.0, 7.0, 7.0, rgba(0x5AA9FF, 1.0), 3.5, list));
            }
            self.hits.push(([8.0, y, SIDEBAR_W - 16.0, ROW_H], Hit::Row(i)));
        }
        // 底部：连接状态
        let line = if self.status.is_empty() { format!("● {}", self.server) } else { self.status.clone() };
        let (k, _, lh) = self.text.label(&line, 11.5, false, Some(SIDEBAR_W - 28.0));
        quads.push(Quad::new(0.0, h - 36.0, SIDEBAR_W - 1.0, 1.0, rgba(0x2C2F35, 1.0), 0.0, clip));
        let color = if self.conn.is_some() && self.status.is_empty() { 0x7FB98A } else { 0xD9A35B };
        self.text.push(Src::Label(k), 14.0, h - 18.0 - lh / 2.0, clip, color);
    }

    fn render(&mut self, o: &Opts) -> bool {
        let t_frame = Instant::now();
        let dt = (t_frame - self.last).as_secs_f32().min(0.1);
        if self.frame_no > 0 && (self.bench_ready || o.bench.is_none()) {
            self.stats.interval.push((t_frame - self.last).as_secs_f64() * 1000.0);
        }
        self.last = t_frame;
        let tp = Instant::now();
        self.poll(o);
        self.dbg_poll_ms = tp.elapsed().as_secs_f64() * 1000.0;
        if let Some(b) = o.bench.clone() {
            self.bench_step(&b, o);
        }
        if let Some(p) = self.panel.as_mut() {
            p.replay.tick(dt);
        }
        let scale = self.scale();
        let (w, h) = self.logical();
        let panel_w = if self.panel.is_some() { (w * 0.34).round() } else { 0.0 };
        let mut cw = w - SIDEBAR_W - panel_w;
        if o.bench.as_deref() == Some("resize") && self.bench_ready {
            cw = (cw * (0.75 + 0.25 * (self.bench_frames as f32 * 0.21).sin())).round();
            self.bench_frames += 1;
        }
        let cx = SIDEBAR_W;
        self.chat_rect = [cx, 0.0, cw, h];
        self.text.begin();
        let mut under: Vec<Quad> = Vec::new();
        let mut over: Vec<Quad> = Vec::new();
        self.hits.clear();

        // ---- 左：会话列表 ----
        self.draw_sidebar(h, &mut under);

        // ---- 中：对话 ----
        let title = self.conv.as_ref().map(|c| c.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| if self.current.is_some() { "新对话".into() } else { String::new() });
        if !title.is_empty() {
            let (k, _, lh) = self.text.label(&title, 15.0, true, Some(300.0));
            self.text.push(Src::Label(k), cx + 24.0, (HEADER_H - lh) / 2.0, NO_CLIP, 0xE9E6DF);
        }
        if self.is_generating() {
            let (k, lw, lh) = self.text.label("正在回复…", 12.5, false, None);
            self.text.push(Src::Label(k), cx + cw - lw - 24.0, (HEADER_H - lh) / 2.0, NO_CLIP, 0x5AA9FF);
        }
        under.push(Quad::new(cx, HEADER_H - 1.0, cw, 1.0, rgba(0x24272C, 1.0), 0.0, NO_CLIP));
        self.relayout_composer();
        let cr = self.composer_rect();
        let list = [cx, HEADER_H, cw, cr[1] - 6.0 - HEADER_H];
        // 后台排好的先换上
        while let Some(d) = self.shaper.try_recv() {
            self.chat.apply(d);
        }
        let t_layout = Instant::now();
        self.chat.stats.sync_shaped = 0;
        let mut placed = self.chat.layout(list, &mut self.text.fs, &self.shaper);
        let mut waited = 0.0;
        if !self.chat.waiting().is_empty() {
            // 看得见的还没排好：最多等一会儿，等到了就不画占位条
            let tw = Instant::now();
            let deadline = tw + Duration::from_millis(WAIT_MS);
            while !self.chat.waiting().is_empty() {
                match self.shaper.recv_until(deadline) {
                    Some(d) => {
                        self.chat.apply(d);
                    }
                    None => break,
                }
            }
            waited = tw.elapsed().as_secs_f64() * 1000.0;
            placed = self.chat.layout(list, &mut self.text.fs, &self.shaper);
        }
        if std::env::var("EDITH_DEBUGCHAT").is_ok() && self.frame_no % 30 == 0 {
            eprintln!("f{} at_bottom={} gen={} {}", self.frame_no, self.chat.at_bottom, self.is_generating(), self.chat.debug_tail(&placed));
        }
        self.chat.emit(&placed, list, &mut self.text, &mut under, t_layout);
        self.chat.stats.wait_ms = waited;
        self.chat.prefetch(&placed, &mut self.text.fs, &self.shaper);
        if self.chat.stats.waiting > 0 && self.bench_ready {
            self.stats.waiting_frames += 1;
        }
        if self.opened.full_ms.is_none() && self.conv.is_some() && self.opened.req.is_some() && self.chat.stats.waiting == 0 && self.chat.msg_count() > 0 {
            self.opened.full_ms = Some(self.opened.req.unwrap().elapsed().as_secs_f64() * 1000.0);
            self.bench_ready = true;
            if let Some(f) = o.at {
                self.chat.scroll_to_fraction(f);
                self.window.request_redraw();
            }
            if o.bench.is_none() {
                if let Some(t) = o.send.clone() {
                    self.send(t);
                }
            }
        }
        if self.current.is_none() && self.conn.is_some() && self.status.is_empty() {
            let (k, lw, _) = self.text.label("左边选一段会话，或者直接在下面说话开始新对话", 14.0, false, None);
            self.text.push(Src::Label(k), cx + (cw - lw) / 2.0, h * 0.42, NO_CLIP, 0x6B6F77);
        }
        under.push(Quad::new(cr[0], cr[1], cr[2], cr[3], rgba(0x24272C, 1.0), 16.0, NO_CLIP));
        let cclip = [cr[0], cr[1], cr[0] + cr[2], cr[1] + cr[3]];
        self.composer.draw(cr[0] + 16.0, cr[1] + 12.0, cclip, &mut self.text, &mut under, true);

        // ---- 右：Agent 树回放（--replay） ----
        let time = self.started.elapsed().as_secs_f32();
        let mut scene_u = None;
        if let Some(pn) = self.panel.as_mut() {
            let p = [cx + cw, 0.0, w - cx - cw, h];
            under.push(Quad::new(p[0], p[1], p[2], p[3], rgba(PANEL, 1.0), 0.0, NO_CLIP));
            under.push(Quad::new(p[0], p[1], 1.0, p[3], rgba(0x2C2F35, 1.0), 0.0, NO_CLIP));
            let hy = 10.0;
            let mut x = p[0] + 14.0;
            for (label, hit, on) in [("2D 缩放图", Hit::Panel2d, !pn.panel3d), ("3D 总览", Hit::Panel3d, pn.panel3d)] {
                let (k, lw, lh) = self.text.label(label, 13.0, on, None);
                let r = [x, hy, lw + 20.0, 28.0];
                under.push(Quad::new(r[0], r[1], r[2], r[3], rgba(if on { 0x2E3238 } else { PANEL }, 1.0), 6.0, NO_CLIP));
                self.text.push(Src::Label(k), x + 10.0, hy + (28.0 - lh) / 2.0, NO_CLIP, if on { 0xE9E6DF } else { 0x8D9098 });
                self.hits.push((r, hit));
                x += r[2] + 4.0;
            }
            let play = if pn.replay.playing { "暂停" } else { "播放" };
            let speed = format!("{}×", pn.replay.speed as u32);
            for (label, hit) in [(play, Hit::Play), (speed.as_str(), Hit::Speed)] {
                let (k, lw, lh) = self.text.label(label, 13.0, false, None);
                let r = [x + 8.0, hy, lw + 20.0, 28.0];
                under.push(Quad::new(r[0], r[1], r[2], r[3], rgba(0x26292E, 1.0), 6.0, NO_CLIP));
                self.text.push(Src::Label(k), r[0] + 10.0, hy + (28.0 - lh) / 2.0, NO_CLIP, 0xCFCCC5);
                self.hits.push((r, hit));
                x = r[0] + r[2] - 4.0;
            }
            {
                let s = pn.replay.s();
                let busy = s.agents.iter().filter(|a| !a.main && a.state(pn.replay.now) == agents::St::Run).count();
                let line = format!("{} · {}/{} · {} 个在跑", s.title, fmt_t(pn.replay.now), fmt_t(s.end), busy);
                let maxw = (p[0] + p[2] - x - 30.0).max(60.0);
                let (k, lw, lh) = self.text.label(&line, 12.0, false, Some(maxw));
                self.text.push(Src::Label(k), x + 18.0, hy + (28.0 - lh) / 2.0, NO_CLIP, 0x8D9098);
                self.hits.push(([x + 14.0, hy, lw + 8.0, 28.0], Hit::Session));
            }
            let view = [p[0] + 1.0, 48.0, p[2] - 1.0, p[3] - 48.0];
            pn.view_rect = view;
            let prog = (pn.replay.now / pn.replay.s().end).clamp(0.0, 1.0);
            under.push(Quad::new(view[0], view[1] - 2.0, view[2], 2.0, rgba(0x2C2F35, 1.0), 0.0, NO_CLIP));
            under.push(Quad::new(view[0], view[1] - 2.0, view[2] * prog, 2.0, rgba(0x5AA9FF, 1.0), 0.0, NO_CLIP));
            if pn.panel3d {
                let (u, inst) = pn.ov.frame(&pn.replay, view, scale, time, &mut self.text);
                scene_u = Some((u, inst, view));
                pn.ov.label_plates(&self.text, &mut over);
            } else {
                pn.tl.draw(view, &pn.replay, &mut self.text, &mut under);
            }
        }

        // ---- 性能读数 ----
        let n = self.stats.cpu.len();
        let recent = &self.stats.cpu[n.saturating_sub(120)..];
        let cs = self.chat.stats;
        let hud = format!(
            "CPU {:.1} ms（p95 {:.1}）· 排版 {:.2} ms · 等 {:.1} ms · 占位 {} · 后台排 {}（队列 {}）· {} 段 · {:.2}M 字",
            recent.last().copied().unwrap_or(0.0),
            pct(recent, 0.95),
            cs.layout_ms,
            cs.wait_ms,
            cs.waiting,
            self.shaper.shaped,
            self.shaper.queued(),
            self.chat.segs.len(),
            self.chat.total_chars() as f64 / 1e6
        );
        let (k, lw, lh) = self.text.label(&hud, 11.0, false, None);
        let right = if self.is_generating() { 110.0 } else { 20.0 };
        let (hx, hy2) = (cx + cw - lw - right, (HEADER_H - lh) / 2.0);
        if hx > cx + 340.0 {
            self.text.push(Src::Label(k), hx, hy2, NO_CLIP, 0x5F636B);
        }

        let under_n = under.len();
        under.extend_from_slice(&over);
        self.quads.upload(&self.gpu.device, &self.gpu.queue, [w, h], scale, &under);
        if let (Some((u, inst, _)), Some(pn)) = (&scene_u, self.panel.as_mut()) {
            pn.scene.update(&self.gpu.device, &self.gpu.queue, u, inst);
        }
        let t_prep = Instant::now();
        {
            let chat = &self.chat;
            let composer = &self.composer;
            let res = (self.gpu.config.width, self.gpu.config.height);
            self.text.prepare(&self.gpu.device, &self.gpu.queue, res, scale, |s| match s {
                Src::Seg(i) => chat.segs.get(i).map(|x| &x.buffer),
                Src::Composer => Some(&composer.buffer),
                Src::Label(_) => None,
            });
        }
        self.dbg_prep_ms = t_frame.elapsed().as_secs_f64() * 1000.0;
        self.dbg_text_ms = t_prep.elapsed().as_secs_f64() * 1000.0;
        let t_acq = Instant::now();
        let frame = match self.gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                let (fw, fh) = (self.gpu.config.width, self.gpu.config.height);
                self.gpu.resize(fw, fh);
                return true;
            }
            _ => return true,
        };
        let acquire = t_acq.elapsed().as_secs_f64() * 1000.0;
        let view_tex = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        {
            let bg = rgba(BG, 1.0);
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_tex,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: bg[0] as f64, g: bg[1] as f64, b: bg[2] as f64, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.quads.draw(&mut pass, 0..under_n);
            if let (Some((_, _, view)), Some(pn)) = (&scene_u, self.panel.as_ref()) {
                let (fw, fh) = (self.gpu.config.width, self.gpu.config.height);
                let vx = (view[0] * scale).max(0.0);
                let vy = (view[1] * scale).max(0.0);
                let vw = (view[2] * scale).min(fw as f32 - vx).max(1.0);
                let vh = (view[3] * scale).min(fh as f32 - vy).max(1.0);
                pass.set_viewport(vx, vy, vw, vh, 0.0, 1.0);
                pass.set_scissor_rect(vx as u32, vy as u32, vw as u32, vh as u32);
                pn.scene.draw(&mut pass);
                pass.set_viewport(0.0, 0.0, fw as f32, fh as f32, 0.0, 1.0);
                pass.set_scissor_rect(0, 0, fw, fh);
            }
            self.quads.draw(&mut pass, under_n..self.quads.count);
            self.text.render(&mut pass);
        }
        self.gpu.queue.submit(Some(enc.finish()));
        let total = t_frame.elapsed().as_secs_f64() * 1000.0 - acquire;
        if total - waited > 12.0 && std::env::var("EDITH_DEBUGCHAT").is_ok() {
            eprintln!(
                "慢帧 f{} {:.1} ms：轮询+事件 {:.1}，排版 {:.1}（同步排 {} 段），等 {:.1}，提交前 {:.1}（其中文字准备 {:.1}）",
                self.frame_no,
                total - waited,
                self.dbg_poll_ms,
                self.chat.stats.layout_ms,
                self.chat.stats.sync_shaped,
                waited,
                self.dbg_prep_ms,
                self.dbg_text_ms
            );
        }
        if self.bench_ready || o.bench.is_none() {
            self.stats.cpu.push(total - waited);
            self.stats.frame.push(total);
            self.stats.layout.push(self.chat.stats.layout_ms);
        }
        self.frame_no += 1;
        let mut quit = false;
        if let Some(secs) = o.quit_after {
            if self.started.elapsed().as_secs_f32() >= secs {
                if let Some(path) = &o.shot {
                    gfx::capture(&self.gpu, &frame.texture, path);
                }
                println!("输入框：{:?}　组字：{:?}", self.composer.text, self.composer.preedit);
                quit = true;
            }
        } else if let Some(path) = &o.shot {
            if self.frame_no == o.shot_after && self.gpu.can_capture {
                gfx::capture(&self.gpu, &frame.texture, path);
                quit = o.bench.is_none();
            }
        }
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        self.text.trim();
        if let Some(b) = o.bench.as_deref() {
            if self.bench_done(b, o) {
                self.report(o);
                quit = true;
            }
        }
        !quit
    }

    fn bench_done(&mut self, b: &str, o: &Opts) -> bool {
        match b {
            "open" => self.opened.full_ms.is_some(),
            "stream" => {
                if self.bench_frames > 1 && self.sent_at.is_some() && !self.is_generating() && self.message_events > 0 {
                    self.stream_done_frames += 1;
                }
                self.stream_done_frames > 30 || self.bench_frames >= o.frames * 10
            }
            _ => self.bench_frames >= o.frames,
        }
    }

    fn report(&self, o: &Opts) {
        let s = &self.stats;
        let skip = 3.min(s.cpu.len());
        let cpu = &s.cpu[skip..];
        let fr = &s.frame[skip..];
        let lay = &s.layout[skip..];
        let iv = &s.interval[skip.min(s.interval.len())..];
        println!(
            "{{\"bench\":\"{}\",\"open_reply_ms\":{:.0},\"open_build_ms\":{:.1},\"open_full_ms\":{:.0},\"frames\":{},\"cpu_p50\":{:.2},\"cpu_p95\":{:.2},\"cpu_max\":{:.2},\"frame_p95\":{:.2},\"frame_max\":{:.2},\"layout_p95\":{:.2},\"interval_p50\":{:.2},\"interval_p95\":{:.2},\"over_16ms\":{},\"placeholder_frames\":{},\"bg_shaped\":{},\"bg_ms_avg\":{:.2},\"msgs\":{},\"segs\":{},\"chars\":{},\"events\":{},\"message_events\":{},\"in_kb\":{}}}",
            o.bench.as_deref().unwrap_or(""),
            self.opened.reply_ms,
            self.opened.build_ms,
            self.opened.full_ms.unwrap_or(-1.0),
            cpu.len(),
            pct(cpu, 0.5),
            pct(cpu, 0.95),
            pct(cpu, 1.0),
            pct(fr, 0.95),
            pct(fr, 1.0),
            pct(lay, 0.95),
            pct(iv, 0.5),
            pct(iv, 0.95),
            fr.iter().filter(|x| **x > 16.0).count(),
            s.waiting_frames,
            self.shaper.shaped,
            if self.shaper.shaped > 0 { self.shaper.shape_ms / self.shaper.shaped as f64 } else { 0.0 },
            self.chat.msg_count(),
            self.chat.segs.len(),
            self.chat.total_chars(),
            self.events,
            self.message_events,
            self.conn.as_ref().map(|c| c.bytes_in.load(std::sync::atomic::Ordering::Relaxed) / 1024).unwrap_or(0)
        );
    }

    fn needs_frames(&self, o: &Opts) -> bool {
        self.panel.as_ref().is_some_and(|p| p.replay.playing) || o.quit_after.is_some() || o.bench.is_some() || (o.shot.is_some() && self.frame_no < o.shot_after)
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.st.is_some() {
            return;
        }
        let t0 = Instant::now();
        let attrs = Window::default_attributes().with_title("EDITH").with_inner_size(LogicalSize::new(self.o.width, self.o.height));
        let window = Arc::new(el.create_window(attrs).expect("window"));
        window.set_ime_allowed(true);
        let gpu = pollster::block_on(Gpu::new(window.clone(), el.owned_display_handle()));
        eprintln!("GPU：{}（{:?}），能截图：{}", gpu.adapter_name, gpu.config.format, gpu.can_capture);
        let quads = QuadRenderer::new(&gpu.device, gpu.config.format);
        let mut text = TextSys::new(&gpu.device, &gpu.queue, gpu.config.format);
        let p = self.proxy.clone();
        let shaper = Shaper::new(&text.fs, move || {
            let _ = p.send_event(UserEvent::Wake);
        });
        let composer = Composer::new(&mut text.fs);
        let panel = if self.o.replay {
            let mut scene = Scene3d::new(&gpu.device, gpu.config.format);
            let sessions = agents::load(&self.o.data);
            let mut replay = Replay { sessions, cur: self.o.session, now: 0.0, playing: true, speed: 30.0, sel: 0, follow: true };
            replay.cur %= replay.sessions.len();
            let mut ov = Overview3d::new();
            let statics = ov.setup(&replay.sessions[replay.cur]);
            scene.set_statics(&gpu.device, &gpu.queue, &statics);
            let mut tl = Timeline2d::new();
            tl.reset(self.o.width as f32 * 0.34, replay.s().end);
            if let Some(t) = self.o.t {
                replay.now = replay.s().end * t;
                replay.playing = false;
            }
            Some(Panel { replay, tl, ov, scene, panel3d: self.o.panel3d, view_rect: [0.0; 4] })
        } else {
            None
        };
        let mut st = State {
            window,
            gpu,
            quads,
            text,
            shaper,
            chat: Chat::new(),
            composer,
            panel,
            mods: ModifiersState::empty(),
            mouse: (0.0, 0.0),
            hits: Vec::new(),
            stats: Stats::default(),
            frame_no: 0,
            last: Instant::now(),
            started: Instant::now(),
            bench_frames: 0,
            chat_rect: [0.0; 4],
            side_scroll: 0.0,
            conn: None,
            pending: HashMap::new(),
            status: String::new(),
            server: String::new(),
            summaries: Vec::new(),
            generating: HashSet::new(),
            current: None,
            conv: None,
            blank: None,
            opened: OpenTiming::default(),
            events: 0,
            message_events: 0,
            sent_at: None,
            stream_done_frames: 0,
            bench_ready: false,
            dbg_poll_ms: 0.0,
            dbg_prep_ms: 0.0,
            dbg_text_ms: 0.0,
        };
        st.connect(&self.o, &self.proxy);
        eprintln!("启动到第一帧前：{:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
        st.window.request_redraw();
        self.st = Some(st);
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, _ev: UserEvent) {
        let o = self.o.clone();
        if let Some(st) = self.st.as_mut() {
            st.poll(&o);
            st.window.request_redraw();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, ev: WindowEvent) {
        let o = self.o.clone();
        let Some(st) = self.st.as_mut() else { return };
        let mut redraw = true;
        match ev {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) => st.gpu.resize(s.width, s.height),
            WindowEvent::RedrawRequested => {
                redraw = false;
                if !st.render(&o) {
                    el.exit();
                    return;
                }
                if st.needs_frames(&o) {
                    st.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                st.mods = m.state();
                redraw = false;
            }
            WindowEvent::CursorMoved { position, .. } => {
                let s = st.scale();
                let (x, y) = (position.x as f32 / s, position.y as f32 / s);
                let (dx, dy) = (x - st.mouse.0, y - st.mouse.1);
                st.mouse = (x, y);
                redraw = false;
                if let Some(pn) = st.panel.as_mut() {
                    if let Some(d) = pn.tl.drag.as_mut() {
                        if (x - d.0).abs() > 3.0 {
                            d.2 = true;
                            pn.replay.follow = false;
                            pn.tl.t0 = d.1 - (x - d.0) / pn.tl.pps;
                        }
                        redraw = true;
                    }
                    if let Some(d) = pn.ov.drag.as_mut() {
                        if (x - d.0).abs() + (y - d.1).abs() > 3.0 {
                            d.5 = true;
                        }
                        if d.6 {
                            pn.replay.follow = false;
                            pn.ov.tz += (dx - dy) * 0.12;
                        } else {
                            pn.ov.theta -= dx * 0.006;
                            pn.ov.phi = (pn.ov.phi - dy * 0.006).clamp(0.15, std::f32::consts::PI - 0.15);
                        }
                        redraw = true;
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let s = st.scale();
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x * 40.0, y * 40.0),
                    MouseScrollDelta::PixelDelta(p) => (p.x as f32 / s, p.y as f32 / s),
                };
                let (mx, my) = st.mouse;
                if mx < SIDEBAR_W {
                    st.side_scroll -= dy;
                } else if mx < st.chat_rect[0] + st.chat_rect[2] {
                    st.chat.scroll_by(-dy);
                } else if let Some(pn) = st.panel.as_mut() {
                    if my > pn.view_rect[1] {
                        if pn.panel3d {
                            pn.ov.dist = (pn.ov.dist * (-dy * 0.0025).exp()).clamp(10.0, 160.0);
                        } else {
                            pn.tl.wheel(&mut pn.replay, -dx, -dy, mx);
                        }
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let (mx, my) = st.mouse;
                match state {
                    ElementState::Pressed => {
                        let hit = st.hits.iter().rev().find(|(r, _)| mx >= r[0] && mx <= r[0] + r[2] && my >= r[1] && my <= r[1] + r[3]).map(|h| h.1);
                        match hit {
                            Some(Hit::New) => st.new_conversation(),
                            Some(Hit::Row(i)) => {
                                if let Some(id) = st.summaries.get(i).map(|s| s.id.clone()) {
                                    if !st.current.as_deref().is_some_and(|c| same(c, &id)) {
                                        st.open(&id);
                                    }
                                }
                            }
                            other => {
                                let shift = st.mods.shift_key();
                                if let Some(pn) = st.panel.as_mut() {
                                    let in_view = mx >= pn.view_rect[0] && my >= pn.view_rect[1];
                                    match other {
                                        Some(Hit::Panel2d) => pn.panel3d = false,
                                        Some(Hit::Panel3d) => pn.panel3d = true,
                                        Some(Hit::Play) => {
                                            if !pn.replay.playing && pn.replay.now >= pn.replay.s().end {
                                                pn.replay.now = 0.0;
                                            }
                                            pn.replay.playing = !pn.replay.playing;
                                        }
                                        Some(Hit::Speed) => pn.replay.speed = if pn.replay.speed >= 100.0 { 10.0 } else if pn.replay.speed >= 30.0 { 100.0 } else { 30.0 },
                                        Some(Hit::Session) => {
                                            pn.replay.cur = (pn.replay.cur + 1) % pn.replay.sessions.len();
                                            pn.replay.now = 0.0;
                                            pn.replay.sel = 0;
                                            pn.replay.follow = true;
                                            pn.replay.playing = true;
                                            let statics = pn.ov.setup(&pn.replay.sessions[pn.replay.cur]);
                                            pn.scene.set_statics(&st.gpu.device, &st.gpu.queue, &statics);
                                            pn.tl.reset(pn.view_rect[2], pn.replay.s().end);
                                        }
                                        None if in_view => {
                                            if pn.panel3d {
                                                pn.ov.drag = Some((mx, my, 0.0, 0.0, 0.0, false, button == MouseButton::Right || shift));
                                            } else {
                                                pn.tl.drag = Some((mx, pn.tl.t0, false));
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                    ElementState::Released => {
                        if let Some(pn) = st.panel.as_mut() {
                            if let Some(d) = pn.tl.drag.take() {
                                if !d.2 {
                                    if let Some(id) = pn.tl.lane_at(my) {
                                        pn.replay.sel = id;
                                    }
                                }
                            }
                            if let Some(d) = pn.ov.drag.take() {
                                if !d.5 {
                                    if let Some(id) = pn.ov.pick(mx, my) {
                                        pn.replay.sel = id;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            WindowEvent::Ime(ime) => {
                if std::env::var("EDITH_IME_LOG").is_ok() {
                    eprintln!("ime {ime:?}");
                }
                match ime {
                    Ime::Preedit(s, r) => st.composer.set_preedit(s, r),
                    Ime::Commit(s) => {
                        st.composer.set_preedit(String::new(), None);
                        st.composer.insert(&s);
                    }
                    Ime::Disabled => st.composer.set_preedit(String::new(), None),
                    Ime::Enabled => {}
                }
                st.relayout_composer();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                if std::env::var("EDITH_IME_LOG").is_ok() {
                    eprintln!("key {:?} text={:?}", event.logical_key, event.text);
                }
                let cmd = st.mods.super_key() || st.mods.control_key();
                match &event.logical_key {
                    Key::Named(NamedKey::Enter) => {
                        if st.mods.shift_key() {
                            st.composer.insert("\n");
                        } else {
                            let t = st.composer.take();
                            st.send(t);
                        }
                    }
                    Key::Named(NamedKey::Backspace) => st.composer.backspace(),
                    Key::Named(NamedKey::Delete) => st.composer.delete(),
                    Key::Named(NamedKey::ArrowLeft) => st.composer.left(),
                    Key::Named(NamedKey::ArrowRight) => st.composer.right(),
                    Key::Named(NamedKey::Home) => st.composer.home(),
                    Key::Named(NamedKey::End) => st.composer.end(),
                    Key::Character(c) if cmd => match c.as_str() {
                        "v" => {
                            if let Ok(t) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                                st.composer.insert(&t);
                            }
                        }
                        "n" => st.new_conversation(),
                        "q" => el.exit(),
                        _ => {}
                    },
                    _ => {
                        if let Some(t) = &event.text {
                            if !cmd && t.chars().all(|c| !c.is_control()) {
                                st.composer.insert(t);
                            }
                        }
                    }
                }
                st.relayout_composer();
            }
            _ => redraw = false,
        }
        if redraw {
            st.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        el.set_control_flow(ControlFlow::Wait);
    }
}

fn main() {
    let o = opts();
    let el = EventLoop::<UserEvent>::with_user_event().build().expect("event loop");
    el.set_control_flow(ControlFlow::Wait);
    let proxy = el.create_proxy();
    let mut app = App { o, proxy, st: None };
    el.run_app(&mut app).expect("run");
}
