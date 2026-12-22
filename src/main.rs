//! EDITH 桌面端技术验证。
//! 第 0 步：winit + wgpu + glyphon 画中文长对话、拼音输入框、Agent 树 2D / 3D（--replay 打开回放面板）。
//! 第 1 步：直接连 EDITH 的大脑——本机 `edith attach --stdio 目录`，远程前面加上 ssh（proto.rs、brain.rs）；
//! 一个窗口 = 一个目录 = 一个大脑。左边会话列表，中间打开的会话（增量更新、后台排版），可以新建、发话、停下、批准。
//! 不动时不重画；--bench 跑脚本量帧耗时，--shot 截图。

mod agents;
mod brain;
mod chat;
mod composer;
mod gfx;
mod proto;
mod scene3d;
mod shaper;
mod text;

use std::sync::Arc;
use std::time::{Duration, Instant};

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
use brain::{Brain, Changed};
use proto::Conn;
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
    Reconnect,
}

#[derive(Clone, Default)]
struct Opts {
    bench: Option<String>,
    frames: usize,
    shot: Option<String>,
    shot_after: usize,
    quit_after: Option<f32>,
    /// 到第几秒在哪点一下：x,y,秒（测试用，和真的点击走同一个入口）
    click: Vec<(f64, f64, f32)>,
    width: f64,
    height: f64,
    // 连接
    dir: String,
    ssh: Option<String>,
    edith: Option<String>,
    home: Option<String>,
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
    let mut o = Opts {
        frames: 600,
        shot_after: 30,
        width: 1440.0,
        height: 900.0,
        dir: String::new(),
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
            "--click" => {
                let p: Vec<f64> = v.split(',').filter_map(|x| x.parse().ok()).collect();
                if let [x, y, t] = p[..] {
                    o.click.push((x, y, t as f32));
                }
            }
            "--size" => {
                let mut p = v.split('x');
                o.width = p.next().and_then(|x| x.parse().ok()).unwrap_or(1440.0);
                o.height = p.next().and_then(|x| x.parse().ok()).unwrap_or(900.0);
            }
            "--ssh" => o.ssh = Some(v),
            "--edith" => o.edith = Some(v),
            "--home" => o.home = Some(v),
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
            dir if !dir.starts_with('-') => {
                o.dir = dir.to_string();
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
    Stop,
    Answer(&'static str),
    Connect,
}

/// 打开一段会话的计时（--bench open）
#[derive(Default, Clone, Copy)]
struct OpenTiming {
    req: Option<Instant>,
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
    brain: Brain,
    retries: u32,
    picked: bool,
    opened: OpenTiming,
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

/// 给远程 shell 的一个词；开头的 ~/ 留给它展开
fn quoted(word: &str) -> String {
    let quote = |w: &str| format!("'{}'", w.replace('\'', r"'\''"));
    match word.strip_prefix("~/") {
        Some(rest) => format!("~/{}", quote(rest)),
        None if word == "~" => word.to_string(),
        None => quote(word),
    }
}

/// 起连接的命令。--stdio 写在 attach 前面：老的 edith 不认识会直接报错，写在后面会被它当成一句话发出去
fn command_of(o: &Opts) -> (String, Vec<String>, Vec<(String, String)>) {
    match &o.ssh {
        Some(host) => {
            let edith = quoted(o.edith.as_deref().unwrap_or("~/.edith/bin/edith"));
            let home = o.home.as_deref().map(|h| format!("EDITH_HOME={} ", quoted(h))).unwrap_or_default();
            let dir = quoted(if o.dir.is_empty() { "~" } else { &o.dir });
            let args = ["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15", host, &format!("{home}exec {edith} --stdio attach {dir}")];
            ("ssh".into(), args.map(str::to_string).to_vec(), Vec::new())
        }
        None => {
            let installed = std::env::home_dir().unwrap_or_default().join(".edith/bin").join(if cfg!(windows) { "edith.exe" } else { "edith" });
            let edith = o.edith.clone().unwrap_or_else(|| if installed.is_file() { installed.to_string_lossy().into() } else { "edith".into() });
            let dir = if o.dir.is_empty() { ".".to_string() } else { o.dir.clone() };
            (edith, vec!["--stdio".into(), "attach".into(), dir], o.home.iter().map(|h| ("EDITH_HOME".to_string(), h.clone())).collect())
        }
    }
}

/// 要批准的那段话按宽度折行（粗算：汉字一个字宽、别的半个多一点）
fn wrap(text: &str, size: f32, width: f32) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let (mut cur, mut w) = (String::new(), 0.0);
        for c in line.chars() {
            let cw = if c.is_ascii() { size * 0.62 } else { size };
            if w + cw > width && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
                w = 0.0;
            }
            cur.push(c);
            w += cw;
        }
        out.push(cur);
    }
    out
}

impl State {
    fn scale(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    fn logical(&self) -> (f32, f32) {
        let s = self.scale();
        (self.gpu.config.width as f32 / s, self.gpu.config.height as f32 / s)
    }

    // ---------------- 连接 ----------------

    fn connect(&mut self, o: &Opts, proxy: &EventLoopProxy<UserEvent>) {
        let p = proxy.clone();
        let wake = move || {
            let _ = p.send_event(UserEvent::Wake);
        };
        let (program, args, envs) = command_of(o);
        let label = o.ssh.clone().unwrap_or_else(|| "本机".into());
        self.brain.attach(Conn::spawn(&program, &args, &envs, label, wake));
    }

    /// 收大脑说的，对话跟着变
    fn poll(&mut self, o: &Opts, proxy: &EventLoopProxy<UserEvent>) {
        let t = Instant::now();
        let was = self.brain.connected();
        // 用着用着断了（断网、大脑换了新版本）：自己重连，越隔越久；一开始就连不上的不重试，点状态那行再连
        if self.brain.poll() && (was || (1..8).contains(&self.retries)) {
            self.retry_later(proxy);
        } else if self.brain.connected() {
            self.retries = 0;
        }
        if let Some(text) = self.brain.returned.take().filter(|_| self.composer.text.is_empty()) {
            self.composer.insert(&text);
        }
        if self.brain.listed && !self.picked {
            self.picked = true;
            let list = &self.brain.summaries;
            let pick = match &o.open {
                Some(q) => list.iter().find(|s| s.title.contains(q.as_str())),
                None if o.bench.is_some() => list.first(),
                None => None,
            };
            match pick.map(|s| s.id.clone()) {
                Some(id) => self.open(&id),
                None if o.bench.is_none() => {
                    if let Some(t) = o.send.clone() {
                        self.send(t); // 没指定会话：开新对话发
                    }
                }
                None => {}
            }
        }
        self.sync_chat();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if ms > 2.0 && std::env::var("EDITH_DEBUGCHAT").is_ok() {
            eprintln!("收事件 {ms:.1} ms");
        }
    }

    fn retry_later(&mut self, proxy: &EventLoopProxy<UserEvent>) {
        self.retries += 1;
        let (wait, p) = (Duration::from_secs(1 << (self.retries - 1).min(5)), proxy.clone());
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            let _ = p.send_event(UserEvent::Reconnect);
        });
    }

    /// 让画着的对话和会话一致：共同的开头只换内容变了的，后面的去掉重建
    fn sync_chat(&mut self) {
        let changed = std::mem::take(&mut self.brain.changed);
        if changed == Changed::No {
            return;
        }
        if changed == Changed::Reset {
            self.chat.clear();
        }
        let t = Instant::now();
        let live = self.brain.generating();
        let (msgs, from) = self.brain.messages();
        let same = self.chat.msg_ids().iter().zip(&msgs).take_while(|(a, m)| **a == m.id).count();
        self.chat.truncate_messages(same);
        for (i, m) in msgs.iter().enumerate() {
            let writing = live && i + 1 == msgs.len();
            if i >= same {
                self.chat.push_message(brain::view(m), writing);
            } else if i >= from || changed != Changed::Live || i + 1 == msgs.len() {
                self.chat.update_message(i, brain::view(m), writing);
            }
        }
        if !live {
            self.chat.settle();
        }
        if changed == Changed::All && self.opened.full_ms.is_none() {
            self.opened.build_ms = t.elapsed().as_secs_f64() * 1000.0;
        }
    }

    fn open(&mut self, id: &str) {
        self.opened = OpenTiming { req: Some(Instant::now()), ..Default::default() };
        self.brain.open(id);
    }

    /// 发出去了回 true；没连上就不收
    fn send(&mut self, text: String) -> bool {
        let sent = self.brain.send(text);
        if sent {
            self.chat.at_bottom = true;
            self.sent_at = Some(Instant::now());
        }
        sent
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

    /// 输入框上面：等批准的事（说明 + 三个按钮）、补充交过去了的提示。返回它们的上沿
    fn draw_above(&mut self, cr: [f32; 4], under: &mut Vec<Quad>) -> f32 {
        let Some(a) = self.brain.asking() else {
            if self.brain.hint.is_empty() {
                return cr[1];
            }
            let hint = self.brain.hint.clone();
            let (k, _, lh) = self.text.label(&hint, 12.0, false, Some(cr[2] - 32.0));
            self.text.push(Src::Label(k), cr[0] + 16.0, cr[1] - lh - 6.0, NO_CLIP, 0x8D9098);
            return cr[1] - lh - 6.0;
        };
        let mut lines = wrap(&a.summary, 13.5, cr[2] - 36.0);
        let more = lines.len().saturating_sub(10);
        if more > 0 {
            lines.truncate(10);
            lines.push(format!("……还有 {more} 行没显示"));
        }
        let h = lines.len() as f32 * 21.0 + 66.0;
        let y = cr[1] - h - 8.0;
        under.push(Quad::new(cr[0], y, cr[2], h, rgba(0x2E2A22, 1.0), 16.0, NO_CLIP));
        for (i, line) in lines.iter().enumerate() {
            let (k, _, _) = self.text.label(line, 13.5, false, Some(cr[2] - 32.0));
            self.text.push(Src::Label(k), cr[0] + 16.0, y + 14.0 + i as f32 * 21.0, NO_CLIP, 0xEBDDC2);
        }
        let mut x = cr[0] + 14.0;
        for (label, decision, bg) in [("允许", "allow", 0x3D6B4A), ("这个会话里都行", "always", 0x3A3D43), ("拒绝", "deny", 0x3A3D43)] {
            let (k, lw, lh) = self.text.label(label, 13.0, false, None);
            let r = [x, y + h - 40.0, lw + 24.0, 28.0];
            under.push(Quad::new(r[0], r[1], r[2], r[3], rgba(bg, 1.0), 6.0, NO_CLIP));
            self.text.push(Src::Label(k), r[0] + 12.0, r[1] + (28.0 - lh) / 2.0, NO_CLIP, 0xF2EFE8);
            self.hits.push((r, Hit::Answer(decision)));
            x += r[2] + 8.0;
        }
        y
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
        let max_scroll = (self.brain.summaries.len() as f32 * ROW_H - (bottom - top)).max(0.0);
        self.side_scroll = self.side_scroll.clamp(0.0, max_scroll);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let first = (self.side_scroll / ROW_H).floor() as usize;
        let rows = ((bottom - top) / ROW_H).ceil() as usize + 1;
        for i in first..(first + rows).min(self.brain.summaries.len()) {
            let y = top + i as f32 * ROW_H - self.side_scroll;
            let s = self.brain.summaries[i].clone();
            let sel = self.brain.current() == Some(s.id.as_str());
            if sel {
                quads.push(Quad::new(8.0, y + 2.0, SIDEBAR_W - 16.0, ROW_H - 4.0, rgba(0x2A2E35, 1.0), 10.0, list));
            }
            let asks = self.brain.approvals.iter().any(|a| a.session == s.id);
            let busy = asks || self.brain.busy(&s.id);
            let tw = SIDEBAR_W - 36.0 - if busy { 14.0 } else { 0.0 };
            let (k, _, _) = self.text.label(&s.title, 13.5, sel, Some(tw));
            self.text.push(Src::Label(k), 18.0, y + 9.0, list, if sel { 0xF2EFE8 } else { 0xCFCCC5 });
            let sub = if s.dir.is_empty() { brain::ago(s.updated, now) } else { format!("{} · {}", s.dir, brain::ago(s.updated, now)) };
            let (k, _, _) = self.text.label(&sub, 11.5, false, Some(tw));
            self.text.push(Src::Label(k), 18.0, y + 30.0, list, 0x7A7E86);
            if busy {
                quads.push(Quad::new(SIDEBAR_W - 26.0, y + 15.0, 7.0, 7.0, rgba(if asks { 0xE0A050 } else { 0x5AA9FF }, 1.0), 3.5, list));
            }
            self.hits.push(([8.0, y, SIDEBAR_W - 16.0, ROW_H], Hit::Row(i)));
        }
        // 底部：连接状态
        let line = if !self.brain.status.is_empty() { self.brain.status.clone() } else { format!("● {}", self.brain.server) };
        let (k, _, lh) = self.text.label(&line, 11.5, false, Some(SIDEBAR_W - 28.0));
        quads.push(Quad::new(0.0, h - 36.0, SIDEBAR_W - 1.0, 1.0, rgba(0x2C2F35, 1.0), 0.0, clip));
        let color = if self.brain.connected() && self.brain.status.is_empty() { 0x7FB98A } else { 0xD9A35B };
        if !self.brain.has_conn() {
            self.hits.push(([0.0, h - 36.0, SIDEBAR_W, 36.0], Hit::Connect));
        }
        self.text.push(Src::Label(k), 14.0, h - 18.0 - lh / 2.0, clip, color);
    }

    fn render(&mut self, o: &Opts, proxy: &EventLoopProxy<UserEvent>) -> bool {
        let t_frame = Instant::now();
        let dt = (t_frame - self.last).as_secs_f32().min(0.1);
        if self.frame_no > 0 && (self.bench_ready || o.bench.is_none()) {
            self.stats.interval.push((t_frame - self.last).as_secs_f64() * 1000.0);
        }
        self.last = t_frame;
        let tp = Instant::now();
        self.poll(o, proxy);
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
        let title = self.brain.title();
        if !title.is_empty() {
            let (k, _, lh) = self.text.label(&title, 15.0, true, Some(300.0));
            self.text.push(Src::Label(k), cx + 24.0, (HEADER_H - lh) / 2.0, NO_CLIP, 0xE9E6DF);
        }
        if self.brain.generating() {
            let (k, lw, lh) = self.text.label("停下", 13.0, false, None);
            let r = [cx + cw - lw - 42.0, 9.0, lw + 22.0, 28.0];
            under.push(Quad::new(r[0], r[1], r[2], r[3], rgba(0x2A2D33, 1.0), 6.0, NO_CLIP));
            self.text.push(Src::Label(k), r[0] + 11.0, r[1] + (28.0 - lh) / 2.0, NO_CLIP, 0x5AA9FF);
            self.hits.push((r, Hit::Stop));
        }
        under.push(Quad::new(cx, HEADER_H - 1.0, cw, 1.0, rgba(0x24272C, 1.0), 0.0, NO_CLIP));
        self.relayout_composer();
        let cr = self.composer_rect();
        let above = self.draw_above(cr, &mut under);
        let list = [cx, HEADER_H, cw, above - 6.0 - HEADER_H];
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
            eprintln!("f{} at_bottom={} gen={} {}", self.frame_no, self.chat.at_bottom, self.brain.generating(), self.chat.debug_tail(&placed));
        }
        self.chat.emit(&placed, list, &mut self.text, &mut under, t_layout);
        self.chat.stats.wait_ms = waited;
        self.chat.prefetch(&placed, &mut self.text.fs, &self.shaper);
        if self.chat.stats.waiting > 0 && self.bench_ready {
            self.stats.waiting_frames += 1;
        }
        if self.opened.full_ms.is_none() && self.brain.conv.as_ref().is_some_and(|c| c.loaded) && self.opened.req.is_some() && self.chat.stats.waiting == 0 && self.chat.msg_count() > 0 {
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
        // 连不上：原因整段写在中间（左下角那行放不下）
        if self.brain.conv.is_none() && !self.brain.has_conn() {
            let text = format!("{}\n\n点左下角那行重新连", self.brain.status);
            for (i, line) in wrap(&text, 14.0, (cw - 80.0).min(620.0)).iter().enumerate() {
                let (k, lw, _) = self.text.label(line, 14.0, false, None);
                self.text.push(Src::Label(k), cx + (cw - lw) / 2.0, h * 0.4 + i as f32 * 23.0, NO_CLIP, 0xD9A35B);
            }
        }
        if self.brain.conv.is_none() && self.brain.connected() {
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
        let right = if self.brain.generating() { 110.0 } else { 20.0 };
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
                if self.bench_frames > 1 && self.sent_at.is_some() && !self.brain.generating() && self.brain.events > 2 {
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
            "{{\"bench\":\"{}\",\"open_reply_ms\":{:.0},\"open_build_ms\":{:.1},\"open_full_ms\":{:.0},\"frames\":{},\"cpu_p50\":{:.2},\"cpu_p95\":{:.2},\"cpu_max\":{:.2},\"frame_p95\":{:.2},\"frame_max\":{:.2},\"layout_p95\":{:.2},\"interval_p50\":{:.2},\"interval_p95\":{:.2},\"over_16ms\":{},\"placeholder_frames\":{},\"bg_shaped\":{},\"bg_ms_avg\":{:.2},\"msgs\":{},\"segs\":{},\"chars\":{},\"events\":{},\"in_kb\":{}}}",
            o.bench.as_deref().unwrap_or(""),
            self.brain.reply_ms,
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
            self.brain.events,
            self.brain.bytes_in() / 1024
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
            brain: Brain::new(),
            retries: 0,
            picked: false,
            opened: OpenTiming::default(),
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

    fn user_event(&mut self, _el: &ActiveEventLoop, ev: UserEvent) {
        let o = self.o.clone();
        if let Some(st) = self.st.as_mut() {
            if matches!(ev, UserEvent::Reconnect) && !st.brain.has_conn() {
                st.connect(&o, &self.proxy);
            }
            st.poll(&o, &self.proxy);
            st.window.request_redraw();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, ev: WindowEvent) {
        let o = self.o.clone();
        let Some(st) = self.st.as_mut() else { return };
        let mut redraw = true;
        match ev {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) => st.gpu.resize(s.width, s.height),
            WindowEvent::RedrawRequested => {
                redraw = false;
                if !st.render(&o, &self.proxy) {
                    el.exit();
                    return;
                }
                let (t, scale) = (st.started.elapsed().as_secs_f32(), st.scale() as f64);
                if let Some(i) = self.o.click.iter().position(|c| t >= c.2) {
                    let (x, y, _) = self.o.click.remove(i);
                    let device_id = winit::event::DeviceId::dummy();
                    self.window_event(el, id, WindowEvent::CursorMoved { device_id, position: (x * scale, y * scale).into() });
                    for state in [ElementState::Pressed, ElementState::Released] {
                        self.window_event(el, id, WindowEvent::MouseInput { device_id, state, button: MouseButton::Left });
                    }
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
                            Some(Hit::New) => st.brain.new_conversation(),
                            Some(Hit::Stop) => st.brain.stop(),
                            Some(Hit::Answer(decision)) => st.brain.answer(decision),
                            Some(Hit::Connect) => st.connect(&o, &self.proxy),
                            Some(Hit::Row(i)) => {
                                if let Some(id) = st.brain.summaries.get(i).map(|s| s.id.clone()) {
                                    if st.brain.current() != Some(id.as_str()) {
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
                            let t = st.composer.text.clone();
                            if st.send(t) {
                                st.composer.take();
                            }
                        }
                    }
                    Key::Named(NamedKey::Escape) => st.brain.stop(),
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
                        "n" => st.brain.new_conversation(),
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
