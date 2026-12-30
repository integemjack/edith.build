//! 一条消息的行 → 要排的「块」（Piece）。Markdown 按行认（标题、列表、引用、代码、表格、横线），行内认粗体、斜体、代码、删除线、链接。
//! 一块 = 一个文字缓冲 + 在这一段里的横向位置；同一行里可以有几块（列表的符号和正文、表格的一格格）。
//! 不管画在哪、段怎么切成屏上的位置（chat.rs）。自己写而不用 Markdown 库：流式时要能从中间某一行接着认，
//! 汉字旁边的 ** 也要认（CommonMark 的规则认不出「**“引号”**后面」这种）。

use std::sync::Arc;

use crate::icon::Icon;
use crate::look;
use crate::math::{self, Formula, Placed};
use crate::player;
use crate::code::{self, Hl, Tok};
use cosmic_text::{Align, Attrs, AttrsList, Buffer, BufferLine, Color, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, LineEnding, Metrics, Shaping, Style as FontStyle, Weight, Wrap};

pub const FONT: f32 = 15.0;
pub const LINE: f32 = 24.0;
const MONO_FONT: f32 = 13.0;
const MONO_LINE: f32 = 20.0;
const SMALL: f32 = 13.0;
pub const SMALL_LINE: f32 = 22.0;
/// 列表、引用往里缩一层
const INDENT: f32 = 24.0;
const CODE_PAD: f32 = 14.0;
pub const CODE_HEAD: f32 = 30.0;
const CODE_FOOT: f32 = 10.0;
const CELL_PAD: f32 = 10.0;
const CELL_GAP: f32 = 6.0;


/// 字形上的记号：低 16 位是第几个链接（1 起），再往上是行内代码、删除线
pub const META_CODE: usize = 1 << 16;
pub const META_STRIKE: usize = 1 << 17;
pub const META_LINK: usize = 0xFFFF;
/// 公式占的位；再往上是这一块里的第几个
pub const META_MATH: usize = 1 << 18;
const MATH_AT: u32 = 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Plain,
    Mono,
    Add,
    Del,
}

/// 消息的一行（源头）
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Line {
    /// Markdown
    Body(String),
    /// 能展开的一行（工具、思考、收起来的几步）
    Row(Box<Row>),
    /// 展开的内容
    Detail { text: String, tone: Tone },
    Note(String),
    /// 气泡上面靠右的一行：谁说的、什么时候
    Cap(String),
    /// 居中的一行；true 是两边带线的（哪一天）
    Middle(String, bool),
    /// 居中的一个按钮：写什么、点了是哪件事
    Press(String, String),
    /// 用户的话带的附件（路径）
    File(String),
    /// 回答里单独一行的图（大脑那台上的路径、说明）
    Picture { path: String, alt: String },
    /// 能放的声音、视频（大脑那台上的路径）
    Media(String),
}

/// 一次操作的那行：图标、加粗的名字、说明（放不下的省略），后面跟着改了几行、怎么样了、几步、›。和正文左边对齐，字多宽就多宽，不画底
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// 点了切换它
    pub key: String,
    pub icon: Icon,
    pub title: String,
    pub text: String,
    pub lines: Option<(u64, u64)>,
    pub state: State,
    /// 收起来的几步：「3 步」，还在做的是「+2」
    pub count: String,
    pub open: bool,
    /// 几步收在一起、点开了的：在下面那个框里
    pub joined: bool,
    /// 点了到卡片里看，不在这里展开
    pub leads: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// 做完了、没什么要说的
    #[default]
    Quiet,
    /// 还在跑：写在最下面「正在处理」那里（doing.rs），图标是立体的环
    Going,
    Queued,
    /// 等你：点头、回答、填密钥
    Asks(&'static str),
    Done,
    Fail,
    Denied,
    Stopped,
}

impl Row {
    /// 名字和说明写成一行
    pub fn words(&self) -> String {
        [&self.title, &self.text].map(String::as_str).into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("  ")
    }

    /// 念出来的（读屏软件）
    pub fn says(&self) -> String {
        let state = match self.state {
            State::Quiet => "",
            State::Going => " · 在跑",
            // 等额度、等网、等服务的，说明里已经写着
            State::Queued if crate::usage::waits(&self.text) => "",
            State::Queued => " · 排队中",
            State::Asks(what) => return format!("{} · {what}", self.words()),
            State::Done => " · 完成",
            State::Fail => " · 失败",
            State::Denied => " · 没批准",
            State::Stopped => " · 已停止",
        };
        self.words() + state
    }

    /// 字后面跟着的那些占多宽
    pub fn tail(&self) -> f32 {
        let state = match self.state {
            State::Quiet | State::Going => 0.0,
            // 收起来的几步：前面已经是红叉了
            State::Fail if self.title.is_empty() => 0.0,
            State::Asks(what) => measure(what, 12.0, false) + 10.0,
            State::Denied => 46.0,
            _ => 23.0,
        };
        let changed = self.lines.map_or(0.0, |(a, r)| [a, r].into_iter().filter(|n| *n > 0).map(|n| measure(&n.to_string(), 11.0, false) + 22.0).sum::<f32>());
        let count = if self.count.is_empty() { 0.0 } else { measure(&self.count, 11.5, false) + 10.0 };
        state + changed + count + if self.key.is_empty() { 0.0 } else { 20.0 }
    }
}

/// 那行的字从哪开始（前面是图标，图标和正文左边对齐）、字上下留多少；点开的在下面的框里，离框多远
pub const ROW_TEXT: f32 = 24.0;
pub const ROW_V: f32 = 5.0;
pub const BOX: f32 = 12.0;
/// 框的头尾是一行操作的，上下再空一点
pub const AIR: f32 = 4.0;
/// 一行操作离上一行多远；空行（半行高）
const ROW_GAP: f32 = 2.0;
const BLANK: f32 = 10.0;

/// 气泡里的字离边多远；上面那行标注离气泡里的字多远
pub const BUBBLE_PAD: [f32; 2] = [14.0, 9.0];
const CAP_GAP: f32 = BUBBLE_PAD[1] + 3.0;

/// 附件那行的键（Piece::action）
pub const FILE: &str = "file:";
/// 按钮点的是「这句是我说的」：后面跟着是哪一条
pub const MINE: &str = "mine:";

/// 一行之后还在什么里面
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Ctx {
    #[default]
    None,
    /// 代码块：围栏的字符、长度、缩进、在几层引用里
    Code { fence: char, len: usize, indent: usize, quote: u8, hl: Hl },
    /// 表格从哪一行开始
    Table(usize),
    /// 独立成段的公式，到哪一行为止（画在头一行）
    Math(usize),
}

pub struct Table {
    aligns: Vec<Option<Align>>,
    natural: Vec<f32>,
}

impl Table {
    /// 这个宽度下每一列的 (x, 文字宽)：放得下就按内容，放不下窄的列保住、宽的列分剩下的
    fn columns(&self, w: f32) -> Vec<(f32, f32)> {
        let n = self.natural.len().max(1);
        let avail = (w - CELL_PAD * 2.0 * n as f32).max(24.0 * n as f32);
        let mut widths = self.natural.clone();
        if widths.iter().sum::<f32>() > avail {
            let (mut left, mut wide) = (avail, (0..n).collect::<Vec<_>>());
            loop {
                let fair = left / wide.len() as f32;
                let (fits, rest): (Vec<usize>, Vec<usize>) = wide.iter().partition(|i| self.natural[**i] <= fair);
                if fits.is_empty() || rest.is_empty() {
                    // 都比平均宽：按内容多少分，至少给平均的六成
                    let base = fair * 0.6;
                    let extra = left - base * wide.len() as f32;
                    let want: f32 = wide.iter().map(|i| self.natural[*i].min(left)).sum();
                    for &i in &wide {
                        widths[i] = base + extra * self.natural[i].min(left) / want.max(1.0);
                    }
                    break;
                }
                left -= fits.iter().map(|i| self.natural[*i]).sum::<f32>();
                wide = rest;
            }
        }
        let mut x = 0.0;
        widths
            .into_iter()
            .map(|cw| {
                let at = (x + CELL_PAD, cw);
                x += cw + CELL_PAD * 2.0;
                at
            })
            .collect()
    }

    fn total(&self, w: f32) -> f32 {
        self.columns(w).last().map(|(x, cw)| x + cw + CELL_PAD).unwrap_or(0.0)
    }
}

#[derive(Clone)]
pub enum Kind {
    Flow { indent: f32 },
    Marker { indent: f32, width: f32 },
    Code { indent: f32, first: bool, last: bool, lang: String },
    Cell { col: usize, header: bool, table: Arc<Table> },
    Rule,
    /// 独立成段的公式
    Math { indent: f32 },
    /// 图（路径），下面接着名字那行；挨着的几张放得下就并排（tile）
    Picture { path: String, tile: bool },
    /// 能放的声音、视频
    Media(String),
    /// 一次操作的那行
    Row(Box<Row>),
    /// 那行点开了，下面框里的内容；first：框从这里开始
    Detail { first: bool },
    /// 气泡上面的标注
    Cap,
    /// 居中的一行，两边带不带线
    Middle(bool),
    /// 居中的一个按钮
    Press,
}

/// 图在对话里占多大（不等读到就定好，读到了不会把下面的顶开）
pub const PIC_W: f32 = 240.0;
pub const PIC_H: f32 = 150.0;
const PIC_GAP: f32 = 8.0;

/// 一块。x / y / w / h 是排好以后在段里的位置（w 是文字能用的宽度，不是实际宽度）
#[derive(Clone)]
pub struct Piece {
    pub buffer: Buffer,
    pub kind: Kind,
    /// 另起一行（同一行的几块共用 y，行高取最高的）
    new_row: bool,
    gap: f32,
    pub quote: u8,
    pub links: Vec<String>,
    /// 点了切换展开
    pub action: Option<String>,
    /// 有行内代码、删除线、链接：画的时候要按字形找
    pub marks: bool,
    formulas: Vec<Arc<Formula>>,
    /// 公式画在哪（排好以后才有）
    pub maths: Vec<Placed>,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub line_w: f32,
}

/// 空的一块，在哪、多高（测试用）
#[cfg(test)]
pub fn blank(kind: Kind, y: f32, h: f32) -> Piece {
    let buffer = Buffer::new_empty(Metrics::new(14.0, 20.0));
    Piece { buffer, kind, new_row: true, gap: 0.0, quote: 0, links: Vec::new(), action: None, marks: false, formulas: Vec::new(), maths: Vec::new(), x: 0.0, y, w: 0.0, h, line_w: 0.0 }
}

impl Piece {
    fn frame(&self, w: f32) -> (f32, f32) {
        let q = self.quote as f32 * 16.0;
        let (x, pw) = match &self.kind {
            Kind::Flow { indent } | Kind::Math { indent } => (q + indent, w - q - indent),
            Kind::Picture { tile: true, .. } => (q, PIC_W.min(w - q)),
            Kind::Picture { .. } | Kind::Media(_) => (q, w - q),
            Kind::Marker { indent, width } => (q + indent, *width),
            Kind::Code { indent, .. } => (q + indent + CODE_PAD, w - q - indent - CODE_PAD * 2.0),
            Kind::Cell { col, table, .. } => {
                let (x, cw) = table.columns(w - q).get(*col).copied().unwrap_or((0.0, 40.0));
                (q + x, cw + 1.0)
            }
            Kind::Rule | Kind::Cap | Kind::Middle(_) | Kind::Press => (q, w - q),
            Kind::Row(row) => {
                let pad = if row.joined { BOX } else { 0.0 };
                (pad + ROW_TEXT, w - pad * 2.0 - ROW_TEXT - row.tail())
            }
            Kind::Detail { .. } => (BOX, w - BOX * 2.0),
        };
        (x, pw.max(40.0))
    }

    pub fn pads(&self) -> (f32, f32) {
        match &self.kind {
            Kind::Code { first, last, .. } => (if *first { CODE_HEAD } else { 0.0 }, if *last { CODE_FOOT } else { 0.0 }),
            Kind::Cell { .. } => (CELL_GAP, CELL_GAP),
            Kind::Picture { .. } => (PIC_H + 10.0, 2.0),
            Kind::Media(path) => (player::size(path).1 + 6.0, 0.0),
            Kind::Row(_) => (ROW_V, ROW_V),
            Kind::Detail { first } => (if *first { 8.0 } else { 2.0 }, 8.0),
            Kind::Cap => (0.0, CAP_GAP),
            Kind::Press => (10.0, 6.0),
            _ => (0.0, 0.0),
        }
    }

    /// 代码、表格的底有多宽（画底板用）
    pub fn panel(&self, w: f32) -> (f32, f32) {
        let q = self.quote as f32 * 16.0;
        match &self.kind {
            Kind::Code { indent, .. } => (q + indent, w - q - indent),
            Kind::Cell { table, .. } => (q, table.total(w - q)),
            Kind::Row(_) => (0.0, w),
            Kind::Press => (self.x + (self.w - self.line_w) / 2.0 - 12.0, self.line_w + 24.0),
            _ => (self.x, self.w),
        }
    }

    /// 在点开的那个框里吗（收在一起的几步、里面的内容）；点了的那行自己在框上面
    pub fn boxed(&self) -> bool {
        matches!(&self.kind, Kind::Detail { .. }) || matches!(&self.kind, Kind::Row(row) if row.joined)
    }

    /// 占满整行宽的（代码、表格、横线、能展开的行）：气泡里有它就不缩
    pub fn wide(&self) -> bool {
        matches!(self.kind, Kind::Code { .. } | Kind::Cell { .. } | Kind::Rule)
    }

    pub fn starts_row(&self) -> bool {
        self.new_row
    }

    /// 一行里 a..b 那几个字；公式换回 LaTeX
    pub fn plain(&self, line: usize, range: std::ops::Range<usize>) -> String {
        let l = &self.buffer.lines[line];
        let text = l.text().get(range.clone()).unwrap_or("");
        if self.formulas.is_empty() {
            return text.to_string();
        }
        let one = |(i, c): (usize, char)| {
            let meta = l.attrs_list().get_span(range.start + i).metadata;
            let formula = self.formulas.get(meta >> MATH_AT).filter(|_| meta & META_MATH != 0);
            formula.map_or(c.to_string(), |f| f.source())
        };
        text.char_indices().map(one).collect()
    }

    pub fn text(&self) -> String {
        self.buffer.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n")
    }
}

/// 收掉排好的字形，只留文字。换成新的行：`reset_shaping` 只是标成不用了，占的地方还留着
pub fn forget(p: &mut Piece) {
    for l in &mut p.buffer.lines {
        let mut new = BufferLine::new(l.text(), l.ending(), l.attrs_list().clone(), Shaping::Advanced);
        new.set_align(l.align());
        *l = new;
    }
    p.maths = Vec::new();
}

/// 把一段的几块排好：返回（高，最右）
pub fn layout(pieces: &mut [Piece], w: f32, fs: &mut FontSystem) -> (f32, f32) {
    // side：上一张图的右边（后面还能并排的）
    let (mut y, mut row_h, mut right, mut side) = (0f32, 0f32, 0f32, 0f32);
    for p in pieces.iter_mut() {
        let (mut x, pw) = p.frame(w);
        let tile = matches!(p.kind, Kind::Picture { tile: true, .. });
        let beside = tile && side > 0.0 && side + PIC_GAP + PIC_W <= w;
        if beside {
            x = side + PIC_GAP;
        }
        side = if tile { x + PIC_W } else { 0.0 };
        p.buffer.set_size(Some(pw), None);
        crate::chat::mark_dirty(&mut p.buffer);
        p.buffer.shape_until_scroll(fs, false);
        let (mut h, mut mw) = (0f32, 0f32);
        p.maths.clear();
        for r in p.buffer.layout_runs() {
            h = r.line_top + r.line_height;
            mw = mw.max(r.line_w);
            for g in r.glyphs.iter().filter(|g| g.metadata & META_MATH != 0) {
                let Some(formula) = p.formulas.get(g.metadata >> MATH_AT).cloned() else { continue };
                // 比这一栏还宽的缩小一点放下
                let em = Formula::em(g.font_size).min(pw / formula.w());
                let x = (g.x + (g.w - formula.w() * em) / 2.0).max(0.0);
                p.maths.push(Placed { x, y: r.line_y - formula.above() * em, em, formula });
            }
        }
        match p.kind {
            Kind::Picture { .. } => mw = mw.max(PIC_W),
            Kind::Media(ref path) => mw = player::size(path).0.min(pw),
            _ => {}
        }
        let (top, bottom) = p.pads();
        if p.new_row && !beside {
            y += row_h + p.gap;
            row_h = 0.0;
        }
        (p.x, p.w, p.h, p.line_w) = (x, pw, h, mw);
        p.y = y + top;
        row_h = row_h.max(top + h + bottom);
        if !matches!(p.kind, Kind::Cap) {
            right = right.max(if p.wide() { w } else { x + mw });
        }
    }
    // 气泡上面那行：和气泡的右边对齐
    if let Some(cap) = pieces.first_mut().filter(|p| matches!(p.kind, Kind::Cap)) {
        cap.x = right + BUBBLE_PAD[0] - cap.line_w;
    }
    (y + row_h, right)
}

/// 还没排的估个高度
pub fn estimate(pieces: &[Piece], w: f32) -> f32 {
    let (mut y, mut row_h) = (0f32, 0f32);
    for p in pieces {
        let (_, pw) = p.frame(w);
        let mut h = 0.0;
        for l in &p.buffer.lines {
            let m = l.attrs_list().defaults().metrics_opt.map(Metrics::from).unwrap_or(Metrics::new(FONT, LINE));
            let rows = if matches!(p.kind, Kind::Row(_)) { 1.0 } else { (measure(l.text(), m.font_size, false) / pw).ceil().max(1.0) };
            h += rows * m.line_height;
        }
        let (top, bottom) = p.pads();
        if p.new_row {
            y += row_h + p.gap;
            row_h = 0.0;
        }
        row_h = row_h.max(top + h + bottom);
    }
    y + row_h
}

/// 汉字、全角标点：一个字宽
pub fn is_wide(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7a3}' | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff00}'..='\u{ffe6}' | '\u{20000}'..)
}

/// 不排版粗算宽度：汉字一个字宽，字母数字按常见的宽度
fn measure(text: &str, size: f32, mono: bool) -> f32 {
    let em: f32 = text
        .chars()
        .map(|c| match c {
            _ if mono && c.is_ascii() => 0.602,
            'i' | 'j' | 'l' | '.' | ',' | '\'' | '|' | ':' | ';' | '!' | ' ' | 'I' | '(' | ')' | '[' | ']' => 0.34,
            'm' | 'w' | 'M' | 'W' | '@' | '%' => 0.92,
            'A'..='Z' => 0.7,
            _ if c.is_ascii() => 0.6,
            '\u{80}'..='\u{2ff}' => 0.62,
            _ => 1.0,
        })
        .sum();
    em * size
}

// ---------------- 行内 ----------------

#[derive(Clone, Copy, Default, PartialEq)]
struct Mark {
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
    link: usize,
    /// 第几个公式（1 起）
    math: usize,
}

struct Inline {
    text: String,
    spans: Vec<(usize, usize, Mark)>,
    links: Vec<String>,
    maths: Vec<Arc<Formula>>,
}

fn inline(src: &str) -> Inline {
    let mut out = Inline { text: String::with_capacity(src.len()), spans: Vec::new(), links: Vec::new(), maths: Vec::new() };
    parse(src, Mark::default(), &mut out, 0);
    out
}

fn emit(text: &str, mark: Mark, out: &mut Inline) {
    if text.is_empty() {
        return;
    }
    let a = out.text.len();
    out.text.push_str(text);
    let b = out.text.len();
    match out.spans.last_mut() {
        Some(last) if last.1 == a && last.2 == mark => last.1 = b,
        _ => out.spans.push((a, b, mark)),
    }
}

fn parse(src: &str, mark: Mark, out: &mut Inline, depth: usize) {
    let mut plain = 0; // 还没吐出去的普通字从哪开始
    let mut i = 0;
    while i < src.len() {
        let rest = &src[i..];
        let c = rest.chars().next().unwrap();
        // 认出一个就先把前面的普通字吐掉；(吃掉几个字节)
        if matches!(c, '$' | '\\')
            && let Some((latex, display, len)) = math::inline_at(rest, src[..i].chars().next_back())
            && let Some(f) = math::formula(latex, display)
        {
            emit(&src[plain..i], mark, out);
            out.maths.push(f);
            emit(math::PLACE, Mark { math: out.maths.len(), ..mark }, out);
            i += len;
            plain = i;
            continue;
        }
        let eaten = match c {
            '\\' => rest[1..].chars().next().filter(char::is_ascii_punctuation).map(|e| {
                emit(&src[plain..i], mark, out);
                emit(&rest[1..1 + e.len_utf8()], mark, out);
                1 + e.len_utf8()
            }),
            '`' => {
                let ticks = rest.chars().take_while(|c| *c == '`').count();
                let fence = &rest[..ticks];
                rest[ticks..].find(fence).map(|end| {
                    emit(&src[plain..i], mark, out);
                    let code = &rest[ticks..ticks + end];
                    let code = if code.trim().is_empty() { code } else { code.strip_prefix(' ').and_then(|c| c.strip_suffix(' ')).unwrap_or(code) };
                    emit(code, Mark { code: true, ..mark }, out);
                    ticks * 2 + end
                })
            }
            '*' | '_' | '~' if depth < 6 => delimited(src, i, mark).map(|(open, close, inner)| {
                emit(&src[plain..i], mark, out);
                parse(&rest[open..close], inner, out, depth + 1);
                close + open
            }),
            '[' | '!' if mark.link == 0 => link(rest).map(|(text, url, len)| {
                emit(&src[plain..i], mark, out);
                out.links.push(url.to_string());
                let inner = Mark { link: out.links.len(), ..mark };
                if text.is_empty() { emit(url, inner, out) } else { parse(text, inner, out, depth + 1) }
                len
            }),
            // 提到的一段会话：不写编号，点了过去
            '会' if mark.link == 0 => crate::kin::mention(rest).map(|(name, id, len)| {
                emit(&src[plain..i], mark, out);
                out.links.push(format!("{}{id}", crate::kin::GOTO));
                emit(crate::kin::WORD, mark, out);
                emit(&name[crate::kin::WORD.len()..], Mark { link: out.links.len(), ..mark }, out);
                len
            }),
            '<' if mark.link == 0 && (rest.starts_with("<http://") || rest.starts_with("<https://")) => rest.find('>').map(|end| {
                emit(&src[plain..i], mark, out);
                out.links.push(rest[1..end].to_string());
                emit(&rest[1..end], Mark { link: out.links.len(), ..mark }, out);
                end + 1
            }),
            'h' if mark.link == 0 && (rest.starts_with("http://") || rest.starts_with("https://")) => {
                let end = rest.find(|c: char| c.is_whitespace() || !c.is_ascii() || "<>\"`|".contains(c)).unwrap_or(rest.len());
                let mut url = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_', '~', '\'']);
                while url.ends_with(')') && url.matches(')').count() > url.matches('(').count() {
                    url = &url[..url.len() - 1];
                }
                (url.len() > 8).then(|| {
                    emit(&src[plain..i], mark, out);
                    out.links.push(url.to_string());
                    emit(url, Mark { link: out.links.len(), ..mark }, out);
                    url.len()
                })
            }
            _ => None,
        };
        match eaten {
            Some(n) => {
                i += n;
                plain = i;
            }
            // 没认出来的一串记号整串当普通字（不然 *** 会从中间再认一次）
            None if matches!(c, '*' | '_' | '~' | '`') => i += rest.chars().take_while(|x| *x == c).count(),
            None => i += c.len_utf8(),
        }
    }
    emit(&src[plain..], mark, out);
}

/// 粗体 / 斜体 / 删除线：（记号多长、里面到哪为止（从 i 起算）、里面的样式）
fn delimited(src: &str, i: usize, mark: Mark) -> Option<(usize, usize, Mark)> {
    let rest = &src[i..];
    let c = rest.chars().next()?;
    let run = rest.chars().take_while(|x| *x == c).count();
    let (n, inner) = match (c, run) {
        ('~', 2) => (2, Mark { strike: true, ..mark }),
        ('~', _) => return None,
        (_, 1) => (1, Mark { italic: true, ..mark }),
        (_, 2) => (2, Mark { bold: true, ..mark }),
        (_, 3) => (3, Mark { bold: true, italic: true, ..mark }),
        _ => return None,
    };
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric());
    // _ 夹在字母里的是名字的一部分（snake_case）；* 后面是空格的是乘号、列表
    if (c == '_' && word(src[..i].chars().next_back())) || rest[n..].chars().next().is_none_or(char::is_whitespace) {
        return None;
    }
    let mut at = n;
    let mut ticks = false;
    while at < rest.len() {
        let ch = rest[at..].chars().next().unwrap();
        if ch == '`' {
            ticks = !ticks;
        }
        if ch == c && !ticks {
            let have = rest[at..].chars().take_while(|x| *x == c).count();
            let before = rest[..at].chars().next_back();
            let after = rest[at + have..].chars().next();
            // 里面套着别的（** 里的 *）：长度对不上的跳过；刚好多出来的（***）从后面数
            let closes = match n {
                1 => have != 2,
                n => have >= n,
            };
            if closes && at > n && before.is_some_and(|b| !b.is_whitespace()) && !(c == '_' && word(after)) {
                return Some((n, at + have - n, inner)).filter(|(_, close, _)| *close > n);
            }
            at += have;
            continue;
        }
        at += ch.len_utf8();
    }
    None
}

/// [字](地址)、![图](地址)：（字、地址、整个多长）
fn link(rest: &str) -> Option<(&str, &str, usize)> {
    let skip = usize::from(rest.starts_with('!'));
    let body = rest[skip..].strip_prefix('[')?;
    let mut depth = 1;
    let close = body.char_indices().find_map(|(k, c)| {
        depth += match c {
            '[' => 1,
            ']' => -1,
            _ => 0,
        };
        (depth == 0).then_some(k)
    })?;
    let after = body[close + 1..].strip_prefix('(')?;
    let mut depth = 1;
    let end = after.char_indices().find_map(|(k, c)| {
        depth += match c {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        (depth == 0).then_some(k)
    })?;
    let url = after[..end].trim();
    let url = url.split_once(" \"").map_or(url, |(url, _)| url).trim_matches(['<', '>']);
    (!url.is_empty()).then_some((&body[..close], url, skip + 1 + close + 2 + end + 1))
}

// ---------------- 按行认 ----------------

fn rgb(c: u32) -> Color {
    let c = crate::look::hex(c);
    Color::rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn sans(size: f32, line: f32, color: u32) -> Attrs<'static> {
    Attrs::new().family(Family::SansSerif).metrics(Metrics::new(size, line)).color(rgb(color))
}

fn mono(size: f32, line: f32, color: u32) -> Attrs<'static> {
    Attrs::new().family(Family::Name(crate::fonts::mono_name())).metrics(Metrics::new(size, line)).color(rgb(color))
}

pub fn color_of(tok: Tok) -> u32 {
    match tok {
        Tok::Keyword => look::VIOLET,
        Tok::Str => look::GREEN,
        Tok::Comment => look::FAINT,
        Tok::Number => look::AMBER,
        Tok::Call => look::ACCENT,
        Tok::Type => look::YELLOW,
        Tok::Name => look::CYAN,
        Tok::Add => look::GREEN,
        Tok::Del => look::RED,
    }
}

/// 一行带样式的字
type Styled = (String, AttrsList, Option<Align>);

/// 公式占位的那个字：看不见，撑成公式那么宽、那么高
fn place(base: &Attrs<'static>, f: &Formula, nth: usize, size: Metrics) -> Attrs<'static> {
    let em = Formula::em(size.font_size);
    // 字的正中比基线高这么多（中文字体都差不多）：上下按离正中远的那边留
    let middle = size.font_size * 0.36;
    let tall = 2.0 * (f.above() * em - middle).max(f.below() * em + middle) + 4.0;
    // 字距按 em 算；占位的字自己一个字宽
    let wide = f.w() * em / size.font_size - 1.0 + 0.1;
    let clear = Color::rgba(0, 0, 0, 0);
    base.clone().metrics(Metrics::new(size.font_size, size.line_height.max(tall))).letter_spacing(wide).color(clear).metadata(META_MATH | nth << MATH_AT)
}

fn styled(src: &str, base: &Attrs<'static>, links: &mut Vec<String>, maths: &mut Vec<Arc<Formula>>) -> (Styled, bool) {
    let parsed = inline(src);
    let mut attrs = AttrsList::new(base);
    let size = base.metrics_opt.map(Metrics::from).unwrap_or(Metrics::new(FONT, LINE));
    let mut marks = false;
    // 写成代码的文件名：点了看那个文件
    let mut files = Vec::new();
    for (a, b, m) in &parsed.spans {
        if *m == Mark::default() {
            continue;
        }
        if let Some(n) = m.math.checked_sub(1) {
            attrs.add_span(*a..*b, &place(base, &parsed.maths[n], maths.len() + n, size));
            continue;
        }
        let mut s = base.clone();
        let mut meta = 0;
        if m.bold {
            s = s.weight(Weight::SEMIBOLD).color(rgb(look::INK));
        }
        if m.italic {
            s = s.style(FontStyle::Italic);
        }
        if m.code {
            let weight = if s.weight == Weight::NORMAL { Weight::NORMAL } else { Weight::BOLD };
            s = s.weight(weight).family(Family::Name(crate::fonts::mono_name())).metrics(Metrics::new(size.font_size * 0.88, size.line_height)).color(rgb(look::SOFT));
            meta |= META_CODE;
        }
        if m.strike {
            s = s.color(rgb(look::DIM));
            meta |= META_STRIKE;
        }
        if m.link > 0 {
            s = s.color(rgb(look::ACCENT));
            meta |= (links.len() + m.link).min(META_LINK);
        } else if m.code && crate::viewer::file_ref(&parsed.text[*a..*b]).is_some() {
            files.push(parsed.text[*a..*b].to_string());
            s = s.color(rgb(look::ACCENT));
            meta |= (links.len() + parsed.links.len() + files.len()).min(META_LINK);
        }
        marks |= meta != 0;
        attrs.add_span(*a..*b, &s.metadata(meta));
    }
    links.extend(parsed.links);
    links.extend(files);
    maths.extend(parsed.maths);
    ((parsed.text, attrs, None), marks)
}

/// 一行列表：（缩进几个空格、符号、正文）
fn list_item(line: &str) -> Option<(usize, String, &str)> {
    let t = line.trim_start();
    let spaces = indent_of(line);
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(bullet) {
            for (open, shown) in [("[ ] ", "☐"), ("[x] ", "☑"), ("[X] ", "☑")] {
                if let Some(rest) = rest.strip_prefix(open) {
                    return Some((spaces, shown.into(), rest));
                }
            }
            return Some((spaces, if spaces >= 2 { "◦" } else { "•" }.into(), rest.trim_start()));
        }
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if (1..=4).contains(&digits) {
        let rest = &t[digits..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((spaces, format!("{}.", &t[..digits]), rest.trim_start()));
        }
    }
    None
}

fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

fn is_rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && ["-", "*", "_"].iter().any(|c| t.trim_matches(c.chars().next().unwrap()).is_empty())
}

fn cells(line: &str) -> Vec<&str> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let mut out = Vec::new();
    let (mut from, mut ticks, mut escaped) = (0, false, false);
    for (i, c) in t.char_indices() {
        match c {
            '`' if !escaped => ticks = !ticks,
            '|' if !escaped && !ticks => {
                out.push(t[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
        escaped = c == '\\' && !escaped;
    }
    if !t[from..].trim().is_empty() {
        out.push(t[from..].trim());
    }
    out
}

fn is_separator(line: &str) -> bool {
    line.contains('|') && line.contains('-') && line.chars().all(|c| "|-: \t".contains(c)) && !cells(line).is_empty()
}

fn body(line: &Line) -> Option<&str> {
    match line {
        Line::Body(t) => Some(t.trim_end_matches('\r')),
        _ => None,
    }
}

/// 内容从第 k 行起变了：要从哪一行重新认（表格前面的行定列宽，新来的分隔行让上一行变成表头）
pub fn restart(lines: &[Line], ctx: &[Ctx], k: usize) -> usize {
    let mut k = k;
    if k > 0 && matches!(ctx.get(k - 1), Some(Ctx::Code { .. })) {
        return k;
    }
    while k > 0 && lines.get(k - 1).and_then(body).is_some_and(|t| t.contains('|')) && !matches!(ctx.get(k - 1), Some(Ctx::Code { .. })) {
        k -= 1;
    }
    // 前面有公式开了头：等到收尾才认得出来（公式里没有空行，往回看到空行为止）
    for j in (k.saturating_sub(MATH_LINES)..k).rev() {
        let Some(t) = lines.get(j).and_then(body).map(|t| t.trim_start_matches(['>', ' '])) else { break };
        if t.is_empty() || matches!(ctx.get(j), Some(Ctx::Code { .. })) {
            break;
        }
        if math::opens(t).is_some() {
            k = j;
        }
    }
    k
}

/// 这一条的最后一行是它，再来一行操作离它多远：说的话下面空一行（同 brain::view），还没有内容的顶着开头
pub fn before_row(last: Option<&Line>) -> f32 {
    match last {
        None => 0.0,
        Some(Line::Body(t)) if !t.trim().is_empty() => BLANK + ROW_GAP,
        Some(Line::Row(row)) if row.joined => ROW_GAP + AIR,
        _ => ROW_GAP,
    }
}

/// 这一行上面就是点开了的那行：框从这里开始
fn heads(lines: &[Line], i: usize) -> bool {
    matches!(i.checked_sub(1).map(|i| &lines[i]), Some(Line::Row(row)) if !row.joined)
}

/// 独立成段的公式最多几行
const MATH_LINES: usize = 80;

/// 边认边攒块；old 是原来这一段的几块，内容没变的行连排好的字形一起拿过来
pub struct Builder<'a> {
    lines: &'a [Line],
    old: std::vec::IntoIter<Piece>,
    pub ctx: Vec<Ctx>,
    pieces: Vec<Piece>,
    draft: Option<Draft>,
    chars: usize,
    cap: usize,
    /// 切好的段：(第一行是哪一行, 几块, 多少字)
    pub segs: Vec<(usize, Vec<Piece>, usize)>,
    seg_line: usize,
}

struct Draft {
    kind: Kind,
    new_row: bool,
    gap: f32,
    quote: u8,
    links: Vec<String>,
    action: Option<String>,
    marks: bool,
    formulas: Vec<Arc<Formula>>,
    lines: Vec<Styled>,
    /// 数过的行数、字数（见 cut）
    counted: (usize, usize),
}

impl<'a> Builder<'a> {
    pub fn new(lines: &'a [Line], cap: usize, old: Vec<Piece>) -> Builder<'a> {
        Builder { lines, old: old.into_iter(), ctx: Vec::new(), pieces: Vec::new(), draft: None, chars: 0, cap, segs: Vec::new(), seg_line: 0 }
    }

    /// 从第 from 行认到完，ctx0 是它前一行之后的状态
    pub fn run(&mut self, from: usize, ctx0: Ctx) {
        self.seg_line = from;
        let mut ctx = ctx0;
        for i in from..self.lines.len() {
            self.cut(i);
            ctx = self.line(i, ctx);
            self.ctx.push(ctx);
        }
        self.finish_piece();
        if !self.pieces.is_empty() || self.segs.is_empty() {
            self.segs.push((self.seg_line, std::mem::take(&mut self.pieces), self.chars));
        }
    }

    /// 够长了就在行边界另起一段
    fn cut(&mut self, line: usize) {
        // 正在接着写的这一块也算上：一段接一段的正文是同一块，只数收了尾的就永远不切
        let open = self.draft.as_mut().map_or(0, |d| {
            d.counted.1 += d.lines[d.counted.0..].iter().map(|l| l.0.chars().count() + 1).sum::<usize>();
            d.counted.0 = d.lines.len();
            d.counted.1
        });
        if self.chars + open <= self.cap {
            return;
        }
        self.finish_piece();
        self.segs.push((self.seg_line, std::mem::take(&mut self.pieces), self.chars));
        self.seg_line = line;
        self.chars = 0;
    }

    fn finish_piece(&mut self) {
        let Some(d) = self.draft.take() else { return };
        let mut buffer = self.old.next().map(|p| p.buffer).unwrap_or_else(|| {
            let mut b = Buffer::new_empty(Metrics::new(FONT, LINE));
            b.lines.clear();
            b
        });
        // 一次操作的那行只有一行，放不下的省略
        let one = matches!(d.kind, Kind::Row(_));
        buffer.set_wrap(if one { Wrap::None } else { Wrap::WordOrGlyph });
        buffer.set_ellipsize(if one { Ellipsize::End(EllipsizeHeightLimit::Lines(1)) } else { Ellipsize::None });
        let n = d.lines.len();
        for (i, (text, attrs, align)) in d.lines.into_iter().enumerate() {
            self.chars += text.chars().count() + 1;
            if buffer.lines.get(i).is_some_and(|l| l.text() == text && *l.attrs_list() == attrs && l.align() == align) {
                continue;
            }
            let mut line = BufferLine::new(text, LineEnding::Lf, attrs, Shaping::Advanced);
            line.set_align(align);
            match buffer.lines.get_mut(i) {
                Some(old) => *old = line,
                None => buffer.lines.push(line),
            }
        }
        buffer.lines.truncate(n);
        self.pieces.push(Piece {
            buffer,
            kind: d.kind,
            new_row: d.new_row,
            gap: if self.pieces.is_empty() && self.segs.is_empty() && self.seg_line == 0 { 0.0 } else { d.gap },
            quote: d.quote,
            links: d.links,
            action: d.action,
            marks: d.marks,
            formulas: d.formulas,
            maths: Vec::new(),
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            line_w: 0.0,
        });
    }

    fn start(&mut self, kind: Kind, gap: f32, quote: u8) -> &mut Draft {
        self.finish_piece();
        self.draft.insert(Draft { kind, new_row: true, gap, quote, links: Vec::new(), action: None, marks: false, formulas: Vec::new(), lines: Vec::new(), counted: (0, 0) })
    }

    /// 接在同样缩进的正文后面；不能接就另起一块
    fn flow(&mut self, indent: f32, quote: u8) -> &mut Draft {
        let same = self.draft.as_ref().is_some_and(|d| matches!(d.kind, Kind::Flow { indent: i } if i == indent) && d.quote == quote && d.action.is_none());
        if !same {
            return self.start(Kind::Flow { indent }, 0.0, quote);
        }
        self.draft.as_mut().unwrap()
    }

    /// 原样的一行，提到的会话能点
    fn plain(d: &mut Draft, src: &str, base: &Attrs<'static>) {
        Self::titled(d, src, base, (0, base));
    }

    /// 前面 strong 个字节是另一种样子的
    fn titled(d: &mut Draft, src: &str, base: &Attrs<'static>, (strong, bold): (usize, &Attrs<'static>)) {
        let (text, found) = crate::kin::mentions(src);
        let mut attrs = AttrsList::new(base);
        if strong > 0 {
            attrs.add_span(0..strong, bold);
        }
        for (at, id) in found {
            d.links.push(format!("{}{id}", crate::kin::GOTO));
            let own = if at.start < strong { bold } else { base };
            attrs.add_span(at, &own.clone().color(rgb(look::ACCENT)).metadata(d.links.len().min(META_LINK)));
        }
        d.lines.push((text, attrs, None));
    }

    fn push(d: &mut Draft, src: &str, base: &Attrs<'static>) {
        let (line, marks) = styled(src, base, &mut d.links, &mut d.formulas);
        d.lines.push(line);
        d.marks |= marks;
    }

    fn line(&mut self, i: usize, ctx: Ctx) -> Ctx {
        let lines = self.lines;
        match &lines[i] {
            Line::Row(row) => {
                let base = sans(SMALL, 18.0, if row.icon == Icon::Warn { look::RED } else { look::DIM });
                let joined = |i: usize| matches!(&lines[i], Line::Row(row) if row.joined);
                let gap = match (i > 0 && joined(i - 1), row.joined) {
                    (false, false) => ROW_GAP,
                    (true, true) => 0.0,
                    (false, true) if !heads(lines, i) => 0.0,
                    // 框的边上
                    _ => ROW_GAP + AIR,
                };
                let d = self.start(Kind::Row(row.clone()), gap, 0);
                d.action = Some(row.key.clone()).filter(|k| !k.is_empty());
                // 名字加粗、深一点
                let name = crate::kin::mentions(&row.title).0.len();
                Self::titled(d, &row.words(), &base, (name, &sans(SMALL, 18.0, look::SOFT).weight(Weight::SEMIBOLD)));
                Ctx::None
            }
            Line::Note(t) => {
                let base = sans(SMALL, SMALL_LINE, look::DIM);
                Self::plain(self.start(Kind::Flow { indent: 0.0 }, 0.0, 0), t, &base);
                Ctx::None
            }
            Line::Cap(t) => {
                let base = sans(12.0, 18.0, look::DIM);
                Self::plain(self.start(Kind::Cap, 0.0, 0), t, &base);
                Ctx::None
            }
            Line::Middle(t, rule) => {
                let base = sans(12.0, 18.0, look::DIM);
                let d = self.start(Kind::Middle(*rule), 0.0, 0);
                Self::plain(d, t, &base);
                d.lines.last_mut().unwrap().2 = Some(Align::Center);
                Ctx::None
            }
            Line::Press(label, key) => {
                let d = self.start(Kind::Press, 0.0, 0);
                d.action = Some(key.clone());
                d.lines.push((label.clone(), AttrsList::new(&sans(12.5, 18.0, look::INK)), Some(Align::Center)));
                Ctx::None
            }
            Line::File(path) => {
                let base = sans(SMALL, SMALL_LINE, look::ACCENT);
                let name = crate::places::leaf(path);
                if player::media(path).is_some() {
                    return self.media(path);
                }
                let kind = if crate::brain::is_image(path) { Kind::Picture { path: path.clone(), tile: self.tiled(i) } } else { Kind::Flow { indent: 0.0 } };
                let d = self.start(kind, 0.0, 0);
                d.action = Some(format!("{FILE}{path}"));
                d.lines.push((format!("附件 · {name}"), AttrsList::new(&base), None));
                Ctx::None
            }
            Line::Picture { path, alt } => {
                let d = self.start(Kind::Picture { path: path.clone(), tile: self.tiled(i) }, 4.0, 0);
                d.action = Some(format!("{FILE}{path}"));
                d.lines.push((alt.clone(), AttrsList::new(&sans(SMALL, SMALL_LINE, look::DIM)), None));
                Ctx::None
            }
            Line::Media(path) => self.media(path),
            Line::Detail { text, tone } => {
                let base = match tone {
                    Tone::Plain => sans(SMALL, SMALL_LINE, look::DIM),
                    Tone::Mono => mono(12.0, 18.0, look::SOFT),
                    Tone::Add => mono(12.0, 18.0, look::GREEN),
                    Tone::Del => mono(12.0, 18.0, look::RED),
                };
                if !matches!(self.draft, Some(Draft { kind: Kind::Detail { .. }, .. })) {
                    let first = heads(lines, i);
                    self.start(Kind::Detail { first }, if first { 2.0 } else { 0.0 }, 0);
                }
                self.draft.as_mut().unwrap().lines.push((text.clone(), AttrsList::new(&base), None));
                Ctx::None
            }
            Line::Body(t) => self.markdown(i, t.trim_end_matches('\r'), ctx),
        }
    }

    /// 挨着的也是图
    fn tiled(&self, i: usize) -> bool {
        let picture = |line: Option<&Line>| match line {
            Some(Line::Picture { .. }) => true,
            Some(Line::File(path)) => crate::brain::is_image(path),
            _ => false,
        };
        picture(self.lines.get(i + 1)) || picture(i.checked_sub(1).and_then(|i| self.lines.get(i)))
    }

    /// 声音、视频：名字、进度在 player.rs 里画，这里只占地方
    fn media(&mut self, path: &str) -> Ctx {
        let d = self.start(Kind::Media(path.to_string()), 0.0, 0);
        d.lines.push((String::new(), AttrsList::new(&sans(4.0, 6.0, look::DIM)), None));
        Ctx::None
    }

    fn markdown(&mut self, i: usize, raw: &'a str, ctx: Ctx) -> Ctx {
        let unquoted = |mut t: &'a str, n: u8| {
            for _ in 0..n {
                t = t.trim_start().strip_prefix('>')?;
                t = t.strip_prefix(' ').unwrap_or(t);
            }
            Some(t)
        };
        // 引用里的代码块：引用完了，代码也就完了
        if let Ctx::Code { fence, len, indent, quote, mut hl } = ctx
            && let Some(raw) = unquoted(raw, quote)
        {
            let t = raw.trim();
            let closing = t.len() >= len && t.chars().all(|c| c == fence);
            let px = level(indent);
            // 段在代码中间切开了：接着画同一块底板
            if !self.draft.as_ref().is_some_and(|d| matches!(d.kind, Kind::Code { .. })) {
                self.start(Kind::Code { indent: px, first: false, last: false, lang: String::new() }, 0.0, quote);
            }
            let ended = closing || self.lines.get(i + 1).and_then(body).and_then(|t| unquoted(t, quote)).is_none();
            let d = self.draft.as_mut().unwrap();
            if !closing {
                let cut = raw.char_indices().take_while(|(k, c)| *k < indent && c.is_whitespace()).count();
                let text = raw[cut..].replace('\t', "    ");
                let mut attrs = AttrsList::new(&mono(MONO_FONT, MONO_LINE, look::SOFT));
                for (range, tok) in code::line(&text, &mut hl) {
                    attrs.add_span(range, &mono(MONO_FONT, MONO_LINE, color_of(tok)));
                }
                d.lines.push((text, attrs, None));
            }
            if ended {
                if let Kind::Code { last, .. } = &mut d.kind {
                    *last = true;
                }
                if d.lines.is_empty() {
                    d.lines.push((String::new(), AttrsList::new(&mono(2.0, 2.0, look::INK)), None));
                }
            }
            return if closing { Ctx::None } else { Ctx::Code { fence, len, indent, quote, hl } };
        }
        // 引用：去掉 > 再认里面的
        let (mut t, mut quote) = (raw, 0u8);
        while let Some(rest) = t.trim_start().strip_prefix('>').filter(|_| quote < 5) {
            t = rest.strip_prefix(' ').unwrap_or(rest);
            quote += 1;
        }
        let trimmed = t.trim_start();
        for fence in ['`', '~'] {
            let len = trimmed.chars().take_while(|c| *c == fence).count();
            if len >= 3 && !trimmed[len..].contains('`') {
                let indent = indent_of(t);
                let lang = trimmed[len..].split_whitespace().next().unwrap_or("").to_string();
                let hl = Hl::new(&lang);
                let open_end = i + 1 == self.lines.len();
                let d = self.start(Kind::Code { indent: level(indent), first: true, last: open_end, lang }, 6.0, quote);
                if open_end {
                    d.lines.push((String::new(), AttrsList::new(&mono(MONO_FONT, MONO_LINE, look::INK)), None));
                }
                return Ctx::Code { fence, len, indent, quote, hl };
            }
        }
        // 独立成段的公式：头一行就看到收尾，排好；没收尾（还在写）、看不懂的照普通的字
        if let Ctx::Math(end) = ctx {
            return if i < end { ctx } else { Ctx::None };
        }
        if let Some((close, skip)) = math::opens(trimmed) {
            let mut latex = String::new();
            let end = (i..self.lines.len().min(i + MATH_LINES)).find_map(|j| {
                let t = if j == i { &trimmed[skip..] } else { unquoted(body(&self.lines[j])?, quote).unwrap_or("") };
                if let Some(last) = math::closes(t, &close) {
                    latex.push_str(last);
                    return Some(Some(j));
                }
                latex.push_str(t);
                latex.push('\n');
                // 空行：没有收尾
                (j > i && t.trim().is_empty() || t.contains(&close)).then_some(None)
            });
            if let Some(end) = end.flatten()
                && let Some(f) = math::formula(&latex, true)
            {
                let indent = if quote == 0 { level(indent_of(t)) } else { 0.0 };
                let mut line = place(&sans(FONT, LINE, look::INK), &f, 0, Metrics::new(FONT, LINE));
                if let Some(m) = line.metrics_opt.map(Metrics::from) {
                    line = line.metrics(Metrics::new(m.font_size, m.line_height + 10.0));
                }
                let d = self.start(Kind::Math { indent }, 2.0, quote);
                d.formulas.push(f);
                d.lines.push((math::PLACE.to_string(), AttrsList::new(&line), Some(Align::Center)));
                self.finish_piece();
                return if end > i { Ctx::Math(end) } else { Ctx::None };
            }
        }
        // 表格
        if let Ctx::Table(start) = ctx
            && quote == 0
            && t.contains('|')
        {
            if i == start + 1 {
                return ctx; // 分隔行
            }
            let table = self.table_at(start);
            self.row(t, table, false);
            return ctx;
        }
        if t.contains('|') && quote == 0 && self.lines.get(i + 1).and_then(body).is_some_and(is_separator) && !is_separator(t) {
            let table = self.table_at(i);
            self.row(t, table, true);
            return Ctx::Table(i);
        }
        if trimmed.is_empty() {
            // 空行：半行高；引用里的留着竖线
            let base = sans(8.0, BLANK, look::INK);
            let indent = self.draft.as_ref().and_then(|d| if let Kind::Flow { indent } = d.kind { Some(indent) } else { None }).unwrap_or(0.0);
            self.flow(indent, quote).lines.push((String::new(), AttrsList::new(&base), None));
            return Ctx::None;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let (size, gap) = match hashes {
                1 => (22.0, 10.0),
                2 => (19.0, 8.0),
                3 => (16.5, 6.0),
                _ => (15.0, 4.0),
            };
            let base = sans(size, (size * 1.6f32).round(), look::INK).weight(Weight::SEMIBOLD);
            let text = trimmed[hashes..].trim().trim_end_matches('#').trim_end();
            let d = self.start(Kind::Flow { indent: 0.0 }, gap, quote);
            Self::push(d, text, &base);
            self.finish_piece();
            return Ctx::None;
        }
        if is_rule(trimmed) {
            let d = self.start(Kind::Rule, 0.0, quote);
            d.lines.push((String::new(), AttrsList::new(&sans(8.0, 18.0, look::INK)), None));
            return Ctx::None;
        }
        let base = sans(FONT, LINE, if quote > 0 { look::SOFT } else { look::INK });
        if let Some((spaces, bullet, text)) = list_item(t) {
            let at = level(spaces);
            let width = if bullet.ends_with('.') { INDENT.max(measure(&bullet, FONT, false) + 8.0) } else { INDENT };
            let d = self.start(Kind::Marker { indent: at, width }, 2.0, quote);
            d.lines.push((bullet, AttrsList::new(&base.clone().color(rgb(look::DIM))), None));
            let d = self.start(Kind::Flow { indent: at + width }, 0.0, quote);
            d.new_row = false;
            Self::push(d, text, &base);
            return Ctx::None;
        }
        // 缩进的接着上面那条列表
        let indent = match (&self.draft, indent_of(t)) {
            (Some(Draft { kind: Kind::Flow { indent }, .. }), spaces) if spaces >= 2 && *indent > 0.0 => *indent,
            (_, spaces) if spaces >= 2 => level(spaces),
            _ => 0.0,
        };
        let d = self.flow(indent, quote);
        Self::push(d, trimmed, &base);
        Ctx::None
    }

    /// 从表头那行往下看完整张表：每列对齐和自然宽度
    fn table_at(&mut self, start: usize) -> Arc<Table> {
        if let Some(Draft { kind: Kind::Cell { table, .. }, .. }) = &self.draft {
            return table.clone();
        }
        let aligns: Vec<Option<Align>> = cells(body(&self.lines[start + 1]).unwrap_or(""))
            .iter()
            .map(|c| match (c.starts_with(':'), c.ends_with(':')) {
                (true, true) => Some(Align::Center),
                (false, true) => Some(Align::Right),
                _ => None,
            })
            .collect();
        let mut natural = vec![24.0f32; aligns.len()];
        for (k, line) in self.lines.iter().enumerate().skip(start) {
            let Some(t) = body(line).filter(|t| t.contains('|')) else { break };
            if k == start + 1 {
                continue;
            }
            for (col, cell) in cells(t).into_iter().enumerate().take(natural.len()) {
                let parsed = inline(cell);
                let wide = |(a, b, m): &(usize, usize, Mark)| match m.math {
                    0 => measure(&parsed.text[*a..*b], CELL_FONT, m.code),
                    n => parsed.maths[n - 1].w() * Formula::em(CELL_FONT) + 4.0,
                };
                let w: f32 = parsed.spans.iter().map(wide).sum();
                natural[col] = natural[col].max(w * 1.05 + 6.0);
            }
        }
        Arc::new(Table { aligns, natural })
    }

    fn row(&mut self, t: &str, table: Arc<Table>, header: bool) {
        let have = cells(t);
        let base = sans(CELL_FONT, 21.0, if header { look::INK } else { look::SOFT });
        let base = if header { base.weight(Weight::SEMIBOLD) } else { base };
        for col in 0..table.aligns.len() {
            let gap = if header { 6.0 } else { 0.0 };
            let d = self.start(Kind::Cell { col, header, table: table.clone() }, gap, 0);
            d.new_row = col == 0;
            let (mut line, marks) = styled(have.get(col).copied().unwrap_or(""), &base, &mut d.links, &mut d.formulas);
            line.2 = table.aligns[col];
            d.lines.push(line);
            d.marks = marks;
        }
    }
}

const CELL_FONT: f32 = 13.5;

fn level(spaces: usize) -> f32 {
    (spaces / 2).min(6) as f32 * INDENT
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 粗的、标题里的行内代码还是等宽的
    #[test]
    fn a_long_answer_is_cut_into_parts() {
        // 连着的正文是同一块，也要切；切完一个字不少
        let lines: Vec<Line> = (0..2000).map(|n| Line::Body(format!("第 {n} 行，说一段不长不短的话"))).collect();
        let mut b = Builder::new(&lines, 2400, Vec::new());
        b.run(0, Ctx::None);
        assert!(b.segs.len() > 10 && b.segs.iter().all(|s| s.2 < 2500));
        let shown: Vec<&str> = b.segs.iter().flat_map(|s| &s.1).flat_map(|p| &p.buffer.lines).map(|l| l.text()).collect();
        assert_eq!(shown, lines.iter().map(|l| if let Line::Body(t) = l { t.as_str() } else { "" }).collect::<Vec<_>>());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn bold_code_keeps_its_font() {
        let mut fs = FontSystem::new();
        for text in ["## `iiii` `mmmm`", "**`iiii`** **`mmmm`**", "`iiii` `mmmm`"] {
            let lines = [Line::Body(text.into())];
            let mut b = Builder::new(&lines, 9000, Vec::new());
            b.run(0, Ctx::None);
            let mut p: Vec<_> = b.segs.into_iter().flat_map(|s| s.1).collect();
            layout(&mut p, 600.0, &mut fs);
            let run = p[0].buffer.layout_runs().next().unwrap();
            let wide = |letter: &str| run.glyphs.iter().filter(|g| run.text[g.start..g.end] == *letter).map(|g| g.w).sum::<f32>();
            assert!((wide("i") - wide("m")).abs() < 0.1, "{text}：{} {}", wide("i"), wide("m"));
        }
    }

    #[test]
    fn formulas_in_prose_blocks_and_tables() {
        let run = |text: &str| {
            let lines: Vec<Line> = text.lines().map(|l| Line::Body(l.to_string())).collect();
            let mut b = Builder::new(&lines, 9000, Vec::new());
            b.run(0, Ctx::None);
            (b.segs.into_iter().flat_map(|s| s.1).collect::<Vec<_>>(), b.ctx)
        };
        let mut fs = FontSystem::new();
        let (mut p, _) = run("质能 $E=mc^2$ 和 \\(\\frac{a}{b}\\)，$5 不是。\n$$\n\\int_0^1 x\\,dx\n$$\n然后\n> \\[ x \\]\n\n| 量 | 式 |\n|--|--|\n| 甲 | $\\alpha$ |");
        layout(&mut p, 600.0, &mut fs);
        let kinds: Vec<_> = p.iter().map(|p| (matches!(p.kind, Kind::Math { .. }), p.maths.len())).collect();
        assert_eq!(kinds, [(false, 2), (true, 1), (false, 0), (true, 1), (false, 0), (false, 0), (false, 0), (false, 0), (false, 1)]);
        assert_eq!(p[0].plain(0, 0..p[0].buffer.lines[0].text().len()), "质能 $E=mc^2$ 和 $\\frac{a}{b}$，$5 不是。");
        // 占的位正好放下公式，几个不叠着，都在自己那一行里
        let (a, b) = (&p[0].maths[0], &p[0].maths[1]);
        assert!(a.x + a.formula.w() * a.em <= b.x && a.x > 10.0, "{} {}", a.x, b.x);
        for m in p.iter().flat_map(|p| p.maths.iter().map(move |m| (p, m))) {
            assert!(m.1.y >= 0.0 && m.1.y + (m.1.formula.above() + m.1.formula.below()) * m.1.em <= m.0.h + 1.0);
        }
        // 太宽的缩小放下
        let (mut wide, _) = run(&format!("$${}$$", "a+".repeat(80) + "b"));
        layout(&mut wide, 300.0, &mut fs);
        assert!(wide[0].maths[0].formula.w() * wide[0].maths[0].em <= 300.5 && wide[0].maths[0].x >= 0.0);
        // 还没写完的先照原文，写完了从开头那行重新认
        let lines: Vec<Line> = ["好", "$$", "x", "$$"].iter().map(|l| Line::Body(l.to_string())).collect();
        let (half, ctx) = run("好\n$$\nx");
        assert!(half.iter().all(|p| p.formulas.is_empty()));
        assert_eq!(restart(&lines, &ctx, 3), 1);
        let (_, ctx) = run("好\n$$\nx\n$$\n后");
        assert_eq!((ctx[1], ctx[3], ctx[4]), (Ctx::Math(3), Ctx::None, Ctx::None));
        // 看不懂的、没收尾的、代码里的不动
        for no in ["$\\frac{$", "$$\nx\n\ny\n$$", "```\n$x$\n```", "`$x$`"] {
            assert!(run(no).0.iter().all(|p| p.formulas.is_empty()), "{no}");
        }
    }

    fn shown(src: &str) -> Vec<(String, Mark)> {
        let p = inline(src);
        p.spans.iter().map(|(a, b, m)| (p.text[*a..*b].to_string(), *m)).collect()
    }

    fn texts(src: &str) -> String {
        shown(src).into_iter().map(|(t, m)| format!("{}{}{}{}{}{t}", if m.bold { "B" } else { "" }, if m.italic { "I" } else { "" }, if m.code { "C" } else { "" }, if m.strike { "S" } else { "" }, if m.link > 0 { "L" } else { "" })).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn inline_marks() {
        for (src, want) in [
            ("普通", "普通"),
            ("前**粗**后", "前|B粗|后"),
            ("前**“引号”**后面", "前|B“引号”|后面"),
            ("**粗*斜*粗**", "B粗|BI斜|B粗"),
            ("***都有***", "BI都有"),
            ("a*b*c", "a|Ib|c"),
            ("3 * 4 * 5", "3 * 4 * 5"),
            ("snake_case_name", "snake_case_name"),
            ("_斜_ 字", "I斜| 字"),
            ("用 `a**b` 和 ``x`y``", "用 |Ca**b| 和 |Cx`y"),
            ("~~删~~ ~留~", "S删| ~留~"),
            ("**没关上", "**没关上"),
            (r"\*不是\*", "*不是*"),
            ("**`代码`粗**", "BC代码|B粗"),
            ("****", "****"),
        ] {
            assert_eq!(texts(src), want, "{src}");
        }
    }

    #[test]
    fn links() {
        let p = inline("看 [文档](https://a.b/c_(d)) 和 https://x.y/z。还有 (https://q.w/e)");
        assert_eq!(p.links, ["https://a.b/c_(d)", "https://x.y/z", "https://q.w/e"]);
        assert_eq!(p.text, "看 文档 和 https://x.y/z。还有 (https://q.w/e)");
        assert_eq!(inline("![图](a.png)").text, "图");
        assert_eq!(inline("数组[0](不是").text, "数组[0](不是");
        // 提到的会话能点，不写编号；写成代码的原样
        let p = inline("**会话「甲」（1a2b3c4d）**做完了，`会话「乙」（1a2b3c4d）`");
        assert_eq!((p.text.as_str(), p.links.len(), p.links[0].as_str()), ("会话「甲」做完了，会话「乙」（1a2b3c4d）", 1, "session:1a2b3c4d"));
        // 居中的那种说明也一样
        let lines = [Line::Middle("[#3f2a](session:3f2a1111-2222) 登录页 做完了".into(), false)];
        let mut b = Builder::new(&lines, usize::MAX, Vec::new());
        b.run(0, Ctx::None);
        let p = &b.segs[0].1[0];
        assert_eq!((p.buffer.lines[0].text(), &p.links[..]), ("#3f2a 登录页 做完了", &["session:3f2a1111-2222".to_string()][..]));
    }

    fn build(src: &str) -> Vec<Piece> {
        let lines: Vec<Line> = src.split('\n').map(|l| Line::Body(l.into())).collect();
        let mut b = Builder::new(&lines, usize::MAX, Vec::new());
        b.run(0, Ctx::None);
        b.segs.remove(0).1
    }

    #[test]
    fn blocks() {
        let p = build("# 标题\n正文一\n正文二\n- 甲\n  接着\n  - 乙\n10. 丙\n> 引用\n---");
        let kinds: Vec<String> = p
            .iter()
            .map(|p| {
                let k = match &p.kind {
                    Kind::Flow { indent } => format!("F{indent}"),
                    Kind::Marker { indent, .. } => format!("M{indent}"),
                    Kind::Rule => "R".into(),
                    _ => "?".into(),
                };
                format!("{k}q{}:{}", p.quote, p.text().replace('\n', "/"))
            })
            .collect();
        assert_eq!(kinds[..6], ["F0q0:标题", "F0q0:正文一/正文二", "M0q0:•", "F24q0:甲/接着", "M24q0:◦", "F48q0:乙"]);
        assert!(kinds[6].starts_with("M0q0:10.") && kinds[7].ends_with(":丙"), "{kinds:?}");
        assert_eq!(kinds[8..], ["F0q1:引用", "Rq0:"]);
    }

    #[test]
    fn code_and_table() {
        let p = build("前\n```rust\nfn main() {}\n\n| 不是表格 |\n```\n| 甲 | 乙 |\n|---|--:|\n| 1 | `a|b` |\n| 少一格 |\n后");
        assert!(matches!(&p[1].kind, Kind::Code { first: true, last: true, lang, .. } if lang == "rust"));
        assert_eq!(p[1].text(), "fn main() {}\n\n| 不是表格 |");
        let cells: Vec<String> = p[2..8].iter().map(Piece::text).collect();
        assert_eq!(cells, ["甲", "乙", "1", "a|b", "少一格", ""]);
        assert!(p[2].new_row && !p[3].new_row && p[4].new_row);
        assert_eq!(p[3].buffer.lines[0].align(), Some(Align::Right));
        assert_eq!(p[8].text(), "后");
        let p = build("> ```\n> a\n> ```\n> 引用\n> ```\n> b\n后");
        assert_eq!(p.iter().map(Piece::text).collect::<Vec<_>>(), ["a", "引用", "b", "后"]);
    }

    #[test]
    fn narrow_tables_keep_small_columns() {
        let t = Table { aligns: vec![None; 3], natural: vec![40.0, 900.0, 300.0] };
        let c = t.columns(600.0);
        assert_eq!(c[0].1, 40.0);
        assert!(c[1].1 > c[2].1, "{c:?}");
        assert!((t.total(600.0) - 600.0).abs() < 1.0, "{}", t.total(600.0));
        assert!(t.total(2000.0) < 1400.0);
    }

    /// 一个字一个字来，最后和一次给全的一样
    #[test]
    fn growing_matches_whole() {
        let src = "开头 **粗\n字**\n| 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n\n```py\nx = 1\n```\n1. 一\n2. 二\n完";
        let mut lines: Vec<Line> = Vec::new();
        let mut ctx: Vec<Ctx> = Vec::new();
        let mut pieces: Vec<Piece> = Vec::new();
        for end in src.char_indices().map(|(i, c)| i + c.len_utf8()) {
            let new: Vec<Line> = src[..end].split('\n').map(|l| Line::Body(l.into())).collect();
            let k = lines.iter().zip(&new).take_while(|(a, b)| a == b).count();
            lines = new;
            // 同 chat.rs：只有一段，从头认；这里验的是「从 k 接着认」的状态对得上
            let from = restart(&lines, &ctx, k);
            let mut tail = Builder::new(&lines, usize::MAX, Vec::new());
            tail.run(from, if from > 0 { ctx[from - 1] } else { Ctx::None });
            ctx.truncate(from);
            ctx.extend(tail.ctx);
            let mut whole = Builder::new(&lines, usize::MAX, std::mem::take(&mut pieces));
            whole.run(0, Ctx::None);
            assert_eq!(whole.ctx, ctx, "{:?}", &src[..end]);
            pieces = whole.segs.remove(0).1;
        }
        let fresh = build(src);
        assert_eq!(pieces.iter().map(Piece::text).collect::<Vec<_>>(), fresh.iter().map(Piece::text).collect::<Vec<_>>());
    }
}
