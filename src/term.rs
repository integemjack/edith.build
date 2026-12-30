//! 终端：在对话下面开一条，本机是用户自己的 shell，远程是 ssh 过去的登录 shell。解析、滚动、选字用 alacritty_terminal，这里管画、按键、鼠标。
//! 是人自己用的，和大脑没关系：它跑命令有自己的工具。一个地方一个，换走了还开着，切回来接着用；窗口关了一起结束。
//! 远程的那台装了助手的，开在它那边的后台程序里（Stay）：断了线、关了窗口里面照跑，连回来接着看，关掉标签才结束；没装的才 ssh 过去开。
//! 智能体开在后台的命令（run_in_terminal，跑在 edith-friday 里）也列在这条上：点开接着看它的输出，能按键、能停，走助手那条连接。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::tty::{self, Options, Shell};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor, Rgb, StdSyncHandler};
use base64::prelude::*;
use serde_json::{Value, json};
use winit::event::{ElementState, KeyEvent, MouseButton};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::brain::parse_iso;
use crate::cards::Card;
use crate::codes::Kit;
use crate::rail::Of;
use crate::gfx::{Quad, rgba};
use crate::look;
use crate::peek::{Doing, Peek};
use crate::places::Place;
use crate::icon::Icon;
use crate::text::{Src, TextSys};
use crate::typed::short;
use crate::{Hit, Hold, NO_CLIP, State, inside};

const FONT: f32 = 13.0;
const CELL_H: f32 = 18.0;
/// 上面那条（名字、关掉）
const PAD: f32 = 14.0;

/// 终端那边来的事：攒着，画之前处理
#[derive(Clone)]
struct Ears {
    said: Arc<Mutex<Vec<Event>>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    back: Arc<OnceLock<Out>>,
}

/// 打的字、改的大小送到哪：自己起的给那个线程；接着看的先排着，助手那条连接来取
#[derive(Clone)]
enum Out {
    Own(EventLoopSender),
    Far(Arc<Mutex<Vec<(&'static str, Value)>>>),
}

impl Out {
    fn put(&self, bytes: Vec<u8>) {
        match self {
            Out::Own(tx) => drop(tx.send(Msg::Input(Cow::Owned(bytes)))),
            Out::Far(queue) => queue.lock().unwrap().push(("term.write", json!({ "data": BASE64_STANDARD.encode(bytes) }))),
        }
    }

    fn resize(&self, size: Size) {
        match self {
            Out::Own(tx) => drop(tx.send(Msg::Resize(window(size)))),
            Out::Far(queue) => queue.lock().unwrap().push(("term.resize", json!({ "cols": size.cols, "rows": size.rows }))),
        }
    }
}

impl EventListener for Ears {
    fn send_event(&self, event: Event) {
        match event {
            // 问终端的话当场回，不等画面
            Event::PtyWrite(text) => return self.reply(text),
            Event::ColorRequest(i, form) => {
                let role = match i {
                    256 => look::INK,
                    257 => look::BG,
                    _ => return,
                };
                let c = look::hex(role);
                return self.reply(form(Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }));
            }
            Event::Title(_) | Event::ResetTitle | Event::Exit | Event::ChildExit(_) => self.said.lock().unwrap().push(event),
            Event::Wakeup => {}
            // 里面的程序不许动剪贴板
            _ => return,
        }
        (self.wake)();
    }
}

impl Ears {
    fn reply(&self, text: String) {
        if let Some(out) = self.back.get() {
            out.put(text.into_bytes());
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Ears>>>,
    ears: Ears,
    out: Out,
    /// 接着看的：拆转义用的；还没拿到以前的输出时，先来的攒在这里
    parser: Processor<StdSyncHandler>,
    early: Option<Vec<u8>>,
    size: Size,
    /// 要改成多大、什么时候开始要的；头一回要多大马上给
    asked: Option<(Size, Instant)>,
    title: String,
    /// 里面的 shell 退了
    pub ended: bool,
    /// 退出码
    code: Option<i32>,
    /// 输入法正在组的字
    pub preedit: String,
    wheel: f32,
    /// 本机的里面在跑什么
    peek: Option<Arc<Peek>>,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Out::Own(tx) = &self.out {
            let _ = tx.send(Msg::Shutdown);
        }
    }
}

/// 别的机器上的目录：ssh -t 过去，进到目录里开登录 shell（要密码就在这里打，所以不加 BatchMode）
pub fn far_shell(place: &Place) -> Option<(String, Vec<String>)> {
    let host = place.host.as_ref()?;
    let mut args = ["-t", "-C", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15"].map(str::to_string).to_vec();
    args.extend(crate::machines::find(host).to());
    args.push(crate::machines::shell(host).terminal(&place.dir));
    Some((crate::install::program(), args))
}

/// 起什么、是不是 /usr/bin/login 起的、带了什么：本机是默认的登录 shell；远程 ssh 过去
fn shell_for(place: &Place) -> (Option<Shell>, bool, Option<Kit>) {
    if let Some((program, args)) = far_shell(place) {
        return (Some(Shell::new(program, args)), false, None);
    }
    let given = std::env::var("EDITH_SHELL").ok();
    // macOS 上默认的那种由 /usr/bin/login 起，是登录的
    let login = cfg!(target_os = "macos") && given.is_none();
    let default = || if cfg!(windows) { Some("powershell".into()) } else { std::env::var("SHELL").ok() };
    let kit = given.clone().or_else(default).and_then(|program| Some((crate::codes::kit(&program, login)?, program)));
    let shell = match &kit {
        Some((k, program)) if !login => Some(Shell::new(program.clone(), k.args.clone())),
        // 只多一个环境变量的（zsh）照默认的起
        Some((k, program)) if k.env.is_none() => login_shell(program, &k.args),
        _ => given.map(|s| Shell::new(s, Vec::new())),
    };
    (shell, login, kit.map(|k| k.0))
}

/// alacritty 在 macOS 上默认那样起，多带几个参数
fn login_shell(program: &str, args: &[String]) -> Option<Shell> {
    let (user, home) = (std::env::var("USER").ok()?, std::env::var("HOME").ok()?);
    let quiet = std::path::Path::new(&home).join(".hushlogin").exists();
    let line: Vec<String> = std::iter::once(program).chain(args.iter().map(String::as_str)).map(|a| format!("'{}'", a.replace('\'', r"'\''"))).collect();
    let args = [if quiet { "-qflp" } else { "-flp" }, &user, "/bin/zsh", "-fc", &format!("exec {}", line.join(" "))].map(str::to_string);
    Some(Shell::new("/usr/bin/login".into(), args.to_vec()))
}

impl Terminal {
    pub fn open(place: &Place, wake: impl Fn() + Send + Sync + 'static) -> std::io::Result<Terminal> {
        let size = Size { cols: 80, rows: 12 };
        let ears = Ears { said: Default::default(), wake: Arc::new(wake), back: Default::default() };
        // 不说的话会开到这个程序自己的启动目录里去
        if place.host.is_none() && !std::path::Path::new(&place.dir).is_dir() {
            return Err(std::io::Error::other(format!("工作目录找不到了：{}", place.dir)));
        }
        let (shell, login, kit) = shell_for(place);
        let working_directory = place.host.is_none().then(|| place.dir.clone().into());
        let mut env = HashMap::from([("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "EDITH")].map(|(k, v)| (k.to_string(), v.to_string())));
        // 从访达打开的没有语言设置：shell 会把汉字当一个个字节
        if cfg!(unix) && ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|k| std::env::var_os(k).is_none_or(|v| v.is_empty())) {
            env.insert("LC_CTYPE".into(), if cfg!(target_os = "macos") { "UTF-8" } else { "C.UTF-8" }.into());
        }
        env.extend(kit.as_ref().and_then(|k| k.env.clone()));
        let options = Options { shell, working_directory, env, ..Default::default() };
        // 起它的那边不理会 Ctrl+C（单独成组起的），会一路传下去：里面的命令会停不掉
        #[cfg(windows)]
        unsafe {
            _ = windows::Win32::System::Console::SetConsoleCtrlHandler(None, false);
        }
        let pty = crate::net::alone(|| tty::new(&options, window(size), 0))?;
        let peek = if place.host.is_none() { Peek::start(&pty, login, kit.map(|k| k.codes), place.name(), ears.wake.clone()) } else { None };
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &size, ears.clone())));
        // true：shell 退了，先把它最后说的读完
        let run = EventLoop::new(term.clone(), ears.clone(), pty, true, false)?;
        let tx = run.channel();
        let _ = ears.back.set(Out::Own(tx.clone()));
        run.spawn();
        Ok(Terminal { term, ears, out: Out::Own(tx), parser: Processor::new(), early: None, size, asked: None, title: String::new(), ended: false, code: None, preedit: String::new(), wheel: 0.0, peek })
    }

    /// 接着看别处开的一个：字从 feed 来
    fn far() -> Terminal {
        let size = Size { cols: 80, rows: 24 };
        let ears = Ears { said: Default::default(), wake: Arc::new(|| {}), back: Default::default() };
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &size, ears.clone())));
        let out = Out::Far(Default::default());
        Terminal { term, ears, out, parser: Processor::new(), early: Some(Vec::new()), size, asked: None, title: String::new(), ended: false, code: None, preedit: String::new(), wheel: 0.0, peek: None }
    }

    /// 从头看着的一个：那边刚要开
    fn fresh(cols: usize, rows: usize) -> Terminal {
        let mut t = Terminal::far();
        t.replay(cols, rows, b"");
        t
    }

    fn feed(&mut self, bytes: &[u8]) {
        match self.early.as_mut() {
            Some(early) => early.extend(bytes),
            None => self.parser.advance(&mut *self.term.lock(), bytes),
        }
    }

    /// 以前的输出来了：按那边的大小重放。里面问终端的话不回，早就有人回过了
    fn replay(&mut self, cols: usize, rows: usize, bytes: &[u8]) {
        let Some(early) = self.early.take() else { return };
        self.size = Size { cols: cols.clamp(10, 500), rows: rows.clamp(2, 200) };
        self.term.lock().resize(self.size);
        self.feed(bytes);
        let _ = self.ears.back.set(self.out.clone());
        self.feed(&early);
    }

    /// 要送过去的
    fn sending(&self, id: &str) -> Vec<(&'static str, Value)> {
        let Out::Far(queue) = &self.out else { return Vec::new() };
        let mut all = std::mem::take(&mut *queue.lock().unwrap());
        all.iter_mut().for_each(|(_, params)| params["id"] = json!(id));
        all
    }

    pub fn poll(&mut self) {
        for event in std::mem::take(&mut *self.ears.said.lock().unwrap()) {
            match event {
                // 目录名在最后，长的也留全
                Event::Title(t) => self.title = t.chars().filter(|c| !c.is_control()).take(1000).collect(),
                Event::ResetTitle => self.title.clear(),
                // 它最后说的可能还没读完，读完了才说 Exit
                Event::ChildExit(how) => self.code = how.code(),
                _ => self.ended = true,
            }
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let size = Size { cols: cols.clamp(10, 500), rows: rows.clamp(2, 200) };
        if size != self.size && self.early.is_none() {
            self.size = size;
            self.term.lock().resize(size);
            self.out.resize(size);
        }
    }

    /// 画的时候大小变了：还在变（拖着边、动着）就先等等，停下来再改，不然命令行每改一次重画一遍提示符，一路留下好几份。回：过会儿还要再来
    fn settle(&mut self, cols: usize, rows: usize) -> bool {
        let size = Size { cols: cols.clamp(10, 500), rows: rows.clamp(2, 200) };
        match self.asked {
            Some((want, _)) if want != size => self.asked = Some((size, Instant::now())),
            Some((_, since)) if size == self.size || since.elapsed() >= SETTLE => self.resize(cols, rows),
            Some(_) => {}
            None => {
                self.asked = Some((size, Instant::now()));
                self.resize(cols, rows);
            }
        }
        size != self.size && self.early.is_none()
    }

    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let mut term = self.term.lock();
        term.scroll_display(Scroll::Bottom);
        term.selection = None;
        drop(term);
        let bytes = bytes.into();
        if bytes.iter().any(|b| matches!(b, b'\r' | b'\n')) {
            self.peek.iter().for_each(|p| p.typed());
        }
        self.out.put(bytes);
    }

    pub fn paste(&self, text: &str) {
        // 粘贴的内容里不许有转义：不然能假装粘贴结束，后面的当命令跑
        let clean: String = text.replace("\r\n", "\n").chars().filter(|c| *c == '\n' || *c == '\t' || !c.is_control()).collect();
        if self.mode().contains(TermMode::BRACKETED_PASTE) {
            self.write(format!("\x1b[200~{clean}\x1b[201~"));
        } else {
            self.write(clean.replace('\n', "\r"));
        }
    }

    fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn selected(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|t| !t.is_empty())
    }

    /// ssh 自己出的错（那头的程序退了，ssh 照它的退）：没连上，还是用着用着断了；换成看得懂的写在上面。回：过一会儿再连也许就行
    fn cut_off(&mut self, host: &str) -> bool {
        let said = self.screen();
        let lines: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let why = lines.last().copied().unwrap_or("");
        let told = crate::install::explain(host, why).filter(|_| lines.len() <= 3);
        let away = told.is_some() && crate::install::passing(why);
        self.feed(match told {
            Some(what) => format!("\x1b[2J\x1b[H{what}。{}\r\n", if away { "过一会儿自己再连，按回车现在就连" } else { "按回车再连" }),
            None => format!("\r\n和 {host} 断了，按回车再连\r\n"),
        }.as_bytes());
        away
    }

    /// 那边的 shell 没了：里面的程序改过的（全屏、鼠标、光标）恢复原样，上面的字留着
    fn lost(&mut self) {
        self.feed("\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1l\x1b[?25h\x1b>\x1b[0m\r\n\x1b[2m那边的终端没了，重新开了一个\x1b[0m\r\n".as_bytes());
    }

    /// 从上到下看得见的字
    pub fn screen(&self) -> String {
        let term = self.term.lock();
        term.bounds_to_string(Point::new(Line(0), Column(0)), Point::new(Line(self.size.rows as i32 - 1), Column(self.size.cols - 1)))
    }

    /// 画一格格：同样颜色的连着的英文字母一起画，汉字之类一个个对齐
    fn draw(&self, at: [f32; 4], cw: f32, focused: bool, text: &mut TextSys, quads: &mut Vec<Quad>) -> [f32; 2] {
        let clip = [at[0] - 2.0, at[1], at[0] + at[2] + 2.0, at[1] + at[3]];
        let term = self.term.lock();
        let content = term.renderable_content();
        let (offset, selection, cursor) = (content.display_offset as i32, content.selection, content.cursor);
        let spot = [at[0] + cursor.point.column.0 as f32 * cw, at[1] + (cursor.point.line.0 + offset) as f32 * CELL_H];
        let block = focused && self.preedit.is_empty() && content.mode.contains(TermMode::SHOW_CURSOR) && !self.ended;
        let mut run: (String, f32, f32, u32, bool) = Default::default();
        let mut next = -1.0f32;
        let mut flush = |run: &mut (String, f32, f32, u32, bool)| {
            let words = run.0.trim_end();
            if !words.is_empty() {
                let (k, _, lh) = text.mono_in(words, FONT, run.4);
                text.push(Src::Label(k), run.1, run.2 + (CELL_H - lh) / 2.0, clip, run.3);
            }
            run.0.clear();
        };
        for cell in content.display_iter {
            let (point, flags) = (cell.point, cell.flags);
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let (x, y) = (at[0] + point.column.0 as f32 * cw, at[1] + (point.line.0 + offset) as f32 * CELL_H);
            let wide = if flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
            let (mut fg, mut bg) = (paint(cell.fg, flags), (cell.bg != Color::Named(NamedColor::Background)).then(|| paint(cell.bg, Flags::empty())));
            if flags.contains(Flags::INVERSE) {
                (fg, bg) = (bg.unwrap_or(look::BG), Some(fg));
            }
            if selection.is_some_and(|s| s.contains_cell(&cell, cursor.point, cursor.shape)) {
                bg = Some(look::SELECT);
            }
            if block && point == cursor.point {
                (fg, bg) = (look::BG, Some(look::ACCENT));
            }
            if let Some(bg) = bg {
                quads.push(Quad::new(x, y, cw * wide, CELL_H, rgba(bg, 1.0), 0.0, clip));
            }
            for (on, dy) in [(flags.intersects(Flags::ALL_UNDERLINES), CELL_H - 3.0), (flags.contains(Flags::STRIKEOUT), CELL_H * 0.52)] {
                if on {
                    quads.push(Quad::new(x, y + dy, cw * wide, 1.0, rgba(fg, 1.0), 0.0, clip));
                }
            }
            let c = if flags.contains(Flags::HIDDEN) || cell.c == '\t' { ' ' } else { cell.c };
            let bold = flags.contains(Flags::BOLD);
            let joins = c.is_ascii() && !run.0.is_empty() && x == next && (y, fg, bold) == (run.2, run.3, run.4);
            if !joins {
                flush(&mut run);
            }
            if run.0.is_empty() && c == ' ' {
                continue;
            }
            if run.0.is_empty() {
                (run.1, run.2, run.3, run.4) = (x, y, fg, bold);
            }
            run.0.push(c);
            next = at[0] + (point.column.0 + 1) as f32 * cw;
            if !c.is_ascii() {
                flush(&mut run);
            }
        }
        flush(&mut run);
        if !block && self.preedit.is_empty() && offset == 0 && !self.ended {
            for r in [[spot[0], spot[1], cw, 1.0], [spot[0], spot[1] + CELL_H - 1.0, cw, 1.0], [spot[0], spot[1], 1.0, CELL_H], [spot[0] + cw - 1.0, spot[1], 1.0, CELL_H]] {
                quads.push(Quad::fill(r, look::DIM, 0.0, clip));
            }
        }
        if !self.preedit.is_empty() {
            let (k, lw, lh) = text.mono_in(&self.preedit, FONT, false);
            quads.push(Quad::new(spot[0], spot[1], lw, CELL_H, rgba(look::FILL3, 1.0), 0.0, clip));
            quads.push(Quad::new(spot[0], spot[1] + CELL_H - 2.0, lw, 1.0, rgba(look::ACCENT, 1.0), 0.0, clip));
            text.push(Src::Label(k), spot[0], spot[1] + (CELL_H - lh) / 2.0, clip, look::INK);
        }
        spot
    }

    /// 屏上的一点是哪一格、偏左还是偏右
    fn cell(&self, at: [f32; 4], cw: f32, x: f32, y: f32) -> (Point, Side, usize) {
        let term = self.term.lock();
        let fx = ((x - at[0]) / cw).max(0.0);
        let col = (fx as usize).min(self.size.cols - 1);
        let row = (((y - at[1]) / CELL_H).max(0.0) as usize).min(self.size.rows - 1);
        let side = if fx.fract() < 0.5 && fx < self.size.cols as f32 { Side::Left } else { Side::Right };
        (viewport_to_point(term.grid().display_offset(), Point::new(row, Column(col))), side, row)
    }

    /// 告诉里面的程序鼠标动作（它要的话）；button：0 左、1 中、2 右、64 / 65 滚轮，拖着加 32
    fn report(&self, button: u8, down: bool, col: usize, row: usize) -> bool {
        let mode = self.mode();
        if !mode.intersects(TermMode::MOUSE_MODE) || !mode.contains(TermMode::SGR_MOUSE) || self.ended {
            return false;
        }
        if button & 32 == 0 || mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
            let end = if down { 'M' } else { 'm' };
            self.out.put(format!("\x1b[<{button};{};{}{end}", col + 1, row + 1).into_bytes());
        }
        true
    }

    /// 光标那一格所在的网址
    fn link(&self, p: Point) -> Option<String> {
        let term = self.term.lock();
        let row = &term.grid()[p.line];
        let line: Vec<char> = (0..self.size.cols).map(|c| row[Column(c)].c).collect();
        let edge = |c: &char| c.is_whitespace() || !c.is_ascii() || "<>\"'`|".contains(*c);
        let from = line[..p.column.0].iter().rposition(edge).map_or(0, |i| i + 1);
        let to = line[p.column.0..].iter().position(edge).map_or(line.len(), |i| p.column.0 + i);
        let word: String = line.get(from..to)?.iter().collect();
        let at = word.find("https://").or(word.find("http://"))?;
        Some(word[at..].trim_end_matches(['.', ',', ';', ':', ')', ']']).to_string())
    }
}

fn window(s: Size) -> WindowSize {
    WindowSize { num_lines: s.rows as u16, num_cols: s.cols as u16, cell_width: 8, cell_height: CELL_H as u16 }
}

/// 终端里的颜色 → 界面的：16 种基本色跟着配色走，别的照它给的
fn paint(c: Color, flags: Flags) -> u32 {
    let basic = |i: u8| match i % 8 {
        0 if i == 0 => look::FILL3,
        0 => look::FAINT,
        1 => look::RED,
        2 => look::GREEN,
        3 => look::AMBER,
        4 => look::BLUE,
        5 => look::VIOLET,
        6 => look::CYAN,
        _ if i == 7 => look::SOFT,
        _ => look::INK,
    };
    let dim = flags.contains(Flags::DIM);
    match c {
        Color::Named(NamedColor::Background) => look::BG,
        Color::Named(n) if (n as usize) < 16 && !dim => basic(n as u8),
        Color::Named(_) if dim => look::DIM,
        Color::Named(_) => look::INK,
        Color::Indexed(i) if i < 16 => basic(i),
        Color::Indexed(i) if i >= 232 => (8 + (i as u32 - 232) * 10) * 0x010101,
        Color::Indexed(i) => {
            let i = i as u32 - 16;
            let step = |v: u32| if v == 0 { 0 } else { 55 + v * 40 };
            step(i / 36) << 16 | step(i / 6 % 6) << 8 | step(i % 6)
        }
        Color::Spec(c) => (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32,
    }
}

/// 按键 → 终端认的字节；None 是不归终端管的
fn bytes_of(key: &Key, text: Option<&str>, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
    let (shift, alt, ctrl) = (mods.shift_key(), mods.alt_key(), mods.control_key());
    let code = 1 + shift as u8 + alt as u8 * 2 + ctrl as u8 * 4;
    let letter = |c: char| match code {
        1 if mode.contains(TermMode::APP_CURSOR) => format!("\x1bO{c}"),
        1 => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{code}{c}"),
    };
    let tilde = |n: u8| if code == 1 { format!("\x1b[{n}~") } else { format!("\x1b[{n};{code}~") };
    let out = match key {
        Key::Named(k) => match k {
            NamedKey::Enter if alt => "\x1b\r".into(),
            NamedKey::Enter => "\r".into(),
            NamedKey::Tab if shift => "\x1b[Z".into(),
            NamedKey::Tab => "\t".into(),
            NamedKey::Escape => "\x1b".into(),
            NamedKey::Space if ctrl => "\0".into(),
            NamedKey::Space => " ".into(),
            NamedKey::Backspace if alt => "\x1b\x7f".into(),
            NamedKey::Backspace if ctrl => "\x08".into(),
            NamedKey::Backspace => "\x7f".into(),
            // ⌥← / ⌥→ 按词走：shell 都认 ESC b / f
            NamedKey::ArrowLeft if alt && code == 3 => "\x1bb".into(),
            NamedKey::ArrowRight if alt && code == 3 => "\x1bf".into(),
            NamedKey::ArrowUp => letter('A'),
            NamedKey::ArrowDown => letter('B'),
            NamedKey::ArrowRight => letter('C'),
            NamedKey::ArrowLeft => letter('D'),
            NamedKey::Home => letter('H'),
            NamedKey::End => letter('F'),
            NamedKey::Insert => tilde(2),
            NamedKey::Delete => tilde(3),
            NamedKey::PageUp => tilde(5),
            NamedKey::PageDown => tilde(6),
            NamedKey::F1 | NamedKey::F2 | NamedKey::F3 | NamedKey::F4 => {
                let c = match k {
                    NamedKey::F1 => 'P',
                    NamedKey::F2 => 'Q',
                    NamedKey::F3 => 'R',
                    _ => 'S',
                };
                if code == 1 { format!("\x1bO{c}") } else { format!("\x1b[1;{code}{c}") }
            }
            NamedKey::F5 => tilde(15),
            NamedKey::F6 => tilde(17),
            NamedKey::F7 => tilde(18),
            NamedKey::F8 => tilde(19),
            NamedKey::F9 => tilde(20),
            NamedKey::F10 => tilde(21),
            NamedKey::F11 => tilde(23),
            NamedKey::F12 => tilde(24),
            _ => return None,
        },
        Key::Character(c) if ctrl => {
            let c = c.chars().next()?.to_ascii_lowercase();
            let b = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                '@' | '2' => 0,
                '[' | '3' => 27,
                '\\' | '4' => 28,
                ']' | '5' => 29,
                '^' | '6' => 30,
                '_' | '-' | '/' | '7' => 31,
                _ => return None,
            };
            return Some(if alt { vec![27, b] } else { vec![b] });
        }
        _ => {
            let t = text.filter(|t| !t.chars().any(char::is_control))?;
            // macOS 上 ⌥ 是打特殊字符的
            if alt && !cfg!(target_os = "macos") { format!("\x1b{t}") } else { t.to_string() }
        }
    };
    Some(out.into_bytes())
}

/// 自己开的一个
pub struct Mine {
    place: Place,
    /// 有动静了叫醒哪个窗口：能搬到别的窗口去
    win: Arc<AtomicU32>,
    /// 越大越是刚看过的：回到这个目录就接着看它
    seen: u64,
    born: Instant,
    /// 刚起来就退了、线路断了：留着，让人看见为什么
    brief: bool,
    /// 远程的没连上：试过几次了，什么时候再试
    tries: u32,
    again: Option<Instant>,
    t: Terminal,
    /// 开在那台的后台程序里的
    stay: Option<Stay>,
}

impl Mine {
    /// 左边列着的、通知点的认哪个
    fn id(&self) -> Option<&str> {
        self.stay.as_ref().map(|s| &s.id).or(self.t.peek.as_ref().map(|p| &p.id)).map(String::as_str)
    }

    /// 本机的：在跑、跑完了的那几件（前台一件，放到后台的各一件），还没看过（让它停的不用看）
    fn doing(&self) -> Vec<(Afoot, bool)> {
        let Some(p) = self.t.peek.as_ref().filter(|_| !self.t.ended) else { return Vec::new() };
        let one = |d: Doing| {
            let a = Afoot { place: self.place.clone(), id: p.id.clone(), group: d.group, stops: true, name: d.name, since: d.since, running: d.running, code: d.code, asked: None };
            let due = d.due && halted(&a).is_none();
            (a, due)
        };
        p.now().into_iter().chain(p.behind()).map(one).collect()
    }

    /// 正看着：跑完了的都算看过了
    fn saw(&mut self, there: &[Value]) {
        if let Some(s) = &mut self.stay {
            s.due = false;
            s.seen = there.iter().find(|t| t["id"] == s.id.as_str()).map(|t| over(t).map(|o| o.0).collect());
        }
        self.t.peek.iter().for_each(|p| p.seen());
    }

    /// 里面在跑的那几件。there：那台说的各个终端，远程的看它
    fn running(&self, there: &[Value]) -> Vec<Afoot> {
        match &self.stay {
            Some(s) => busy(there, &s.id),
            None => self.doing().into_iter().map(|d| d.0).filter(|a| a.running).collect(),
        }
    }

    /// 要关它了：里面有没有没完的。本机的现看一眼
    fn check(&self, there: &[Value]) -> bool {
        !self.t.ended && (self.t.peek.as_ref().is_some_and(|p| p.check()) || !self.going(there).is_empty())
    }

    /// 关了就停的都有什么
    fn going(&self, there: &[Value]) -> Vec<String> {
        match &self.stay {
            Some(s) => going(there, &s.id),
            None => self.t.peek.as_ref().filter(|_| !self.t.ended).map_or(Vec::new(), |p| p.going()),
        }
    }
}

/// 这个程序里（哪个窗口都算）正开着的那几个：别的窗口不去接
static OPEN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

pub fn opened(id: &str) -> bool {
    OPEN.lock().unwrap().contains(id)
}

/// 从左边让它停的（哪个终端、哪一组）：在跑的那件是什么时候起的、什么时候让它停的、那台说是什么时候。别的电脑上让它停的也在这儿：
/// 两台的钟可能差着，从头一回听说算
static HALTED: LazyLock<Mutex<Halts>> = LazyLock::new(Default::default);
type Halts = HashMap<(String, u32), (i64, Instant, Option<i64>)>;

fn note_halt(a: &Afoot) {
    HALTED.lock().unwrap().insert((a.id.clone(), a.group), (a.since, Instant::now(), None));
}

/// 让它停了多久。没让它停、又跑起别的来了是 None
pub fn halted(a: &Afoot) -> Option<Duration> {
    let mut all = HALTED.lock().unwrap();
    let key = (a.id.clone(), a.group);
    if a.running && all.get(&key).is_some_and(|h| h.0 != a.since) {
        all.remove(&key);
    }
    if a.asked.is_some() {
        let h = all.entry(key.clone()).or_insert((a.since, Instant::now(), None));
        // 自己刚让它停的，那台说回来的就是这一回；后来又让停了一回的从头算
        if h.2.replace(a.asked?).is_some_and(|was| Some(was) != a.asked) {
            h.1 = Instant::now();
        }
    }
    Some(all.get(&key)?.1.elapsed())
}

/// 终端里在跑的、跑完了的一件：没看着的列在左边（side.rs），跑完了叫一声（news.rs）
#[derive(Clone, PartialEq, Debug)]
pub struct Afoot {
    pub place: Place,
    pub id: String,
    /// 放到后台的是哪一组进程；0 是前台的
    pub group: u32,
    /// 停得了：放到后台的要那台的网关会才行（常驻的先换了新的、网关还是旧的时不会）
    pub stops: bool,
    /// 命令
    pub name: String,
    /// 从什么时候起在跑、什么时候跑完的
    pub since: i64,
    pub running: bool,
    /// 跑完了的：退出码。不知道是 None
    pub code: Option<i32>,
    /// 在跑的：什么时候让它停的，那台说的（不管在哪台电脑上点的）
    pub asked: Option<i64>,
}

impl Afoot {
    /// host 那台说的这个终端里的几件，和没人看着时跑完的是不是。旧的后台程序不遮密钥，到这儿再遮一遍；不说在跑什么的没有；不说是哪一组的停不了，不列
    pub fn of(host: Option<&str>, t: &Value) -> Vec<(Afoot, bool)> {
        let (Some(id), Some(dir)) = (t["id"].as_str().filter(|_| t["conversationID"] == "" && t["running"] == true), t["directory"].as_str()) else { return Vec::new() };
        let one = |v: &Value, name: &str, group: u32, running: bool| {
            let place = Place { host: host.map(str::to_string), dir: dir.into() };
            (Afoot { place, id: id.into(), group, stops: group == 0 || t["stops"] == true, name: short(name), since: parse_iso(v["since"].as_str().unwrap_or("")), running, code: v["code"].as_i64().map(|c| c as i32).filter(|_| !running), asked: v["stopping"].as_str().filter(|_| running).map(parse_iso) }, v["unseen"] == true)
        };
        let front = t["doing"].as_str().map(|name| one(t, name, 0, t["busy"] == true));
        let behind = |key: &str, running: bool| {
            let all = t[key].as_array().into_iter().flatten().filter(|b| b["paused"] != true);
            all.filter_map(|b| Some(one(b, b["name"].as_str()?, b["group"].as_u64()? as u32, running))).collect::<Vec<_>>()
        };
        front.into_iter().chain(behind("background", true)).chain(behind("finished", false)).collect()
    }

    /// 跑完了、出错了：退出码是几
    pub fn failed(&self) -> Option<i32> {
        self.code.filter(|c| crate::codes::failed(*c))
    }

    /// 是同一件
    pub fn is(&self, other: &Afoot) -> bool {
        (&self.id, self.group) == (&other.id, other.group)
    }
}

/// 那台说的这个里面放到后台的、跑完了的（哪一组、什么时候完的），和完的时候有没有人看着（没有是 true）
fn over(t: &Value) -> impl Iterator<Item = ((u32, i64), bool)> {
    Afoot::of(None, t).into_iter().filter(|(a, _)| !a.running && a.group > 0).map(|(a, unseen)| ((a.group, a.since), unseen))
}

/// 那台说的这个里面在跑的那几件
fn busy(there: &[Value], id: &str) -> Vec<Afoot> {
    there.iter().filter(|t| t["id"] == id).flat_map(|t| Afoot::of(None, t)).map(|a| a.0).filter(|a| a.running).collect()
}

/// 那台说的这个里面关了就停的：在跑的、放到后台的、Ctrl+Z 停着的
fn going(there: &[Value], id: &str) -> Vec<String> {
    let Some(t) = there.iter().find(|t| t["id"] == id && t["running"] == true) else { return Vec::new() };
    let behind = t["background"].as_array().into_iter().flatten().filter_map(|b| Some(crate::peek::said(&short(b["name"].as_str()?), b["paused"] == true)));
    t["doing"].as_str().filter(|_| t["busy"] == true).map(short).into_iter().chain(behind).collect()
}

/// 不归哪段会话的那些：人自己开的
pub fn own(list: &Value) -> Vec<Value> {
    list["terminals"].as_array().into_iter().flatten().filter(|t| t["conversationID"] == "").cloned().collect()
}

struct Stay {
    id: String,
    /// 正往这儿送；断过的要重新接
    linked: bool,
    /// 那台说过有它：后来没有了就是没了
    known: bool,
    /// 重新接的：以前的输出来了再换上，不闪
    next: Option<Terminal>,
    /// 里面在跑；没看着的时候跑完了
    busy: bool,
    due: bool,
    /// 放到后台的，跑完了看过的（哪一组、什么时候完的）。刚接上还不知道
    seen: Option<HashSet<(u32, i64)>>,
}

impl Stay {
    fn new(id: String, linked: bool) -> Stay {
        OPEN.lock().unwrap().insert(id.clone());
        Stay { id, linked, known: !linked, next: None, busy: false, due: false, seen: None }
    }
}

impl Drop for Stay {
    fn drop(&mut self) {
        OPEN.lock().unwrap().remove(&self.id);
    }
}

/// 远程的终端开在哪
#[derive(PartialEq, Debug)]
enum Way {
    /// 那台的后台程序里
    There,
    /// 本机的；没有后台程序的那台，ssh 过去
    Here,
    /// 还在连，等一下就知道
    Wait,
}

/// 等多久还没连上后台程序，就 ssh 过去开
const PATIENCE: Duration = Duration::from_secs(8);

const CTRL_C: &str = "\x03";

/// 每次重新接，要最近多少输出：全要是 512 KB，慢线路上得等几秒
const RECENT: usize = 96 << 10;

/// 标签上写什么：shell 报的多半是「用户@机器:目录」，只留目录名；Windows 报的是程序在哪，只留程序名
fn tab_name(title: &str) -> &str {
    if let Some(exe) = title.rsplit('\\').next().and_then(|exe| exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE"))) {
        // 连 Windows 服务器的，SSH 那头报的是给它当窗口的 conhost
        return if ["powershell", "conhost"].iter().any(|name| exe.eq_ignore_ascii_case(name)) { "PowerShell" } else { exe };
    }
    let there = title.split_once(':').filter(|(who, _)| who.contains('@') && !who.contains(' '));
    let name = there.map_or(title, |(_, dir)| crate::places::leaf(dir.trim())).trim();
    if name.is_empty() { "终端" } else { name }
}

/// 标签上的字最宽
const TAB: f32 = 140.0;
/// 大小停了多久才算定下
const SETTLE: Duration = Duration::from_millis(150);

/// 窗口里的终端们
#[derive(Default)]
pub struct Terminals {
    all: Vec<Mine>,
    /// 接着看的后台命令；现在看的是哪个（没有就是自己的终端）
    far: Vec<(String, Terminal)>,
    tab: Option<String>,
    pub shown: bool,
    pub focused: bool,
    /// 要开一个，还不知道开在哪：哪个目录的、什么时候起
    waits: Option<(Place, Instant)>,
    /// 关掉了的那几个（哪台的、送到了没有）：断着时关的，连上了再告诉它
    shut: Vec<(Option<String>, String, bool)>,
    /// 正问着关不关的那个：在哪、哪一个
    ending: Option<(Place, String)>,
    /// 从别的窗口搬过来时看着的后台命令：连上助手之前先等着
    awaited: Option<Instant>,
    /// 后台命令是助手第几次接上时接的
    hellos: u32,
    /// 看着第几个标签；标签往左滚了多少
    nth: Option<usize>,
    slide: f32,
    /// 从左边点过来要看的那个：接上了就看它
    eager: Option<String>,
    /// 它在别处：换过去了再打开终端
    coming: bool,
    /// 哪段会话的后台命令见过哪些
    met: (Option<String>, HashSet<String>),
    /// 这一帧画在哪
    pub rect: [f32; 4],
    body: [f32; 4],
    cw: f32,
    cursor: [f32; 2],
}

impl Terminals {
    pub fn every(&mut self) -> impl Iterator<Item = &mut Terminal> {
        self.all.iter_mut().map(|m| &mut m.t).chain(self.far.iter_mut().map(|t| &mut t.1))
    }
}

/// 智能体开在后台的一个命令
pub struct Job {
    pub id: String,
    pub command: String,
    pub running: bool,
    pub exit: Option<i64>,
    /// 什么时候开的（Unix 秒；旧的助手不报，是 0）
    pub started: i64,
}

impl Terminals {
    /// 不过去了：要看的那个不看了
    pub fn turn_back(&mut self) {
        (self.coming, self.eager) = (false, None);
    }

    pub fn output(&mut self, id: &str, data: &str) {
        let Ok(bytes) = BASE64_STANDARD.decode(data) else { return };
        if let Some((_, t)) = self.far.iter_mut().find(|f| f.0 == id) {
            t.feed(&bytes);
        } else if let Some((stay, t)) = self.stay(id) {
            stay.next.as_mut().unwrap_or(t).feed(&bytes);
        }
    }

    fn stay(&mut self, id: &str) -> Option<(&mut Stay, &mut Terminal)> {
        self.all.iter_mut().filter_map(|m| Some((m.stay.as_mut()?, &mut m.t))).find(|(s, _)| s.id == id)
    }

    pub fn attached(&mut self, id: &str, v: &Value) {
        let n = |key: &str, or: u64| v[key].as_u64().unwrap_or(or) as usize;
        if let Some((_, t)) = self.far.iter_mut().find(|f| f.0 == id) {
            t.replay(n("cols", 80), n("rows", 24), &crate::proto::bytes(&v["data"]));
        } else if let Some((stay, t)) = self.stay(id)
            && let Some(mut next) = stay.next.take()
        {
            next.title = std::mem::take(&mut t.title);
            next.replay(n("cols", 80), n("rows", 24), &crate::proto::bytes(&v["data"]));
            *t = next;
        }
    }

    /// 留在那台上的：断过就重新接，退了、没了的收掉。on：连着 host 那台；list：它现在有哪些。回要送过去的：做什么、带什么、哪一个
    fn keep_up(&mut self, host: &Option<String>, on: bool, list: &[Value]) -> Vec<(&'static str, Value, String)> {
        let mut asks = Vec::new();
        for m in &mut self.all {
            let Some(s) = m.stay.as_mut().filter(|_| !m.t.ended) else { continue };
            // 断着的时候打的不要了：看不见它现在什么样，连上了忽然全打进去要出事
            if !s.linked {
                m.t.sending("");
            }
            if !on || m.place.host != *host {
                (s.linked, s.next) = (false, None);
                continue;
            }
            match list.iter().find(|t| t["id"] == s.id.as_str()) {
                // 自己退的（打了 exit）
                Some(v) if v["running"] != true => {
                    (m.t.ended, m.brief) = (true, m.born.elapsed().as_secs() < 3);
                    self.shut.push((host.clone(), s.id.clone(), false));
                }
                Some(v) => {
                    s.known = true;
                    s.due |= v["unseen"] == true || s.busy && v["busy"] != true;
                    s.busy = v["busy"] == true;
                    // 接上之前就跑完的：没人看着时完的才算没看过
                    s.seen.get_or_insert_with(|| over(v).filter(|o| !o.1).map(|o| o.0).collect());
                    if !s.linked {
                        (s.linked, s.next) = (true, Some(Terminal::far()));
                        asks.push(("term.attach", json!({ "id": s.id, "most": RECENT }), s.id.clone()));
                    }
                }
                // 那台重启过、后台程序换过：看到它时再开一个
                None if s.known || !s.linked => {
                    m.t.lost();
                    (m.t.ended, m.brief, m.again) = (true, true, Some(Instant::now()));
                }
                None => {}
            }
        }
        for (_, id, sent) in self.shut.iter_mut().filter(|s| on && s.0 == *host && !s.2) {
            *sent = true;
            asks.push(("term.close", json!({ "id": id }), id.clone()));
        }
        asks
    }

    /// 上次留在那边的：dir 这个目录的、还在跑的、没有别人看着的，先开的在前。
    /// 编号以 me 开头的是这台电脑留下的：那边还没发觉线断了（以为有人看着）也接得回来
    fn left(&self, list: &[Value], me: &str, dir: &str) -> Vec<String> {
        let here = |t: &&Value| t["conversationID"] == "" && t["running"] == true && t["directory"] == dir;
        list.iter().filter(here).filter(|t| self.free(t, me)).filter_map(|t| t["id"].as_str()).map(str::to_string).collect()
    }

    /// 没有哪个窗口开着、没有别人看着：接得过来
    fn free(&self, t: &Value, me: &str) -> bool {
        let id = t["id"].as_str().unwrap_or("");
        (t["watched"] == false || id.starts_with(me)) && !self.shut.iter().any(|s| s.1 == id) && !opened(id)
    }

    /// host 那台上在跑的、跑完了还没看的。shown：终端那张卡片正开着哪个目录的，那几个不用列
    fn afoot(&self, host: &Option<String>, list: &[Value], me: &str, shown: Option<&Place>) -> Vec<Afoot> {
        let some = |t: &Value| {
            let mine = self.all.iter().find_map(|m| Some((&m.place, m.stay.as_ref().filter(|s| t["id"] == s.id.as_str())?)));
            if mine.is_some_and(|m| shown == Some(m.0)) || mine.is_none() && !self.free(t, me) {
                return Vec::new();
            }
            let due = |a: &Afoot| mine.is_some_and(|m| if a.group == 0 { m.1.due } else { m.1.seen.as_ref().is_some_and(|all| !all.contains(&(a.group, a.since))) });
            let all = Afoot::of(host.as_deref(), t).into_iter();
            all.filter(|(a, unseen)| a.running || (*unseen || due(a)) && halted(a).is_none()).map(|a| a.0).collect()
        };
        list.iter().flat_map(some).collect()
    }

    /// 本机的，同上
    fn afoot_here(&self, shown: Option<&Place>) -> Vec<Afoot> {
        let mine = self.all.iter().filter(|m| shown != Some(&m.place)).flat_map(Mine::doing);
        mine.filter(|(a, due)| a.running || *due).map(|(a, _)| a).collect()
    }

    fn leave(&mut self) -> Vec<Mine> {
        let going = |m: &Mine| m.check(&[]) || m.doing().iter().any(|d| d.1);
        let (go, stay) = std::mem::take(&mut self.all).into_iter().partition(going);
        self.all = stay;
        go
    }

    /// 本机的这几个里最近那条跑得久的、放到后台的，看没看过都算
    pub fn doing(&self) -> impl Iterator<Item = Afoot> {
        self.all.iter().flat_map(Mine::doing).map(|(a, _)| a)
    }

    fn find(&self, id: &str) -> Option<&Mine> {
        self.all.iter().find(|m| m.id() == Some(id))
    }

    /// 这个终端（不一定在这个窗口手里）里面在跑的那几件
    fn running(&self, there: &[Value], id: &str) -> Vec<Afoot> {
        self.find(id).map_or_else(|| busy(there, id), |m| m.running(there))
    }

    /// 让左边列着的这件停下：在里面按一下 Ctrl+C，放到后台的单独叫它停。远程的回要跟那台说什么
    fn halt(&self, a: &Afoot) -> Option<(&'static str, Value)> {
        match self.find(&a.id).filter(|m| m.stay.is_none()) {
            Some(m) if a.group > 0 => m.t.peek.iter().for_each(|p| p.stop(a.group)),
            Some(m) => m.t.write(CTRL_C),
            None if a.group > 0 => return Some(("term.stop", json!({ "id": a.id, "group": a.group }))),
            None => return Some(("term.write", json!({ "id": a.id, "data": BASE64_STANDARD.encode(CTRL_C), "halt": true }))),
        }
        None
    }

    /// 那边没开成
    pub fn refused(&mut self, id: &str, why: &str) {
        if let Some(m) = self.all.iter_mut().find(|m| m.stay.as_ref().is_some_and(|s| s.id == id)) {
            m.t.feed(format!("开不了终端：{why}。按回车再试\r\n").as_bytes());
            (m.t.ended, m.brief) = (true, true);
        }
    }

    pub fn sending(&self) -> Vec<(&'static str, Value)> {
        let stays = self.all.iter().filter_map(|m| Some((&m.stay.as_ref()?.id, &m.t)));
        self.far.iter().map(|(id, t)| (id, t)).chain(stays).flat_map(|(id, t)| t.sending(id)).collect()
    }
}

impl State {
    /// 这段会话的后台命令，先开的在前
    pub fn jobs(&self) -> Vec<Job> {
        let Some(id) = self.brain.current() else { return Vec::new() };
        let mine = self.aide.terminals.iter().filter(|t| t["conversationID"].as_str().is_some_and(|c| c.eq_ignore_ascii_case(id)));
        let job = |t: &Value| Some(Job { id: t["id"].as_str()?.into(), command: t["command"].as_str()?.into(), running: t["running"] == true, exit: t["exitCode"].as_i64(), started: parse_iso(t["startedAt"].as_str().unwrap_or("")) });
        mine.filter_map(job).collect()
    }

    /// 键盘、鼠标归哪个：看着的后台命令，或者自己的终端
    pub fn terminal(&mut self) -> Option<&mut Terminal> {
        match &self.terms.tab {
            Some(id) => self.terms.far.iter_mut().find(|f| f.0 == *id).map(|(_, t)| t),
            None => self.shell(),
        }
    }

    fn shell(&mut self) -> Option<&mut Terminal> {
        let at = self.shell_at()?;
        Some(&mut self.terms.all[at].t)
    }

    /// 自己在这个目录开的那些，先开的在前
    fn shells(&self) -> Vec<usize> {
        (0..self.terms.all.len()).filter(|i| Some(&self.terms.all[*i].place) == self.place.as_ref()).collect()
    }

    fn shell_at(&self) -> Option<usize> {
        self.shells().into_iter().max_by_key(|i| self.terms.all[*i].seen)
    }

    fn next_seen(&self) -> u64 {
        self.terms.all.iter().map(|m| m.seen).max().unwrap_or(0) + 1
    }

    /// 点了哪个标签：先是自己的，后面是后台命令
    pub fn pick_terminal(&mut self, i: usize) {
        let mine = self.shells();
        self.terms.tab = i.checked_sub(mine.len()).and_then(|i| self.jobs().get(i).map(|j| j.id.clone()));
        self.terms.eager = None;
        if let Some(at) = mine.get(i) {
            self.terms.all[*at].seen = self.next_seen();
        }
        self.terms.focused = true;
    }

    /// 关掉第几个标签：自己的（里面还在跑的先问一声），或者停掉、收掉后台命令
    pub fn shut_tab(&mut self, i: usize) {
        let mine = self.shells();
        match mine.get(i) {
            Some(&at) => match self.terms.all[at].id().map(str::to_string) {
                Some(id) => self.shut_terminal(self.terms.all[at].place.clone(), id),
                None => self.shut_shell(i),
            },
            None => {
                if let Some(id) = self.jobs().get(i - mine.len()).map(|j| j.id.clone()) {
                    self.end_job(&id);
                }
            }
        }
    }

    /// host 那台上现在有哪些终端
    fn shells_on(&self, host: &Option<String>) -> &[Value] {
        if host.as_deref().unwrap_or("") == self.host() {
            return &self.aide.terminals;
        }
        self.brain.afar.1.iter().find(|t| t.host == *host).map_or(&[], |t| &t.shells[..])
    }

    /// 关掉这个终端（标签上的、左边列着的）：里面还有没完的先问一声
    pub fn shut_terminal(&mut self, place: Place, id: String) {
        let there = self.shells_on(&place.host);
        if self.terms.find(&id).map_or_else(|| !going(there, &id).is_empty(), |m| m.check(there)) {
            self.terms.ending = Some((place, id));
            self.ask(Hit::EndShell);
        } else {
            self.end_shell(&place, &id);
        }
    }

    /// 正问着关不关的那个：认哪个、里面有什么没完。没有它了是 None
    pub fn ending(&self) -> Option<(&str, Vec<String>)> {
        let (place, id) = self.terms.ending.as_ref()?;
        let there = self.shells_on(&place.host);
        let held = self.terms.find(id).is_some() || there.iter().any(|t| t["id"] == id.as_str());
        held.then(|| (id.as_str(), self.terms.find(id).map_or_else(|| going(there, id), |m| m.going(there))))
    }

    pub fn end_asked(&mut self) {
        if let Some((place, id)) = self.terms.ending.take() {
            self.end_shell(&place, &id);
        }
    }

    /// 真关：里面在跑的也停了
    fn end_shell(&mut self, place: &Place, id: &str) {
        if let Some(i) = self.shells().iter().position(|at| self.terms.all[*at].id() == Some(id)) {
            return self.shut_shell(i);
        }
        self.terms.all.retain(|m| m.id() != Some(id));
        if place.host.is_some() {
            // 窗口连着的那台由 keep_up 去说；断着的等连上
            let sent = place.host.as_deref() != Some(self.host()) && self.fleet.borrow_mut().pass(place.host.as_deref(), "term.close", json!({ "id": id }));
            self.terms.shut.push((place.host.clone(), id.into(), sent));
        }
    }

    /// 停掉左边列着的这一件；终端留着。菜单开着时它刚跑完、又跑起别的了：不动
    pub fn halt_afoot(&mut self, a: Afoot) {
        if !self.terms.running(self.shells_on(&a.place.host), &a.id).iter().any(|now| now.is(&a) && now.since == a.since) {
            return;
        }
        if let Some((method, params)) = self.terms.halt(&a) {
            let (host, here) = (a.place.host.as_deref(), a.place.host.as_deref() == Some(self.host()));
            let sent = if here { self.aide.connected() } else { self.fleet.borrow_mut().pass(host, method, params.clone()) };
            if !sent {
                return self.say("和那台断着，没停成".into());
            }
            if here {
                self.aide.ask(method, params, crate::aide::Ask::Nudge);
            }
        }
        note_halt(&a);
    }

    /// 自己的第几个标签：真关
    fn shut_shell(&mut self, i: usize) {
        let Some(&at) = self.shells().get(i) else { return };
        let seen = self.terms.tab.is_none() && self.shell_at() == Some(at);
        let m = self.terms.all.remove(at);
        if let Some(s) = m.stay.as_ref().filter(|_| !m.t.ended) {
            self.terms.shut.push((m.place.host.clone(), s.id.clone(), false));
        }
        if seen {
            self.pick_near(i);
        }
    }

    /// 看着的没了：看它右边那个，没有就左边的；一个不剩就收起来
    fn pick_near(&mut self, i: usize) {
        let (count, focused) = (self.shells().len() + self.jobs().len(), self.terms.focused);
        self.terms.tab = None;
        if count == 0 {
            (self.terms.shown, self.terms.focused) = (false, false);
        } else {
            self.pick_terminal(i.min(count - 1));
            self.terms.focused = focused;
        }
    }

    pub fn close_terminal(&mut self) {
        if let Some(i) = self.shell_at().and_then(|at| self.shells().iter().position(|i| *i == at)).filter(|_| self.terms.tab.is_none()) {
            self.shut_tab(i);
        }
    }

    /// 右键菜单里、不管字的那几项
    pub fn terminal_items(&self) -> Vec<(&'static str, Hit)> {
        let job = self.terms.tab.as_ref().and_then(|id| self.jobs().into_iter().find(|j| j.id == *id));
        let end = match job {
            Some(j) => Some((if j.running { "停掉这个命令" } else { "关掉" }, Hit::StopJob)),
            None => self.shell_at().map(|_| ("关掉这个终端", Hit::CloseTerminal)),
        };
        std::iter::once(("再开一个终端", Hit::NewTerminal)).chain(end).collect()
    }

    /// 停掉（跑完的收掉）看着的这个：还在跑的，网关会告诉开它的会话
    pub fn stop_job(&mut self) {
        if let Some(id) = self.terms.tab.clone() {
            self.end_job(&id);
        }
    }

    pub fn end_job(&mut self, id: &str) {
        self.aide.order("停掉", "term.close", json!({ "id": id }));
    }

    /// 终端那张卡片打开；单独开着的叫到前面
    pub fn see_terminals(&mut self) {
        match self.cards.out.contains(&Card::Term) {
            true => self.toggle_card(Card::Term),
            false => self.show_card(Card::Term),
        }
    }

    /// 左边要列的：终端里在跑的、跑完了还没看的，卡片里正开着的不用
    pub fn afoot(&self) -> Vec<Afoot> {
        self.afoot_but(self.place.as_ref().filter(|_| self.card_on(Card::Term)))
    }

    /// 菜单栏图标里要列的：在跑的都算；跑完了的，正看着的不用
    pub fn afoot_all(&self) -> Vec<Afoot> {
        let looking = !self.brain.away && self.card_on(Card::Term);
        let mut all = self.afoot_but(None);
        all.retain(|a| a.running || !looking || !self.at_place(&a.place));
        all
    }

    fn afoot_but(&self, shown: Option<&Place>) -> Vec<Afoot> {
        let me = self.kept.borrow_mut().me();
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        let near = host.is_some().then_some((&host, &self.aide.terminals[..]));
        let far = self.brain.afar.1.iter().filter(|t| t.host.is_some()).map(|t| (&t.host, &t.shells[..]));
        let there = near.into_iter().chain(far).flat_map(|(host, list)| self.terms.afoot(host, list, &me, shown));
        let mut here = self.terms.afoot_here(shown);
        // 会话列表里写的是大脑说的那种写法
        here.iter_mut().filter(|a| Some(&a.place) == self.place.as_ref()).for_each(|a| a.place.dir = self.here());
        here.into_iter().chain(there).collect()
    }

    /// 点了左边列着的这一件：到它那里接着看
    pub fn see_afoot(&mut self, a: Afoot) {
        self.see_shell(a.place, a.id);
    }

    /// 到那里看这个终端
    pub fn see_shell(&mut self, place: Place, id: String) {
        if self.cards.only == Some(Card::Term) {
            return self.take_look((None, Some(id)));
        }
        self.terms.eager = Some(id);
        if self.at_place(&place) {
            (self.page, self.back) = (None, None);
            self.see_terminals();
        } else {
            (self.side.going, self.terms.coming) = (Some((place, None)), true);
        }
    }

    /// 开着的就是这里（目录写法可能不一样）
    pub fn at_place(&self, place: &Place) -> bool {
        self.place.as_ref().is_some_and(|p| p.host == place.host && (p.dir == place.dir || self.here() == place.dir))
    }

    /// 这个终端在这个窗口手里：开在哪
    pub fn holding_shell(&self, id: &str) -> Option<&Place> {
        self.terms.find(id).map(|m| &m.place)
    }

    /// 换过来了，这里的终端是不是单独开着也知道了：打开它
    pub fn came_for(&mut self) {
        if self.side.going.is_none() && self.side.asked.is_none() && self.side.agreed.is_none() && std::mem::take(&mut self.terms.coming) {
            self.see_terminals();
            self.window.request_redraw();
        }
    }

    /// 要看的那个：接来了就看它
    fn pick_eager(&mut self) {
        let Some(id) = self.terms.eager.clone().filter(|_| self.terms.shown) else { return };
        let Some(place) = self.place.clone() else { return };
        let at = |st: &State| st.terms.all.iter().position(|m| m.id() == Some(&id));
        if at(self).is_none() {
            if self.way(&place) != Way::There {
                return;
            }
            // 这里已经开着别的：它也接来
            let left = self.terms.left(&self.aide.terminals, &self.kept.borrow_mut().me(), &self.brain.workspace);
            self.take_in(left.into_iter().filter(|i| *i == id).collect());
        }
        self.terms.eager = None;
        if let Some(at) = at(self) {
            let seen = self.next_seen();
            let m = &mut self.terms.all[at];
            // 以前用别的写法（~、软链）打开过这个目录的
            (m.place, m.seen, self.terms.tab) = (place, seen, None);
        }
    }

    /// 到终端那张卡片里看这个后台命令
    pub fn see_job(&mut self, id: String) {
        self.terms.tab = Some(id);
        self.see_terminals();
    }

    /// 每帧：没了的收起来，看着的没接上就接
    fn follow_jobs(&mut self) {
        let jobs = self.jobs();
        for (_, t) in &mut self.terms.far {
            t.poll();
        }
        // 断过线：那头不再往这儿送了，重新接
        if std::mem::replace(&mut self.terms.hellos, self.aide.hellos) != self.aide.hellos {
            self.terms.far.clear();
        }
        self.terms.far.retain(|(id, _)| self.aide.terminals.iter().any(|t| t["id"] == id.as_str()));
        // 卡片收起来了、换了会话：不看就别往这儿送（刷屏的命令两头都很忙）。再看时从最近的接着
        let shown = self.terms.shown;
        for (id, _) in self.terms.far.extract_if(.., |(id, _)| !shown || !jobs.iter().any(|j| j.id == *id)) {
            self.aide.ask("term.detach", json!({ "id": id }), crate::aide::Ask::Attach(id));
        }
        // 智能体又开了一个：没在这里打字就看它
        let here = self.brain.current().map(str::to_string);
        let moved = self.terms.met.0 != here;
        if moved {
            self.terms.met = (here, HashSet::new());
        }
        let fresh: Vec<&Job> = jobs.iter().filter(|j| self.terms.met.1.insert(j.id.clone())).collect();
        if let Some(job) = fresh.last().filter(|j| j.running && !moved && shown && !self.terms.focused) {
            self.terms.tab = Some(job.id.clone());
        }
        let Some(id) = self.terms.tab.clone() else { return };
        let found = jobs.iter().find(|j| j.id == id);
        if found.is_none() && self.terms.awaited.is_some_and(|t| t.elapsed().as_secs() < 20) {
            return;
        }
        self.terms.awaited = None;
        let Some(job) = found else {
            // 换了会话：回自己的终端，没开过就收起来
            self.terms.tab = None;
            if !moved {
                self.pick_near(self.terms.nth.unwrap_or(0));
            } else if self.shell().is_none() {
                (self.terms.shown, self.terms.focused) = (false, false);
            }
            return;
        };
        if shown && !self.terms.far.iter().any(|f| f.0 == id) {
            self.terms.far.push((id.clone(), Terminal::far()));
            let most = if self.place.as_ref().is_some_and(|p| p.host.is_some()) { json!(RECENT) } else { Value::Null };
            self.aide.ask("term.attach", json!({ "id": id, "most": most }), crate::aide::Ask::Attach(id.clone()));
        }
        if let Some((_, t)) = self.terms.far.iter_mut().find(|f| f.0 == id) {
            t.ended = !job.running;
        }
    }

    /// 键盘归终端吗
    pub fn in_terminal(&self) -> bool {
        self.card_on(Card::Term) && self.terms.focused && !self.covered()
    }

    /// 快捷键：开着但没在里面打字就先进去
    pub fn toggle_terminal(&mut self) {
        if self.card_on(Card::Term) && !self.terms.focused {
            self.web.keys = None;
            self.terms.focused = true;
        } else {
            self.toggle_card(Card::Term);
        }
    }

    /// 终端那张卡片打开了
    pub fn enter_terminal(&mut self) {
        self.terms.shown = self.place.is_some();
        self.terms.focused = self.terms.shown;
        self.web.keys = None;
        if !self.terms.shown {
            return;
        }
        // 自己没开着终端、有命令在后台跑：多半是来看它的
        if self.terms.tab.is_none() && self.shell().is_none() {
            self.terms.tab = self.jobs().iter().rev().find(|j| j.running).map(|j| j.id.clone());
        }
        if self.terms.tab.is_none() && self.shell().is_none_or(|t| t.ended) {
            self.open_terminal();
        }
    }

    /// 开在哪
    fn way(&self, place: &Place) -> Way {
        let (aide, linked) = (&self.aide, self.brain.connected());
        if place.host.is_none() || aide.absent() {
            return Way::Here;
        }
        if aide.connected() {
            return if aide.shells && linked { Way::There } else if aide.shells { Way::Wait } else { Way::Here };
        }
        // 断着，正在重连：它那边有，等连上（隔多久都等，这会儿 ssh 也过不去）
        if aide.shells && !linked {
            return Way::Wait;
        }
        let coming = self.brain.has_conn() || self.retries > 0;
        let late = self.terms.waits.as_ref().is_some_and(|(p, since)| p == place && since.elapsed() >= PATIENCE);
        if coming && !late && !aide.refused() { Way::Wait } else { Way::Here }
    }

    fn stay_in(&self, place: Place, id: String, linked: bool, seen: u64, t: Terminal) -> Mine {
        let win = Arc::new(AtomicU32::new(self.proxy.win));
        Mine { place, win, seen, born: Instant::now(), brief: false, tries: 0, again: None, t, stay: Some(Stay::new(id, linked)) }
    }

    /// 上次留在那边的这几个接到这个目录来
    fn take_in(&mut self, ids: Vec<String>) {
        let Some(place) = self.place.clone() else { return };
        let all: Vec<Mine> = ids.into_iter().zip(self.next_seen()..).map(|(id, seen)| self.stay_in(place.clone(), id, false, seen, Terminal::far())).collect();
        self.terms.all.extend(all);
        // 下一帧才去接：单独的终端窗口平时不画
        self.window.request_redraw();
    }

    /// 在那台的后台程序里开：上次留下的接着，没有才开新的
    fn open_stay(&mut self, place: Place) {
        let (seen, at) = (self.next_seen(), self.shell_at());
        if at.is_none() {
            let left = self.terms.left(&self.aide.terminals, &self.kept.borrow_mut().me(), &self.brain.workspace);
            if !left.is_empty() {
                return self.take_in(left);
            }
        }
        let id = format!("{}{}", self.kept.borrow_mut().me(), crate::proto::new_id());
        let (body, cw) = (self.terms.body, self.terms.cw.max(1.0));
        let gone = at.filter(|at| self.terms.all[*at].t.ended);
        // 换掉没了的那个：上面的字留着，新的接在下面
        let t = match gone {
            Some(at) if self.terms.all[at].stay.is_some() => {
                let mut t = std::mem::replace(&mut self.terms.all[at].t, Terminal::far());
                (t.ended, t.code) = (false, None);
                t
            }
            _ if body[3] < CELL_H => Terminal::fresh(80, 24),
            _ => Terminal::fresh((body[2] / cw) as usize, (body[3] / CELL_H) as usize),
        };
        let size = t.size;
        let new = self.stay_in(place, id.clone(), true, seen, t);
        match gone {
            Some(at) => self.terms.all[at] = new,
            None => self.terms.all.push(new),
        }
        let params = json!({ "id": id, "workingDirectory": self.brain.workspace, "cols": size.cols, "rows": size.rows });
        self.aide.ask("term.open", params, crate::aide::Ask::Shell(id));
    }

    /// 每帧：留在那台上的跟着变
    fn follow_stays(&mut self) {
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        let on = self.aide.connected() && self.aide.shells;
        for (method, params, id) in self.terms.keep_up(&host, on, &self.aide.terminals) {
            self.aide.ask(method, params, crate::aide::Ask::Attach(id));
        }
        // 看着的这个：跑完了看得到
        if self.card_on(Card::Term)
            && self.terms.tab.is_none()
            && let Some(at) = self.shell_at()
        {
            self.terms.all[at].saw(&self.aide.terminals);
        }
    }

    /// 起一个，看着它；正看着的那个退了就换掉它
    pub fn open_terminal(&mut self) {
        let Some(place) = self.place.clone() else { return };
        match self.way(&place) {
            Way::Wait => {
                self.terms.tab = None;
                self.terms.waits.take_if(|w| w.0 != place);
                let late = self.terms.waits.get_or_insert_with(|| (place, Instant::now())).1 + PATIENCE;
                if late > Instant::now() {
                    self.wake_by(late);
                }
                return;
            }
            Way::There => {
                (self.terms.waits, self.terms.tab, self.terms.focused) = (None, None, true);
                return self.open_stay(place);
            }
            Way::Here => self.terms.waits = None,
        }
        let gone = self.shell_at().filter(|at| self.terms.all[*at].t.ended);
        let seen = self.next_seen();
        let win = Arc::new(AtomicU32::new(self.proxy.win));
        let (proxy, to) = (self.proxy.proxy.clone(), win.clone());
        match Terminal::open(&place, move || {
            let _ = proxy.send_event((to.load(Ordering::Relaxed), crate::UserEvent::Wake));
        }) {
            Ok(t) => {
                let mine = Mine { place, win, seen, born: Instant::now(), brief: false, tries: 0, again: None, t, stay: None };
                match gone {
                    Some(at) => self.terms.all[at] = Mine { tries: self.terms.all[at].tries, ..mine },
                    None => self.terms.all.push(mine),
                }
                (self.terms.tab, self.terms.focused) = (None, true);
            }
            Err(e) => {
                self.terms.shown &= self.shell_at().is_some();
                self.toast = Some((format!("开不了终端：{e}"), Instant::now() + crate::Duration::from_secs(4)));
            }
        }
    }

    /// 要关的窗口交给还开着的：单独开着的终端整个交；别的只交本机在跑的、跑完了还没看的，停在提示符上的跟着关
    pub fn leave_terminals(&mut self) -> Vec<Mine> {
        let mut go = if self.cards.only == Some(Card::Term) { self.hand_terminals().0 } else { Vec::new() };
        go.extend(self.terms.leave());
        go
    }

    /// 搬去别的窗口：自己开的这几个，和正看着的后台命令
    pub fn hand_terminals(&mut self) -> (Vec<Mine>, Option<String>) {
        let here = self.place.clone();
        let (mut go, stay): (Vec<Mine>, _) = std::mem::take(&mut self.terms.all).into_iter().partition(|m| Some(&m.place) == here.as_ref());
        self.terms.all = stay;
        // 这边不看了：不然要关的窗口关掉之前看见一个都没有，又开一个
        (self.terms.shown, self.terms.focused) = (false, false);
        // 那个窗口走它自己的连接去接
        for s in go.iter_mut().filter_map(|m| m.stay.as_mut()).filter(|s| s.linked) {
            (s.linked, s.next) = (false, None);
            self.aide.ask("term.detach", json!({ "id": s.id }), crate::aide::Ask::Attach(s.id.clone()));
        }
        (go, self.terms.tab.clone())
    }

    /// 终端单独开着：点了要看的那个（后台命令、左边列着的）交给那个窗口
    pub fn hand_look(&mut self) -> (Option<String>, Option<String>) {
        (self.terms.tab.take(), self.terms.eager.take())
    }

    pub fn take_look(&mut self, (tab, eager): (Option<String>, Option<String>)) {
        if tab.is_some() {
            (self.terms.awaited, self.terms.tab) = (Some(Instant::now()), tab);
        }
        self.terms.eager = eager.or(self.terms.eager.take());
    }

    pub fn take_terminals(&mut self, (all, tab): (Vec<Mine>, Option<String>)) {
        all.iter().for_each(|m| m.win.store(self.proxy.win, Ordering::Relaxed));
        self.terms.all.extend(all);
        self.terms.awaited = tab.is_some().then(Instant::now);
        self.terms.tab = tab;
    }

    /// 每帧：退了的收掉；换了地方、还没开过的现开
    pub fn follow_shells(&mut self) {
        // shell 自己退的（打了 exit）：收掉
        let had = self.shell_at().is_some();
        self.follow_stays();
        self.terms.all.retain_mut(|m| {
            let was = m.t.ended;
            m.t.poll();
            if m.t.ended && !was {
                let host = m.place.host.as_deref().filter(|_| m.t.code == Some(255));
                m.brief = host.is_some() || m.born.elapsed().as_secs() < 3;
                if host.is_some_and(|h| m.t.cut_off(h)) {
                    m.again = Some(Instant::now() + crate::fleet::later(m.tries + 2));
                    m.tries += 1;
                }
            }
            !m.t.ended || m.brief
        });
        if had && self.shell_at().is_none() && self.terms.tab.is_none() {
            (self.terms.shown, self.terms.focused) = (false, false);
        }
        self.follow_jobs();
        let again = self.shell_at().and_then(|at| self.terms.all[at].again).filter(|_| self.terms.shown);
        if let Some(at) = again.filter(|at| *at > Instant::now()) {
            self.wake_by(at);
        }
        // 等着看开在哪的：换了地方就不开了
        self.terms.waits.take_if(|w| Some(&w.0) != self.place.as_ref());
        let due = self.terms.waits.is_some() || again.is_some_and(|at| at <= Instant::now());
        if self.terms.shown && self.terms.tab.is_none() && self.place.is_some() && (due || self.shell().is_none()) {
            let focused = self.terms.focused;
            self.open_terminal();
            self.terms.focused &= focused;
        }
        self.pick_eager();
    }

    /// 标签（同 Friday）：一个终端一个，自己的在前，智能体开的在后；放不下横着滚，「+」总在右边
    fn draw_tabs(&mut self, r: [f32; 4], right: f32, quads: &mut Vec<Quad>) {
        let (jobs, shells, y) = (self.jobs(), self.shells(), r[1] + self.bar() / 2.0 - 14.0);
        let plus = [right - 28.0, y, 28.0, 28.0];
        self.bar_sign(Icon::Plus, "再开一个终端", plus, look::SOFT, quads);
        self.hits.push((plus, Hit::NewTerminal));
        let left = self.bar_left(r);
        self.text.push(Src::Icon(Icon::Terminal, 16), left + 14.0, y + 6.0, NO_CLIP, look::DIM);
        let place = self.place.as_ref().map(Place::detail).unwrap_or_default();
        // 写什么、后面跟着什么；鼠标停上去说全的
        let over = |over: bool| if over { "（已退出）" } else { "" };
        let mine = shells.iter().map(|i| &self.terms.all[*i]).map(|m| {
            let (t, cut) = (&m.t, m.stay.as_ref().is_some_and(|s| !s.linked));
            let whole = if t.title.is_empty() { place.clone() } else { format!("{} · {place}", t.title) };
            (tab_name(&t.title).to_string(), if cut && !t.ended { "（断开了）" } else { over(t.ended) }, if cut && !t.ended { format!("{whole}\n里面的照跑，连上了接着看") } else { whole })
        });
        let theirs = jobs.iter().map(|j| (j.command.lines().next().unwrap_or(""), !j.running)).map(|(line, done)| (line.to_string(), over(done), line.to_string()));
        let tabs: Vec<(String, &str, String)> = mine.chain(theirs).collect();
        let on = match &self.terms.tab {
            Some(id) => jobs.iter().position(|j| j.id == *id).map(|k| k + shells.len()),
            None => self.shell_at().and_then(|at| shells.iter().position(|i| *i == at)),
        };
        let tails: Vec<Option<(u64, f32, f32)>> = tabs.iter().map(|t| (!t.1.is_empty()).then(|| self.text.label(t.1, 12.0, false, None))).collect();
        let tail = |i: usize| tails[i].map_or(0.0, |t| t.1);
        let faces: Vec<(u64, f32, f32)> = tabs.iter().enumerate().map(|(i, t)| self.text.label(&t.0, 12.0, false, Some(TAB - tail(i)))).collect();
        let wide: Vec<f32> = faces.iter().enumerate().map(|(i, f)| f.1 + 34.0 + tail(i)).collect();
        let area = [left + 36.0, plus[0] - 4.0];
        let ends: Vec<f32> = wide.iter().scan(0.0, |at, w| { *at += w + 2.0; Some(*at) }).collect();
        let (all, room) = (ends.last().copied().unwrap_or(0.0), area[1] - area[0]);
        // 换了看的那个：它露出来
        if self.terms.nth != on
            && let Some(i) = on
        {
            let from = if i > 0 { ends[i - 1] } else { 0.0 };
            self.terms.slide = self.terms.slide.min(from).max(ends[i] - room);
        }
        self.terms.nth = on;
        self.terms.slide = self.terms.slide.clamp(0.0, (all - room).max(0.0));
        let clip = [area[0], r[1], area[1], r[1] + self.bar()];
        for (i, (k, lw, lh)) in faces.into_iter().enumerate() {
            let x = area[0] + ends[i] - wide[i] - 2.0 - self.terms.slide;
            let tab = [x, y, wide[i], 28.0];
            // 露在外面的那一截才点得着
            let seen = |r: [f32; 4]| [r[0].max(clip[0]), r[1], (r[0] + r[2]).min(clip[2]) - r[0].max(clip[0]), r[3]];
            if seen(tab)[2] < 8.0 {
                continue;
            }
            let over = self.over(seen(tab));
            if on == Some(i) || over {
                quads.push(Quad::fill(tab, if on == Some(i) { look::FILL2 } else { look::FILL1 }, 6.0, clip));
            }
            self.hits.push((seen(tab), Hit::TerminalTab(i)));
            self.picked(seen(tab), on == Some(i));
            self.text.push(Src::Label(k), x + 9.0, y + (28.0 - lh) / 2.0, clip, if on == Some(i) { look::INK } else { look::DIM });
            if over {
                self.explain(&tabs[i].2, seen(tab), NO_CLIP);
            }
            if let Some((gone, ..)) = tails[i] {
                self.text.push(Src::Label(gone), x + 9.0 + lw, y + (28.0 - lh) / 2.0, clip, look::FAINT);
            }
            let b = [x + tab[2] - 23.0, y + 4.0, 20.0, 20.0];
            if (on == Some(i) || over) && seen(b)[2] > 12.0 {
                let busy = i.checked_sub(shells.len()).is_some_and(|k| jobs[k].running);
                self.small_sign(Icon::Close, if busy { "停掉这个命令" } else { "关掉这个终端" }, b, clip, look::DIM);
                self.hits.push((seen(b), Hit::ShutTab(i)));
            }
        }
    }

    pub fn draw_terminal(&mut self, r: [f32; 4], right: f32, quads: &mut Vec<Quad>) {
        self.terms.rect = r;
        self.draw_tabs(r, right, quads);
        let bar = self.bar();
        if self.terms.cw == 0.0 {
            self.terms.cw = self.text.mono_in(&"M".repeat(100), FONT, false).1 / 100.0;
        }
        let cw = self.terms.cw;
        // 单独的窗口里标题栏下面有一道线：字让开点
        let top = r[1] + bar + if self.cards.only.is_some() { 8.0 } else { 0.0 };
        let body = [r[0] + PAD, top, r[2] - PAD * 2.0, r[1] + r[3] - top - 10.0];
        self.terms.body = body;
        let focused = self.terms.focused && self.focused && !self.behind;
        let (own_at, tab) = (self.shell_at(), self.terms.tab.clone());
        let found = match &tab {
            Some(id) => self.terms.far.iter_mut().find(|f| f.0 == *id).map(|(_, t)| t),
            None => own_at.map(|at| &mut self.terms.all[at].t),
        };
        if let Some(t) = found {
            let more = t.settle((body[2] / cw) as usize, (body[3] / CELL_H) as usize);
            self.terms.cursor = t.draw(body, cw, focused, &mut self.text, quads);
            let (past, back) = {
                let term = t.term.lock();
                (term.grid().history_size() as f32, term.grid().display_offset() as f32)
            };
            let rails = self.rail_count();
            self.rail(Of::Term, [r[1] + bar, r[1] + r[3] - 12.0, r[0] + r[2] - 2.0], body[3], past * CELL_H + body[3], (past - back) * CELL_H);
            self.draw_rails(rails, quads);
            if more {
                self.wake_by(Instant::now() + SETTLE);
            }
        } else if self.terms.waits.is_some() {
            let (k, ..) = self.text.label(if self.aide.shells { "断着，连上了就开" } else { "正在连…" }, 13.0, false, None);
            self.text.push(Src::Label(k), body[0], body[1] + 2.0, NO_CLIP, look::DIM);
        }
    }

    /// 拖滚动条：0 是最早的，1 是最新的
    pub fn scroll_terminal(&mut self, part: f32) {
        let Some(t) = self.terminal() else { return };
        let mut term = t.term.lock();
        let want = (term.grid().history_size() as f32 * (1.0 - part)).round() as i32;
        let now = term.grid().display_offset() as i32;
        term.scroll_display(Scroll::Delta(want - now));
    }

    pub fn terminal_cursor(&self) -> [f32; 2] {
        self.terms.cursor
    }

    /// 按在终端里了回 true
    pub fn press_terminal(&mut self, x: f32, y: f32, button: MouseButton) -> bool {
        let r = self.terms.rect;
        self.terms.focused = self.card_on(Card::Term) && inside(r, x, y);
        if !self.terms.focused || y < r[1] + self.bar() {
            return false;
        }
        let clicks = self.clicked(x, y);
        let (body, cw, mods) = (self.terms.body, self.terms.cw, self.mods);
        let Some(t) = self.terminal() else { return true };
        let (p, side, row) = t.cell(body, cw, x, y);
        if (mods.super_key() || mods.control_key())
            && let Some(url) = t.link(p)
        {
            crate::open_url(&url);
            return true;
        }
        let code = match button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            _ => return true,
        };
        if !mods.shift_key() && t.report(code, true, p.column.0, row) {
            self.hold = Hold::TerminalMouse(code);
            return true;
        }
        if button == MouseButton::Left {
            let kind = [SelectionType::Simple, SelectionType::Semantic, SelectionType::Lines][clicks as usize - 1];
            let mut term = t.term.lock();
            match term.selection.as_mut().filter(|_| mods.shift_key()) {
                Some(s) => s.update(p, side),
                None => term.selection = Some(Selection::new(kind, p, side)),
            }
            drop(term);
            self.hold = Hold::Terminal;
        }
        true
    }

    pub fn paste_terminal(&mut self) {
        if let (Some(text), Some(t)) = (crate::copied(), self.terminal()) {
            t.paste(&text);
        }
    }

    /// 按着拖
    pub fn drag_terminal(&mut self, x: f32, y: f32) {
        let (body, cw) = (self.terms.body, self.terms.cw);
        match self.hold {
            Hold::Terminal => {
                let Some(t) = self.terminal() else { return };
                // 拖出上下边：跟着滚
                if y < body[1] || y > body[1] + body[3] {
                    t.term.lock().scroll_display(Scroll::Delta(if y < body[1] { 1 } else { -1 }));
                }
                let (p, side, _) = t.cell(body, cw, x, y);
                if let Some(s) = t.term.lock().selection.as_mut() {
                    s.update(p, side);
                }
            }
            Hold::TerminalMouse(code) => {
                let Some(t) = self.terminal() else { return };
                let (p, _, row) = t.cell(body, cw, x, y);
                t.report(code | 32, true, p.column.0, row);
            }
            _ => {}
        }
    }

    pub fn release_terminal(&mut self) {
        let (body, cw, (x, y)) = (self.terms.body, self.terms.cw, self.mouse);
        if let Hold::TerminalMouse(code) = self.hold
            && let Some(t) = self.terminal()
        {
            let (p, _, row) = t.cell(body, cw, x, y);
            t.report(code, false, p.column.0, row);
        }
    }

    /// 滚轮；不在终端上回 false
    pub fn wheel_terminal(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        if !self.card_on(Card::Term) || !inside(self.terms.rect, x, y) {
            return false;
        }
        if y < self.terms.rect[1] + self.bar() {
            self.terms.slide -= if dx.abs() > dy.abs() { dx } else { dy };
            return true;
        }
        let (body, cw) = (self.terms.body, self.terms.cw);
        let Some(t) = self.terminal() else { return true };
        t.wheel += dy / CELL_H;
        let lines = t.wheel.trunc() as i32;
        t.wheel -= lines as f32;
        if lines == 0 {
            return true;
        }
        let (p, _, row) = t.cell(body, cw, x, y);
        let mode = t.mode();
        let button = if lines > 0 { 64 } else { 65 };
        if mode.intersects(TermMode::MOUSE_MODE) && mode.contains(TermMode::SGR_MOUSE) {
            for _ in 0..lines.abs() {
                t.report(button, true, p.column.0, row);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            // less、man 这类：滚轮当上下键
            let one = if mode.contains(TermMode::APP_CURSOR) { "\x1bO" } else { "\x1b[" };
            t.out.put(format!("{one}{}", if lines > 0 { 'A' } else { 'B' }).repeat(lines.unsigned_abs() as usize).into_bytes());
        } else {
            t.term.lock().scroll_display(Scroll::Delta(lines));
        }
        true
    }

    /// 在终端里按的键；回 false 是界面的快捷键（⌘N 之类）
    pub fn terminal_key(&mut self, event: &KeyEvent) -> bool {
        if event.state != ElementState::Pressed {
            return true;
        }
        let mods = self.mods;
        // 界面的快捷键：mac 上是 ⌘，别的系统 Ctrl 归终端，加上 Shift 才是界面的
        let ours = if cfg!(target_os = "macos") { mods.super_key() } else { mods.control_key() && mods.shift_key() };
        if ours {
            return match &event.logical_key {
                Key::Character(c) => match c.to_lowercase().as_str() {
                    "c" => {
                        self.copy_picked();
                        true
                    }
                    "v" => {
                        self.paste_terminal();
                        true
                    }
                    "k" => {
                        if let Some(t) = self.terminal() {
                            t.term.lock().grid_mut().clear_history();
                            t.write([12]);
                        }
                        true
                    }
                    "a" | "x" | "z" => true,
                    _ => false,
                },
                Key::Named(NamedKey::Backspace) => {
                    if let Some(t) = self.terminal() {
                        t.write([21]);
                    }
                    true
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    if let Some(t) = self.terminal() {
                        t.write([1]);
                    }
                    true
                }
                Key::Named(NamedKey::ArrowRight) => {
                    if let Some(t) = self.terminal() {
                        t.write([5]);
                    }
                    true
                }
                _ => true,
            };
        }
        if event.logical_key == Key::Named(NamedKey::Enter) && self.terms.tab.is_none() && self.shell().is_some_and(|t| t.ended) {
            self.open_terminal();
            return true;
        }
        let page = match event.logical_key {
            Key::Named(NamedKey::PageUp) => Some(Scroll::PageUp),
            Key::Named(NamedKey::PageDown) => Some(Scroll::PageDown),
            _ => None,
        };
        let Some(t) = self.terminal() else { return true };
        if let Some(page) = page.filter(|_| mods.shift_key()) {
            t.term.lock().scroll_display(page);
            return true;
        }
        if t.ended {
            if self.terms.tab.is_none() && event.logical_key == Key::Named(NamedKey::Enter) {
                self.open_terminal();
            }
            return true;
        }
        if let Some(bytes) = bytes_of(&event.logical_key, event.text.as_deref(), mods, t.mode()) {
            t.write(bytes);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "要编好的 edith-friday"]
    fn a_shell_left_there_goes_on_without_the_line() {
        use crate::proto::{Conn, Incoming};
        struct Line {
            conn: Conn,
            list: Vec<Value>,
            asked: HashMap<u64, String>,
        }
        let mut w = crate::brain::tests::World::new("stay");
        w.hub = true;
        let host = Some("那台".to_string());
        let connect = || {
            let envs: Vec<_> = w.envs().into_iter().chain([("SHELL".to_string(), "/bin/sh".to_string())]).collect();
            let mut conn = Conn::spawn(crate::brain::tests::GATEWAY, &["--attach".into()], &envs, "网关".into(), || {}).unwrap();
            let want = conn.request("hello", crate::aide::greeting());
            loop {
                match conn.rx.recv_timeout(Duration::from_secs(40)).unwrap() {
                    Incoming::Reply { id, result } if id == want => {
                        let v = result.unwrap();
                        assert!(v["server"]["features"].as_array().unwrap().contains(&json!("shells")), "{v}");
                        return Line { conn, list: v["state"]["terminals"]["terminals"].as_array().unwrap().clone(), asked: HashMap::new() };
                    }
                    _ => {}
                }
            }
        };
        // 界面每帧做的
        let turn = |line: &mut Option<Line>, terms: &mut Terminals| {
            let Some(l) = line else { return assert!(terms.keep_up(&host, false, &[]).is_empty() && terms.sending().is_empty()) };
            match l.conn.rx.recv_timeout(Duration::from_millis(5)) {
                Ok(Incoming::Event { method, params }) if method == "terminals" => l.list = params["terminals"].as_array().unwrap().clone(),
                Ok(Incoming::Event { method, params }) if method == "term.output" => terms.output(params["id"].as_str().unwrap(), params["data"].as_str().unwrap()),
                Ok(Incoming::Reply { id, result }) => {
                    if let (Some(id), Ok(v)) = (l.asked.remove(&id), result) {
                        terms.attached(&id, &v);
                    }
                }
                _ => {}
            }
            for (method, params, id) in terms.keep_up(&host, true, &l.list) {
                l.asked.insert(l.conn.request(method, params), id);
            }
            for (method, params) in terms.sending() {
                l.conn.request(method, params);
            }
        };
        let until = |line: &mut Option<Line>, terms: &mut Terminals, what: &str, done: &dyn Fn(&Terminals, &[Value]) -> bool| {
            let t = Instant::now();
            while !done(terms, line.as_ref().map_or(&[], |l| &l.list)) {
                let screens: Vec<String> = terms.all.iter().map(|m| m.t.screen()).collect();
                assert!(t.elapsed().as_secs() < 40, "等不到：{what}\n{:?}\n{screens:?}", line.as_ref().map(|l| &l.list));
                turn(line, terms);
            }
        };
        let dir = w.root.join("work").to_string_lossy().into_owned();
        let place = Place { host: host.clone(), dir: dir.clone() };
        let mine = |id: &str, linked: bool, t: Terminal| Mine { place: place.clone(), win: Default::default(), seen: 1, born: Instant::now(), brief: false, tries: 0, again: None, t, stay: Some(Stay::new(id.into(), linked)) };
        let shows = |terms: &Terminals, i: usize, word: &str| terms.all[i].t.screen().contains(word);

        let (mut line, mut terms) = (Some(connect()), Terminals::default());
        for id in ["我-1", "我-2"] {
            terms.all.push(mine(id, true, Terminal::fresh(80, 24)));
            line.as_mut().unwrap().conn.request("term.open", json!({ "id": id, "workingDirectory": dir, "cols": 80, "rows": 24 }));
        }
        until(&mut line, &mut terms, "开好", &|_, list| list.len() == 2);
        terms.all[0].t.write("i=0; while [ $i -lt 70 ]; do i=$((i+1)); echo tick$i; sleep 0.1; done; echo all-$((40+2))\r");
        until(&mut line, &mut terms, "跑起来", &|t, _| shows(t, 0, "tick5\r") || shows(t, 0, "tick5"));
        // 正开着的，别的窗口不去接
        assert!(terms.left(&line.as_ref().unwrap().list, "我-", &dir).is_empty());
        // 卡片收着时左边列着它；停在提示符上的不列
        until(&mut line, &mut terms, "说得出在跑什么", &|t, list| t.afoot(&host, list, "我-", None).iter().any(|a| a.name == "sleep 0.1"));
        let seen = terms.afoot(&host, &line.as_ref().unwrap().list, "我-", None);
        assert_eq!((seen.len(), seen[0].id.as_str(), seen[0].name.as_str(), seen[0].running, &seen[0].place), (1, "我-1", "sleep 0.1", true, &place), "{seen:?}");
        assert!((crate::usage::now() - seen[0].since).abs() < 20, "{seen:?}");
        assert!(terms.afoot(&host, &line.as_ref().unwrap().list, "我-", Some(&place)).is_empty());

        let mut left = crate::news::Left::default();
        let mut hear = |list: &[Value]| left.hear("那台", list, opened);
        assert!(hear(&line.as_ref().unwrap().list).is_empty());

        // 线断了：看得见以前的；这时打的不算，连上了也不补
        line = None;
        turn(&mut line, &mut terms);
        assert!(shows(&terms, 0, "tick") && !terms.all[0].stay.as_ref().unwrap().linked);
        terms.all[0].t.write("echo lost-$((1+1))\r");
        // 断着时关掉一个：先记着
        let closed = terms.all.remove(1);
        terms.shut.push((host.clone(), "我-2".into(), false));
        drop(closed);
        std::thread::sleep(Duration::from_secs(4));

        // 连回来：断着的那会儿它跑完了
        line = Some(connect());
        until(&mut line, &mut terms, "接着看到跑完", &|t, _| shows(t, 0, "all-42"));
        until(&mut line, &mut terms, "关了的也关了", &|_, list| list.len() == 1);
        // 没看着时跑完的：看过了才不列
        until(&mut line, &mut terms, "跑完了还没看", &|t, list| t.afoot(&host, list, "我-", None).iter().any(|a| !a.running));
        // 断着时跑完的也叫一声，只叫一次
        let over = hear(&line.as_ref().unwrap().list);
        assert!(over.len() == 1 && over[0].id == "我-1" && over[0].place == place && (4..60).contains(&over[0].took), "{over:?}");
        assert!(hear(&line.as_ref().unwrap().list).is_empty());
        terms.all[0].stay.as_mut().unwrap().due = false;
        until(&mut line, &mut terms, "看过了", &|t, list| t.afoot(&host, list, "我-", None).is_empty());
        assert!(!terms.all[0].stay.as_ref().unwrap().due);
        terms.all[0].t.write("echo typed-$((2+3))\r");
        until(&mut line, &mut terms, "照样能打字", &|t, _| shows(t, 0, "typed-5"));
        assert!(!shows(&terms, 0, "lost"), "{}", terms.all[0].t.screen());

        // 程序关了再开：自己留下的认得出来；别人的要没人看着才接，别的目录的不接
        terms.all[0].t.write("sleep 300\r");
        until(&mut line, &mut terms, "又跑起来", &|t, list| t.afoot(&host, list, "我-", None).iter().any(|a| a.running && a.name == "sleep 300"));
        // 别的窗口开着的不列
        assert!(Terminals::default().afoot(&host, &line.as_ref().unwrap().list, "我-", None).is_empty());
        drop(terms);
        let mut terms = Terminals::default();
        let list = line.as_ref().unwrap().list.clone();
        assert_eq!(list[0]["watched"], true, "{list:?}");
        assert_eq!(terms.left(&list, "我-", &dir), ["我-1"]);
        assert!(terms.left(&list, "别人-", &dir).is_empty() && terms.left(&list, "我-", "/别处").is_empty());
        assert_eq!((terms.afoot(&host, &list, "我-", None).len(), terms.afoot(&host, &list, "别人-", None).len()), (1, 0));
        line = None;
        until(&mut line, &mut terms, "", &|_, _| true);
        std::thread::sleep(Duration::from_millis(500));
        line = Some(connect());
        assert_eq!(terms.left(&line.as_ref().unwrap().list, "别人-", &dir), ["我-1"]);
        assert_eq!(terms.afoot(&host, &line.as_ref().unwrap().list, "别人-", None)[0].name, "sleep 300");
        // 没有窗口开着它，也停得了；停了的不列。又跑起来的照样列，关得掉
        let a = terms.afoot(&host, &line.as_ref().unwrap().list, "别人-", None).remove(0);
        let (method, params) = terms.halt(&a).unwrap();
        line.as_mut().unwrap().conn.request(method, params);
        until(&mut line, &mut terms, "停了", &|_, list| list[0]["busy"] == false);
        let mut list = line.as_ref().unwrap().list.clone();
        assert!(list[0]["running"] == true && list[0]["stopped"] == true && terms.running(&list, "我-1").is_empty(), "{list:?}");
        // 那边记着是停掉的：别的电脑上、这个程序重开以后也不列
        assert!(terms.afoot(&host, &list, "别人-", None).is_empty());
        // 旧的后台程序不记：停它的这个程序自己记得
        list[0]["unseen"] = json!(true);
        assert_eq!(terms.afoot(&host, &list, "别人-", None).len(), 1);
        note_halt(&a);
        assert!(terms.afoot(&host, &list, "别人-", None).is_empty());
        let conn = &mut line.as_mut().unwrap().conn;
        conn.request("term.write", json!({ "id": "我-1", "data": BASE64_STANDARD.encode("sleep 200\r") }));
        conn.request("term.open", json!({ "id": "我-3", "workingDirectory": dir, "cols": 80, "rows": 24 }));
        until(&mut line, &mut terms, "又列着", &|t, list| list.len() == 2 && t.afoot(&host, list, "别人-", None).iter().any(|a| a.name == "sleep 200"));
        let now = terms.running(&line.as_ref().unwrap().list, "我-1").remove(0);
        assert!(now.name == "sleep 200" && now.since > a.since, "又跑起来的是另一件：{now:?} {a:?}");
        terms.shut.push((host.clone(), "我-3".into(), false));
        until(&mut line, &mut terms, "没开着的也关得掉", &|_, list| list.len() == 1 && list[0]["id"] == "我-1");
        terms.all.push(mine("我-1", false, Terminal::far()));
        until(&mut line, &mut terms, "接回来", &|t, _| shows(t, 0, "typed-5"));
        assert_eq!(terms.halt(&a).map(|told| told.0), Some("term.write"), "开着的也跟那台说：窗口这会儿连着的可能是别的机器");

        // 那边的后台程序没了：说一声，看到它时再开；上面的字留着
        let entry: Value = serde_json::from_slice(&std::fs::read(w.root.join("home/friday/serve.json")).unwrap()).unwrap();
        std::process::Command::new("kill").args(["-9", &entry["pid"].to_string()]).status().unwrap();
        until(&mut line, &mut terms, "说没了", &|t, _| t.all[0].t.ended);
        assert!(shows(&terms, 0, "那边的终端没了") && shows(&terms, 0, "typed-5") && terms.all[0].again.is_some() && terms.all[0].brief);
    }

    #[test]
    fn a_far_terminal_replays_then_follows() {
        let mut t = Terminal::far();
        // 以前的输出还没到，先来了新的；这时改大小也不算
        t.feed("后来的\r\n".as_bytes());
        t.resize(100, 40);
        assert!(t.sending("T1").is_empty());
        // 以前的输出里问过终端（ESC[6n 问光标在哪）：早有人回过了，不再回
        t.replay(40, 6, "\x1b[32m以前的\x1b[0m\x1b[6n\r\n".as_bytes());
        assert_eq!(t.screen().lines().map(str::trim_end).take(2).collect::<Vec<_>>(), ["以前的", "后来的"]);
        assert!(t.sending("T1").is_empty());
        // 往后问的回，打的字、改的大小排着等送
        t.feed(b"\x1b[6n");
        t.write("y");
        t.resize(50, 8);
        let sent = t.sending("T1");
        assert_eq!(sent.iter().map(|m| m.0).collect::<Vec<_>>(), ["term.write", "term.write", "term.resize"]);
        assert_eq!(sent[1].1, json!({ "id": "T1", "data": "eQ==" }));
        assert_eq!(sent[2].1, json!({ "id": "T1", "cols": 50, "rows": 8 }));
    }

    #[test]
    fn waits_until_the_size_settles() {
        let mut t = Terminal::far();
        t.replay(80, 24, b"");
        // 头一回要多大马上给；之后一路变着的只算最后停下的
        assert!(!t.settle(100, 30));
        assert_eq!(t.sending("T1").len(), 1);
        assert!((60..100).rev().all(|w| t.settle(w, 30)) && t.sending("T1").is_empty());
        std::thread::sleep(SETTLE);
        assert!(!t.settle(60, 30));
        assert_eq!(t.sending("T1"), [("term.resize", json!({ "id": "T1", "cols": 60, "rows": 30 }))]);
        // 变了又变回去：不用改
        assert!(t.settle(50, 30) && !t.settle(60, 30) && t.sending("T1").is_empty());
    }

    #[test]
    fn keys_become_what_shells_expect() {
        let (none, app) = (ModifiersState::empty(), TermMode::APP_CURSOR);
        let named = |k, m, mode| String::from_utf8(bytes_of(&Key::Named(k), None, m, mode).unwrap()).unwrap();
        assert_eq!(named(NamedKey::ArrowUp, none, TermMode::NONE), "\x1b[A");
        assert_eq!(named(NamedKey::ArrowUp, none, app), "\x1bOA");
        assert_eq!(named(NamedKey::ArrowUp, ModifiersState::CONTROL, app), "\x1b[1;5A");
        assert_eq!(named(NamedKey::ArrowLeft, ModifiersState::ALT, app), "\x1bb");
        assert_eq!(named(NamedKey::Tab, ModifiersState::SHIFT, app), "\x1b[Z");
        assert_eq!(named(NamedKey::Delete, none, app), "\x1b[3~");
        let typed = |c: &str, m| bytes_of(&Key::Character(c.into()), Some(c), m, app);
        assert_eq!(typed("c", ModifiersState::CONTROL), Some(vec![3]));
        assert_eq!(typed("好", none), Some("好".into()));
        assert_eq!(paint(Color::Indexed(196), Flags::empty()), 0xff0000);
        assert_eq!(paint(Color::Indexed(232), Flags::empty()), 0x080808);
    }

    #[test]
    fn names_a_tab_by_its_directory() {
        assert_eq!(tab_name("Administrator: C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"), "PowerShell");
        assert_eq!(tab_name("C:\\Windows\\system32\\conhost.exe"), "PowerShell");
        assert_eq!((tab_name("C:\\Windows\\system32\\cmd.exe"), tab_name("在编 a.exe 里")), ("cmd", "在编 a.exe 里"));
        let names = ["wang@mac:/a b/work", "wang@mac: ~", "npm run dev", "vim: a@b.txt", ""].map(tab_name);
        assert_eq!(names, ["work", "~", "npm run dev", "vim: a@b.txt", "终端"]);
    }

    #[test]
    fn no_shell_where_the_directory_is_gone() {
        let place = Place { host: None, dir: std::env::temp_dir().join("edith-没有这个").to_string_lossy().into_owned() };
        assert!(Terminal::open(&place, || {}).is_err_and(|e| e.to_string().contains("找不到了")));
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_runs_here_and_over_ssh() {
        let _alone = crate::net::FAKE_SSH.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("edith-term-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a b")).unwrap();
        let ssh = root.join("ssh");
        // 家目录也换掉：别碰这台真的
        std::fs::write(&ssh, format!("#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\necho \"到了 $2\"\nHOME='{}' SHELL=/bin/sh exec sh -c \"$3\"\n", root.display())).unwrap();
        std::process::Command::new("chmod").arg("+x").arg(&ssh).status().unwrap();
        unsafe {
            std::env::set_var("EDITH_SHELL", "/bin/sh");
            std::env::set_var("EDITH_SSH", &ssh);
        }
        let dir = root.join("a b").to_string_lossy().into_owned();
        for host in [None, Some("那台".to_string())] {
            let place = Place { host: host.clone(), dir: dir.clone() };
            let mut t = Terminal::open(&place, || {}).unwrap();
            t.resize(60, 10);
            let see = |t: &Terminal, what: &str| {
                let deadline = Instant::now() + crate::Duration::from_secs(10);
                while !t.screen().contains(what) {
                    assert!(Instant::now() < deadline, "没等到「{what}」：{}", t.screen());
                    std::thread::sleep(crate::Duration::from_millis(20));
                }
            };
            t.paste("printf '\\033[31m红\\033[0m %s\\n' \"$(basename \"$PWD\")\" http://a.b/c.\n");
            t.write("\r");
            see(&t, "红 a b");
            see(&t, "红 http://a.b/c.");
            if host.is_some() {
                see(&t, "到了 那台");
            }
            t.write("stty size; exit\r");
            see(&t, "10 60");
            let row = (0..10).find(|r| t.link(Point::new(Line(*r), Column(8))).as_deref() == Some("http://a.b/c")).expect("没认出网址");
            assert_eq!(t.link(Point::new(Line(row), Column(0))), None);
            let deadline = Instant::now() + crate::Duration::from_secs(10);
            while !t.ended && Instant::now() < deadline {
                t.poll();
                std::thread::sleep(crate::Duration::from_millis(20));
            }
            assert!(t.ended, "退了没认出来");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 在 PowerShell 里打几行，看列出来的是什么
    #[cfg(windows)]
    struct Shell(Terminals, std::cell::RefCell<crate::news::Left>);

    #[cfg(windows)]
    impl Shell {
        fn open() -> Shell {
            assert!(*crate::net::POWERSHELL);
            let place = Place { host: None, dir: std::env::temp_dir().to_string_lossy().into_owned() };
            let t = Terminal::open(&place, || {}).unwrap();
            let mut terms = Terminals::default();
            terms.all.push(Mine { place, win: Default::default(), seen: 1, born: Instant::now(), brief: false, tries: 0, again: None, t, stay: None });
            let shell = Shell(terms, Default::default());
            shell.ready();
            shell
        }

        /// 叫什么、在不在跑、是不是放到后台的
        fn list(&self) -> Vec<(String, bool, bool)> {
            self.0.doing().for_each(|a| _ = self.1.borrow_mut().note(a, true));
            self.0.afoot_here(None).into_iter().map(|a| (a.name, a.running, a.group > 0)).collect()
        }

        fn is(&self, want: &[(&str, bool, bool)]) {
            let t = Instant::now();
            while !self.list().iter().map(|(name, running, behind)| (name.as_str(), *running, *behind)).eq(want.iter().copied()) {
                assert!(t.elapsed().as_secs() < 120, "等不到 {want:?}：{:?}\n{}", self.list(), self.0.all[0].t.screen());
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        fn write(&self, text: &str) {
            self.0.all[0].t.write(format!("{text}\r"));
        }

        fn shows(&self, done: impl Fn(&str) -> bool) {
            let t = Instant::now();
            while !done(self.0.all[0].t.screen().trim_end()) {
                assert!(t.elapsed().as_secs() < 120, "还没好：{}", self.0.all[0].t.screen());
                std::thread::sleep(Duration::from_millis(100));
            }
        }

        fn ready(&self) {
            self.shows(|screen| screen.ends_with('>'));
            std::thread::sleep(Duration::from_millis(1500));
        }

        fn check(&self) -> bool {
            self.0.all[0].check(&[])
        }

        fn seen(&self) {
            self.0.all[0].t.peek.as_ref().unwrap().seen();
        }

        /// 停掉列着的头一条
        fn halt(&self) {
            let a = self.0.afoot_here(None).remove(0);
            assert!(a.stops && self.0.halt(&a).is_none(), "{a:?}");
            note_halt(&a);
        }
    }

    /// PowerShell 自己的命令、粘进来的几行、从这儿打开的窗口、放到后台的
    #[cfg(windows)]
    #[test]
    fn powershell_says_when_it_is_busy() {
        let shell = Shell::open();
        assert!(!shell.check());
        // 没有子进程的也看得到，停得下来
        let line = "while (1) { Start-Sleep -Milliseconds 200 }";
        shell.write(line);
        shell.is(&[(line, true, false)]);
        assert!(shell.check());
        shell.halt();
        shell.is(&[]);
        shell.ready();
        // 一口气粘进来的两行：各是各的
        shell.write("Start-Sleep 6; cmd /c exit 3\rStart-Sleep 7");
        shell.is(&[("Start-Sleep 6; cmd /c exit 3", true, false)]);
        shell.is(&[("Start-Sleep 7", true, false)]);
        let a = shell.0.afoot_here(None).remove(0);
        assert!(crate::usage::now() - a.since < 5, "{a:?}");
        shell.is(&[("Start-Sleep 7", false, false)]);
        assert_eq!(shell.0.afoot_here(None)[0].code, Some(0));
        shell.seen();
        // 打开一个窗口：不算在跑，关之前也不问
        shell.write("charmap");
        shell.ready();
        std::thread::sleep(Duration::from_secs(4));
        let (list, check) = (shell.list(), shell.check());
        let there = crate::net::output(std::process::Command::new("tasklist").args(["/fi", "imagename eq charmap.exe"])).unwrap();
        let _ = crate::net::output(std::process::Command::new("taskkill").args(["/f", "/im", "charmap.exe"]));
        assert!(list.is_empty() && !check && String::from_utf8_lossy(&there.stdout).contains("charmap.exe"), "{list:?} {check}");
        // 放到后台的单独列，停得下来；前台又打一条不受影响
        let (job, ping) = ("$j = Start-Job { Start-Sleep 300 }", "ping -n 5 127.0.0.1 > $null");
        shell.write(job);
        shell.is(&[(job, true, true)]);
        assert!(shell.check());
        assert_eq!(shell.0.all[0].going(&[]), [format!("后台：{job}")]);
        shell.write(ping);
        shell.is(&[(ping, true, false), (job, true, true)]);
        shell.is(&[(ping, false, false), (job, true, true)]);
        shell.seen();
        shell.is(&[(job, true, true)]);
        let group = shell.0.afoot_here(None)[0].group;
        assert!(crate::kids::name(group).is_some());
        shell.halt();
        shell.is(&[]);
        // 不问 $j.State：PowerShell 偶尔发觉不了它没了，一直说在跑
        assert_eq!(crate::kids::name(group), None);
        assert!(!shell.check());
    }

    /// 放到后台的成没成：Start-Job 只有没做成的说得准，别的程序问它自己
    #[cfg(windows)]
    #[test]
    fn powershell_hears_how_the_ones_behind_went() {
        let shell = Shell::open();
        let peek = shell.0.all[0].t.peek.as_ref().unwrap();
        for (line, code) in [("$j = Start-Job { Start-Sleep 8; throw 'no' }", Some(1)), ("$j = Start-Job { Start-Sleep 8; cmd /c exit 3 }", None), ("Start-Process -NoNewWindow cmd '/c ping -n 9 127.0.0.1 >nul & exit 5'", Some(5))] {
            shell.write(line);
            shell.is(&[(line, true, true)]);
            // 打了一半的字还在
            shell.0.all[0].t.write("'ha");
            shell.is(&[(line, false, true)]);
            // 一说跑完就带着
            assert_eq!(shell.0.afoot_here(None)[0].code, code, "{line}\n{}", shell.0.all[0].t.screen());
            shell.write("lf' + 'way'");
            shell.shows(|screen| screen.contains("\nhalfway"));
            shell.write("cls");
            shell.ready();
            shell.seen();
        }
        // 前台正忙时完的：先说跑完了，闲下来再补上
        // 前台等我们说了才完：慢的机器上后台那个要二十几秒
        let word = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let front = &format!("$x = [Net.Sockets.TcpClient]::new('127.0.0.1',{}).GetStream().ReadByte()", word.local_addr().unwrap().port());
        let job = "$j = Start-Job { Start-Sleep 8; throw 'no' }";
        shell.write(job);
        shell.is(&[(job, true, true)]);
        shell.write(front);
        shell.is(&[(front, true, false), (job, true, true)]);
        shell.is(&[(front, true, false), (job, false, true)]);
        std::io::Write::write_all(&mut word.accept().unwrap().0, b"x").unwrap();
        shell.is(&[(front, false, false), (job, false, true)]);
        let t = Instant::now();
        while peek.behind()[0].code != Some(1) {
            assert!(t.elapsed().as_secs() < 30, "没补上\n{}", shell.0.all[0].t.screen());
            std::thread::sleep(Duration::from_millis(50));
        }
        // 没有在跑的就不看着了；我们用的那些人看不到
        std::thread::sleep(Duration::from_secs(3));
        shell.write("cls; ''; \"left-$(@(Get-EventSubscriber -Force).Count)-$(@(Get-EventSubscriber).Count)-$(@(Get-Job).Count)\"");
        shell.shows(|screen| screen.contains("\nleft-0-0-3"));
    }

    /// 配置文件又读了一遍（把提示符、读一行的那个函数换掉了、去掉了）：不会一直当它在跑，再跑的也看得到
    #[cfg(windows)]
    #[test]
    fn powershell_reads_its_profile_again() {
        let one = |text: &str| {
            let profile = std::env::temp_dir().join(format!("edith-profile-{}.ps1", crate::proto::new_id()));
            std::fs::write(&profile, text).unwrap();
            let shell = Shell::open();
            // 慢的机器上这一行要好几秒：打出字来才算跑完
            shell.write(&format!("Set-ExecutionPolicy -Scope Process Bypass -Force; . '{}'; 'do' + 'ne'", profile.display()));
            shell.shows(|screen| screen.contains("\ndone"));
            shell.ready();
            let running = |want: bool| {
                let t = Instant::now();
                while shell.list().iter().any(|one| one.1) != want && t.elapsed().as_secs() < 20 {
                    std::thread::sleep(Duration::from_millis(50));
                }
                t.elapsed().as_secs() < 20
            };
            let idle = running(false);
            std::thread::sleep(Duration::from_secs(3));
            let still = shell.check();
            shell.write("ping -n 6 127.0.0.1 > $null; cmd /c exit 3");
            let after = (running(true), running(false));
            let _ = std::fs::remove_file(&profile);
            (idle, still, after, shell.0.doing().find_map(|a| a.failed()))
        };
        let all = ["function prompt { 'mine>' }", "Import-Module PSReadLine\nfunction prompt { 'both>' }", "Import-Module PSReadLine -Force\nfunction prompt { 'again>' }", "Remove-Module PSReadLine"];
        let seen: Vec<_> = std::thread::scope(|s| all.map(|text| s.spawn(move || one(text))).map(|t| t.join().unwrap()).into());
        assert_eq!(seen, [(true, false, (true, true), Some(3)); 4]);
    }

    /// 本机的：卡片收着时左边列着在跑的，跑完了看过才不列；叫一声；退了的不算
    #[test]
    fn a_command_here_is_listed_and_rings() {
        #[cfg(unix)]
        let _alone = crate::net::FAKE_SSH.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(windows)]
        assert!(*crate::net::POWERSHELL);
        // 照打的整行写：循环、一串的都是
        let (brief, long) = if cfg!(windows) { ("ping -n 6 127.0.0.1 > $null", "ping -n 300 127.0.0.1") } else { ("for i in 1 2 3; do sleep 1.5; done", "sleep 300") };
        // macOS 自带的 bash 太老，说不出打了什么；zsh 别读这台机器上人自己的配置
        let (second, empty) = (if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/bash" }, std::env::temp_dir().join(format!("edith-term-{}", crate::proto::new_id())));
        std::fs::create_dir_all(&empty).unwrap();
        let place = Place { host: None, dir: std::env::temp_dir().to_string_lossy().into_owned() };
        let mut terms = Terminals::default();
        for shell in ["/bin/sh", second] {
            // 不认识的 shell 说不出成没成
            if cfg!(unix) {
                unsafe { std::env::set_var("EDITH_SHELL", shell) };
                unsafe { std::env::set_var("ZDOTDIR", &empty) };
            }
            let t = Terminal::open(&place, || {}).unwrap();
            unsafe { std::env::remove_var("ZDOTDIR") };
            terms.all.push(Mine { place: place.clone(), win: Default::default(), seen: 1, born: Instant::now(), brief: false, tries: 0, again: None, t, stay: None });
        }
        let id = terms.all[1].id().unwrap().to_string();
        assert_ne!(terms.all[0].id(), Some(id.as_str()));
        let mut left = crate::news::Left::default();
        let mut rang = Vec::new();
        let mut until = |terms: &Terminals, what: &str, done: &dyn Fn(&[Afoot]) -> bool| {
            let t = Instant::now();
            loop {
                let list = terms.afoot_here(None);
                rang.extend(terms.doing().filter_map(|a| left.note(a, true)).map(|o| (o.id, o.name, o.place, o.took, o.code)));
                if done(&list) {
                    return std::mem::take(&mut rang);
                }
                assert!(t.elapsed().as_secs() < 120, "等不到：{what} {list:?}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        terms.all[1].t.write(format!("{brief}\r"));
        let on = until(&terms, "在跑", &|l| l.iter().any(|a| a.running && a.name == brief && a.id == id && a.place == place));
        assert!(on.is_empty() && terms.afoot_here(None).len() == 1 && terms.afoot_here(Some(&place)).is_empty());
        let over = until(&terms, "跑完了", &|l| l.iter().any(|a| !a.running));
        assert!(over.len() == 1 && over[0].0 == id && over[0].1 == brief && over[0].2 == place && (1..60).contains(&over[0].3) && over[0].4 == Some(0), "{over:?}");
        terms.all[1].t.peek.as_ref().unwrap().seen();
        assert!(until(&terms, "看过了", &|l| l.is_empty()).is_empty());
        // 出错的
        let (typed, want) = if cfg!(windows) { ("$env:FOO_TOKEN = 'abc'; ping -n 6 127.0.0.1; cmd /c exit 3", "$env:FOO_TOKEN = '••••'; ping -n 6 127.0.0.1; cmd /c exit 3") } else { ("FOO_TOKEN=abc sleep 4; (exit 3)", "FOO_TOKEN=•••• sleep 4; (exit 3)") };
        terms.all[1].t.write(format!("{typed}\r"));
        let over = until(&terms, "出错了", &|l| l.iter().any(|a| a.failed() == Some(3)));
        assert!(over.len() == 1 && over[0].1 == want && over[0].4 == Some(3), "{over:?}");
        terms.all[1].t.peek.as_ref().unwrap().seen();
        // 人自己看到的退出码还是原来的
        let (ask, want) = if cfg!(windows) { ("\"still $?\"", "still False") } else { ("echo \"still $?\"", "still 3") };
        terms.all[1].t.write(format!("{ask}\r"));
        until(&terms, "还是出错了", &|_| terms.all[1].t.screen().contains(want));
        // 从左边让它停：停了就不列了，也不叫
        terms.all[1].t.write(format!("{long}\r"));
        until(&terms, "跑个久的", &|l| l.iter().any(|a| a.running && a.name == long));
        let a = terms.afoot_here(None).remove(0);
        assert!(halted(&a).is_none() && terms.halt(&a).is_none());
        note_halt(&a);
        assert!(halted(&a).is_some() && terms.afoot_here(None).len() == 1);
        assert!(until(&terms, "停了", &|l| l.is_empty()).is_empty());
        assert!(terms.doing().any(|a| !a.running) && terms.leave().is_empty() && !terms.all[1].check(&[]), "停了的还算没看过");
        // 停过以后又跑的那条不是人停的：照样列、照样叫
        terms.all[1].t.write(format!("{brief}\r"));
        let over = until(&terms, "停过以后又跑完一条", &|l| l.iter().any(|a| !a.running));
        assert!(over.len() == 1 && over[0].1 == brief, "{over:?}");
        terms.all[1].t.peek.as_ref().unwrap().seen();
        #[cfg(unix)]
        {
            // 放到后台的循环也写整行；按 Ctrl+Z 停下的还叫原来的
            terms.all[1].t.write("while :; do sleep 0.5; done &\r");
            until(&terms, "后台的循环", &|l| l.iter().any(|a| a.running && a.group > 0));
            for _ in 0..150 {
                assert_eq!(terms.afoot_here(None).iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["while :; do sleep 0.5; done"]);
                std::thread::sleep(Duration::from_millis(20));
            }
            let a = terms.afoot_here(None).remove(0);
            terms.halt(&a);
            note_halt(&a);
            until(&terms, "循环停了", &|l| l.is_empty());
            let until = |what: &str, done: &dyn Fn(&[String]) -> bool| {
                let t = Instant::now();
                while !done(&terms.all[1].going(&[])) {
                    assert!(t.elapsed().as_secs() < 60, "等不到：{what} {:?}", terms.all[1].going(&[]));
                    std::thread::sleep(Duration::from_millis(20));
                }
            };
            terms.all[1].t.write("FOO=1 sleep 300\r");
            until("又跑", &|g| g == ["FOO=1 sleep 300"]);
            terms.all[1].t.write("\x1a");
            until("停着", &|g| g == ["停着：FOO=1 sleep 300"]);
            assert!(terms.afoot_here(None).is_empty(), "停着的说成跑完了：{:?}", terms.afoot_here(None));
            // 叫回来的那行是 fg：写它是什么
            terms.all[1].t.write("fg\r");
            until("回来", &|g| g == ["sleep 300"]);
            terms.all[1].t.write("\x03");
            until("都没了", &|g| g.is_empty());
        }
        // 正跑着就关了、退了：又跑起来的是另一件
        terms.all[1].t.write(format!("{long}\r"));
        until(&terms, "又在跑", &|l| l.iter().any(|a| a.running && a.name == long));
        let now = terms.running(&[], &id).remove(0);
        assert!(halted(&now).is_none() && now.name == long && now.since > a.since && terms.all[1].check(&[]), "{now:?} {a:?}");
        assert_eq!((terms.all[0].running(&[]), terms.all[0].check(&[])), (Vec::new(), false));
        // 窗口要关了：只交在跑的，接过去还是那一个
        let mut other = Terminals { all: terms.leave(), ..Default::default() };
        assert_eq!((terms.all.len(), other.all.len(), other.all[0].id(), other.afoot_here(None).len()), (1, 1, Some(id.as_str()), 1));
        assert!(terms.leave().is_empty());
        // 只有放到后台的：左边也列，关之前要问，窗口关了也交出去
        #[cfg(unix)]
        {
            terms.all[0].t.write("sleep 30 &\r");
            let t = Instant::now();
            while !terms.all[0].check(&[]) {
                assert!(t.elapsed().as_secs() < 20, "后台的没看到");
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(terms.all[0].going(&[]).last().map(String::as_str), Some("后台：sleep 30"));
            let a = terms.afoot_here(None).remove(0);
            assert!(a.running && a.group > 0 && a.name == "sleep 30" && terms.running(&[], &a.id) == [a.clone()], "{a:?}");
            // 跑完了列着、说一声，看过就不列；前台那件照旧各算各的
            terms.all[0].t.write("sleep 3 &\r");
            until(&terms, "又放一个", &|l| l.iter().filter(|a| a.running && a.group > 0).count() == 2);
            let over = until(&terms, "它完了", &|l| l.iter().any(|a| !a.running && a.name == "sleep 3"));
            assert!(over.len() == 1 && over[0].1 == "sleep 3" && (1..60).contains(&over[0].3), "{over:?}");
            assert_eq!(terms.afoot_here(None).len(), 2);
            terms.all[0].t.peek.as_ref().unwrap().seen();
            assert_eq!(terms.afoot_here(None), [a.clone()]);
            // 让它停：不列、不叫
            assert!(terms.halt(&a).is_none());
            note_halt(&a);
            assert!(halted(&a).is_some() && halted(&Afoot { group: 0, ..a.clone() }).is_none());
            assert!(until(&terms, "后台的停了", &|l| l.is_empty()).is_empty() && !terms.all[0].check(&[]));
            // 跑完了没看：窗口关了也交出去
            terms.all[0].t.write("sleep 3 &\r");
            until(&terms, "再放一个", &|l| l.iter().any(|a| a.running));
            until(&terms, "再完一个", &|l| l.iter().any(|a| !a.running));
            assert_eq!(terms.leave().len(), 1);
        }
        other.all[0].t.ended = true;
        assert!(other.afoot_here(None).is_empty() && other.doing().next().is_none() && !other.all[0].check(&[]) && other.leave().is_empty());
        // 远程的听那台说
        let mut far = Mine { stay: Some(Stay::new("t1".into(), true)), ..other.all.remove(0) };
        (far.t.ended, far.t.peek) = (false, None);
        let there = |busy: bool| json!({ "id": "t1", "conversationID": "", "running": true, "doing": "make", "directory": "/w", "busy": busy });
        assert!(far.running(&[there(true)]).iter().any(|a| a.name == "make") && far.check(&[there(true)]));
        assert!(!far.check(&[there(false)]) && !far.check(&[]));
        let behind = |busy: bool| {
            let mut t = there(busy);
            t["background"] = json!([{ "name": "npm run dev", "paused": false }, { "name": "vim a", "paused": true }]);
            t
        };
        // 不说是哪一组的（旧的后台程序）：关之前照问，左边不列
        assert!(far.check(&[behind(false)]) && far.running(&[behind(false)]).is_empty());
        assert_eq!(far.going(&[behind(true)]), ["make", "后台：npm run dev", "停着：vim a"]);
        // 旧的后台程序不遮密钥：这边再遮一遍
        let mut open = behind(true);
        (open["doing"], open["background"][0]["name"]) = (json!("A_TOKEN=abc make"), json!("run --api-key=abc"));
        (open["background"][0]["group"], open["stops"]) = (json!(5), json!(true));
        assert_eq!(far.going(std::slice::from_ref(&open)), ["A_TOKEN=•••• make", "后台：run --api-key=••••", "停着：vim a"]);
        assert_eq!(Afoot::of(None, &open).iter().map(|a| a.0.name.as_str()).collect::<Vec<_>>(), ["A_TOKEN=•••• make", "run --api-key=••••"]);
        other.all.push(far);
        assert!(other.leave().is_empty());

        // 远程放到后台的：在跑的、没看过的列着，停要跟那台说是哪一组。停着的不列
        let host = Some("那台".to_string());
        other.all[0].place = Place { host: host.clone(), dir: "/w".into() };
        let one = |group: u32, at: u32, unseen: bool| json!({ "group": group, "name": format!("后{group}"), "paused": group == 9, "since": format!("2026-12-28T10:00:{at:02}Z"), "unseen": unseen });
        let with = |on: Value, done: Value| {
            let mut t = there(false);
            (t["background"], t["finished"]) = (on, done);
            [t]
        };
        let lists = |terms: &Terminals, list: &[Value]| terms.afoot(&host, list, "我-", None).into_iter().map(|a| (a.group, a.running)).collect::<Vec<_>>();
        let list = with(json!([one(5, 1, false), one(9, 1, false)]), json!([one(3, 2, false), one(4, 3, true)]));
        // 还没接上：只信那台说的。接上之前看着时完的不列
        assert_eq!(lists(&other, &list), [(5, true), (4, false)]);
        other.keep_up(&host, true, &list);
        assert_eq!(lists(&other, &list), [(5, true), (4, false)]);
        let a = other.afoot(&host, &list, "我-", None).remove(0);
        assert!(!a.stops, "网关没说会停");
        let mut able = list.clone();
        able[0]["stops"] = json!(true);
        assert!(other.afoot(&host, &able, "我-", None).remove(0).stops && Afoot::of(None, &there(true))[0].0.stops);
        assert_eq!(other.halt(&a), Some(("term.stop", json!({ "id": "t1", "group": 5 }))));
        // 我们接着、卡片收着时完的也要列
        let list = with(Value::Null, json!([one(3, 2, false), one(4, 3, false), one(5, 9, false)]));
        other.keep_up(&host, true, &list);
        assert_eq!(lists(&other, &list), [(4, false), (5, false)]);
        // 看过了就不列；同一组号的下一件另算；让它停的不列
        other.all[0].saw(&list);
        assert_eq!(lists(&other, &list), []);
        let list = with(Value::Null, json!([one(5, 9, false), one(5, 30, false)]));
        assert_eq!(lists(&other, &list), [(5, false)]);
        note_halt(&a);
        assert_eq!(lists(&other, &list), []);
        // 别的客户端留着的：没人看着时完的才列
        other.all.clear();
        let mut list = with(json!([one(5, 1, false)]), json!([one(3, 2, false), one(4, 3, true)]));
        (list[0]["id"], list[0]["watched"]) = (json!("我-7"), json!(false));
        assert_eq!(lists(&other, &list), [(5, true), (4, false)]);
    }

    /// 别的电脑上让它停的，这边也知道正在停、没停下
    #[test]
    fn hears_a_stop_from_elsewhere() {
        let id = crate::proto::new_id();
        let now = |busy: bool, since: u32, asked: Value| {
            let t = json!({ "id": id, "conversationID": "", "directory": "/w", "running": true, "busy": busy, "doing": "make", "stopping": asked,
                "since": format!("2026-12-28T10:00:{since:02}Z"), "stops": true, "background": [{ "group": 5, "name": "npm run dev", "since": "2026-12-28T10:00:01Z", "stopping": asked }] });
            Afoot::of(Some("那台"), &t).into_iter().map(|a| a.0).collect::<Vec<_>>()
        };
        let long = |a: &Afoot, back: u64| {
            let key = (a.id.clone(), a.group);
            HALTED.lock().unwrap().get_mut(&key).unwrap().1 -= Duration::from_secs(back);
        };
        for n in [0, 1] {
            assert_eq!(halted(&now(true, 1, Value::Null)[n]), None);
            let a = &now(true, 1, json!("2026-12-28T10:00:03Z"))[n];
            assert!(halted(a).is_some_and(|t| t.as_secs() < 5));
            // 还是那一回：接着算；又让停了一回：从头算
            long(a, 20);
            assert!(halted(a).is_some_and(|t| t.as_secs() >= 20));
            let again = &now(true, 1, json!("2026-12-28T10:00:30Z"))[n];
            assert!(halted(again).is_some_and(|t| t.as_secs() < 5));
            // 自己让它停的，那台说回来：是同一回
            note_halt(a);
            long(a, 20);
            assert!(halted(again).is_some_and(|t| t.as_secs() >= 20));
        }
        // 停下了不提；又跑起一条，那是另一件
        assert!(halted(&now(false, 40, Value::Null)[0]).is_some());
        assert_eq!(halted(&now(true, 50, Value::Null)[0]), None);
        assert_eq!(halted(&now(false, 55, Value::Null)[0]), None);
    }

    /// 远程的没连上、用着用着断了：说清楚，也分得出过一会儿再连有没有用
    #[cfg(unix)]
    #[test]
    fn says_why_a_far_shell_is_gone() {
        let _alone = crate::net::FAKE_SSH.lock().unwrap_or_else(|e| e.into_inner());
        let ssh = std::env::temp_dir().join(format!("edith-gone-{}", std::process::id()));
        let place = Place { host: Some("那台".into()), dir: "/tmp".into() };
        for (said, away, shows) in [
            ("kex_exchange_identification: read: Connection reset by peer\nConnection reset by 10.0.0.1 port 22", true, "太多被它挡了"),
            ("me@那台: Permission denied (publickey).", false, "按回车再连"),
            ("一\n二\n三\nclient_loop: send disconnect: Broken pipe", false, "和 那台 断了，按回车再连"),
        ] {
            std::fs::write(&ssh, format!("#!/bin/sh\nprintf '%s\\n' '{}'\nexit 255\n", said.replace('\n', "' '"))).unwrap();
            std::process::Command::new("chmod").arg("+x").arg(&ssh).status().unwrap();
            unsafe { std::env::set_var("EDITH_SSH", &ssh) };
            let mut t = Terminal::open(&place, || {}).unwrap();
            t.resize(100, 10);
            let deadline = Instant::now() + crate::Duration::from_secs(10);
            while !t.ended && Instant::now() < deadline {
                t.poll();
                std::thread::sleep(crate::Duration::from_millis(20));
            }
            assert_eq!(t.code, Some(255));
            assert_eq!(t.cut_off("那台"), away, "{said}");
            let screen = t.screen();
            // 汉字占两格，第二格读出来是空的
            assert!(screen.replace(' ', "").contains(&shows.replace(' ', "")), "{screen}");
        }
        let _ = std::fs::remove_file(&ssh);
    }

    /// 说完就退的：最后说的那几行不能丢。别的子进程也在退（系统说「有一个退了」不分是谁，正好那时去问，它的话可能还没读）
    #[cfg(unix)]
    #[test]
    fn the_last_words_before_leaving_are_kept() {
        let _alone = crate::net::FAKE_SSH.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("EDITH_SHELL", "/bin/sh") };
        let place = Place { host: None, dir: std::env::temp_dir().to_string_lossy().into_owned() };
        let busy = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let going = busy.clone();
        let others = std::thread::spawn(move || {
            while going.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = std::process::Command::new("true").status();
            }
        });
        let mut lost = Vec::new();
        for _ in 0..40 {
            let mut t = Terminal::open(&place, || {}).unwrap();
            t.write("seq 1 500; echo la\"\"st; exit\r");
            let deadline = Instant::now() + crate::Duration::from_secs(20);
            while !t.ended && Instant::now() < deadline {
                t.poll();
                std::thread::sleep(crate::Duration::from_millis(5));
            }
            if !t.ended || !t.screen().contains("last") {
                lost.push(t.screen());
            }
        }
        busy.store(false, std::sync::atomic::Ordering::Relaxed);
        others.join().unwrap();
        assert!(lost.is_empty(), "丢了 {} 次：{}", lost.len(), lost[0]);
    }
}
