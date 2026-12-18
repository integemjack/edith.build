//! 对话列表：消息按段落切成「段」（每段几千字、只在段落边界切），只排版看得见的段；
//! 滚动位置记成「第几段 + 段内偏移」，上面的段高度变了也不漂；贴底时从最后一段往上排。
//! 流式只改最后一段的最后一行（cosmic-text 按行缓存排版，前面的行不重排）。

use std::time::Instant;

use cosmic_text::{Attrs, AttrsList, Buffer, Color, Family, FontSystem, LineEnding, Metrics, Shaping, Weight};

use crate::gfx::{rgba, Quad};
use crate::text::{Src, TextSys};

pub const FONT: f32 = 15.0;
pub const LINE: f32 = 24.0;
const SEG_CAP: usize = 2400; // 一段最多多少字（只在行边界切，代码块里也切）
const MSG_GAP: f32 = 22.0;
const BUBBLE_PAD: [f32; 2] = [14.0, 9.0];
const MAX_TEXT_W: f32 = 720.0;

pub struct Seg {
    pub msg: usize,
    pub user: bool,
    pub buffer: Buffer,
    laid_w: f32,
    height: f32,
    max_line_w: f32,
    measured: bool,
    chars: usize,
    pub first: bool,
    pub last: bool,
}

#[derive(Default, Clone, Copy)]
pub struct ChatStats {
    pub layout_ms: f64,
    pub measured: usize,
    pub visible: usize,
}

struct Style {
    in_code: bool,
    cur: String,
}

pub struct Stream {
    pub msg: usize,
    pub src: Vec<char>,
    pub pos: usize,
    pub rate: f32, // 每秒多少字
    carry: f32,
    style: Style,
}

pub struct Chat {
    pub segs: Vec<Seg>,
    msgs: usize,
    anchor: usize,
    off: f32,
    pub at_bottom: bool,
    pub stream: Option<Stream>,
    pub stats: ChatStats,
    pub total_chars: usize,
    view_h: f32,
    pub width: f32,
}

fn line_for(raw: &str, style: &mut Style, user: bool) -> (String, AttrsList) {
    let base = Attrs::new().family(Family::SansSerif).metrics(Metrics::new(FONT, LINE));
    let base = if user { base.color(Color::rgb(0xF2, 0xEF, 0xE8)) } else { base };
    let t = raw.trim_end_matches('\r');
    if t.trim_start().starts_with("```") {
        style.in_code = !style.in_code;
        return (String::new(), AttrsList::new(&base.metrics(Metrics::new(8.0, 8.0))));
    }
    if style.in_code {
        let a = Attrs::new().family(Family::Monospace).metrics(Metrics::new(13.0, 20.0)).color(Color::rgb(0xB9, 0xC2, 0xCF));
        return (t.to_string(), AttrsList::new(&a));
    }
    if let Some(h) = t.strip_prefix('#') {
        let level = 1 + h.chars().take_while(|c| *c == '#').count();
        let text = h.trim_start_matches('#').trim().to_string();
        let size = match level {
            1 => 22.0,
            2 => 19.0,
            _ => 16.5,
        };
        let a = base.weight(Weight::SEMIBOLD).metrics(Metrics::new(size, (size * 1.6).round()));
        return (text, AttrsList::new(&a));
    }
    if t.starts_with('|') {
        let a = Attrs::new().family(Family::Monospace).metrics(Metrics::new(12.5, 20.0)).color(Color::rgb(0xC9, 0xC6, 0xBF));
        return (t.to_string(), AttrsList::new(&a));
    }
    let text = if let Some(rest) = t.strip_prefix("- ") { format!("• {rest}") } else { t.to_string() };
    (text, AttrsList::new(&base))
}

fn new_seg(msg: usize, user: bool, first: bool) -> Seg {
    let mut buffer = Buffer::new_empty(Metrics::new(FONT, LINE));
    buffer.lines.clear();
    Seg { msg, user, buffer, laid_w: 0.0, height: 0.0, max_line_w: 0.0, measured: false, chars: 0, first, last: true }
}

impl Chat {
    pub fn new() -> Chat {
        Chat { segs: Vec::new(), msgs: 0, anchor: 0, off: 0.0, at_bottom: true, stream: None, stats: ChatStats::default(), total_chars: 0, view_h: 600.0, width: 600.0 }
    }

    /// 加一整条消息
    pub fn push_message(&mut self, user: bool, text: &str) -> usize {
        let msg = self.msgs;
        self.msgs += 1;
        let mut style = Style { in_code: false, cur: String::new() };
        if let Some(s) = self.segs.last_mut() {
            s.last = true;
        }
        let mut seg = new_seg(msg, user, true);
        for raw in text.split('\n') {
            if seg.chars > SEG_CAP {
                seg.last = false;
                self.segs.push(seg);
                seg = new_seg(msg, user, false);
            }
            let (t, attrs) = line_for(raw, &mut style, user);
            seg.chars += t.chars().count() + 1;
            seg.buffer.lines.push(cosmic_text::BufferLine::new(t, LineEnding::Lf, attrs, Shaping::Advanced));
        }
        self.total_chars += text.chars().count();
        self.segs.push(seg);
        msg
    }

    /// 开始一条流式的助手消息
    pub fn start_stream(&mut self, src: &str, rate: f32) {
        let msg = self.push_message(false, "");
        self.stream = Some(Stream { msg, src: src.chars().collect(), pos: 0, rate, carry: 0.0, style: Style { in_code: false, cur: String::new() } });
    }

    /// 往流式消息末尾追加文字：只动最后一行，换行时加新行，段太长时开新段。
    /// style.cur 是最后一行的原文（标题、列表要按行首重新套样式）
    fn append(&mut self, text: &str, style: &mut Style) {
        let mut parts = text.split('\n');
        if let Some(first) = parts.next() {
            if !first.is_empty() {
                style.cur.push_str(first);
                let (t, attrs) = line_for(&style.cur, &mut Style { in_code: style.in_code, cur: String::new() }, false);
                let seg = self.segs.last_mut().unwrap();
                let line = seg.buffer.lines.last_mut().unwrap();
                line.set_text(t, LineEnding::Lf, attrs);
                seg.chars += first.chars().count();
                seg.measured = false;
            }
        }
        for p in parts {
            // 上一行写完了：是围栏就翻转代码块状态
            if style.cur.trim_start().starts_with("```") {
                style.in_code = !style.in_code;
            }
            style.cur = p.to_string();
            let need_new = {
                let seg = self.segs.last().unwrap();
                seg.chars > SEG_CAP
            };
            if need_new {
                let (msg, user) = {
                    let s = self.segs.last_mut().unwrap();
                    s.last = false;
                    (s.msg, s.user)
                };
                self.segs.push(new_seg(msg, user, false));
            }
            let (t, attrs) = line_for(p, &mut Style { in_code: style.in_code, cur: String::new() }, false);
            let seg = self.segs.last_mut().unwrap();
            seg.chars += p.chars().count() + 1;
            seg.buffer.lines.push(cosmic_text::BufferLine::new(t, LineEnding::Lf, attrs, Shaping::Advanced));
            seg.measured = false;
        }
        self.total_chars += text.chars().count();
    }

    /// 推进流式：返回这一帧是否还在流
    pub fn tick(&mut self, dt: f32) -> bool {
        let Some(mut s) = self.stream.take() else { return false };
        s.carry += s.rate * dt;
        let n = s.carry.floor() as usize;
        s.carry -= n as f32;
        if n > 0 {
            let end = (s.pos + n).min(s.src.len());
            let chunk: String = s.src[s.pos..end].iter().collect();
            s.pos = end;
            let mut style = std::mem::replace(&mut s.style, Style { in_code: false, cur: String::new() });
            self.append(&chunk, &mut style);
            s.style = style;
        }
        let going = s.pos < s.src.len();
        if going {
            self.stream = Some(s);
        }
        going
    }

    fn text_w(&self, seg: &Seg) -> f32 {
        let tw = (self.width - 48.0).min(MAX_TEXT_W);
        if seg.user { (tw * 0.82 - BUBBLE_PAD[0] * 2.0).max(80.0) } else { tw }
    }

    fn measure(&mut self, i: usize, fs: &mut FontSystem) {
        let w = self.text_w(&self.segs[i]);
        let seg = &mut self.segs[i];
        if seg.measured && seg.laid_w == w {
            return;
        }
        seg.buffer.set_size(Some(w), None);
        seg.buffer.shape_until_scroll(fs, false);
        let mut h = 0.0;
        let mut mw: f32 = 0.0;
        for r in seg.buffer.layout_runs() {
            h = r.line_top + r.line_height;
            mw = mw.max(r.line_w);
        }
        seg.height = h;
        seg.max_line_w = mw;
        seg.laid_w = w;
        seg.measured = true;
        self.stats.measured += 1;
    }

    /// 压测用：把每段都排一次，返回（毫秒、字数、行数、段号）
    pub fn probe(&mut self, fs: &mut FontSystem) -> Vec<(f64, usize, usize, usize)> {
        (0..self.segs.len())
            .map(|i| {
                let t = std::time::Instant::now();
                self.measure(i, fs);
                (t.elapsed().as_secs_f64() * 1000.0, self.segs[i].chars, self.segs[i].buffer.lines.len(), i)
            })
            .collect()
    }

    fn pads(seg: &Seg) -> (f32, f32) {
        let top = if seg.first { MSG_GAP } else { 0.0 } + if seg.user && seg.first { BUBBLE_PAD[1] } else { 0.0 };
        let bot = if seg.user && seg.last { BUBBLE_PAD[1] } else { 0.0 };
        (top, bot)
    }

    /// 段的总高（量过的用真值，没量过的估）
    fn h(&self, i: usize) -> f32 {
        let seg = &self.segs[i];
        let (t, b) = Self::pads(seg);
        let body = if seg.measured && seg.laid_w > 0.0 {
            seg.height * (seg.laid_w / self.text_w(seg)).max(0.5)
        } else {
            let w = self.text_w(seg);
            (seg.buffer.lines.len() as f32 + seg.chars as f32 * FONT * 0.95 / w) * LINE
        };
        t + body + b
    }

    pub fn scroll_by(&mut self, dy: f32, fs: &mut FontSystem) {
        if self.segs.is_empty() || dy == 0.0 {
            return;
        }
        if dy < 0.0 {
            self.at_bottom = false;
        }
        self.off += dy;
        while self.off < 0.0 && self.anchor > 0 {
            self.anchor -= 1;
            self.measure(self.anchor, fs);
            self.off += self.h(self.anchor);
        }
        if self.anchor == 0 && self.off < 0.0 {
            self.off = 0.0;
        }
        while self.anchor + 1 < self.segs.len() {
            self.measure(self.anchor, fs);
            let h = self.h(self.anchor);
            if self.off < h {
                break;
            }
            self.off -= h;
            self.anchor += 1;
        }
    }

    pub fn scroll_to_fraction(&mut self, f: f32, fs: &mut FontSystem) {
        let total: f32 = (0..self.segs.len()).map(|i| self.h(i)).sum();
        let mut target = (total - self.view_h).max(0.0) * f.clamp(0.0, 1.0);
        self.at_bottom = f >= 1.0;
        self.anchor = 0;
        for i in 0..self.segs.len() {
            let h = self.h(i);
            if target < h || i + 1 == self.segs.len() {
                self.anchor = i;
                self.off = target.min(h);
                break;
            }
            target -= h;
        }
        let _ = fs;
    }

    pub fn progress(&self) -> (f32, f32) {
        let mut before = 0.0;
        let mut total = 0.0;
        for i in 0..self.segs.len() {
            let h = self.h(i);
            if i < self.anchor {
                before += h;
            }
            total += h;
        }
        (before + self.off, total)
    }

    /// 排版并登记这一帧要画的东西；rect = [x, y, w, h]
    pub fn draw(&mut self, rect: [f32; 4], text: &mut TextSys, quads: &mut Vec<Quad>) {
        let t0 = Instant::now();
        self.stats.measured = 0;
        self.stats.visible = 0;
        self.width = rect[2];
        self.view_h = rect[3];
        let clip = [rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]];
        let top = rect[1];
        let bottom = rect[1] + rect[3] - 12.0;
        let n = self.segs.len();
        if n == 0 {
            return;
        }
        // 决定从哪排：贴底从最后往上，否则从锚点往下
        let mut placed: Vec<(usize, f32)> = Vec::new();
        if !self.at_bottom {
            let mut y = top - self.off;
            let mut i = self.anchor.min(n - 1);
            loop {
                self.measure(i, &mut text.fs);
                let h = self.h(i);
                placed.push((i, y));
                y += h;
                if y >= bottom || i + 1 >= n {
                    break;
                }
                i += 1;
            }
            if y < bottom && placed.last().map(|p| p.0) == Some(n - 1) {
                self.at_bottom = true; // 到底了：改成贴底
                placed.clear();
            }
        }
        if self.at_bottom {
            let mut y = bottom;
            let mut i = n;
            while i > 0 {
                i -= 1;
                self.measure(i, &mut text.fs);
                let h = self.h(i);
                y -= h;
                placed.push((i, y));
                if y <= top {
                    break;
                }
            }
            placed.reverse();
            if let Some(&(i0, y0)) = placed.first() {
                if y0 > top && i0 == 0 {
                    // 内容不满一屏：从顶上排
                    let d = y0 - top;
                    for p in &mut placed {
                        p.1 -= d;
                    }
                }
                let (i0, y0) = placed[0];
                self.anchor = i0;
                self.off = (top - y0).max(0.0);
            }
        }
        let tw = (rect[2] - 48.0).min(MAX_TEXT_W);
        let x0 = rect[0] + (rect[2] - tw) / 2.0;
        for &(i, y) in &placed {
            let seg = &self.segs[i];
            let (pt, pb) = Self::pads(seg);
            let body_y = y + pt;
            if seg.user {
                let bw = seg.max_line_w + BUBBLE_PAD[0] * 2.0;
                let bx = x0 + tw - bw;
                let by = if seg.first { body_y - BUBBLE_PAD[1] } else { body_y };
                let bh = seg.height + if seg.first { BUBBLE_PAD[1] } else { 0.0 } + pb;
                quads.push(Quad::new(bx, by, bw, bh, rgba(0x2B2E34, 1.0), if seg.first && seg.last { 16.0 } else { 6.0 }, clip));
                text.push(Src::Seg(i), bx + BUBBLE_PAD[0], body_y, clip, 0xF2EFE8);
            } else {
                text.push(Src::Seg(i), x0, body_y, clip, 0xE4E1DA);
            }
            self.stats.visible += 1;
        }
        // 滚动条
        let (pos, total) = self.progress();
        if total > rect[3] {
            let th = (rect[3] * rect[3] / total).max(28.0);
            let ty = rect[1] + (rect[3] - th) * (pos / (total - rect[3]).max(1.0)).clamp(0.0, 1.0);
            quads.push(Quad::new(rect[0] + rect[2] - 7.0, ty, 4.0, th, rgba(0xFFFFFF, 0.14), 2.0, clip));
        }
        self.stats.layout_ms = t0.elapsed().as_secs_f64() * 1000.0;
    }
}
