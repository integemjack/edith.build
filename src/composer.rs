//! 输入框：自己管文字和光标；输入法的组字（preedit）插在光标处显示、画下划线，
//! 每次光标挪动都把位置报给输入法（候选窗跟着光标）。

use cosmic_text::{Attrs, Buffer, Cursor, Family, FontSystem, Metrics, Shaping};

use crate::chat::{FONT, LINE};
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
}

impl Composer {
    pub fn new(fs: &mut FontSystem) -> Composer {
        Composer {
            text: String::new(),
            cursor: 0,
            preedit: None,
            buffer: Buffer::new(fs, Metrics::new(FONT, LINE)),
            dirty: true,
            laid_w: 0.0,
            caret: (0.0, 0.0),
            lines_h: LINE,
            pre_range: None,
        }
    }

    pub fn insert(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
        self.dirty = true;
    }

    pub fn backspace(&mut self) {
        if let Some(c) = self.text[..self.cursor].chars().next_back() {
            self.cursor -= c.len_utf8();
            self.text.remove(self.cursor);
            self.dirty = true;
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
            self.dirty = true;
        }
    }

    pub fn left(&mut self) {
        if let Some(c) = self.text[..self.cursor].chars().next_back() {
            self.cursor -= c.len_utf8();
            self.dirty = true;
        }
    }

    pub fn right(&mut self) {
        if let Some(c) = self.text[self.cursor..].chars().next() {
            self.cursor += c.len_utf8();
            self.dirty = true;
        }
    }

    pub fn home(&mut self) {
        self.cursor = self.text[..self.cursor].rfind('\n').map(|i| i + 1).unwrap_or(0);
        self.dirty = true;
    }

    pub fn end(&mut self) {
        self.cursor = self.text[self.cursor..].find('\n').map(|i| self.cursor + i).unwrap_or(self.text.len());
        self.dirty = true;
    }

    pub fn set_preedit(&mut self, s: String, range: Option<(usize, usize)>) {
        self.preedit = if s.is_empty() { None } else { Some((s, range)) };
        self.dirty = true;
    }

    pub fn composing(&self) -> bool {
        self.preedit.is_some()
    }

    pub fn take(&mut self) -> String {
        self.cursor = 0;
        self.dirty = true;
        std::mem::take(&mut self.text)
    }

    /// 排版；w = 文字区宽度
    pub fn layout(&mut self, fs: &mut FontSystem, w: f32) {
        if !self.dirty && self.laid_w == w {
            return;
        }
        let (pre, pre_cur) = match &self.preedit {
            Some((p, r)) => (p.as_str(), r.map(|r| r.1).unwrap_or(p.len())),
            None => ("", 0),
        };
        let mut display = String::with_capacity(self.text.len() + pre.len());
        display.push_str(&self.text[..self.cursor]);
        display.push_str(pre);
        display.push_str(&self.text[self.cursor..]);
        let caret_byte = self.cursor + if pre.is_empty() { 0 } else { pre_cur };
        self.pre_range = if pre.is_empty() { None } else { Some((self.cursor, self.cursor + pre.len())) };
        self.buffer.set_size(Some(w), None);
        self.buffer.set_text(&display, &Attrs::new().family(Family::SansSerif), Shaping::Advanced, None);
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

    /// 画在 (x, y) 处（文字区左上角），返回组字下划线等
    pub fn draw(&self, x: f32, y: f32, clip: [f32; 4], text: &mut TextSys, quads: &mut Vec<Quad>, placeholder: bool) {
        if placeholder && self.text.is_empty() && self.preedit.is_none() {
            let (k, _, _) = text.label("给 Friday 发消息…  Enter 发送，Shift+Enter 换行", FONT, false, None);
            text.push(Src::Label(k), x, y + (LINE - FONT * 1.35) / 2.0, clip, 0x6E727A);
        } else {
            text.push(Src::Composer, x, y, clip, 0xEDEAE3);
        }
        // 组字下划线：按字形范围画
        if let Some((a, b)) = self.pre_range {
            let display_line_starts: Vec<usize> = std::iter::once(0)
                .chain(self.buffer.lines.iter().scan(0usize, |acc, l| {
                    *acc += l.text().len() + 1;
                    Some(*acc)
                }))
                .collect();
            for run in self.buffer.layout_runs() {
                let base = display_line_starts[run.line_i];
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
                    quads.push(Quad::new(x + x0, y + run.line_top + run.line_height - 3.0, x1 - x0, 1.5, rgba(0x5AA9FF, 1.0), 0.0, clip));
                }
            }
        }
        // 光标
        quads.push(Quad::new(x + self.caret.0, y + self.caret.1 + 3.0, 1.5, LINE - 6.0, rgba(0x5AA9FF, 1.0), 0.0, clip));
    }
}
