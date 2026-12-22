//! 公式：RaTeX 排成一串字形和线（KaTeX 的字体和规则），这里描成蒙版，交给 glyphon 和文字画在同一层——跟着配色、裁剪、缩放走。
//! 正文里占位的是一个字（PLACE），字距撑成公式那么宽；画的时候按它的位置盖上去。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use ratex_layout::{FallbackGlyphMetrics, LayoutOptions, layout_with_fallback_metrics, to_display_list};
use ratex_types::color::Color;
use ratex_types::display_item::{DisplayItem, DisplayList};
use ratex_types::math_style::MathStyle;
use ratex_types::path_command::PathCommand;
use swash::zeno::{self, Command, Mask, Point, Stroke};

/// 占位的字：很少用到、一个字正好一个字宽
pub const PLACE: &str = "囗";
/// 公式比旁边的字大一点：KaTeX 的字母比中文字体里的小
const LARGER: f32 = 1.16;
/// 蒙版四周多留的（em）：斜体会伸出框外
const PAD: f32 = 0.12;

pub struct Formula {
    latex: String,
    display: bool,
    list: DisplayList,
    /// 用到的颜色；None 是正文的颜色
    colors: Vec<Option<[u8; 3]>>,
    /// 在图集里的编号，一种颜色一个
    id: u16,
    /// 描好的形状，头一次画的时候才描（中文要用系统的字体）
    shapes: OnceLock<Vec<Shape>>,
}

/// 一个公式画在块里的哪（左、上）、一个 em 多大
#[derive(Clone)]
pub struct Placed {
    pub formula: Arc<Formula>,
    pub x: f32,
    pub y: f32,
    pub em: f32,
}

struct Shape {
    color: usize,
    /// 描边的（长箭头之类），不是填实的
    stroke: bool,
    /// 横线：太细也至少画一个像素
    rule: Option<[f32; 4]>,
    path: Vec<Command>,
}

/// 排一个公式；看不懂的回 None（照原文显示）
pub fn formula(latex: &str, display: bool) -> Option<Arc<Formula>> {
    type Made = Mutex<HashMap<(String, bool), Option<Arc<Formula>>>>;
    static MADE: LazyLock<Made> = LazyLock::new(Default::default);
    let latex = latex.trim();
    if latex.is_empty() || latex.len() > 8000 {
        return None;
    }
    let key = (latex.to_string(), display);
    if let Some(f) = MADE.lock().unwrap().get(&key) {
        return f.clone();
    }
    // 排版库里万一有没想到的，不能让整个界面跟着退
    let made = std::panic::catch_unwind(|| make(latex, display)).ok().flatten().map(Arc::new);
    let mut all = MADE.lock().unwrap();
    if all.len() > 3000 {
        all.clear();
    }
    all.insert(key, made.clone());
    made
}

fn make(latex: &str, display: bool) -> Option<Formula> {
    let nodes = ratex_parser::parse(latex).ok()?;
    // 字体里没有的（中文、全角标点）：一个字宽，和系统字体画出来的一样
    let wide = FallbackGlyphMetrics { width: 1.0, height: 0.86, depth: 0.14 };
    let missing: HashMap<char, FallbackGlyphMetrics> = latex.chars().filter(|c| crate::doc::is_wide(*c)).map(|c| (c, wide)).collect();
    let options = LayoutOptions { style: if display { MathStyle::Display } else { MathStyle::Text }, ..Default::default() };
    let list = to_display_list(&layout_with_fallback_metrics(&nodes, &options, Arc::new(missing)));
    let (w, h) = (list.width, list.total_height());
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && w < 400.0 && h < 200.0) || list.items.len() > 20_000 {
        return None;
    }
    let mut colors: Vec<Option<[u8; 3]>> = Vec::new();
    for item in &list.items {
        let c = ink(color_of(item));
        if !colors.contains(&c) {
            colors.push(c);
        }
    }
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let id = NEXT.fetch_add(colors.len() as u16, Ordering::Relaxed);
    Some(Formula { latex: latex.to_string(), display, list, colors, id, shapes: OnceLock::new() })
}

fn color_of(item: &DisplayItem) -> &Color {
    match item {
        DisplayItem::GlyphPath { color, .. } | DisplayItem::Line { color, .. } | DisplayItem::Rect { color, .. } | DisplayItem::Path { color, .. } => color,
    }
}

/// 没指定颜色的（黑）跟正文走
fn ink(c: &Color) -> Option<[u8; 3]> {
    (*c != Color::BLACK).then(|| [c.r, c.g, c.b].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
}

impl Formula {
    /// 旁边的字这么大时，公式的一个 em
    pub fn em(size: f32) -> f32 {
        size * LARGER
    }

    pub fn w(&self) -> f32 {
        self.list.width as f32
    }

    /// 基线以上、以下（em）
    pub fn above(&self) -> f32 {
        self.list.height as f32
    }

    pub fn below(&self) -> f32 {
        self.list.depth as f32
    }

    /// 复制出去的样子
    pub fn source(&self) -> String {
        if self.display { format!("$$\n{}\n$$", self.latex) } else { format!("${}$", self.latex) }
    }

    /// 图集里的几块：编号、颜色
    pub fn layers(&self) -> impl Iterator<Item = (u16, Option<[u8; 3]>)> + '_ {
        self.colors.iter().enumerate().map(|(i, c)| (self.id.wrapping_add(i as u16), *c))
    }

    /// 蒙版在块里的位置：左、上、宽、高（比公式的框四周大一圈）
    pub fn frame(&self, at: &Placed) -> [f32; 4] {
        let pad = PAD * at.em;
        [at.x - pad, at.y - pad, self.w() * at.em + pad * 2.0, self.list.total_height() as f32 * at.em + pad * 2.0]
    }

    /// 画之前先描好
    pub fn trace(&self, fs: &mut FontSystem) {
        self.shapes.get_or_init(|| self.list.items.iter().filter_map(|item| self.shape(item, fs)).collect());
    }

    fn shape(&self, item: &DisplayItem, fs: &mut FontSystem) -> Option<Shape> {
        let want = ink(color_of(item));
        let color = self.colors.iter().position(|c| *c == want)?;
        let at = |x: f64, y: f64| Point::new(x as f32, y as f32);
        Some(match item {
            DisplayItem::GlyphPath { x, y, scale, font, char_code, .. } => {
                Shape { color, stroke: false, rule: None, path: glyph(font, *char_code, at(*x, *y), *scale as f32, fs)? }
            }
            DisplayItem::Line { x, y, width, thickness, .. } => {
                Shape { color, stroke: false, rule: Some([*x as f32, (*y - *thickness / 2.0) as f32, *width as f32, *thickness as f32]), path: Vec::new() }
            }
            DisplayItem::Rect { x, y, width, height, .. } => {
                Shape { color, stroke: false, rule: Some([*x, *y, *width, *height].map(|v| v as f32)), path: Vec::new() }
            }
            DisplayItem::Path { x, y, commands, fill, .. } => {
                let p = |px: f64, py: f64| at(x + px, y + py);
                let path = commands
                    .iter()
                    .map(|c| match *c {
                        PathCommand::MoveTo { x, y } => Command::MoveTo(p(x, y)),
                        PathCommand::LineTo { x, y } => Command::LineTo(p(x, y)),
                        PathCommand::QuadTo { x1, y1, x, y } => Command::QuadTo(p(x1, y1), p(x, y)),
                        PathCommand::CubicTo { x1, y1, x2, y2, x, y } => Command::CurveTo(p(x1, y1), p(x2, y2), p(x, y)),
                        PathCommand::Close => Command::Close,
                    })
                    .collect();
                Shape { color, stroke: !fill, rule: None, path }
            }
        })
    }

    /// 描成 w×h 个像素的蒙版（四周的 PAD 在内）
    pub fn mask(&self, layer: usize, w: usize, h: usize) -> Vec<u8> {
        let mut out = vec![0u8; w * h];
        let em = w as f32 / (self.w() + PAD * 2.0);
        let px = |v: f32| (v + PAD) * em;
        for s in self.shapes.get().into_iter().flatten().filter(|s| s.color == layer) {
            if let Some([x, y, rw, rh]) = s.rule {
                // 细的横竖线对齐到整像素：分数线不能时粗时细
                let snap = |v: f32, len: f32| {
                    let len = len * em;
                    if len < 3.0 { ((px(v) + len / 2.0 - len.round().max(1.0) / 2.0).round(), len.round().max(1.0)) } else { (px(v), len) }
                };
                let ((x, rw), (y, rh)) = (snap(x, rw), snap(y, rh));
                let p = [Command::MoveTo(Point::new(x, y)), Command::LineTo(Point::new(x + rw, y)), Command::LineTo(Point::new(x + rw, y + rh)), Command::LineTo(Point::new(x, y + rh)), Command::Close];
                blend(&mut out, w, h, &p, None);
                continue;
            }
            let to = |p: Point| Point::new(px(p.x), px(p.y));
            let path: Vec<Command> = s
                .path
                .iter()
                .map(|c| match *c {
                    Command::MoveTo(p) => Command::MoveTo(to(p)),
                    Command::LineTo(p) => Command::LineTo(to(p)),
                    Command::QuadTo(a, p) => Command::QuadTo(to(a), to(p)),
                    Command::CurveTo(a, b, p) => Command::CurveTo(to(a), to(b), to(p)),
                    Command::Close => Command::Close,
                })
                .collect();
            if s.stroke {
                blend(&mut out, w, h, &path, Some(em * 0.045));
                continue;
            }
            // 长箭头是几截拼的，方向可能相反：一截一截填，合在一起会抵掉。字形里的洞靠方向，不能拆
            let mut from = 0;
            if s.path.len() > 1 && !s.glyph() {
                for i in 1..path.len() {
                    if matches!(path[i], Command::MoveTo(_)) {
                        blend(&mut out, w, h, &path[from..i], None);
                        from = i;
                    }
                }
            }
            blend(&mut out, w, h, &path[from..], None);
        }
        out
    }
}

impl Shape {
    /// 字形的轮廓以一个空的 Close 打头（glyph 里放的记号）
    fn glyph(&self) -> bool {
        matches!(self.path.first(), Some(Command::Close))
    }
}

/// 把一个形状叠到蒙版上
fn blend(out: &mut [u8], w: usize, h: usize, path: &[Command], stroke: Option<f32>) {
    let path = if matches!(path.first(), Some(Command::Close)) { &path[1..] } else { path };
    if path.is_empty() {
        return;
    }
    let mut mask = Mask::new(path);
    if let Some(width) = stroke {
        mask.style(Stroke::new(width.max(1.0)));
    }
    let (data, p) = mask.format(zeno::Format::Alpha).render();
    for row in 0..p.height as i32 {
        let y = p.top + row;
        if y < 0 || y >= h as i32 {
            continue;
        }
        for col in 0..p.width as i32 {
            let x = p.left + col;
            if x < 0 || x >= w as i32 {
                continue;
            }
            let (new, old) = (data[(row as u32 * p.width + col as u32) as usize] as u32, &mut out[y as usize * w + x as usize]);
            *old = (new + *old as u32 * (255 - new) / 255) as u8;
        }
    }
}

/// 一个字形的轮廓（em，y 向下）：先用 KaTeX 的字体，没有的（中文）用系统的
fn glyph(font: &str, code: u32, at: Point, scale: f32, fs: &mut FontSystem) -> Option<Vec<Command>> {
    let id = ratex_font::FontId::parse(font);
    let ch = id.map_or_else(|| char::from_u32(code), |id| Some(ratex_font::katex_ttf_glyph_char(id, code)))?;
    if ch.is_whitespace() {
        return None;
    }
    let own = [format!("KaTeX_{font}.ttf"), "KaTeX_Main-Regular.ttf".to_string()].into_iter().find_map(|name| {
        let bytes = ratex_katex_fonts::ttf_bytes(&name)?;
        let font = swash::FontRef::from_index(&bytes, 0)?;
        let glyph = font.charmap().map(ch);
        if glyph == 0 { None } else { outline(font, glyph, at, scale) }
    });
    own.or_else(|| {
        let mut b = Buffer::new(fs, Metrics::new(16.0, 20.0));
        b.set_text(&ch.to_string(), &Attrs::new().family(Family::SansSerif), Shaping::Advanced, None);
        b.shape_until_scroll(fs, false);
        let g = b.layout_runs().next()?.glyphs.first()?.clone();
        let font = fs.get_font(g.font_id, g.font_weight)?;
        outline(font.as_swash(), g.glyph_id, at, scale)
    })
}

fn outline(font: swash::FontRef, glyph: u16, at: Point, scale: f32) -> Option<Vec<Command>> {
    const SIZE: f32 = 1000.0;
    let mut context = swash::scale::ScaleContext::new();
    let outline = context.builder(font).size(SIZE).build().scale_outline(glyph)?;
    let to = |p: Point| Point::new(at.x + p.x / SIZE * scale, at.y - p.y / SIZE * scale);
    let mut path = vec![Command::Close];
    let points = outline.points();
    let mut k = 0;
    let mut next = || {
        k += 1;
        to(points[k - 1])
    };
    for verb in outline.verbs() {
        path.push(match verb {
            zeno::Verb::MoveTo => Command::MoveTo(next()),
            zeno::Verb::LineTo => Command::LineTo(next()),
            zeno::Verb::QuadTo => Command::QuadTo(next(), next()),
            zeno::Verb::CurveTo => Command::CurveTo(next(), next(), next()),
            zeno::Verb::Close => Command::Close,
        });
    }
    (path.len() > 1).then_some(path)
}

// ---------------- 在正文里认公式 ----------------

/// 行内的公式打头：（LaTeX、独立成行的样式、整个多长）。before 是它前面那个字
pub fn inline_at(rest: &str, before: Option<char>) -> Option<(&str, bool, usize)> {
    for (open, close, display) in [("$$", "$$", true), ("\\[", "\\]", true), ("\\(", "\\)", false)] {
        if let Some(body) = rest.strip_prefix(open) {
            let end = body.find(close)?;
            return Some((&body[..end], display, open.len() + end + close.len()));
        }
    }
    let body = rest.strip_prefix('$')?;
    // 「$5 和 $10」「$HOME/$PATH」不是公式：里外挨着什么字有讲究
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '$');
    if word(before) || body.starts_with(char::is_whitespace) {
        return None;
    }
    let end = body.char_indices().find_map(|(i, c)| (c == '$' && !body[..i].ends_with('\\')).then_some(i))?;
    let inner = &body[..end];
    let prose = inner.chars().any(crate::doc::is_wide) && !inner.contains("\\text") && !inner.contains("\\mbox");
    let bad = inner.is_empty() || inner.ends_with(char::is_whitespace) || word(body[end + 1..].chars().next()) || prose;
    (!bad).then_some((inner, false, end + 2))
}

/// 独立成段的公式从这一行开始：（到什么为止、LaTeX 从第几个字节起——环境连同它的头尾都要）
pub fn opens(line: &str) -> Option<(String, usize)> {
    if line.starts_with("$$") {
        return Some(("$$".into(), 2));
    }
    if line.starts_with("\\[") {
        return Some(("\\]".into(), 2));
    }
    let env = line.strip_prefix("\\begin{")?.split('}').next()?;
    let known = ["equation", "align", "gather", "alignat", "multline", "split", "cases", "matrix", "pmatrix", "bmatrix", "aligned"];
    known.contains(&env.trim_end_matches('*')).then(|| (format!("\\end{{{env}}}"), 0))
}

/// 一行里收尾：（收尾之前的，收尾符也要的话带上）。收尾后面还有字的不算
pub fn closes<'a>(line: &'a str, close: &str) -> Option<&'a str> {
    let end = line.find(close)?;
    let rest = line[end + close.len()..].trim();
    let keep = if close.starts_with("\\end") { end + close.len() } else { end };
    (rest.is_empty() || matches!(rest, "." | "," | ";" | "。" | "，" | "；")).then_some(&line[..keep])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_and_shell_are_not_formulas() {
        let take = |s: &str| inline_at(s, None).map(|(l, d, n)| (l.to_string(), d, n));
        assert_eq!(take("$x_1$ 和"), Some(("x_1".into(), false, 5)));
        assert_eq!(take("\\(a+b\\)"), Some(("a+b".into(), false, 7)));
        assert_eq!(take("$$a$$"), Some(("a".into(), true, 5)));
        assert_eq!(take("$\\text{速度} = 1$"), Some(("\\text{速度} = 1".into(), false, 19)));
        for no in ["$5 和 $10", "$5-$10", "$HOME/$PATH", "$5，还剩$3", "$ x$", "$x", "$$x", "$"] {
            assert_eq!(take(no), None, "{no}");
        }
        assert_eq!(inline_at("$x$", Some('a')), None);
        assert_eq!(closes("x $$。", "$$"), Some("x "));
        assert_eq!(closes("x$$ 其中", "$$"), None);
        assert_eq!(opens("\\begin{align*}"), Some(("\\end{align*}".into(), 0)));
        assert_eq!(opens("\\begin{itemize}"), None);
    }

    #[test]
    fn formulas_become_masks() {
        let mut fs = FontSystem::new();
        for (latex, display) in [
            (r"\frac{-b \pm \sqrt{b^2-4ac}}{2a}", true),
            (r"\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}", true),
            (r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}", true),
            (r"\begin{align*} a &= b \\ c &= d \end{align*}", true),
            (r"\sum_{i=1}^n \mathbb{R} \mathcal{L} \hat{x} \xrightarrow{f}", false),
            (r"\text{速度} = \color{red}{v}", false),
        ] {
            let f = formula(latex, display).unwrap_or_else(|| panic!("排不了 {latex}"));
            f.trace(&mut fs);
            assert_eq!(f.shapes.get().unwrap().len(), f.list.items.iter().filter(|i| !matches!(i, DisplayItem::GlyphPath { char_code: 32 | 160, .. })).count(), "{latex} 有字形描不出来");
            let at = Placed { formula: f.clone(), x: 0.0, y: 0.0, em: 20.0 };
            let [_, _, w, h] = f.frame(&at);
            for (i, _) in f.layers().enumerate() {
                let m = f.mask(i, w as usize, h as usize);
                assert!(m.iter().any(|v| *v > 200), "{latex} 第 {i} 层是空的");
            }
        }
        assert!(formula(r"\frac{", false).is_none());
        assert!(formula(&"{".repeat(5000), false).is_none());
        assert_eq!(formula(r"\text{速度} = \color{red}{v}", false).unwrap().layers().count(), 2);
    }
}
