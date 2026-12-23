//! Linux 桌面现在是浅色还是深色：winit 在那边不报，自己问桌面的设置服务（XDG Desktop Portal，GNOME、KDE 都有），变了跟着变。
//! 问不到（没有总线、没有这个服务）当浅色。顺便问要不要少些动画（calm.rs）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedValue, Value};

const KEY: (&str, &str) = ("org.freedesktop.appearance", "color-scheme");
static DARK: AtomicBool = AtomicBool::new(false);
/// 要不要少些动画：新的设置服务是 reduced-motion（1 是要），GNOME 自己的是 enable-animations（关着是要）
const LESS: (&str, &str) = ("org.freedesktop.appearance", "reduced-motion");
const ANIMATE: (&str, &str) = ("org.gnome.desktop.interface", "enable-animations");
static CALM: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

pub fn dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

pub fn calm() -> bool {
    CALM.iter().any(|c| c.load(Ordering::Relaxed))
}

/// 开始看着。等一小会儿头一个回答，免得先画成浅的再闪成深的；服务起得慢的，回答了再换
pub fn watch(changed: impl Fn(bool) + Send + 'static) {
    let (tx, first) = mpsc::channel();
    std::thread::spawn(move || {
        if let Err(e) = follow(tx, changed) {
            eprintln!("问不到桌面是深是浅，用浅色：{e}");
        }
    });
    let _ = first.recv_timeout(Duration::from_millis(300));
}

fn follow(first: mpsc::Sender<()>, changed: impl Fn(bool)) -> zbus::Result<()> {
    let bus = Connection::session()?;
    let portal = Proxy::new(&bus, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Settings")?;
    // 先订上再问，中间变了也不漏
    let signals = portal.receive_signal("SettingChanged")?;
    let tell = |value: &Value| {
        let on = scheme(value);
        if DARK.swap(on, Ordering::Relaxed) != on {
            changed(on);
        }
    };
    tell(&Value::from(portal.call::<_, _, OwnedValue>("Read", &KEY)?));
    drop(first);
    let calm = |key: (&str, &str), value: &Value| match key {
        LESS => CALM[0].store(scheme(value), Ordering::Relaxed),
        ANIMATE => CALM[1].store(off(value), Ordering::Relaxed),
        _ => {}
    };
    // 没有这一项的桌面会报错，当没说
    for key in [LESS, ANIMATE] {
        if let Ok(value) = portal.call::<_, _, OwnedValue>("Read", &key) {
            calm(key, &value);
        }
    }
    for signal in signals {
        if let Ok((space, key, value)) = signal.body().deserialize::<(String, String, OwnedValue)>()
        {
            match (space.as_str(), key.as_str()) {
                KEY => tell(&value),
                key => calm(key, &value),
            }
        }
    }
    Ok(())
}

fn off(value: &Value) -> bool {
    match value {
        Value::Value(inner) => off(inner),
        Value::Bool(on) => !on,
        _ => false,
    }
}

/// 1 是要深色，2 是要浅色，0 是没说；外面可能多包一层
fn scheme(value: &Value) -> bool {
    match value {
        Value::Value(inner) => scheme(inner),
        Value::U32(n) => *n == 1,
        _ => false,
    }
}
