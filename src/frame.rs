//! 窗口的边框：不要系统标题栏，标题行就是窗口的最上面——空的地方拖着走，双击放大。
//! macOS 留着系统的红黄绿三个按钮（挪到标题行中间）；Windows 11 的画成系统那样、和标题行一样高，管按钮的还是系统（caption.rs）；
//! 更早的 Windows 用系统的标题栏；Linux 的三个按钮、拖边改大小自己来。

use winit::event::MouseButton;
use winit::window::{CursorIcon, ResizeDirection, Window, WindowAttributes};

use crate::gfx::{Quad, rgba};
use crate::icon::Icon;
use crate::text::{Src, TextSys};
use crate::{HEADER_H, Hit, NO_CLIP, State, look};

/// 一个按钮多宽（同 Windows 11）
const WIDE: f32 = 46.0;
/// 离边多近算拖边
const EDGE: f32 = 5.0;

/// 按钮、边自己画自己管（EDITH_FRAME=own：在哪都这样；system：都用系统的标题栏）
pub fn own() -> bool {
    kind() == Kind::Own
}

/// Windows 11：系统的标题栏并进了标题行，边框是系统的
pub fn merged() -> bool {
    kind() == Kind::Merged
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Own,
    System,
    Merged,
}

fn kind() -> Kind {
    static KIND: std::sync::OnceLock<Kind> = std::sync::OnceLock::new();
    *KIND.get_or_init(|| match std::env::var("EDITH_FRAME").as_deref() {
        Ok("own") => Kind::Own,
        Ok("system") => Kind::System,
        #[cfg(windows)]
        _ if crate::caption::eleven() => Kind::Merged,
        _ if cfg!(target_os = "linux") => Kind::Own,
        _ => Kind::System,
    })
}

/// 标题行左边让出来多少（macOS 的三个按钮在这边）
pub fn left() -> f32 {
    if own() || !cfg!(target_os = "macos") { 8.0 } else { 86.0 }
}

pub fn bare(attrs: WindowAttributes) -> WindowAttributes {
    #[cfg(target_os = "linux")]
    let attrs = winit::platform::wayland::WindowAttributesExtWayland::with_name(attrs, "edith-desktop", "edith-desktop").with_window_icon(crate::icon());
    if own() || merged() {
        #[cfg(windows)]
        let attrs = winit::platform::windows::WindowAttributesExtWindows::with_undecorated_shadow(attrs, true);
        return attrs.with_decorations(false);
    }
    #[cfg(target_os = "macos")]
    let attrs = {
        use winit::platform::macos::WindowAttributesExtMacOS;
        attrs.with_titlebar_transparent(true).with_title_hidden(true).with_fullsize_content_view(true).with_transparent(GLASS)
    };
    attrs
}

/// 挂一条空的工具栏：系统的三个按钮就往下挪到标题行中间。全屏时摘掉，不然顶上多一条灰的
#[cfg(target_os = "macos")]
pub fn seat(window: &Window) {
    use objc2_app_kit::NSView;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if own() {
        return;
    }
    let Ok(RawWindowHandle::AppKit(handle)) = window.window_handle().map(|h| h.as_raw()) else { return };
    // 视图是这个窗口的，这会儿一定在
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    let Some(ns) = view.window() else { return };
    watch_full();
    let key = &*ns as *const _ as usize;
    let full = FULL.with_borrow_mut(|all| {
        if window.fullscreen().is_none() {
            all.remove(&key);
        }
        all.contains(&key)
    });
    hang(&ns, !full);
}

#[cfg(target_os = "macos")]
thread_local! {
    /// 全屏着、正在进出全屏的窗口：动画放完了才算不是
    static FULL: std::cell::RefCell<std::collections::HashSet<usize>> = Default::default();
}

#[cfg(target_os = "macos")]
fn hang(ns: &objc2_app_kit::NSWindow, want: bool) {
    use objc2_app_kit::{NSTitlebarSeparatorStyle, NSToolbar, NSWindowToolbarStyle};
    let Some(main) = objc2::MainThreadMarker::new() else { return };
    if ns.toolbar().is_some() != want {
        ns.setToolbar(want.then(|| NSToolbar::new(main)).as_deref());
        ns.setToolbarStyle(NSWindowToolbarStyle::Unified);
        ns.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
    }
}

/// 听着窗口进出全屏：退完了把工具栏挂回去，三个按钮才回到原处。winit 说「不是全屏了」以后窗口不再变大小，没人再来叫 seat。
/// 不能趁动画还在放就挂：系统收尾时把它藏起来，看着还挂着、按钮却停在上面（GitHub 的 macOS 26 上量过，FINDINGS-225）
#[cfg(target_os = "macos")]
fn watch_full() {
    use objc2_app_kit::{NSWindow, NSWindowDidEnterFullScreenNotification, NSWindowDidExitFullScreenNotification, NSWindowWillEnterFullScreenNotification};
    use objc2_foundation::{NSNotification, NSNotificationCenter};
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let names = unsafe { [(NSWindowWillEnterFullScreenNotification, true), (NSWindowDidEnterFullScreenNotification, true), (NSWindowDidExitFullScreenNotification, false)] };
        for (name, full) in names {
            let told = block2::RcBlock::new(move |note: std::ptr::NonNull<NSNotification>| {
                let Some(ns) = unsafe { note.as_ref() }.object().and_then(|o| o.downcast::<NSWindow>().ok()) else { return };
                let key = &*ns as *const _ as usize;
                FULL.with_borrow_mut(|all| if full { all.insert(key) } else { all.remove(&key) });
                if !full {
                    hang(&ns, true);
                }
            });
            // 一直听着，不用留下来取消
            unsafe { NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(name), None, None, &told) };
        }
    });
}

/// 换到放大比例更大的屏幕上、把比例改大了：窗口照旧那么多点，像素多了，可能比屏幕还大，输入框掉到外面去。
/// 先说好最多多大（扣掉任务栏）；没在拖的，画下一帧前再挪进来（bring_in）
#[cfg(windows)]
pub fn crossed(st: &mut State, scale: f64, size: &mut winit::event::InnerSizeWriter) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    // 边是系统的时，winit 仍当窗口多大画布就多大：说的都是整个窗口
    let now = if merged() { st.window.outer_size() } else { st.window.inner_size() };
    let Some((_, _, room)) = whereabouts(&st.window) else { return };
    let want = now.to_logical::<f64>(std::mem::replace(&mut st.dpi, scale)).to_physical::<u32>(scale);
    let most = winit::dpi::PhysicalSize::new((room[2] - room[0]) as u32, (room[3] - room[1]) as u32);
    if st.window.is_maximized() || st.window.fullscreen().is_some() {
        return;
    }
    if want.width > most.width || want.height > most.height || merged() {
        let _ = size.request_inner_size(winit::dpi::PhysicalSize::new(want.width.min(most.width), want.height.min(most.height)));
    }
    st.crossed = st.frame_no > 0 && unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } >= 0;
}

/// 整个窗口都在屏幕上，不伸到任务栏底下
#[cfg(windows)]
pub fn bring_in(window: &Window) {
    use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};
    let Some((h, at, room)) = whereabouts(window) else { return };
    let to = crate::kept::inside(at, room);
    if to != at && !window.is_maximized() && window.is_minimized() != Some(true) {
        let _ = unsafe { SetWindowPos(h, None, to[0], to[1], to[2] - to[0], to[3] - to[1], SWP_NOZORDER | SWP_NOACTIVATE) };
    }
}

/// 窗口、它在的那块屏幕除掉任务栏：左、上、右、下
#[cfg(windows)]
fn whereabouts(window: &Window) -> Option<(windows::Win32::Foundation::HWND, [i32; 4], [i32; 4])> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) else { return None };
    let (h, all) = (HWND(h.hwnd.get() as *mut _), |r: RECT| [r.left, r.top, r.right, r.bottom]);
    let (mut at, mut on) = (RECT::default(), MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() });
    unsafe {
        GetWindowRect(h, &mut at).ok()?;
        GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut on).ok().ok()?;
    }
    Some((h, all(at), all(on.rcWork)))
}

/// 图标挂在窗口类上（程序里带着的那份），要在窗口露出来之前。一露出来任务栏就来要：问窗口的话，
/// 我们正忙着读字体、起显卡，答不上，它就一直用通用的那个（Windows 11 上见过）
#[cfg(windows)]
pub fn badge(window: &Window) {
    use std::ffi::c_void;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn LoadImageW(module: *mut c_void, name: *const u16, kind: u32, w: i32, h: i32, how: u32) -> *mut c_void;
        #[cfg_attr(target_pointer_width = "32", link_name = "SetClassLongW")]
        fn SetClassLongPtrW(window: *mut c_void, which: i32, value: isize) -> isize;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    }
    const IMAGE_ICON: u32 = 1;
    // 大的、小的：给大份的，系统自己缩
    const GCLP_HICON: i32 = -14;
    const GCLP_HICONSM: i32 = -34;
    let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) else { return };
    // 几个窗口是同一类，挂一次就都有
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for (which, size) in [(GCLP_HICON, 256), (GCLP_HICONSM, 32)] {
            // 编号 1 是 build.rs 放进去的
            let icon = unsafe { LoadImageW(GetModuleHandleW(std::ptr::null()), 1 as *const u16, IMAGE_ICON, size, size, 0) } as isize;
            unsafe { SetClassLongPtrW(h.hwnd.get() as *mut c_void, which, icon) };
        }
    });
}

#[cfg(windows)]
pub use crate::caption::seat;

#[cfg(target_os = "linux")]
pub fn seat(_: &Window) {}

/// Wayland 上窗口也跑不到最前面来（没有这样的接口）：换一个新窗口。新的画第一笔之前不露面，
/// 画了桌面就放到最前面；点系统通知时桌面给的条子（notify.rs）一起带上，它才放心让我们到前面来
#[cfg(target_os = "linux")]
pub fn swap(st: &mut crate::State, el: &winit::event_loop::ActiveEventLoop) {
    use winit::platform::startup_notify::WindowAttributesExtStartupNotify;
    use winit::window::ActivationToken;
    if !std::mem::take(&mut st.anew) || st.x11 {
        return;
    }
    let (old, all) = (&st.window, st.window.is_maximized());
    let now: (f64, f64) = old.inner_size().to_logical::<f64>(old.scale_factor()).into();
    let size = if all { st.kept.borrow().size((1180.0, 760.0), st.alone.is_none(), el) } else { now };
    let attrs = bare(Window::default_attributes()).with_title(old.title()).with_maximized(all).with_inner_size(winit::dpi::LogicalSize::new(size.0, size.1));
    let attrs = match crate::notify::token() {
        Some(t) => attrs.with_activation_token(ActivationToken::from_raw(t)),
        None => attrs,
    };
    let window = match el.create_window(attrs) {
        Ok(w) => std::sync::Arc::new(w),
        Err(e) => return eprintln!("换不了窗口：{e}"),
    };
    if let Err(e) = st.gpu.onto(&window) {
        return eprintln!("画不到新窗口上：{e}");
    }
    st.reader = Some(crate::reader::Reader::new(el, &window, &st.proxy));
    window.set_ime_allowed(true);
    st.shade = crate::shade::Shade::new(&window, el.owned_display_handle());
    st.window = window; // 旧的这会儿才没：画面、读屏都已经放开它了
    st.ime_area.set(None);
    st.mouse = (-1.0, -1.0); // 在新窗口的哪还不知道
    st.cursor = Default::default();
    st.fit_least();
    st.window.request_redraw();
}

#[cfg(not(target_os = "linux"))]
pub fn swap(st: &mut crate::State, _: &winit::event_loop::ActiveEventLoop) {
    st.anew = false;
}

/// 点了系统通知，系统准我们到前面一次；winit 的 focus_window 先替人按一下 Alt，那一下就把准许用掉了，所以先直接要
#[cfg(windows)]
pub fn raise(window: &Window) {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::SetForegroundWindow};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(RawWindowHandle::Win32(w)) = window.window_handle().map(|h| h.as_raw()) {
        let _ = unsafe { SetForegroundWindow(HWND(w.hwnd.get() as *mut _)) };
    }
}

/// 侧边栏微微透出窗口后面的东西：系统的毛玻璃垫在画布下面（「减少透明度」开着时系统自己换成不透的）。
/// 摆在整个窗口后面，别处画的都是不透的，看不见它
pub const GLASS: bool = cfg!(target_os = "macos");

#[cfg(target_os = "macos")]
pub fn glass(window: &Window) -> bool {
    use objc2_app_kit::{NSAutoresizingMaskOptions, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Some(main) = objc2::MainThreadMarker::new() else { return false };
    let Ok(RawWindowHandle::AppKit(handle)) = window.window_handle().map(|h| h.as_raw()) else { return false };
    if own() {
        return false;
    }
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    // 画布自己是内容视图，毛玻璃只能放到它外面那层、垫在它下面
    let Some(outer) = (unsafe { view.superview() }) else { return false };
    let back = NSVisualEffectView::initWithFrame(objc2::MainThreadOnly::alloc(main), outer.bounds());
    back.setMaterial(NSVisualEffectMaterial::Sidebar);
    back.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    back.setState(NSVisualEffectState::FollowsWindowActiveState);
    back.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    outer.addSubview_positioned_relativeTo(&back, NSWindowOrderingMode::Below, Some(view));
    true
}

#[cfg(not(target_os = "macos"))]
pub fn glass(_: &Window) -> bool {
    false
}

/// 在哪条边、哪个角上
fn edge(x: f32, y: f32, w: f32, h: f32) -> Option<ResizeDirection> {
    use ResizeDirection::*;
    let side = |v: f32, all: f32, near: f32| if v < near { -1 } else if v > all - near { 1 } else { 0 };
    // 角上宽一点，好抓
    let (cx, cy) = (side(x, w, EDGE * 2.0), side(y, h, EDGE * 2.0));
    Some(match (side(x, w, EDGE), side(y, h, EDGE)) {
        (0, 0) => return None,
        _ if (cx, cy) == (-1, -1) => NorthWest,
        _ if (cx, cy) == (1, -1) => NorthEast,
        _ if (cx, cy) == (-1, 1) => SouthWest,
        _ if (cx, cy) == (1, 1) => SouthEast,
        (-1, _) => West,
        (1, _) => East,
        (_, -1) => North,
        _ => South,
    })
}

impl State {
    /// 铺满了（最大化、全屏）
    pub fn spread(&self) -> bool {
        self.window.is_maximized() || self.window.fullscreen().is_some()
    }

    /// 右上角的按钮一个多宽、多高（界面的单位）；没有画在这一行上的是 0
    pub fn knob(&self) -> [f32; 2] {
        if (own() || merged()) && self.window.fullscreen().is_none() { [WIDE, HEADER_H - 1.0] } else { [0.0; 2] }
    }

    /// 三个一共多宽
    pub fn right(&self) -> f32 {
        self.knob()[0] * 3.0
    }

    /// 四个角我们切多圆（界面的单位）：别处系统自己切；Wayland 上我们来，铺满时是直的
    pub fn round(&self) -> f32 {
        #[cfg(target_os = "linux")]
        if self.shade.is_some() && self.gpu.cuts && !self.spread() {
            return 10.0 / self.zoom;
        }
        0.0
    }

    fn on_edge(&self, x: f32, y: f32) -> Option<ResizeDirection> {
        let (w, h) = self.logical();
        edge(x, y, w, h).filter(|_| own() && !self.spread())
    }

    pub fn edge_cursor(&self, x: f32, y: f32) -> Option<CursorIcon> {
        self.on_edge(x, y).map(CursorIcon::from)
    }

    /// 按在边上、标题行空的地方、窗口按钮上：归窗口管，回 true
    pub fn press_frame(&mut self, hit: Option<Hit>, button: MouseButton, x: f32, y: f32) -> bool {
        let blank = matches!(hit, None | Some(Hit::Sheet)) && y < HEADER_H && self.viewing.is_none();
        if button == MouseButton::Right && blank && !cfg!(target_os = "macos") {
            // 标题栏上右键：系统的那张单子（还原、移动、大小……）。Windows 上松手才出，同系统的标题栏
            #[cfg(windows)]
            {
                self.menu_due = true;
            }
            #[cfg(not(windows))]
            {
                let s = self.scale();
                self.window.show_window_menu(winit::dpi::PhysicalPosition::new(x * s, y * s + self.sunk as f32));
            }
            return true;
        }
        if button != MouseButton::Left {
            return false;
        }
        // 先看是不是在边上：右上角的角在关闭按钮上，拖它改大小的不能给关了
        if let Some(direction) = self.on_edge(x, y) {
            let _ = self.window.drag_resize_window(direction);
            return true;
        }
        match hit {
            Some(Hit::Minimize | Hit::Maximize | Hit::CloseWindow) => self.squeezed = hit,
            _ if blank => {
                if self.clicked(x, y) == 2 {
                    self.window.set_maximized(!self.window.is_maximized());
                } else if cfg!(target_os = "macos") {
                    let _ = self.window.drag_window();
                } else {
                    // 一按下就拖，鼠标归了窗口管理器，双击的第二下就收不到了
                    self.grab = Some((x, y));
                }
            }
            _ => return false,
        }
        true
    }

    /// 自己画的窗口按钮：在上面松手才算，按着挪开就不算了
    pub fn release_frame(&mut self) {
        #[cfg(windows)]
        if std::mem::take(&mut self.menu_due) && self.mouse.1 < HEADER_H {
            crate::caption::menu(&self.window);
        }
        let Some(hit) = self.squeezed.take() else { return };
        let (x, y) = self.mouse;
        if self.hits.iter().rev().find(|h| crate::inside(h.0, x, y)).map(|h| h.1) != Some(hit) {
            return;
        }
        match hit {
            Hit::Minimize => self.window.set_minimized(true),
            Hit::Maximize => self.window.set_maximized(!self.window.is_maximized()),
            _ => self.closing = true,
        }
    }

    /// 按住标题行挪开了：拖窗口
    pub fn drag_frame(&mut self, x: f32, y: f32) {
        if self.grab.is_some_and(|at| (at.0 - x).abs() + (at.1 - y).abs() > 3.0) {
            self.grab = None;
            // 拖完的这一下不算点过
            self.clicks.2 = 0;
            let _ = self.window.drag_window();
        }
    }

    /// 右上角的三个
    pub fn draw_frame(&mut self, w: f32, quads: &mut Vec<Quad>) {
        let [wide, high] = self.knob();
        if wide == 0.0 {
            return;
        }
        // 放大看图时底是黑的
        let night = self.viewing.is_some();
        let shade = |c: u32| if night { look::at_night(|| look::hex(c)) } else { look::hex(c) };
        #[cfg(windows)]
        let on = if merged() { crate::caption::over(&self.window) } else { None };
        #[cfg(not(windows))]
        let on: Option<(usize, bool)> = None;
        // 最上面一个点让系统画窗口的边占了：图标在看得见的那块的正中间
        let scale = self.scale();
        let (from, to) = match merged() {
            true if self.window.is_maximized() => (0.0, high),
            true => (crate::gfx::hair(scale), high),
            false => (0.0, HEADER_H),
        };
        let middle = if self.window.is_maximized() { Icon::Restore } else { Icon::Maximize };
        for (i, (icon, hit)) in [(Icon::Minimize, Hit::Minimize), (middle, Hit::Maximize), (Icon::Close, Hit::CloseWindow)].into_iter().enumerate() {
            let r = [w - wide * (3 - i) as f32, 0.0, wide, high];
            let over = if merged() { on.is_some_and(|o| o.0 == i) } else { self.over(r) };
            let down = if merged() { on.is_some_and(|o| o.1) } else { self.squeezed == Some(hit) };
            let (back, ink) = colors(hit == Hit::CloseWindow, over, down, self.focused);
            if over {
                quads.push(Quad::fill(r, shade(back), 0.0, NO_CLIP));
            }
            draw_knob(&mut self.text, icon, [r[0], from, wide, to - from], scale, shade(ink));
            self.hits.push((r, hit));
        }
        // Linux 的桌面不给没边框的窗口描边：自己描一圈，不然白窗口叠着白窗口分不出边
        if !cfg!(any(windows, target_os = "macos")) && !self.spread() {
            let ((w, h), e, r) = (self.logical(), crate::gfx::hair(self.scale()), self.round());
            for r in [[r, 0.0, w - r * 2.0, e], [r, h - e, w - r * 2.0, e], [0.0, r, e, h - r * 2.0], [w - e, r, e, h - r * 2.0]] {
                quads.push(Quad::fill(r, look::FILL3, 0.0, NO_CLIP));
            }
            quads.extend(crate::gfx::arcs(w, h, r, rgba(look::FILL3, 1.0), e));
        }
    }
}

/// 窗口按钮的底、图标是什么颜色：Windows 上同系统的（关闭是红底白叉，窗口不在前面时淡下去）
pub fn colors(close: bool, over: bool, down: bool, front: bool) -> (u32, u32) {
    match (cfg!(windows), over) {
        (true, true) if close => (if down { 0xB12A1D } else { 0xC42B1C }, 0xFFFFFF),
        (true, true) => (if down { look::FILL1 } else { look::FILL2 }, look::INK),
        (true, false) => (0, if front { look::INK } else { look::DIM }),
        (_, true) => (if close { look::RED_BG } else { look::FILL3 }, look::INK),
        _ => (0, look::SOFT),
    }
}

/// 窗口按钮的图标，在这一块的正中间：Windows 上用系统的图标字体，没有它、别处的画自己的
pub fn draw_knob(text: &mut TextSys, icon: Icon, r: [f32; 4], scale: f32, color: u32) {
    #[cfg(windows)]
    if let Some(font) = crate::fonts::signs() {
        let sign = match icon {
            Icon::Minimize => "\u{E921}",
            Icon::Maximize => "\u{E922}",
            Icon::Restore => "\u{E923}",
            _ => "\u{E8BB}",
        };
        let (key, w, h) = text.sign(font, sign, 10.0);
        let [x, y] = text.middle(key, r, scale).unwrap_or([r[0] + (r[2] - w) / 2.0, r[1] + (r[3] - h) / 2.0]);
        return text.push(Src::Label(key), x, y, NO_CLIP, color);
    }
    let _ = scale;
    text.push(Src::Icon(icon, 16), r[0] + (r[2] - 16.0) / 2.0, r[1] + (r[3] - 16.0) / 2.0, NO_CLIP, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_and_corners() {
        let at = |x, y| edge(x, y, 800.0, 600.0);
        assert_eq!((at(400.0, 300.0), at(2.0, 300.0), at(799.0, 300.0)), (None, Some(ResizeDirection::West), Some(ResizeDirection::East)));
        assert_eq!((at(400.0, 1.0), at(400.0, 598.0)), (Some(ResizeDirection::North), Some(ResizeDirection::South)));
        // 角：一条边贴着、另一条近就算；两条都不贴着的不算
        assert_eq!((at(1.0, 8.0), at(792.0, 599.0)), (Some(ResizeDirection::NorthWest), Some(ResizeDirection::SouthEast)));
        assert_eq!(at(8.0, 8.0), None);
    }
}
