//! 窗口的边框：不要系统标题栏，标题行就是窗口的最上面——空的地方拖着走，双击放大。
//! macOS 留着系统的红黄绿三个按钮（挪到标题行中间）；Windows、Linux 的三个按钮、拖边改大小自己来。

use winit::event::MouseButton;
use winit::window::{CursorIcon, ResizeDirection, Window, WindowAttributes};

use crate::gfx::Quad;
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

/// 「任务栏重建了」（改放大比例、资源管理器重开时）不给 winit：它拿着窗口的锁去问任务栏，途中又来一条消息
/// 就自己等自己，程序卡死。它那段只管从任务栏上藏起来的窗口，我们用不着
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
        if message as usize == rebuilt { unsafe { DefWindowProcW(window, message, w, l) } } else { unsafe { DefSubclassProc(window, message, w, l) } }
    }
    let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) else { return };
    let h = h.hwnd.get() as *mut c_void;
    let name: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
    // 再叫一次也只有一份
    unsafe { SetWindowSubclass(h, handle, 1, RegisterWindowMessageW(name.as_ptr()) as usize) };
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

/// Wayland 上窗口自己藏不了：拿掉它的画面，桌面就当它没了，任务栏上那一格也没了；叫回来时换一个新的（swap）
#[cfg(target_os = "linux")]
pub fn tuck(st: &mut crate::State) {
    use wayland_client::{Connection, Proxy, backend::Backend, backend::ObjectId, protocol::wl_surface::WlSurface};
    use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    let (Ok(w), Ok(d)) = (st.window.window_handle(), st.window.display_handle()) else { return };
    let (RawWindowHandle::Wayland(w), RawDisplayHandle::Wayland(d)) = (w.as_raw(), d.as_raw()) else { return };
    // 画面先放手：拿掉以后再有一笔送到，桌面就断了我们的线
    st.gpu.leave();
    let line = Connection::from_backend(unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) });
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), w.surface.as_ptr().cast()) };
    if let Some(on) = id.ok().and_then(|id| WlSurface::from_id(&line, id).ok()) {
        on.attach(None, 0, 0);
        on.commit();
        let _ = line.flush();
    }
}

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
    fn on_edge(&self, x: f32, y: f32) -> Option<ResizeDirection> {
        let (w, h) = self.logical();
        edge(x, y, w, h).filter(|_| own() && !self.window.is_maximized() && self.window.fullscreen().is_none())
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
        // Linux 的桌面不给没边框的窗口画影子：自己描一圈细边，不然白窗口叠着白窗口分不出边
        if !cfg!(any(windows, target_os = "macos")) && !self.window.is_maximized() {
            let ((w, h), e) = (self.logical(), crate::gfx::hair(self.scale()));
            for r in [[0.0, 0.0, w, e], [0.0, h - e, w, e], [0.0, 0.0, e, h], [w - e, 0.0, e, h]] {
                quads.push(Quad::fill(r, look::FILL3, 0.0, NO_CLIP));
            }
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
