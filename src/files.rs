//! 右边的「文件」卡片，照 Friday 的来：这段会话改了哪些、下面整棵目录；点开一个，左边是单子（默认收着，能拖宽），
//! 右边看它的内容或者改动。都是大脑那台上的，一层一层现要；智能体做完一步就重新看，卡片开着、窗口在前面时隔几秒也看一眼。
//! 内容怎么排、选字、查找在 viewer.rs；一行一行的差异在 diff.rs。

use std::collections::{BTreeSet, HashMap};

use serde_json::Value;

use crate::brain::Change;
use crate::cards::Card;
use crate::context::Do as Pop;
use crate::diff::{self, Row as Line};
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::icon::Icon;
use crate::places::leaf;
use crate::rail::Of;
use crate::ring::{Place, Zone};
use crate::text::Src;
use crate::viewer::{self, Viewer};
use crate::{Duration, Hit, Hold, Instant, State, brain, inside, look};

pub const ROW: f32 = 26.0;
const INDENT: f32 = 14.0;
/// 左边那张单子：平时多宽、最窄；右边看文件的最窄
const SIDE: f32 = 220.0;
const SIDE_LEAST: f32 = 140.0;
const FILE_LEAST: f32 = 240.0;
/// 看文件时上面那条、下面那行多高
const STRIP: f32 = 34.0;
const FOOT: f32 = 24.0;
/// 差异：一行多高、多大的字
const LINE_H: f32 = 19.0;
const SIZE: f32 = 12.5;
/// 隔多久看一眼有没有变
const LOOK: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Do {
    /// 重新看一遍、更多
    Refresh,
    More,
    /// 左边的单子开、收；关掉看着的文件
    Side,
    Close,
    /// 看内容（假）、看改动（真）
    Diff(bool),
    /// 「本次会话改动」收起、展开
    Fold,
    /// 展开着的目录全收起
    Collapse,
    CopyRoot,
    ShowRoot,
    /// 长的一行折下来，还是左右滚着看
    Wrap,
    /// 图放大看
    Zoom,
    /// 那台机器上的存到这台来
    Keep,
}

/// 目录里的一项
#[derive(Clone, PartialEq)]
pub struct Item {
    name: String,
    dir: bool,
    size: u64,
    /// 什么时候改的（毫秒；旧的大脑不说，是 0）
    modified: u64,
}

/// 一层：里面有什么、没列完的还有几个；打不开的是原因
pub type Level = Result<(Vec<Item>, u64), String>;

pub fn level(r: &Value) -> Level {
    let item = |v: &Value| Item { name: v["name"].as_str().unwrap_or("").into(), dir: v["dir"] == true, size: v["size"].as_u64().unwrap_or(0), modified: v["modified"].as_u64().unwrap_or(0) };
    Ok((r["items"].as_array().into_iter().flatten().map(item).collect(), r["more"].as_u64().unwrap_or(0)))
}

#[derive(Default)]
pub struct Files {
    pub shown: bool,
    /// 键盘归看着的文件：方向键翻页、⌘F 找、⌘C 复制
    keys: bool,
    /// 展开着的目录（全路径）
    open: BTreeSet<String>,
    /// 点开头的也列
    hidden: bool,
    /// 「本次会话改动」收着
    folded: bool,
    /// 画着的目录的每一行
    rows: Vec<Row>,
    /// 还没拿到的那层写什么
    wait: &'static str,
    scroll: f32,
    /// 看着的文件
    pub file: Option<Box<Viewer>>,
    /// 单子、文件各画在哪
    list: [f32; 4],
    pane: [f32; 4],
    /// 说的是哪段会话；别的会话各看着哪个（真是在看改动）
    of: Option<String>,
    seen: HashMap<String, (String, bool)>,
    looked: Option<Instant>,
    /// 读到了就把这个文件的改动复制走
    copying: Option<String>,
    /// 换窗口的时候正取着的
    pub fetch: Option<crate::opener::Fetch>,
    /// 刚点的是哪个文件、什么时候、鼠标在哪：马上又点一下是双击
    pub tapped: Option<(Instant, (f32, f32), String)>,
}

/// 看着的文件的改动
#[derive(Default)]
pub struct Diff {
    rows: Vec<Line>,
    /// 旧的、新的
    texts: (String, String),
    /// 没有能看的：为什么
    note: String,
    laid: (f32, Vec<Laid>),
}

impl Diff {
    pub fn note(&self) -> &str {
        &self.note
    }
}

/// 折好的一行：+ / − / 空格 / …、旧的和新的行号（没有的、折下来的是 0）、字
type Laid = (char, usize, usize, String);

#[derive(Clone)]
struct Row {
    depth: usize,
    path: String,
    /// 没有的是一句说明（path 是空的；算目录的是一段的标题）
    item: Item,
}

pub fn bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.0} KB", n as f64 / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        _ => format!("{:.1} GB", n as f64 / 1_073_741_824.0),
    }
}

/// 目录下面的一项：照那台机器的写法接
fn join(dir: &str, name: &str) -> String {
    let slash = if dir.contains('\\') { '\\' } else { '/' };
    format!("{}{slash}{name}", dir.trim_end_matches(['/', '\\']))
}

/// 在哪个目录里
fn parent(path: &str) -> &str {
    path.rfind(['/', '\\']).map_or("", |at| &path[..at.max(1)])
}

/// path 在 dir 下面
fn under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir).is_some_and(|rest| rest.starts_with(['/', '\\']))
}

fn tint(status: &str) -> u32 {
    match status {
        "A" => look::GREEN,
        "D" => look::RED,
        _ => look::AMBER,
    }
}

/// 差异按宽度折行：等宽字，汉字算两个
fn fold(rows: &[Line], columns: usize) -> Vec<Laid> {
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let (mark, mut old, mut new, text) = match row {
            // 点了摆出来：记着是第几个
            Line::Gap { n, .. } => {
                out.push(('…', i, 0, format!("展开 {n} 行没变的")));
                continue;
            }
            Line::Same(old, new, t) => (' ', *old, *new, t),
            Line::Add(at, t) => ('+', 0, *at, t),
            Line::Del(at, t) => ('−', *at, 0, t),
        };
        let (mut line, mut used) = (String::new(), 0);
        for c in text.chars() {
            let wide = if c.is_ascii() { 1 } else { 2 };
            if used + wide > columns {
                out.push((mark, old, new, std::mem::take(&mut line)));
                (used, old, new) = (0, 0, 0);
            }
            line.push(c);
            used += wide;
        }
        out.push((mark, old, new, line));
    }
    out
}

impl Files {
    pub fn dotted(&self) -> bool {
        self.hidden
    }

    /// 从 dir 往下排，展开着的接着排；还没有的那几层记进 want
    fn lay(&mut self, dir: &str, depth: usize, brain: &brain::Brain, want: &mut Vec<String>) {
        want.push(dir.to_string());
        let said = |text: String| Row { depth, path: String::new(), item: Item { name: text, dir: false, size: 0, modified: 0 } };
        match brain.levels.get(dir) {
            None => self.rows.push(said(self.wait.into())),
            Some(Err(why)) => self.rows.push(said(why.clone())),
            Some(Ok((items, more))) => {
                let (mut any, hidden) = (false, self.hidden);
                for item in items.iter().filter(|i| hidden || !i.name.starts_with('.')) {
                    any = true;
                    let path = join(dir, &item.name);
                    let open = item.dir && self.open.contains(&path);
                    self.rows.push(Row { depth, path: path.clone(), item: item.clone() });
                    if open {
                        self.lay(&path, depth + 1, brain, want);
                    }
                }
                let text = match () {
                    _ if *more > 0 => format!("还有 {more} 个没列"),
                    _ if any => return,
                    _ if items.is_empty() => "空的".into(),
                    _ => "只有隐藏文件".into(),
                };
                self.rows.push(said(text));
            }
        }
    }

    /// 这段会话另外加的目录：接在下面，点开才列
    fn lay_more(&mut self, dirs: &[String], brain: &brain::Brain, want: &mut Vec<String>) {
        let row = |path: &str, name: &str| Row { depth: 0, path: path.into(), item: Item { name: name.into(), dir: true, size: 0, modified: 0 } };
        if !dirs.is_empty() {
            self.rows.push(row("", "另外加的目录"));
        }
        for dir in dirs {
            self.rows.push(row(dir, leaf(dir)));
            if self.open.contains(dir) {
                self.lay(dir, 1, brain, want);
            }
        }
    }

    pub fn holds(&self, x: f32, y: f32) -> bool {
        inside(self.pane, x, y)
    }
}

impl State {
    // ---------------- 开、关、跟着变 ----------------

    /// 换了会话：这边看着的记下，那边原来看着的接着看
    fn turn_files(&mut self) {
        let now = self.brain.current().map(str::to_string);
        if self.files.of != now {
            let had = std::mem::replace(&mut self.files.of, now.clone());
            // 刚开口的新对话有了编号：还是它
            if had.is_some() || self.files.file.is_none() {
                if let (Some(id), Some(v)) = (had, self.files.file.take()) {
                    self.files.seen.insert(id, (v.path().to_string(), v.diff.is_some()));
                }
                (self.files.scroll, self.files.keys) = (0.0, false);
                if let Some((path, diff)) = now.and_then(|id| self.files.seen.remove(&id)) {
                    self.open_file(&path, 0, diff);
                    self.files.keys = false;
                }
            }
        }
    }

    fn follow_files(&mut self) {
        self.turn_files();
        // 卡片开着：隔几秒看一眼。窗口不在前面、断着的时候不看
        if self.focused && self.brain.connected() && !self.behind {
            let at = self.files.looked.get_or_insert_with(Instant::now);
            if at.elapsed() >= LOOK {
                *at = Instant::now();
                self.brain.stale = true;
            }
            let next = *at + LOOK;
            self.wake_by(next);
        }
    }

    /// 搬去单独的窗口：看着的文件、展开着的目录、正取着的跟着走
    pub fn hand_files(&mut self) -> Files {
        self.close_find();
        // 放起来了的在这里停下，不带过去
        self.leave_player(false);
        let (f, fetch) = (&mut self.files, self.brain.fetch.take());
        Files { fetch, open: f.open.clone(), hidden: f.hidden, folded: f.folded, scroll: f.scroll, file: f.file.take(), ..Files::default() }
    }

    /// 单独的窗口放回来：原来看着的那段会话的记下
    pub fn take_files(&mut self, mut files: Files, of: &str) {
        match (self.brain.fetch.as_ref().map(|f| leaf(&f.path)), files.fetch.take()) {
            (Some(mine), Some(theirs)) => self.say(format!("还在取「{mine}」，「{}」停下了", leaf(&theirs.path))),
            (_, theirs) => self.brain.take_fetch(theirs),
        }
        let had = std::mem::take(&mut self.files);
        self.files = Files { seen: had.seen, of: Some(of.to_string()), ..files };
        if let (Some(id), Some(v)) = (had.of.filter(|id| id != of), had.file) {
            self.files.seen.insert(id, (v.path().to_string(), v.diff.is_some()));
        }
    }

    /// 在卡片里看一个文件：line 是跳到第几行，diff 是看改动
    pub fn open_file(&mut self, path: &str, line: usize, diff: bool) {
        // 卡片关着的时候换过会话：先换过来，不然一画就把它当成那边看着的收走了
        self.turn_files();
        self.close_find();
        self.brain.sought = None;
        let full = self.brain.full(path);
        let mut v = Viewer::new(if diff { &full } else { path }, line);
        if diff {
            v.diff = Some(Diff { note: crate::viewer::READING.into(), ..Diff::default() });
            self.brain.look_diff(&full);
        } else if !brain::is_image(path) {
            self.brain.read_file(path);
        }
        self.files.file = Some(Box::new(v));
        self.give_keys(true);
    }

    fn close_file(&mut self) {
        self.close_find();
        (self.files.file, self.files.keys) = (None, false);
    }

    /// 键盘给看着的文件，或者收回来。查找开着的话说的就不是它了
    pub fn give_keys(&mut self, on: bool) {
        if self.files.keys != on {
            self.close_find();
            self.files.keys = on;
        }
        if on {
            (self.terms.focused, self.web.keys) = (false, None);
        }
    }

    /// 键盘归看着的文件
    pub fn on_file(&self) -> bool {
        self.files.keys && self.card_on(Card::Files) && !self.in_sheet() && self.files.file.as_ref().is_some_and(|v| v.diff.is_none())
    }

    /// 要打字了：回到输入框
    pub fn leave_file(&mut self) {
        if self.focus_id().is_none() {
            self.give_keys(false);
        }
    }

    /// 看着的那个改了几行（这段会话没动过它是 None）
    fn change_of(&self, path: &str) -> Option<&Change> {
        self.brain.changes.iter().find(|c| c.path == path)
    }

    /// 目录重新看过了：看着的文件变了（智能体改的、别处改的）就重读
    fn renew_file(&mut self) {
        let Some(v) = self.files.file.as_mut() else { return };
        // 刚换到这段会话、改了哪些还没问回来：先别当成全撤回了
        if v.diff.is_some() && !self.brain.counted {
            return;
        }
        let full = self.brain.full(v.path());
        let Some(Ok((items, _))) = self.brain.levels.get(parent(&full)) else { return };
        let on_disk = items.iter().find(|i| i.name == leaf(&full)).map(|i| (i.size, i.modified));
        let change = self.brain.changes.iter().find(|c| c.path == full).filter(|_| v.diff.is_some()).map(|c| (c.added, c.removed));
        let now = (on_disk, change);
        if v.stamp.replace(now).is_none_or(|had| had == now) {
            return;
        }
        let path = v.path().to_string();
        match v.diff.is_some() {
            true if change.is_some() => self.brain.look_diff(&full),
            // 全撤回了：不再是改动
            true => self.open_file(&path, 0, false),
            false if brain::is_image(&path) => self.pictures.forget(|p| p == path),
            false => self.brain.read_file(&path),
        }
    }

    /// 改动读到了：看着的摆上，等着复制的复制
    pub fn follow_diff(&mut self) {
        let Some((path, got)) = self.brain.diff.take() else { return };
        let (texts, note) = match got {
            Err(e) => (None, format!("看不了：{e}")),
            Ok(d) if d["binary"] == true => (None, "不是文字文件，看不了改动".into()),
            Ok(d) if d["tooLarge"] == true => (None, "太大了，不逐行比较".into()),
            Ok(d) if d["known"] == false => (None, "命令改的，没留改之前的内容，不知道改了什么".into()),
            Ok(d) => {
                let text = |key: &str| d[key].as_str().unwrap_or("").to_string();
                let (old, new) = (text("old"), text("new"));
                let note = if old == new { "这段会话改过它，现在又和原来一样了" } else { "" };
                (Some((old, new)), note.to_string())
            }
        };
        if self.files.copying.take_if(|p| *p == path).is_some() {
            match &texts {
                Some(t) if note.is_empty() => self.copy_diff(&path, t),
                _ => self.say(format!("没有能复制的：{note}")),
            }
        }
        if let Some(d) = self.files.file.as_mut().filter(|v| v.path() == path).and_then(|v| v.diff.as_mut()) {
            let texts = texts.unwrap_or_default();
            // 没变的不动：展开的、滚到哪都留着
            if texts != d.texts || d.rows.is_empty() {
                (d.rows, d.laid) = (diff::rows(&texts.0, &texts.1), Default::default());
                d.texts = texts;
            }
            d.note = if d.rows.is_empty() && note.is_empty() { "和原来一样".into() } else { note };
        }
    }

    fn copy_diff(&mut self, path: &str, texts: &(String, String)) {
        let status = self.change_of(path).map_or("", |c| &c.status);
        self.copy(diff::patch(self.brain.short(path), status, &texts.0, &texts.1));
    }

    // ---------------- 点 ----------------

    /// 双击文件：用平时的程序打开。卡片窄的时候点一下就换成看文件了，第二下落在正文上，不能看点着了什么
    pub fn press_twice(&mut self, x: f32, y: f32) -> bool {
        let Some((at, from, path)) = self.files.tapped.take() else { return false };
        let again = at.elapsed() < Duration::from_millis(400) && (from.0 - x).abs() + (from.1 - y).abs() < 5.0;
        if !again || self.place.as_ref().is_none_or(|p| p.host.is_some()) {
            return false;
        }
        self.open_outside(&path);
        true
    }

    pub fn press_files(&mut self, hit: Hit) -> bool {
        let row = |st: &State, i: usize| st.files.rows.get(i).filter(|row| !row.path.is_empty()).cloned();
        let change = |st: &State, i: usize| st.brain.changes.get(i).cloned();
        match hit {
            Hit::Changes => self.toggle_card(Card::Files),
            Hit::Files(what) => self.press_card_file(what),
            Hit::Hidden => self.files.hidden ^= true,
            Hit::Leaf(i) => match row(self, i) {
                Some(r) if r.item.dir => {
                    if !self.files.open.remove(&r.path) {
                        self.files.open.insert(r.path.clone());
                        // 上次看过的先画着，再看一遍
                        self.brain.look_again(&r.path);
                    }
                }
                Some(r) => {
                    self.open_file(&r.path, 0, false);
                    self.files.tapped = Some((Instant::now(), self.mouse, r.path));
                }
                None => {}
            },
            Hit::File(i) => {
                if let Some(c) = change(self, i) {
                    self.open_file(&c.path, 0, true);
                    self.files.tapped = (c.status != "D").then(|| (Instant::now(), self.mouse, c.path));
                }
            }
            Hit::WholeFile(i) => {
                if let Some(c) = change(self, i) {
                    self.open_file(&c.path, 0, false);
                }
            }
            Hit::CopyDiff(i) => {
                let Some(c) = change(self, i) else { return true };
                let had = self.files.file.as_ref().filter(|v| v.path() == c.path).and_then(|v| v.diff.as_ref()).filter(|d| !d.rows.is_empty());
                match had.map(|d| d.texts.clone()) {
                    Some(texts) => self.copy_diff(&c.path, &texts),
                    None => {
                        self.brain.look_diff(&c.path);
                        self.files.copying = Some(c.path);
                    }
                }
            }
            Hit::Unfold(i) => {
                if let Some(d) = self.files.file.as_mut().and_then(|v| v.diff.as_mut()) {
                    diff::unfold(&mut d.rows, i, &d.texts.1);
                    d.laid = Default::default();
                }
            }
            Hit::Revert(_) | Hit::RevertAll if self.brain.generating() => {}
            Hit::Revert(i) => {
                if let Some(c) = change(self, i) {
                    self.brain.revert(Some(&c.path));
                }
            }
            Hit::RevertAll => self.brain.revert(None),
            _ => return false,
        }
        true
    }

    fn press_card_file(&mut self, what: Do) {
        let path = self.files.file.as_ref().map(|v| self.brain.full(v.path()));
        match what {
            Do::Refresh => {
                self.brain.stale = true;
                self.brain.renew_changes();
            }
            Do::More => self.pop_files(),
            Do::Side => {
                let on = self.kept.borrow().file_side();
                self.kept.borrow_mut().show_file_side(!on);
            }
            Do::Close => self.close_file(),
            Do::Diff(diff) => {
                if let Some(path) = path.filter(|_| self.files.file.as_ref().is_some_and(|v| v.diff.is_some() != diff)) {
                    self.open_file(&path, 0, diff);
                }
            }
            Do::Fold => self.files.folded ^= true,
            Do::Collapse => self.files.open.clear(),
            Do::CopyRoot => self.copy(self.brain.root()),
            Do::ShowRoot => self.show_file(self.brain.root()),
            Do::Wrap => self.kept.borrow_mut().switch_wrap(),
            Do::Zoom => self.viewing = path,
            Do::Keep => {
                if let Some(path) = path {
                    self.fetch_there(&path, true);
                }
            }
        }
    }

    /// 「更多」
    fn pop_files(&mut self) {
        let here = self.place.as_ref().is_some_and(|p| p.host.is_none());
        let free = !self.brain.generating();
        let reveal = if cfg!(target_os = "macos") { "在访达里看目录" } else { "看目录在哪" };
        let mut all = Vec::new();
        let path = self.files.file.as_ref().map(|v| self.brain.full(v.path()));
        if let Some(path) = &path {
            let at = self.brain.changes.iter().position(|c| c.path == *path);
            let known = at.is_some_and(|i| self.brain.changes[i].known);
            let gone = at.is_some_and(|i| self.brain.changes[i].status == "D");
            let words = self.files.file.as_ref().is_some_and(|v| v.count() > 0 && v.diff.is_none());
            all.extend([
                (here && !gone, "用默认程序打开", Hit::Context(Pop::Outside)),
                (!here && !gone, "存到这台", Hit::Context(Pop::Keep)),
                (true, "复制文件路径", Hit::Context(Pop::Link)),
                (words, "复制全文", Hit::CopyFile),
                (known, "复制改动", Hit::CopyDiff(at.unwrap_or(0))),
                (known && free, "撤回这个文件的改动", Hit::Revert(at.unwrap_or(0))),
                (true, "刷新", Hit::Files(Do::Refresh)),
            ]);
        }
        all.extend([
            (free && self.brain.changes.iter().any(|c| c.known), "撤回全部改动", Hit::RevertAll),
            (true, "自动换行", Hit::Files(Do::Wrap)),
            (true, "显示隐藏文件", Hit::Hidden),
            (!self.files.open.is_empty(), "目录全部收起", Hit::Files(Do::Collapse)),
            (true, "复制目录路径", Hit::Files(Do::CopyRoot)),
            (here, reveal, Hit::Files(Do::ShowRoot)),
        ]);
        let under = self.hits.iter().find(|h| h.1 == Hit::Files(Do::More)).map(|h| (h.0[0] + h.0[2], h.0[1] + h.0[3] + 4.0));
        self.pop_with(all.into_iter().filter(|i| i.0).map(|i| (i.1, i.2)).collect(), path.unwrap_or_default(), under);
    }

    /// 把这个路径写进输入框
    pub fn quote_path(&mut self, path: &str) {
        let path = self.brain.short(path).to_string();
        self.page = None;
        self.give_keys(false);
        self.leave_full();
        self.composer.insert(&if path.contains(char::is_whitespace) { format!("\"{path}\" ") } else { format!("{path} ") });
        self.relayout_composer();
    }

    /// 目录里第几行是哪个、是不是目录
    pub fn leaf_path(&self, i: usize) -> Option<(String, bool)> {
        self.files.rows.get(i).map(|r| (r.path.clone(), r.item.dir)).filter(|r| !r.0.is_empty())
    }

    // ---------------- 滚、拖 ----------------

    pub fn wheel_files(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        if !self.card_rect(Card::Files).is_some_and(|r| inside(r, x, y)) {
            return false;
        }
        // 不自动换行的：横着滚，或者按住 Shift 转滚轮（macOS 自己会换成横的）
        let aside = if dx == 0.0 && self.mods.shift_key() { dy } else { dx };
        let free = self.unwrapped() && (aside == dy || aside.abs() > dy.abs());
        match self.files.file.as_mut() {
            Some(v) if free && inside(self.files.pane, x, y) => v.across -= aside,
            Some(v) if inside(self.files.pane, x, y) => v.scroll -= dy,
            _ => self.files.scroll -= dy,
        }
        true
    }

    pub fn roll_files(&mut self, list: bool, to: impl Fn(f32) -> f32) {
        match self.files.file.as_mut() {
            Some(v) if !list => v.scroll = to(v.scroll),
            _ => self.files.scroll = to(self.files.scroll),
        }
    }

    /// 鼠标在单子和文件中间那条线上
    pub fn file_edge(&self, x: f32, y: f32) -> bool {
        let r = self.files.pane;
        !self.in_sheet() && self.card_on(Card::Files) && self.files.file.is_some() && self.files.list[2] > 0.0 && (x - r[0]).abs() < 4.0 && y >= r[1] && y < r[1] + r[3]
    }

    pub fn press_file_edge(&mut self, x: f32, y: f32) -> bool {
        if !self.file_edge(x, y) {
            return false;
        }
        if self.clicked(x, y) == 2 {
            self.kept.borrow_mut().widen_file_side(None); // 双击：回到平时那么宽
        } else {
            self.hold = Hold::FileEdge;
        }
        true
    }

    pub fn drag_file_edge(&mut self, x: f32) {
        self.kept.borrow_mut().widen_file_side(Some((x - self.files.list[0]).max(SIDE_LEAST)));
    }

    /// 卡片里能滚的一块：total 是里面一共多高，返回滚了多少
    pub fn scrolled_in(&mut self, place: Place, r: [f32; 4], total: f32, at: f32) -> f32 {
        let most = (total - r[3]).max(0.0);
        let at = at.clamp(0.0, most);
        let from = self.hits.len();
        self.zones.push(Zone { hits: from..from, top: r[1], bottom: r[1] + r[3], up: at > 0.5, down: at < most - 0.5, place });
        let of = match place {
            Place::File => Of::File,
            Place::Agents => Of::Agents,
            _ => Of::Files,
        };
        self.rail(of, [r[1], r[1] + r[3], r[0] + r[2]], r[3], total, at);
        at
    }

    pub fn end_zone(&mut self, place: Place) {
        let n = self.hits.len();
        self.zones.iter_mut().filter(|z| z.place == place).for_each(|z| z.hits.end = n);
    }

    // ---------------- 画 ----------------

    pub fn draw_files(&mut self, r: [f32; 4], right: f32, quads: &mut Vec<Quad>) {
        self.follow_files();
        // 底下要的几层目录，加上看着的文件在的那层（好知道它变了没有）
        let root = self.brain.root();
        let mut files = std::mem::take(&mut self.files);
        let mut want = Vec::new();
        files.rows.clear();
        files.wait = self.awaiting(crate::viewer::READING);
        files.lay(&root, 0, &self.brain, &mut want);
        let more: Vec<String> = self.brain.dirs().into_iter().flatten().map(|dir| self.brain.native(dir)).collect();
        files.lay_more(&more, &self.brain, &mut want);
        self.files = files;
        if let Some(v) = &self.files.file {
            want.push(parent(&self.brain.full(v.path())).to_string());
        }
        self.brain.look_levels(want);
        if std::mem::take(&mut self.brain.stepped) {
            self.brain.renew_changes();
        }
        self.renew_file();

        let file = self.files.file.is_some();
        let fits = r[2] >= SIDE_LEAST + FILE_LEAST;
        let side = file && fits && self.kept.borrow().file_side();
        let wide = match () {
            _ if !file => r[2],
            _ if side => self.kept.borrow().file_side_wide().unwrap_or(SIDE).clamp(SIDE_LEAST, r[2] - FILE_LEAST).round(),
            _ => 0.0,
        };
        self.draw_files_bar(r, right, side, fits, &root, quads);
        let (top, h) = (r[1] + self.bar(), r[3] - self.bar() - 6.0);
        let rails = self.rail_count();
        self.files.list = [r[0], top, wide, h];
        if wide > 0.0 {
            self.draw_list([r[0] + 6.0, top, wide - 8.0, h], &root, quads);
        }
        self.files.pane = if file { [r[0] + wide, top, r[2] - wide, h] } else { [0.0; 4] };
        if file {
            let pane = self.files.pane;
            if self.cards.only.is_none() {
                quads.push(Quad::new(r[0], top, r[2], 1.0, rgba(look::FILL2, 1.0), 0.0, NO_CLIP));
            }
            if side {
                let hot = self.hold == Hold::FileEdge || self.hold == Hold::None && self.file_edge(self.mouse.0, self.mouse.1);
                quads.push(Quad::new(pane[0] - 0.5, top, 1.0, h + 5.0, rgba(look::FILL2, 1.0), 0.0, NO_CLIP));
                if hot {
                    quads.push(Quad::new(pane[0] - 2.5, top + h / 2.0 - 25.0, 5.0, 50.0, rgba(look::ACCENT, 1.0), 2.5, NO_CLIP));
                }
            }
            self.draw_pane(pane, quads);
        }
        self.draw_rails(rails, quads);
    }

    /// 标题栏：没看文件是目录的名字、刷新；看着文件是单子的开关、文件名、关掉它
    fn draw_files_bar(&mut self, r: [f32; 4], right: f32, side: bool, fits: bool, root: &str, quads: &mut Vec<Quad>) {
        let y = r[1] + self.bar() / 2.0 - 14.0;
        let r = [self.bar_left(r), r[1], r[2], r[3]];
        let mut right = right - 28.0;
        let mut key = |st: &mut State, x: f32, icon: Icon, label: &str, what: Do, color: u32| {
            let b = [x, y, 28.0, 28.0];
            st.bar_sign(icon, label, b, color, quads);
            st.hits.push((b, Hit::Files(what)));
        };
        key(self, right, Icon::More, "更多", Do::More, look::SOFT);
        let Some(v) = &self.files.file else {
            right -= 28.0;
            key(self, right, Icon::Refresh, "刷新", Do::Refresh, look::SOFT);
            self.text.push(Src::Icon(Icon::Folder, 16), r[0] + 14.0, y + 6.0, NO_CLIP, look::DIM);
            let name = Some(leaf(root.trim_end_matches(['/', '\\']))).filter(|n| !n.is_empty()).unwrap_or(root).to_string();
            let lw = self.words(&name, 13.5, false, r[0] + 38.0, y + 5.0, right - r[0] - 46.0, NO_CLIP, look::SOFT);
            self.explain(root, [r[0] + 10.0, y, lw + 30.0, 28.0], NO_CLIP);
            return;
        };
        let (path, full) = (v.path().to_string(), self.brain.full(v.path()));
        let label = match () {
            _ if !fits => "卡片太窄，放不下文件列表",
            _ if side => "收起文件列表",
            _ => "显示文件列表",
        };
        key(self, r[0] + 6.0, Icon::Side, label, Do::Side, if side { look::ACCENT } else { look::SOFT });
        let status = self.change_of(&full).map(|c| c.status.clone());
        let lw = self.words(leaf(&path), 13.5, false, r[0] + 40.0, y + 5.0, right - r[0] - 76.0, NO_CLIP, status.as_deref().map_or(look::INK, tint));
        if status.as_deref() == Some("D") {
            quads.push(Quad::new(r[0] + 40.0, y + 14.0, lw, 1.0, rgba(look::RED, 1.0), 0.0, NO_CLIP));
        }
        self.explain(&full, [r[0] + 40.0, y, lw, 28.0], NO_CLIP);
        let b = [r[0] + 40.0 + lw + 4.0, y + 3.0, 22.0, 22.0];
        self.small_sign(Icon::Close, "关掉这个文件", b, NO_CLIP, look::DIM);
        self.hits.push((b, Hit::Files(Do::Close)));
    }

    /// 「+3 −1」从右往左写，返回最左边
    fn counts(&mut self, added: u64, removed: u64, right: f32, y: f32, clip: [f32; 4]) -> f32 {
        let mut x = right;
        for (n, sign, color) in [(removed, '−', look::RED), (added, '+', look::GREEN)] {
            if n > 0 {
                x = self.text_right(&format!("{sign}{n}"), x, y, clip, color) - 5.0;
            }
        }
        x
    }

    /// 一行的底：指着的、看着的那个
    fn row_back(&mut self, r: [f32; 4], on: bool, clip: [f32; 4], quads: &mut Vec<Quad>) -> bool {
        let over = self.over(r) && self.mouse.1 > clip[1] && self.mouse.1 < clip[3];
        if over || on {
            quads.push(Quad::fill(r, if over { look::FILL1 } else { look::FILL2 }, 6.0, clip));
        }
        over
    }

    /// 单子：这段会话改了哪些、整棵目录
    fn draw_list(&mut self, r: [f32; 4], root: &str, quads: &mut Vec<Quad>) {
        let (changes, rows) = (self.brain.changes.clone(), std::mem::take(&mut self.files.rows));
        let (folded, free) = (self.files.folded, !self.brain.generating());
        let shown = if folded { 0 } else { changes.len() };
        let heads = if changes.is_empty() { 0.0 } else { (ROW + 4.0) * 2.0 };
        let at = self.files.file.as_ref().map(|v| self.brain.full(v.path()));
        let total = heads + (shown + rows.len()) as f32 * ROW + 6.0;
        let scroll = self.scrolled_in(Place::Files, r, total, self.files.scroll);
        self.files.scroll = scroll;
        let clip = [r[0], r[1], r[0] + r[2], r[1] + r[3]];
        let (x, right) = (r[0] + 6.0, r[0] + r[2] - 14.0);
        let mut y = r[1] + 2.0 - scroll;
        let seen = |y: f32| y + ROW > clip[1] && y < clip[3];
        if heads > 0.0 {
            let head = [r[0], y, r[2], ROW];
            let sum = |f: fn(&Change) -> u64| changes.iter().map(f).sum::<u64>();
            if seen(y) {
                let over = self.over(head) && self.mouse.1 > clip[1];
                quads.push(Quad::fill(head, if over { look::FILL2 } else { look::FILL1 }, 6.0, clip));
                self.words(if folded { "▸" } else { "▾" }, 13.0, false, x, y + 3.5, 14.0, clip, look::DIM);
                let left = self.counts(sum(|c| c.added), sum(|c| c.removed), right, y + 4.5, clip);
                self.words(&format!("本次会话改动 · {} 个文件", changes.len()), 12.0, true, x + 16.0, y + 5.0, left - x - 22.0, clip, look::DIM);
                self.hit_in(head, clip, Hit::Files(Do::Fold));
            }
            y += ROW + 4.0;
            for (i, c) in changes.iter().enumerate().take(shown) {
                let row = [r[0], y, r[2], ROW];
                y += ROW;
                if !seen(row[1]) {
                    continue;
                }
                let over = self.row_back(row, at.as_deref() == Some(c.path.as_str()), clip, quads);
                self.hit_in(row, clip, Hit::File(i));
                let gone = c.status == "D";
                self.words(&c.status, 12.0, true, x + 2.0, row[1] + 5.0, 14.0, clip, tint(&c.status));
                self.text.push(Src::Icon(kind(&c.path), 15), x + 18.0, row[1] + 5.5, clip, look::DIM);
                let mut edge = right;
                if over && c.known && free {
                    let b = [right - 20.0, row[1] + 2.0, 22.0, 22.0];
                    self.small_sign(Icon::Undo, "撤回这个文件的改动", b, clip, look::SOFT);
                    self.hit_in(b, clip, Hit::Revert(i));
                    edge -= 26.0;
                }
                if c.known {
                    edge = self.counts(c.added, c.removed, edge, row[1] + 4.5, clip);
                } else {
                    let q = self.text_right("?", edge, row[1] + 4.5, clip, look::FAINT);
                    self.explain("命令改的，没留改之前的内容，不知道改了什么", [q - 4.0, row[1], 18.0, ROW], clip);
                    edge = q - 6.0;
                }
                let left = x + 40.0;
                let lw = self.words(leaf(&c.path), 13.0, false, left, row[1] + 4.0, edge - left - 4.0, clip, if gone { look::DIM } else { look::INK });
                if gone {
                    quads.push(Quad::new(left, row[1] + 13.0, lw, 1.0, rgba(look::DIM, 1.0), 0.0, clip));
                }
                let folder = parent(&c.path);
                let room = edge - left - lw - 14.0;
                if folder != root && room > 30.0 {
                    let folder = self.tail(self.brain.named(folder).to_string(), 12.0, room);
                    self.words(&folder, 12.0, false, left + lw + 8.0, row[1] + 5.0, room, clip, look::FAINT);
                }
            }
            if seen(y) {
                quads.push(Quad::fill([r[0], y + 2.0, r[2], ROW], look::FILL1, 6.0, clip));
                self.words("全部文件", 12.0, true, x + 16.0, y + 7.0, right - x - 16.0, clip, look::DIM);
            }
            y += ROW + 4.0;
        }
        for (i, row) in rows.iter().enumerate() {
            let ry = y + i as f32 * ROW;
            if !seen(ry) {
                continue;
            }
            let left = x + row.depth as f32 * INDENT;
            if row.path.is_empty() && row.item.dir {
                quads.push(Quad::fill([r[0], ry, r[2], ROW - 1.0], look::FILL1, 6.0, clip));
                self.words(&row.item.name, 12.0, true, x + 16.0, ry + 5.0, right - x - 16.0, clip, look::DIM);
                continue;
            }
            if row.path.is_empty() {
                self.words(&row.item.name, 12.5, false, left + 18.0, ry + 5.0, right - left - 18.0, clip, look::FAINT);
                continue;
            }
            let back = [r[0], ry, r[2], ROW];
            let over = self.row_back(back, at.as_deref() == Some(row.path.as_str()), clip, quads);
            self.hit_in(back, clip, Hit::Leaf(i));
            let change = changes.iter().find(|c| c.path == row.path);
            let mut edge = right;
            if row.item.dir {
                self.words(if self.files.open.contains(&row.path) { "▾" } else { "▸" }, 13.0, false, left, ry + 3.5, 14.0, clip, look::DIM);
                if changes.iter().any(|c| under(&c.path, &row.path)) {
                    quads.push(Quad::new(right - 7.0, ry + 10.0, 6.0, 6.0, rgba(look::AMBER, 1.0), 3.0, clip));
                    edge -= 14.0;
                }
            } else if over {
                edge = self.text_right(&bytes(row.item.size), right, ry + 4.5, clip, look::FAINT) - 6.0;
            } else if let Some(c) = change {
                edge = self.counts(c.added, c.removed, right, ry + 4.5, clip);
            }
            let (icon, color) = if row.item.dir { (Icon::Folder, look::ACCENT) } else { (kind(&row.item.name), look::DIM) };
            self.text.push(Src::Icon(icon, 15), left + 16.0, ry + 5.5, clip, color);
            let color = match change {
                Some(c) => tint(&c.status),
                None if row.item.name.starts_with('.') => look::DIM,
                None => look::INK,
            };
            let lw = self.words(&row.item.name, 13.0, false, left + 38.0, ry + 4.0, edge - left - 42.0, clip, color);
            // 另外加的目录：在哪
            let room = edge - left - lw - 56.0;
            if row.depth == 0 && row.item.dir && room > 30.0 && self.brain.dirs().is_some_and(|dirs| dirs.iter().any(|dir| self.brain.native(dir) == row.path)) {
                let at = self.tail(parent(&row.path).to_string(), 12.0, room);
                self.words(&at, 12.0, false, left + lw + 46.0, ry + 5.0, room, clip, look::FAINT);
            }
        }
        self.files.rows = rows;
        self.end_zone(Place::Files);
    }

    /// 长的路径留后面：…/b/c.rs
    fn tail(&mut self, path: String, size: f32, room: f32) -> String {
        let mut rest = path.as_str();
        let mut out = path.clone();
        while self.text.label(&out, size, false, None).1 > room {
            let Some(at) = rest.find(['/', '\\']) else { break };
            out = format!("…{}", &rest[at..]); // 斜杠照原来的
            rest = &rest[at + 1..];
        }
        out
    }

    /// 看着的文件：上面一条是它在哪、看内容还是改动，下面是正文
    fn draw_pane(&mut self, r: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(v) = &self.files.file else { return };
        let (path, diff) = (v.path().to_string(), v.diff.is_some());
        let full = self.brain.full(&path);
        let clip = [r[0], r[1], r[0] + r[2], r[1] + r[3]];
        let mut right = r[0] + r[2] - 10.0;
        let y = r[1] + 1.0;
        let at = self.brain.changes.iter().position(|c| c.path == full);
        if let Some((i, c)) = at.map(|i| (i, self.brain.changes[i].clone())) {
            // 删掉了的只有改动可看
            if c.status != "D" {
                for (label, on) in [("改动", true), ("内容", false)] {
                    let (k, lw, lh) = self.text.label(label, 12.0, on == diff, None);
                    let b = [right - lw - 16.0, y + 5.0, lw + 16.0, 24.0];
                    if on {
                        quads.push(Quad::fill([b[0] - lw - 18.0, b[1], (lw + 17.0) * 2.0, 24.0], look::FILL1, 6.0, clip));
                    }
                    if on == diff {
                        quads.push(Quad::fill(b, look::FILL3, 6.0, clip));
                    }
                    self.text.push(Src::Label(k), b[0] + 8.0, b[1] + (24.0 - lh) / 2.0, clip, if on == diff { look::INK } else { look::DIM });
                    self.hits.push((b, Hit::Files(Do::Diff(on))));
                    self.picked(b, on == diff);
                    right = b[0] - 2.0;
                }
                right -= 8.0;
            }
            right = self.counts(c.added, c.removed, right, y + 9.0, clip) - 4.0;
            if c.known && !self.brain.generating() {
                let b = [right - 24.0, y + 5.0, 24.0, 24.0];
                self.small_sign(Icon::Undo, "撤回这个文件的改动", b, clip, look::SOFT);
                self.hits.push((b, Hit::Revert(i)));
                right = b[0] - 6.0;
            }
        }
        let short = self.brain.named(&full).to_string();
        let room = right - r[0] - 16.0;
        let short = self.tail(short, 12.0, room);
        self.words(&short, 12.0, false, r[0] + 12.0, y + 9.0, room, clip, look::FAINT);
        quads.push(Quad::new(r[0], r[1] + STRIP, r[2], 1.0, rgba(look::FILL2, 1.0), 0.0, NO_CLIP));
        let body = [r[0], r[1] + STRIP + 1.0, r[2], r[3] - STRIP - 1.0];
        if let Some(since) = self.files.file.as_ref().and_then(|v| v.reading()).filter(|_| !brain::is_image(&path)) {
            let note = self.awaiting("");
            if !note.is_empty() {
                self.files.file.as_mut().unwrap().wait();
                self.middle(note, body);
            } else if self.late(since) {
                // 一眨眼就读到的不闪一下
                self.bones(crate::bones::Kind::Lines, [body[0] + 12.0, body[1], body[2] - 24.0, body[3]], [body[0], body[1], body[0] + body[2], body[1] + body[3]]);
            }
        } else if diff {
            self.draw_diff(body, quads);
        } else if brain::is_image(&path) {
            self.draw_file_picture(&path, body);
        } else {
            self.draw_file_text(body, quads);
        }
        self.end_zone(Place::File);
    }

    /// 在文件里找：那一条盖在正文上面
    pub fn draw_file_find(&mut self, quads: &mut Vec<Quad>) {
        if self.find.open && self.on_file() {
            let r = self.files.pane;
            let wide = (r[2] - 20.0).min(350.0);
            self.text.top = true;
            self.draw_find([r[0] + r[2] - wide - 12.0, r[1] + STRIP + 7.0, wide, 42.0], quads);
            self.text.top = false;
        }
    }

    fn draw_file_text(&mut self, r: [f32; 4], quads: &mut Vec<Quad>) {
        let v = self.files.file.as_ref().unwrap();
        let (note, opens, path, n, size) = (v.note.clone(), v.opens, v.path().to_string(), v.count(), v.size());
        let far = self.place.as_ref().is_some_and(|p| p.host.is_some());
        if !note.is_empty() {
            let about = |y: f32| [r[0], y, r[2], 0.0];
            if opens && crate::player::media(&path).is_some() {
                let card = crate::player::within(&path, r);
                self.middle(&note, about(card[1] - 52.0));
                self.hits.push((card, Hit::OpenFile));
                self.draw_player(&path, card, NO_CLIP, quads);
                self.name(&self.play_label(&path), card, None);
                return;
            }
            let y = self.middle(&note, r);
            if let Some(label) = opens.then(|| self.open_label(&path)).flatten() {
                let w = self.button_w(&label, Hit::OpenFile, look::TINT);
                self.button(r[0] + (r[2] - w) / 2.0, y + 32.0, &label, look::TINT, look::INK, Hit::OpenFile, quads);
            } else if far && (size > 0 || note == crate::brain::TOO_BIG) {
                // 这里看不了、也开不了的，拿回来自己用
                let (label, hit) = (self.keep_label(&self.brain.full(&path)), Hit::Files(Do::Keep));
                let w = self.button_w(&label, hit, look::TINT);
                self.button(r[0] + (r[2] - w) / 2.0, y + 32.0, &label, look::TINT, look::INK, hit, quads);
            }
            return;
        }
        self.draw_code([r[0], r[1], r[2], r[3] - FOOT], quads);
        self.words(&format!("{n} 行 · {}", bytes(size)), 12.0, false, r[0] + 12.0, r[1] + r[3] - FOOT + 5.0, r[2] - 24.0, NO_CLIP, look::DIM);
    }

    /// 图：放得下就原样大，点了放大看
    fn draw_file_picture(&mut self, path: &str, r: [f32; 4]) {
        let clip = [r[0], r[1], r[0] + r[2], r[1] + r[3]];
        let text = match self.pictures.look(path, true) {
            crate::pictures::Look::Ready(w, h) => {
                let s = self.scale();
                let k = ((r[2] - 24.0) / (w / s)).min((r[3] - 24.0) / (h / s)).min(1.0);
                let (w, h) = (w / s * k, h / s * k);
                let at = [r[0] + (r[2] - w) / 2.0, r[1] + 12.0, w, h];
                self.pictures.push(path, true, at, clip, 0.0);
                self.hits.push((at, Hit::Files(Do::Zoom)));
                self.name("放大看", at, None);
                return;
            }
            crate::pictures::Look::Wait => self.awaiting("正在读图…"),
            crate::pictures::Look::Failed => "图看不了",
        };
        self.middle(text, r);
    }

    /// 没东西可看时写在中间偏上的一句。回写在哪么高
    fn middle(&mut self, text: &str, r: [f32; 4]) -> f32 {
        let y = r[1] + (r[3] * 0.36).max(20.0);
        let (k, lw, _) = self.text.label(text, 13.0, false, Some(r[2] - 30.0));
        self.text.push(Src::Label(k), r[0] + (r[2] - lw) / 2.0, y, NO_CLIP, look::DIM);
        y
    }

    /// 改动：两列行号（改之前、改之后）、+ / −、正文；没变的收成一行，点了展开
    fn draw_diff(&mut self, r: [f32; 4], quads: &mut Vec<Quad>) {
        let v = self.files.file.as_mut().unwrap();
        let (d, had) = (v.diff.as_mut().unwrap(), v.scroll);
        if d.rows.is_empty() {
            let note = d.note.clone();
            self.middle(&note, r);
            return;
        }
        let most = d.rows.iter().map(|l| match l {
            Line::Gap { old, new, n } => old.max(new) + n,
            Line::Same(a, b, _) => *a.max(b),
            Line::Add(a, _) | Line::Del(a, _) => *a,
        });
        let number = most.max().unwrap_or(0).to_string().len().max(2) as f32 * 6.7 + 10.0;
        let left = r[0] + number * 2.0 + 24.0;
        let free = self.unwrapped();
        let width = if free { f32::INFINITY } else { r[0] + r[2] - left - 14.0 };
        let v = self.files.file.as_mut().unwrap();
        let d = v.diff.as_mut().unwrap();
        let mut at = had;
        if d.laid.0 != width {
            // 宽窄变了：最上面看着的那行还在最上面
            let starts = |all: &[Laid], n: usize| all.iter().take(n).filter(|l| l.0 == '…' || l.1 + l.2 > 0).count();
            let top = starts(&d.laid.1, (had / LINE_H) as usize + 1);
            let was = d.laid.0;
            d.laid = (width, fold(&d.rows, viewer::columns(width)));
            v.wide = if free { d.laid.1.iter().filter(|l| l.0 != '…').map(|l| viewer::breadth(&l.3)).fold(0.0, f32::max) } else { 0.0 };
            if was > 0.0 && top > 0 {
                at = (0..d.laid.1.len()).find(|&n| starts(&d.laid.1, n + 1) == top).unwrap_or(0) as f32 * LINE_H + had % LINE_H;
            }
        }
        let lines = std::mem::take(&mut d.laid.1);
        let scroll = self.scrolled_in(Place::File, r, lines.len() as f32 * LINE_H + 8.0, at);
        self.files.file.as_mut().unwrap().scroll = scroll;
        let clip = [r[0], r[1], r[0] + r[2], r[1] + r[3]];
        // 往右滚过去的字不盖着行号和 + −
        let inner = [left - 3.0, clip[1], clip[2], clip[3]];
        let from = left - self.scrolled_across(r, left - r[0]);
        let mut wide = 0.0f32;
        let first = (scroll / LINE_H).floor() as usize;
        for (i, (mark, old, new, text)) in lines.iter().enumerate().skip(first).take((r[3] / LINE_H).ceil() as usize + 1) {
            let y = r[1] + 4.0 + i as f32 * LINE_H - scroll;
            let row = [r[0], y, r[2], LINE_H];
            if *mark == '…' {
                let over = self.over(row) && self.mouse.1 > clip[1];
                quads.push(Quad::new(row[0], row[1], row[2], row[3], rgba(if over { look::FILL2 } else { look::FILL1 }, 1.0), 0.0, clip));
                self.hit_in(row, clip, Hit::Unfold(*old));
                self.words(&format!("… {text}"), 12.0, false, r[0] + 12.0, y + 1.5, r[2] - 24.0, clip, if over { look::INK } else { look::DIM });
                continue;
            }
            let (back, color) = match mark {
                '+' => (Some(look::GREEN_LINE), look::GREEN),
                '−' => (Some(look::RED_LINE), look::RED),
                _ => (None, look::SOFT),
            };
            if let Some(back) = back {
                quads.push(Quad::new(row[0], row[1], row[2], row[3], rgba(back, 1.0), 0.0, clip));
            }
            for (n, edge) in [(old, r[0] + number), (new, r[0] + number * 2.0)] {
                if *n > 0 {
                    let (k, lw, lh) = self.text.mono(&n.to_string(), 11.0);
                    self.text.push(Src::Label(k), edge - lw, y + (LINE_H - lh) / 2.0, clip, look::FAINT);
                }
            }
            // 折下来的那几截不再写 + −
            if *mark != ' ' && *old + *new > 0 {
                let (k, _, lh) = self.text.mono(&mark.to_string(), SIZE);
                self.text.push(Src::Label(k), left - 14.0, y + (LINE_H - lh) / 2.0, clip, color);
            }
            let (k, lw, lh) = self.text.mono(text, SIZE);
            self.text.push(Src::Label(k), from, y + (LINE_H - lh) / 2.0, inner, if *mark == ' ' { look::SOFT } else { look::INK });
            wide = wide.max(lw);
        }
        let v = self.files.file.as_mut().unwrap();
        v.diff.as_mut().unwrap().laid.1 = lines;
        v.wide = if free { v.wide.max(wide) } else { 0.0 };
    }
}

fn kind(path: &str) -> Icon {
    if brain::is_image(path) { Icon::Image } else { Icon::File }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_open_levels_and_asks_for_the_rest() {
        let mut b = brain::Brain::new();
        let got = serde_json::json!({ "items": [{ "name": ".git", "dir": true }, { "name": "src", "dir": true }, { "name": "a.txt", "size": 2048 }], "more": 3 });
        b.levels.insert("/w".into(), level(&got));
        b.levels.insert("/w/src".into(), Err("打不开".into()));
        let mut files = Files { open: ["/w/src".to_string(), "/w/别处".into()].into(), wait: "等着", ..Files::default() };
        let mut want = Vec::new();
        files.lay("/w", 0, &b, &mut want);
        let rows: Vec<String> = files.rows.iter().map(|r| format!("{}{}", " ".repeat(r.depth), r.item.name)).collect();
        assert_eq!((rows, want), (vec!["src".to_string(), " 打不开".into(), "a.txt".into(), "还有 3 个没列".into()], vec!["/w".to_string(), "/w/src".into()]));
        assert_eq!((join("C:\\w", "a"), join("/", "a"), bytes(2048), bytes(5 << 20)), ("C:\\w\\a".into(), "/a".into(), "2 KB".into(), "5.0 MB".into()));
        assert_eq!((parent("/w/a.txt"), parent("/a"), parent("C:\\w\\a"), parent("a")), ("/w", "/", "C:\\w", ""));
        // 另外加的目录接在下面，点开的才列、才去问
        (files.rows, want) = (Vec::new(), Vec::new());
        files.open.insert("/别处/图".into());
        files.lay_more(&["/别处/图".to_string(), "/别处/文".into()], &b, &mut want);
        let rows: Vec<_> = files.rows.iter().map(|r| (r.depth, r.path.as_str(), r.item.name.as_str())).collect();
        assert_eq!((rows, want), (vec![(0, "", "另外加的目录"), (0, "/别处/图", "图"), (1, "", "等着"), (0, "/别处/文", "文")], vec!["/别处/图".to_string()]));
        assert!(under("/w/src/a", "/w/src") && !under("/w/src2/a", "/w/src") && !under("/w/src", "/w/src"));
    }

    #[test]
    fn folds_a_diff_with_both_numbers() {
        let rows = diff::rows("一\n二\n三\n四\n五\n六\n七\n八\n", "一\n二\n三\n四\n五\n六\n七\n很长的一行\n");
        let got = fold(&rows, 6);
        assert_eq!(got[0], ('…', 0, 0, "展开 4 行没变的".into()));
        assert_eq!(got[1], (' ', 5, 5, "五".into()));
        assert_eq!(got[4..], [('−', 8, 0, "八".into()), ('+', 0, 8, "很长的".into()), ('+', 0, 0, "一行".into())]);
    }
}
