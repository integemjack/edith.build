//! 对话列表：消息按行切成「段」（每段几千字、只在行边界切），只排看得见的段；
//! 滚动位置记成「第几段 + 段内偏移」，上面的段高度变了也不漂；贴底时从最后一段往上排。
//!
//! 第 1 步：消息按 id 增量更新——新内容和旧的比出共同的开头几行，只重建这之后的行
//! （流式时就是最后一行；cosmic-text 按行缓存排版，前面的行不重排）。
//! 段的第一次排版交给后台线程（shaper.rs）；这一帧等不到的画成占位条，排好了再换上，锚点不动。
//! 正在变的段（live）和宽度变了的重新折行在主线程做（只是折行，不重新排字形，很便宜）。

use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::time::Instant;

use cosmic_text::{Cursor, FontSystem};

use crate::{inside, look, player};
use crate::doc::{self, Builder, Ctx, Kind, Line, Piece, META_CODE, META_LINK, META_STRIKE};
use crate::gfx::{rgba, tint, Quad};
use crate::icon::Icon;
use crate::shaper::{Done, Job, Shaper};
use crate::text::{Src, TextSys};

pub use crate::doc::{BUBBLE_PAD, FONT, LINE};
const SEG_CAP: usize = 2400; // 一段最多多少字（只在行边界切，代码块、表格里也切）
pub const MSG_GAP: f32 = 22.0;
const MAX_TEXT_W: f32 = 720.0;
const VISIBLE: u64 = 1 << 40;

/// 看得见的上下各留多少排好的：至少几段（比预排的多，免得刚排好又收），再远的总共多少字
const NEAR: usize = 12;
const ROOM: usize = 40_000;

pub struct MsgView {
    pub id: String,
    pub user: bool,
    pub lines: Vec<Line>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum St {
    Fresh,
    Pending,
    Done,
}

pub struct Seg {
    pub key: u64,
    ver: u32,
    pub user: bool,
    pub pieces: Vec<Piece>,
    line0: usize,
    laid_w: f32,
    height: f32,
    max_line_w: f32,
    st: St,
    pending_seq: u64,
    chars: usize,
    /// 估的高度：(按多宽估的, 高)
    guess: Cell<(f32, f32)>,
    first: bool,
    last: bool,
    live: bool,
}

struct Msg {
    id: String,
    user: bool,
    lines: Vec<Line>,
    ctx: Vec<Ctx>,
    seg0: usize,
    nseg: usize,
}

/// 选字的一头：第几段、第几块、块里的位置
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pos {
    pub seg: usize,
    pub piece: usize,
    pub cur: Cursor,
}

impl Pos {
    fn key(&self) -> (usize, usize, usize, usize) {
        (self.seg, self.piece, self.cur.line, self.cur.index)
    }
}

/// 查找找到的一处：第几段、第几块、块里第几行的哪一截
#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
pub struct Spot {
    seg: usize,
    piece: usize,
    line: usize,
    from: usize,
    to: usize,
}

/// 点中了对话里的什么
#[derive(Clone, PartialEq, Hash, Debug)]
pub enum Target {
    /// 展开 / 收起
    Toggle(String),
    Link(String),
    /// 复制这一块代码：(第几段, 第几块)
    CopyCode(usize, usize),
    /// 放大看这张图
    Picture(String),
    /// 放这个声音、视频，在放的停下
    Media(String),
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
    /// 上一帧画在哪：(第几段, 文字左边, 正文上沿)
    shown: Vec<(usize, f32, f32)>,
    clip: [f32; 4],
    /// 上一帧看得见的话：(第几条, 框)
    pub bubbles: Vec<(usize, [f32; 4])>,
    /// 上一帧看得见的图：路径、留给它的框、下面写着字没有
    pub pictures: Vec<(String, [f32; 4], bool)>,
    /// 露着的声音、视频放在哪
    pub media: Vec<(String, [f32; 4])>,
    /// 最后一条的下沿、正文从哪开始（最后一条露着才有）
    pub end: Option<[f32; 2]>,
    /// 最后一条下面留多高：先是它那排按钮（在干的是离下一行多远），再是卡片（inset.rs）和「正在处理」（doing.rs）
    pub foot: f32,
    pub low: f32,
    /// low 里卡片那部分多高
    pub cards: f32,
    /// 鼠标在哪（指着的那行亮一点）
    pub mouse: (f32, f32),
    /// 屏幕放大几倍：细边要对到像素上
    pub scale: f32,
    /// 选中的：按下的那头、现在的那头
    pub sel: Option<(Pos, Pos)>,
    /// 上次查找之后内容动过
    pub edited: bool,
    /// 查找找到的（按次序）、现在在哪一处（它那段的编号：段前面加了别的也认得）
    pub found: Vec<Spot>,
    here: Option<(u64, Spot)>,
    /// 要滚到现在这一处
    reveal: bool,
    /// 刚点开的那行（键）：里面的落到屏外就往上让一让
    pub opened: Option<String>,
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
            shown: Vec::new(),
            clip: [0.0; 4],
            bubbles: Vec::new(),
            pictures: Vec::new(),
            media: Vec::new(),
            end: None,
            foot: 24.0,
            low: 0.0,
            cards: 0.0,
            scale: 1.0,
            mouse: (-1.0, -1.0),
            sel: None,
            edited: false,
            found: Vec::new(),
            here: None,
            reveal: false,
            opened: None,
        }
    }

    pub fn clear(&mut self) {
        self.segs.clear();
        self.msgs.clear();
        self.anchor = 0;
        self.off = 0.0;
        self.at_bottom = true;
        (self.idx_dirty, self.edited) = (true, true);
        self.sel = None;
        self.shown.clear();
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

    fn new_seg(&mut self, user: bool, line0: usize, pieces: Vec<Piece>, chars: usize) -> Seg {
        let key = self.next_key;
        self.next_key += 1;
        Seg { key, ver: 0, user, pieces, line0, laid_w: 0.0, height: 0.0, max_line_w: 0.0, st: St::Fresh, pending_seq: 0, chars, guess: Cell::new((0.0, 0.0)), first: false, last: false, live: false }
    }

    pub fn push_message(&mut self, v: MsgView, live: bool) {
        let seg0 = self.segs.len();
        self.msgs.push(Msg { id: v.id, user: v.user, lines: v.lines, ctx: Vec::new(), seg0, nseg: 0 });
        let mi = self.msgs.len() - 1;
        self.rebuild_tail(mi, 0, live);
    }

    /// 前面补上几条：看着的地方、选中的都不动
    pub fn prepend_messages(&mut self, views: Vec<MsgView>) {
        let mut head = Chat { next_key: self.next_key, width: self.width, ..Chat::new() };
        for v in views {
            head.push_message(v, false);
        }
        self.next_key = head.next_key;
        let n = head.segs.len();
        self.segs.splice(0..0, head.segs);
        for m in &mut self.msgs {
            m.seg0 += n;
        }
        self.bubbles.iter_mut().for_each(|b| b.0 += head.msgs.len());
        self.msgs.splice(0..0, head.msgs);
        self.anchor += n;
        self.shown.iter_mut().for_each(|s| s.0 += n);
        if let Some((a, b)) = &mut self.sel {
            a.seg += n;
            b.seg += n;
        }
        (self.idx_dirty, self.edited) = (true, true);
    }

    /// 看着的地方上面还有不到这么高（没排过的按估的算）
    pub fn near_top(&self, height: f32) -> bool {
        let mut above = self.off;
        for i in (0..self.anchor.min(self.segs.len())).rev() {
            if above > height {
                return false;
            }
            above += self.h(i);
        }
        above <= height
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
        (self.idx_dirty, self.edited) = (true, true);
        self.forget_after(self.segs.len());
    }

    /// 第 n 段起的换掉了：选中的伸到那里就不算了，画在哪也不作数
    fn forget_after(&mut self, n: usize) {
        if self.sel.is_some_and(|(a, b)| a.seg.max(b.seg) >= n) {
            self.sel = None;
        }
        self.shown.retain(|s| s.0 < n);
    }

    fn rebuild_tail(&mut self, mi: usize, k: usize, live: bool) {
        let (seg0, nseg, user) = (self.msgs[mi].seg0, self.msgs[mi].nseg, self.msgs[mi].user);
        let k = doc::restart(&self.msgs[mi].lines, &self.msgs[mi].ctx, k.min(self.msgs[mi].ctx.len()));
        // 从盖着第 k 行的那一段的开头重新认；它前面的段不动
        let s = (seg0..seg0 + nseg).rev().find(|j| self.segs[*j].line0 <= k).unwrap_or(seg0);
        let from = if nseg == 0 { 0 } else { self.segs[s].line0 };
        let mut old = Vec::new();
        let mut head = None; // 接着用这一段的编号：没变的块连排好的字形一起留着
        if nseg > 0 {
            for (n, seg) in self.segs.drain(s..seg0 + nseg).enumerate() {
                if n == 0 {
                    head = Some((seg.key, seg.ver));
                }
                old.extend(seg.pieces);
            }
        }
        let removed = (seg0 + nseg).saturating_sub(s) as isize;
        let msg = &mut self.msgs[mi];
        let ctx0 = if from == 0 { Ctx::None } else { msg.ctx[from - 1] };
        msg.ctx.truncate(from);
        let mut b = Builder::new(&msg.lines, SEG_CAP, old);
        b.run(from, ctx0);
        let (ctx, built) = (b.ctx, b.segs);
        msg.ctx.extend(ctx);
        let added = built.len();
        let mut segs = Vec::with_capacity(added);
        for (line0, pieces, chars) in built {
            let mut seg = self.new_seg(user, line0, pieces, chars);
            if let Some((key, ver)) = head.take() {
                (seg.key, seg.ver) = (key, ver + 1);
            }
            seg.live = live;
            segs.push(seg);
        }
        self.segs.splice(s..s, segs);
        let new_n = s - seg0 + added;
        self.msgs[mi].nseg = new_n;
        for j in seg0..seg0 + new_n {
            self.segs[j].first = j == seg0;
            self.segs[j].last = j == seg0 + new_n - 1;
        }
        let delta = added as isize - removed;
        if delta != 0 {
            for m in &mut self.msgs[mi + 1..] {
                m.seg0 = (m.seg0 as isize + delta) as usize;
            }
            if self.anchor > s {
                self.anchor = ((self.anchor as isize + delta).max(s as isize)) as usize;
            }
        }
        // 正在写的最后一段是往后接的，选中的位置还对得上；别的换了就不算了
        self.forget_after(if live && s + 1 == self.segs.len() { s + 1 } else { s });
        (self.idx_dirty, self.edited) = (true, true);
    }

    /// 换了配色：颜色记在排好的字上，全部重排（看着的地方不动）
    pub fn repaint(&mut self) {
        for mi in 0..self.msgs.len() {
            let (seg0, nseg) = (self.msgs[mi].seg0, self.msgs[mi].nseg);
            let live = nseg > 0 && self.segs[seg0].live;
            self.segs[seg0..seg0 + nseg].iter_mut().for_each(|s| s.pieces.clear());
            self.rebuild_tail(mi, 0, live);
        }
    }

    fn text_w(&self, seg: &Seg) -> f32 {
        let tw = (self.width - 48.0).min(MAX_TEXT_W);
        if seg.user { (tw * 0.82 - BUBBLE_PAD[0] * 2.0).max(80.0) } else { tw }
    }

    fn layout_sync(&mut self, i: usize, fs: &mut FontSystem, w: f32) {
        let seg = &mut self.segs[i];
        (seg.height, seg.max_line_w) = doc::layout(&mut seg.pieces, w, fs);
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
                shaper.push(Job { key: seg.key, ver: seg.ver, pieces: seg.pieces.clone(), w, prio });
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
        seg.pieces = d.pieces;
        seg.height = d.height;
        seg.max_line_w = d.max_w;
        seg.laid_w = d.w;
        seg.st = St::Done;
        self.waiting.retain(|k| *k != d.key);
        true
    }

    /// 再来一行操作会离现在的结尾多远：接着最后一条的，或者另起一段（new）
    pub fn lead(&self, new: bool) -> f32 {
        match self.msgs.last() {
            Some(m) if new || m.user => MSG_GAP,
            Some(m) => doc::before_row(m.lines.last()),
            None => 0.0,
        }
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
        if seg.laid_w > 0.0 {
            seg.height * (seg.laid_w / self.text_w(seg)).max(0.5)
        } else {
            let w = self.text_w(seg);
            let (at, h) = seg.guess.get();
            if at == w {
                return h;
            }
            let h = doc::estimate(&seg.pieces, w);
            seg.guess.set((w, h));
            h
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
        let mut target = (total + self.foot + self.low - self.view_h).max(0.0) * f.clamp(0.0, 1.0);
        self.at_bottom = f >= 1.0;
        self.anchor = 0;
        self.off = 0.0;
        for i in 0..self.segs.len() {
            let h = self.h(i);
            if target < h || i + 1 == self.segs.len() {
                self.anchor = i;
                self.off = target;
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
        (before + self.off, total + self.foot + self.low)
    }

    /// 定这一帧摆哪几段、在哪：看得见的要排版（就地或交给后台）。rect = [x, y, w, h]
    pub fn layout(&mut self, rect: [f32; 4], fs: &mut FontSystem, shaper: &Shaper) -> Vec<(usize, f32)> {
        self.width = rect[2];
        self.view_h = rect[3];
        self.waiting.clear();
        let top = rect[1];
        let edge = rect[1] + rect[3];
        let bottom = edge - self.foot - self.low;
        let n = self.segs.len();
        let mut placed: Vec<(usize, f32)> = Vec::new();
        if n == 0 {
            return placed;
        }
        let prio = VISIBLE + self.seq;
        if self.reveal {
            self.go_reveal(fs, shaper, prio);
        }
        self.go_opened(fs, shaper, prio, edge - self.foot - top);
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
                if y >= edge || i + 1 >= n {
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

    // ---------------- 查找 ----------------

    /// 找看得见的字（收着的思考、工具不算）。原来在的那一处还在就不动，否则到它后面最近的；头一次从看着的地方起，贴着底时要最后一处
    pub fn find(&mut self, what: &str) {
        self.edited = false;
        let before = self.here.take();
        self.found.clear();
        if what.is_empty() {
            return;
        }
        for (seg, s) in self.segs.iter().enumerate() {
            for (piece, p) in s.pieces.iter().enumerate() {
                for (line, l) in p.buffer.lines.iter().enumerate() {
                    self.found.extend(crate::find::places(l.text(), what).into_iter().map(|(from, to)| Spot { seg, piece, line, from, to }));
                }
            }
        }
        let was = before.and_then(|(key, s)| Some(Spot { seg: self.segs.iter().position(|x| x.key == key)?, to: 0, ..s }));
        let next = match was {
            Some(was) => self.found.iter().find(|s| **s >= was),
            None if self.at_bottom => None,
            None => self.found.iter().find(|s| s.seg > self.anchor || (s.seg == self.anchor && self.spot_y(s).is_none_or(|y| y >= self.off))),
        };
        self.here = next.or(self.found.last()).map(|s| (self.segs[s.seg].key, *s));
        // 换了地方才滚过去：正在写的时候重新找，人可能已经翻到别处了
        let at = |h: Option<(u64, Spot)>| h.map(|(key, s)| (key, s.piece, s.line, s.from));
        self.reveal |= at(before) != at(self.here);
    }

    /// 现在是第几处
    pub fn at_found(&self) -> Option<usize> {
        let here = self.here?.1;
        self.found.iter().position(|s| *s == here)
    }

    /// 下一处 / 上一处，到头了绕回来
    pub fn seek(&mut self, step: isize) {
        let Some(at) = self.at_found() else { return };
        let s = self.found[(at as isize + step).rem_euclid(self.found.len() as isize) as usize];
        (self.here, self.reveal) = (Some((self.segs[s.seg].key, s)), true);
    }

    /// 这一处离它那段的顶多远（没排好的不知道）
    fn spot_y(&self, s: &Spot) -> Option<f32> {
        let seg = self.segs.get(s.seg).filter(|seg| seg.st == St::Done)?;
        let p = seg.pieces.get(s.piece)?;
        let run = p.buffer.layout_runs().find(|r| r.line_i == s.line && r.glyphs.last().is_none_or(|g| g.end > s.from))?;
        Some(Self::pads(seg).0 + p.y + run.line_top)
    }

    /// 滚到现在这一处：已经看得见就不动，否则放到上面三分之一处。那一段还没排好就先滚到段顶，排好了再对准
    fn go_reveal(&mut self, fs: &mut FontSystem, shaper: &Shaper, prio: u64) {
        let Some((_, s)) = self.here.filter(|h| self.segs.get(h.1.seg).is_some_and(|seg| seg.key == h.0)) else {
            self.reveal = false;
            return;
        };
        if !self.ensure(s.seg, fs, shaper, prio) {
            (self.anchor, self.off, self.at_bottom) = (s.seg, 0.0, false);
            return;
        }
        self.reveal = false;
        let Some(y) = self.spot_y(&s) else { return };
        let near = s.seg >= self.anchor && s.seg - self.anchor < 40;
        let at = near.then(|| (self.anchor..s.seg).map(|i| self.h(i)).sum::<f32>() - self.off + y);
        if at.is_some_and(|at| at > 56.0 && at < self.view_h - 60.0) {
            return;
        }
        (self.anchor, self.off, self.at_bottom) = (s.seg, 0.0, false);
        self.scroll_by(y - self.view_h * 0.33);
    }

    /// 刚点开的那行：下面撑开的落到屏外了就往上让，那行自己不出去
    fn go_opened(&mut self, fs: &mut FontSystem, shaper: &Shaper, prio: u64, room: f32) {
        let Some(key) = &self.opened else { return };
        let near = self.anchor..(self.anchor + 40).min(self.segs.len());
        let Some((i, k)) = near.clone().find_map(|i| Some((i, self.segs[i].pieces.iter().position(|p| p.action.as_ref() == Some(key))?))) else { return self.opened = None };
        if !self.ensure(i, fs, shaper, prio) {
            return;
        }
        self.opened = None;
        let seg = &self.segs[i];
        let last = seg.pieces[k + 1..].iter().take_while(|p| p.boxed()).last().unwrap_or(&seg.pieces[k]);
        let y = (near.start..i).map(|i| self.h(i)).sum::<f32>() - self.off + Self::pads(seg).0;
        let over = y + last.y + last.h + 14.0 - room;
        let give = over.min(y + seg.pieces[k].y - 12.0);
        if give > 0.0 {
            self.scroll_by(give);
        }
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
        self.forget_far(first, last);
    }

    /// 滚远了的把排好的字形收掉（一个字要几百字节，63 万字全留着要四百多兆），高度留着，回来再排
    fn forget_far(&mut self, first: usize, last: usize) {
        let n = self.segs.len();
        let mut far = |at: &mut dyn Iterator<Item = usize>| {
            let mut room = ROOM;
            for (n, i) in at.enumerate() {
                let seg = &mut self.segs[i];
                // 重新认过的（St::Fresh）接着用原来的块，也带着字形
                let heavy = || seg.pieces.iter().any(|p| p.buffer.lines.first().is_some_and(|l| l.layout_opt().is_some()));
                if n >= NEAR && room == 0 && seg.st != St::Pending && (seg.st == St::Done || heavy()) {
                    seg.pieces.iter_mut().for_each(doc::forget);
                    seg.st = St::Fresh;
                }
                room = room.saturating_sub(seg.chars);
            }
        };
        far(&mut (0..first).rev());
        far(&mut (last + 1..n));
    }

    /// 把摆好的段登记给文字和底板；还没排好的画占位条
    pub fn emit(&mut self, placed: &[(usize, f32)], rect: [f32; 4], text: &mut TextSys, quads: &mut Vec<Quad>, t0: Instant) {
        self.stats.visible = 0;
        self.shown.clear();
        self.bubbles.clear();
        self.pictures.clear();
        self.media.clear();
        let clip = [rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]];
        let [x0, tw] = column(rect);
        self.clip = clip;
        self.end = placed.last().filter(|p| p.0 + 1 == self.segs.len()).map(|p| [x0, p.1 + self.h(p.0)]);
        let range = self.selection();
        for &(i, y) in placed {
            let seg = &self.segs[i];
            let (pt, pb) = Self::pads(seg);
            let body_y = y + pt;
            let ready = seg.st == St::Done;
            let body_h = self.body_h(seg);
            // 切成几段的：几段一样宽
            let max_w = if seg.user && !(seg.first && seg.last) { self.text_w(seg) } else if ready { seg.max_line_w } else { self.text_w(seg) * 0.9 };
            let (tx, frame) = if seg.user {
                let bw = max_w + BUBBLE_PAD[0] * 2.0;
                let bx = x0 + tw - bw;
                // 上面那行标注在气泡外面；只有它（光发了附件）的不画气泡
                let cap = match &seg.pieces[..] {
                    [cap, rest @ ..] if ready && matches!(cap.kind, Kind::Cap) => rest.first().map_or(body_h + BUBBLE_PAD[1] + pb, |p| p.y - p.pads().0),
                    _ => 0.0,
                };
                let by = if seg.first { body_y - BUBBLE_PAD[1] } else { body_y } + cap;
                let bh = body_h + if seg.first { BUBBLE_PAD[1] } else { 0.0 } + pb - cap;
                quads.push(Quad::new(bx, by, bw, bh, rgba(look::FILL2, 1.0), if seg.first && seg.last { 16.0 } else { 6.0 }, clip));
                (bx + BUBBLE_PAD[0], [bx, by, bw, bh])
            } else {
                (x0, [x0, body_y, tw, body_h])
            };
            // 切成几段的一条：框接起来
            let mi = self.msgs.partition_point(|m| m.seg0 <= i).saturating_sub(1);
            match self.bubbles.last_mut() {
                Some((last, r)) if *last == mi => {
                    let left = r[0].min(frame[0]);
                    *r = [left, r[1], x0 + tw - left, frame[1] + frame[3] - r[1]];
                }
                _ => self.bubbles.push((mi, frame)),
            }
            if ready {
                self.shown.push((i, tx, body_y));
                // 太长分在几段里的：接着上一段、下面还有的那头不封口
                let boxed = |p: Option<&Piece>| p.is_some_and(Piece::boxed);
                let more = i > 0 && boxed(self.segs[i - 1].pieces.last()) && boxed(seg.pieces.first());
                let on = boxed(seg.pieces.last()) && boxed(self.segs.get(i + 1).and_then(|s| s.pieces.first()));
                cards(&seg.pieces, [tx, body_y, tw], [more, on], self.scale, clip, quads);
                for p in seg.pieces.iter().filter(|p| matches!(p.kind, Kind::Press)) {
                    let [x, y, w, h] = press(p, self.text_w(seg));
                    let r = [tx + x, body_y + y, w, h];
                    let over = inside(r, self.mouse.0, self.mouse.1) && inside([clip[0], clip[1], clip[2] - clip[0], clip[3] - clip[1]], self.mouse.0, self.mouse.1);
                    quads.push(Quad::fill(r, if over { look::TINT } else { look::FILL2 }, 6.0, clip));
                }
                let from = self.found.partition_point(|s| s.seg < i);
                let found = &self.found[from..from + self.found[from..].partition_point(|s| s.seg == i)];
                draw_seg(i, seg, tx, body_y, self.text_w(seg), clip, range, found, self.here.map(|h| h.1), text, quads);
                for p in &seg.pieces {
                    if let Kind::Row(row) = &p.kind {
                        let [x, y, w, h] = row_at(p);
                        draw_row(row, true, [tx + x, body_y + y, w, h], clip, self.mouse, text, quads);
                    }
                    let Some((r, target)) = placed_media(p) else { continue };
                    let r = [tx + r[0], body_y + r[1], r[2], r[3]];
                    if r[1] < clip[3] && r[1] + r[3] > clip[1] {
                        match target {
                            Target::Picture(path) => self.pictures.push((path, r, !p.text().is_empty())),
                            Target::Media(path) => self.media.push((path, r)),
                            _ => {}
                        }
                    }
                }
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
                    quads.push(Quad::new(tx, ry, max_w * f, 10.0, rgba(look::FILL2, 1.0), 5.0, clip));
                }
            }
            self.stats.visible += 1;
        }
        self.stats.waiting = placed.iter().filter(|(i, _)| self.segs[*i].st != St::Done).count();
        self.stats.layout_ms = t0.elapsed().as_secs_f64() * 1000.0;
    }

    /// 鼠标在哪条话上（连同下面放按钮的那一行）
    pub fn bubble_at(&self, x: f32, y: f32) -> Option<usize> {
        let near = |r: &[f32; 4]| x >= self.clip[0] && x <= self.clip[2] && y >= r[1] && y <= r[1] + r[3] + MSG_GAP && y >= self.clip[1] && y <= self.clip[3];
        self.bubbles.iter().find(|b| near(&b.1)).map(|b| b.0)
    }

    // ---------------- 选字、点中了什么 ----------------

    /// 选中的一段（前后理顺了；一个字没选是 None）
    fn selection(&self) -> Option<(Pos, Pos)> {
        let (a, b) = self.sel?;
        let (a, b) = if a.key() <= b.key() { (a, b) } else { (b, a) };
        (a.key() != b.key()).then_some((a, b))
    }

    /// 屏上这一点落在哪个字（离得最近的那块）
    pub fn hit(&self, x: f32, y: f32) -> Option<Pos> {
        let (i, tx, ty) = *self.shown.iter().rev().find(|s| y >= s.2).or(self.shown.first())?;
        let pieces = &self.segs.get(i)?.pieces;
        let (px, py) = (x - tx, y - ty);
        // 先找行（上下最近），再在这一行里找左右最近的
        let far = |p: &Piece| {
            let dy = (p.y - py).max(py - (p.y + p.h)).max(0.0);
            let dx = (p.x - px).max(px - (p.x + p.w)).max(0.0);
            (dy, dx)
        };
        let piece = (0..pieces.len()).min_by(|a, b| far(&pieces[*a]).partial_cmp(&far(&pieces[*b])).unwrap())?;
        let p = &pieces[piece];
        let cur = p.buffer.hit(px - p.x, (py - p.y).clamp(0.0, (p.h - 0.5).max(0.0)))?;
        Some(Pos { seg: i, piece, cur })
    }

    /// 这一点上有字：鼠标在这里才是写字的光标（一行的字到哪为止，空着的不算）
    pub fn on_words(&self, x: f32, y: f32) -> bool {
        self.shown.iter().rev().find(|s| y >= s.2).is_some_and(|&(i, tx, ty)| {
            self.segs[i].pieces.iter().filter(|p| y >= ty + p.y && y < ty + p.y + p.h).any(|p| {
                let (px, py) = (x - tx - p.x, y - ty - p.y);
                p.buffer.layout_runs().any(|r| {
                    let (Some(a), Some(b)) = (r.glyphs.first(), r.glyphs.last()) else { return false };
                    py >= r.line_top && py < r.line_top + r.line_height && px >= a.x - 2.0 && px < b.x + b.w + 2.0
                })
            })
        })
    }

    /// 鼠标点中了什么
    pub fn target(&self, x: f32, y: f32) -> Option<Target> {
        self.areas().into_iter().find(|(r, _)| inside(*r, x, y)).map(|a| a.1)
    }

    /// 露着的里面能点的
    pub fn areas(&self) -> Vec<([f32; 4], Target)> {
        let mut out = Vec::new();
        for &(i, tx, ty) in &self.shown {
            let seg = &self.segs[i];
            let w = self.text_w(seg);
            for (k, p) in seg.pieces.iter().enumerate() {
                let mut add = |x: f32, y: f32, w: f32, h: f32, t: Target| {
                    let (top, bottom) = ((ty + y).max(self.clip[1]), (ty + y + h).min(self.clip[3]));
                    if bottom > top {
                        out.push(([tx + x, top, w, bottom - top], t));
                    }
                };
                if let Kind::Code { first: true, .. } = &p.kind {
                    let (cx, cw) = p.panel(w);
                    add(cx + cw - 38.0, p.y - doc::CODE_HEAD, 38.0, doc::CODE_HEAD, Target::CopyCode(i, k));
                }
                if let Some(([x, y, w, h], target)) = placed_media(p) {
                    add(x, y, w, h, target);
                }
                // 展开的那行里也有链接（提到的会话）：先认链接
                for r in p.buffer.layout_runs().filter(|_| !p.links.is_empty()) {
                    for g in r.glyphs.chunk_by(|a, b| a.metadata & META_LINK == b.metadata & META_LINK) {
                        if let Some(url) = (g[0].metadata & META_LINK).checked_sub(1).and_then(|n| p.links.get(n)) {
                            let end = &g[g.len() - 1];
                            add(p.x + g[0].x, p.y + r.line_top, end.x + end.w - g[0].x, r.line_height, Target::Link(url.clone()));
                        }
                    }
                }
                if let Some(key) = &p.action {
                    match p.kind {
                        Kind::Row(ref row) => {
                            let [x, y, w, h] = row_area(row, row_at(p));
                            add(x, y, w, h, Target::Toggle(key.clone()));
                        }
                        Kind::Press => {
                            let [x, y, w, h] = press(p, w);
                            add(x, y, w, h, Target::Toggle(key.clone()));
                        }
                        _ => add(p.x, p.y, p.line_w + 12.0, p.h, Target::Toggle(key.clone())),
                    }
                }
            }
        }
        out
    }

    /// 给它一个记号：重排、展开以后还认得出是同一个
    pub fn mark(&self, t: &Target) -> u64 {
        let mut h = std::hash::DefaultHasher::new();
        match t {
            Target::CopyCode(i, k) => self.segs[*i].pieces[*k].text().hash(&mut h),
            t => t.hash(&mut h),
        }
        h.finish()
    }

    /// 指着的代码块（code_at 要的头一段）
    pub fn code_under(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let &(seg, tx, ty) = self.shown.iter().rev().find(|s| y >= s.2)?;
        let s = &self.segs[seg];
        let piece = s.pieces.iter().position(|p| {
            let Kind::Code { first, .. } = &p.kind else { return false };
            let (px, pw) = p.panel(self.text_w(s));
            inside([tx + px, ty + p.y - if *first { doc::CODE_HEAD } else { 0.0 }, pw, p.h + if *first { doc::CODE_HEAD } else { 0.0 }], x, y)
        })?;
        // 往回找到这块的开头
        let mut at = (seg, piece);
        while !matches!(self.segs[at.0].pieces[at.1].kind, Kind::Code { first: true, .. }) {
            at = if at.1 > 0 { (at.0, at.1 - 1) } else { at.0.checked_sub(1).map(|s| (s, self.segs[s].pieces.len().saturating_sub(1)))? };
            if !matches!(self.segs[at.0].pieces.get(at.1)?.kind, Kind::Code { .. }) {
                return None;
            }
        }
        Some(at)
    }

    /// 整块代码（切成几段的也接起来）
    pub fn code_at(&self, seg: usize, piece: usize) -> String {
        let mut out = String::new();
        let mut from = piece;
        for (n, s) in self.segs.iter().skip(seg).enumerate() {
            for (k, p) in s.pieces.iter().enumerate().skip(from) {
                let Kind::Code { first, last, .. } = &p.kind else { return out };
                if *first && (n, k) != (0, piece) {
                    return out;
                }
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&p.text());
                if *last {
                    return out;
                }
            }
            from = 0;
        }
        out
    }

    /// 双击选词（连着的一串同类字）、三击选整行
    pub fn select_word(&mut self, at: Pos, whole_line: bool) {
        let Some(line) = self.segs.get(at.seg).and_then(|s| s.pieces.get(at.piece)).and_then(|p| p.buffer.lines.get(at.cur.line)) else { return };
        let range = if whole_line { 0..line.text().len() } else { word_at(line.text(), at.cur.index) };
        let pos = |index| Pos { cur: Cursor::new(at.cur.line, index), ..at };
        self.sel = Some((pos(range.start), pos(range.end)));
    }

    pub fn select_all(&mut self) {
        let Some(seg) = self.segs.last() else { return };
        let Some(p) = seg.pieces.last() else { return };
        let start = Pos { seg: 0, piece: 0, cur: Cursor::new(0, 0) };
        let end = Cursor::new(p.buffer.lines.len().saturating_sub(1), p.buffer.lines.last().map(|l| l.text().len()).unwrap_or(0));
        self.sel = Some((start, Pos { seg: self.segs.len() - 1, piece: seg.pieces.len() - 1, cur: end }));
    }

    /// 选中的字：表格的格子用制表符隔开，消息之间空一行
    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection()?;
        let mut out = String::new();
        let mut begun = false;
        for i in a.seg..=b.seg.min(self.segs.len().checked_sub(1)?) {
            for (k, p) in self.segs[i].pieces.iter().enumerate() {
                let Some((from, to)) = part(i, k, (a, b)) else { continue };
                if begun {
                    out.push_str(match &p.kind {
                        _ if k == 0 && self.segs[i].first => "\n\n",
                        _ if p.starts_row() => "\n",
                        Kind::Cell { .. } => "\t",
                        _ => " ",
                    });
                }
                begun = true;
                let last = p.buffer.lines.len().saturating_sub(1);
                for n in from.line..=to.line.min(last) {
                    let t = p.buffer.lines[n].text();
                    let start = if n == from.line { from.index.min(t.len()) } else { 0 };
                    let end = if n == to.line { to.index.min(t.len()) } else { t.len() };
                    if n > from.line {
                        out.push('\n');
                    }
                    out.push_str(&p.plain(n, start..end.max(start)));
                }
            }
        }
        Some(out)
    }

    pub fn debug_tail(&self, placed: &[(usize, f32)]) -> String {
        let n = self.segs.len();
        (n.saturating_sub(3)..n)
            .map(|i| {
                let s = &self.segs[i];
                let y = placed.iter().find(|p| p.0 == i).map(|p| p.1);
                format!("[{i} user={} st={:?} live={} pieces={} chars={} h={:.0} y={:?}]", s.user, s.st as u8, s.live, s.pieces.len(), s.chars, self.h(i), y)
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// 正文从哪开始、多宽
pub fn column(rect: [f32; 4]) -> [f32; 2] {
    let w = (rect[2] - 48.0).min(MAX_TEXT_W);
    [rect[0] + (rect[2] - w) / 2.0, w]
}

/// 选中的那一段落在第 i 段第 k 块里的部分
fn part(i: usize, k: usize, (a, b): (Pos, Pos)) -> Option<(Cursor, Cursor)> {
    if (i, k) < (a.seg, a.piece) || (i, k) > (b.seg, b.piece) {
        return None;
    }
    let from = if (i, k) == (a.seg, a.piece) { a.cur } else { Cursor::new(0, 0) };
    let to = if (i, k) == (b.seg, b.piece) { b.cur } else { Cursor::new(usize::MAX, usize::MAX) };
    Some((from, to))
}

/// 光标处连着的一串同类字（汉字、字母数字、空白、符号）
pub fn word_at(t: &str, index: usize) -> Range<usize> {
    let class = |c: char| match c {
        _ if c.is_whitespace() => 0,
        '_' => 1,
        _ if c.is_alphanumeric() => if (c as u32) < 0x2E80 { 1 } else { 2 },
        _ => 3,
    };
    let at = t.char_indices().take_while(|(i, _)| *i <= index).last();
    let Some((at, c)) = at else { return 0..0 };
    let want = class(c);
    let start = t[..at].char_indices().rev().take_while(|(_, c)| class(*c) == want).last().map_or(at, |(i, _)| i);
    let end = t[at..].char_indices().find(|(_, c)| class(*c) != want).map_or(t.len(), |(i, _)| at + i);
    start..end
}

/// 居中的那个按钮占的地方（在段里）
fn press(p: &Piece, w: f32) -> [f32; 4] {
    let (x, w) = p.panel(w);
    [x, p.y - 5.0, w, p.h + 10.0]
}

/// 点开了的那行下面，里面的内容圈一个框。open：头一个接着上一段、最后一个下一段还有
fn cards(pieces: &[Piece], [x, y, w]: [f32; 3], open: [bool; 2], s: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
    let mut from = None;
    for (k, p) in pieces.iter().enumerate().filter(|p| p.1.boxed()) {
        let start = *from.get_or_insert(k);
        if pieces.get(k + 1).is_some_and(Piece::boxed) {
            continue;
        }
        from = None;
        let air = |p: &Piece| if matches!(p.kind, Kind::Row(_)) { doc::AIR } else { 0.0 };
        let (a, b) = (y + pieces[start].y - pieces[start].pads().0 - air(&pieces[start]), y + p.y + p.h + p.pads().1 + air(p));
        // 不封口的那头画到外面去，切掉
        let [up, down] = [open[0] && start == 0, open[1] && k + 1 == pieces.len()].map(|o| if o { 20.0 } else { 0.0 });
        let cut = [clip[0], if up > 0.0 { clip[1].max(a) } else { clip[1] }, clip[2], if down > 0.0 { clip[3].min(b) } else { clip[3] }];
        if cut[1] < cut[3] && a < clip[3] && b > clip[1] {
            quads.push(crate::gfx::ring([x, a - up, w, b - a + up + down], s, 10.0, cut));
        }
    }
}

/// 一次操作的那行：除了字都在这里（字从 x + ROW_TEXT 起，words 宽）。平时只有字，指着的才亮一点。icon：前面的图标画不画（在跑的换成立体的环）
pub fn draw_row(row: &doc::Row, icon: bool, [x, y, words, h]: [f32; 4], clip: [f32; 4], mouse: (f32, f32), text: &mut TextSys, quads: &mut Vec<Quad>) {
    if y > clip[3] || y + h < clip[1] {
        return;
    }
    let r = row_area(row, [x, y, words, h]);
    if !row.key.is_empty() && inside(r, mouse.0, mouse.1) && mouse.1 >= clip[1] && mouse.1 < clip[3] {
        quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL2, 0.7), 6.0, clip));
    }
    let mid = |size: f32| y + (h - size) / 2.0;
    if icon {
        let bad = row.state == doc::State::Fail && row.title.is_empty();
        text.push(Src::Icon(row.icon, 16), x, mid(16.0), clip, if bad { look::RED } else { look::DIM });
    }
    // 从左往右：改了几行、怎么样了、几步、能不能点开
    let mut at = x + doc::ROW_TEXT + words;
    for (sign, n, color) in row.lines.map_or([('+', 0, 0), ('−', 0, 0)], |(a, r)| [('+', a, look::GREEN), ('−', r, look::RED)]) {
        if n > 0 {
            let (k, lw, lh) = text.label(&format!("{sign}{n}"), 11.0, false, None);
            quads.push(Quad::new(at + 8.0, mid(17.0), lw + 8.0, 17.0, tint(color, 0.12), 5.0, clip));
            text.push(Src::Label(k), at + 12.0, mid(lh), clip, color);
            at += lw + 16.0;
        }
    }
    let mut word = |t: &str, size: f32, color: u32| {
        let (k, lw, lh) = text.label(t, size, false, None);
        text.push(Src::Label(k), at + 8.0, mid(lh), clip, color);
        at += lw + 8.0;
    };
    match row.state {
        doc::State::Asks(what) => word(what, 12.0, look::AMBER),
        doc::State::Denied => word("没批准", 12.0, look::RED),
        _ => {}
    }
    let mark = match row.state {
        doc::State::Queued => Some((Icon::Clock, look::FAINT)),
        doc::State::Done => Some((Icon::Check, look::GREEN)),
        doc::State::Stopped => Some((Icon::Stop, look::FAINT)),
        // 收起来的几步：前面已经是红叉了
        doc::State::Fail if !row.title.is_empty() => Some((Icon::Close, look::RED)),
        _ => None,
    };
    if let Some((icon, color)) = mark {
        text.push(Src::Icon(icon, 15), at + 7.0, mid(15.0), clip, color);
        at += 22.0;
    }
    if !row.count.is_empty() {
        let (k, lw, lh) = text.label(&row.count, 11.5, false, None);
        text.push(Src::Label(k), at + 8.0, mid(lh), clip, look::FAINT);
        at += lw + 8.0;
    }
    if !row.key.is_empty() {
        text.push(Src::Icon(if row.open { Icon::Expand } else { Icon::Right }, 14), at + 4.0, mid(14.0), clip, look::FAINT);
    }
}

/// 图、能放的声音视频画在段里的哪、点了是什么
fn placed_media(p: &Piece) -> Option<([f32; 4], Target)> {
    match &p.kind {
        Kind::Picture { path, .. } => Some(([p.x, p.y - doc::PIC_H - 6.0, doc::PIC_W, doc::PIC_H], Target::Picture(path.clone()))),
        Kind::Media(path) => {
            let high = player::size(path).1;
            Some(([p.x, p.y - high - 2.0, p.line_w, high], Target::Media(path.clone())))
        }
        _ => None,
    }
}

/// 段里的一行：图标从哪起、字多宽
fn row_at(p: &Piece) -> [f32; 4] {
    [p.x - doc::ROW_TEXT, p.y - doc::ROW_V, p.line_w, p.h + 2.0 * doc::ROW_V]
}

/// 那行点得到的地方：字和后面跟着的，两头各多一点。words：字多宽
pub fn row_area(row: &doc::Row, [x, y, words, h]: [f32; 4]) -> [f32; 4] {
    [x - 6.0, y, doc::ROW_TEXT + words + row.tail() + 10.0, h]
}

/// 一段的底板、记号、选中的底色和文字
#[allow(clippy::too_many_arguments)]
fn draw_seg(i: usize, seg: &Seg, tx: f32, ty: f32, w: f32, clip: [f32; 4], sel: Option<(Pos, Pos)>, found: &[Spot], here: Option<Spot>, text: &mut TextSys, quads: &mut Vec<Quad>) {
    let line = rgba(look::FILL3, 1.0);
    for (k, p) in seg.pieces.iter().enumerate() {
        let (x, y) = (tx + p.x, ty + p.y);
        if y > clip[3] || y + p.h + 40.0 < clip[1] {
            continue;
        }
        for q in 0..p.quote {
            quads.push(Quad::new(tx + q as f32 * 16.0 + 2.0, y, 3.0, p.h, rgba(look::FILL3, 1.0), 1.5, clip));
        }
        let (px, pw) = p.panel(w);
        match &p.kind {
            Kind::Code { first, last, lang, .. } => {
                let top = if *first { doc::CODE_HEAD } else { 0.0 };
                let h = top + p.h + if *last { 10.0 } else { 0.0 };
                let bg = rgba(look::FILL1, 1.0);
                quads.push(Quad::new(tx + px, y - top, pw, h, bg, if *first || *last { 10.0 } else { 0.0 }, clip));
                // 切开的一块代码：接缝那头不要圆角
                if !*last {
                    quads.push(Quad::new(tx + px, y - top + h - 12.0, pw, 12.0, bg, 0.0, clip));
                }
                if !*first {
                    quads.push(Quad::new(tx + px, y - top, pw, 12.0, bg, 0.0, clip));
                }
                if *first {
                    let (key, _, lh) = text.label(if lang.is_empty() { "代码" } else { lang }, 11.5, false, Some(pw - 90.0));
                    text.push(Src::Label(key), tx + px + 14.0, y - top + (top - lh) / 2.0 + 1.0, clip, look::FAINT);
                    text.push(Src::Icon(Icon::Copy, 15), tx + px + pw - 29.0, y - top + (top - 15.0) / 2.0 + 1.0, clip, look::DIM);
                }
            }
            Kind::Cell { col: 0, header, .. } => {
                let row = seg.pieces[k..].iter().enumerate().take_while(|(n, p)| *n == 0 || !p.starts_row()).fold(0f32, |h, (_, p)| h.max(p.h));
                let by = y + row + 6.0;
                quads.push(Quad::new(tx + px, by, pw, if *header { 1.5 } else { 1.0 }, if *header { rgba(look::FILL3, 1.0) } else { line }, 0.0, clip));
            }
            Kind::Middle(true) => {
                let side = (pw - p.line_w) / 2.0 - 12.0;
                for at in [x, x + pw - side] {
                    quads.push(Quad::new(at, y + p.h / 2.0, side, 1.0, line, 0.0, clip));
                }
            }
            Kind::Rule => {
                quads.push(Quad::new(tx + px, y + p.h / 2.0, pw, 1.0, rgba(look::FILL3, 1.0), 0.0, clip));
                continue;
            }
            _ => {}
        }
        let picked = sel.and_then(|range| part(i, k, range));
        let from = found.partition_point(|s| s.piece < k);
        let spots = &found[from..from + found[from..].partition_point(|s| s.piece == k)];
        if p.marks || picked.is_some() || !spots.is_empty() {
            for r in p.buffer.layout_runs() {
                let ry = y + r.line_top;
                if ry > clip[3] || ry + r.line_height < clip[1] {
                    continue;
                }
                if p.marks {
                    marks(&r, x, ry, if seg.user { look::FILL3 } else { look::FILL2 }, clip, quads);
                }
                for s in spots.iter().filter(|s| s.line == r.line_i) {
                    let color = tint(look::AMBER, if here == Some(*s) { 0.55 } else { 0.22 });
                    for (sx, sw) in r.highlight(Cursor::new(s.line, s.from), Cursor::new(s.line, s.to)) {
                        quads.push(Quad::new(x + sx, ry + 2.0, sw, r.line_height - 4.0, color, 3.0, clip));
                    }
                }
                if let Some((from, to)) = picked
                    && r.line_i >= from.line
                    && r.line_i <= to.line
                {
                    for (sx, sw) in r.highlight(from, to) {
                        quads.push(Quad::new(x + sx, ry, sw, r.line_height, rgba(look::SELECT, 0.62), 0.0, clip));
                    }
                }
            }
        }
        text.push(Src::Piece(i, k), x, y, clip, look::INK);
    }
}

/// 行内代码的底、删除线、链接的下划线：连着的同一种字形画一条
fn marks(r: &cosmic_text::LayoutRun, x: f32, y: f32, code: u32, clip: [f32; 4], quads: &mut Vec<Quad>) {
    let mut i = 0;
    while i < r.glyphs.len() {
        let meta = r.glyphs[i].metadata;
        let mut end = i + 1;
        while end < r.glyphs.len() && r.glyphs[end].metadata == meta {
            end += 1;
        }
        if meta != 0 {
            let (a, b) = (r.glyphs[i].x, r.glyphs[end - 1].x + r.glyphs[end - 1].w);
            if meta & META_CODE != 0 {
                quads.push(Quad::new(x + a - 2.0, y + 3.0, b - a + 4.0, r.line_height - 6.0, rgba(code, 1.0), 4.0, clip));
            }
            if meta & META_STRIKE != 0 {
                quads.push(Quad::new(x + a, y + r.line_height * 0.52, b - a, 1.0, rgba(look::DIM, 1.0), 0.0, clip));
            }
            if meta & META_LINK != 0 {
                quads.push(Quad::new(x + a, y + r.line_height - 4.0, b - a, 1.0, rgba(look::ACCENT, 0.45), 0.0, clip));
            }
        }
        i = end;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 点开的那行和里面的内容圈成一张；太长分在两段里的，接头那里不封口
    #[test]
    fn steps_sit_close_and_the_box_has_room() {
        let mut fs = FontSystem::new();
        let mut chat = Chat::new();
        chat.width = 800.0;
        let row = |joined| Line::Row(Box::new(doc::Row { key: "k".into(), title: "读文件".into(), joined, open: !joined, ..Default::default() }));
        let more = || Line::Detail { text: "里面的".into(), tone: doc::Tone::Mono };
        chat.push_message(MsgView { id: "m".into(), user: false, lines: vec![row(false), row(false), row(true), row(true), more(), row(true), row(false)] }, false);
        chat.layout_sync(0, &mut fs, 700.0);
        // 每一块上面空多少：并排的两行挨着，框里的贴着，框的边上多空一点
        let ends = |p: &Piece| [p.y - p.pads().0, p.y + p.h + p.pads().1];
        let gaps: Vec<_> = chat.segs[0].pieces.windows(2).map(|w| (ends(&w[1])[0] - ends(&w[0])[1]).round()).collect();
        assert_eq!(gaps, [2.0, 2.0 + doc::AIR, 0.0, 0.0, 0.0, 2.0 + doc::AIR]);
        // 收起来的几步没做成：红叉在前面，后面不再留地方
        let tail = |title: &str, state| doc::Row { title: title.into(), state, ..Default::default() }.tail();
        assert_eq!([tail("", doc::State::Fail), tail("读文件", doc::State::Fail)], [0.0, 23.0]);
    }

    /// 在跑的那行摆在它跑完了会落进对话的地方：前面是话、代码、表格、别的操作、你说的都一样
    #[test]
    fn a_step_lands_where_it_was_running() {
        use crate::brain::{self, Block, Tool};
        let mut fs = crate::fonts::load();
        let done = |id: &str| Block::Tool(Box::new(Tool { id: id.into(), name: "run_shell".into(), brief: "x".into(), status: "完成", result: "好".into(), ..Default::default() }));
        let fold = || Block::Fold("给看的内容".into(), "很长".into());
        // 精简时连着的几步收成一行，完整时一步一行
        let opened = std::collections::HashSet::from(["a".to_string()]);
        let how = brain::How { open: &opened, full: true, asks: Vec::new() };
        let mut end = |chat: &mut Chat| {
            (0..chat.segs.len()).for_each(|i| chat.layout_sync(i, &mut fs, chat.text_w(&chat.segs[i])));
            (0..chat.segs.len()).map(|i| chat.h(i)).sum::<f32>()
        };
        let row = |chat: &Chat| {
            let p = chat.segs.last().unwrap().pieces.last().unwrap();
            assert!(matches!(p.kind, Kind::Row(_)));
            p.h + p.pads().0 + p.pads().1
        };
        let texts = ["", "看了一眼。", "看了一眼。\n\n", "```\nls\n```", "| 甲 | 乙 |\n|---|---|\n| 1 | 2 |", "- 一\n- 二", "## 小标题", "> 引用", "![图](/tmp/a.png)"];
        let before = texts.iter().map(|t| vec![Block::Text(t.to_string())]).chain([vec![], vec![done("b")], vec![done("a")], vec![fold()], vec![Block::Note("已回复到 微信".into())]]);
        for (n, blocks) in before.enumerate() {
            let mut m = brain::Msg::new("m".into(), false, blocks);
            let mut chat = Chat::new();
            chat.width = 800.0;
            chat.push_message(brain::view(&m, &[], true, &how), true);
            let stands = end(&mut chat) + chat.lead(false);
            m.blocks.push(done("z"));
            chat.update_message(0, brain::view(&m, &[], true, &how), true);
            // 落下来的那行后面没有别的：它的顶就是一共多高减去它自己
            let lands = end(&mut chat) - row(&chat);
            assert!((lands - stands).abs() < 0.01, "第 {n} 种：摆在 {stands}，落在 {lands}");
        }
        // 你说的、上一条已经说完的后面：另起一段
        for user in [true, false] {
            let mut chat = Chat::new();
            chat.width = 800.0;
            chat.push_message(MsgView { id: "a".into(), user, lines: vec![Line::Body("说了一句".into())] }, false);
            let stands = end(&mut chat) + chat.lead(!user);
            chat.push_message(brain::view(&brain::Msg::new("m".into(), false, vec![done("z")]), &[], true, &how), true);
            assert!((end(&mut chat) - row(&chat) - stands).abs() < 0.01);
        }
        assert_eq!(Chat::new().lead(true), 0.0);
    }

    #[test]
    fn an_opened_step_is_one_card() {
        let piece = |kind: Kind, y: f32| doc::blank(kind, y, 20.0);
        let of = |open: [bool; 2], pieces: &[Piece]| {
            let mut quads = Vec::new();
            cards(pieces, [10.0, 100.0, 300.0], open, 2.0, [0.0, 0.0, 400.0, 900.0], &mut quads);
            quads.iter().map(|q| (q.rect[1], q.rect[1] + q.rect[3], q.clip[1], q.clip[3], q.line)).collect::<Vec<_>>()
        };
        let row = |joined| Kind::Row(Box::new(doc::Row { joined, open: true, ..Default::default() }));
        // 一张：从头一块的上边到最后一块的下边；点开了的那行自己在上面，不圈
        let two = [piece(Kind::Detail { first: true }, 10.0), piece(Kind::Detail { first: false }, 40.0)];
        assert_eq!(of([false; 2], &two), [(102.0, 168.0, 0.0, 900.0, 1.0)]);
        assert_eq!(of([true, false], &two), [(82.0, 168.0, 102.0, 900.0, 1.0)]);
        assert_eq!(of([false, true], &two), [(102.0, 188.0, 0.0, 168.0, 1.0)]);
        let [a, b] = [10.0, 110.0].map(|y| [piece(row(false), y), piece(row(true), y + 30.0), piece(Kind::Detail { first: false }, y + 60.0)]);
        assert_eq!(of([false; 2], &[a, b].concat()).iter().map(|q| (q.0, q.1)).collect::<Vec<_>>(), [(131.0, 198.0), (231.0, 298.0)]);
        assert!(of([false; 2], &[piece(Kind::Rule, 0.0)]).is_empty());
    }

    /// 最后面放着卡片：到底时整张露出来，往上翻时跟着内容一起往下走
    #[test]
    fn a_card_at_the_end_scrolls_along() {
        let mut fs = crate::fonts::load();
        let shaper = Shaper::new(&fs, || {});
        let mut chat = Chat::new();
        for i in 0..40 {
            chat.push_message(MsgView { id: format!("h{i}"), user: false, lines: vec![Line::Body(format!("第 {i} 条"))] }, false);
        }
        let view = [0.0, 40.0, 700.0, 600.0];
        chat.low = 200.0;
        let mut end = |chat: &mut Chat| {
            let placed = chat.layout(view, &mut fs, &shaper);
            placed.last().filter(|p| p.0 == 39).map(|&(i, y)| y + chat.h(i) + chat.foot)
        };
        assert_eq!(end(&mut chat).map(f32::round), Some(440.0), "卡片正好占最下面 200");
        // 往上翻 120：卡片露着上面 80
        chat.scroll_by(-120.0);
        assert_eq!(end(&mut chat).map(f32::round), Some(560.0));
        // 再往上：看不见了，条数照样铺到最下面
        chat.scroll_by(-400.0);
        assert_eq!(end(&mut chat), None);
        assert!(chat.progress().1 > 600.0);
        // 比窗口还高的：到底时露的是最下面那截
        (chat.low, chat.at_bottom) = (900.0, true);
        assert_eq!(end(&mut chat).map(f32::round), Some(-260.0));
    }

    #[test]
    fn far_segments_give_their_glyphs_back() {
        let mut fs = crate::fonts::load();
        let mut shaper = Shaper::new(&fs, || {});
        let mut chat = Chat::new();
        for i in 0..80 {
            let lines = (0..40).map(|n| Line::Body(format!("第 {i} 条第 {n} 行，说一段不长不短的话，凑够一行多一点点，好让它折一下行再接着往下写。"))).collect();
            chat.push_message(MsgView { id: format!("h{i}"), user: false, lines }, false);
        }
        let mut look = |chat: &mut Chat| {
            let t = Instant::now();
            while t.elapsed().as_secs() < 60 {
                let placed = chat.layout([0.0, 0.0, 700.0, 600.0], &mut fs, &shaper);
                chat.prefetch(&placed, &mut fs, &shaper);
                if chat.waiting.is_empty() && shaper.queued() == 0 {
                    return;
                }
                while let Some(d) = shaper.recv_until(Instant::now() + std::time::Duration::from_millis(5)) {
                    chat.apply(d);
                }
            }
            panic!("一直没排完");
        };
        look(&mut chat);
        let end = chat.segs.len() - 1;
        let shaped = |chat: &Chat, i: usize| chat.segs[i].pieces.iter().flat_map(|p| &p.buffer.lines).any(|l| !matches!(l.layout_opt(), None));
        let (tall, h) = (chat.h(end), |c: &Chat| c.segs.iter().filter(|s| s.st == St::Done).count());
        assert!(chat.at_bottom && shaped(&chat, end));
        // 一路翻到顶：底下的收掉了，高度没变
        for i in (0..end).rev() {
            (chat.anchor, chat.off, chat.at_bottom) = (i, 0.0, false);
            look(&mut chat);
            assert!(h(&chat) < 60, "留着 {} 段", h(&chat));
        }
        assert!(chat.segs[end].st == St::Fresh && !shaped(&chat, end) && chat.h(end) == tall);
        // 再翻回来：重新排好，还是那么高
        chat.at_bottom = true;
        look(&mut chat);
        assert!(chat.segs[end].st == St::Done && shaped(&chat, end) && chat.h(end) == tall);
    }

    #[test]
    fn finding_stays_put_while_things_change() {
        let view = |i: usize| MsgView { id: format!("h{i}"), user: false, lines: (0..200).map(|n| Line::Body(format!("第 {i} 条第 {n} 行{}", if n == 150 { " Wgpu wgpu" } else { "" }))).collect() };
        let mut chat = Chat::new();
        (2..5).for_each(|i| chat.push_message(view(i), false));
        // 贴着底：要最后一处；上一处、下一处绕着走
        chat.find("WGPU");
        assert_eq!((chat.found.len(), chat.at_found(), chat.reveal), (6, Some(5), true));
        chat.seek(1);
        assert_eq!(chat.at_found(), Some(0));
        chat.seek(1);
        chat.reveal = false;
        // 前面补了两条、后面又写了一条：还在原来那一处，不滚
        chat.prepend_messages((0..2).map(view).collect());
        chat.push_message(view(5), false);
        assert!(chat.edited);
        chat.find("WGPU");
        assert_eq!((chat.found.len(), chat.at_found(), chat.reveal), (12, Some(5), false));
        // 不在底下：从看着的地方往后
        let last = chat.segs.len() - 1;
        (chat.anchor, chat.at_bottom) = (last, false);
        chat.find("");
        assert_eq!((chat.found.len(), chat.at_found()), (0, None));
        chat.find("第 5 条第 199 行");
        assert_eq!(chat.at_found(), Some(0));
        chat.find("没有的");
        assert_eq!(chat.at_found(), None);
    }

    /// 挨着的几张图放得下就并排，放不下换行；一张的、声音视频的各占一行，点得到
    #[test]
    fn pictures_stand_side_by_side() {
        let mut fs = FontSystem::new();
        let mut chat = Chat::new();
        (chat.width, chat.clip) = (800.0, [0.0, 0.0, 800.0, 2000.0]);
        let picture = |n: usize| Line::Picture { path: format!("{n}.png"), alt: String::new() };
        let lines = vec![picture(0), Line::File("1.png".into()), picture(2), picture(3), Line::Media("说.mp3".into()), Line::Media("片.mp4".into()), picture(4), picture(5), Line::File("念.wav".into()), Line::Body("好了".into())];
        chat.push_message(MsgView { id: "h1".into(), user: false, lines }, false);
        chat.layout_sync(0, &mut fs, 800.0);
        chat.shown = vec![(0, 0.0, 0.0)];
        let at: Vec<_> = chat.areas().into_iter().filter(|a| !matches!(a.1, Target::Toggle(_))).collect();
        let (step, across) = (doc::PIC_W + 8.0, 3);
        for (n, (r, target)) in at[..4].iter().enumerate() {
            assert_eq!((target, r[0], r[2]), (&Target::Picture(format!("{n}.png")), (n % across) as f32 * step, doc::PIC_W));
            assert_eq!(r[1] == at[0].0[1], n < across, "{at:?}");
        }
        for (i, name) in [(4, "说.mp3"), (5, "片.mp4")] {
            let (wide, high) = player::size(name);
            assert_eq!((&at[i].1, at[i].0[0], at[i].0[2], at[i].0[3]), (&Target::Media(name.into()), 0.0, wide, high));
        }
        assert!(at[3..7].windows(2).all(|two| two[1].0[1] >= two[0].0[1] + two[0].0[3]) && at[6].0[0] == 0.0, "{at:?}");
        // 隔着别的：另起一排
        assert_eq!((at[7].0[0], at[7].0[1]), (step, at[6].0[1]));
        // 附件里的声音一样能放
        assert_eq!(at[8].1, Target::Media("念.wav".into()));
        // 窄了：一张一行，声音的跟着窄
        chat.layout_sync(0, &mut fs, 300.0);
        let at: Vec<_> = chat.areas().into_iter().filter(|a| !matches!(a.1, Target::Toggle(_))).collect();
        assert!(at.windows(2).all(|two| two[0].0[1] < two[1].0[1]) && at.iter().all(|a| a.0[0] == 0.0 && a.0[2] <= 300.0), "{at:?}");
    }

    #[test]
    fn what_can_be_pressed() {
        let mut fs = FontSystem::new();
        let mut chat = Chat::new();
        (chat.width, chat.clip) = (800.0, [0.0, 0.0, 800.0, 600.0]);
        let head = |open| Line::Row(Box::new(doc::Row { key: "t1".into(), title: "run_shell".into(), open, ..Default::default() }));
        let body = || ["见 [说明](https://a.example/x)", "", "```rust", "fn main() {}", "```"].map(|l| Line::Body(l.into()));
        chat.push_message(MsgView { id: "h1".into(), user: false, lines: [vec![head(false)], body().into()].concat() }, false);
        chat.layout_sync(0, &mut fs, 700.0);
        chat.shown = vec![(0, 10.0, 20.0)];
        let areas = chat.areas();
        // 那行只有字那么宽，图标和正文左边对齐
        assert!(areas[0].0[0] == 10.0 - 6.0 && areas[0].0[2] < 200.0 && chat.segs[0].pieces[0].x == doc::ROW_TEXT, "{areas:?}");
        let link = Target::Link("https://a.example/x".into());
        assert!(matches!(&areas[..], [(_, Target::Toggle(k)), (_, l), (_, Target::CopyCode(0, _))] if k == "t1" && *l == link), "{areas:?}");
        for (r, t) in &areas {
            assert_eq!(chat.target(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0).as_ref(), Some(t));
        }
        // 有字的地方才是写字的光标：这一行字后面空着的、最底下空着的都不算
        let [x, y, w, h] = areas[1].0;
        let mid = y + h / 2.0;
        assert_eq!([(x + w / 2.0, mid), (x - 8.0, mid), (x + w + 40.0, mid), (x + w / 2.0, 590.0)].map(|(x, y)| chat.on_words(x, y)), [true, true, false, false]);
        // 居中的按钮：点得中的就是看得见的那一块
        chat.push_message(MsgView { id: "h2".into(), user: false, lines: vec![Line::Middle("旁边的人说：跑一遍".into(), false), Line::Press("是我说的".into(), "mine:n1".into())] }, false);
        let seg = chat.segs.len() - 1;
        chat.layout_sync(seg, &mut fs, 700.0);
        chat.shown = vec![(seg, 10.0, 20.0)];
        let own = chat.areas();
        let [x, y, w, h] = own[0].0;
        assert!(own.len() == 1 && own[0].1 == Target::Toggle("mine:n1".into()) && w > 40.0 && w < 120.0 && h == 28.0 && ((x + w / 2.0) - (10.0 + 350.0)).abs() < 20.0, "{own:?}");
        assert!(chat.target(20.0, y + h / 2.0).is_none());
        chat.truncate_messages(1);
        chat.shown = vec![(0, 10.0, 20.0)];
        // 展开以后还认得出是同一个
        let marks: Vec<_> = areas.iter().map(|a| chat.mark(&a.1)).collect();
        chat.update_message(0, MsgView { id: "h1".into(), user: false, lines: [vec![head(true), Line::Note("展开的".into())], body().into()].concat() }, false);
        chat.layout_sync(0, &mut fs, 700.0);
        chat.shown = vec![(0, 10.0, 20.0)];
        assert_eq!(chat.areas().iter().map(|a| chat.mark(&a.1)).collect::<Vec<_>>(), marks);
        // 滚出去的不算
        chat.shown = vec![(0, 10.0, -900.0)];
        assert!(chat.areas().is_empty());
        // 能展开的那行里提到了会话：点名字过去，点别处展开
        let line = |text: &str| Line::Row(Box::new(doc::Row { key: "t2".into(), text: text.into(), ..Default::default() }));
        chat.update_message(0, MsgView { id: "h1".into(), user: false, lines: vec![line("开会话「小的」（1a2b3c4d） · 完成"), Line::Body("问问会话「乙」（00000000）".into())] }, false);
        chat.layout_sync(0, &mut fs, 700.0);
        chat.shown = vec![(0, 10.0, 20.0)];
        let areas = chat.areas();
        assert_eq!(areas.iter().map(|a| a.1.clone()).collect::<Vec<_>>(), [Target::Link("session:1a2b3c4d".into()), Target::Toggle("t2".into()), Target::Link("session:00000000".into())]);
        let ([x, y, w, h], row) = (areas[0].0, areas[1].0);
        assert_eq!(chat.target(x + w / 2.0, y + h / 2.0).as_ref(), Some(&areas[0].1));
        assert_eq!(chat.target(row[0] + row[2] - 4.0, y + h / 2.0).as_ref(), Some(&areas[1].1));
    }

    #[test]
    fn prepending_keeps_the_place() {
        let view = |i: usize| MsgView { id: format!("h{i}"), user: i % 2 == 0, lines: (0..200).map(|n| Line::Body(format!("第 {i} 条第 {n} 行，凑些字让它分成几段"))).collect() };
        let mut whole = Chat::new();
        (0..8).for_each(|i| whole.push_message(view(i), false));
        let mut chat = Chat::new();
        (4..8).for_each(|i| chat.push_message(view(i), false));
        chat.at_bottom = false;
        (chat.anchor, chat.off) = (3, 17.0);
        assert!(!chat.near_top(10.0));
        let (key, below) = (chat.segs[3].key, chat.progress().1);
        chat.prepend_messages((0..4).map(view).collect());
        assert_eq!((chat.segs[chat.anchor].key, chat.off), (key, 17.0));
        assert!(chat.progress().1 > below * 1.5);
        let shape = |c: &Chat| c.msgs.iter().map(|m| (m.id.clone(), m.seg0, m.nseg)).collect::<Vec<_>>();
        assert_eq!(shape(&chat), shape(&whole));
        let keys: std::collections::HashSet<_> = chat.segs.iter().map(|s| s.key).collect();
        assert_eq!(keys.len(), chat.segs.len(), "编号不能重");
        // 之后还能照常改最后一条
        chat.update_message(7, MsgView { lines: vec![Line::Body("换了".into())], ..view(7) }, true);
        assert_eq!(chat.msgs[7].nseg, 1);
    }
}
