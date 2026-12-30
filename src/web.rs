//! 智能体开的网页。浏览器在大脑那台机器上没有窗口地跑着，这里画它的画面，鼠标、键盘原样递过去；
//! 智能体要人登录、过验证时（browser_hand_over）就在这一页里做，做完点「好了」它接着干。

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use winit::event::{ElementState, KeyEvent, MouseButton};
use winit::keyboard::{Key, ModifiersState, PhysicalKey};

use crate::aide::Ask;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::cards::Card;
use crate::files::bytes;
use crate::proto::text;
use crate::icon::Icon;
use crate::pages::{REPLY, URL};
use crate::pictures::LIVE;
use crate::{Composer, Hit, Hold, State, inside, look};

/// 鼠标动、滚轮多久递一次
const EACH: Duration = Duration::from_millis(25);
/// 拖着边时，隔多久才改一次画面大小
const RESIZE: Duration = Duration::from_millis(120);
/// 下载最多列几个
const MOST: usize = 3;
const MAC: bool = cfg!(target_os = "macos");
/// 断着时跟在标签后面
const CUT: &str = "（断开了）";
/// 键盘归谁：网页，或者卡片上的哪个框（地址栏、网页问你一句时填的）
#[derive(Clone, Copy, PartialEq)]
pub enum Keys {
    Page,
    Field(usize),
}

#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Do {
    /// 看网页、不看了
    Toggle,
    /// 再开一页；关掉看着的这页
    New,
    Shut,
    /// 点在画面上
    Page,
    Tab(usize),
    Back,
    Reload,
    /// 要人做的做完了
    Done,
    /// 网页弹的框：确定、取消
    Answer(bool),
    /// 第几个下载：停下、打开、看它在哪、存到这台、不看了
    Halt(usize),
    Open(usize),
    Find(usize),
    Keep(usize),
    Drop(usize),
}

/// 网页里下的一个文件（文件在大脑那台机器上）
#[derive(Clone, Debug, PartialEq)]
pub struct Load {
    id: String,
    session: String,
    name: String,
    path: String,
    /// progress、done、failed
    state: String,
    part: f32,
    got: u64,
    /// 用户叫停了：等 Chrome 说停了就没了
    halted: bool,
    /// 说过下好了、没下成
    told: bool,
    /// 存到这台的哪了
    here: Option<String>,
}

/// 后台说下到哪了
pub fn heard(loads: &mut Vec<Load>, p: &Value) {
    let Some(id) = p["id"].as_str() else { return };
    let i = loads.iter().position(|l| l.id == id).unwrap_or_else(|| {
        loads.push(Load { id: id.into(), session: text(p, "conversationID").into(), name: String::new(), path: String::new(), state: String::new(), part: 0.0, got: 0, halted: false, told: false, here: None });
        loads.len() - 1
    });
    let l = &mut loads[i];
    (l.name, l.path, l.state) = (text(p, "name").into(), text(p, "path").into(), text(p, "state").into());
    (l.part, l.got) = (p["fraction"].as_f64().unwrap_or(0.0) as f32, p["received"].as_f64().unwrap_or(0.0) as u64);
    if l.halted && l.state != "progress" {
        loads.remove(i);
    }
}

/// 断过，又连上了：还在下的照后台现在说的；它也不知道了的（重启过、是旧的），不再当还在下
pub fn again(loads: &mut Vec<Load>, now: &Value) {
    let going: Vec<String> = loads.iter().filter(|l| l.state == "progress").map(|l| l.id.clone()).collect();
    for id in going {
        match now.as_array().into_iter().flatten().find(|p| p["id"] == *id) {
            Some(p) => heard(loads, p),
            None => loads.iter_mut().filter(|l| l.id == id).for_each(|l| (l.state, l.halted) = ("lost".into(), false)),
        }
    }
}

impl Load {
    /// 名字后面写什么
    fn says(&self) -> String {
        match self.state.as_str() {
            "done" if self.here.is_some() => "存在这台的「下载」里了".into(),
            "done" => "下好了".into(),
            "failed" => "没下成".into(),
            "lost" => "断开过，不知道下完没有".into(),
            _ if self.part > 0.0 => format!("{:.0}%", self.part * 100.0),
            _ if self.got > 0 => bytes(self.got),
            _ => "正在下".into(),
        }
    }
}

#[derive(Default)]
pub struct Web {
    pub shown: bool,
    pub keys: Option<Keys>,
    /// 地址栏、回网页问的话
    pub fields: Vec<Composer>,
    /// 刚自己要了一页
    asked_tab: Option<Instant>,
    /// 画面画在哪、里面算多大；给它留了多大地方
    body: [f32; 4],
    view: (f32, f32),
    room: (u32, u32),
    /// 攒着没递的：鼠标到哪了、滚了多少；上回什么时候递的
    moved: Option<(f32, f32)>,
    wheel: (f32, f32),
    sent: Option<Instant>,
    /// 上回什么时候说要多大的画面
    sized: Option<Instant>,
    /// 连着点了几下、最后点在哪（输入法的候选框摆在那儿）
    clicks: u32,
    at: (f32, f32),
    composing: bool,
    /// 地址栏里写的是哪个标签的哪个网址
    address: (String, String),
    /// 网页正问着的那句话（框里填好了它给的默认的）
    asked: Option<String>,
}

/// 按住的键，网关认 Qt 的写法
fn mods(m: ModifiersState) -> u32 {
    [(m.shift_key(), 0x0200_0000), (m.control_key(), 0x0400_0000), (m.alt_key(), 0x0800_0000), (m.super_key(), 0x1000_0000)].iter().filter(|k| k.0).map(|k| k.1).sum()
}

fn button(b: MouseButton) -> &'static str {
    match b {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
        _ => "none",
    }
}

/// 一个键在网页里叫什么：(key, code, 打出来的字)。光按着的 Shift 这些不递
fn key_name(key: &Key, code: PhysicalKey, typed: Option<&str>) -> Option<(String, String, String)> {
    let name = match key {
        Key::Character(c) => c.to_string(),
        Key::Named(n) => match format!("{n:?}").as_str() {
            "Shift" | "Control" | "Alt" | "Super" | "Meta" | "CapsLock" | "Fn" => return None,
            "Space" => " ".into(),
            n => n.into(),
        },
        _ => return None,
    };
    let code = if let PhysicalKey::Code(c) = code { format!("{c:?}") } else { String::new() };
    let typed = typed.filter(|t| *t == "\r" || !t.chars().any(char::is_control)).unwrap_or("").into();
    Some((name, code, typed))
}

impl State {
    /// 有网页可看，或者能自己开一页。断着的照上回说的
    pub fn can_web(&self) -> bool {
        !self.web_tabs().is_empty() || self.brain.current().is_some() && !self.aide.absent() && self.aide.browser["available"] == true
    }

    pub fn at_web(&self) -> bool {
        self.card_on(Card::Web) && !self.covered()
    }

    /// 键盘归网页吗
    pub fn in_web(&self) -> bool {
        self.web.keys == Some(Keys::Page) && self.at_web() && self.focus_id().is_none() && !self.in_terminal()
    }

    /// 这段会话开着的网页
    pub fn web_tabs(&self) -> Vec<&Value> {
        let Some(id) = self.brain.current() else { return Vec::new() };
        self.aide.browser["tabs"].as_array().into_iter().flatten().filter(|t| text(t, "conversationID").eq_ignore_ascii_case(id)).collect()
    }

    /// 正用着的那个；有等着人做的就是它
    fn web_tab(&self) -> Option<&Value> {
        let all = self.web_tabs();
        all.iter().find(|t| t["current"] == true).or(all.first()).copied()
    }

    /// 智能体要人在哪个网页里做什么
    fn handed(&self) -> Option<(String, String)> {
        self.web_tabs().iter().find_map(|t| Some((text(t, "id").to_string(), t["handOver"].as_str()?.to_string())))
    }

    pub fn wants_hand(&self) -> bool {
        self.handed().is_some()
    }

    fn input(&mut self, mut event: Value) {
        let Some((tab, ..)) = self.aide.watching.clone() else { return };
        event["tab"] = json!(tab);
        self.aide.ask("browser.input", event, Ask::Do("操作网页"));
    }

    /// 屏上的一点是网页里哪一点
    fn on_page(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let (b, v) = (self.web.body, self.web.view);
        (((x - b[0]) * v.0 / b[2].max(1.0)).clamp(0.0, v.0 - 1.0).round(), ((y - b[1]) * v.1 / b[3].max(1.0)).clamp(0.0, v.1 - 1.0).round())
    }

    fn mouse_event(&mut self, kind: &str, which: &str, at: (f32, f32)) {
        let (x, y) = self.on_page(at);
        self.input(json!({ "kind": "mouse", "type": kind, "x": x, "y": y, "button": which, "clicks": self.web.clicks, "modifiers": mods(self.mods) }));
    }

    /// 攒着的递过去；now：不等了（要按下、松开之前）
    fn flush_web(&mut self, now: bool) {
        if self.web.moved.is_none() && self.web.wheel == (0.0, 0.0) {
            return;
        }
        let due = self.web.sent.map(|t| t + EACH).filter(|t| !now && *t > Instant::now());
        if let Some(due) = due {
            return self.wake_by(due);
        }
        self.web.sent = Some(Instant::now());
        if let Some(at) = self.web.moved.take() {
            let held = if let Hold::Web(b) = self.hold { button(b) } else { "none" };
            self.mouse_event("move", held, at);
        }
        let (dx, dy) = std::mem::take(&mut self.web.wheel);
        if (dx, dy) != (0.0, 0.0) {
            let (x, y) = self.on_page(self.mouse);
            self.input(json!({ "kind": "wheel", "x": x, "y": y, "dx": dx, "dy": dy, "modifiers": mods(self.mods) }));
        }
    }

    pub fn follow_web(&mut self) {
        self.watch_web();
        if let Some(mut f) = self.aide.frame.take()
            && self.aide.watching.as_ref().is_some_and(|w| f["tab"] == w.0.as_str())
            && let Value::String(data) = f["data"].take()
        {
            self.pictures.live(data);
        }
        if let Some((picked, cut)) = self.aide.picked.take().filter(|p| !p.0.is_empty()) {
            self.copy(picked);
            if cut {
                for press in [true, false] {
                    self.input(json!({ "kind": "key", "press": press, "key": "Backspace", "code": "Backspace", "modifiers": 0 }));
                }
            }
        }
        self.tell_loads();
        self.flush_web(false);
    }

    /// 要正看着的那页的画面。卡片开了没有、多大，画的时候才定：画完再对一遍，不然要等后台随便来个消息才去要
    pub fn watch_web(&mut self) {
        let (w, h) = self.web.room;
        // 窗口收起了、全被挡住了：网页动着也不要画面，上一张留着
        let unseen = self.covered || self.hidden;
        let tab = self.web_tab().filter(|_| self.at_web() && w > 0 && !unseen).map(|t| text(t, "id").to_string());
        let scale = self.scale();
        // 两倍的画面大三倍：远程的线上照旧一倍，动起来不卡
        let sharp = scale > 1.2 && self.place.as_ref().is_some_and(|p| p.host.is_none());
        let want = tab.map(|id| (id, (w as f32 * scale) as u32, (h as f32 * scale) as u32));
        if self.aide.connected() && want != self.aide.watching {
            // 正拖着边：大小别一帧一改，那边每改一次都重排、重开画面
            let same = want.as_ref().map(|t| &t.0) == self.aide.watching.as_ref().map(|t| &t.0);
            if let Some(at) = self.web.sized.map(|t| t + RESIZE).filter(|at| same && *at > Instant::now()) {
                return self.wake_by(at);
            }
            self.web.sized = Some(Instant::now());
            let had = std::mem::replace(&mut self.aide.watching, want.clone());
            if had.as_ref().map(|t| &t.0) != want.as_ref().map(|t| &t.0) && !self.in_sheet() && !unseen {
                self.pictures.drop_live();
            }
            match (want, had) {
                (Some((id, pw, ph)), _) => {
                    self.aide.ask("browser.container", json!({ "tab": id, "width": w, "height": h }), Ask::Do("看网页"));
                    self.aide.ask("browser.watch", json!({ "tab": id, "width": pw, "height": ph, "sharp": sharp }), Ask::Do("看网页"));
                }
                (None, Some((id, ..))) => self.aide.ask("browser.unwatch", json!({ "tab": id }), Ask::Do("看网页")),
                _ => {}
            }
        }
    }

    /// 没看着网页时下好了、没下成：说一声
    fn tell_loads(&mut self) {
        let (now, seen) = (self.brain.current().map(str::to_string), self.at_web());
        let mut says = None;
        // 正看着别的会话：切回来再说
        for l in self.aide.loads.iter_mut().filter(|l| l.state != "progress" && !l.told && now.as_ref().is_some_and(|id| l.session.eq_ignore_ascii_case(id))) {
            l.told = true;
            if !seen {
                says = Some(format!("网页里的「{}」{}", l.name, l.says()));
            }
        }
        if let Some(says) = says {
            self.say(says);
        }
    }

    /// 那台的这个文件存到这台了
    pub fn brought(&mut self, path: &str, to: std::path::PathBuf) {
        for l in self.aide.loads.iter_mut().filter(|l| l.path == path) {
            l.here = Some(to.to_string_lossy().into_owned());
        }
    }

    /// 键盘交给网页
    pub fn enter_web(&mut self) {
        self.side.leave();
        (self.telling, self.side.keying, self.find.typing, self.terms.focused) = (false, false, false, false);
        self.web.keys = Some(Keys::Page);
    }

    /// 网页那张卡片打开了；一页都没有就开一页，光标放在地址栏
    pub fn open_web(&mut self) {
        while self.web.fields.len() < 2 {
            self.web.fields.push(Composer::new(&mut self.text.fs, 13.0));
        }
        (self.web.shown, self.web.address, self.web.asked) = (true, Default::default(), None);
        if let Some((id, _)) = self.handed().filter(|_| self.aide.connected()) {
            self.aide.ask("browser.select", json!({ "tab": id }), Ask::Do("换网页"));
        }
        self.enter_web();
        if self.web_tabs().is_empty() && self.cards.only.is_none() {
            self.new_web();
        }
    }

    fn new_web(&mut self) {
        let Some(id) = self.brain.current().map(str::to_string) else { return };
        if self.web.asked_tab.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            if !self.aide.order("开网页", "browser.open", json!({ "conversationID": id, "url": "about:blank" })) {
                return;
            }
            self.web.asked_tab = Some(Instant::now());
        }
        self.web.keys = Some(Keys::Field(URL));
    }

    pub fn press_web(&mut self, what: Do) {
        match what {
            // 一页都没有的要那台去开
            Do::Toggle if self.web_tabs().is_empty() && !self.cards.out.contains(&Card::Web) && !self.aide.connected() => self.aide.put_off(),
            Do::Toggle => self.toggle_card(Card::Web),
            Do::New => {
                self.web.asked_tab = None;
                self.new_web();
            }
            Do::Shut => {
                let Some(id) = self.web_tab().map(|t| t["id"].clone()) else { return };
                // 最后一页也关了：卡片收起，下次智能体开网页不自己冒出来
                if self.aide.order("关掉网页", "browser.close", json!({ "tab": id })) && self.web_tabs().len() == 1 && self.cards.only.is_none() {
                    self.shut_card(Card::Web);
                }
            }
            Do::Page => {}
            Do::Tab(i) => {
                let Some(id) = self.web_tabs().get(i).map(|t| t["id"].clone()) else { return };
                if self.aide.order("换网页", "browser.select", json!({ "tab": id })) {
                    self.enter_web();
                }
            }
            Do::Back | Do::Reload => {
                let Some(tab) = self.web_tab() else { return };
                let action = if what == Do::Back { "back" } else if tab["loading"] == true { "stop" } else { "reload" };
                let params = json!({ "tab": tab["id"], "action": action });
                if self.aide.order("操作网页", "browser.navigate", params) {
                    self.enter_web();
                }
            }
            Do::Done => {
                let Some((id, _)) = self.handed() else { return };
                if !self.aide.order("告诉它好了", "browser.handOverDone", json!({ "tab": id })) {
                    return;
                }
                if self.card_full() && self.cards.only.is_none() {
                    self.shut_card(Card::Web);
                }
                self.web.keys = None;
                self.chat.at_bottom = true;
            }
            Do::Halt(i) => {
                let Some(id) = self.aide.loads.get(i).map(|l| l.id.clone()) else { return };
                if self.aide.order("停下这个下载", "browser.cancelDownload", json!({ "id": id })) {
                    self.aide.loads[i].halted = true;
                }
            }
            Do::Open(i) | Do::Find(i) => {
                let Some(l) = self.aide.loads.get(i) else { return };
                let at = l.here.clone().unwrap_or_else(|| l.path.clone());
                if matches!(what, Do::Open(_)) { self.open_outside(&at) } else { crate::reveal(&at) }
            }
            Do::Keep(i) => {
                let Some(path) = self.aide.loads.get(i).map(|l| l.path.clone()) else { return };
                self.fetch_there(&path, true);
            }
            Do::Drop(i) if i < self.aide.loads.len() => drop(self.aide.loads.remove(i)),
            Do::Drop(_) => {}
            Do::Answer(yes) => {
                let Some(tab) = self.web_tab() else { return };
                let said = self.web.fields.get(REPLY - URL).map_or("", |f| &f.text);
                let params = json!({ "tab": tab["id"], "accept": yes, "text": said });
                if self.aide.order("回网页弹的框", "browser.dialog", params) {
                    self.enter_web();
                }
            }
        }
    }

    /// 地址栏里、答网页的框里按了回车
    pub fn go_web(&mut self) {
        if self.focus_id() == Some(REPLY) {
            return self.press_web(Do::Answer(true));
        }
        let Some(url) = self.web.fields.first().map(|f| f.text.trim().to_string()) else { return };
        let id = self.web_tab().map(|t| t["id"].clone()).filter(|_| !url.is_empty());
        // 没送出去：打的网址留着
        if id.is_none_or(|id| self.aide.order("打开网页", "browser.navigate", json!({ "tab": id, "url": url }))) {
            self.enter_web();
        }
    }

    // ---------------- 鼠标 ----------------

    /// 按在画面上了回 true
    pub fn press_on_web(&mut self, x: f32, y: f32, which: MouseButton) -> bool {
        if !self.at_web() || self.menu.is_some() || self.popup.is_some() || self.viewing.is_some() || button(which) == "none" {
            return false;
        }
        if self.hits.iter().rev().find(|h| inside(h.0, x, y)).map(|h| h.1) != Some(Hit::Web(Do::Page)) {
            return false;
        }
        self.enter_web();
        self.flush_web(true);
        self.web.clicks = self.clicked(x, y);
        self.web.at = (x, y);
        self.hold = Hold::Web(which);
        self.mouse_event("press", button(which), (x, y));
        true
    }

    pub fn move_on_web(&mut self, x: f32, y: f32) {
        if self.at_web() && (matches!(self.hold, Hold::Web(_)) || self.hold == Hold::None && inside(self.web.body, x, y)) {
            self.web.moved = Some((x, y));
            self.flush_web(false);
        }
    }

    pub fn release_web(&mut self) {
        if let Hold::Web(which) = self.hold {
            self.flush_web(true);
            self.hold = Hold::None;
            self.mouse_event("release", button(which), self.mouse);
        }
    }

    /// 滚轮；不在画面上回 false
    pub fn wheel_web(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        if !self.at_web() || self.viewing.is_some() || !inside(self.web.body, x, y) {
            return false;
        }
        self.web.wheel = (self.web.wheel.0 - dx, self.web.wheel.1 - dy);
        self.flush_web(false);
        true
    }

    // ---------------- 键盘 ----------------

    /// 按下、松开的键；回 false 是界面自己的（⌘W 之类）
    pub fn web_key(&mut self, event: &KeyEvent) -> bool {
        let down = event.state == ElementState::Pressed;
        let cmd = if MAC { self.mods.super_key() } else { self.mods.control_key() };
        if cmd && let Key::Character(c) = &event.logical_key {
            let c = c.to_lowercase();
            match c.as_str() {
                "a" | "z" | "y" => {}
                // 剪贴板是这台电脑的，不是大脑那台的
                "v" if down => {
                    if let Some(text) = crate::copied() {
                        self.type_web(text);
                    }
                    return true;
                }
                "c" | "x" if down && !self.aide.connected() => {
                    self.aide.put_off();
                    return true;
                }
                "c" | "x" if down => {
                    if let Some((tab, ..)) = self.aide.watching.clone() {
                        self.aide.ask("browser.selection", json!({ "tab": tab }), Ask::Picked(c == "x"));
                    }
                    return true;
                }
                "v" | "c" | "x" => return true,
                _ => return false,
            }
        }
        let typed = event.text.as_deref().filter(|_| down && !cmd && (MAC || !self.mods.control_key()));
        let Some((key, code, typed)) = key_name(&event.logical_key, event.physical_key, typed) else { return true };
        self.input(json!({ "kind": "key", "press": down, "key": key, "code": code, "text": typed, "modifiers": mods(self.mods) }));
        true
    }

    /// 输入法、粘贴来的一段字
    pub fn type_web(&mut self, text: String) {
        self.web.composing = false;
        if !text.is_empty() {
            self.input(json!({ "kind": "text", "text": text }));
        }
    }

    /// 输入法正在组的字：写进网页里
    pub fn compose_web(&mut self, text: String) {
        if !text.is_empty() || self.web.composing {
            self.web.composing = !text.is_empty();
            self.input(json!({ "kind": "compose", "text": text }));
        }
    }

    pub fn web_cursor(&self) -> (f32, f32) {
        self.web.at
    }

    // ---------------- 画 ----------------

    /// 输入框上面：它在等人去网页里做的事
    pub fn draw_handed(&mut self, cr: [f32; 4], mut y: f32, quads: &mut Vec<Quad>) -> f32 {
        let Some((_, reason)) = self.handed().filter(|_| !self.card_on(Card::Web)) else { return y };
        y -= 48.0;
        self.hand_bar([cr[0], y, cr[2], 40.0], &reason, true, quads);
        y
    }

    fn hand_bar(&mut self, r: [f32; 4], reason: &str, away: bool, quads: &mut Vec<Quad>) {
        quads.push(Quad::fill(r, look::FILL1, 10.0, NO_CLIP));
        let mut right = r[0] + r[2] - 6.0;
        let mut all = vec![("好了", if away { look::FILL2 } else { look::TINT }, Do::Done)];
        if away {
            all.push(("打开网页", look::TINT, Do::Toggle));
        }
        for (label, bg, what) in all {
            right -= self.button_w(label, Hit::Web(what), bg);
            self.button(right, r[1] + 6.0, label, bg, look::INK, Hit::Web(what), quads);
            right -= 6.0;
        }
        let lw = self.words("要你来", 12.0, false, r[0] + 14.0, r[1] + 12.0, 60.0, NO_CLIP, look::AMBER);
        let x = r[0] + 24.0 + lw;
        self.words(reason, 13.0, false, x, r[1] + 11.0, right - x - 8.0, NO_CLIP, look::INK);
    }

    /// 网页里下的文件，一个一行；画完到哪了
    fn draw_loads(&mut self, [x, mut y, w]: [f32; 3], quads: &mut Vec<Quad>) -> f32 {
        let Some(now) = self.brain.current().map(str::to_string) else { return y };
        let near = self.place.as_ref().is_some_and(|p| p.host.is_none());
        let mine: Vec<(usize, Load)> = self.aide.loads.iter().cloned().enumerate().filter(|(_, l)| !l.halted && l.session.eq_ignore_ascii_case(&now)).collect();
        for (i, l) in mine.into_iter().rev().take(MOST) {
            quads.push(Quad::fill([x, y, w, 40.0], look::FILL1, 10.0, NO_CLIP));
            let find = if cfg!(target_os = "macos") { "在访达里看" } else { "看它在哪" };
            let keep = self.keep_label(&l.path);
            let all = match l.state.as_str() {
                "progress" => vec![("停下", Do::Halt(i))],
                "done" if near || l.here.is_some() => vec![("关闭", Do::Drop(i)), (find, Do::Find(i)), ("打开", Do::Open(i))],
                "done" => vec![("关闭", Do::Drop(i)), (keep.as_str(), Do::Keep(i))],
                _ => vec![("关闭", Do::Drop(i))],
            };
            let mut right = x + w - 6.0;
            for (label, what) in all {
                right -= self.button_w(label, Hit::Web(what), look::FILL2);
                self.button(right, y + 6.0, label, look::FILL2, look::SOFT, Hit::Web(what), quads);
                right -= 6.0;
            }
            let says = l.says();
            let (key, sw, _) = self.text.label(&says, 12.0, false, None);
            let used = self.words(&l.name, 13.0, false, x + 14.0, y + 11.0, (right - x - 34.0 - sw).max(40.0), NO_CLIP, look::INK);
            self.text.push(crate::text::Src::Label(key), x + 24.0 + used, y + 12.0, NO_CLIP, if l.state == "failed" { look::AMBER } else { look::DIM });
            if l.state == "progress" && l.part > 0.0 {
                quads.push(Quad::fill([x + 14.0, y + 35.0, ((w - 28.0) * l.part).max(2.0), 2.0], look::ACCENT, 1.0, NO_CLIP));
            }
            y += 46.0;
        }
        y
    }

    /// 标题栏：一页一个标签
    fn draw_web_tabs(&mut self, r: [f32; 4], right: f32, now: &Value, quads: &mut Vec<Quad>) {
        let tabs: Vec<(String, bool)> = self.web_tabs().iter().map(|t| (text(t, "title").to_string(), t["id"] == now["id"])).collect();
        let (mut x, y) = (self.bar_left(r) + 8.0, r[1] + self.bar() / 2.0);
        let each = ((right - x - 34.0) / tabs.len() as f32).min(200.0);
        let cut = !self.aide.linked();
        for (i, (title, on)) in tabs.iter().enumerate() {
            let t = [x, y - 13.0, each - 4.0, 26.0];
            let over = self.over(t);
            if *on || over {
                quads.push(Quad::fill(t, if *on { look::FILL2 } else { look::FILL1 }, 6.0, NO_CLIP));
            }
            let title = if title.is_empty() { "新网页" } else { title };
            let shut = if *on && t[2] > 60.0 { 24.0 } else { 0.0 };
            let room = t[2] - 16.0 - shut;
            // 断着：画面停在断开前的样子（写法同终端的标签）
            let tail = if *on && cut { self.text.label(CUT, 12.0, false, None).1 } else { 0.0 };
            let used = self.words(title, 12.0, false, t[0] + 10.0, t[1] + 5.0, (room - tail).max(12.0), NO_CLIP, if *on { look::INK } else { look::DIM });
            if tail > 0.0 {
                self.words(CUT, 12.0, false, t[0] + 10.0 + used, t[1] + 5.0, tail, NO_CLIP, look::DIM);
                self.explain(&format!("{title}\n断开前的样子，连上了接着看"), t, NO_CLIP);
            } else {
                self.name(title, t, None);
            }
            self.hits.push((t, Hit::Web(Do::Tab(i))));
            if shut > 0.0 {
                let b = [t[0] + t[2] - 25.0, t[1] + 1.0, 24.0, 24.0];
                self.small_sign(Icon::Close, "关掉这一页", b, NO_CLIP, look::DIM);
                self.hits.push((b, Hit::Web(Do::Shut)));
            }
            x += each;
        }
        let b = [x, y - 14.0, 28.0, 28.0];
        self.bar_sign(Icon::Plus, "再开一页", b, look::SOFT, quads);
        self.hits.push((b, Hit::Web(Do::New)));
    }

    pub fn draw_web(&mut self, area: [f32; 4], right: f32, quads: &mut Vec<Quad>) {
        let only = self.cards.only.is_some();
        let (x, w, mut y) = (area[0] + 10.0, area[2] - 20.0, area[1] + self.bar() + if only { 8.0 } else { 0.0 });
        let Some(tab) = self.web_tab().cloned() else {
            let says = self.aide.awaits(if self.brain.current().is_some() { "这段会话没有开着的网页" } else { "正在连…" });
            self.words(&says, 13.0, false, x + 14.0, y + 10.0, w - 28.0, NO_CLIP, look::DIM);
            return;
        };
        self.draw_web_tabs(area, right, &tab, quads);
        let now = (text(&tab, "id").to_string(), text(&tab, "url").to_string());
        let typing = self.focus_id() == Some(URL);
        if now != self.web.address && (!typing || now.0 != self.web.address.0) && let Some(f) = self.web.fields.first_mut() {
            f.set(if now.1 == "about:blank" { "" } else { &now.1 });
            f.layout(&mut self.text.fs, 4000.0);
            self.web.address = now;
        }
        self.button(x, y, "上一页", look::FILL2, look::SOFT, Hit::Web(Do::Back), quads);
        self.button(x + 34.0, y, if tab["loading"] == true { "停下" } else { "重新载入" }, look::FILL2, look::SOFT, Hit::Web(Do::Reload), quads);
        self.draw_field(URL, [x + 70.0, y - 2.0, w - 70.0, 32.0], "网址", NO_CLIP, quads);
        y += 38.0;
        // 登录常会另开一页：换到别的标签也留着
        if let Some((_, reason)) = self.handed() {
            self.hand_bar([x, y, w, 40.0], &reason, false, quads);
            y += 46.0;
        }
        y = self.draw_loads([x, y, w], quads);
        let asks_words = text(&tab["dialog"], "type") == "prompt";
        let asked = asks_words.then(|| tab["dialog"].to_string());
        if asked != self.web.asked {
            // 刚问：填好它给的，直接就能打；答完了键盘还给网页
            if asks_words && let Some(f) = self.web.fields.get_mut(REPLY - URL) {
                f.set(text(&tab["dialog"], "defaultText"));
                f.select(0, f.text.len());
                self.web.keys = Some(Keys::Field(REPLY));
            } else if self.web.keys == Some(Keys::Field(REPLY)) {
                self.web.keys = Some(Keys::Page);
            }
            self.web.asked = asked;
        }
        if tab["dialog"].is_object() {
            quads.push(Quad::new(x, y, w, 40.0, rgba(look::FILL1, 1.0), 10.0, NO_CLIP));
            let mut right = x + w - 6.0;
            let asks = text(&tab["dialog"], "type") != "alert";
            for (label, bg, yes) in [("确定", look::TINT, true), ("取消", look::FILL2, false)].into_iter().filter(|b| asks || b.2) {
                right -= self.button_w(label, Hit::Web(Do::Answer(yes)), bg);
                self.button(right, y + 6.0, label, bg, look::INK, Hit::Web(Do::Answer(yes)), quads);
                right -= 6.0;
            }
            let says = format!("网页说：{}", text(&tab["dialog"], "message").split_whitespace().collect::<Vec<_>>().join(" "));
            let room = right - x - 22.0;
            let used = self.words(&says, 13.0, false, x + 14.0, y + 11.0, if asks_words { room * 0.5 } else { room }, NO_CLIP, look::INK);
            if asks_words {
                self.draw_field(REPLY, [x + 26.0 + used, y + 5.0, room - used - 12.0, 30.0], "回它什么", NO_CLIP, quads);
            }
            y += 46.0;
        }
        // 网页跟着这块地方变大小；智能体定了大小的（手机宽）按比例放进来。单独的窗口里铺到边
        let (x, w, gap) = if only { (area[0], area[2], 0.0) } else { (x, w, 10.0) };
        let (room_w, room_h) = (w, (area[1] + area[3] - gap - y).max(60.0));
        self.web.room = (room_w as u32, room_h as u32);
        let side = |i: usize, or: f32| tab["viewport"][i].as_f64().map_or(or, |v| v as f32).max(1.0);
        let mut view = (side(0, room_w), side(1, room_h));
        // 大小刚变、网页弹着框时，来的还是原来大小的画面：照画面的样子放，不压扁
        if let Some((pw, ph)) = self.pictures.live_size() {
            view.1 = view.0 * ph / pw;
        }
        let k = (room_w / view.0).min(room_h / view.1).min(1.0);
        let body = [x + ((room_w - view.0 * k) / 2.0).round(), y, view.0 * k, view.1 * k];
        (self.web.body, self.web.view) = (body, view);
        let round = if only { 0.0 } else { 9.0 };
        if !only {
            quads.push(Quad::new(body[0] - 1.0, body[1] - 1.0, body[2] + 2.0, body[3] + 2.0, rgba(look::FILL3, 1.0), 10.0, NO_CLIP));
        }
        quads.push(Quad::fill(body, look::BG, round, NO_CLIP));
        if self.pictures.live_size().is_some() {
            self.pictures.push(LIVE, false, body, NO_CLIP, round);
        } else {
            let says = self.aide.awaits("正在等网页的画面…");
            self.words(&says, 13.0, false, body[0] + 20.0, body[1] + 18.0, body[2] - 40.0, NO_CLIP, look::DIM);
        }
        self.name("网页的画面", body, None);
        self.hits.push((body, Hit::Web(Do::Page)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::{KeyCode, NamedKey};

    #[test]
    fn follows_what_a_page_downloads() {
        let mut all = Vec::new();
        let said = |state: &str, part: f32, got: u64| json!({ "id": "a", "conversationID": "X", "name": "报告.csv", "path": "/d/报告.csv", "state": state, "fraction": part, "received": got });
        for (p, says) in [(said("progress", 0.0, 0), "正在下"), (said("progress", 0.0, 2048), "2 KB"), (said("progress", 0.456, 9), "46%"), (said("done", 1.0, 9), "下好了"), (said("failed", 0.5, 9), "没下成")] {
            heard(&mut all, &p);
            assert_eq!((all.len(), all[0].says()), (1, says.to_string()));
        }
        // 叫停了的：停下来就没了，中间来的不再冒出来
        heard(&mut all, &said("progress", 0.5, 9));
        all[0].halted = true;
        heard(&mut all, &said("progress", 0.6, 9));
        assert!(all[0].halted);
        heard(&mut all, &said("failed", 0.6, 9));
        // 旧的后台程序不说是哪一个
        heard(&mut all, &json!({ "name": "x" }));
        assert_eq!(all, []);
        // 断过：还在下的照后台说的，它也不知道的就说不知道；下好了的不动
        heard(&mut all, &said("progress", 0.5, 9));
        again(&mut all, &json!([said("done", 1.0, 9)]));
        assert_eq!(all[0].says(), "下好了");
        again(&mut all, &Value::Null);
        assert_eq!(all[0].says(), "下好了");
        heard(&mut all, &said("progress", 0.5, 9));
        again(&mut all, &json!([{ "id": "别的" }]));
        assert_eq!(all[0].says(), "断开过，不知道下完没有");
        heard(&mut all, &said("progress", 0.7, 9));
        assert_eq!(all[0].says(), "70%");
    }

    #[test]
    fn names_keys_the_way_pages_do() {
        let name = |key: Key, code, typed| key_name(&key, PhysicalKey::Code(code), typed);
        let own = |a: &str, b: &str, c: &str| Some((a.to_string(), b.to_string(), c.to_string()));
        assert_eq!(name(Key::Character("a".into()), KeyCode::KeyA, Some("a")), own("a", "KeyA", "a"));
        assert_eq!(name(Key::Named(NamedKey::Enter), KeyCode::Enter, Some("\r")), own("Enter", "Enter", "\r"));
        assert_eq!(name(Key::Named(NamedKey::Backspace), KeyCode::Backspace, Some("\u{8}")), own("Backspace", "Backspace", ""));
        assert_eq!(name(Key::Named(NamedKey::ArrowLeft), KeyCode::ArrowLeft, None), own("ArrowLeft", "ArrowLeft", ""));
        assert_eq!(name(Key::Named(NamedKey::Space), KeyCode::Space, Some(" ")), own(" ", "Space", " "));
        assert_eq!(name(Key::Named(NamedKey::Shift), KeyCode::ShiftLeft, None), None);
        assert_eq!(mods(ModifiersState::SHIFT | ModifiersState::SUPER), 0x1200_0000);
    }
}
