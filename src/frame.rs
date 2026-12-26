//! 窗口的边框：不要系统标题栏，标题行就是窗口的最上面——空的地方拖着走，双击放大。
//! macOS 留着系统的红黄绿三个按钮（挪到标题行中间）；Windows、Linux 的三个按钮、拖边改大小自己来。

use winit::event::MouseButton;
use winit::window::{CursorIcon, ResizeDirection, Window, WindowAttributes};

use crate::gfx::{Quad, rgba};
use crate::icon::Icon;
use crate::text::Src;
use crate::{HEADER_H, Hit, NO_CLIP, State, look};

/// 一个按钮多宽（同 Windows 11）
const WIDE: f32 = 46.0;
/// 离边多近算拖边
const EDGE: f32 = 5.0;

/// 按钮、边自己画自己管（EDITH_FRAME=own：在 mac 上也这样；system：别处也用系统的，看样子用）
pub fn own() -> bool {
    static OWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OWN.get_or_init(|| std::env::var("EDITH_FRAME").map_or(!cfg!(target_os = "macos"), |v| v == "own"))
}

/// 标题行左边让出来多少（系统的三个按钮）、右边让出来多少（自己画的三个）
pub fn left() -> f32 {
    if own() { 8.0 } else { 86.0 }
}

pub fn right() -> f32 {
    if own() { WIDE * 3.0 } else { 0.0 }
}

pub fn bare(attrs: WindowAttributes) -> WindowAttributes {
    #[cfg(target_os = "linux")]
    let attrs = winit::platform::wayland::WindowAttributesExtWayland::with_name(attrs, "edith-desktop", "edith-desktop").with_window_icon(crate::icon());
    if own() {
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
    use objc2_app_kit::{NSTitlebarSeparatorStyle, NSToolbar, NSView, NSWindowToolbarStyle};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if own() {
        return;
    }
    let Some(main) = objc2::MainThreadMarker::new() else { return };
    let Ok(RawWindowHandle::AppKit(handle)) = window.window_handle().map(|h| h.as_raw()) else { return };
    // 视图是这个窗口的，这会儿一定在
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    let Some(ns) = view.window() else { return };
    let want = window.fullscreen().is_none();
    if ns.toolbar().is_some() != want {
        ns.setToolbar(want.then(|| NSToolbar::new(main)).as_deref());
        ns.setToolbarStyle(NSWindowToolbarStyle::Unified);
        ns.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
    }
}

/// 换到放大比例更大的屏幕上、把比例改大了：窗口照旧那么多点，像素多了，可能比屏幕还大，输入框掉到外面去。
/// 先说好最多多大（扣掉任务栏）；没在拖的，画下一帧前再挪进来（bring_in）
#[cfg(windows)]
pub fn crossed(st: &mut State, scale: f64, size: &mut winit::event::InnerSizeWriter) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    let (Some((_, _, room)), now) = (whereabouts(&st.window), st.window.inner_size()) else { return };
    let want = now.to_logical::<f64>(std::mem::replace(&mut st.dpi, scale)).to_physical::<u32>(scale);
    let most = winit::dpi::PhysicalSize::new((room[2] - room[0]) as u32, (room[3] - room[1]) as u32);
    if st.window.is_maximized() || st.window.fullscreen().is_some() {
        return;
    }
    if want.width > most.width || want.height > most.height {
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

/// 「任务栏重建了」（改放大比例、资源管理器重开时）不给 winit：它拿着窗口的锁去问任务栏，途中又来一条消息
/// 就自己等自己，程序卡死。它那段只管从任务栏上藏起来的窗口，我们用不着。底色也在这里铺（bottom）
#[cfg(windows)]
pub fn seat(window: &Window) {
    use std::ffi::c_void;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    type Proc = unsafe extern "system" fn(*mut c_void, u32, usize, isize, usize, usize) -> isize;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn DefWindowProcW(window: *mut c_void, message: u32, w: usize, l: isize) -> isize;
    }
    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(window: *mut c_void, handle: Proc, id: usize, data: usize) -> i32;
        fn DefSubclassProc(window: *mut c_void, message: u32, w: usize, l: isize) -> isize;
    }
    unsafe extern "system" fn handle(window: *mut c_void, message: u32, w: usize, l: isize, _id: usize, rebuilt: usize) -> isize {
        if message == windows::Win32::UI::WindowsAndMessaging::WM_ERASEBKGND {
            bottom(window, w as *mut c_void);
            return 1;
        }
        if message == windows::Win32::UI::WindowsAndMessaging::WM_NCDESTROY {
            let _ = BOTTOMS.try_with(|b| b.borrow_mut().remove(&(window as isize)));
        }
        if message as usize == rebuilt { unsafe { DefWindowProcW(window, message, w, l) } } else { unsafe { DefSubclassProc(window, message, w, l) } }
    }
    let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) else { return };
    let h = h.hwnd.get() as *mut c_void;
    let name: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
    // 再叫一次也只有一份
    unsafe { SetWindowSubclass(h, handle, 1, RegisterWindowMessageW(name.as_ptr()) as usize) };
}

#[cfg(windows)]
thread_local! {
    /// 各个窗口：侧边栏多宽，底色铺到多大了（像素）
    static BOTTOMS: std::cell::RefCell<std::collections::HashMap<isize, (i32, Option<(i32, i32)>)>> = Default::default();
}

/// 侧边栏这会儿多宽（像素）：铺底色时那一条用侧边栏的颜色
#[cfg(windows)]
pub fn side_is(window: &Window, wide: f32) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) {
        BOTTOMS.with_borrow_mut(|all| all.entry(h.hwnd.get()).or_default().0 = wide as i32);
    }
}

/// 画面还没画上的地方先铺上底色：刚打开时整个窗口，往大拉时新露出来的那条边。不铺，Windows 给的是白的。
/// 只铺新露出来的：有的显卡把画面直接画在窗口上，全铺一遍会闪
#[cfg(windows)]
fn bottom(window: *mut std::ffi::c_void, dc: *mut std::ffi::c_void) {
    use windows::Win32::Foundation::{COLORREF, HWND, RECT};
    use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, HDC};
    let mut all = RECT::default();
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(HWND(window), &mut all) }.is_err() {
        return;
    }
    let (w, h) = (all.right, all.bottom);
    let Ok((side, had)) = BOTTOMS.try_with(|b| {
        let mut b = b.borrow_mut();
        let one = b.entry(window as isize).or_default();
        (one.0, one.1.replace((w, h)))
    }) else {
        return;
    };
    let fill = |l: i32, t: i32, r: i32, b: i32, color: u32| {
        if l < r && t < b {
            let c = look::hex(color);
            unsafe {
                let brush = CreateSolidBrush(COLORREF((c & 255) << 16 | c & 0xFF00 | c >> 16 & 255));
                FillRect(HDC(dc), &RECT { left: l, top: t, right: r, bottom: b }, brush);
                let _ = DeleteObject(brush.into());
            }
        }
    };
    let strip = |l: i32, t: i32| {
        fill(l, t, side.min(w), h, look::SIDE);
        fill(l.max(side), t, w, h, look::BG);
    };
    match had {
        None => strip(0, 0),
        Some((x, y)) => {
            strip(x, 0);
            strip(0, y);
        }
    }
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

#[cfg(not(any(target_os = "macos", windows)))]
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
        if button != MouseButton::Left {
            return false;
        }
        if let Some(direction) = self.on_edge(x, y) {
            let _ = self.window.drag_resize_window(direction);
            return true;
        }
        match hit {
            Some(Hit::Minimize) => self.window.set_minimized(true),
            Some(Hit::Maximize) => self.window.set_maximized(!self.window.is_maximized()),
            None | Some(Hit::Sheet) if y < HEADER_H && self.viewing.is_none() => {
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

    /// 按住标题行挪开了：拖窗口
    pub fn drag_frame(&mut self, x: f32, y: f32) {
        if self.grab.is_some_and(|at| (at.0 - x).abs() + (at.1 - y).abs() > 3.0) {
            self.grab = None;
            // 拖完的这一下不算点过
            self.clicks.2 = 0;
            let _ = self.window.drag_window();
        }
    }

    /// 右上角自己画的三个
    pub fn draw_frame(&mut self, w: f32, quads: &mut Vec<Quad>) {
        if !own() || self.window.fullscreen().is_some() {
            return;
        }
        let middle = if self.window.is_maximized() { Icon::Restore } else { Icon::Maximize };
        for (i, (icon, hit)) in [(Icon::Minimize, Hit::Minimize), (middle, Hit::Maximize), (Icon::Close, Hit::CloseWindow)].into_iter().enumerate() {
            let r = [w - WIDE * (3 - i) as f32, 0.0, WIDE, HEADER_H - 1.0];
            let over = self.over(r);
            if over {
                quads.push(Quad::fill(r, if hit == Hit::CloseWindow { look::RED_BG } else { look::FILL3 }, 0.0, NO_CLIP));
            }
            self.text.push(Src::Icon(icon, 16), r[0] + (WIDE - 16.0) / 2.0, r[1] + (r[3] - 16.0) / 2.0, NO_CLIP, if over { look::INK } else { look::SOFT });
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
