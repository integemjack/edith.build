//! 对话列表：消息按行切成「段」（每段几千字、只在行边界切），只排看得见的段；
//! 滚动位置记成「第几段 + 段内偏移」，上面的段高度变了也不漂；贴底时从最后一段往上排。
//!
//! 第 1 步：消息按 id 增量更新——新内容和旧的比出共同的开头几行，只重建这之后的行
//! （流式时就是最后一行；cosmic-text 按行缓存排版，前面的行不重排）。
//! 段的第一次排版交给后台线程（shaper.rs）；这一帧等不到的画成占位条，排好了再换上，锚点不动。
//! 正在变的段（live）和宽度变了的重新折行在主线程做（只是折行，不重新排字形，很便宜）。

use std::collections::HashMap;
use std::time::Instant;

use cosmic_text::{Attrs, AttrsList, Buffer, BufferLine, Color, Family, FontSystem, LineEnding, Metrics, Shaping, Style as FontStyle, Weight};

use crate::gfx::{rgba, Quad};
use crate::shaper::{Done, Job, Shaper};
use crate::text::{Src, TextSys};

pub const FONT: f32 = 15.0;
pub const LINE: f32 = 24.0;
const SEG_CAP: usize = 2400; // 一段最多多少字（只在行边界切，代码块里也切）
const MSG_GAP: f32 = 22.0;
const BUBBLE_PAD: [f32; 2] = [14.0, 9.0];
const MAX_TEXT_W: f32 = 720.0;
const VISIBLE: u64 = 1 << 40;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineKind {
    Body,
    Think,
    Tool,
}

pub struct MsgView {
    pub id: String,
    pub user: bool,
    pub lines: Vec<(LineKind, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum St {
    Fresh,
    Pending,
    Done,
}

pub struct Seg {
    key: u64,
    ver: u32,
    pub user: bool,
    pub buffer: Buffer,
    line0: usize,
    laid_w: f32,
    height: f32,
    max_line_w: f32,
    st: St,
    pending_seq: u64,
    chars: usize,
    first: bool,
    last: bool,
    live: bool,
}

struct Msg {
    id: String,
    user: bool,
    lines: Vec<(LineKind, String)>,
    code_after: Vec<bool>,
    seg0: usize,
    nseg: usize,
}

#[derive(Default, Clone, Copy)]
pub struct ChatStats {
    pub layout_ms: f64,
    pub sync_shaped: usize,
    pub visible: usize,
    pub waiting: usize,
    pub wait_ms: f64,
}

pub struct Chat {
    pub segs: Vec<Seg>,
    msgs: Vec<Msg>,
    anchor: usize,
    off: f32,
    pub at_bottom: bool,
    pub stats: ChatStats,
    view_h: f32,
    pub width: f32,
    next_key: u64,
    key_idx: HashMap<u64, usize>,
    idx_dirty: bool,
    seq: u64,
    waiting: Vec<u64>,
}

fn style_line(kind: LineKind, raw: &str, in_code: bool, user: bool) -> (String, AttrsList, bool) {
    let base = Attrs::new().family(Family::SansSerif).metrics(Metrics::new(FONT, LINE));
    let base = if user { base.color(Color::rgb(0xF2, 0xEF, 0xE8)) } else { base };
    match kind {
        LineKind::Think => {
            let a = base.metrics(Metrics::new(13.0, 22.0)).color(Color::rgb(0x8D, 0x90, 0x98)).style(FontStyle::Italic);
            return (format!("▸ {raw}"), AttrsList::new(&a), in_code);
        }
        LineKind::Tool => {
            let a = base.metrics(Metrics::new(13.0, 22.0)).color(Color::rgb(0x8F, 0xA9, 0xC4));
            return (format!("▸ {raw}"), AttrsList::new(&a), in_code);
        }
        LineKind::Body => {}
    }
    let t = raw.trim_end_matches('\r');
    if t.trim_start().starts_with("```") {
        return (String::new(), AttrsList::new(&base.metrics(Metrics::new(8.0, 8.0))), !in_code);
    }
    if in_code {
        let a = Attrs::new().family(Family::Name(crate::text::MONO)).metrics(Metrics::new(13.0, 20.0)).color(Color::rgb(0xB9, 0xC2, 0xCF));
        return (t.to_string(), AttrsList::new(&a), true);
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
        return (text, AttrsList::new(&a), false);
    }
    if t.starts_with('|') {
        let a = Attrs::new().family(Family::Name(crate::text::MONO)).metrics(Metrics::new(12.5, 20.0)).color(Color::rgb(0xC9, 0xC6, 0xBF));
        return (t.to_string(), AttrsList::new(&a), false);
    }
    let text = if let Some(rest) = t.strip_prefix("- ") { format!("• {rest}") } else { t.to_string() };
    (text, AttrsList::new(&base), false)
}

impl Chat {
    pub fn new() -> Chat {
        Chat {
            segs: Vec::new(),
            msgs: Vec::new(),
            anchor: 0,
            off: 0.0,
            at_bottom: true,
            stats: ChatStats::default(),
            view_h: 600.0,
            width: 600.0,
            next_key: 1,
            key_idx: HashMap::new(),
            idx_dirty: true,
            seq: 0,
            waiting: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.segs.clear();
        self.msgs.clear();
        self.anchor = 0;
        self.off = 0.0;
        self.at_bottom = true;
        self.idx_dirty = true;
    }

    pub fn msg_ids(&self) -> Vec<&str> {
        self.msgs.iter().map(|m| m.id.as_str()).collect()
    }

    pub fn msg_count(&self) -> usize {
        self.msgs.len()
    }

    pub fn total_chars(&self) -> usize {
        self.segs.iter().map(|s| s.chars).sum()
    }

    fn new_seg(&mut self, user: bool, line0: usize) -> Seg {
        let mut buffer = Buffer::new_empty(Metrics::new(FONT, LINE));
        buffer.lines.clear();
        let key = self.next_key;
        self.next_key += 1;
        Seg { key, ver: 0, user, buffer, line0, laid_w: 0.0, height: 0.0, max_line_w: 0.0, st: St::Fresh, pending_seq: 0, chars: 0, first: false, last: false, live: false }
    }

    pub fn push_message(&mut self, v: MsgView, live: bool) {
        let seg0 = self.segs.len();
        self.msgs.push(Msg { id: v.id, user: v.user, lines: v.lines, code_after: Vec::new(), seg0, nseg: 0 });
        let mi = self.msgs.len() - 1;
        self.rebuild_tail(mi, 0, live);
    }

    /// 换上一条消息的新内容；只重建和旧内容不一样的那行往后
    pub fn update_message(&mut self, mi: usize, v: MsgView, live: bool) {
        let old = &self.msgs[mi].lines;
        let k = old.iter().zip(v.lines.iter()).take_while(|(a, b)| a == b).count();
        if k == old.len() && k == v.lines.len() {
            return;
        }
        self.msgs[mi].lines = v.lines;
        self.rebuild_tail(mi, k, live);
    }

    /// 去掉第 n 条起的消息
    pub fn truncate_messages(&mut self, n: usize) {
        if n >= self.msgs.len() {
            return;
        }
        let s = self.msgs[n].seg0;
        self.msgs.truncate(n);
        self.segs.truncate(s);
        if let Some(l) = self.segs.last_mut() {
            l.last = true;
        }
        if self.anchor >= self.segs.len() {
            self.anchor = self.segs.len().saturating_sub(1);
            self.off = 0.0;
        }
        self.idx_dirty = true;
    }

    fn rebuild_tail(&mut self, mi: usize, k: usize, live: bool) {
        let (seg0, nseg) = (self.msgs[mi].seg0, self.msgs[mi].nseg);
        let mut s;
        let removed;
        if nseg == 0 {
            let u = self.msgs[mi].user;
            let seg = self.new_seg(u, 0);
            self.segs.insert(seg0, seg);
            s = seg0;
            removed = 0isize;
            self.msgs[mi].nseg = 1;
            // 新消息只加在最后（push_message），后面没有别的消息要挪
        } else {
            s = seg0;
            for j in seg0..seg0 + nseg {
                if self.segs[j].line0 <= k {
                    s = j;
                }
            }
            removed = (seg0 + nseg - (s + 1)) as isize;
            self.segs.drain(s + 1..seg0 + nseg);
        }
        let keep = k - self.segs[s].line0;
        self.segs[s].buffer.lines.truncate(keep);
        self.segs[s].chars = self.segs[s].buffer.lines.iter().map(|l| l.text().chars().count() + 1).sum();
        let user = self.segs[s].user;
        self.msgs[mi].code_after.truncate(k);
        let mut in_code = if k == 0 { false } else { self.msgs[mi].code_after[k - 1] };
        let mut cur = s;
        let mut added = 0isize;
        let n = self.msgs[mi].lines.len();
        for li in k..n {
            if self.segs[cur].chars > SEG_CAP && !self.segs[cur].buffer.lines.is_empty() {
                let seg = self.new_seg(user, li);
                self.segs.insert(cur + 1, seg);
                cur += 1;
                added += 1;
            }
            let (kind, ref raw) = self.msgs[mi].lines[li];
            let (t, attrs, after) = style_line(kind, raw, in_code, user);
            in_code = after;
            self.msgs[mi].code_after.push(in_code);
            let seg = &mut self.segs[cur];
            seg.chars += t.chars().count() + 1;
            seg.buffer.lines.push(BufferLine::new(t, LineEnding::Lf, attrs, Shaping::Advanced));
        }
        for j in s..=cur {
            let seg = &mut self.segs[j];
            seg.ver += 1;
            seg.st = St::Fresh;
            seg.live = live;
        }
        let new_n = cur - seg0 + 1;
        self.msgs[mi].nseg = new_n;
        for j in seg0..seg0 + new_n {
            self.segs[j].first = j == seg0;
            self.segs[j].last = j == seg0 + new_n - 1;
        }
        let delta = added - removed;
        if delta != 0 {
            for m in &mut self.msgs[mi + 1..] {
                m.seg0 = (m.seg0 as isize + delta) as usize;
            }
            if self.anchor > s {
                self.anchor = ((self.anchor as isize + delta).max(s as isize)) as usize;
            }
        }
        self.idx_dirty = true;
    }

    fn text_w(&self, seg: &Seg) -> f32 {
        let tw = (self.width - 48.0).min(MAX_TEXT_W);
        if seg.user { (tw * 0.82 - BUBBLE_PAD[0] * 2.0).max(80.0) } else { tw }
    }

    fn layout_sync(&mut self, i: usize, fs: &mut FontSystem, w: f32) {
        let seg = &mut self.segs[i];
        seg.buffer.set_size(Some(w), None);
        mark_dirty(&mut seg.buffer);
        seg.buffer.shape_until_scroll(fs, false);
        let (mut h, mut mw) = (0f32, 0f32);
        for r in seg.buffer.layout_runs() {
            h = r.line_top + r.line_height;
            mw = mw.max(r.line_w);
        }
        seg.height = h;
        seg.max_line_w = mw;
        seg.laid_w = w;
        seg.st = St::Done;
        self.stats.sync_shaped += 1;
    }

    /// 让一段排好：排过的宽度变了就地折行；在变的段就地排；其余交给后台。返回现在是不是排好了
    fn ensure(&mut self, i: usize, fs: &mut FontSystem, shaper: &Shaper, prio: u64) -> bool {
        let w = self.text_w(&self.segs[i]);
        let seg = &mut self.segs[i];
        match seg.st {
            St::Done if seg.laid_w == w => true,
            St::Done => {
                self.layout_sync(i, fs, w);
                true
            }
            _ if seg.live => {
                self.layout_sync(i, fs, w);
                true
            }
            St::Pending if seg.pending_seq == self.seq => false,
            _ => {
                seg.st = St::Pending;
                seg.pending_seq = self.seq;
                shaper.push(Job { key: seg.key, ver: seg.ver, lines: seg.buffer.lines.clone(), w, prio });
                false
            }
        }
    }

    /// 后台排好的一段换上（内容又变过的丢掉）
    pub fn apply(&mut self, d: Done) -> bool {
        if self.idx_dirty {
            self.key_idx = self.segs.iter().enumerate().map(|(i, s)| (s.key, i)).collect();
            self.idx_dirty = false;
        }
        let Some(&i) = self.key_idx.get(&d.key) else { return false };
        let seg = &mut self.segs[i];
        if seg.ver != d.ver || seg.live {
            return false;
        }
        seg.buffer = d.buffer;
        seg.height = d.height;
        seg.max_line_w = d.max_w;
        seg.laid_w = d.w;
        seg.st = St::Done;
        self.waiting.retain(|k| *k != d.key);
        true
    }

    /// 这一帧看得见、还在等后台的段
    pub fn waiting(&self) -> &[u64] {
        &self.waiting
    }

    /// 这条消息不再变了：它的段之后交给后台排（宽度变了照样就地折行）
    pub fn settle(&mut self) {
        for s in &mut self.segs {
            s.live = false;
        }
    }

    fn pads(seg: &Seg) -> (f32, f32) {
        let top = if seg.first { MSG_GAP } else { 0.0 } + if seg.user && seg.first { BUBBLE_PAD[1] } else { 0.0 };
        let bot = if seg.user && seg.last { BUBBLE_PAD[1] } else { 0.0 };
        (top, bot)
    }

    fn body_h(&self, seg: &Seg) -> f32 {
        if seg.st == St::Done && seg.laid_w > 0.0 {
            seg.height * (seg.laid_w / self.text_w(seg)).max(0.5)
        } else {
            let w = self.text_w(seg);
            (seg.buffer.lines.len() as f32 + seg.chars as f32 * FONT * 0.95 / w) * LINE
        }
    }

    /// 段的总高（排过的用真值，没排过的估）
    fn h(&self, i: usize) -> f32 {
        let seg = &self.segs[i];
        let (t, b) = Self::pads(seg);
        t + self.body_h(seg) + b
    }

    pub fn scroll_by(&mut self, dy: f32) {
        if self.segs.is_empty() || dy == 0.0 {
            return;
        }
        if dy < 0.0 {
            self.at_bottom = false;
        }
        self.off += dy;
        while self.off < 0.0 && self.anchor > 0 {
            self.anchor -= 1;
            self.off += self.h(self.anchor);
        }
        if self.anchor == 0 && self.off < 0.0 {
            self.off = 0.0;
        }
        while self.anchor + 1 < self.segs.len() {
            let h = self.h(self.anchor);
            if self.off < h {
                break;
            }
            self.off -= h;
            self.anchor += 1;
        }
    }

    pub fn scroll_to_fraction(&mut self, f: f32) {
        let total: f32 = (0..self.segs.len()).map(|i| self.h(i)).sum();
        let mut target = (total - self.view_h).max(0.0) * f.clamp(0.0, 1.0);
        self.at_bottom = f >= 1.0;
        self.anchor = 0;
        self.off = 0.0;
        for i in 0..self.segs.len() {
            let h = self.h(i);
            if target < h || i + 1 == self.segs.len() {
                self.anchor = i;
                self.off = target.min(h);
                break;
            }
            target -= h;
        }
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

    /// 定这一帧摆哪几段、在哪：看得见的要排版（就地或交给后台）。rect = [x, y, w, h]
    pub fn layout(&mut self, rect: [f32; 4], fs: &mut FontSystem, shaper: &Shaper) -> Vec<(usize, f32)> {
        self.width = rect[2];
        self.view_h = rect[3];
        self.waiting.clear();
        let top = rect[1];
        let bottom = rect[1] + rect[3] - 12.0;
        let n = self.segs.len();
        let mut placed: Vec<(usize, f32)> = Vec::new();
        if n == 0 {
            return placed;
        }
        let prio = VISIBLE + self.seq;
        if !self.at_bottom {
            let mut y = top - self.off;
            let mut i = self.anchor.min(n - 1);
            loop {
                if !self.ensure(i, fs, shaper, prio) {
                    self.waiting.push(self.segs[i].key);
                }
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
                self.waiting.clear();
            }
        }
        if self.at_bottom {
            let mut y = bottom;
            let mut i = n;
            while i > 0 {
                i -= 1;
                if !self.ensure(i, fs, shaper, prio) {
                    self.waiting.push(self.segs[i].key);
                }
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
        placed
    }

    /// 看得见的前后几段先排着（低优先级）；滚走了的预排不要了
    pub fn prefetch(&mut self, placed: &[(usize, f32)], fs: &mut FontSystem, shaper: &Shaper) {
        let Some(first) = placed.first().map(|p| p.0) else { return };
        let last = placed.last().unwrap().0;
        let seq = self.seq;
        shaper.retain_above_fn(|p| if p >= VISIBLE { p >= VISIBLE + seq } else { p + 1 >= seq * 16 });
        for d in 1..=8usize {
            for i in [last.checked_add(d), first.checked_sub(d)].into_iter().flatten() {
                if i < self.segs.len() && self.segs[i].st != St::Done {
                    self.ensure(i, fs, shaper, seq * 16 + (8 - d as u64));
                }
            }
        }
        self.seq += 1;
    }

    /// 把摆好的段登记给文字和底板；还没排好的画占位条
    pub fn emit(&mut self, placed: &[(usize, f32)], rect: [f32; 4], text: &mut TextSys, quads: &mut Vec<Quad>, t0: Instant) {
        self.stats.visible = 0;
        let clip = [rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]];
        let tw = (rect[2] - 48.0).min(MAX_TEXT_W);
        let x0 = rect[0] + (rect[2] - tw) / 2.0;
        for &(i, y) in placed {
            let seg = &self.segs[i];
            let (pt, pb) = Self::pads(seg);
            let body_y = y + pt;
            let ready = seg.st == St::Done;
            let body_h = self.body_h(seg);
            let max_w = if ready { seg.max_line_w } else { self.text_w(seg) * 0.9 };
            let (tx, color) = if seg.user {
                let bw = max_w + BUBBLE_PAD[0] * 2.0;
                let bx = x0 + tw - bw;
                let by = if seg.first { body_y - BUBBLE_PAD[1] } else { body_y };
                let bh = body_h + if seg.first { BUBBLE_PAD[1] } else { 0.0 } + pb;
                quads.push(Quad::new(bx, by, bw, bh, rgba(0x2B2E34, 1.0), if seg.first && seg.last { 16.0 } else { 6.0 }, clip));
                (bx + BUBBLE_PAD[0], 0xF2EFE8)
            } else {
                (x0, 0xE4E1DA)
            };
            if ready {
                text.push(Src::Seg(i), tx, body_y, clip, color);
            } else {
                // 占位条：大致按行画灰条
                let rows = (body_h / LINE).floor().max(1.0) as usize;
                let mut k = seg.key.wrapping_mul(0x9E3779B97F4A7C15);
                for r in 0..rows {
                    let ry = body_y + r as f32 * LINE + 7.0;
                    if ry > clip[3] {
                        break;
                    }
                    if ry + 10.0 < clip[1] {
                        continue;
                    }
                    k ^= k << 13;
                    k ^= k >> 7;
                    k ^= k << 17;
                    let f = 0.55 + (k % 400) as f32 / 1000.0;
                    quads.push(Quad::new(tx, ry, max_w * f, 10.0, rgba(0x2A2D33, 1.0), 5.0, clip));
                }
            }
            self.stats.visible += 1;
        }
        self.stats.waiting = placed.iter().filter(|(i, _)| self.segs[*i].st != St::Done).count();
        // 滚动条
        let (pos, total) = self.progress();
        if total > rect[3] {
            let th = (rect[3] * rect[3] / total).max(28.0);
            let ty = rect[1] + (rect[3] - th) * (pos / (total - rect[3]).max(1.0)).clamp(0.0, 1.0);
            quads.push(Quad::new(rect[0] + rect[2] - 7.0, ty, 4.0, th, rgba(0xFFFFFF, 0.14), 2.0, clip));
        }
        self.stats.layout_ms = t0.elapsed().as_secs_f64() * 1000.0;
    }

    pub fn debug_tail(&self, placed: &[(usize, f32)]) -> String {
        let n = self.segs.len();
        (n.saturating_sub(3)..n)
            .map(|i| {
                let s = &self.segs[i];
                let y = placed.iter().find(|p| p.0 == i).map(|p| p.1);
                format!("[{i} user={} st={:?} live={} lines={} chars={} h={:.0} y={:?}]", s.user, s.st as u8, s.live, s.buffer.lines.len(), s.chars, self.h(i), y)
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn find_msg(&self, id: &str) -> Option<usize> {
        self.msgs.iter().position(|m| m.id == id)
    }
}

/// 直接改了 buffer.lines 以后让 shape_until_scroll 真去排：新行的缓存是「空」不是「失效」，
/// 宽度没变时缓冲区没有脏标记，会当成没东西要排（cosmic-text 0.19）。来回挪一下滚动位置只打标记、不丢已排好的行
pub fn mark_dirty(b: &mut cosmic_text::Buffer) {
    let s = b.scroll();
    let mut t = s;
    t.vertical += 1.0;
    b.set_scroll(t);
    b.set_scroll(s);
}
