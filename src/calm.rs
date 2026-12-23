//! 系统里开着「减少动态效果」（macOS、Linux 桌面）/ 关着「动画效果」（Windows）：立体图标直接换，不转、不变形。
//! 问一下很快，每次重摆都问，改了马上算数。EDITH_CALM=1 / 0 强制（测试用）。

pub fn calm() -> bool {
    static FORCED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    FORCED.get_or_init(|| std::env::var("EDITH_CALM").ok().map(|v| v == "1")).unwrap_or_else(asked)
}

#[cfg(target_os = "macos")]
fn asked() -> bool {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    // 两个都是没有参数的只读属性
    unsafe {
        let desk: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        !desk.is_null() && msg_send![desk, accessibilityDisplayShouldReduceMotion]
    }
}

#[cfg(windows)]
fn asked() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, out: *mut i32, flags: u32) -> i32;
    }
    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    let mut on = 1;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on, 0) != 0 && on == 0 }
}

#[cfg(target_os = "linux")]
fn asked() -> bool {
    crate::desktop_theme::calm()
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn asked() -> bool {
    false
}
