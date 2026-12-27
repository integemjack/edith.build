//! Windows 的窗口：边框、右上角的按钮、画面底下的底色。
//!
//! Windows 11 上系统的标题栏并进我们的标题行：左、右、下三条边照旧是系统的，上边让给画布。右上角的三个按钮画在画布上
//! （frame.rs），和标题行一样高——系统自己画的只有三十来高，不给改。哪一块是最小化、最大化、关闭告诉系统：
//! 最大化上停一会儿出来的贴靠布局还是它的。
//! 更早的 Windows 没有贴靠布局：用系统的标题栏（EDITH_FRAME=system 在 Windows 11 上也这样）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, CreateSolidBrush, DeleteObject, FillRect, GdiFlush, HDC, RDW_INTERNALPAINT, RedrawWindow};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::look;

/// 上边多宽算拖边（系统的那条让给画布了）
const EDGE: i32 = 5;
/// 盯着鼠标离没离开按钮的定时器
const WATCH: usize = 0xED17;
/// 从右往左
const BUTTONS: [u32; 3] = [HTCLOSE, HTMAXBUTTON, HTMINBUTTON];

#[derive(Default)]
struct Seat {
    /// 侧边栏多宽，底色铺到多大了（像素）
    side: i32,
    had: Option<(i32, i32)>,
    /// 右上角的三个按钮：一个多宽、多高（像素）。没有的是 0
    knob: (i32, i32),
    /// 画布最小多大（放大比例是 1 时的像素）
    least: (f64, f64),
    /// 鼠标在哪个按钮上、按着哪个
    over: Option<u32>,
    down: Option<u32>,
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
        // 三条边按系统的，上边顶到头。最大化时窗口四边伸出屏幕一点，也从那儿算起，画的时候让开（sunk）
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
            let (x, y) = (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32);
            return upper_edge(h, x, y).or_else(|| knob(h, x, y)).map(|hit| LRESULT(hit as isize));
        }
        // 三个按钮在哪：贴靠布局照着它摆。系统答的是它自己的标题栏，只有三十来高，布局会盖住我们按钮的下边
        WM_GETTITLEBARINFOEX => unsafe {
            let done = DefWindowProcW(h, m, w, l);
            if let (Some(all), info) = (row(h), l.0 as *mut TITLEBARINFOEX) && !info.is_null() {
                let wide = seat_of(h, |s| s.knob.0);
                (*info).rcTitleBar.bottom = all.bottom;
                for (i, at) in [5, 3, 2].into_iter().enumerate() {
                    let right = all.right - wide * i as i32;
                    (*info).rgrect[at] = RECT { left: right - wide, right, ..all };
                }
            }
            return Some(done);
        },
        WM_NCMOUSEMOVE => hover(h),
        // 离开的那一声不可靠（从画布上过来时会先报一声假的），另有定时器盯着
        WM_NCMOUSELEAVE | WM_MOUSEMOVE if seat_of(h, |s| s.over.is_some() || s.down.is_some()) => hover(h),
        WM_TIMER if w.0 == WATCH => {
            hover(h);
            return Some(LRESULT(0));
        }
        // 按钮上的按下、松手不给系统：它会照老样子画一遍。按着时鼠标归我们，挪开再松手就不算
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if BUTTONS.contains(&(w.0 as u32)) => {
            seat_of(h, |s| s.down = Some(w.0 as u32));
            unsafe { SetCapture(h) };
            hover(h);
            return Some(LRESULT(0));
        }
        WM_LBUTTONUP if seat_of(h, |s| s.down.is_some()) => {
            hover(h);
            let (down, over) = seat_of(h, |s| (s.down.take(), s.over));
            let what = match down.filter(|_| down == over) {
                Some(HTMINBUTTON) => SC_MINIMIZE,
                Some(HTMAXBUTTON) if unsafe { IsZoomed(h) }.as_bool() => SC_RESTORE,
                Some(HTMAXBUTTON) => SC_MAXIMIZE,
                Some(_) => SC_CLOSE,
                None => 0,
            };
            unsafe {
                let _ = ReleaseCapture();
                if what != 0 {
                    let _ = PostMessageW(Some(h), WM_SYSCOMMAND, WPARAM(what as usize), l);
                }
            }
            again(h);
            return Some(LRESULT(0));
        }
        WM_CAPTURECHANGED if seat_of(h, |s| s.down.take()).is_some() => again(h),
        _ => {}
    }
    None
}

/// 按钮的那一行，在屏幕上的哪儿。没有画按钮的是 None
fn row(h: HWND) -> Option<RECT> {
    let ((wide, high), mut all, mut at) = (seat_of(h, |s| s.knob), RECT::default(), POINT::default());
    if wide == 0 || unsafe { GetClientRect(h, &mut all).is_err() || !ClientToScreen(h, &mut at).as_bool() } {
        return None;
    }
    Some(RECT { left: at.x, top: at.y, right: at.x + all.right, bottom: at.y + deep_top(h) + high })
}

/// 屏幕上这一点是哪个按钮
fn knob(h: HWND, x: i32, y: i32) -> Option<u32> {
    let (all, wide) = (row(h)?, seat_of(h, |s| s.knob.0));
    let from_right = all.right - 1 - x;
    (from_right >= 0 && (all.top..all.bottom).contains(&y)).then(|| BUTTONS.get((from_right / wide) as usize).copied()).flatten()
}

/// 鼠标这会儿在哪个按钮上；在的时候一直盯着，走了才停
fn hover(h: HWND) {
    let mut at = POINT::default();
    let down = seat_of(h, |s| s.down);
    let on = unsafe { GetCursorPos(&mut at).is_ok() && (down.is_some() || WindowFromPoint(at) == h) };
    // 按着一个时，别的不亮
    let over = on.then(|| knob(h, at.x, at.y)).flatten().filter(|k| down.is_none_or(|d| d == *k));
    if seat_of(h, |s| std::mem::replace(&mut s.over, over)) != over {
        unsafe {
            match over {
                Some(_) => _ = SetTimer(Some(h), WATCH, 50, None),
                None => _ = KillTimer(Some(h), WATCH),
            }
        }
        again(h);
    }
}

/// 画下一帧
fn again(h: HWND) {
    let _ = unsafe { RedrawWindow(Some(h), None, None, RDW_INTERNALPAINT) };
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

/// 最大化时窗口的上边伸到屏幕外面多少
fn deep_top(h: HWND) -> i32 {
    if unsafe { IsZoomed(h) }.as_bool() && framed(h) { border(h) } else { 0 }
}

/// 这会儿长什么样：侧边栏多宽，右上角的按钮一个多宽、多高（像素；没有的是 0）
pub fn looks(window: &Window, side: f32, knob: [f32; 2]) {
    let Some(h) = handle(window) else { return };
    seat_of(h, |s| (s.side, s.knob) = (side as i32, (knob[0].round() as i32, knob[1].round() as i32)));
}

/// 鼠标在第几个按钮上（从左往右数）、是不是按着
pub fn over(window: &Window) -> Option<(usize, bool)> {
    let (over, down) = seat_of(handle(window)?, |s| (s.over, s.down));
    Some((2 - BUTTONS.iter().position(|b| Some(*b) == over)?, down.is_some()))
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
/// 只铺新露出来的：有的显卡把画面直接画在窗口上，全铺一遍会闪
fn bottom(h: HWND, dc: HDC) {
    let mut all = RECT::default();
    if unsafe { GetClientRect(h, &mut all) }.is_err() {
        return;
    }
    let (w, h, (side, had)) = (all.right, all.bottom, seat_of(h, |s| (s.side, s.had.replace((all.right, all.bottom)))));
    let fill = |l: i32, t: i32, r: i32, b: i32, color: u32| {
        if l < r && t < b {
            let c = look::hex(color);
            unsafe {
                let brush = CreateSolidBrush(COLORREF((c & 255) << 16 | c & 0xFF00 | c >> 16 & 255));
                FillRect(dc, &RECT { left: l, top: t, right: r, bottom: b }, brush);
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
    // 接着就去起显卡、读字体了，不等攒着的
    let _ = unsafe { GdiFlush() };
}
