//! 看一个文件：点回答里写的文件名、附件、改动列表里的「看全文」、设置里的「看文件」都到这里。
//! 从大脑那台上读（远程的也一样），上色、带行号，写了第几行就跳过去。只看，不改。

use std::ops::Range;

use crate::code::{self, Hl, Tok};
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::text::Src;
use crate::{Hit, State, brain, look};

const LINE_H: f32 = 19.0;
const SIZE: f32 = 12.5;
const NUMBER_W: f32 = 60.0;
/// 文字文件最多看多大
pub const MOST: usize = 4 << 20;

type Colors = Vec<(Range<usize>, Tok)>;
/// 折好的一行：第几行（折下来的是 0）、字、上色
type Laid = (usize, String, Colors);

pub struct Viewer {
    /// 要的那个（可能是相对路径）、跳到第几行
    path: String,
    line: usize,
    lines: Vec<(String, Colors)>,
    /// 还没读到、看不成的时候说什么
    note: String,
    laid: (f32, Vec<Laid>),
    /// 照名字找过了、没有这个文件
    sought: bool,
    missing: bool,
    /// 从哪页来的，关掉就回去
    pub from: Option<Box<Page>>,
}

/// 没有目录的名字：结尾是这些才当文件（不然 self.x、v1.a 也成了文件）
const KNOWN: &str = " rs toml lock md txt json jsonl yaml yml py js jsx ts tsx mjs vue svelte html css scss swift m mm h c cc cpp hpp cs java kt gradle go rb php lua sh zsh bash ps1 bat sql qml cmake xml plist svg csv log ini conf env proto dart zig pdf png jpg jpeg gif webp ";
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
    let name = path.rsplit(['/', '\\']).next()?;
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
    let mut cut = |from: usize, to: usize| {
        let part = colors.iter().filter(|(r, _)| r.start < to && r.end > from).map(|(r, tok)| (r.start.max(from) - from..r.end.min(to) - from, *tok)).collect();
        out.push((if from == 0 { at } else { 0 }, text[from..to].to_string(), part));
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

impl Viewer {
    fn take(&mut self, got: Result<Vec<u8>, String>) {
        let bytes = match got {
            Ok(bytes) => bytes,
            Err(why) => {
                self.note = why;
                return;
            }
        };
        if bytes.iter().take(8000).any(|b| *b == 0) {
            self.note = "不是文字文件，这里看不了".into();
            return;
        }
        let name = self.path.rsplit(['/', '\\']).next().unwrap_or("");
        let mut hl = Hl::new(name.rsplit('.').next().unwrap_or(name));
        self.lines = String::from_utf8_lossy(&bytes)
            .lines()
            .map(|line| {
                let line = line.replace('\t', "    ");
                let colors = code::line(&line, &mut hl);
                (line, colors)
            })
            .collect();
        self.note = if self.lines.is_empty() { "空的".into() } else { String::new() };
        self.laid.0 = 0.0;
    }

    /// 按这个宽度折好；要跳的那行在折好的第几行（只跳一次）
    fn lay(&mut self, width: f32) -> Option<usize> {
        if self.laid.0 == width {
            return None;
        }
        let columns = (width / (SIZE * 0.602)).floor().max(10.0) as usize;
        let mut out = Vec::with_capacity(self.lines.len());
        for (i, (text, colors)) in self.lines.iter().enumerate() {
            fold(i + 1, text, colors, columns, &mut out);
        }
        let first = self.laid.0 == 0.0 && !out.is_empty();
        self.laid = (width, out);
        self.laid.1.iter().position(|l| l.0 == self.line).filter(|_| first && self.line > 0)
    }
}

impl State {
    /// 看文件；写着第几行就跳过去。图照旧放大看
    pub fn view_file(&mut self, target: &str) {
        let (path, line) = file_ref(target).unwrap_or((target, 0));
        if brain::is_image(path) {
            self.viewing = Some(path.to_string());
            return;
        }
        // 看着一个又点了一个：回去还是最早那页
        let from = match self.page.take() {
            Some(Page { kind: Kind::File(v), .. }) => v.from,
            page => page.map(Box::new),
        };
        self.brain.sought = None;
        self.brain.read_file(path);
        self.page = Some(Page::new(Kind::File(Box::new(Viewer { path: path.into(), line, lines: Vec::new(), note: "正在读…".into(), laid: (0.0, Vec::new()), sought: false, missing: false, from }))));
    }

    fn viewer(&mut self) -> Option<&mut Viewer> {
        match self.page.as_mut().map(|p| &mut p.kind) {
            Some(Kind::File(v)) => Some(v),
            _ => None,
        }
    }

    /// 读回来的是不是在等着看的那个；归它的回 None
    pub fn viewer_takes(&mut self, path: &str, got: Result<Vec<u8>, String>) -> Option<Result<Vec<u8>, String>> {
        let Some(v) = self.viewer().filter(|v| v.path == path) else { return Some(got) };
        // 那里没有：多半只写了名字、少写了前面的目录，照名字找找
        if got.is_err() && !std::mem::replace(&mut v.sought, true) && !path.starts_with('/') {
            v.note = "正在找…".into();
            let path = path.to_string();
            self.brain.seek_file(&path);
        } else {
            v.take(got);
        }
        None
    }

    /// 找到了在哪：读它
    pub fn follow_viewer(&mut self) {
        let Some((asked, found)) = self.brain.sought.take() else { return };
        let Some(v) = self.viewer().filter(|v| v.path == asked) else { return };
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

    pub fn draw_viewer(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let sheet = self.in_sheet();
        let here = self.place.as_ref().is_some_and(|p| p.host.is_none());
        let Some(v) = self.viewer() else { return };
        let path = v.path.clone();
        let (n, note, line) = (v.lines.len(), v.note.clone(), v.line);
        let missing = v.missing;
        let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_string();
        let about = if n > 0 { format!("{path} · {n} 行") } else { path.clone() };
        let (x, w, top) = self.draw_head(area, 1100.0, &name, &about, quads);
        let mut all = Vec::new();
        if n > 0 {
            all.push(("复制全文", look::FILL2, Hit::CopyFile));
        }
        // 没找到的没处可看
        if !missing {
            all.push((if !here { "复制路径" } else if cfg!(target_os = "macos") { "在访达里看" } else { "看它在哪" }, look::FILL2, Hit::RevealFile));
        }
        let (right, by) = if sheet { (x + w, area[1] + 12.0) } else { (x + w - 54.0, top - 72.0) };
        if sheet {
            all.push(("返回", look::FILL2, Hit::ClosePicker));
        }
        self.buttons(right, by, &all, NO_CLIP, quads);
        if !note.is_empty() {
            self.words(&note, 13.0, false, x, top + 6.0, w, NO_CLIP, look::DIM);
            return;
        }
        let bottom = area[1] + area[3] - 16.0;
        let v = self.viewer().unwrap();
        let jump = v.lay(w - NUMBER_W - 22.0);
        let lines = std::mem::take(&mut v.laid.1);
        if let (Some(at), Some(p)) = (jump, self.page.as_mut()) {
            p.scroll = at as f32 * LINE_H - (bottom - top) / 3.0;
        }
        let scroll = self.scrolled(top + 8.0, bottom - 8.0, lines.len() as f32 * LINE_H);
        quads.push(Quad::new(x, top, w, bottom - top, rgba(look::FILL1, 1.0), 10.0, NO_CLIP));
        let clip = [x, top + 4.0, x + w, bottom - 4.0];
        let first = (scroll / LINE_H).floor() as usize;
        let mut marked = false;
        for (i, (at, text, colors)) in lines.iter().enumerate().skip(first).take(((bottom - top) / LINE_H).ceil() as usize + 1) {
            let ly = top + 8.0 + i as f32 * LINE_H - scroll;
            // 折下来的也算那一行
            marked = if *at > 0 { *at == line } else { marked || lines[..i].iter().rev().find(|l| l.0 > 0).is_some_and(|l| l.0 == line) };
            if marked && line > 0 {
                quads.push(Quad::new(x, ly, w, LINE_H, rgba(look::TINT2, 1.0), 0.0, clip));
            }
            if *at > 0 {
                let (k, lw, lh) = self.text.mono(&at.to_string(), 11.0);
                self.text.push(Src::Label(k), x + NUMBER_W - 16.0 - lw, ly + (LINE_H - lh) / 2.0, clip, look::FAINT);
            }
            let (k, _, lh) = self.text.code(text, SIZE, colors);
            self.text.push(Src::Label(k), x + NUMBER_W, ly + (LINE_H - lh) / 2.0, clip, look::INK);
        }
        self.viewer().unwrap().laid.1 = lines;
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
        let shown: Vec<_> = out.iter().map(|(at, t, c)| (*at, t.as_str(), c.clone())).collect();
        assert_eq!(shown, [(3, "let 汉", vec![(0..3, Tok::Keyword), (4..7, Tok::Name)]), (0, "字 = 1", vec![(0..3, Tok::Name)]), (0, ";", vec![])]);
        out.clear();
        fold(1, "", &Vec::new(), 6, &mut out);
        assert_eq!(out.len(), 1, "空行也占一行");
    }

    #[test]
    fn jumps_to_the_line_once() {
        let mut v = Viewer { path: "a.rs".into(), line: 3, lines: Vec::new(), note: String::new(), laid: (0.0, Vec::new()), sought: false, missing: false, from: None };
        assert_eq!(v.lay(500.0), None, "还没读到");
        v.take(Ok("fn a() {\r\n\tlet x = 1;\n}\n".into()));
        assert_eq!((v.lines.len(), v.lines[1].0.as_str()), (3, "    let x = 1;"));
        assert_eq!((v.lay(500.0), v.lay(500.0), v.lay(400.0)), (Some(2), None, None));
        v.take(Ok(vec![0, 1, 2]));
        assert!(v.note.contains("不是文字"));
    }
}
