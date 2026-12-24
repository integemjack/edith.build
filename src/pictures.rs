//! 对话里的图：要画哪张就登记哪张，没有的等着去读（大脑那台的文件）、在后台解码缩小，好了再画。
//! 同一张图缩略的和放大看的是两份；很久没画的丢掉。

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};

use crate::crash::guarded;

/// 缩略图的框、放大看时最长的一边（像素）
const THUMB: (u32, u32) = (2 * crate::doc::PIC_W as u32, 2 * crate::doc::PIC_H as u32);
const FULL: u32 = 2600;
/// 长截图放大看不缩高度，一共最多这么多像素；一块贴图最高多少
const TALL: u64 = 40_000_000;
const PIECE: u32 = 8000;
/// 留着多少张
const KEEP: usize = 60;

type Key = (String, bool);

/// 网页的画面（web.rs）：一张张换的
pub const LIVE: &str = "\0网页";

struct Decoded {
    key: Key,
    image: Option<(u32, u32, Vec<u8>)>,
}

enum Entry {
    /// 要读、在读、在解码
    Wanted,
    Loading,
    /// bind：从上到下几块（多半一块）、各从第几行起
    Ready { bind: Vec<(wgpu::BindGroup, f32)>, w: f32, h: f32, used: u64 },
    Failed,
}

/// 现在能不能画
pub enum Look {
    Wait,
    Failed,
    /// 图本身多大（像素）
    Ready(f32, f32),
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct Inst {
    rect: [f32; 4],
    clip: [f32; 4],
    radius: f32,
    _pad: [f32; 3],
}

const WGSL: &str = r#"
struct U { screen: vec2<f32>, scale: f32, _p: f32 };
@group(0) @binding(0) var<uniform> u: U;
@group(1) @binding(0) var t: texture_2d<f32>;
@group(1) @binding(1) var s: sampler;
struct I { @location(0) rect: vec4<f32>, @location(1) clip: vec4<f32>, @location(2) radius: f32 };
struct O {
  @builtin(position) pos: vec4<f32>,
  @location(0) p: vec2<f32>,
  @location(1) uv: vec2<f32>,
  @location(2) rect: vec4<f32>,
  @location(3) clip: vec4<f32>,
  @location(4) radius: f32,
};
@vertex fn vs(@builtin(vertex_index) vi: u32, i: I) -> O {
  let c = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
  let p = i.rect.xy + c * i.rect.zw;
  var o: O;
  o.pos = vec4<f32>(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
  o.p = p; o.uv = c; o.rect = i.rect; o.clip = i.clip; o.radius = i.radius;
  return o;
}
@fragment fn fs(o: O) -> @location(0) vec4<f32> {
  let color = textureSample(t, s, o.uv);
  if (o.p.x < o.clip.x || o.p.y < o.clip.y || o.p.x > o.clip.z || o.p.y > o.clip.w) { discard; }
  let half = o.rect.zw * 0.5;
  let r = min(o.radius, min(half.x, half.y));
  let q = abs(o.p - (o.rect.xy + half)) - half + vec2<f32>(r);
  let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
  let a = clamp(0.5 - d * u.scale, 0.0, 1.0) * color.a;
  return vec4<f32>(color.rgb * a, a);
}
"#;

pub struct Pictures {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    instances: wgpu::Buffer,
    cache: HashMap<Key, Entry>,
    tx: Sender<Decoded>,
    rx: Receiver<Decoded>,
    wake: Arc<dyn Fn() + Send + Sync>,
    frame: u64,
    /// 放大看的那张的文件原样（复制时再解一遍，不缩）
    raw: Option<Vec<u8>>,
    /// 网页的画面放在哪张纹理上（一样大就接着用）；正在解一张、后面等着的只留最新的
    live: Option<(u32, u32, wgpu::Texture)>,
    watched: bool,
    solving: bool,
    next: Option<String>,
    /// 这一帧要画的：下面一层的、放大看的
    /// 哪张的第几块、画在哪
    draws: Vec<((Key, usize), bool, Inst)>,
    /// 接下来的画在上面那层（放大看的），不是和卡片一层
    pub top: bool,
}

/// 一帧最多画几张
const MAX: usize = 64;

impl Pictures {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, wake: impl Fn() + Send + Sync + 'static) -> Pictures {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("picture"), source: wgpu::ShaderSource::Wgsl(WGSL.into()) });
        let buffer = |size: usize, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some("picture"), size: size as u64, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let uniform = buffer(16, wgpu::BufferUsages::UNIFORM);
        let instances = buffer(MAX * std::mem::size_of::<Inst>(), wgpu::BufferUsages::VERTEX);
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let base = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("picture base"),
            entries: &[entry(
                0,
                wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            )],
        });
        let texture = wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("picture texture"),
            entries: &[
                entry(0, wgpu::ShaderStages::FRAGMENT, texture),
                entry(1, wgpu::ShaderStages::FRAGMENT, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("picture base"),
            layout: &base,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });
        let all = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { bind_group_layouts: &[Some(&base), Some(&layout)], ..Default::default() });
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("picture"),
            layout: Some(&all),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<Inst>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &attrs })],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            cache: None,
            multiview_mask: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let (tx, rx) = channel();
        Pictures { pipeline, uniform, bind, layout, sampler, instances, cache: HashMap::new(), tx, rx, wake: Arc::new(wake), frame: 0, raw: None, live: None, watched: false, solving: false, next: None, draws: Vec::new(), top: false }
    }

    /// 换了显卡设备：图重新要
    pub fn renew(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        let (wake, raw) = (self.wake.clone(), self.raw.take());
        *self = Pictures { raw, ..Pictures::new(device, format, move || wake()) };
    }

    /// 换了大脑：图都不是那边的了
    pub fn clear(&mut self) {
        self.cache.clear();
        self.drop_live();
    }

    /// 重新连上了：没读成的再试
    pub fn retry(&mut self) {
        self.cache.retain(|_, e| !matches!(e, Entry::Failed));
    }

    /// 一帧开始：解好的放上显卡，太多了把很久没画的丢掉
    pub fn begin(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.frame += 1;
        self.draws.clear();
        while let Ok(d) = self.rx.try_recv() {
            if d.key.0 == LIVE {
                self.solving = false;
                if let Some(data) = self.next.take() {
                    self.live(data);
                }
                // 不看了才解好的不要
                if let Some((w, h, pixels)) = d.image.filter(|_| self.watched) {
                    self.put_live(device, queue, w, h, &pixels);
                }
                continue;
            }
            // 等的时候清掉了的不要
            if let Some(slot) = self.cache.get_mut(&d.key) {
                *slot = match d.image {
                    Some((w, h, pixels)) => {
                        let row = w as usize * 4;
                        let piece = |(i, part): (usize, &[u8])| {
                            let (_, bind) = upload(device, queue, &self.layout, &self.sampler, w, (part.len() / row) as u32, part);
                            (bind, (i as u32 * PIECE) as f32)
                        };
                        Entry::Ready { bind: pixels.chunks(row * PIECE as usize).enumerate().map(piece).collect(), w: w as f32, h: h as f32, used: self.frame }
                    }
                    None => Entry::Failed,
                };
            }
        }
        if self.cache.len() > KEEP {
            let old = self.frame.saturating_sub(120);
            self.cache.retain(|_, e| !matches!(e, Entry::Ready { used, .. } if *used < old));
        }
    }

    pub fn look(&mut self, path: &str, full: bool) -> Look {
        let frame = self.frame;
        match self.cache.entry((path.to_string(), full)).or_insert(Entry::Wanted) {
            Entry::Ready { w, h, used, .. } => {
                *used = frame;
                Look::Ready(*w, *h)
            }
            Entry::Failed => Look::Failed,
            _ => Look::Wait,
        }
    }

    pub fn push(&mut self, path: &str, full: bool, rect: [f32; 4], clip: [f32; 4], radius: f32) {
        let key = (path.to_string(), full);
        let Some(Entry::Ready { bind, h, .. }) = self.cache.get(&key) else { return };
        // 块和块接在整的一格上，中间不留缝
        let at = |row: f32| if row == 0.0 { rect[1] } else { (rect[1] + rect[3] * row / h).round() };
        for (i, (_, from)) in bind.iter().enumerate().take(MAX.saturating_sub(self.draws.len())) {
            let (top, bottom) = (at(*from), bind.get(i + 1).map_or(rect[1] + rect[3], |next| at(next.1)));
            self.draws.push(((key.clone(), i), self.top, Inst { rect: [rect[0], top, rect[2], bottom - top], clip, radius, _pad: [0.0; 3] }));
        }
    }

    /// 网页来了一张新的（base64）：后台解，解不过来的跳过
    pub fn live(&mut self, data: String) {
        self.watched = true;
        if self.solving {
            self.next = Some(data);
            return;
        }
        self.solving = true;
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            use base64::Engine;
            let image = base64::prelude::BASE64_STANDARD.decode(data).ok().and_then(|b| guarded(|| decode(&b, (3840, 3840))));
            let _ = tx.send(Decoded { key: (LIVE.into(), false), image });
            wake();
        });
    }

    fn put_live(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, w: u32, h: u32, pixels: &[u8]) {
        if let Some((_, _, texture)) = self.live.as_ref().filter(|l| (l.0, l.1) == (w, h)) {
            return fill(queue, texture, w, h, pixels);
        }
        let (texture, bind) = upload(device, queue, &self.layout, &self.sampler, w, h, pixels);
        self.live = Some((w, h, texture));
        self.cache.insert((LIVE.into(), false), Entry::Ready { bind: vec![(bind, 0.0)], w: w as f32, h: h as f32, used: u64::MAX });
    }

    /// 有画面没有、多大
    pub fn live_size(&self) -> Option<(f32, f32)> {
        self.live.as_ref().map(|l| (l.0 as f32, l.1 as f32))
    }

    /// 不看了、换了一个网页
    pub fn drop_live(&mut self) {
        (self.live, self.next, self.watched) = (None, None, false);
        self.cache.remove(&(LIVE.to_string(), false));
    }

    /// 那张换过了：再读一遍
    pub fn forget(&mut self, path: &str) {
        self.cache.retain(|k, _| k.0 != path);
    }

    /// 放大看的关掉了：那张大的不留
    pub fn drop_full(&mut self) {
        self.raw = None;
        self.cache.retain(|k, _| !k.1);
    }

    /// 放大看的那张，不缩
    pub fn raw(&self) -> Option<(u32, u32, Vec<u8>)> {
        let bytes = self.raw.as_ref()?;
        guarded(|| decode(bytes, (u32::MAX, u32::MAX)))
    }

    /// 还没去读的
    pub fn wanted(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for (key, entry) in &mut self.cache {
            if matches!(entry, Entry::Wanted) {
                *entry = Entry::Loading;
                if !out.contains(&key.0) {
                    out.push(key.0.clone());
                }
            }
        }
        out
    }

    /// 读到了（没读成是 None）：后台解码
    pub fn loaded(&mut self, path: &str, bytes: Option<Vec<u8>>) {
        let keys: Vec<Key> = self.cache.iter().filter(|(k, e)| k.0 == path && matches!(e, Entry::Loading)).map(|(k, _)| k.clone()).collect();
        let Some(bytes) = bytes else {
            for key in keys {
                self.cache.insert(key, Entry::Failed);
            }
            return;
        };
        if keys.iter().any(|k| k.1) {
            self.raw = Some(bytes.clone());
        }
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            for key in keys {
                // 坏图让解码的库崩了也只是这张看不了
                let image = guarded(|| decode(&bytes, if key.1 { (FULL, FULL) } else { THUMB }));
                let _ = tx.send(Decoded { key, image });
            }
            wake();
        });
    }

    pub fn upload(&self, queue: &wgpu::Queue, screen: [f32; 2], scale: f32) {
        if self.draws.is_empty() {
            return;
        }
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&[screen[0], screen[1], scale, 0.0]));
        let all: Vec<Inst> = self.draws.iter().map(|d| d.2).collect();
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&all));
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, top: bool) {
        for (i, ((key, piece), ..)) in self.draws.iter().enumerate().filter(|(_, d)| d.1 == top) {
            let Some(Entry::Ready { bind, .. }) = self.cache.get(key) else { continue };
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_bind_group(1, &bind[*piece].0, &[]);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            pass.draw(0..4, i as u32..i as u32 + 1);
        }
    }
}

fn upload(device: &wgpu::Device, queue: &wgpu::Queue, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, w: u32, h: u32, pixels: &[u8]) -> (wgpu::Texture, wgpu::BindGroup) {
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("picture"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    fill(queue, &texture, w, h, pixels);
    let view = texture.create_view(&Default::default());
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("picture"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    });
    (texture, bind)
}

fn fill(queue: &wgpu::Queue, texture: &wgpu::Texture, w: u32, h: u32, pixels: &[u8]) {
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    queue.write_texture(texture.as_image_copy(), pixels, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None }, size);
}

/// iPhone 拍的 HEIC 这些：这里解不了，Mac 上请系统转
pub fn foreign_name(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    ["heic", "heif", "avif", "tif", "tiff"].contains(&ext.as_str())
}

fn foreign(bytes: &[u8]) -> bool {
    bytes.get(4..8) == Some(b"ftyp") || bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*")
}

/// 转成 JPG（只有 Mac 会）。要几百毫秒：别在画界面的线程上叫
pub fn to_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let from = std::env::temp_dir().join(format!("edith-{}", crate::proto::new_id()));
    let to = from.with_extension("jpg");
    let run = std::fs::write(&from, bytes).ok().and_then(|_| std::process::Command::new("/usr/bin/sips").args(["-s", "format", "jpeg"]).arg(&from).arg("--out").arg(&to).output().ok());
    let made = std::fs::read(&to).ok().filter(|_| run.is_some_and(|o| o.status.success()));
    let _ = (std::fs::remove_file(&from), std::fs::remove_file(&to));
    made
}

/// 长截图：整张放进窗口就看不清了
pub fn tall(w: f32, h: f32) -> bool {
    h > w * 2.5
}

/// 解码、转正（照片里记的方向）、缩到用得着的大小
fn decode(bytes: &[u8], (w, h): (u32, u32)) -> Option<(u32, u32, Vec<u8>)> {
    use image::ImageDecoder;
    let made = if foreign(bytes) { to_jpeg(bytes)? } else { Vec::new() };
    let bytes = if made.is_empty() { bytes } else { &made };
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?;
    let turn = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(turn);
    let (mut w, mut h) = (w, h);
    if tall(image.width() as f32, image.height() as f32) {
        if (w, h) == THUMB {
            // 整张缩小就成了一条线：小图只要最上面一截
            image = image.crop_imm(0, 0, image.width(), image.width() * 3 / 2);
        } else if w == FULL {
            let all = u64::from(image.width()) * u64::from(image.height());
            h = (f64::from(image.height()) * (TALL as f64 / all as f64).sqrt().min(1.0)) as u32;
            w = FULL;
        }
    }
    if image.width() > w || image.height() > h {
        image = image.resize(w, h, image::imageops::FilterType::Triangle);
    }
    let image = image.into_rgba8();
    Some((image.width(), image.height(), image.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_and_refuses_junk() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1000, 100, image::Rgba([9, 8, 7, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let (w, h, pixels) = decode(png.get_ref(), THUMB).unwrap();
        assert_eq!((w, h), (THUMB.0, THUMB.0 / 10));
        assert_eq!(&pixels[..4], [9, 8, 7, 255]);
        assert_eq!(decode(png.get_ref(), (FULL, FULL)).unwrap().0, 1000);
        // 长截图：小图是最上面一截，放大看的不缩高度
        let mut long = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(1000, 9000).write_to(&mut long, image::ImageFormat::Png).unwrap();
        let (w, h, _) = decode(long.get_ref(), THUMB).unwrap();
        assert!(w * 3 / 2 == h || w * 3 / 2 == h + 1, "{w}×{h}");
        let (w, h, _) = decode(long.get_ref(), (FULL, FULL)).unwrap();
        assert_eq!((w, h), (1000, 9000));
        assert!(decode(b"\x89PNG\r\n\x1a\nxxxx", THUMB).is_none() && decode(b"", THUMB).is_none());
    }
}
