//! 能改的快捷键（设置 › 通用 › 快捷键）：改过的记在这台的 state.json 里，写成「cmd+shift+f」。
//! cmd 在 mac 上是 ⌘，别的系统是 Ctrl。复制、粘贴、撤销、放大缩小、⌘1–9 这些是固定的。

use std::fmt;
use std::time::Instant;

use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

use crate::cards::Card;
use crate::gfx::Quad;
use crate::windows::Want;
use crate::{HOLD, Hit, State, look};

const MAC: bool = cfg!(target_os = "macos");
const ROW: f32 = 40.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    New,
    Another,
    Find,
    Search,
    Dictate,
    Terminal,
    Files,
    Agents,
    Fold,
    Open,
    Settings,
}

/// 做什么、存的名字、写给人看的、本来的键
const ACTS: [(Act, &str, &str, &str); 11] = [
    (Act::New, "new", "新对话", "cmd+n"),
    (Act::Another, "another", "再开一个窗口", "cmd+shift+n"),
    (Act::Find, "find", "在对话里找", "cmd+f"),
    (Act::Search, "search", "搜会话", "cmd+shift+f"),
    (Act::Dictate, "dictate", "语音输入", "cmd+d"),
    (Act::Terminal, "terminal", "终端", if MAC { "cmd+j" } else { "cmd+`" }),
    (Act::Files, "files", "文件", "cmd+shift+e"),
    (Act::Agents, "agents", "智能体面板", "cmd+t"),
    (Act::Fold, "fold", "会话列表", "cmd+b"),
    (Act::Open, "open", "换目录", "cmd+o"),
    (Act::Settings, "settings", "设置", "cmd+,"),
];

/// 排第几、写给人看的（顶上的菜单用）
#[cfg(target_os = "macos")]
pub fn index(act: Act) -> usize {
    ACTS.iter().position(|a| a.0 == act).unwrap_or(0)
}

#[cfg(target_os = "macos")]
pub fn name(i: usize) -> &'static str {
    ACTS[i].2
}

pub fn act(i: usize) -> Option<Act> {
    ACTS.get(i).map(|a| a.0)
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Combo {
    cmd: bool,
    /// 只有 mac 上和 cmd 是两个键
    ctrl: bool,
    alt: bool,
    shift: bool,
    key: String,
}

impl Combo {
    fn parse(text: &str) -> Combo {
        let mut c = Combo::default();
        for part in text.split('+') {
            match part {
                "cmd" => c.cmd = true,
                "ctrl" => c.ctrl = true,
                "alt" => c.alt = true,
                "shift" => c.shift = true,
                key => c.key = key.into(),
            }
        }
        c
    }

    fn stored(&self) -> String {
        let mods = [(self.cmd, "cmd"), (self.ctrl, "ctrl"), (self.alt, "alt"), (self.shift, "shift")];
        mods.iter().filter(|m| m.0).map(|m| m.1).chain([self.key.as_str()]).collect::<Vec<_>>().join("+")
    }

    /// 按下的是什么；光是修饰键、方向键之类的不算
    fn pressed(mods: ModifiersState, key: &Key) -> Option<Combo> {
        let key = match key {
            Key::Character(c) if !c.trim().is_empty() && c != "+" => c.to_lowercase(),
            Key::Named(k) => Some(format!("{k:?}")).filter(|k| k.len() > 1 && k.starts_with('F') && k[1..].bytes().all(|b| b.is_ascii_digit()))?.to_lowercase(),
            _ => return None,
        };
        let (cmd, ctrl) = if MAC { (mods.super_key(), mods.control_key()) } else { (mods.control_key(), false) };
        Some(Combo { cmd, ctrl, alt: mods.alt_key(), shift: mods.shift_key(), key })
    }

    /// 能不能拿来用
    fn allowed(&self) -> Result<(), String> {
        if !(self.cmd || self.ctrl || self.alt || self.key.len() > 1) {
            return Err(format!("要带上 {}", if MAC { "⌘、⌃ 或 ⌥" } else { "Ctrl 或 Alt" }));
        }
        let fixed = self.cmd && !self.ctrl && !self.alt && (if MAC { "vcxazyqwghm0123456789-_=" } else { "vcxazyqwg0123456789-_=" }).contains(&self.key);
        if fixed || self.key == "`" {
            return Err(format!("{self} 有固定的用处，换一个"));
        }
        Ok(())
    }
}

impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let names = if MAC { ["⌃", "⌥", "⇧", "⌘"] } else { ["", "Alt+", "Shift+", "Ctrl+"] };
        let mut held = [(self.ctrl, names[0]), (self.alt, names[1]), (self.shift, names[2]), (self.cmd, names[3])];
        if !MAC {
            held.reverse(); // Ctrl+Shift+F
        }
        held.iter().filter(|h| h.0).try_for_each(|h| f.write_str(h.1))?;
        f.write_str(&self.key.to_uppercase())
    }
}

/// Friday 里定的快捷键：这边的写法、给人看的。Mac 版记成「修饰键:键码:F」，Qt 版记成「Ctrl+Shift+F」（在 mac 上 Ctrl 是 ⌘、Meta 是 ⌃）
pub fn friday(text: &str) -> Option<(String, String)> {
    let mut c = Combo::default();
    let mut parts = text.splitn(3, ':');
    if let (true, Some(held), Some(_), Some(key)) = (MAC, parts.next().and_then(|n| n.parse::<u64>().ok()), parts.next(), parts.next()) {
        (c.shift, c.ctrl, c.alt, c.cmd) = (held >> 17 & 1 == 1, held >> 18 & 1 == 1, held >> 19 & 1 == 1, held >> 20 & 1 == 1);
        c.key = key.to_lowercase();
    } else {
        for part in text.split('+') {
            match part {
                "Ctrl" => c.cmd = true,
                "Alt" => c.alt = true,
                "Shift" => c.shift = true,
                "Meta" if MAC => c.ctrl = true,
                key => c.key = key.to_lowercase(),
            }
        }
    }
    let known = c.key.chars().count() == 1 || c.key.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok());
    (known && c.allowed().is_ok()).then(|| (c.stored(), c.to_string()))
}

/// 按着说话：从什么时候起、按的是哪个键
pub struct Talking {
    since: Instant,
    combo: Combo,
}

impl State {
    fn combo(&self, i: usize) -> Combo {
        Combo::parse(self.kept.borrow().key(ACTS[i].1).unwrap_or(ACTS[i].3))
    }

    /// 每样现在是什么键
    #[cfg(target_os = "macos")]
    pub fn keys(&self) -> Vec<String> {
        (0..ACTS.len()).map(|i| self.combo(i).stored()).collect()
    }

    /// 这一下是哪个快捷键
    pub fn shortcut(&self, event: &KeyEvent) -> Option<Act> {
        let pressed = Combo::pressed(self.mods, &event.key_without_modifiers())?;
        // 终端里 Ctrl 归 shell：加上 Shift 按的也算
        let plain = Combo { shift: false, ..pressed.clone() };
        let act = |c: &Combo| (0..ACTS.len()).find(|i| self.combo(*i) == *c).map(|i| ACTS[i].0);
        let found = act(&pressed).or_else(|| if !MAC && pressed.shift && self.in_terminal() { act(&plain) } else { None });
        // Ctrl+` 哪儿都能开终端
        found.or_else(|| (self.mods.control_key() && pressed.key == "`").then_some(Act::Terminal))
    }

    /// event：按键来的；从顶上的菜单点的没有
    pub fn run(&mut self, act: Act, event: Option<&KeyEvent>) {
        if event.is_some_and(|e| e.repeat) {
            return;
        }
        let whole = self.place.is_some() && self.alone.is_none();
        match act {
            Act::New if whole => self.new_conversation(),
            Act::Another => self.want = Some(Want::Another),
            // 没打开对话时就是搜会话
            Act::Find if self.findable() => self.open_find(None),
            Act::Find | Act::Search if whole => self.search(),
            Act::Dictate if self.at_aide() && !self.in_sheet() => self.call_aide(),
            Act::Dictate if self.writing() => {
                self.dictate();
                if self.dictation.is_some() {
                    self.talking = event.and_then(|e| Combo::pressed(self.mods, &e.key_without_modifiers())).map(|combo| Talking { since: Instant::now(), combo });
                    let soon = Instant::now() + HOLD;
                    self.wake_by(soon);
                }
            }
            Act::Terminal => self.toggle_terminal(),
            Act::Files if self.brain.manage => self.toggle_card(Card::Files),
            Act::Agents => self.toggle_card(Card::Tree),
            Act::Fold => self.fold(!self.folded),
            Act::Open if self.alone.is_none() => self.open_dirs(),
            Act::Settings if self.alone.is_none() => self.open_settings(),
            _ => {}
        }
    }

    /// 按着说话按够久了
    pub fn talking_held(&self) -> bool {
        self.dictation.is_some() && self.talking.as_ref().is_some_and(|t| t.since.elapsed() >= HOLD)
    }

    /// 松开了那个键（或者先松了修饰键、窗口不在前面了）：按得久的说完了，轻点一下的接着听
    pub fn let_go(&mut self, key: Option<&KeyEvent>) {
        let held = self.talking_held();
        let Some(t) = &self.talking else { return };
        if key.is_some_and(|e| Combo::pressed(self.mods, &e.key_without_modifiers()).is_none_or(|c| c.key != t.combo.key)) {
            return;
        }
        self.talking = None;
        if held {
            if !self.dictation.as_ref().is_some_and(|d| d.listening()) {
                self.say("麦克风还没打开就松手了，再按一次".into());
            }
            self.finish_dictation();
        }
    }

    /// 修饰键变了：说话那个组合还按全着吗
    pub fn let_go_mods(&mut self) {
        let mods = self.mods;
        if self.talking.as_ref().is_some_and(|t| Combo::pressed(mods, &Key::Character("a".into())).is_some_and(|c| Combo { key: t.combo.key.clone(), ..c } != t.combo)) {
            self.let_go(None);
        }
    }

    /// 正等着按新的键：这一下归它
    pub fn record_key(&mut self, event: &KeyEvent) -> bool {
        let Some(i) = self.recording else { return false };
        if event.state != ElementState::Pressed || event.repeat {
            return true;
        }
        if event.logical_key == Key::Named(NamedKey::Escape) {
            self.recording = None;
            return true;
        }
        let Some(combo) = Combo::pressed(self.mods, &event.key_without_modifiers()) else { return true };
        let taken = (0..ACTS.len()).find(|j| *j != i && self.combo(*j) == combo);
        let fine = if combo == Combo::parse(ACTS[i].3) { Ok(()) } else { combo.allowed() };
        match (fine, taken) {
            (Err(why), _) => self.say(why),
            (_, Some(j)) => self.say(format!("{combo} 已经是「{}」的了", ACTS[j].2)),
            _ => {
                self.set_key(i, Some(combo));
                self.recording = None;
            }
        }
        true
    }

    /// 有哪样在用这个键
    pub fn has_key(&self, stored: &str) -> bool {
        (0..ACTS.len()).any(|i| self.combo(i) == Combo::parse(stored))
    }

    /// 改成这个；没给就是本来的
    fn set_key(&self, i: usize, combo: Option<Combo>) {
        let text = combo.map(|c| c.stored()).filter(|t| t != ACTS[i].3);
        self.kept.borrow_mut().set_key(ACTS[i].1, text);
    }

    pub fn press_key(&mut self, hit: Hit) {
        self.recording = match hit {
            Hit::SetKey(i) if self.recording != Some(i) => Some(i),
            _ => None,
        };
        if let Hit::ResetKey(i) = hit {
            // 本来的键这会儿被别的占着：先得把那个改掉
            let own = Combo::parse(ACTS[i].3);
            match (0..ACTS.len()).find(|j| *j != i && self.combo(*j) == own) {
                Some(j) => self.say(format!("{own} 现在是「{}」的，先改那个", ACTS[j].2)),
                None => self.set_key(i, None),
            }
        }
    }

    pub fn keys_height() -> f32 {
        ACTS.len() as f32 * ROW
    }

    pub fn draw_keys(&mut self, x: f32, y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        self.card([x, y, w, Self::keys_height()], ROW, clip, quads);
        for (i, (act, id, name, _)) in ACTS.iter().enumerate() {
            let ry = y + i as f32 * ROW;
            let label = if self.recording == Some(i) { "按下新的…".to_string() } else { self.combo(i).to_string() };
            let mut all = vec![(label.as_str(), if self.recording == Some(i) { look::TINT } else { look::FILL3 }, Hit::SetKey(i))];
            if self.kept.borrow().key(id).is_some() {
                all.insert(0, ("还原", look::FILL2, Hit::ResetKey(i)));
            }
            let left = self.buttons(x + w - 14.0, ry + 6.0, &all, clip, quads);
            let nw = self.words(name, 14.0, false, x + 14.0, ry + 11.0, w * 0.5, clip, look::INK);
            if *act == Act::Dictate {
                self.words("按一下开始、再按停；按住说，松开就停", 11.5, false, x + 24.0 + nw, ry + 13.0, left - x - nw - 32.0, clip, look::FAINT);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_and_shows_combinations() {
        for (_, _, _, own) in ACTS {
            assert_eq!(Combo::parse(own).stored(), own);
        }
        let own: std::collections::HashSet<_> = ACTS.iter().map(|a| a.3).collect();
        assert_eq!(own.len(), ACTS.len());
        assert_eq!(Combo::parse("cmd+alt+shift+k").to_string(), if MAC { "⌥⇧⌘K" } else { "Ctrl+Shift+Alt+K" });
        assert_eq!(Combo::parse("f5").to_string(), "F5");
    }

    #[test]
    fn knows_what_friday_wrote() {
        let one = |text: &str| friday(text).map(|c| c.0);
        let (mac, meta) = if MAC { (Some("cmd+alt+d".to_string()), Some("ctrl+k".to_string())) } else { (None, None) };
        assert_eq!((one("1572864:2:D"), one("Meta+K")), (mac, meta));
        assert_eq!((one("Ctrl+Shift+J"), one("Alt+F5"), one("Alt+F")), (Some("cmd+shift+j".into()), Some("alt+f5".into()), Some("alt+f".into())));
        for bad in ["", "K", "Shift+K", "Ctrl+C", "Ctrl+Space", "Ctrl++", "1048576:49:Space", "131072:2:D"] {
            assert_eq!(one(bad), None, "{bad}");
        }
    }

    #[test]
    fn takes_only_what_can_be_a_shortcut() {
        let main = if MAC { ModifiersState::SUPER } else { ModifiersState::CONTROL };
        let c = |mods, key: &str| Combo::pressed(mods, &Key::Character(key.into())).unwrap();
        assert_eq!(c(main | ModifiersState::SHIFT, "F").stored(), "cmd+shift+f");
        assert_eq!(Combo::pressed(ModifiersState::empty(), &Key::Named(NamedKey::F5)).unwrap().stored(), "f5");
        for named in [NamedKey::Shift, NamedKey::ArrowUp, NamedKey::Fn, NamedKey::Enter] {
            assert_eq!(Combo::pressed(main, &Key::Named(named)), None);
        }
        assert!(c(ModifiersState::empty(), "k").allowed().is_err() && c(ModifiersState::SHIFT, "k").allowed().is_err());
        assert!(c(main, "c").allowed().is_err() && c(main | ModifiersState::SHIFT, "z").allowed().is_err() && c(main, "3").allowed().is_err());
        assert!(c(main, "k").allowed().is_ok() && c(ModifiersState::ALT, "c").allowed().is_ok() && Combo::parse("f5").allowed().is_ok());
    }
}
