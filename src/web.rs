//! 智能体开的网页。浏览器在大脑那台机器上没有窗口地跑着，这里画它的画面，鼠标、键盘原样递过去；
//! 智能体要人登录、过验证时（browser_hand_over）就在这一页里做，做完点「好了」它接着干。

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use winit::event::{ElementState, KeyEvent, MouseButton};
use winit::keyboard::{Key, ModifiersState, PhysicalKey};

use crate::aide::Ask;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::pictures::LIVE;
use crate::{Composer, Hit, Hold, State, inside, look};

/// 鼠标动、滚轮多久递一次
const EACH: Duration = Duration::from_millis(25);
const MAC: bool = cfg!(target_os = "macos");
/// 键盘归网页：哪个输入框都不是
const PAGE: usize = usize::MAX;
/// 网页问你一句（prompt）时填的那个框；0 是地址栏
const REPLY: usize = 1;

#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Do {
    /// 看网页、不看了
    Toggle,
    /// 点在画面上
    Page,
    Tab(usize),
    Back,
    Reload,
    /// 要人做的做完了
    Done,
    /// 网页弹的框：确定、取消
    Answer(bool),
}

#[derive(Default)]
pub struct Web {
    /// 画面画在哪、里面算多大；给它留了多大地方
    body: [f32; 4],
    view: (f32, f32),
    room: (u32, u32),
    /// 攒着没递的：鼠标到哪了、滚了多少；上回什么时候递的
    moved: Option<(f32, f32)>,
    wheel: (f32, f32),
    sent: Option<Instant>,
    /// 连着点了几下、最后点在哪（输入法的候选框摆在那儿）
    clicks: u32,
    at: (f32, f32),
    composing: bool,
    /// 地址栏里写的是哪个标签的哪个网址
    address: (String, String),
    /// 网页正问着的那句话（框里填好了它给的默认的）
    asked: Option<String>,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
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
    pub fn at_web(&self) -> bool {
        self.page.as_ref().is_some_and(|p| matches!(p.kind, Kind::Web))
    }

    /// 键盘归网页吗
    pub fn in_web(&self) -> bool {
        self.at_web() && self.focus_id().is_none() && !self.in_terminal()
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
        self.aide.tell("操作网页", "browser.input", event);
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
        if self.at_web() && self.web_tab().is_none() {
            self.close_page();
        }
        let (w, h) = self.web.room;
        // 窗口收起了、全被挡住了：网页动着也不要画面，上一张留着
        let unseen = self.covered || self.hidden;
        let tab = self.web_tab().filter(|_| self.at_web() && w > 0 && !unseen).map(|t| text(t, "id").to_string());
        let scale = self.scale();
        // 两倍的画面大三倍：远程的线上照旧一倍，动起来不卡
        let sharp = scale > 1.2 && self.place.as_ref().is_some_and(|p| p.host.is_none());
        let want = tab.map(|id| (id, (w as f32 * scale) as u32, (h as f32 * scale) as u32));
        if self.aide.connected() && want != self.aide.watching {
            let had = std::mem::replace(&mut self.aide.watching, want.clone());
            if had.as_ref().map(|t| &t.0) != want.as_ref().map(|t| &t.0) && !self.in_sheet() && !unseen {
                self.pictures.drop_live();
            }
            match (want, had) {
                (Some((id, pw, ph)), _) => {
                    self.aide.tell("看网页", "browser.container", json!({ "tab": id, "width": w, "height": h }));
                    self.aide.tell("看网页", "browser.watch", json!({ "tab": id, "width": pw, "height": ph, "sharp": sharp }));
                }
                (None, Some((id, ..))) => self.aide.tell("看网页", "browser.unwatch", json!({ "tab": id })),
                _ => {}
            }
        }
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
        self.flush_web(false);
    }

    /// 键盘交给网页
    fn enter_web(&mut self) {
        self.side.leave();
        (self.telling, self.side.keying, self.find.typing, self.terms.focused) = (false, false, false, false);
        if let Some(p) = self.page.as_mut() {
            p.focus = PAGE;
        }
    }

    pub fn press_web(&mut self, what: Do) {
        match what {
            Do::Toggle if self.at_web() => self.page = None,
            Do::Toggle => {
                if let Some((id, _)) = self.handed() {
                    self.aide.tell("换网页", "browser.select", json!({ "tab": id }));
                }
                let mut p = Page::new(Kind::Web);
                p.fields = vec![Composer::new(&mut self.text.fs, 13.0), Composer::new(&mut self.text.fs, 13.0)];
                self.page = Some(p);
                (self.web.address, self.web.asked) = Default::default();
                self.enter_web();
            }
            Do::Page => {}
            Do::Tab(i) => {
                if let Some(id) = self.web_tabs().get(i).map(|t| t["id"].clone()) {
                    self.aide.tell("换网页", "browser.select", json!({ "tab": id }));
                }
                self.enter_web();
            }
            Do::Back | Do::Reload => {
                let Some(tab) = self.web_tab() else { return };
                let action = if what == Do::Back { "back" } else if tab["loading"] == true { "stop" } else { "reload" };
                let params = json!({ "tab": tab["id"], "action": action });
                self.aide.tell("操作网页", "browser.navigate", params);
                self.enter_web();
            }
            Do::Done => {
                let Some((id, _)) = self.handed() else { return };
                self.aide.tell("告诉它好了", "browser.handOverDone", json!({ "tab": id }));
                if self.at_web() {
                    self.page = None;
                }
                self.chat.at_bottom = true;
            }
            Do::Answer(yes) => {
                let Some(tab) = self.web_tab() else { return };
                let said = self.page.as_ref().and_then(|p| p.fields.get(REPLY)).map_or("", |f| &f.text);
                let params = json!({ "tab": tab["id"], "accept": yes, "text": said });
                self.aide.tell("回网页弹的框", "browser.dialog", params);
                self.enter_web();
            }
        }
    }

    /// 地址栏里、答网页的框里按了回车
    pub fn go_web(&mut self) {
        if self.focus_id() == Some(REPLY) {
            return self.press_web(Do::Answer(true));
        }
        let Some(url) = self.page.as_ref().and_then(|p| p.fields.first()).map(|f| f.text.trim().to_string()) else { return };
        if let Some(id) = self.web_tab().map(|t| t["id"].clone()).filter(|_| !url.is_empty()) {
            self.aide.tell("打开网页", "browser.navigate", json!({ "tab": id, "url": url }));
        }
        self.enter_web();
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
        let Some((_, reason)) = self.handed() else { return y };
        y -= 48.0;
        self.hand_bar([cr[0], y, cr[2], 40.0], &reason, true, quads);
        y
    }

    fn hand_bar(&mut self, r: [f32; 4], reason: &str, away: bool, quads: &mut Vec<Quad>) {
        quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL1, 1.0), 10.0, NO_CLIP));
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

    pub fn draw_web(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(tab) = self.web_tab().cloned() else { return };
        let (x, w, mut y) = (area[0] + 16.0, area[2] - 32.0, area[1] + 10.0);
        let now = (text(&tab, "id").to_string(), text(&tab, "url").to_string());
        let typing = self.focus_id() == Some(0);
        if now != self.web.address && !typing && let Some(f) = self.page.as_mut().and_then(|p| p.fields.first_mut()) {
            f.set(&now.1);
            f.layout(&mut self.text.fs, 4000.0);
            self.web.address = now;
        }
        self.button(x, y, "上一页", look::FILL2, look::SOFT, Hit::Web(Do::Back), quads);
        self.button(x + 34.0, y, if tab["loading"] == true { "停下" } else { "重新载入" }, look::FILL2, look::SOFT, Hit::Web(Do::Reload), quads);
        self.draw_field(0, [x + 70.0, y - 2.0, w - 106.0, 32.0], "网址", NO_CLIP, quads);
        self.button(x + w - 28.0, y, "关闭", look::FILL2, look::SOFT, Hit::ClosePicker, quads);
        y += 38.0;
        let tabs: Vec<(String, bool)> = self.web_tabs().iter().map(|t| (text(t, "title").to_string(), t["id"] == tab["id"])).collect();
        if tabs.len() > 1 {
            let each = (w / tabs.len() as f32).min(200.0);
            for (i, (title, on)) in tabs.iter().enumerate() {
                let r = [x + each * i as f32, y, each - 4.0, 26.0];
                if *on || inside(r, self.mouse.0, self.mouse.1) {
                    quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(if *on { look::FILL2 } else { look::FILL1 }, 1.0), 6.0, NO_CLIP));
                }
                self.words(title, 12.0, false, r[0] + 10.0, y + 5.0, r[2] - 20.0, NO_CLIP, if *on { look::INK } else { look::DIM });
                self.name(title, r, None);
                self.hits.push((r, Hit::Web(Do::Tab(i))));
            }
            y += 32.0;
        }
        // 登录常会另开一页：换到别的标签也留着
        if let Some((_, reason)) = self.handed() {
            self.hand_bar([x, y, w, 40.0], &reason, false, quads);
            y += 46.0;
        }
        let asks_words = text(&tab["dialog"], "type") == "prompt";
        let asked = asks_words.then(|| tab["dialog"].to_string());
        if asked != self.web.asked {
            // 刚问：填好它给的，直接就能打；答完了键盘还给网页
            if let Some(p) = self.page.as_mut() {
                if asks_words && let Some(f) = p.fields.get_mut(REPLY) {
                    f.set(text(&tab["dialog"], "defaultText"));
                    f.select(0, f.text.len());
                    p.focus = REPLY;
                } else if p.focus == REPLY {
                    p.focus = PAGE;
                }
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
        // 网页跟着这块地方变大小；智能体定了大小的（手机宽）按比例放进来
        let (room_w, room_h) = (w, (area[1] + area[3] - 14.0 - y).max(80.0));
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
        quads.push(Quad::new(body[0] - 1.0, body[1] - 1.0, body[2] + 2.0, body[3] + 2.0, rgba(look::FILL3, 1.0), 10.0, NO_CLIP));
        quads.push(Quad::new(body[0], body[1], body[2], body[3], rgba(look::BG, 1.0), 9.0, NO_CLIP));
        if self.pictures.live_size().is_some() {
            self.pictures.push(LIVE, false, body, NO_CLIP, 9.0);
        } else {
            let says = if self.aide.connected() { "正在等网页的画面…" } else { "和助手断开了，正在重新连…" };
            self.words(says, 13.0, false, body[0] + 20.0, body[1] + 18.0, body[2] - 40.0, NO_CLIP, look::DIM);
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
