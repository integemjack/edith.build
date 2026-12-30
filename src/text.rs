//! 文字：glyphon（cosmic-text 排版 + 字形图集）。一帧里各处只登记「画哪个 Buffer、在哪、裁到哪」，
//! 最后一次 prepare。短标签按内容缓存。

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};

use glyphon::{
    Attrs, Buffer, Cache, Color, ContentType, CustomGlyph, Family, FontSystem, Metrics, RasterizeCustomGlyphRequest, RasterizedCustomGlyph, Resolution, Shaping, Style, SwashCache, TextArea,
    TextAtlas, TextBounds, TextRenderer, Viewport, Weight, Wrap,
};

use crate::icon::{self, Icon};
use crate::math;

/// 这一帧要画的一段文字从哪来
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Src {
    /// 对话的第几段第几块
    Piece(usize, usize),
    /// 别的输入框（选目录那页的）
    Field(usize),
    Composer,
    Label(u64),
    /// 图标、画多大
    Icon(Icon, u8),
}

#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub src: Src,
    pub x: f32,
    pub y: f32,
    pub clip: [f32; 4],
    pub color: u32,
    pub layer: usize,
}

/// clip（左上右下）去掉 r（左上宽高）还剩哪几块
fn around(clip: [f32; 4], [x, y, w, h]: [f32; 4]) -> Vec<[f32; 4]> {
    let [x0, y0, x1, y1] = clip;
    let (top, bottom) = (y.clamp(y0, y1), (y + h).clamp(y0, y1));
    if x >= x1 || x + w <= x0 || top == bottom {
        return vec![clip];
    }
    let all = [[x0, y0, x1, top], [x0, bottom, x1, y1], [x0, top, x, bottom], [x + w, top, x1, bottom]];
    all.into_iter().filter(|c| c[2] > c[0] && c[3] > c[1]).collect()
}

pub struct Label {
    pub buffer: Buffer,
    pub w: f32,
    pub h: f32,
    used: u64,
}

pub struct TextSys {
    pub fs: FontSystem,
    swash: SwashCache,
    viewport: Viewport,
    atlas: TextAtlas,
    /// 从下往上：界面、盖在上面的（菜单）；弹窗、盖在弹窗上面的（提示）；弹窗上再弹的一张，又是两层。连底板一起盖住下面的字
    renderers: Vec<TextRenderer>,
    /// 之后登记的画在上面那层；画在第几张弹窗里（0 是界面）
    pub top: bool,
    pub sheet: usize,
    /// 只有图标没有字时用
    blank: Buffer,
    pub labels: HashMap<u64, Label>,
    frame: u64,
    pub items: Vec<Item>,
    /// 另一个线程备好的字体库，好了换上
    warmed: Option<Receiver<FontSystem>>,
    /// 图集按高分屏撑过了
    fine: bool,
}

/// 每种「字体 + 粗细 + 斜体」头一回用，要把系统的字体全比一遍、装上要用的，7–25 ms，在界面线程上就卡一下。
/// 趁刚启动另起一个线程先用一遍，整个字体库换过去（字体 id 一样）
fn warm(fs: &FontSystem) -> Receiver<FontSystem> {
    let (tx, rx) = channel();
    let (locale, db) = (fs.locale().to_string(), fs.db().clone());
    let work = move || {
        std::thread::sleep(std::time::Duration::from_millis(400)); // 先让头一屏排完
        let mut fs = crate::fonts::copy(locale, db);
        let mut swash = SwashCache::new();
        let mono = Family::Name(crate::fonts::mono_name());
        for (family, bold) in [(Family::SansSerif, Weight::SEMIBOLD), (mono, Weight::BOLD)] {
            for weight in [Weight::NORMAL, bold] {
                for style in [Style::Normal, Style::Italic] {
                    let mut b = Buffer::new(&mut fs, Metrics::new(15.0, 24.0));
                    let attrs = Attrs::new().family(family).weight(weight).style(style);
                    b.set_text("Ab1 中文，（「：」） é Я Ω → ✓ ✗ ① ⌘ ▸ • … ─ ≥ × 😀 한 か", &attrs, Shaping::Advanced, None);
                    b.shape_until_scroll(&mut fs, false);
                    for glyph in b.layout_runs().flat_map(|run| run.glyphs) {
                        swash.get_image_uncached(&mut fs, glyph.physical((0.0, 0.0), 2.0).cache_key);
                    }
                }
            }
        }
        let _ = tx.send(fs);
    };
    let _ = std::thread::Builder::new().name("fonts".into()).spawn(work);
    rx
}

impl TextSys {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat, fine: bool) -> TextSys {
        let mut fs = crate::fonts::load();
        let (viewport, atlas, renderers) = Self::gear(device, queue, format);
        let blank = Buffer::new(&mut fs, Metrics::new(16.0, 16.0));
        let mut text = TextSys { fs, swash: SwashCache::new(), viewport, atlas, renderers, top: false, sheet: 0, blank, labels: HashMap::new(), frame: 0, items: Vec::new(), warmed: None, fine };
        text.warmed = Some(warm(&text.fs));
        text.widen(device, queue, fine);
        text
    }

    fn gear(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> (Viewport, TextAtlas, Vec<TextRenderer>) {
        let cache = Cache::new(device);
        let viewport = Viewport::new(device, &cache);
        let mut atlas = TextAtlas::new(device, queue, &cache, format);
        let renderers = (0..4).map(|_| TextRenderer::new(&mut atlas, device, wgpu::MultisampleState::default(), None)).collect();
        (viewport, atlas, renderers)
    }

    /// 换了显卡设备：字体、排好的都留着
    pub fn renew(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat, fine: bool) {
        self.fine = fine;
        (self.viewport, self.atlas, self.renderers) = Self::gear(device, queue, format);
        self.widen(device, queue, fine);
    }

    /// 窗口到了更清楚的屏幕上：字全要重描一遍，先撑够
    pub fn finer(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if !std::mem::replace(&mut self.fine, true) {
            self.widen(device, queue, true);
        }
    }

    /// 字形图集从 256 见方起，不够就翻倍、把有的字全描一遍，滚着滚着卡一下（表情更贵，一个一两毫秒）。趁还空着放个大的占住，
    /// 一次撑够：字 2048 见方（4 MB），高分屏 4096（16 MB）；表情 1024（4 MB）。这一帧过去它们没人用了，要地方时最先清掉
    fn widen(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, fine: bool) {
        // 比一半多一点，小一号的放不下
        let hold = [(ContentType::Mask, if fine { 2100 } else { 1100 }), (ContentType::Color, 600)];
        let glyphs = [0, 1].map(|i| {
            let side = hold[i].1 as f32;
            CustomGlyph { id: i as u16, left: 0.0, top: 0.0, width: side, height: side, color: None, snap_to_physical_pixel: true, metadata: 0 }
        });
        self.viewport.update(queue, Resolution { width: 4096, height: 4096 });
        let bounds = TextBounds { left: 0, top: 0, right: 4096, bottom: 4096 };
        let area = TextArea { buffer: &self.blank, left: 0.0, top: 0.0, scale: 1.0, bounds, default_color: Color::rgb(0, 0, 0), custom_glyphs: &glyphs };
        let draw = |r: RasterizeCustomGlyphRequest| {
            let content_type = hold[r.id as usize].0;
            let bytes = if content_type == ContentType::Color { 4 } else { 1 };
            Some(RasterizedCustomGlyph { data: vec![0; r.width as usize * r.height as usize * bytes], content_type })
        };
        // 撑不到就算了：照旧用到时再撑
        let _ = self.renderers[0].prepare_with_custom(device, queue, &mut self.fs, &mut self.atlas, &self.viewport, [area], &mut self.swash, draw);
        self.atlas.trim();
    }

    pub fn begin(&mut self) {
        self.frame += 1;
        if let Some(fs) = self.warmed.as_ref().and_then(|rx| rx.try_recv().ok()) {
            (self.fs, self.warmed) = (fs, None);
        }
        self.items.clear();
        (self.top, self.sheet) = (false, 0);
        // 很久没用的标签丢掉；一下子攒多了（拖窗口）不等
        let long = if self.labels.len() > 3000 { 120 } else { 600 };
        if long == 120 || self.frame.is_multiple_of(long) {
            let f = self.frame;
            self.labels.retain(|_, l| f - l.used < long);
        }
    }

    /// 单行（或限宽折行）标签，按内容缓存，返回尺寸
    pub fn label(&mut self, text: &str, size: f32, bold: bool, max_w: Option<f32>) -> (u64, f32, f32) {
        self.label_in(Family::SansSerif, text, size, bold, max_w)
    }

    /// 等宽的一行
    pub fn mono(&mut self, text: &str, size: f32) -> (u64, f32, f32) {
        self.mono_in(text, size, false)
    }

    pub fn mono_in(&mut self, text: &str, size: f32, bold: bool) -> (u64, f32, f32) {
        // 按名字：Family::Monospace 遇到要换字体的汉字，宽度会算成无穷大，画不出来
        self.label_in(Family::Name(crate::fonts::mono_name()), text, size, bold, None)
    }

    /// 图标字体里的一个
    #[cfg(windows)]
    pub fn sign(&mut self, font: &'static str, sign: &str, size: f32) -> (u64, f32, f32) {
        self.label_in(Family::Name(font), sign, size, false, None)
    }

    /// 一个图标字放在哪，画出来的那些点正好在 r 的中间（行高里上下空多少各字体不一样，照行高放会偏一个点）
    #[cfg(windows)]
    pub fn middle(&mut self, key: u64, r: [f32; 4], scale: f32) -> Option<[f32; 2]> {
        let run = self.labels.get(&key)?.buffer.layout_runs().next()?;
        let (glyph, line) = (run.glyphs.first()?.physical((0.0, 0.0), scale), (run.line_y * scale).round());
        let ink = self.swash.get_image(&mut self.fs, glyph.cache_key).as_ref()?.placement;
        let at = |from: f32, all: f32, size: u32, first: f32| (((from + all / 2.0) * scale - size as f32 / 2.0).round() - first) / scale;
        Some([at(r[0], r[2], ink.width, (glyph.x + ink.left) as f32), at(r[1], r[3], ink.height, glyph.y as f32 + line - ink.top as f32)])
    }

    /// 等宽的一行，一段段上色（没说颜色的照画的时候给的）
    pub fn code(&mut self, text: &str, size: f32, colors: &[(std::ops::Range<usize>, crate::code::Tok)]) -> (u64, f32, f32) {
        use std::hash::{Hash, Hasher};
        let colors: Vec<_> = colors.iter().map(|(r, tok)| (r.clone(), crate::look::hex(crate::doc::color_of(*tok)))).collect();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ("code", text, size.to_bits(), &colors).hash(&mut h);
        let key = h.finish();
        if let Some(l) = self.labels.get_mut(&key) {
            l.used = self.frame;
            return (key, l.w, l.h);
        }
        let mut b = Buffer::new(&mut self.fs, Metrics::new(size, (size * 1.35).round()));
        b.set_wrap(Wrap::None);
        b.set_size(None, None);
        let base = Attrs::new().family(Family::Name(crate::fonts::mono_name()));
        let mut spans = Vec::new();
        let mut at = 0;
        for (r, color) in &colors {
            if r.start >= at {
                spans.push((&text[at..r.start], base.clone()));
                spans.push((&text[r.clone()], base.clone().color(cosmic_text::Color((*color) | 0xFF00_0000))));
                at = r.end;
            }
        }
        spans.push((&text[at..], base.clone()));
        b.set_rich_text(spans, &base, Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fs, false);
        let (w, hh) = b.layout_runs().fold((0.0, 0.0), |(w, _): (f32, f32), r| (w.max(r.line_w), r.line_top + r.line_height));
        self.labels.insert(key, Label { buffer: b, w, h: hh, used: self.frame });
        (key, w, hh)
    }

    /// 画过的一行里，第几个字节在多远；那么远的地方是第几个字节
    pub fn x_at(&self, key: u64, index: usize) -> f32 {
        let Some(l) = self.labels.get(&key) else { return 0.0 };
        l.buffer.layout_runs().next().and_then(|r| r.glyphs.iter().find(|g| g.start >= index).map(|g| g.x)).unwrap_or(l.w)
    }

    pub fn index_at(&self, key: u64, x: f32) -> usize {
        let Some(l) = self.labels.get(&key) else { return 0 };
        l.buffer.layout_runs().next().and_then(|r| r.glyphs.iter().find(|g| x < g.x + g.w / 2.0).map(|g| g.start)).unwrap_or(usize::MAX)
    }

    fn label_in(&mut self, family: Family<'static>, text: &str, size: f32, bold: bool, max_w: Option<f32>) -> (u64, f32, f32) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (text, size.to_bits(), bold, max_w.map(f32::to_bits), family).hash(&mut h);
        let key = h.finish();
        let frame = self.frame;
        if let Some(l) = self.labels.get_mut(&key) {
            l.used = frame;
            return (key, l.w, l.h);
        }
        let mut b = Buffer::new(&mut self.fs, Metrics::new(size, (size * 1.35).round()));
        b.set_wrap(Wrap::None);
        b.set_size(max_w, None);
        let mut attrs = Attrs::new().family(family);
        if bold {
            attrs = attrs.weight(if family == Family::SansSerif { Weight::SEMIBOLD } else { Weight::BOLD });
        }
        b.set_text(text, &attrs, Shaping::Advanced, None);
        if max_w.is_some() {
            b.set_ellipsize(cosmic_text::Ellipsize::End(cosmic_text::EllipsizeHeightLimit::Lines(1)));
        }
        b.shape_until_scroll(&mut self.fs, false);
        let mut w: f32 = 0.0;
        let mut hh: f32 = 0.0;
        for r in b.layout_runs() {
            w = w.max(r.line_w);
            hh = r.line_top + r.line_height;
        }
        self.labels.insert(key, Label { buffer: b, w, h: hh, used: frame });
        (key, w, hh)
    }

    pub fn push(&mut self, src: Src, x: f32, y: f32, clip: [f32; 4], color: u32) {
        let color = crate::look::hex(color);
        self.items.push(Item { src, x, y, clip, color, layer: self.sheet * 2 + self.top as usize });
    }

    /// 已经摆了多少条
    pub fn mark(&self) -> usize {
        self.items.len()
    }

    /// r 那一块要盖上来了：从第 from 条起，伸到它底下的字裁掉（同一层的字都画在底色上面，光铺底色盖不住）
    pub fn cover(&mut self, from: usize, r: [f32; 4]) {
        for it in self.items.split_off(from) {
            let clips = around(it.clip, r);
            self.items.extend(clips.into_iter().map(|clip| Item { clip, ..it }));
        }
    }

    /// 按登记的条目准备 glyphon；resolve 把 Src 换成 Buffer
    pub fn prepare<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        res: (u32, u32),
        scale: f32,
        resolve: impl Fn(Src) -> Option<(&'a Buffer, &'a [math::Placed])>,
    ) {
        self.viewport.update(queue, Resolution { width: res.0, height: res.1 });
        // 公式：头一次画的先描好，这一帧的编号记下来给图集取
        let mut formulas = HashMap::new();
        let maths: Vec<Vec<CustomGlyph>> = self
            .items
            .iter()
            .map(|it| {
                if let Src::Icon(icon, size) = it.src {
                    let size = size as f32;
                    return vec![CustomGlyph { id: icon.id(), left: 0.0, top: 0.0, width: size, height: size, color: None, snap_to_physical_pixel: true, metadata: 0 }];
                }
                let placed = if matches!(it.src, Src::Label(_)) { &[] } else { resolve(it.src).map_or(&[][..], |(_, m)| m) };
                let mut out = Vec::new();
                for at in placed.iter().filter(|at| it.y + at.y < it.clip[3] + 40.0 && it.y + at.y + at.em * 20.0 > it.clip[1]) {
                    at.formula.trace(&mut self.fs);
                    let [left, top, width, height] = at.formula.frame(at);
                    for (layer, (id, color)) in at.formula.layers().enumerate() {
                        formulas.insert(id, (at.formula.clone(), layer));
                        let color = color.map(|[r, g, b]| Color::rgb(r, g, b));
                        out.push(CustomGlyph { id, left, top, width, height, color, snap_to_physical_pixel: true, metadata: 0 });
                    }
                }
                out
            })
            .collect();
        let (labels, blank) = (&self.labels, &self.blank);
        let areas = |layer: usize| {
            self.items
            .iter()
            .zip(&maths)
            .filter(move |(it, _)| it.layer == layer)
            .filter_map(|(it, maths)| {
                let buffer = match it.src {
                    Src::Label(k) => &labels.get(&k)?.buffer,
                    Src::Icon(..) => blank,
                    other => resolve(other)?.0,
                };
                let c = it.color;
                Some(TextArea {
                    buffer,
                    left: it.x * scale,
                    top: it.y * scale,
                    scale,
                    bounds: TextBounds {
                        left: (it.clip[0] * scale).max(-1e6) as i32,
                        top: (it.clip[1] * scale).max(-1e6) as i32,
                        right: (it.clip[2] * scale).min(1e6) as i32,
                        bottom: (it.clip[3] * scale).min(1e6) as i32,
                    },
                    default_color: Color::rgba((c >> 16) as u8, (c >> 8) as u8, c as u8, 255),
                    custom_glyphs: maths,
                })
            })
            .collect::<Vec<_>>()
        };
        while self.items.iter().any(|it| it.layer >= self.renderers.len()) {
            self.renderers.push(TextRenderer::new(&mut self.atlas, device, wgpu::MultisampleState::default(), None));
        }
        for (layer, renderer) in self.renderers.iter_mut().enumerate() {
            let draw = |r: RasterizeCustomGlyphRequest| {
                if let Some(icon) = icon::ALL.iter().find(|i| i.id() == r.id) {
                    return Some(RasterizedCustomGlyph { data: icon.mask(r.width as usize, r.height as usize), content_type: ContentType::Mask });
                }
                let (f, layer) = formulas.get(&r.id)?;
                Some(RasterizedCustomGlyph { data: f.mask(*layer, r.width as usize, r.height as usize), content_type: ContentType::Mask })
            };
            let done = renderer.prepare_with_custom(device, queue, &mut self.fs, &mut self.atlas, &self.viewport, areas(layer), &mut self.swash, draw);
            done.expect("text prepare");
        }
    }

    pub fn render(&self, pass: &mut wgpu::RenderPass<'_>, layer: usize) {
        let Some(renderer) = self.renderers.get(layer) else { return };
        renderer.render(&self.atlas, &self.viewport, pass).expect("text render");
    }

    pub fn trim(&mut self) {
        self.atlas.trim();
    }
}

#[cfg(test)]
mod tests {
    use super::around;

    /// 盖上来一块：底下的字剩四边，盖不着的原样
    #[test]
    fn what_shows_around_a_cover() {
        let clip = [0.0, 0.0, 100.0, 50.0];
        assert_eq!(around(clip, [200.0, 0.0, 10.0, 10.0]), [clip]);
        assert_eq!(around(clip, [0.0, 50.0, 100.0, 10.0]), [clip]);
        assert_eq!(around(clip, [-5.0, -5.0, 300.0, 300.0]), [[0.0; 4]; 0]);
        assert_eq!(around(clip, [0.0, 20.0, 60.0, 90.0]), [[0.0, 0.0, 100.0, 20.0], [60.0, 20.0, 100.0, 50.0]]);
        let all: f32 = around(clip, [10.0, 10.0, 20.0, 20.0]).iter().map(|c| (c[2] - c[0]) * (c[3] - c[1])).sum();
        assert_eq!(all, 5000.0 - 400.0);
    }
}
