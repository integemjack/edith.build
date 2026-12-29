//! 边打边找的两样：输入框里打「/」（命令、技能）和「@」（会话、工作目录里的文件；助手那页是会话）时弹的单子；在打开着的对话里查找的那一条。

use std::collections::HashSet;

use winit::keyboard::NamedKey;

use crate::brain::{self, Changed, Pref};
use crate::composer::Composer;
use crate::gfx::{rgba, rim, Quad, NO_CLIP};
use crate::look;
use crate::text::Src;
use crate::{inside, Hit, State, HEADER_H};

/// 查找那条的输入框（和 pages.rs 的接着编号）
pub const FIND: usize = 102;
/// 一条多高：只有名字的、下面还有说明的
const ROW: f32 = 30.0;
const TWO: f32 = 44.0;
/// 单子最高、最宽
const MOST: f32 = 320.0;
const WIDE: f32 = 460.0;

/// 单子里的一条：名字、后面能写什么、右边（从哪来）、说明、选了填什么（空的就填名字）
#[derive(Default)]
pub struct Word {
    pub name: String,
    pub hint: String,
    pub side: String,
    pub about: String,
    pub put: String,
    /// 自带的命令后面列的：选了就换上 choices 里的第几项、现在是不是它
    pick: Option<(Pref, usize)>,
    on: bool,
}

impl Word {
    fn high(&self) -> f32 {
        if self.about.is_empty() { ROW } else { TWO }
    }
}

/// 自带的几个命令：换这段对话的模型、模式、思考（同 Friday）；后面空一格就列出能选的
const OWN: [(&str, Pref, &str); 3] = [("model", Pref::Engine, "换这段对话的模型"), ("mode", Pref::Team, "换模式：需要时派、工作流"), ("thinking", Pref::Thinking, "换思考的深浅")];

/// 弹着的单子
#[derive(Default)]
pub struct Words {
    /// 正在打的：开头的「/」或「@」、它在第几个字节、后面打了什么
    token: Option<(char, usize, String)>,
    list: Vec<Word>,
    sel: usize,
    scroll: f32,
    rect: [f32; 4],
    /// Esc 收起来了的是哪一处
    shut: Option<usize>,
}

impl Words {
    pub fn open(&self) -> bool {
        !self.list.is_empty()
    }

    pub fn holds(&self, x: f32, y: f32) -> bool {
        self.open() && inside(self.rect, x, y)
    }

    pub fn point(&mut self, i: usize) {
        self.sel = i;
    }

    pub fn wheel(&mut self, dy: f32) {
        self.scroll -= dy;
    }

    fn go(&mut self, step: isize) {
        let n = self.list.len() as isize;
        self.sel = (self.sel as isize + step).rem_euclid(n) as usize;
        let top: f32 = self.list[..self.sel].iter().map(Word::high).sum();
        self.scroll = self.scroll.clamp(top + self.list[self.sel].high() - (self.rect[3] - 10.0), top);
    }
}

/// 选不了的那一行（没有对得上的）
const NONE: usize = usize::MAX - 1;

/// 光标前面正在打的命令、文件名；自带的命令后面空了一格的是「=」，带着整句
fn token(before: &str) -> Option<(char, usize, String)> {
    if let Some((name, _)) = before.strip_prefix('/').and_then(|t| t.split_once(' '))
        && OWN.iter().any(|o| o.0 == name)
        && !before.contains('\n')
    {
        return Some(('=', 0, before[1..].to_string()));
    }
    if let Some(name) = before.strip_prefix('/')
        && !name.contains(|c: char| c.is_whitespace() || c == '/')
    {
        return Some(('/', 0, name.to_string()));
    }
    let at = before.rfind('@')?;
    let name = &before[at + 1..];
    // 邮箱那样的不算
    let mail = before[..at].ends_with(|c: char| c.is_ascii_alphanumeric());
    (!mail && !name.contains(char::is_whitespace)).then(|| ('@', at, name.to_string()))
}

/// 名字里有这几个字的会话（这一段除外）；没打字时是最近的、连着这段的
pub fn near(b: &crate::brain::Brain, name: &str) -> Vec<Word> {
    let (name, now) = (name.to_lowercase(), b.current());
    let above = b.parent();
    let kin = |s: &crate::brain::Summary| s.parent.as_deref() == now && now.is_some() || above == Some(s.id.as_str());
    let mut all: Vec<_> = b.summaries.iter().filter(|s| Some(s.id.as_str()) != now && s.title.to_lowercase().contains(&name)).collect();
    all.sort_by_key(|s| !kin(s));
    let word = |s: &crate::brain::Summary| {
        let of = if above == Some(s.id.as_str()) { "主会话" } else if kin(s) { "子会话" } else { "会话" };
        let state = if b.busy(&s.id) { "在干".into() } else { crate::when::since(s.updated, b.now() / 1000) };
        Word { name: s.title.clone(), about: format!("{of} · {state}"), put: crate::kin::written(&s.id, &s.title), ..Word::default() }
    };
    all.into_iter().take(if name.is_empty() { 3 } else { 5 }).map(word).collect()
}

/// 查找
pub struct Find {
    pub field: Composer,
    pub open: bool,
    /// 正在这里打字
    pub typing: bool,
    /// 已经按哪几个字找过
    asked: String,
    /// 为了找它摊开的几处（对话里收成一行的几步）
    unfolded: HashSet<String>,
}

impl Find {
    pub fn new(fs: &mut glyphon::FontSystem) -> Find {
        Find { field: Composer::new(fs, 13.0), open: false, typing: false, asked: String::new(), unfolded: HashSet::new() }
    }

    pub fn wants_all(&self) -> bool {
        self.open && !self.asked.is_empty()
    }
}

impl State {
    // ---------------- 「/」「@」 ----------------

    /// 自带的命令：在打名字的列名字，后面列能选的
    fn own_words(&self, kind: char, said: &str) -> Vec<Word> {
        let has = |text: &str, what: &str| text.to_lowercase().contains(&what.to_lowercase());
        if kind == '/' {
            let all = OWN.iter().filter(|o| has(o.0, said) && !self.choices(o.1).0.is_empty());
            return all.map(|o| Word { name: format!("/{}", o.0), about: o.2.into(), side: "内置".into(), pick: Some((o.1, usize::MAX)), ..Word::default() }).collect();
        }
        let Some((name, what)) = said.split_once(' ') else { return Vec::new() };
        let Some((_, pref, _)) = OWN.iter().find(|o| o.0 == name) else { return Vec::new() };
        let (list, now) = self.choices(*pref);
        if list.is_empty() {
            return Vec::new();
        }
        let word = |(i, (id, label, detail)): (usize, crate::Choice)| {
            let model = self.brain.models.iter().find(|m| *pref == Pref::Engine && m.id == id);
            // 菜单里「加、改模型」那样的不算
            let real = *pref != Pref::Engine || model.is_some();
            let (about, side) = model.map_or((detail, String::new()), |m| (crate::menus::about(m), crate::usage::shop(&m.url).to_string()));
            let shown = real && [&label, &about, &side].iter().any(|t| has(t, what.trim()));
            shown.then_some(Word { name: label, about, side, pick: Some((*pref, i)), on: i == now, ..Word::default() })
        };
        let all: Vec<Word> = list.into_iter().enumerate().filter_map(word).collect();
        // 打错了的不当成一句话发出去
        if all.is_empty() { vec![Word { name: "没有对得上的".into(), pick: Some((*pref, NONE)), ..Word::default() }] } else { all }
    }

    /// 字、光标、找到的变了：单子跟着变
    pub fn update_words(&mut self) {
        let aide = self.at_aide() && !self.in_sheet() && self.focus_id() == Some(0);
        let typing = if aide { self.aide.connected() } else { self.page.is_none() && self.focus_id().is_none() && self.brain.completes };
        // 设置开着、没点在哪一格里时没有输入框可看
        let now = typing.then(|| self.field()).filter(|c| c.selection().is_none()).and_then(|c| token(&c.text[..c.cursor]));
        let mut own = match &now {
            Some((kind @ ('/' | '='), _, said)) if !aide => self.own_words(*kind, said),
            _ => Vec::new(),
        };
        let w = &mut self.words;
        if now.as_ref().map(|t| t.1) != w.shut {
            w.shut = None;
        }
        if now != w.token {
            (w.sel, w.scroll) = (0, 0.0);
            w.list.clear();
            // 刚开始打「/」：命令可能刚加、刚改过
            if now.as_ref().is_some_and(|t| t.0 == '/') && w.token.as_ref().is_none_or(|t| !matches!(t.0, '/' | '=')) {
                if aide {
                    self.aide.ask("assistant.commands", serde_json::json!({}), crate::aide::Ask::Commands);
                } else {
                    self.brain.look_commands();
                }
            }
            w.token = now;
        }
        // 会话的单子会自己重排（忙的在前）：选着的还是那一段
        let on = w.list.get(w.sel).map(|w| w.put.clone()).filter(|put| !put.is_empty());
        w.list = match &w.token {
            Some(t) if w.shut == Some(t.1) => Vec::new(),
            Some(('/', _, name)) => {
                let name = name.to_lowercase();
                let hit = |c: &&crate::brain::Command, first: bool| {
                    let have = c.name.to_lowercase();
                    have.starts_with(&name) == first && have.contains(&name)
                };
                let all = if aide { &self.aide.commands } else { &self.brain.commands };
                let sorted = all.iter().filter(|c| hit(c, true)).chain(all.iter().filter(|c| hit(c, false)));
                own.extend(sorted.map(|c| Word { name: format!("/{}", c.name), hint: c.hint.clone(), side: c.from.clone(), about: c.about.clone(), ..Word::default() }));
                // 名字打全了的排最前：打「/mode」回车不是 /model
                if let Some(i) = own.iter().position(|w| w.name[1..].to_lowercase() == name) {
                    own[..=i].rotate_right(1);
                }
                own
            }
            Some(('=', ..)) => own,
            // 选一段会话：填它的短号，写在最前面就是直接发给它
            Some((_, _, name)) if aide => self.aide.board.named(name).into_iter().map(|(name, about, put)| Word { name, about, put, ..Word::default() }).collect(),
            Some((_, _, name)) => {
                self.brain.find_files(name);
                let mut list: Vec<Word> = self.brain.named.iter().map(|path| Word { name: path.clone(), ..Word::default() }).collect();
                // 打的是英文多半在找文件：会话排在头几个文件后面
                let at = if !name.is_empty() && name.is_ascii() { list.len().min(4) } else { 0 };
                list.splice(at..at, near(&self.brain, name));
                list
            }
            None => Vec::new(),
        };
        w.sel = on.and_then(|on| w.list.iter().position(|w| w.put == on)).unwrap_or(w.sel).min(w.list.len().saturating_sub(1));
    }

    /// 单子开着时的键；归它管的回 true
    pub fn word_key(&mut self, key: NamedKey) -> bool {
        if !self.words.open() {
            return false;
        }
        match key {
            NamedKey::ArrowUp => self.words.go(-1),
            NamedKey::ArrowDown => self.words.go(1),
            NamedKey::Escape => self.words.shut = self.words.token.as_ref().map(|t| t.1),
            NamedKey::Tab => self.take_word(self.words.sel, true),
            NamedKey::Enter => {
                let w = &self.words;
                // 名字已经打全了：这一下就是发
                if w.list[w.sel].pick.is_none() && w.token.as_ref().is_some_and(|(kind, _, name)| *kind == '/' && w.list[w.sel].name[1..].eq_ignore_ascii_case(name)) {
                    return false;
                }
                self.take_word(w.sel, false);
            }
            _ => return false,
        }
        true
    }

    /// 选了第 i 个，填进输入框。deeper：是文件夹就接着往里找
    pub fn take_word(&mut self, i: usize, deeper: bool) {
        let (Some((_, start, _)), Some(word)) = (self.words.token.clone(), self.words.list.get(i)) else { return };
        // 能选的那一个：换上，打的这句就不要了
        if let Some((pref, at)) = word.pick.filter(|p| p.1 != usize::MAX) {
            if at == NONE {
                return;
            }
            self.choose(pref, at);
            self.field().take();
            return self.relayout_composer();
        }
        let text = match &word.name {
            _ if !word.put.is_empty() => format!("{} ", word.put),
            dir if deeper && dir.ends_with('/') => format!("@{dir}"),
            path if path.contains(char::is_whitespace) => format!("\"{path}\" "),
            name => format!("{name} "),
        };
        let field = self.field();
        let end = field.cursor;
        field.select(start, end);
        field.insert(&text);
        self.relayout_composer();
    }

    /// 画在输入框上面
    pub fn draw_words(&mut self, cr: [f32; 4], quads: &mut Vec<Quad>) {
        if !self.words.open() || self.menu.is_some() {
            return;
        }
        let list = std::mem::take(&mut self.words.list);
        let full: f32 = list.iter().map(Word::high).sum();
        let h = full.min(MOST).min(cr[1] - HEADER_H - 24.0).max(ROW);
        let scroll = self.words.scroll.clamp(0.0, full - h);
        let (x, y, w) = (cr[0], cr[1] - h - 16.0, cr[2].min(WIDE));
        quads.push(rim([x, y, w, h + 10.0], self.scale(), 10.0, NO_CLIP));
        quads.push(Quad::new(x, y, w, h + 10.0, rgba(look::FILL1, 1.0), 10.0, NO_CLIP));
        let clip = [x, y + 5.0, x + w, y + 5.0 + h];
        let mut below = y + 5.0 - scroll;
        for (i, word) in list.iter().enumerate() {
            let r = [x + 5.0, below, w - 10.0, word.high()];
            below += r[3];
            if below <= clip[1] || r[1] >= clip[3] {
                continue;
            }
            let lit = i == self.words.sel;
            if lit {
                quads.push(Quad::fill(r, look::ACCENT, 6.0, clip));
            }
            let ink = |color| if lit { look::BG } else { color };
            let (mut left, top, end) = (x + 14.0, r[1] + if word.about.is_empty() { 5.0 } else { 4.0 }, x + w - 14.0);
            if word.on {
                self.text.push(Src::Icon(crate::icon::Icon::Check, 14), left - 1.0, top + 2.0, clip, ink(look::ACCENT));
                left += 18.0;
            }
            self.picked(r, word.on);
            // 右边写从哪来，左边的让着它
            let edge = if word.side.is_empty() { end } else { self.text_right(&word.side, end, top + 1.5, clip, ink(look::FAINT)) - 10.0 };
            let lw = self.words(&word.name, 13.5, false, left, top, edge - left, clip, ink(look::INK));
            if !word.hint.is_empty() && edge - left - lw > 40.0 {
                self.words(&word.hint, 12.5, false, left + lw + 7.0, top + 1.0, edge - left - lw - 7.0, clip, ink(look::DIM));
            }
            self.words(&word.about, 11.5, false, x + 14.0, top + 20.0, w - 28.0, clip, ink(look::DIM));
            self.hit_in(r, clip, Hit::Word(i));
        }
        (self.words.list, self.words.scroll, self.words.rect) = (list, scroll, [x, y, w, h + 10.0]);
    }

    // ---------------- 在对话里查找 ----------------

    /// 打开（已经开着就回到那里打字）；给了词就直接找它
    pub fn open_find(&mut self, what: Option<&str>) {
        self.side.leave();
        (self.find.open, self.find.typing) = (true, what.is_none());
        match what {
            Some(what) => self.find.field.set(what),
            None => {
                let end = self.find.field.text.len();
                self.find.field.select(0, end);
            }
        }
    }

    pub fn close_find(&mut self) {
        (self.find.open, self.find.typing) = (false, false);
        self.find.asked.clear();
        self.find.unfolded.clear(); // 摊开的不收回去：正看着呢
        self.chat.find("");
        self.find_code("");
    }

    /// 收成一行的几步里有要找的，先摊开；换了词、里面又没有的收回去
    fn unfold(&mut self, what: &str) {
        let how = brain::How { open: &self.open, full: self.kept.borrow().full(), asks: self.brain.asks() };
        let (rows, live) = (self.brain.rows(), self.brain.generating());
        let (msgs, _) = self.brain.messages();
        let mut want = HashSet::new();
        for (i, m) in msgs.iter().enumerate() {
            let runs = brain::runs(m, &rows[i], live && i + 1 == msgs.len(), &how);
            want.extend(runs.iter().filter(|r| brain::hidden(m, r).any(|t| !places(&t, what).is_empty())).map(|r| brain::run_key(m, r)));
        }
        let back: Vec<String> = self.find.unfolded.extract_if(|k| !want.contains(k)).collect();
        let more: Vec<String> = want.into_iter().filter(|k| !self.open.contains(k)).collect();
        if back.is_empty() && more.is_empty() {
            return;
        }
        self.open.retain(|k| !back.contains(k));
        self.open.extend(more.iter().cloned());
        self.find.unfolded.extend(more);
        self.brain.changed = self.brain.changed.max(Changed::All);
        self.sync_chat();
    }

    /// 对话变了、要找的变了：重新找
    pub fn refind(&mut self) {
        // 找的是文件里的、上面盖着设置：等设置关了再说
        if !self.find.open || self.in_sheet() && self.files.file.is_some() {
            return;
        }
        let what = self.find.field.text.trim();
        if self.viewing_file().is_some() {
            if what != self.find.asked {
                self.find.asked = what.to_string();
                let what = what.to_string();
                self.find_code(&what);
            }
        } else if self.chat.edited || what != self.find.asked {
            let t = std::time::Instant::now();
            let what = what.to_string();
            if what != self.find.asked && !self.aide.shown {
                self.unfold(&what);
            }
            self.chat.find(&what);
            self.find.asked = what;
            if std::env::var("EDITH_DEBUGCHAT").is_ok() {
                eprintln!("查找 {:.1} ms，{} 处", t.elapsed().as_secs_f64() * 1000.0, self.chat.found.len());
            }
        }
    }

    /// 能找的地方：对话，或者卡片里看着的文件
    pub fn findable(&self) -> bool {
        self.on_file() || self.page.is_none() && self.chat.msg_count() > 0
    }

    pub fn seek(&mut self, step: isize) {
        match self.viewing_file() {
            Some(_) => self.seek_code(step),
            None => self.chat.seek(step),
        }
    }

    pub fn draw_find(&mut self, r: [f32; 4], quads: &mut Vec<Quad>) {
        if !self.find.open {
            return;
        }
        quads.push(rim(r, self.scale(), 10.0, NO_CLIP));
        quads.push(Quad::fill(r, look::FILL1, 10.0, NO_CLIP));
        // 点在空处不穿到下面的对话
        self.hits.push((r, Hit::Keep));
        // 窄的地方写字的格子让一让
        let field = (r[2] - 190.0).clamp(60.0, 160.0);
        self.draw_field(FIND, [r[0] + 7.0, r[1] + 6.0, field, 30.0], if self.viewing_file().is_some() { "在这个文件里找" } else { "在这段对话里找" }, NO_CLIP, quads);
        let (at, n, all) = match self.code_found() {
            Some((at, n)) => ((n > 0).then_some(at), n, false),
            None => (self.chat.at_found(), self.chat.found.len(), self.brain.has_older()),
        };
        let count = match at {
            Some(i) => format!("{} / {n}{}", i + 1, if all { "…" } else { "" }),
            None if self.find.asked.is_empty() => String::new(),
            None if all => if self.awaiting("").is_empty() { "正在找…" } else { "没找全" }.into(),
            None => "没有".into(),
        };
        let (k, lw, lh) = self.text.label(&count, 12.0, false, Some(74.0));
        self.text.push(Src::Label(k), r[0] + field + 50.0 - lw / 2.0, r[1] + (r[3] - lh) / 2.0, NO_CLIP, look::DIM);
        self.buttons(r[0] + r[2] - 7.0, r[1] + 7.0, &[("↑", look::FILL1, Hit::Seek(-1)), ("↓", look::FILL1, Hit::Seek(1)), ("×", look::FILL1, Hit::CloseFind)], NO_CLIP, quads);
    }
}

/// 一行里的每一处（英文不分大小写）：从第几个字节到第几个
pub fn places(text: &str, what: &str) -> Vec<(usize, usize)> {
    let (text, what) = (text.as_bytes(), what.as_bytes());
    let mut out = Vec::new();
    let Some(&first) = what.first() else { return out };
    let (low, high) = (first.to_ascii_lowercase(), first.to_ascii_uppercase());
    let mut i = 0;
    while i + what.len() <= text.len() {
        if (text[i] == low || text[i] == high) && text[i..i + what.len()].eq_ignore_ascii_case(what) {
            out.push((i, i + what.len()));
            i += what.len();
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_is_being_typed() {
        let t = token;
        assert_eq!(t("/发"), Some(('/', 0, "发".into())));
        assert_eq!(t("/"), Some(('/', 0, String::new())));
        assert_eq!((t("/model"), t("/model glm 5")), (Some(('/', 0, "model".into())), Some(('=', 0, "model glm 5".into()))));
        assert_eq!((t("/models a"), t("/mode a\nb")), (None, None));
        assert_eq!((t("/发版 1.2"), t("/Users/a"), t("你好 /发")), (None, None, None));
        assert_eq!(t("看看@src/ma"), Some(('@', 6, "src/ma".into())));
        assert_eq!(t("/发版 @a"), Some(('@', 8, "a".into())));
        assert_eq!((t("a@b.com"), t("@a 好了")), (None, None));
    }

    #[test]
    fn finds_every_place_in_a_line() {
        assert_eq!(places("Wgpu 和 wgpu，WGPU", "wgpu"), [(0, 4), (9, 13), (16, 20)]);
        assert_eq!(places("哈哈哈", "哈哈"), [(0, 6)]);
        assert_eq!((places("abc", ""), places("", "a")), (vec![], vec![]));
    }
}
