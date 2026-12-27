//! 从 Friday 搬过来、归这个程序自己管的设置（bring.rs）：配色、会话列表怎么排、对话内容、菜单栏图标、自动更新、它念的时候听不听你、说话的快捷键。
//! 它的设置是大脑读好的（`import.list` 的 `friday.prefs`）。它没改过的、和这里一样的不列；这里也改过的先不勾。

use serde_json::{Value, json};

use crate::brain::Changed;
use crate::{State, keys, look};

#[derive(Clone, PartialEq, Debug)]
pub enum Taste {
    Scheme(&'static str),
    ByTime,
    Full,
    NoTray,
    NoUpdates,
    Deaf,
    Talk(String),
}

/// 它改过的：键、叫什么、改成什么
fn changed(prefs: &Value) -> Vec<(&'static str, &'static str, String, Taste)> {
    let mut all = Vec::new();
    if let Some(scheme) = look::SCHEMES[1..].iter().find(|s| prefs["colorTheme"] == s.0) {
        all.push(("colorTheme", "配色", scheme.1.to_string(), Taste::Scheme(scheme.0)));
    }
    let bar = if cfg!(target_os = "macos") { "菜单栏图标" } else { "托盘图标" };
    for (key, value, name, text, taste) in [
        ("sidebarSortMode", json!("time"), "会话列表", "按时间排", Taste::ByTime),
        ("compactTranscript", json!(false), "对话内容", "完整，显示思考过程", Taste::Full),
        ("showMenuBarIcon", json!(false), bar, "不放", Taste::NoTray),
        ("autoUpdate", json!(false), "自动更新", "关", Taste::NoUpdates),
        ("voiceMode.listenWhileSpeaking", json!(false), "它念的时候也听着你", "关", Taste::Deaf),
    ] {
        if prefs[key] == value {
            all.push((key, name, text.into(), taste));
        }
    }
    if let Some((combo, shown)) = prefs["shortcuts.talk"].as_str().and_then(keys::friday) {
        all.push(("shortcuts.talk", "语音输入的快捷键", shown, Taste::Talk(combo)));
    }
    all
}

impl State {
    /// 能搬的：编号、搬什么、单子上那一行
    pub fn tastes(&self, prefs: &Value) -> Vec<(String, Taste, Value)> {
        let kept = self.kept.borrow();
        let usual = |scheme: &str| scheme.is_empty() || scheme == look::SCHEMES[0].0;
        let mut all = Vec::new();
        for (key, name, text, taste) in changed(prefs) {
            // 已经一样了；这里也改过
            let (same, careful) = match &taste {
                Taste::Scheme(name) => (self.scheme == *name, !usual(&self.scheme)),
                Taste::ByTime => (kept.by_time(), false),
                Taste::Full => (kept.full(), false),
                Taste::NoTray => (!kept.tray(), false),
                Taste::NoUpdates => (!kept.updates(), false),
                Taste::Deaf => (!kept.listens(), false),
                // 在这里是别的功能的键，搬不了
                Taste::Talk(combo) => (kept.key("dictate") == Some(combo) || self.has_key(combo), kept.key("dictate").is_some()),
            };
            if !same {
                let id = format!("own:{key}");
                let item = json!({ "id": id, "from": "Friday", "kind": "setting", "name": name, "text": text, "careful": careful });
                all.push((id, taste, item));
            }
        }
        all
    }

    pub fn take_taste(&mut self, taste: Taste) {
        if let Taste::Scheme(name) = taste {
            self.scheme = name.into();
            self.places.keep_scheme(name);
            return self.dress();
        }
        if taste == Taste::NoUpdates {
            return self.set_updates(false);
        }
        let mut kept = self.kept.borrow_mut();
        match taste {
            Taste::ByTime => kept.sort_by_time(true),
            Taste::Full => {
                kept.show_full(true);
                self.brain.changed = self.brain.changed.max(Changed::All);
            }
            // 大脑那半没搬成会再点一次：已经是了就不动，别翻回去
            Taste::NoTray if kept.tray() => kept.switch_tray(),
            Taste::Deaf if kept.listens() => kept.switch_deaf(),
            Taste::Talk(combo) => kept.set_key("dictate", Some(combo)),
            Taste::Scheme(_) | Taste::NoUpdates | Taste::NoTray | Taste::Deaf => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_changed() {
        let usual = json!({ "colorTheme": "paper", "sidebarSortMode": "directory", "compactTranscript": true, "showMenuBarIcon": true, "autoUpdate": true, "voiceMode.listenWhileSpeaking": true });
        assert!(changed(&usual).is_empty() && changed(&Value::Null).is_empty());
        let mine = json!({ "colorTheme": "sage", "sidebarSortMode": "time", "compactTranscript": false, "autoUpdate": false, "shortcuts.talk": "1572864:2:D" });
        let got: Vec<_> = changed(&mine).into_iter().map(|one| (one.0, one.3)).collect();
        let talk = if cfg!(target_os = "macos") { "cmd+alt+d" } else { "" };
        let want = [("colorTheme", Taste::Scheme("sage")), ("sidebarSortMode", Taste::ByTime), ("compactTranscript", Taste::Full), ("autoUpdate", Taste::NoUpdates), ("shortcuts.talk", Taste::Talk(talk.into()))];
        assert_eq!(got, want[..if talk.is_empty() { 4 } else { 5 }]);
    }
}
