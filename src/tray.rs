//! 菜单栏（Windows、Linux 是托盘）里常驻的图标：谁在等你、谁在跑、谁做完了没看过，终端里什么在跑、什么跑完了，点一下就到那里。
//! 有它在，关掉最后一个完整的窗口只是藏起来，会话和远程的连接都还在；退出在它的菜单里，或者 ⌘Q。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};

use crate::cards::Card;
use crate::peek::VAGUE;
use crate::places::Place;
use crate::term::Afoot;
use crate::windows::Post;
use crate::fleet::raw;
use crate::{App, State, UserEvent, machines, notify};

/// 每样最多列几条
const MOST: usize = 8;

/// 一段会话，或者终端里的一条命令
#[derive(Default, PartialEq, Clone, Debug, Serialize, Deserialize)]
struct Row {
    place: Option<Place>,
    id: String,
    /// id 是一个终端
    shell: bool,
    #[serde(skip)]
    title: String,
    /// 不在哪个窗口开着的目录里：写上是哪台、哪个目录
    #[serde(skip)]
    at: String,
}

impl Row {
    /// 在菜单里的编号：点的时候列表可能已经变了，所以记的是哪一条，不是第几条
    fn key(&self) -> String {
        format!("row:{}", serde_json::to_string(self).unwrap_or_default())
    }

    fn of(key: &str) -> Option<Row> {
        serde_json::from_str(key.strip_prefix("row:")?).ok()
    }
}

/// 菜单里有什么；变了才重做
#[derive(Default, PartialEq, Clone)]
struct Shown {
    waiting: Vec<Row>,
    working: Vec<Row>,
    done: Vec<Row>,
    /// 终端里的
    running: Vec<Row>,
    broke: Vec<Row>,
    over: Vec<Row>,
    update: Option<String>,
}

#[derive(Default)]
pub struct Tray {
    icon: Mark,
    shown: Option<Shown>,
    /// 没放上去几回了、什么时候再放
    failed: u32,
    again: Option<Instant>,
}

/// 图标自己
#[cfg(not(target_os = "linux"))]
#[derive(Default)]
struct Mark(Option<TrayIcon>);

#[cfg(not(target_os = "linux"))]
impl Mark {
    fn show(&mut self, now: &Shown) -> tray_icon::Result<()> {
        put(&mut self.0, now)
    }

    fn up(&self, now: &Shown) -> bool {
        self.0.as_ref().is_some_and(|t| there(t, now).is_ok())
    }
}

/// Linux 上放图标、换菜单要等桌面回话：刚登录、桌面还没摆好时它能很久不回，窗口不能跟着等，所以在自己的线程里
#[cfg(target_os = "linux")]
#[derive(Default)]
struct Mark {
    to: Option<std::sync::mpsc::Sender<Shown>>,
    up: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(target_os = "linux")]
impl Mark {
    fn show(&mut self, now: &Shown) -> tray_icon::Result<()> {
        let to = self.to.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel::<Shown>();
            let up = self.up.clone();
            std::thread::spawn(move || {
                let mut icon = None;
                while let Ok(now) = rx.recv() {
                    let now = rx.try_iter().last().unwrap_or(now);
                    if let Err(e) = put(&mut icon, &now) {
                        return eprintln!("放不了图标：{e}");
                    }
                    up.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            });
            tx
        });
        let _ = to.send(now.clone());
        Ok(())
    }

    fn up(&self, _: &Shown) -> bool {
        self.up.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// 图标在不在。Windows 的资源管理器没起来、正忙着时放不上去，也不说：改一下提示，改不了就是没在，
/// 请它照「任务栏重建了」那样自己再放一遍（还是同一个，人把它拖出来常显示的不会丢）
#[cfg(not(target_os = "linux"))]
fn there(t: &TrayIcon, now: &Shown) -> tray_icon::Result<()> {
    let ask = || t.set_tooltip(Some(now.tip()));
    #[cfg(windows)]
    if ask().is_err() {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{RegisterWindowMessageW, SendMessageW};
        unsafe { SendMessageW(HWND(t.window_handle()), RegisterWindowMessageW(windows::core::w!("TaskbarCreated")), Some(WPARAM(0)), Some(LPARAM(0))) };
    }
    ask()
}

/// 菜单正开着：这时换菜单，macOS 会把开着的那个关掉，等它关了再换。别的系统上换了不碍事
#[cfg(target_os = "macos")]
fn menu_open() -> bool {
    let mode = objc2_foundation::NSRunLoop::currentRunLoop().currentMode();
    mode.is_some_and(|m| &*m == unsafe { objc2_app_kit::NSEventTrackingRunLoopMode })
}

#[cfg(not(target_os = "macos"))]
fn menu_open() -> bool {
    false
}

/// 没有就放一个，有就换成现在的样子
fn put(icon: &mut Option<TrayIcon>, now: &Shown) -> tray_icon::Result<()> {
    let face = picture(!now.waiting.is_empty());
    // Linux 上这是它的名字：桌面拿去给读屏念、列在托盘的设置里
    let title = if cfg!(target_os = "linux") { "EDITH".into() } else { now.title() };
    if let Some(t) = icon {
        t.set_menu(Some(Box::new(now.menu())));
        #[cfg(target_os = "linux")]
        t.set_tooltip(Some(now.tip()))?;
        #[cfg(not(target_os = "linux"))]
        there(t, now)?;
        t.set_title(Some(title));
        if !cfg!(target_os = "macos") {
            t.set_icon(face)?;
        }
        return Ok(());
    }
    let mut b = TrayIconBuilder::new().with_id("edith-desktop").with_menu(Box::new(now.menu())).with_tooltip(now.tip()).with_menu_on_left_click(cfg!(target_os = "macos"));
    if let Some(face) = face {
        #[cfg(target_os = "macos")]
        let made = b.with_icon_templated(face);
        #[cfg(not(target_os = "macos"))]
        let made = b.with_icon(face);
        b = made;
    }
    let t = b.build()?;
    t.set_title(Some(title));
    let _t = icon.insert(t);
    #[cfg(windows)]
    there(_t, now)?;
    Ok(())
}

impl Shown {
    fn groups(&self) -> [(&'static str, &Vec<Row>); 6] {
        [
            ("等你", &self.waiting),
            ("在跑", &self.working),
            ("终端里在跑", &self.running),
            ("终端里出错了，还没看", &self.broke),
            ("做完了，还没看", &self.done),
            ("终端里跑完了，还没看", &self.over),
        ]
    }

    fn menu(&self) -> Menu {
        let menu = Menu::new();
        let line = |id: &str, text: &str, on: bool| drop(menu.append(&MenuItem::with_id(id, text, on, None)));
        for (name, rows) in self.groups().into_iter().filter(|g| !g.1.is_empty()) {
            line("", &format!("{name} {}", rows.len()), false);
            for row in rows.iter().take(MOST) {
                line(&row.key(), &format!("    {}{}", short(&row.title), row.at), true);
            }
        }
        if self.groups().iter().all(|g| g.1.is_empty()) {
            line("", "没有在跑的", false);
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let line = |id: &str, text: &str| drop(menu.append(&MenuItem::with_id(id, text, true, None)));
        line("show", "打开 EDITH");
        line("new", "新对话");
        if let Some(tag) = &self.update {
            line("update", &format!("更新到 {tag} 并重启"));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id("quit", "退出", true, None));
        menu
    }

    /// 图标旁边写的（只有 macOS 写得了）
    fn title(&self) -> String {
        match (self.waiting.len(), self.working.len() + self.running.len()) {
            (0, 0) => String::new(),
            (0, n) => n.to_string(),
            (n, _) => format!("等你 {n}"),
        }
    }

    fn tip(&self) -> String {
        let said: Vec<String> = self.groups().iter().filter(|g| !g.1.is_empty()).map(|(name, rows)| format!("{name} {}", rows.len())).collect();
        if said.is_empty() { "EDITH".into() } else { format!("EDITH：{}", said.join("，")) }
    }
}

/// 菜单里的标题：不要太长；& 在菜单里是快捷键的记号，写两个才是它自己
fn short(title: &str) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = title.chars().take(28).collect();
    let cut = if cut.is_empty() { "没有标题".into() } else if cut.len() < title.len() { cut + "…" } else { cut };
    cut.replace('&', "&&")
}

/// macOS 是一张黑的、系统按菜单栏的深浅换颜色；别处是彩色的，有等你的右下角点一个橙点
fn picture(dot: bool) -> Option<Icon> {
    if cfg!(target_os = "macos") {
        let img = image::load_from_memory(include_bytes!("../assets/tray.png")).ok()?.into_rgba8();
        let (w, h) = img.dimensions();
        return Icon::from_rgba_with_scale(img.into_raw(), w, h, 2.0).ok();
    }
    let img = image::load_from_memory(include_bytes!("../assets/icon-256.png")).ok()?.into_rgba8();
    let mut img = image::imageops::resize(&img, 32, 32, image::imageops::FilterType::Lanczos3);
    if dot {
        for (x, y, p) in img.enumerate_pixels_mut() {
            let far = ((x as f32 - 23.5).powi(2) + (y as f32 - 23.5).powi(2)).sqrt();
            if far < 8.5 {
                *p = if far < 7.0 { image::Rgba([0xF0, 0x8A, 0x24, 255]) } else { image::Rgba([0, 0, 0, 0]) };
            }
        }
    }
    Icon::from_rgba(img.into_raw(), 32, 32).ok()
}

/// 点了图标、点了菜单、点了程序坞：送进事件循环
pub fn listen(proxy: &EventLoopProxy<(u32, UserEvent)>) {
    let p = proxy.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| drop(p.send_event((0, UserEvent::Tray(e.id.0)))))));
    let p = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        // macOS 左键就是菜单
        if !cfg!(target_os = "macos") && matches!(e, TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) {
            let _ = p.send_event((0, UserEvent::Tray("show".into())));
        }
    }));
    #[cfg(target_os = "macos")]
    dock::listen(proxy.clone());
}

/// 窗口都藏起来时点程序坞的图标：系统问一句「要不要重新打开」，winit 没接，给它的代理补上
#[cfg(target_os = "macos")]
mod dock {
    use std::sync::OnceLock;

    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2_foundation::NSAppleEventManager;
    use winit::event_loop::EventLoopProxy;

    use crate::UserEvent;

    static TO: OnceLock<EventLoopProxy<(u32, UserEvent)>> = OnceLock::new();

    unsafe extern "C-unwind" fn reopen(_: *mut AnyObject, _: Sel, _: *mut AnyObject, visible: Bool) -> Bool {
        if !visible.as_bool()
            && let Some(p) = TO.get()
        {
            let _ = p.send_event((0, UserEvent::Tray("show".into())));
        }
        Bool::YES
    }

    /// ⌘Q、菜单和程序坞里的「退出」不经过事件循环：丢得了东西的（ask.rs），先不退（0），去问一声。注销、关机不拦（那时带着为什么退）
    unsafe extern "C-unwind" fn quit(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> usize {
        let leaving = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent().is_some_and(|e| {
            let why: *mut AnyObject = unsafe { objc2::msg_send![&*e, attributeDescriptorForKeyword: u32::from_be_bytes(*b"why?")] };
            !why.is_null()
        });
        let Some(p) = TO.get().filter(|_| !leaving && crate::ask::holds()) else { return 1 };
        let _ = p.send_event((0, UserEvent::Tray("quit".into())));
        0
    }

    pub fn listen(proxy: EventLoopProxy<(u32, UserEvent)>) {
        let _ = TO.set(proxy);
        let Some(class) = AnyClass::get(c"WinitApplicationDelegate") else { return };
        let class = std::ptr::from_ref(class).cast_mut();
        // 参数和类型串对得上 applicationShouldHandleReopen:hasVisibleWindows: 和 applicationShouldTerminate:
        unsafe {
            let imp: Imp = std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, Bool) -> Bool, Imp>(reopen);
            objc2::ffi::class_addMethod(class, objc2::sel!(applicationShouldHandleReopen:hasVisibleWindows:), imp, c"B@:@B".as_ptr());
            let imp: Imp = std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize, Imp>(quit);
            objc2::ffi::class_addMethod(class, objc2::sel!(applicationShouldTerminate:), imp, c"Q@:@".as_ptr());
        }
    }
}

/// Linux 的桌面不一定有放图标的地方（GNOME 要装扩展）：没有就别藏，不然找不回来
#[cfg(target_os = "linux")]
fn seen() -> bool {
    let ask = || -> zbus::Result<bool> {
        let bus = zbus::blocking::connection::Builder::session()?.method_timeout(Duration::from_secs(1)).build()?;
        let name = "org.kde.StatusNotifierWatcher";
        zbus::blocking::Proxy::new(&bus, name, "/StatusNotifierWatcher", name)?.get_property("IsStatusNotifierHostRegistered")
    };
    ask().unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
fn seen() -> bool {
    true
}

impl App {
    /// 每批事件之后：该有就有、该没就没，菜单跟着会话变
    pub fn follow_tray(&mut self) {
        let Some(st) = self.windows.first() else { return };
        if !st.kept.borrow().tray() || self.o.quit_after.is_some() || self.o.bench.is_some() || self.o.shot.is_some() {
            self.tray = Tray::default();
            return;
        }
        if self.tray.again.is_some_and(|at| Instant::now() < at) || menu_open() {
            return;
        }
        let now = self.look_tray();
        if self.tray.shown.as_ref() == Some(&now) {
            return;
        }
        if let Err(e) = self.tray.icon.show(&now) {
            // 过会儿再放：3 秒、6 秒……最多隔一分钟
            let wait = Duration::from_secs((3 << self.tray.failed.min(5)).min(60));
            eprintln!("放不了图标，{} 秒后再放：{e}", wait.as_secs());
            (self.tray.failed, self.tray.again, self.tray.shown) = (self.tray.failed + 1, Some(Instant::now() + wait), None);
            return crate::later(wait, UserEvent::Wake, &Post { proxy: self.proxy.clone(), win: 0 });
        }
        (self.tray.failed, self.tray.again, self.tray.shown) = (0, None, Some(now));
    }

    /// 关了窗口还在不在。图标没放上的不能藏起来，不然找不回来
    pub fn stays(&self) -> bool {
        self.tray.icon.up(&self.look_tray()) && seen()
    }

    fn look_tray(&self) -> Shown {
        let mut now = Shown::default();
        let mut places = Vec::new();
        for st in &self.windows {
            now.update = now.update.or(st.update.ready().map(|u| u.tag.clone()));
            // 几个窗口开着同一个地方：看一个就够（完整的那个知道哪些没看过，先看它）
            if st.alone.is_some() && self.windows.iter().any(|s| s.alone.is_none() && s.place == st.place) || places.contains(&&st.place) {
                continue;
            }
            places.push(&st.place);
            let b = &st.brain;
            let row = |id: &str| Row { place: st.place.clone(), id: id.into(), title: b.summaries.iter().find(|s| s.id == id).map_or(String::new(), |s| s.title.clone()), ..Row::default() };
            for id in b.approvals.iter().map(|a| &a.session).chain(b.questions.iter().map(|q| &q.session)) {
                if !now.waiting.iter().any(|r| r.place == st.place && r.id == *id) {
                    now.waiting.push(row(id));
                }
            }
            for s in &b.summaries {
                if now.waiting.iter().any(|r| r.place == st.place && r.id == s.id) {
                    continue;
                }
                if s.working {
                    now.working.push(row(&s.id));
                } else if b.unseen.contains(&s.id) {
                    now.done.push(row(&s.id));
                }
            }
        }
        // 别的目录、别的机器上的：状态板知道
        let at = |place: &Place| format!(" · {}", place.host.as_ref().map_or_else(|| place.name(), |h| machines::title(h)).replace('&', "&&"));
        let mut far: Vec<(Place, &str)> = Vec::new();
        for st in self.windows.iter().filter(|s| s.alone.is_none()) {
            for (place, s, said) in st.stirring() {
                let id = raw(&s.id);
                if far.iter().any(|f| f.1 == id && f.0 == place) || self.covered(&place) {
                    continue;
                }
                let row = Row { place: Some(place.clone()), id: id.into(), title: s.title.clone(), at: at(&place), ..Row::default() };
                match said {
                    Some(r) if r.asks().is_some() => now.waiting.push(row),
                    Some(_) => now.working.push(row),
                    None => now.done.push(row),
                }
                far.push((place, id));
            }
        }
        // 终端里的：远程那台的几个窗口都知道
        let mut shells: Vec<Afoot> = Vec::new();
        for a in self.windows.iter().flat_map(State::afoot_all) {
            if shells.iter().any(|s| s.is(&a)) {
                continue;
            }
            let here = self.windows.iter().any(|s| s.at_place(&a.place));
            let title = if a.name.is_empty() { VAGUE.into() } else { a.name.clone() };
            let row = Row { place: Some(a.place.clone()), id: a.id.clone(), shell: true, title, at: if here { String::new() } else { at(&a.place) } };
            let group = if a.running { &mut now.running } else if a.failed().is_some() { &mut now.broke } else { &mut now.over };
            group.push(row);
            shells.push(a);
        }
        now
    }

    /// 到这个终端去：先找它在哪个窗口手里，再找开着那个目录的、就在那台的，都没有就换过去
    fn show_shell(&mut self, place: Place, id: String) {
        let held = self.windows.iter().position(|s| s.holding_shell(&id).is_some());
        let find = |fits: &dyn Fn(&State) -> bool| self.windows.iter().position(fits);
        let at = held
            .or_else(|| find(&|s| s.cards.only == Some(Card::Term) && s.at_place(&place)))
            .or_else(|| find(&|s| s.alone.is_none() && s.at_place(&place)))
            .or_else(|| find(&|s| s.alone.is_none() && s.place.as_ref().is_some_and(|p| p.host == place.host)))
            .or_else(|| find(&|s| s.alone.is_none()));
        if let Some(st) = at.map(|at| &mut self.windows[at]) {
            let place = st.holding_shell(&id).cloned().unwrap_or(place);
            st.come_back();
            st.see_shell(place, id);
        }
    }

    /// 点了菜单里的一条
    pub fn picked_tray(&mut self, el: &ActiveEventLoop, id: &str) {
        let full = self.windows.iter().position(|s| s.alone.is_none());
        let now = self.windows.iter().position(|s| s.focused);
        match id {
            "quit" if self.windows.is_empty() => el.exit(),
            "quit" | "update" => self.windows[now.or(full).unwrap_or(0)].quits = Some((id == "update", false)),
            "show" => self.windows[full.unwrap_or(0)].come_back(),
            "close" => {
                if let Some(i) = now {
                    self.windows[i].closing = true;
                }
            }
            _ if id.starts_with("act:") => {
                let Some(act) = id[4..].parse().ok().and_then(crate::keys::act) else { return };
                let st = &mut self.windows[now.or(full).unwrap_or(0)];
                if now.is_none() {
                    st.come_back();
                }
                if !st.in_sheet() {
                    st.run(act, None);
                    st.window.request_redraw();
                }
            }
            "new" => {
                let st = &mut self.windows[full.unwrap_or(0)];
                st.come_back();
                if st.alone.is_none() && st.place.is_some() {
                    st.new_conversation();
                }
            }
            _ => {
                // 点的是系统通知（notify.rs），或者菜单里列着的一条
                let to = match id.strip_prefix("notice:") {
                    Some(n) => notify::of(n),
                    None => Row::of(id).map(|r| notify::To { place: r.place, id: r.id, shell: r.shell }),
                };
                let Some(notify::To { place, id, shell }) = to else { return };
                if let Some(place) = place.clone().filter(|_| shell) {
                    return self.show_shell(place, id);
                }
                let here = |s: &&mut State| s.place == place;
                if let Some(st) = self.windows.iter_mut().filter(here).find(|s| s.alone.as_ref() == Some(&id) && s.cards.only.is_none()) {
                    return st.come_back();
                }
                let Some(st) = self.windows.iter_mut().filter(here).find(|s| s.alone.is_none()) else {
                    // 没有窗口开着那里：换过去，先找就在那台的
                    let same = |s: &State| s.alone.is_none() && s.place.as_ref().map(|p| &p.host) == place.as_ref().map(|p| &p.host);
                    let at = self.windows.iter().position(same).or(full);
                    if let (Some(at), Some(place)) = (at, place) {
                        let o = self.o.clone();
                        self.windows[at].come_back();
                        self.windows[at].go_there(place, Some(id).filter(|id| !id.is_empty()), &o);
                    }
                    return;
                };
                st.come_back();
                if id.is_empty() {
                    st.open_aide(&self.o);
                } else if let Some(i) = st.brain.summaries.iter().position(|s| raw(&s.id) == raw(&id)) {
                    st.open_row(i);
                }
            }
        }
    }
}

impl State {
    /// 关了，其实是藏起来：麦克风停掉，草稿存下
    pub fn hide(&mut self, whole: bool) {
        self.keep(whole);
        self.finish_dictation();
        self.aide.hang_up();
        (self.closing, self.hidden, self.focused, self.brain.away) = (false, true, false, true);
        self.mouse = (-1.0, -1.0); // 叫回来时鼠标不在「关闭」上了，别还红着
        self.follow_web();
        self.window.set_visible(false);
        #[cfg(target_os = "linux")]
        crate::shade::tuck(self);
    }

    pub fn come_back(&mut self) {
        (self.hidden, self.brain.away, self.anew) = (false, false, !self.focused);
        self.follow_web();
        if let Some(id) = self.brain.current().map(str::to_string) {
            self.brain.unseen.remove(&id);
        }
        self.window.set_visible(true);
        self.window.set_minimized(false);
        #[cfg(windows)]
        crate::frame::raise(&self.window);
        self.window.focus_window();
        self.window.request_redraw();
    }
}

// ---------------- 又点开了一次程序 ----------------
// macOS 的系统只留一个；Windows、Linux 会再起一个，而前一个多半藏在图标里：叫它出来，自己不开了。

const FILE: &str = "running";

fn reach(dir: &Path) -> Option<TcpStream> {
    let port = std::fs::read_to_string(dir.join(FILE)).ok()?.trim().parse().ok()?;
    // 上一个是崩了、断电没的：端口空着。Windows 上去连空端口要等满半秒，占一下就知道
    if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
        return None;
    }
    TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(500)).ok()
}

/// 已经有一个在等着被叫
pub fn open(dir: &Path) -> bool {
    reach(dir).is_some()
}

/// 跟开着的那个说一句；它听懂了就回这条连接
fn ask(dir: &Path, what: &str) -> Option<TcpStream> {
    let mut to = reach(dir)?;
    to.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    to.write_all(format!("edith {what}\n").as_bytes()).ok()?;
    let mut said = String::new();
    BufReader::new(&to).read_line(&mut said).ok()?;
    (said.trim() == "edith ok").then_some(to)
}

/// 已经开着一个，叫出来了
pub fn called(dir: &Path) -> bool {
    ask(dir, "show").is_some()
}

// 请它退，它可能要先问人（终端里还有在跑的）：请的那个放一个空文件在这里，它把问到哪了写进去

const WORD: &str = "leaving";
/// 正问着、说了不退、答应了
pub const ASKING: &str = "asking";
pub const NO: &str = "no";
pub const YES: &str = "yes";

/// 问到哪了：有人等着才写
pub fn answered(dir: &Path, word: &str) {
    let at = dir.join(WORD);
    if at.exists() {
        let _ = std::fs::write(at, word);
    }
}

/// 请它退，后来怎么样了
#[derive(Debug, PartialEq)]
pub enum Left {
    Gone,
    /// 它问了人，人说先不退
    Stays,
    Stuck,
}

impl Left {
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn done(self, stuck: &str) -> Result<(), String> {
        match self {
            Left::Gone => Ok(()),
            Left::Stays => Err("你选了先不退出 EDITH，这次没有动它。等终端里的命令跑完，再试一次".into()),
            Left::Stuck => Err(stuck.into()),
        }
    }
}

/// 请（ask）开着的退，等它真的没了（gone：看一眼，隔一会儿再回）。
/// 它正问着人：告诉 asking，回真就一直等到人答了；别的时候最多等 most
pub fn see_off(dir: &Path, most: Duration, ask: impl FnOnce() -> bool, mut gone: impl FnMut() -> bool, mut asking: impl FnMut() -> bool) -> Left {
    let at = dir.join(WORD);
    let _ = std::fs::write(&at, "");
    let wait = || {
        if !ask() {
            return Left::Stuck;
        }
        let mut since = Instant::now();
        while !gone() {
            match std::fs::read_to_string(&at).as_deref() {
                Ok(NO) => return Left::Stays,
                Ok(ASKING) if asking() => since = Instant::now(),
                _ if since.elapsed() > most => return Left::Stuck,
                _ => {}
            }
        }
        Left::Gone
    };
    let left = wait();
    let _ = std::fs::remove_file(&at);
    left
}

/// 请开着的退；没有开着的也算退了。asking 见 see_off
pub fn leave(dir: &Path, asking: impl FnMut() -> bool) -> Left {
    if !open(dir) {
        return Left::Gone;
    }
    let line = std::cell::OnceCell::new();
    let ask = || ask(dir, "quit").is_some_and(|l| l.set_read_timeout(Some(Duration::from_millis(200))).is_ok() && line.set(l).is_ok());
    // 它不关这条连接，进程没了连接才断
    let dropped = |mut l: &TcpStream| !matches!(l.read(&mut [0]), Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut));
    let mut looks = 0;
    let gone = || {
        looks += 1;
        // 第 270 到 272 步的那几版在 Windows 上听到了，却等着下一次动静才走：过一秒还在、又没在问人的，叫它一声
        if looks == 5 && std::fs::read(dir.join(WORD)).is_ok_and(|w| w.is_empty()) {
            called(dir);
        }
        line.get().is_some_and(dropped)
    };
    let left = see_off(dir, Duration::from_secs(20), ask, gone, asking);
    std::thread::sleep(Duration::from_millis(300)); // 程序文件再晚一点才放开
    left
}

/// 等着被叫：show 出来，quit 退掉
pub fn answer(dir: &Path, act: impl Fn(&'static str) + Send + 'static) -> std::io::Result<()> {
    let at = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(FILE), at.local_addr()?.port().to_string())?;
    std::thread::spawn(move || {
        for mut from in at.incoming().flatten() {
            let _ = from.set_read_timeout(Some(Duration::from_secs(1)));
            let mut said = String::new();
            if BufReader::new((&from).take(64)).read_line(&mut said).is_err() {
                continue;
            }
            let Some(what) = ["show", "quit"].into_iter().find(|w| said.trim().strip_prefix("edith ") == Some(w)) else { continue };
            act(what);
            let _ = from.write_all(b"edith ok\n");
            if what == "quit" {
                std::mem::forget(from); // 留到进程没了：那头等着
            }
        }
    });
    Ok(())
}

/// 要退了：后面起来的自己开（更新重启时新的那个比旧的先走一步）
pub fn hush(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(FILE));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, title: &str) -> Row {
        Row { id: id.into(), title: title.into(), ..Row::default() }
    }

    #[test]
    fn says_what_is_going_on() {
        let mut now = Shown::default();
        assert_eq!((now.title(), now.tip()), ("".into(), "EDITH".into()));
        now.working = vec![row("a", "甲"), row("b", "乙")];
        assert_eq!((now.title(), now.tip()), ("2".into(), "EDITH：在跑 2".into()));
        now.waiting.push(row("c", "丙"));
        assert_eq!((now.title(), now.tip()), ("等你 1".into(), "EDITH：等你 1，在跑 2".into()));
        // 终端里的一起算
        now.waiting.clear();
        now.running.push(Row { shell: true, ..row("d", "make") });
        assert_eq!(now.title(), "3");
        now.over.push(Row { shell: true, ..row("e", "sleep 9") });
        now.broke = vec![Row { shell: true, ..row("g", "make 坏") }; 2];
        now.done.push(row("f", "己"));
        assert_eq!((now.title(), now.tip()), ("3".into(), "EDITH：在跑 2，终端里在跑 1，终端里出错了，还没看 2，做完了，还没看 1，终端里跑完了，还没看 1".into()));
        assert_eq!((short(" 改 A&B\n两处 "), short("")), ("改 A&&B 两处".into(), "没有标题".into()));
        assert_eq!(short(&"长".repeat(40)).chars().count(), 29);
        assert!(picture(true).is_some());
    }

    /// 菜单开着时列表变了，点的还是看见的那一条
    #[test]
    fn a_line_knows_what_it_is() {
        let far = Place { host: Some("远:22".into()), dir: "/a \"b\"".into() };
        for one in [row("", "助手"), Row { place: Some(far.clone()), ..row("甲", "一段") }, Row { place: Some(far), shell: true, at: " · 远".into(), ..row("乙", "make") }] {
            let back = Row::of(&one.key()).unwrap();
            assert_eq!((back.place, back.id, back.shell), (one.place, one.id, one.shell));
        }
        assert!(["", "show", "row:", "row:{", "0:1"].iter().all(|id| Row::of(id).is_none()));
    }

    #[test]
    fn second_one_calls_the_first() {
        let dir = std::env::temp_dir().join(format!("edith-tray-{}", std::process::id()));
        assert!(!called(&dir) && !open(&dir));
        let (tx, rx) = std::sync::mpsc::channel();
        answer(&dir, move |what| tx.send(what).unwrap()).unwrap();
        // 看一眼有没有，不算叫它
        assert!(open(&dir) && rx.try_recv().is_err());
        assert!(called(&dir));
        assert_eq!(rx.try_recv(), Ok("show"));
        // 请它退：听懂了，但是没退就一直等
        assert!(ask(&dir, "quit").is_some_and(|mut l| l.set_read_timeout(Some(Duration::from_millis(200))).is_ok() && l.read(&mut [0]).is_err()));
        assert_eq!(rx.try_recv(), Ok("quit"));
        assert!(ask(&dir, "别的").is_none());
        // 端口换了主人：不认识的回话不算
        let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        std::fs::write(dir.join(FILE), other.local_addr().unwrap().port().to_string()).unwrap();
        std::thread::spawn(move || other.accept().unwrap().0.write_all(b"HTTP/1.1 400\n"));
        assert!(!called(&dir));
        hush(&dir);
        assert!(!called(&dir) && leave(&dir, || false) == Left::Gone);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn nudges_one_that_lingers() {
        let dir = std::env::temp_dir().join(format!("edith-linger-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 假的那个：听到「退」不走，再听到一声才走（连接断了就是走了）
        let at = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        std::fs::write(dir.join(FILE), at.local_addr().unwrap().port().to_string()).unwrap();
        let old = std::thread::spawn(move || {
            let mut kept = Vec::new();
            for mut from in at.incoming().flatten() {
                let mut said = String::new();
                let _ = BufReader::new(&from).read_line(&mut said);
                if said.is_empty() {
                    continue; // 只是看看有没有
                }
                let _ = from.write_all(b"edith ok\n");
                kept.push((from, said.trim().to_string()));
                if kept.len() == 2 {
                    return kept.into_iter().map(|k| k.1).collect::<Vec<_>>();
                }
            }
            Vec::new()
        });
        let begun = Instant::now();
        assert_eq!(leave(&dir, || true), Left::Gone);
        assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());
        assert_eq!(old.join().unwrap(), ["edith quit", "edith show"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn waits_for_an_answer() {
        let dir = std::env::temp_dir().join(format!("edith-leaving-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 没人等着：不写
        answered(&dir, ASKING);
        assert!(!dir.join(WORD).exists());
        // 每看一眼过 10 毫秒；第几眼时它说了什么，第几眼时没了。
        // 等不到的最多等 300 毫秒；等得到的放宽到 2 秒，机器卡一下不算，第 20 眼就比这还久
        let run = |said: &[(usize, &str)], end: usize, wait: bool, stuck: bool| {
            let most = Duration::from_millis(if stuck { 300 } else { 2000 });
            let (mut n, mut asked) = (0, 0);
            let gone = || {
                n += 1;
                std::thread::sleep(if n == 20 && !stuck { most + Duration::from_millis(50) } else { Duration::from_millis(10) });
                said.iter().filter(|s| s.0 == n).for_each(|s| answered(&dir, s.1));
                n >= end
            };
            let left = see_off(&dir, most, || true, gone, || {
                asked += 1;
                wait
            });
            assert!(!dir.join(WORD).exists(), "用完收走");
            (left, asked > 0)
        };
        assert_eq!(run(&[], 2, true, false), (Left::Gone, false));
        assert_eq!(run(&[], 999, true, true), (Left::Stuck, false));
        // 正问着：等多久都行；答应了，过一会儿才没
        assert_eq!(run(&[(1, ASKING), (30, YES)], 32, true, false), (Left::Gone, true));
        assert_eq!(run(&[(1, ASKING), (30, NO)], 999, true, false), (Left::Stays, true));
        // 答应了又一直不走，还是退不掉
        assert_eq!(run(&[(1, ASKING), (8, YES)], 999, true, true), (Left::Stuck, true));
        // 没人看着的（静默安装）：问着也只等这么久
        assert_eq!(run(&[(1, ASKING)], 999, false, true), (Left::Stuck, true));
        // 上次没收走的不算
        std::fs::write(dir.join(WORD), NO).unwrap();
        assert_eq!(run(&[], 3, true, false).0, Left::Gone);
        assert_eq!(see_off(&dir, Duration::ZERO, || false, || unreachable!(), || true), Left::Stuck);
        std::fs::remove_dir(&dir).unwrap();
    }
}
