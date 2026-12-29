//! 看一个文件的内容：从大脑那台上读（远程的也一样），上色、带行号，写了第几行就跳过去。只看，不改；能选、能复制、能找。
//! 画在右边的文件卡片里（files.rs）；设置里点的「看文件」是设置里的一页。

use std::ops::Range;

use crate::code::{self, Hl, Tok};
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::cards::Card;
use crate::pages::{Kind, Page};
use crate::places::leaf;
use crate::rail::Of;
use crate::ring::Place;
use crate::text::Src;
use crate::{Hit, Hold, State, brain, look, opener};
use winit::keyboard::NamedKey;

const LINE_H: f32 = 19.0;
const SIZE: f32 = 12.5;
/// 等宽字一列多宽
pub const COLUMN: f32 = SIZE * 0.602;
const NUMBER_W: f32 = 60.0;
/// 不自动换行时一行最多这么多列，再长的照样折：压成一行的文件几兆长，整行排一遍要卡很久
const LONGEST: usize = 1000;
/// 文字文件最多看多大
pub const MOST: usize = 4 << 20;

type Colors = Vec<(Range<usize>, Tok)>;
/// 文件里的一处：第几行（从 0 数）、第几个字节
type Spot = (usize, usize);

/// 折好的一行：是第几行（从 0 数）的、从第几个字节起，字、上色
struct Laid {
    line: usize,
    from: usize,
    text: String,
    colors: Colors,
}

/// 还没读到时的 note：画成灰条，不写出来
pub const READING: &str = "正在读…";

#[derive(Default)]
pub struct Viewer {
    /// 什么时候开始读的
    since: Option<std::time::Instant>,
    /// 要的那个（可能是相对路径）、跳到第几行
    path: String,
    line: usize,
    lines: Vec<(String, Colors)>,
    /// 还没读到、看不成的时候说什么
    pub note: String,
    laid: (f32, Vec<Laid>),
    /// 画在哪、折好的第一行画在多高；每行的字从哪开始
    rect: [f32; 4],
    origin: (f32, f32),
    /// 选着的：从哪按下、拖到哪
    sel: Option<(Spot, Spot)>,
    /// 找到的每一处（行、从、到）、现在在第几处
    found: Vec<(usize, usize, usize)>,
    here: usize,
    /// 照名字找过了、没有这个文件
    sought: bool,
    missing: bool,
    /// 读到了，是交给系统的程序打开的那几类（opener.rs）
    pub opens: bool,
    /// 多大；读到的原样（刷新时没变的不动）
    size: u64,
    raw: Vec<u8>,
    /// 在卡片里滚到哪（设置里的那页归页管）
    pub scroll: f32,
    /// 不自动换行时往右滚了多少、最长的一行多宽
    pub across: f32,
    pub wide: f32,
    /// 列目录时看到的大小、什么时候改的，看改动的加上增删几行：变了就重读
    pub stamp: Option<Stamp>,
    /// 看的是改动，不是内容（files.rs）
    pub diff: Option<crate::files::Diff>,
    /// 从哪页来的，关掉就回去
    pub from: Option<Box<Page>>,
}

/// 没有目录的名字：结尾是这些才当文件（不然 self.x、v1.a 也成了文件）
pub const KNOWN: &str = " rs toml lock md txt json jsonl yaml yml py js jsx ts tsx mjs vue svelte html css scss swift m mm h c cc cpp hpp cs java kt gradle go rb php lua sh zsh bash ps1 bat sql qml cmake xml plist svg csv log ini conf env proto dart zig pdf png jpg jpeg gif webp mp4 mov m4v webm mkv avi mp3 wav m4a aac flac ogg opus docx xlsx pptx ";
const BARE: &str = " Makefile Dockerfile README LICENSE Cargo.lock .gitignore .env ";

/// 「src/main.rs:12」这样的：（路径、第几行）；不像文件的是 None
pub fn file_ref(text: &str) -> Option<(&str, usize)> {
    let text = text.trim().strip_prefix("file://").unwrap_or(text.trim());
    let digits = |t: &str| t.bytes().take_while(u8::is_ascii_digit).count();
    // 后面的 :12、:12:5、:12-30、#L12-L30
    let (mut path, mut line) = (text, 0);
    let tail = text.rfind('#').filter(|at| text[at + 1..].starts_with('L')).map(|at| (at, at + 2));
    let tail = tail.or_else(|| text.char_indices().find(|(at, c)| *c == ':' && *at > 1 && digits(&text[at + 1..]) > 0).map(|(at, _)| (at, at + 1)));
    if let Some((at, from)) = tail {
        let n = digits(&text[from..]);
        if n == 0 || !text[from + n..].chars().all(|c| c.is_ascii_digit() || ":-–L".contains(c)) {
            return None;
        }
        (path, line) = (&text[..at], text[from..from + n].parse().unwrap_or(0));
    }
    let name = leaf(path);
    let whole = path.starts_with('/') || path.as_bytes().get(1) == Some(&b':');
    let odd = |c: char| "<>|\"'*?{}$()=,;`".contains(c) || c.is_control() || (c.is_whitespace() && !whole);
    if path.contains("://") || path.contains(odd) || path.starts_with('~') || path.len() > 400 {
        return None;
    }
    let listed = |list: &str, word: &str| !word.is_empty() && list.contains(&format!(" {word} "));
    let ext = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).map_or("", |x| x.1);
    let like = (1..=8).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) && ext.bytes().any(|b| b.is_ascii_alphabetic());
    let yes = listed(BARE, name) || if path.len() > name.len() { like } else { listed(KNOWN, &ext.to_lowercase()) };
    yes.then_some((path, line))
}

/// 一行按多少列折开：等宽字，汉字算两个；颜色跟着切
fn fold(at: usize, text: &str, colors: &Colors, columns: usize, out: &mut Vec<Laid>) {
    // 颜色是从左到右排的：切过去的不再看（一行几兆的文件，每次从头找要卡几秒）
    let mut passed = 0;
    let mut cut = |from: usize, to: usize| {
        passed += colors[passed..].iter().take_while(|(r, _)| r.end <= from).count();
        let colors = colors[passed..].iter().take_while(|(r, _)| r.start < to).map(|(r, tok)| (r.start.max(from) - from..r.end.min(to) - from, *tok)).collect();
        out.push(Laid { line: at, from, text: text[from..to].to_string(), colors });
    };
    let (mut from, mut used) = (0, 0);
    for (i, c) in text.char_indices() {
        let wide = if c.is_ascii() { 1 } else { 2 };
        if used + wide > columns {
            cut(from, i);
            (from, used) = (i, 0);
        }
        used += wide;
    }
    cut(from, text.len());
}

/// 这么宽放几列；不自动换行的宽是无穷大
pub fn columns(width: f32) -> usize {
    if width.is_finite() { (width / COLUMN).floor().max(10.0) as usize } else { LONGEST }
}

/// 大概多宽：汉字用的字体比两列窄一点
pub fn breadth(text: &str) -> f32 {
    text.chars().map(|c| if c.is_ascii() { COLUMN } else { SIZE }).sum()
}

type Stamp = (Option<(u64, u64)>, Option<(u64, u64)>);

impl Viewer {
    pub fn new(path: &str, line: usize) -> Viewer {
        Viewer { since: Some(std::time::Instant::now()), path: path.into(), line, note: READING.into(), ..Default::default() }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// 还没读到：从什么时候等的
    pub fn reading(&self) -> Option<std::time::Instant> {
        self.since.filter(|_| self.diff.as_ref().map_or(self.note.as_str(), |d| d.note()) == READING)
    }

    /// 断着：从连上了才算在读
    pub fn wait(&mut self) {
        self.since = Some(std::time::Instant::now());
    }

    /// 几行、多大
    pub fn count(&self) -> usize {
        self.lines.len()
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    fn take(&mut self, got: Result<Vec<u8>, String>, size: u64) {
        let bytes = match got {
            Ok(bytes) => bytes,
            Err(why) => {
                // 正看着的没了：留着看过的那份不对
                (self.note, self.lines, self.raw) = (why, Vec::new(), Vec::new());
                return;
            }
        };
        self.size = size.max(bytes.len() as u64);
        if !self.raw.is_empty() && self.raw == bytes {
            return;
        }
        (self.lines, self.found, self.sel, self.laid) = (Vec::new(), Vec::new(), None, (if self.lines.is_empty() { 0.0 } else { -1.0 }, Vec::new()));
        if let Some(what) = opener::kind(&self.path) {
            (self.note, self.opens) = (format!("{what} · {}", crate::files::bytes(size)), true);
            return;
        }
        if bytes.iter().take(8000).any(|b| *b == 0) {
            self.note = "不是文字文件，这里看不了".into();
            return;
        }
        let name = leaf(&self.path);
        let mut hl = Hl::new(name.rsplit('.').next().unwrap_or(name));
        self.raw = bytes;
        self.lines = String::from_utf8_lossy(&self.raw)
            .lines()
            .map(|line| {
                let line = line.replace('\t', "    ");
                let colors = code::line(&line, &mut hl);
                (line, colors)
            })
            .collect();
        self.note = if self.lines.is_empty() { "空的".into() } else { String::new() };
    }

    /// 按这个宽度折好；要滚到别处的话滚到哪：打开时跳到要看的那行，宽窄变了留在原来看着的那行
    fn lay(&mut self, width: f32, tall: f32, scroll: f32) -> Option<f32> {
        if self.laid.0 == width {
            return None;
        }
        let top = self.laid.1.get((scroll / LINE_H) as usize).filter(|_| scroll >= LINE_H).map(|l| (l.line, l.from));
        let columns = columns(width);
        let mut out = Vec::with_capacity(self.lines.len());
        for (i, (text, colors)) in self.lines.iter().enumerate() {
            fold(i, text, colors, columns, &mut out);
        }
        let first = self.laid.0 == 0.0 && !out.is_empty();
        self.wide = if width.is_finite() { 0.0 } else { out.iter().map(|l| breadth(&l.text)).fold(0.0, f32::max) };
        self.laid = (width, out);
        let asked = self.laid.1.iter().position(|l| l.line + 1 == self.line).filter(|_| first && self.line > 0);
        asked.map(|at| at as f32 * LINE_H - tall / 3.0).or_else(|| Some(self.row_of(top?) as f32 * LINE_H + scroll % LINE_H))
    }

    /// 选着的从前到后
    fn range(&self) -> Option<(Spot, Spot)> {
        self.sel.map(|(a, b)| (a.min(b), a.max(b))).filter(|(a, b)| a != b)
    }

    pub fn selected(&self) -> Option<String> {
        let (a, b) = self.range()?;
        let mut out = String::new();
        for i in a.0..=b.0 {
            let text = &self.lines[i].0;
            out += &text[if i == a.0 { a.1 } else { 0 }..if i == b.0 { b.1 } else { text.len() }];
            out += if i < b.0 { "\n" } else { "" };
        }
        Some(out)
    }

    /// 在折好的第几行
    fn row_of(&self, at: Spot) -> usize {
        self.laid.1.partition_point(|l| (l.line, l.from) <= at).saturating_sub(1)
    }

    fn find(&mut self, what: &str) {
        let lines = self.lines.iter().enumerate();
        self.found = lines.flat_map(|(i, l)| crate::find::places(&l.0, what).into_iter().map(move |(a, b)| (i, a, b))).collect();
        // 从看着的地方往下的第一处
        let top = self.laid.1.get(((self.rect[1] - self.origin.1) / LINE_H).max(0.0) as usize).map_or(0, |l| l.line);
        self.here = self.found.iter().position(|f| f.0 >= top).unwrap_or(0);
    }
}

impl State {
    /// 看文件；写着第几行就跳过去。图照旧放大看。设置里点的在设置里看，别的在右边的卡片里看
    pub fn view_file(&mut self, target: &str) {
        let (path, line) = file_ref(target).unwrap_or((target, 0));
        if brain::is_image(path) {
            self.viewing = Some(path.to_string());
            return;
        }
        if !self.in_sheet() {
            self.open_file(path, line, false);
            return self.show_card(Card::Files);
        }
        self.close_find();
        self.brain.sought = None;
        self.brain.read_file(path);
        let mut v = Viewer::new(path, line);
        v.from = self.page.take().map(Box::new);
        self.page = Some(Page::new(Kind::File(Box::new(v))));
    }

    /// 键盘说的是哪个文件：设置里看着的，或者点过卡片里的那个
    pub fn viewing_file(&self) -> Option<&Viewer> {
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::File(v)) => Some(v),
            _ if self.on_file() => self.files.file.as_deref(),
            _ => None,
        }
    }

    /// 露着的那个（设置盖在上面的时候是设置里的）
    pub fn viewer(&mut self) -> Option<&mut Viewer> {
        match self.page.as_mut().map(|p| &mut p.kind) {
            Some(Kind::File(v)) => Some(v),
            _ => self.files.file.as_deref_mut(),
        }
    }

    /// 它滚到哪了
    fn viewer_scroll(&mut self) -> &mut f32 {
        match self.page.as_mut() {
            Some(p) if matches!(p.kind, Kind::File(_)) => &mut p.scroll,
            _ => &mut self.files.file.as_mut().unwrap().scroll,
        }
    }

    /// 屏上的一点是文件里哪一处（上下出了界的算边上那行）
    fn spot(&mut self, x: f32, y: f32) -> Option<Spot> {
        let v = &*self.viewer()?;
        let row = ((y - v.origin.1) / LINE_H).max(0.0) as usize;
        let l = v.laid.1.get(row.min(v.laid.1.len().checked_sub(1)?))?;
        let (line, from, text, colors, x) = (l.line, l.from, l.text.clone(), l.colors.clone(), x - v.origin.0);
        let (k, ..) = self.text.code(&text, SIZE, &colors);
        Some((line, from + self.text.index_at(k, x).min(text.len())))
    }

    /// 在字上按下：拖着选，双击选词，三击选一行，按住 Shift 接着选
    pub fn press_code(&mut self, x: f32, y: f32) {
        self.give_keys(!self.in_sheet());
        let n = self.clicked(x, y);
        let shift = self.mods.shift_key();
        let Some(at) = self.spot(x, y) else { return };
        let v = self.viewer().unwrap();
        v.sel = Some(match n {
            1 => (v.sel.filter(|_| shift).map_or(at, |s| s.0), at),
            2 => {
                let r = crate::chat::word_at(&v.lines[at.0].0, at.1);
                ((at.0, r.start), (at.0, r.end))
            }
            _ => ((at.0, 0), if at.0 + 1 < v.lines.len() { (at.0 + 1, 0) } else { (at.0, v.lines[at.0].0.len()) }),
        });
        self.hold = if n == 1 { Hold::Code } else { Hold::None };
    }

    pub fn drag_code(&mut self, x: f32, y: f32) {
        if let Some(at) = self.spot(x, y)
            && let Some(sel) = self.viewer().and_then(|v| v.sel.as_mut())
        {
            sel.1 = at;
        }
    }

    /// 拖出了上下边：接着滚
    pub fn drag_code_scroll(&mut self) {
        let (x, y) = self.mouse;
        if self.hold != Hold::Code {
            return;
        }
        let Some(r) = self.viewer().map(|v| v.rect) else { return };
        let past = |at: f32, from: f32, to: f32| ((at - from).min(0.0) + (at - to).max(0.0)) * 0.35;
        let over = past(y, r[1], r[1] + r[3]).clamp(-40.0, 40.0);
        // 不自动换行的左右也接着滚
        let aside = if self.unwrapped() { past(x, r[0] + NUMBER_W, r[0] + r[2]).clamp(-40.0, 40.0) } else { 0.0 };
        if over != 0.0 || aside != 0.0 {
            *self.viewer_scroll() += over;
            self.viewer().unwrap().across += aside;
            self.drag_code(x.clamp(r[0] + 1.0, r[0] + r[2] - 1.0), y.clamp(r[1] + 1.0, r[1] + r[3] - 1.0));
        }
    }

    pub fn select_code(&mut self) {
        if let Some(v) = self.viewer().filter(|v| !v.lines.is_empty()) {
            let last = v.lines.len() - 1;
            v.sel = Some(((0, 0), (last, v.lines[last].0.len())));
        }
    }

    /// 放大看着图时的方向键、翻页：滚长截图
    pub fn picture_key(&mut self, key: NamedKey) -> bool {
        let page = self.logical().1 - 120.0;
        let by = match key {
            _ if self.viewing.is_none() => return false,
            NamedKey::ArrowUp => -60.0,
            NamedKey::ArrowDown => 60.0,
            NamedKey::PageUp => -page,
            NamedKey::PageDown | NamedKey::Space => page,
            NamedKey::Home => f32::MIN,
            NamedKey::End => f32::MAX,
            _ => return false,
        };
        self.viewed.1 = (self.viewed.1 + by).max(0.0);
        true
    }

    /// 卡片里看着的没自动换行（设置里的那页总是折）
    pub fn unwrapped(&self) -> bool {
        !self.in_sheet() && !self.kept.borrow().wraps()
    }

    /// 没在打字时的方向键、翻页；归它管的回 true
    pub fn viewer_key(&mut self, key: NamedKey) -> bool {
        let Some(tall) = self.viewing_file().map(|v| v.rect[3]) else { return false };
        if self.focus_id() == Some(crate::find::FIND) {
            return false;
        }
        if let (NamedKey::ArrowLeft | NamedKey::ArrowRight, true) = (key, self.unwrapped()) {
            self.viewer().unwrap().across += if key == NamedKey::ArrowLeft { -COLUMN * 8.0 } else { COLUMN * 8.0 };
            return true;
        }
        *self.viewer_scroll() += match key {
            NamedKey::ArrowUp => -LINE_H * 3.0,
            NamedKey::ArrowDown => LINE_H * 3.0,
            NamedKey::PageUp => -(tall - LINE_H * 2.0),
            NamedKey::PageDown | NamedKey::Space => tall - LINE_H * 2.0,
            NamedKey::Home => f32::MIN,
            NamedKey::End => f32::MAX,
            _ => return false,
        };
        true
    }

    /// 在文件里找；上 / 下一处
    pub fn find_code(&mut self, what: &str) {
        if let Some(v) = self.viewer() {
            v.find(what);
            self.show_found();
        }
    }

    pub fn seek_code(&mut self, step: isize) {
        if let Some(v) = self.viewer().filter(|v| !v.found.is_empty()) {
            v.here = (v.here as isize + step).rem_euclid(v.found.len() as isize) as usize;
            self.show_found();
        }
    }

    /// 找到的那处不在眼前就滚过去
    fn show_found(&mut self) {
        let Some(v) = self.viewer() else { return };
        let Some(&(line, from, to)) = v.found.get(v.here) else { return };
        let row = v.row_of((line, from));
        let (y, tall) = (row as f32 * LINE_H, v.rect[3]);
        // 左右也滚到看得见
        if let Some(l) = v.laid.1.get(row).filter(|_| v.wide > 0.0) {
            let (x, room) = (breadth(&l.text[..from.saturating_sub(l.from).min(l.text.len())]), v.rect[2] - NUMBER_W);
            let long = breadth(&v.lines[line].0[from..to]).min(room * 0.6);
            if x < v.across || x + long > v.across + room - 24.0 {
                v.across = (x - room / 3.0).max(0.0);
            }
        }
        let at = self.viewer_scroll();
        // 查找那条盖着最上面两行
        if y < *at + LINE_H * 3.0 || y > *at + tall - LINE_H * 3.0 {
            *at = y - tall / 3.0;
        }
    }

    pub fn code_found(&self) -> Option<(usize, usize)> {
        self.viewing_file().map(|v| (v.here, v.found.len()))
    }

    /// 等着看这个的（设置里的、卡片里的）
    fn waiting_for(&mut self, path: &str) -> Vec<&mut Viewer> {
        let sheet = match self.page.as_mut().map(|p| &mut p.kind) {
            Some(Kind::File(v)) => Some(&mut **v),
            _ => None,
        };
        let card = self.files.file.as_deref_mut().filter(|v| v.diff.is_none() && !brain::is_image(&v.path));
        sheet.into_iter().chain(card).filter(|v| v.path == path).collect()
    }

    /// 读回来的是不是在等着看的那个；归它的回 None
    pub fn viewer_takes(&mut self, path: &str, got: Result<Vec<u8>, String>) -> Option<Result<Vec<u8>, String>> {
        let size = self.brain.sized;
        let mut all = self.waiting_for(path);
        let Some(v) = all.pop() else { return Some(got) };
        for v in all {
            v.take(got.clone(), size);
        }
        // 那里没有：多半只写了名字、少写了前面的目录，照名字找找
        if got.as_ref().is_err_and(|e| e != brain::TOO_BIG) && !std::mem::replace(&mut v.sought, true) && !path.starts_with('/') {
            v.note = "正在找…".into();
            let path = path.to_string();
            self.brain.seek_file(&path);
        } else {
            v.take(got, size);
        }
        None
    }

    /// 找到了在哪：读它
    pub fn follow_viewer(&mut self) {
        let Some((asked, found)) = self.brain.sought.take() else { return };
        let Some(v) = self.waiting_for(&asked).pop() else { return };
        match found {
            Some(path) => {
                v.path = path.clone();
                self.brain.read_file(&path);
            }
            None => (v.note, v.missing) = (format!("没找到 {asked}"), true),
        }
    }

    pub fn press_viewer(&mut self, hit: Hit) -> bool {
        let Some(v) = self.viewer() else { return false };
        match hit {
            Hit::Code => {
                let (x, y) = self.mouse;
                self.press_code(x, y);
            }
            Hit::CopyFile => {
                let all = v.lines.iter().map(|l| l.0.as_str()).collect::<Vec<_>>().join("\n");
                self.copy(all);
            }
            Hit::RevealFile => {
                let path = v.path.clone();
                let path = self.brain.full(&path);
                self.show_file(path);
            }
            _ => return false,
        }
        true
    }

    /// 设置里的那页：从智能体、插件那几处点的「看文件」
    pub fn draw_viewer(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let here = self.place.as_ref().is_some_and(|p| p.host.is_none());
        let Some(v) = self.viewer() else { return };
        let (path, n, note) = (v.path.clone(), v.lines.len(), v.note.clone());
        let (missing, opens) = (v.missing, v.opens);
        let name = leaf(&path).to_string();
        let about = if n > 0 { format!("{path} · {n} 行") } else { path.clone() };
        let (x, w, top) = self.draw_head(area, 1100.0, &name, &about, quads);
        let open = if opens { self.open_label(&path) } else { None };
        let mut all = Vec::new();
        if let Some(label) = &open {
            all.push((label.as_str(), look::TINT, Hit::OpenFile));
        }
        if n > 0 {
            all.push(("复制全文", look::FILL2, Hit::CopyFile));
        }
        // 没找到的没处可看
        if !missing {
            all.push((if !here { "复制路径" } else if cfg!(target_os = "macos") { "在访达里看" } else { "看它在哪" }, look::FILL2, Hit::RevealFile));
        }
        all.push(("返回", look::FILL2, Hit::ClosePicker));
        self.buttons(x + w, area[1] + 12.0, &all, NO_CLIP, quads);
        if !note.is_empty() {
            self.words(&note, 13.0, false, x, top + 6.0, w, NO_CLIP, look::DIM);
            return;
        }
        let r = [x, top, w, area[1] + area[3] - 16.0 - top];
        quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL1, 1.0), 10.0, NO_CLIP));
        self.draw_code(r, quads);
    }

    /// 正文，画在 r 里：行号、颜色，选着的、找到的底下铺颜色
    pub fn draw_code(&mut self, r: [f32; 4], quads: &mut Vec<Quad>) {
        let [x, top, w, h] = r;
        let bottom = top + h;
        let (sheet, free) = (self.in_sheet(), self.unwrapped());
        let had = *self.viewer_scroll();
        let v = self.viewer().unwrap();
        let line = v.line;
        let jump = v.lay(if free { f32::INFINITY } else { w - NUMBER_W - 22.0 }, h, had);
        let lines = std::mem::take(&mut v.laid.1);
        if let Some(at) = jump {
            *self.viewer_scroll() = at;
        }
        let total = lines.len() as f32 * LINE_H;
        let scroll = if sheet {
            self.scrolled(top + 8.0, bottom - 8.0, total)
        } else {
            let had = *self.viewer_scroll();
            let at = self.scrolled_in(Place::File, r, total + 16.0, had);
            *self.viewer_scroll() = at;
            at
        };
        let clip = [x, top + 4.0, x + w, bottom - 4.0];
        // 往右滚过去的字不盖着行号
        let inner = [x + NUMBER_W - 4.0, clip[1], clip[2], clip[3]];
        self.hits.push((r, Hit::Code));
        let first = (scroll / LINE_H).floor() as usize;
        let left = x + NUMBER_W - self.scrolled_across(r, NUMBER_W);
        let v = self.viewer().unwrap();
        (v.rect, v.origin) = (r, (left, top + 8.0 - scroll));
        let (range, found, here, mut wide) = (v.range(), std::mem::take(&mut v.found), v.here, v.wide);
        for (i, l) in lines.iter().enumerate().skip(first).take((h / LINE_H).ceil() as usize + 1) {
            let ly = top + 8.0 + i as f32 * LINE_H - scroll;
            // 折下来的也算那一行
            if l.line + 1 == line {
                quads.push(Quad::new(x, ly, w, LINE_H, rgba(look::TINT2, 1.0), 0.0, clip));
            }
            if l.from == 0 {
                let (k, lw, lh) = self.text.mono(&(l.line + 1).to_string(), 11.0);
                self.text.push(Src::Label(k), x + NUMBER_W - 16.0 - lw, ly + (LINE_H - lh) / 2.0, clip, look::FAINT);
            }
            let (k, lw, lh) = self.text.code(&l.text, SIZE, &l.colors);
            let end = l.from + l.text.len();
            // 这一段底下铺颜色：选着的、找到的
            let mut paint = |st: &mut State, a: usize, b: usize, color: u32, to_edge: bool| {
                let (a, b) = (st.text.x_at(k, a.max(l.from) - l.from), if b > end { lw } else { st.text.x_at(k, b - l.from) });
                quads.push(Quad::new(left + a, ly, (b - a).max(0.0) + if to_edge { 6.0 } else { 0.0 }, LINE_H, rgba(color, 1.0), 0.0, inner));
            };
            let at = found.partition_point(|f| (f.0, f.2) <= (l.line, l.from));
            for (n, f) in found.iter().enumerate().skip(at).take_while(|(_, f)| (f.0, f.1) < (l.line, end)) {
                paint(self, f.1, f.2, if n == here { look::SELECT } else { look::AMBER_BG }, false);
            }
            if let Some((a, b)) = range.filter(|(a, b)| *a <= (l.line, end) && *b > (l.line, l.from)) {
                let (from, to) = (if a.0 == l.line { a.1 } else { 0 }, if b.0 == l.line { b.1 } else { usize::MAX });
                paint(self, from, to, look::SELECT, to == usize::MAX);
            }
            self.text.push(Src::Label(k), left, ly + (LINE_H - lh) / 2.0, inner, look::INK);
            wide = wide.max(lw);
        }
        let v = self.viewer().unwrap();
        (v.laid.1, v.found) = (lines, found);
        // 估得窄了的照真画出来的
        v.wide = if free { wide } else { 0.0 };
    }

    /// 不自动换行时左右滚了多少，底下放一根横的滚动条；gutter 是左边行号占的
    pub fn scrolled_across(&mut self, r: [f32; 4], gutter: f32) -> f32 {
        if !self.unwrapped() {
            return 0.0;
        }
        let (from, to) = (r[0] + gutter, r[0] + r[2]);
        let Some(v) = self.files.file.as_mut() else { return 0.0 };
        let (view, total) = (to - from, v.wide + 24.0);
        v.across = v.across.clamp(0.0, (total - view).max(0.0));
        let at = v.across;
        self.rail(Of::Across, [from, to - 12.0, r[1] + r[3]], view, total, at);
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_files_from_other_code() {
        for (text, want) in [
            ("src/main.rs", ("src/main.rs", 0)),
            ("src/main.rs:120", ("src/main.rs", 120)),
            ("src/main.rs:120:8", ("src/main.rs", 120)),
            ("a/b.tsx:10-30", ("a/b.tsx", 10)),
            ("a/b.tsx#L10-L30", ("a/b.tsx", 10)),
            ("main.rs", ("main.rs", 0)),
            ("Makefile", ("Makefile", 0)),
            ("/Volumes/My Disk/x/说明.md", ("/Volumes/My Disk/x/说明.md", 0)),
            (r"C:\work\a.cs:7", (r"C:\work\a.cs", 7)),
            ("file:///tmp/a.log", ("/tmp/a.log", 0)),
        ] {
            assert_eq!(file_ref(text), Some(want), "{text}");
        }
        for text in ["self.width", "v1.2", "1.2/3.4", "cargo test", "and/or", "src/*.rs", "https://a.com/b.html", "foo()", "a.b.q", "~/x.rs", "std::fs", "x: 1", "", "main.rs:abc", "."] {
            assert_eq!(file_ref(text), None, "{text}");
        }
    }

    #[test]
    fn folds_with_its_colors() {
        let mut out = Vec::new();
        fold(3, "let 汉字 = 1;", &vec![(0..3, Tok::Keyword), (4..10, Tok::Name)], 6, &mut out);
        let shown: Vec<_> = out.iter().map(|l| (l.line, l.from, l.text.as_str(), l.colors.clone())).collect();
        assert_eq!(shown, [(3, 0, "let 汉", vec![(0..3, Tok::Keyword), (4..7, Tok::Name)]), (3, 7, "字 = 1", vec![(0..3, Tok::Name)]), (3, 14, ";", vec![])]);
        out.clear();
        fold(1, "", &Vec::new(), 6, &mut out);
        assert_eq!(out.len(), 1, "空行也占一行");
    }

    #[test]
    fn a_huge_single_line_is_quick() {
        let one = r#"{"id":1,"name":"项目","ok":true,"tags":["a","b"]},"#;
        let mut v = Viewer { path: "a.json".into(), ..Default::default() };
        let t = std::time::Instant::now();
        v.take(Ok(one.repeat(40_000).into()), 0);
        let read = t.elapsed();
        v.lay(900.0, 0.0, 0.0);
        eprintln!("读 {read:?} 折 {:?}", t.elapsed() - read);
        assert!((t.elapsed() - read).as_millis() < 500);
        assert_eq!(v.laid.1.iter().map(|l| l.text.len()).sum::<usize>(), one.len() * 40_000);
    }

    #[test]
    fn unwrapped_keeps_a_line_whole() {
        let mut v = Viewer { path: "a.rs".into(), ..Default::default() };
        let long = "汉字ab ".repeat(40);
        v.take(Ok(format!("短\n{long}\n{}", "x".repeat(LONGEST * 2 + 5)).into()), 0);
        v.lay(200.0, 0.0, 0.0);
        assert!(v.laid.1.len() > 10 && v.wide == 0.0);
        v.lay(f32::INFINITY, 0.0, 0.0);
        // 压成一行的照样折开，不然排一遍要很久
        assert_eq!(v.laid.1.iter().map(|l| (l.line, l.from)).collect::<Vec<_>>(), [(0, 0), (1, 0), (2, 0), (2, LONGEST), (2, LONGEST * 2)]);
        assert_eq!(v.wide, breadth(&"x".repeat(LONGEST)));
        assert_eq!((breadth("ab"), breadth("汉")), (COLUMN * 2.0, SIZE));
        assert_eq!((columns(200.0), columns(1.0), columns(f32::INFINITY)), (26, 10, LONGEST));
    }

    #[test]
    fn jumps_to_the_line_once() {
        let mut v = Viewer { path: "a.rs".into(), line: 3, ..Default::default() };
        assert_eq!(v.lay(500.0, 0.0, 0.0), None, "还没读到");
        v.take(Ok("fn a() {\r\n\tlet x = 1;\n}\n".into()), 0);
        assert_eq!((v.lines.len(), v.lines[1].0.as_str()), (3, "    let x = 1;"));
        assert_eq!((v.lay(500.0, 0.0, 0.0), v.lay(500.0, 0.0, 0.0), v.lay(400.0, 0.0, 0.0)), (Some(LINE_H * 2.0), None, None));
        // 看着第 3 行，窄了还是第 3 行
        let at = v.lay(60.0, 0.0, LINE_H * 2.0 + 5.0).unwrap();
        assert_eq!((v.laid.1[(at / LINE_H) as usize].line, at % LINE_H), (2, 5.0));
        // 倒着拖也是从前到后；找到的每一处
        v.sel = Some(((2, 1), (0, 3)));
        assert_eq!(v.selected().as_deref(), Some("a() {\n    let x = 1;\n}"));
        v.sel = Some(((1, 2), (1, 2)));
        assert_eq!(v.selected(), None);
        v.find("X");
        assert_eq!((v.found.clone(), v.row_of((1, 8))), (vec![(1, 8, 9)], 1));
        v.take(Ok(vec![0, 1, 2]), 0);
        assert!(v.note.contains("不是文字"));
    }
}
