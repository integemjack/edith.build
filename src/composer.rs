//! 输入框：自己管文字和光标；输入法的组字（preedit）插在光标处显示、画下划线，
//! 每次光标挪动都把位置报给输入法（候选窗跟着光标）。选中、撤销、点到哪光标到哪也在这里。

use cosmic_text::{Attrs, AttrsList, Buffer, BufferLine, Cursor, Family, FontSystem, LineEnding, Metrics, Shaping};

use crate::look;
use crate::chat::LINE;
use crate::gfx::{rgba, Quad};
use crate::text::{Src, TextSys};

pub struct Composer {
    pub text: String,
    pub cursor: usize,
    pub preedit: Option<(String, Option<(usize, usize)>)>,
    pub buffer: Buffer,
    dirty: bool,
    laid_w: f32,
    /// 光标在输入框文字区里的位置（逻辑像素）：x, 行顶
    pub caret: (f32, f32),
    pub lines_h: f32,
    pre_range: Option<(usize, usize)>,
    /// 选中的另一头（和光标之间是选中的）
    anchor: Option<usize>,
    /// 撤销：改之前的（文字、光标）；连着打字算一次
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    typing: bool,
    /// 比框高时往上滚了多少
    pub scroll: f32,
    free: bool,
    size: f32,
    /// 小输入框里能写好几行的：多宽折一行（平时一行不折）
    pub wide: Option<f32>,
    /// 密钥：画成星号、不让复制，只收看得见的 ASCII 字
    pub secret: bool,
    /// 空着时写的那句：有字了读屏软件还拿它当名字
    pub hint: String,
}

/// 光标怎么动
#[derive(Clone, Copy, PartialEq)]
pub enum Go {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    LineStart,
    LineEnd,
    Start,
    End,
}

impl Composer {
    pub fn new(fs: &mut FontSystem, size: f32) -> Composer {
        Composer {
            text: String::new(),
            cursor: 0,
            preedit: None,
            buffer: Buffer::new(fs, Metrics::new(size, LINE)),
            dirty: true,
            laid_w: 0.0,
            caret: (0.0, 0.0),
            lines_h: LINE,
            pre_range: None,
            anchor: None,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            scroll: 0.0,
            free: false,
            size,
            wide: None,
            secret: false,
            hint: String::new(),
        }
    }

    pub fn selection(&self) -> Option<std::ops::Range<usize>> {
        let a = self.anchor?;
        (a != self.cursor).then(|| a.min(self.cursor)..a.max(self.cursor))
    }

    /// 选中的另一头、光标（没选中就是同一处）
    pub fn ends(&self) -> [usize; 2] {
        [self.anchor.unwrap_or(self.cursor), self.cursor]
    }

    pub fn selected(&self) -> Option<&str> {
        self.selection().filter(|_| !self.secret).map(|r| &self.text[r])
    }

    pub fn select(&mut self, from: usize, to: usize) {
        self.anchor = Some(from);
        self.cursor = to;
        self.typing = false;
        self.dirty = true;
    }

    /// 要改了：记下现在的样子；typing 是接着打字，不另记
    fn change(&mut self, typing: bool) {
        if !(typing && self.typing) {
            self.undo.push((self.text.clone(), self.cursor));
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.typing = typing;
        self.dirty = true;
    }

    pub fn undo(&mut self) {
        let last = self.undo.pop();
        self.swap(last, true);
    }

    pub fn redo(&mut self) {
        let next = self.redo.pop();
        self.swap(next, false);
    }

    fn swap(&mut self, to: Option<(String, usize)>, undoing: bool) {
        if let Some((text, cursor)) = to {
            let now = (std::mem::replace(&mut self.text, text), std::mem::replace(&mut self.cursor, cursor));
            if undoing { self.redo.push(now) } else { self.undo.push(now) }
            self.anchor = None;
            self.typing = false;
            self.dirty = true;
        }
    }

    pub fn set(&mut self, text: &str) {
        self.change(false);
        self.text = text.to_string();
        self.cursor = self.text.len();
        self.anchor = None;
    }

    /// 去掉选中的；有选中的回 true
    pub fn cut(&mut self) -> bool {
        let Some(r) = self.selection() else { return false };
        self.change(false);
        self.cursor = r.start;
        self.text.replace_range(r, "");
        self.anchor = None;
        true
    }

    pub fn go(&mut self, to: Go, select: bool) {
        let t = &self.text;
        let (before, after) = t.split_at(self.cursor);
        let picked = self.selection();
        let next = match to {
            // 有选中的、没按 Shift：左右只是收起选中
            Go::Left | Go::Right if !select && picked.is_some() => {
                let r = picked.unwrap();
                if to == Go::Left { r.start } else { r.end }
            }
            Go::Left => self.cursor - before.chars().next_back().map_or(0, char::len_utf8),
            Go::Right => self.cursor + after.chars().next().map_or(0, char::len_utf8),
            Go::WordLeft => {
                let end = before.trim_end().len();
                end.checked_sub(1).map_or(0, |_| {
                    let last = before[..end].char_indices().next_back().unwrap().0;
                    crate::chat::word_at(&before[..end], last).start
                })
            }
            Go::WordRight => {
                let start = t.len() - after.trim_start().len();
                if start >= t.len() { t.len() } else { crate::chat::word_at(t, start).end }
            }
            Go::LineStart => before.rfind('\n').map_or(0, |i| i + 1),
            Go::LineEnd => after.find('\n').map_or(t.len(), |i| self.cursor + i),
            Go::Start => 0,
            Go::End => t.len(),
            // 按画出来的行走（自动折的行也算）
            Go::Up if self.caret.1 < 1.0 => 0,
            Go::Down if self.caret.1 + LINE * 1.5 > self.lines_h => t.len(),
            Go::Up => self.index_at(self.caret.0, self.caret.1 - LINE / 2.0),
            Go::Down => self.index_at(self.caret.0, self.caret.1 + LINE * 1.5),
        };
        if select {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = next;
        self.typing = false;
        self.dirty = true;
    }

    /// 每一行从第几个字节开始
    fn starts(&self) -> Vec<usize> {
        self.buffer
            .lines
            .iter()
            .scan(0, |at, l| {
                let start = *at;
                *at += l.text().len() + 1;
                Some(start)
            })
            .collect()
    }

    /// 文字区里的一点是第几个字节
    pub fn index_at(&self, x: f32, y: f32) -> usize {
        let Some(c) = self.buffer.hit(x, y.max(0.0)) else { return self.text.len() };
        let before: usize = self.buffer.lines.iter().take(c.line).map(|l| l.text().len() + 1).sum();
        (before + c.index).min(self.text.len())
    }

    pub fn insert(&mut self, s: &str) {
        let kept: String;
        let s = if self.secret {
            kept = s.chars().filter(char::is_ascii_graphic).collect();
            &kept
        } else {
            s
        };
        if !self.cut() {
            self.change(s.chars().count() < 12 && s != "\n");
        }
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
        self.anchor = None;
    }

    /// 语音输入：换掉这一段。边说边改的算一次，撤销一下就都没了
    pub fn splice(&mut self, range: std::ops::Range<usize>, s: &str) {
        self.change(true);
        self.cursor = range.start + s.len();
        self.text.replace_range(range, s);
        self.anchor = None;
    }

    /// 删到 to 走到的地方；有选中的就删选中的
    pub fn erase(&mut self, to: Go) {
        if self.selection().is_none() {
            self.go(to, true);
        }
        self.cut();
        self.anchor = None;
    }

    pub fn set_preedit(&mut self, s: String, range: Option<(usize, usize)>) {
        self.preedit = if s.is_empty() { None } else { Some((s, range)) };
        self.dirty = true;
    }

    pub fn take(&mut self) -> String {
        self.cursor = 0;
        self.anchor = None;
        self.undo.clear();
        self.redo.clear();
        self.scroll = 0.0;
        self.dirty = true;
        std::mem::take(&mut self.text)
    }

    /// 换上新的字：前后没变的行留着（排好的），只有变了的那几行重排。贴进来几万字以后，每打一个字不用全排一遍
    fn fill(&mut self, display: &str, fs: &mut FontSystem) {
        let attrs = Attrs::new().family(Family::SansSerif);
        // 别的换段符：库按段拆行，这里只认 \n，交给它
        if display.contains(['\r', '\u{85}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{2029}']) {
            return self.buffer.set_text(display, &attrs, Shaping::Advanced, None);
        }
        let new: Vec<&str> = display.split('\n').collect();
        let old = &self.buffer.lines;
        let head = old.iter().zip(&new).take_while(|(old, new)| old.text() == **new).count();
        let most = old.len().min(new.len()) - head;
        let tail = old.iter().rev().zip(new.iter().rev()).take(most).take_while(|(old, new)| old.text() == **new).count();
        let line = |text: &&str| BufferLine::new(*text, LineEnding::Lf, AttrsList::new(&attrs), Shaping::Advanced);
        self.buffer.lines.splice(head..old.len() - tail, new[head..new.len() - tail].iter().map(line));
        // 换上去的行库不知道，自己叫它排（宽度变了的由后面那句全折一遍）
        for i in head..new.len() - tail {
            self.buffer.line_layout(fs, i);
        }
    }

    /// 排版；w = 文字区宽度
    pub fn layout(&mut self, fs: &mut FontSystem, w: f32) {
        if !self.dirty && self.laid_w == w {
            return;
        }
        self.free = false;
        let (pre, pre_cur) = match &self.preedit {
            Some((p, r)) => (p.as_str(), r.map(|r| r.1).unwrap_or(p.len())),
            None => ("", 0),
        };
        let mut display = String::with_capacity(self.text.len() + pre.len());
        display.push_str(&self.text[..self.cursor]);
        display.push_str(pre);
        display.push_str(&self.text[self.cursor..]);
        if self.secret {
            display = "*".repeat(display.len());
        }
        let caret_byte = self.cursor + if pre.is_empty() { 0 } else { pre_cur };
        self.pre_range = if pre.is_empty() { None } else { Some((self.cursor, self.cursor + pre.len())) };
        self.buffer.set_size(Some(w), None);
        self.fill(&display, fs);
        self.buffer.shape_until_scroll(fs, false);
        let line = display[..caret_byte].matches('\n').count();
        let line_start = display[..caret_byte].rfind('\n').map(|i| i + 1).unwrap_or(0);
        self.caret = self.buffer.cursor_position(&Cursor::new(line, caret_byte - line_start)).unwrap_or((0.0, 0.0));
        let mut h: f32 = LINE;
        for r in self.buffer.layout_runs() {
            h = r.line_top + r.line_height;
        }
        self.lines_h = h;
        self.laid_w = w;
        self.dirty = false;
    }

    /// 画在 (x, y) 处（文字区左上角，高 h）；focused 才画光标
    /// 滚轮：先不管光标在哪，接着打字、挪光标时再跟回去
    pub fn wheel(&mut self, dy: f32) {
        self.scroll -= dy;
        self.free = true;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, src: Src, x: f32, y: f32, h: f32, clip: [f32; 4], text: &mut TextSys, quads: &mut Vec<Quad>, placeholder: &str, focused: bool) {
        // 光标总在看得见的地方
        if !self.free {
            self.scroll = self.scroll.clamp((self.caret.1 + LINE - h).max(0.0), self.caret.1.max(0.0));
        }
        self.scroll = self.scroll.clamp(0.0, (self.lines_h - h).max(0.0));
        let y = y - self.scroll;
        if self.text.is_empty() && self.preedit.is_none() {
            let (k, _, _) = text.label(placeholder, self.size, false, Some((clip[2] - x).max(20.0)));
            text.push(Src::Label(k), x, y + (LINE - self.size * 1.35) / 2.0, clip, look::FAINT);
        } else {
            text.push(src, x, y, clip, look::INK);
        }
        if let Some(r) = self.selection().filter(|_| self.preedit.is_none()) {
            let starts = self.starts();
            for run in self.buffer.layout_runs() {
                let at = |i: usize| Cursor::new(run.line_i, i.saturating_sub(starts[run.line_i]));
                if r.end <= starts[run.line_i] || r.start > starts[run.line_i] + run.text.len() {
                    continue;
                }
                for (sx, sw) in run.highlight(at(r.start), at(r.end)) {
                    quads.push(Quad::new(x + sx, y + run.line_top, sw, run.line_height, rgba(look::SELECT, 0.62), 0.0, clip));
                }
            }
        }
        // 组字下划线：按字形范围画
        if let Some((a, b)) = self.pre_range {
            let starts = self.starts();
            for run in self.buffer.layout_runs() {
                let base = starts[run.line_i];
                let mut x0 = f32::MAX;
                let mut x1 = f32::MIN;
                for g in run.glyphs {
                    let (gs, ge) = (base + g.start, base + g.end);
                    if gs >= a && ge <= b {
                        x0 = x0.min(g.x);
                        x1 = x1.max(g.x + g.w);
                    }
                }
                if x1 > x0 {
                    quads.push(Quad::new(x + x0, y + run.line_top + run.line_height - 3.0, x1 - x0, 1.5, rgba(look::ACCENT, 1.0), 0.0, clip));
                }
            }
        }
        if !focused {
            return;
        }
        quads.push(Quad::new(x + self.caret.0, y + self.caret.1 + 3.0, 1.5, LINE - 6.0, rgba(look::ACCENT, 1.0), 0.0, clip));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::FONT;

    #[test]
    fn a_key_is_not_shown_or_copied() {
        let mut fs = FontSystem::new();
        let mut c = Composer::new(&mut fs, FONT);
        c.secret = true;
        c.insert(" sk-1密\n2 ");
        c.layout(&mut fs, 400.0);
        assert_eq!((c.text.as_str(), c.buffer.lines[0].text()), ("sk-12", "*****"));
        c.select(0, 5);
        assert_eq!(c.selected(), None);
        c.insert("x");
        assert_eq!(c.text, "x");
    }

    #[test]
    fn edits_and_undoes() {
        let mut fs = FontSystem::new();
        let mut c = Composer::new(&mut fs, FONT);
        for s in ["你", "好", " wor", "ld"] {
            c.insert(s);
        }
        c.go(Go::WordLeft, true);
        assert_eq!(c.selected(), Some("world"));
        c.insert("世界");
        assert_eq!(c.text, "你好 世界");
        c.undo();
        assert_eq!((c.text.as_str(), c.selection()), ("你好 world", None));
        c.undo();
        assert_eq!(c.text, "");
        // 重做一步步回来；又改了就没得重做
        for want in ["你好 world", "你好 世界", "你好 世界"] {
            c.redo();
            assert_eq!(c.text, want);
        }
        c.undo();
        c.insert("！");
        let now = c.text.clone();
        c.redo();
        assert_eq!(c.text, now);
        while !c.text.is_empty() {
            c.undo();
        }
        c.insert("一\n二二二");
        c.layout(&mut fs, 400.0);
        c.go(Go::Up, false);
        c.layout(&mut fs, 400.0);
        assert!(c.cursor <= "一".len());
        c.go(Go::Down, false);
        c.layout(&mut fs, 400.0);
        assert!(c.cursor > "一\n".len(), "{}", c.cursor);
        c.go(Go::LineEnd, false);
        c.erase(Go::LineStart);
        assert_eq!(c.text, "一\n");
        c.erase(Go::Left);
        assert_eq!(c.text, "一");
        c.go(Go::WordLeft, false);
        c.go(Go::WordLeft, false);
        c.go(Go::WordRight, false);
        c.go(Go::WordRight, false);
        assert_eq!(c.cursor, 3);
    }

    /// 只换变了的行，和整个重排出来的一样
    #[test]
    fn keeps_untouched_lines() {
        let mut fs = FontSystem::new();
        let mut c = Composer::new(&mut fs, FONT);
        c.set("头一行\n中间很长的一行，会折成好几行，折行也要对得上\n\n最后一行");
        c.layout(&mut fs, 120.0);
        type Edit = fn(&mut Composer);
        let edits: [Edit; 8] = [
            |c| c.insert("好"),
            |c| c.insert("\n\n又两行\n"),
            |c| c.select(0, 13), // 头一行、换行、下一行头一个字
            |c| c.insert(""),
            |c| c.set_preedit("zhong".into(), None),
            |c| c.set_preedit(String::new(), None),
            |c| c.set("头\r尾\n三"),
            |c| c.set(""),
        ];
        for (i, edit) in edits.iter().enumerate() {
            edit(&mut c);
            c.layout(&mut fs, 120.0);
            let mut whole = Buffer::new(&mut fs, c.buffer.metrics());
            whole.set_size(Some(120.0), None);
            let shown: String = [&c.text[..c.cursor], c.preedit.as_ref().map_or("", |p| &p.0), &c.text[c.cursor..]].concat();
            whole.set_text(&shown, &Attrs::new().family(Family::SansSerif), Shaping::Advanced, None);
            whole.shape_until_scroll(&mut fs, false);
            let runs = |b: &Buffer| b.layout_runs().map(|r| (r.line_i, r.text.to_string(), r.line_top as i32, r.line_w as i32)).collect::<Vec<_>>();
            assert_eq!(runs(&c.buffer), runs(&whole), "第 {i} 步");
        }
    }
}
