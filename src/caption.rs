//! Windows 的窗口：边框、右上角的按钮、画面底下的底色。
//!
//! Windows 11 上系统的标题栏并进我们的标题行：左、右、下三条边照旧是系统的，上边让给画布；右上角的三个按钮是系统画的
//! （悬停、按下、最大化上停一会儿出来的贴靠布局都归它），画布在那儿留一个洞（gfx::Cuts），按钮从底下透上来。
//! 画布得能透，所以挂在 DirectComposition 上（gfx::Gpu::open）。
//! 更早的 Windows 上按钮的底色换不了、也没有贴靠布局：用系统的标题栏（EDITH_FRAME=system 在 Windows 11 上也这样）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_CAPTION_COLOR, DwmDefWindowProc, DwmExtendFrameIntoClientArea, DwmGetWindowAttribute, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GdiFlush, HDC, InvalidateRect, SRCCOPY, StretchDIBits};
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::*;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::look;

/// 上边多宽算拖边（系统的那条让给画布了）
const EDGE: i32 = 5;
/// 盯着鼠标离没离开按钮的定时器
const WATCH: usize = 0xED17;
const BUTTONS: [u32; 3] = [HTMINBUTTON, HTMAXBUTTON, HTCLOSE];

#[derive(Default)]
struct Seat {
    /// 侧边栏多宽、标题行多高（像素）、按钮底下什么颜色
    side: i32,
    head: i32,
    color: u32,
    /// 系统的标题栏伸进来多高、底色铺到多大了
    deep: i32,
    had: Option<(i32, i32)>,
    /// 三个按钮一共多宽
    wide: i32,
    /// 画布最小多大（放大比例是 1 时的像素）
    least: (f64, f64),
    /// 鼠标在按钮上；刚从别处进来（跟着来的那声「走了」是假的）；定时器开着
    over: bool,
    fresh: bool,
    watching: bool,
}

thread_local! {
    static SEATS: RefCell<HashMap<isize, Seat>> = Default::default();
}

/// 里面不能再去问系统：它会当场回头来找我们
fn seat_of<T: Default>(h: HWND, f: impl FnOnce(&mut Seat) -> T) -> T {
    SEATS.try_with(|s| f(s.borrow_mut().entry(h.0 as isize).or_default())).unwrap_or_default()
}

fn handle(window: &Window) -> Option<HWND> {
    match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => Some(HWND(h.hwnd.get() as *mut c_void)),
        _ => None,
    }
}

/// 是不是 Windows 11
pub fn eleven() -> bool {
    #[repr(C)]
    struct Version {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        pack: [u16; 128],
    }
    // 别的接口照顾老程序，会往低了说
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(version: *mut Version) -> i32;
    }
    let mut v = Version { size: size_of::<Version>() as u32, major: 0, minor: 0, build: 0, platform: 0, pack: [0; 128] };
    unsafe { RtlGetVersion(&mut v) };
    v.build >= 22000
}

/// 挂上我们的处理。改大小时也会再叫，叫几次都只有一份
pub fn seat(window: &Window) {
    type Proc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM, usize, usize) -> LRESULT;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterWindowMessageW(name: *const u16) -> u32;
    }
    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(window: HWND, handle: Proc, id: usize, data: usize) -> i32;
        fn GetWindowSubclass(window: HWND, handle: Proc, id: usize, data: *mut usize) -> i32;
    }
    let Some(h) = handle(window) else { return };
    let mut old = 0;
    if unsafe { GetWindowSubclass(h, message, 1, &mut old) } != 0 {
        return;
    }
    let name: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
    unsafe { SetWindowSubclass(h, message, 1, RegisterWindowMessageW(name.as_ptr()) as usize) };
    if crate::frame::merged() {
        // 边框按我们的重新量一遍
        let _ = unsafe { SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
        spread(h);
    }
}

unsafe extern "system" fn message(h: HWND, m: u32, w: WPARAM, l: LPARAM, _id: usize, rebuilt: usize) -> LRESULT {
    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn DefSubclassProc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT;
    }
    // 「任务栏重建了」（改放大比例、资源管理器重开时）不给 winit：它拿着窗口的锁去问任务栏，途中又来一条消息
    // 就自己等自己，程序卡死。它那段只管从任务栏上藏起来的窗口，我们用不着
    if m as usize == rebuilt {
        return unsafe { DefWindowProcW(h, m, w, l) };
    }
    let merged = crate::frame::merged() && framed(h);
    if merged && let Some(done) = system(h, m, w, l) {
        return done;
    }
    match m {
        WM_ERASEBKGND => {
            bottom(h, HDC(w.0 as *mut c_void));
            return LRESULT(1);
        }
        WM_SETTINGCHANGE => colors_again(),
        WM_NCDESTROY => _ = SEATS.try_with(|s| s.borrow_mut().remove(&(h.0 as isize))),
        _ => {}
    }
    let done = unsafe { DefSubclassProc(h, m, w, l) };
    if m == WM_GETMINMAXINFO && merged {
        let (w, h) = small(h);
        unsafe { (*(l.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: w, y: h } };
    }
    let anew = match m {
        WM_ACTIVATE | WM_SIZE | WM_DPICHANGED => true,
        WM_WINDOWPOSCHANGED => unsafe { (*(l.0 as *const WINDOWPOS)).flags & (SWP_FRAMECHANGED | SWP_SHOWWINDOW) != Default::default() },
        _ => false,
    };
    if anew && crate::frame::merged() {
        spread(h);
    }
    done
}

/// 开着时在系统设置里换了深浅色：winit 接着要问系统现在是哪种，系统答的是程序起来时记下的，先叫它重读
fn colors_again() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: usize) -> Option<unsafe extern "system" fn()>;
    }
    let name: Vec<u16> = "uxtheme.dll\0".encode_utf16().collect();
    // RefreshImmersiveColorPolicyState：没有名字，只有号
    if let Some(again) = unsafe { GetProcAddress(GetModuleHandleW(name.as_ptr()), 104) } {
        unsafe { again() };
    }
}

/// 窗口最小多大：左、右、下三条边也算上
fn small(h: HWND) -> (i32, i32) {
    let (w, high) = seat_of(h, |s| s.least);
    let s = dpi(h) as f64 / 96.0;
    ((w * s) as i32 + border(h) * 2, (high * s) as i32 + border(h))
}

/// 画布最小多大。现在比它小的撑开
pub fn least(window: &Window, w: f64, high: f64) {
    let Some(h) = handle(window) else { return };
    seat_of(h, |s| s.least = (w, high));
    let mut r = RECT::default();
    unsafe {
        if IsZoomed(h).as_bool() || IsIconic(h).as_bool() || !framed(h) || GetWindowRect(h, &mut r).is_err() {
            return;
        }
        let (now, want) = ((r.right - r.left, r.bottom - r.top), small(h));
        if now.0 < want.0 || now.1 < want.1 {
            let _ = SetWindowPos(h, None, 0, 0, now.0.max(want.0), now.1.max(want.1), SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// 有边框（全屏时没有）
fn framed(h: HWND) -> bool {
    unsafe { GetWindowLongW(h, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0 }
}

/// 归系统的标题栏管的消息。回 None 的照旧往下走
fn system(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    match m {
        // 三条边按系统的，上边顶到头。最大化时窗口四边伸出屏幕一点，也从那儿算起（不然系统不认那几个按钮），画的时候让开（sunk）
        WM_NCCALCSIZE if w.0 != 0 => unsafe {
            let all = l.0 as *mut NCCALCSIZE_PARAMS;
            let top = (*all).rgrc[0].top;
            let done = DefWindowProcW(h, m, w, l);
            if done.0 == 0 {
                (*all).rgrc[0].top = top;
            }
            return Some(done);
        },
        // 上边留一条拖着改大小，压在按钮上的也算：想拖边的不能按着了关闭
        WM_NCHITTEST => {
            if let Some(hit) = upper_edge(h, l.0 as i16 as i32, (l.0 >> 16) as i16 as i32) {
                return Some(LRESULT(hit as isize));
            }
        }
        // 鼠标从画布上直接到了按钮上，系统紧跟着会报一声「走了」，刚亮起来的又灭了（标题行按说还在窗口里面）。
        // 那一声不给它；真走了的时候我们来报
        WM_NCMOUSEMOVE => {
            let on = BUTTONS.contains(&(w.0 as u32));
            seat_of(h, |s| {
                s.fresh |= on && !s.over;
                s.over = on;
            });
            if !on {
                gone(h);
            }
        }
        WM_MOUSEMOVE => {
            seat_of(h, |s| (s.fresh, s.over) = (false, false));
            gone(h);
        }
        WM_NCMOUSELEAVE => {
            if seat_of(h, |s| std::mem::take(&mut s.fresh)) && on_buttons(h) {
                if !seat_of(h, |s| std::mem::replace(&mut s.watching, true)) {
                    unsafe { SetTimer(Some(h), WATCH, 50, None) };
                }
                return Some(LRESULT(0));
            }
            seat_of(h, |s| s.over = false);
        }
        WM_MOUSELEAVE if seat_of(h, |s| s.fresh) && on_buttons(h) => return None,
        WM_TIMER if w.0 == WATCH => {
            if !on_buttons(h) {
                gone(h);
            }
            return Some(LRESULT(0));
        }
        _ => {}
    }
    let mut done = LRESULT(0);
    unsafe { DwmDefWindowProc(h, m, w, l, &mut done) }.as_bool().then_some(done)
}

fn upper_edge(h: HWND, x: i32, y: i32) -> Option<u32> {
    let mut r = RECT::default();
    unsafe {
        if IsZoomed(h).as_bool() || GetWindowLongW(h, GWL_STYLE) as u32 & WS_THICKFRAME.0 == 0 {
            return None;
        }
        GetWindowRect(h, &mut r).ok()?;
    }
    if !(r.top..r.top + EDGE * dpi(h) / 96).contains(&y) || !(r.left..r.right).contains(&x) {
        return None;
    }
    // 角上宽一点，好抓
    let near = border(h) * 2;
    Some(if x < r.left + near {
        HTTOPLEFT
    } else if x >= r.right - near {
        HTTOPRIGHT
    } else {
        HTTOP
    })
}

fn dpi(h: HWND) -> i32 {
    unsafe { GetDpiForWindow(h) as i32 }.max(96)
}

/// 拖边的那条边框多宽
fn border(h: HWND) -> i32 {
    unsafe { GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi(h) as u32) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi(h) as u32) }
}

/// 三个按钮在窗口里的哪
fn bounds(h: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    unsafe { DwmGetWindowAttribute(h, DWMWA_CAPTION_BUTTON_BOUNDS, (&raw mut r).cast(), size_of::<RECT>() as u32) }.ok()?;
    (r.right > r.left).then_some(r)
}

fn on_buttons(h: HWND) -> bool {
    let (mut at, mut r) = (POINT::default(), RECT::default());
    unsafe {
        if GetCursorPos(&mut at).is_err() || WindowFromPoint(at) != h || GetWindowRect(h, &mut r).is_err() {
            return false;
        }
    }
    // 最大化时按钮其实还要低一点，它没算上
    bounds(h).is_some_and(|b| (r.left + b.left..r.left + b.right).contains(&at.x) && (r.top + b.top..r.top + b.bottom + deep_top(h)).contains(&at.y))
}

/// 鼠标真的离开按钮了，补报一声
fn gone(h: HWND) {
    if !seat_of(h, |s| std::mem::take(&mut s.watching)) {
        return;
    }
    seat_of(h, |s| s.over = false);
    let mut done = LRESULT(0);
    unsafe {
        let _ = KillTimer(Some(h), WATCH);
        let _ = DwmDefWindowProc(h, WM_NCMOUSELEAVE, WPARAM(0), LPARAM(0), &mut done);
        DefWindowProcW(h, WM_NCMOUSELEAVE, WPARAM(0), LPARAM(0));
    }
}

/// 最大化时窗口的上边伸到屏幕外面多少
fn deep_top(h: HWND) -> i32 {
    if unsafe { IsZoomed(h) }.as_bool() && framed(h) { border(h) } else { 0 }
}

/// 系统的标题栏伸进画布多高、底色是什么；这会儿按钮多宽
fn spread(h: HWND) {
    // 刚缩下去的先不管：叫回来时还会来
    if unsafe { IsIconic(h) }.as_bool() {
        return;
    }
    let (head, color) = seat_of(h, |s| (s.head, s.color));
    let deep = if framed(h) { deep_top(h) + head.max(32 * dpi(h) / 96) } else { 0 };
    let c = (color & 255) << 16 | color & 0xFF00 | color >> 16;
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(h, &MARGINS { cyTopHeight: deep, ..Default::default() });
        let _ = DwmSetWindowAttribute(h, DWMWA_CAPTION_COLOR, (&raw const c).cast(), 4);
    }
    let wide = if unsafe { IsWindowVisible(h) }.as_bool() { bounds(h).map(|b| b.right - b.left) } else { None };
    let moved = seat_of(h, |s| {
        s.wide = wide.unwrap_or(s.wide);
        std::mem::replace(&mut s.deep, deep) != deep
    });
    if moved {
        seat_of(h, |s| s.had = None);
        let _ = unsafe { InvalidateRect(Some(h), None, true) };
    }
}

/// 这会儿长什么样：侧边栏多宽、标题行多高（像素），按钮底下是什么颜色
pub fn looks(window: &Window, side: f32, head: f32, color: u32) {
    let Some(h) = handle(window) else { return };
    let new = (head.round() as i32, look::hex(color));
    let changed = seat_of(h, |s| {
        s.side = side as i32;
        let old = (s.head, s.color);
        (s.head, s.color) = new;
        old != new
    });
    if changed && crate::frame::merged() {
        spread(h);
    }
}

/// 三个按钮占多宽（像素）；没有并进来的、全屏的是 0
pub fn buttons(window: &Window) -> f32 {
    let Some(h) = handle(window).filter(|h| crate::frame::merged() && framed(*h)) else { return 0.0 };
    match seat_of(h, |s| s.wide) {
        0 => (146 * dpi(h) / 96) as f32,
        wide => wide as f32,
    }
}

/// 系统的那张窗口菜单，出在鼠标这里。winit 的那个是按下的当口就地弹，弹不出来；这条消息系统自己（任务栏上右键）也用
pub fn menu(window: &Window) {
    const WM_POPUPSYSTEMMENU: u32 = 0x313;
    let (Some(h), mut at) = (handle(window), POINT::default()) else { return };
    unsafe {
        if GetCursorPos(&mut at).is_ok() {
            let _ = PostMessageW(Some(h), WM_POPUPSYSTEMMENU, WPARAM(0), LPARAM((at.y << 16 | at.x & 0xFFFF) as isize));
        }
    }
}

/// 画布最上面有多少在屏幕外面（像素）
pub fn sunk(window: &Window) -> u32 {
    handle(window).filter(|_| crate::frame::merged()).map_or(0, |h| deep_top(h) as u32)
}

/// 画面还没画上的地方先铺上底色：刚打开时整个窗口，往大拉时新露出来的那条边。不铺，Windows 给的是白的。
/// 只铺新露出来的：有的显卡把画面直接画在窗口上，全铺一遍会闪。系统的标题栏伸进来的那几行铺全透的，它才露得出来：
/// 那时候画面在另一层，每回都全铺——边挪边变大小时系统会把原来铺的搬错地方，盖住它的按钮
fn bottom(h: HWND, dc: HDC) {
    let mut all = RECT::default();
    if unsafe { GetClientRect(h, &mut all) }.is_err() {
        return;
    }
    let (w, h, (side, deep, had)) = (all.right, all.bottom, seat_of(h, |s| (s.side, s.deep, s.had.replace((all.right, all.bottom)))));
    // 带着不透明度的一个点拉开：平常的画刷画上去的，在系统的标题栏里都算透的
    let fill = |l: i32, t: i32, r: i32, b: i32, color: u32| {
        if l < r && t < b {
            let one = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: 1, biHeight: 1, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            unsafe { StretchDIBits(dc, l, t, r - l, b - t, 0, 0, 1, 1, Some((&raw const color).cast()), &one, DIB_RGB_COLORS, SRCCOPY) };
        }
    };
    let solid = |color: u32| look::hex(color) | 0xFF00_0000;
    let strip = |l: i32, t: i32| {
        fill(l, t, side.min(w), h, solid(look::SIDE));
        fill(l.max(side), t, w, deep.min(h), 0);
        fill(l.max(side), t.max(deep), w, h, solid(look::BG));
    };
    match had.filter(|_| deep == 0) {
        None => strip(0, 0),
        Some((x, y)) => {
            strip(x, 0);
            strip(0, y);
        }
    }
    // 接着就去起显卡、读字体了，不等攒着的
    let _ = unsafe { GdiFlush() };
}
