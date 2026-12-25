//! macOS 屏幕顶上的菜单：窗口库自带的那份是英文的，写的还是程序的文件名。
//! 菜单上写着快捷键，可按键照旧走窗口那条路（keys.rs）：按住说话、改快捷键都要自己看着键。

use std::ffi::c_char;

use objc2::MainThreadMarker;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2_app_kit::{NSEvent, NSEventModifierFlags};
use tray_icon::menu::accelerator::Accelerator;
use tray_icon::menu::{AboutMetadata, IsMenuItem, Menu, MenuItem, PredefinedMenuItem as System, Submenu};

use crate::keys::{self, Act};
use crate::{App, update};

/// 菜单上有什么：变了才重做
#[derive(PartialEq)]
struct Shown {
    keys: Vec<String>,
    update: Option<String>,
}

#[derive(Default)]
pub struct Bar {
    menu: Option<(Shown, Menu)>,
}

fn menu(shown: &Shown) -> tray_icon::menu::Result<Menu> {
    let act = |act: Act| {
        let i = keys::index(act);
        MenuItem::with_id(format!("act:{i}"), keys::name(i), true, shown.keys[i].parse::<Accelerator>().ok())
    };
    let line = System::separator;
    let about = AboutMetadata { name: Some("EDITH".into()), version: Some(update::TAG.unwrap_or("自己编的").trim_start_matches('v').into()), ..Default::default() };
    let app = Submenu::new("EDITH", true);
    app.append(&System::about(Some("关于 EDITH"), Some(about)))?;
    if let Some(tag) = &shown.update {
        app.append(&MenuItem::with_id("update", format!("更新到 {tag} 并重启"), true, None))?;
    }
    let services = System::services(Some("服务"));
    let (hide, others, all, quit) = (System::hide(Some("隐藏 EDITH")), System::hide_others(Some("隐藏其他")), System::show_all(Some("全部显示")), System::quit(Some("退出 EDITH")));
    let settings = act(Act::Settings);
    let rest: [&dyn IsMenuItem; 10] = [&line(), &settings, &line(), &services, &line(), &hide, &others, &all, &line(), &quit];
    app.append_items(&rest)?;
    let close = MenuItem::with_id("close", "关闭窗口", true, "cmd+w".parse::<Accelerator>().ok());
    let file = Submenu::with_items("文件", true, &[&act(Act::New), &act(Act::Another), &act(Act::Open), &line(), &close])?;
    let find: [&dyn IsMenuItem; 9] =
        [&act(Act::Fold), &act(Act::Terminal), &act(Act::Files), &act(Act::Agents), &line(), &act(Act::Find), &act(Act::Search), &line(), &System::fullscreen(Some("全屏"))];
    let view = Submenu::with_items("显示", true, &find)?;
    let window = Submenu::with_items("窗口", true, &[&System::minimize(Some("最小化")), &System::maximize(Some("缩放")), &line(), &System::bring_all_to_front(Some("全部放到最前"))])?;
    let menu = Menu::with_items(&[&app, &file, &view, &window])?;
    menu.init_for_nsapp();
    window.set_as_windows_menu_for_nsapp();
    Ok(menu)
}

/// 带 ⌘ 的键系统先问菜单，菜单收了窗口就看不到：替窗口先收下，只留系统自己的几个给菜单
unsafe extern "C-unwind" fn first(view: *mut AnyObject, _: Sel, event: *mut NSEvent) -> Bool {
    let held = unsafe { (*event).modifierFlags() };
    let key = unsafe { (*event).charactersIgnoringModifiers() }.map(|k| k.to_string().to_lowercase()).unwrap_or_default();
    let command = held.contains(NSEventModifierFlags::Command);
    let front = unsafe { objc2::msg_send![view, window] };
    let on = Some(front).filter(|w: &*mut AnyObject| !w.is_null()).is_some_and(|w| unsafe { objc2::msg_send![w, isKeyWindow] });
    if !command || !on || matches!(key.as_str(), "h" | "m" | "q") || held.contains(NSEventModifierFlags::Control) && key == "f" {
        return Bool::NO;
    }
    let _: () = unsafe { objc2::msg_send![view, keyDown: event] };
    Bool::YES
}

pub fn listen() {
    let Some(class) = AnyClass::get(c"WinitView") else { return };
    let kind: *const c_char = c"B@:@".as_ptr();
    // 参数和类型串对得上 performKeyEquivalent:
    unsafe {
        let imp: Imp = std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut NSEvent) -> Bool, Imp>(first);
        objc2::ffi::class_addMethod(std::ptr::from_ref(class).cast_mut(), objc2::sel!(performKeyEquivalent:), imp, kind);
    }
}

impl App {
    /// 每批事件之后：改了快捷键、有了新版本就重做
    pub fn follow_bar(&mut self) {
        let (Some(st), Some(_)) = (self.windows.first(), MainThreadMarker::new()) else { return };
        let now = Shown { keys: st.keys(), update: self.windows.iter().find_map(|s| s.update.ready()).map(|u| u.tag.clone()) };
        if self.bar.menu.as_ref().is_some_and(|m| m.0 == now) {
            return;
        }
        if self.bar.menu.is_none() {
            listen();
        }
        match menu(&now) {
            Ok(m) => self.bar.menu = Some((now, m)),
            Err(e) => eprintln!("顶上的菜单没做成：{e}"),
        }
    }
}
