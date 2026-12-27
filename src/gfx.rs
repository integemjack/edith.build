//! GPU 初始化、圆角矩形（实例化，SDF 抗锯齿）、截图。
//! 坐标一律用逻辑像素，乘缩放比交给着色器。

use std::cell::{OnceCell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use bytemuck::{Pod, Zeroable};
use winit::window::Window;

pub struct Gpu {
    #[allow(dead_code)]
    pub instance: wgpu::Instance, // 留着：画面靠它活着
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// 空的：窗口收起来了（shade::tuck），叫回来换上新的
    surface: Option<wgpu::Surface<'static>>,
    pub config: wgpu::SurfaceConfiguration,
    pub can_capture: bool,
    pub adapter_name: String,
    /// 没有显卡，画面靠 CPU 算（虚拟机、远程桌面）
    pub soft: bool,
    /// 窗口能透（frame::glass 摆好了后面那层）
    pub clear: bool,
    /// 画布的角能切成透的（Wayland）
    pub cuts: bool,
    /// 显卡设备没了（驱动更新、崩了重来）：上面的东西全作废，要重来一遍（regain）
    pub lost: Arc<AtomicBool>,
    display: winit::event_loop::OwnedDisplayHandle,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Gpu {
    /// wake：设备没了时叫醒窗口
    pub fn new(window: &Arc<Window>, display: winit::event_loop::OwnedDisplayHandle, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Gpu, String> {
        let gpu = pollster::block_on(Gpu::open(window, display, wake, None))?;
        gpu.configure();
        Ok(gpu)
    }

    /// 从头再来一遍
    pub fn regain(&mut self, window: &Arc<Window>) -> Result<(), String> {
        let new = pollster::block_on(Gpu::open(window, self.display.clone(), self.wake.clone(), Some(self.clear)))?;
        drop(std::mem::replace(self, new)); // 旧的先放手：一个窗口只能有一份画面
        self.configure();
        Ok(())
    }

    async fn open(window: &Arc<Window>, display: winit::event_loop::OwnedDisplayHandle, wake: Arc<dyn Fn() + Send + Sync>, clear: Option<bool>) -> Result<Gpu, String> {
        let mut about = wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(display.clone()));
        // Windows 上只用 DX12（总是有的）。Vulkan 拉窗口大小时，新露出来的边先是白的；备着 OpenGL 会在一个不收消息的
        // 线程上藏一个窗口：系统挨个通知窗口时（换输入法、改放大比例）等不到它回话，我们就跟着卡死
        if cfg!(windows) && std::env::var_os("WGPU_BACKEND").is_none() {
            about.backends = wgpu::Backends::DX12;
        }
        // 系统的按钮从画布底下透上来：平常的画布是不透的
        if crate::frame::merged() {
            about.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
        }
        let instance = wgpu::Instance::new(about);
        let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(|e| e.to_string())?;
        let info = adapter.get_info();
        let (adapter_name, soft) = (info.name, info.device_type == wgpu::DeviceType::Cpu);
        let (device, queue) = adapter.request_device(&wgpu::DeviceDescriptor::default()).await.map_err(|e| e.to_string())?;
        let lost = Arc::new(AtomicBool::new(false));
        let (flag, call) = (lost.clone(), wake.clone());
        device.set_device_lost_callback(move |why, said| {
            if !flag.swap(true, Ordering::Relaxed) {
                eprintln!("显卡设备没了（{why:?}）：{said}");
                call();
            }
        });
        // 缺省是崩掉。显存不够也从头来；别的说几次，少画一笔比没了强
        let (flag, call, said) = (lost.clone(), wake.clone(), AtomicUsize::new(0));
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            if said.fetch_add(1, Ordering::Relaxed) < 5 {
                eprintln!("画面出错：{e}");
            }
            if matches!(e, wgpu::Error::OutOfMemory { .. }) && !flag.swap(true, Ordering::Relaxed) {
                call();
            }
        }));
        let caps = surface.get_capabilities(&adapter);
        let format = caps.formats.iter().copied().find(|f| f.is_srgb()).unwrap_or(caps.formats[0]);
        let can_capture = caps.usages.contains(wgpu::TextureUsages::COPY_SRC);
        let size = window.inner_size();
        // 画的都是预乘过的，PostMultiplied 在 Metal 上也按预乘的合
        let glass = [wgpu::CompositeAlphaMode::PreMultiplied, wgpu::CompositeAlphaMode::PostMultiplied].into_iter().find(|m| crate::frame::GLASS && caps.alpha_modes.contains(m));
        let clear = clear.unwrap_or_else(|| glass.is_some() && crate::frame::glass(window));
        // OpenGL 上 wgpu 一律报不能透，其实要的就是带透明的画布（sRGB 的都是），写进去的桌面认
        let premultiplied = (cfg!(target_os = "linux") || crate::frame::merged()) && caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied);
        let cuts = premultiplied || cfg!(target_os = "linux") && info.backend == wgpu::Backend::Gl && format.is_srgb();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | if can_capture { wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() },
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: if premultiplied { wgpu::CompositeAlphaMode::PreMultiplied } else { glass.filter(|_| clear).unwrap_or(wgpu::CompositeAlphaMode::Opaque) },
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        Ok(Gpu { instance, device, queue, surface: Some(surface), config, can_capture, adapter_name, soft, clear, cuts, lost, display, wake })
    }

    /// 换到这个窗口上画
    #[cfg(target_os = "linux")]
    pub fn onto(&mut self, window: &Arc<Window>) -> Result<(), String> {
        self.surface = Some(self.instance.create_surface(window.clone()).map_err(|e| e.to_string())?);
        let size = window.inner_size();
        self.resize(size.width, size.height);
        Ok(())
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.config.width = w.max(1);
        self.config.height = h.max(1);
        self.configure();
    }

    pub fn configure(&self) {
        if let Some(s) = &self.surface {
            s.configure(&self.device, &self.config);
        }
    }

    /// 下一帧画在哪
    pub fn frame(&self) -> wgpu::CurrentSurfaceTexture {
        self.surface.as_ref().map_or(wgpu::CurrentSurfaceTexture::Occluded, |s| s.get_current_texture())
    }

    /// 不再碰这个窗口：交出去的都画完了才放手
    #[cfg(target_os = "linux")]
    pub fn leave(&mut self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        self.surface = None;
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        self.lost.store(true, Ordering::Relaxed); // 自己放手的，不用说
    }
}

/// sRGB 十六进制颜色 → 线性（表面是 sRGB 格式，着色器里输出线性）
pub fn rgba(hex: u32, a: f32) -> [f32; 4] {
    let hex = crate::look::hex(hex);
    let f = |c: u32| {
        let v = c as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    [f((hex >> 16) & 255), f((hex >> 8) & 255), f(hex & 255), a]
}

/// 铺在底上的淡淡一层颜色：混色按线性光算，深色底上同样的比例会亮得多，收着点
pub fn tint(hex: u32, a: f32) -> [f32; 4] {
    rgba(hex, if crate::look::dark() { a * 0.3 } else { a })
}

/// 微透的底：系统按编码后的颜色合成，这里写的是线性的，先折回去，叠出来才是这个颜色
pub fn sheer(hex: u32, a: f32) -> [f32; 4] {
    let [r, g, b, _] = rgba(hex, 1.0);
    let encode = |v: f32| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    let decode = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let one = |v: f32| decode(encode(v) * a) / a;
    [one(r), one(g), one(b), a]
}

/// 叠了一层黑以后（还剩多少）是什么颜色
#[cfg(any(windows, test))]
pub fn darker(hex: u32, left: f32) -> u32 {
    let encode = |v: f32| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    rgba(hex, 1.0)[..3].iter().fold(0, |all, v| all << 8 | (encode(v * left) * 255.0).round() as u32)
}

/// 整块切掉（Cuts）
#[cfg(any(windows, test))]
pub fn hole(r: [f32; 4]) -> Quad {
    Quad::new(r[0], r[1], r[2], r[3], [0.0; 4], 0.0, [r[0], r[1], r[0] + r[2], r[1] + r[3]])
}

pub const NO_CLIP: [f32; 4] = [-1e6, -1e6, 1e6, 1e6];

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable, Debug)]
pub struct Quad {
    pub rect: [f32; 4],
    pub color: [f32; 4],
    pub clip: [f32; 4],
    pub radius: f32,
    /// 大于 0：只画这么宽的一圈边
    pub line: f32,
    pub _pad: [f32; 2],
}

impl Quad {
    pub fn new(x: f32, y: f32, w: f32, h: f32, color: [f32; 4], radius: f32, clip: [f32; 4]) -> Quad {
        Quad { rect: [x, y, w, h], color, clip, radius, line: 0.0, _pad: [0.0; 2] }
    }

    /// 一块实心的
    pub fn fill(r: [f32; 4], color: u32, radius: f32, clip: [f32; 4]) -> Quad {
        Quad::new(r[0], r[1], r[2], r[3], rgba(color, 1.0), radius, clip)
    }

    /// 边对到屏幕的像素上：放大 1.25、1.5 倍时细线不会摊成两行、一根深一根浅。细的（至少一行）、方的（圆点不能扁）按多大取整，别的四边各自取整，挨着的不留缝
    fn snapped(mut self, s: f32) -> Quad {
        let even = (self.rect[2] - self.rect[3]).abs() < 0.01;
        for i in 0..2 {
            let (from, size) = (self.rect[i] * s, self.rect[i + 2] * s);
            if size < 0.5 {
                continue;
            }
            let whole = |v: f32| (v + 0.501).floor(); // 正好一半的（1.25 倍时常有）都往一边去，不看算出来的零头
            let a = whole(from);
            let b = if size < 3.5 || even { a + whole(size).max(1.0) } else { whole(from + size) };
            (self.rect[i], self.rect[i + 2]) = (a / s, (b - a) / s);
        }
        self
    }
}

/// 一根细线多粗：在这块屏幕上是整数行
pub fn hair(s: f32) -> f32 {
    (s + 0.501).floor().max(1.0) / s
}

/// 垫在下面当边框的，比 r 大一圈
pub fn rim(r: [f32; 4], s: f32, radius: f32, clip: [f32; 4]) -> Quad {
    let e = hair(s);
    Quad::new(r[0] - e, r[1] - e, r[2] + e * 2.0, r[3] + e * 2.0, rgba(crate::look::FILL3, 1.0), radius + e, clip)
}

/// w×h 四个角上的圆弧，每块只露自己那四分之一。line：0 是实心的
pub fn arcs(w: f32, h: f32, r: f32, color: [f32; 4], line: f32) -> [Quad; 4] {
    let d = r * 2.0;
    [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(right, low)| {
        let (x, y) = ((w - d) * right, (h - d) * low);
        let (cx, cy) = (x + r * right, y + r * low);
        Quad { line, ..Quad::new(x, y, d, d, color, r, [cx, cy, cx + r, cy + r]) }
    })
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct QuadUniform {
    screen: [f32; 2],
    scale: f32,
    _pad: f32,
}

const QUAD_WGSL: &str = r#"
struct U { screen: vec2<f32>, scale: f32, _p: f32 };
@group(0) @binding(0) var<uniform> u: U;
struct I { @location(0) rect: vec4<f32>, @location(1) color: vec4<f32>, @location(2) clip: vec4<f32>, @location(3) radius: f32, @location(4) line: f32 };
struct O {
  @builtin(position) pos: vec4<f32>,
  @location(0) p: vec2<f32>,
  @location(1) color: vec4<f32>,
  @location(2) rect: vec4<f32>,
  @location(3) clip: vec4<f32>,
  @location(4) radius: f32,
  @location(5) line: f32,
};
@vertex fn vs(@builtin(vertex_index) vi: u32, i: I) -> O {
  let c = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
  // 往外多画半个像素，抗锯齿的边不被切掉
  let grow = 0.5 / u.scale;
  let p = i.rect.xy - vec2<f32>(grow) + c * (i.rect.zw + vec2<f32>(2.0 * grow));
  var o: O;
  o.pos = vec4<f32>(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
  o.p = p; o.color = i.color; o.rect = i.rect; o.clip = i.clip; o.radius = i.radius; o.line = i.line;
  return o;
}
@fragment fn fs(o: O) -> @location(0) vec4<f32> {
  if (o.p.x < o.clip.x || o.p.y < o.clip.y || o.p.x > o.clip.z || o.p.y > o.clip.w) { discard; }
  let half = o.rect.zw * 0.5;
  let r = min(o.radius, min(half.x, half.y));
  let q = abs(o.p - (o.rect.xy + half)) - half + vec2<f32>(r);
  let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
  let hole = select(1.0, clamp(0.5 + (d + o.line) * u.scale, 0.0, 1.0), o.line > 0.0);
  let a = clamp(0.5 - d * u.scale, 0.0, 1.0) * hole * o.color.a;
  return vec4<f32>(o.color.rgb * a, a);
}
"#;

/// 盖在下面的上（颜色都先乘过不透明度）
pub const OVER: wgpu::BlendState = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;

/// 装 n 个实例的
pub fn instances<I>(device: &wgpu::Device, n: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (n.max(1) * std::mem::size_of::<I>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// 编着色器慢（Windows 上几个加起来半秒多）：各在自己的线程里编，窗口不等
pub struct Later {
    made: OnceCell<wgpu::RenderPipeline>,
    making: RefCell<Option<std::thread::JoinHandle<wgpu::RenderPipeline>>>,
}

impl Later {
    fn new(make: impl FnOnce() -> wgpu::RenderPipeline + Send + 'static) -> Later {
        Later { made: OnceCell::new(), making: RefCell::new(Some(std::thread::spawn(make))) }
    }

    /// 没编好就等
    pub fn get(&self) -> &wgpu::RenderPipeline {
        self.made.get_or_init(|| self.making.take().expect("编过了").join().unwrap_or_else(|why| std::panic::resume_unwind(why)))
    }

    pub fn ready(&self) -> bool {
        self.made.get().is_some() || self.making.borrow().as_ref().is_some_and(|t| t.is_finished())
    }
}

/// 方块、图、立体图标、3D 总览都这样画：一个实例（I）一块四个角的带子，第 0 组是每帧改的那点数（U）；more 是另外要的一组
pub fn pipeline<U, I>(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    name: &'static str,
    wgsl: impl Into<std::borrow::Cow<'static, str>>,
    attributes: &[wgpu::VertexAttribute],
    blend: wgpu::BlendState,
    more: Option<&wgpu::BindGroupLayout>,
) -> (Later, wgpu::Buffer, wgpu::BindGroup) {
    let uniform = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(name),
        size: std::mem::size_of::<U>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let base = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(name),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        }],
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(name),
        layout: &base,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
    });
    let groups: Vec<_> = std::iter::once(&base).chain(more).map(Some).collect();
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { bind_group_layouts: &groups, ..Default::default() });
    let (device, wgsl, attributes) = (device.clone(), wgsl.into(), attributes.to_vec());
    let array_stride = std::mem::size_of::<I>() as u64;
    let pipeline = Later::new(move || {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(name), source: wgpu::ShaderSource::Wgsl(wgsl) });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(name),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride, step_mode: wgpu::VertexStepMode::Instance, attributes: &attributes })],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            cache: None,
            multiview_mask: None,
        })
    });
    (pipeline, uniform, bind)
}

const QUAD_ATTRS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32, 4 => Float32];

pub struct QuadRenderer {
    pipeline: Later,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    instances: wgpu::Buffer,
    capacity: usize,
    snapped: Vec<Quad>,
    pub count: usize,
}

impl QuadRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> QuadRenderer {
        let (pipeline, uniform, bind) = pipeline::<QuadUniform, Quad>(device, format, "quad", QUAD_WGSL, &QUAD_ATTRS, OVER, None);
        let capacity = 4096;
        let instances = instances::<Quad>(device, capacity);
        QuadRenderer { pipeline, uniform, bind, instances, capacity, snapped: Vec::new(), count: 0 }
    }

    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, screen: [f32; 2], scale: f32, quads: &[Quad]) {
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&QuadUniform { screen, scale, _pad: 0.0 }));
        if quads.len() > self.capacity {
            self.capacity = quads.len().next_power_of_two();
            self.instances = instances::<Quad>(device, self.capacity);
        }
        if !quads.is_empty() {
            self.snapped.clear();
            self.snapped.extend(quads.iter().map(|q| q.snapped(scale)));
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&self.snapped));
        }
        self.count = quads.len();
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, range: std::ops::Range<usize>) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(self.pipeline.get());
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..4, range.start as u32..range.end as u32);
    }
}

/// 全画完以后切掉的：窗口的四个角（圆弧外面乘成透的），或者整块一个洞
pub struct Cuts {
    pipeline: Later,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    each: wgpu::Buffer,
    count: u32,
}

impl Cuts {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Cuts {
        // 同方块，只是拿它去乘画布上已经有的。桌面按编码后的颜色合成，画布上是线性的：颜色乘的那份先折回去
        let wgsl = QUAD_WGSL.replace("vec4<f32>(o.color.rgb * a, a)", "vec4<f32>(vec3<f32>(select(pow((a + 0.055) / 1.055, 2.4), a / 12.92, a < 0.04045)), a)");
        let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add };
        let (pipeline, uniform, bind) = pipeline::<QuadUniform, Quad>(device, format, "corners", wgsl, &QUAD_ATTRS, wgpu::BlendState { color: keep, alpha: keep }, None);
        Cuts { pipeline, uniform, bind, each: instances::<Quad>(device, 4), count: 0 }
    }

    /// 最多四块
    pub fn upload(&mut self, queue: &wgpu::Queue, screen: [f32; 2], scale: f32, cuts: &[Quad]) {
        self.count = cuts.len().min(4) as u32;
        let cuts: Vec<Quad> = cuts.iter().take(4).map(|q| q.snapped(scale)).collect();
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&QuadUniform { screen, scale, _pad: 0.0 }));
        queue.write_buffer(&self.each, 0, bytemuck::cast_slice(&cuts));
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.count > 0 {
            pass.set_pipeline(self.pipeline.get());
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_vertex_buffer(0, self.each.slice(..));
            pass.draw(0..4, 0..self.count);
        }
    }
}

/// 把这一帧的画面拷出来存 PNG（表面支持 COPY_SRC 时）
pub fn capture(gpu: &Gpu, texture: &wgpu::Texture, path: &str) {
    let (w, h) = (gpu.config.width, gpu.config.height);
    let bpr = (w * 4).div_ceil(256) * 256;
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("capture"),
        size: (bpr * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = gpu.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bpr), rows_per_image: Some(h) } },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    gpu.queue.submit(Some(enc.finish()));
    let slice = buf.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    let data = slice.get_mapped_range().expect("map capture");
    let bgra = matches!(gpu.config.format, wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Bgra8Unorm);
    // 透的地方后面是什么这里看不到：微透的当是侧边栏的底色；系统的按钮那一块，当是标题行的
    let side = crate::look::hex(if crate::frame::merged() { crate::look::BG } else { crate::look::SIDE });
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let row = &data[(y * bpr) as usize..(y * bpr + w * 4) as usize];
        for px in row.as_chunks::<4>().0 {
            let [r, g, b] = if bgra { [px[2], px[1], px[0]] } else { [px[0], px[1], px[2]] };
            let on = |v: u8, shift: u32| v.saturating_add(((side >> shift & 255) * (255 - px[3] as u32) / 255) as u8);
            rgba.extend_from_slice(&[on(r, 16), on(g, 8), on(b, 0), 255]);
        }
    }
    drop(data);
    let file = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut wr| wr.write_image_data(&rgba)).expect("write png");
    eprintln!("截图：{path}（{w}×{h}）");
}

/// 剪贴板里的图（RGBA）→ PNG
pub fn png(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut wr| wr.write_image_data(rgba)).map_err(|e| format!("图片存不了：{e}"))?;
    Ok(out)
}

/// 画一张不上屏幕的，拿回来看（RGBA）
#[cfg(test)]
pub fn offscreen(device: &wgpu::Device, queue: &wgpu::Queue, (w, h): (u32, u32), back: wgpu::Color, draw: impl FnOnce(&mut wgpu::RenderPass<'_>)) -> Vec<u8> {
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let stride = (w * 4).div_ceil(256) * 256;
    let got = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (stride * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    draw(&mut enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(back), store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    }));
    enc.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &got, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) } },
        size,
    );
    queue.submit(Some(enc.finish()));
    got.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let data = got.slice(..).get_mapped_range().unwrap();
    (0..h).flat_map(|y| data[(y * stride) as usize..(y * stride + w * 4) as usize].to_vec()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 系统的按钮那一块全透，外面一点没动；暗下去的颜色和画布上叠出来的一样
    #[test]
    fn a_hole_is_a_hole() {
        assert_eq!((darker(0xFFFFFF, 1.0), darker(0x1F1E1C, 1.0), darker(0xFFFFFF, 0.0)), (0xFFFFFF, 0x1F1E1C, 0));
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else { return };
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let (mut c, mut q) = (Cuts::new(&device, format), QuadRenderer::new(&device, format));
        for (scale, w, h) in [(1.0, 200, 60), (1.25, 251, 77), (1.5, 301, 90)] {
            let screen = [w as f32 / scale, h as f32 / scale];
            q.upload(&device, &queue, screen, scale, &[Quad::new(0.0, 0.0, screen[0], screen[1], rgba(0, 0.28), 0.0, NO_CLIP)]);
            c.upload(&queue, screen, scale, &[hole([screen[0] - 100.0, 0.0, 100.0, 35.0])]);
            let got = offscreen(&device, &queue, (w, h), wgpu::Color::WHITE, |pass| {
                q.draw(pass, 0..1);
                c.draw(pass);
            });
            let at = |x: u32, y: u32| &got[((y * w + x) * 4) as usize..][..4];
            let (left, low) = (w - (100.0 * scale) as u32, (35.0 * scale) as u32);
            assert_eq!((at(w - 1, 0), at(left + 1, low - 2)), (&[0; 4][..], &[0; 4][..]), "{scale}");
            let dim = darker(0xFFFFFF, 0.72).to_be_bytes();
            for (x, y) in [(left - 2, 0), (w - 1, low + 1), (0, h - 1)] {
                let near = at(x, y)[..3].iter().zip(&dim[1..]).all(|(a, b)| a.abs_diff(*b) < 2);
                assert!(near && at(x, y)[3] == 255, "{scale} {x},{y} {:?}", at(x, y));
            }
        }
    }

    /// 切过以后角上是透的、里面一点没动；边上一半透的，叠到桌面上不发亮（没有显卡的机器跳过）
    #[test]
    fn corners_are_cut_clean() {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else { return };
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let mut c = Cuts::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
        for (scale, w, h) in [(1.0, 80, 60), (1.25, 101, 77), (1.5, 131, 90), (2.0, 160, 121)] {
            c.upload(&queue, [w as f32 / scale, h as f32 / scale], scale, &arcs(w as f32 / scale, h as f32 / scale, 10.0, [1.0; 4], 0.0));
            let got = offscreen(&device, &queue, (w, h), wgpu::Color::WHITE, |pass| c.draw(pass));
            let at = |x: u32, y: u32| <[u8; 4]>::try_from(&got[((y * w + x) * 4) as usize..][..4]).unwrap();
            let r = (10.0 * scale) as u32;
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                assert_eq!(at(x, y), [0; 4], "{scale} {x},{y}");
            }
            for (x, y) in [(r + 1, 0), (0, r + 1), (w / 2, h / 2), (w - 1, h - r - 2), (r, r), (w - r - 1, h - r - 1)] {
                assert_eq!(at(x, y), [255; 4], "{scale} {x},{y}");
            }
            // 四个角一个样
            for (x, y) in (0..r).flat_map(|x| (0..r).map(move |y| (x, y))) {
                let [a, b, c, d] = [at(x, y), at(w - 1 - x, y), at(x, h - 1 - y), at(w - 1 - x, h - 1 - y)].map(|p| p[3] as i32);
                assert!([b, c, d].iter().all(|v| (v - a).abs() <= 2), "{scale} {x},{y}：{a} {b} {c} {d}");
            }
            // 白的按预乘的写：颜色和不透明度一样大
            assert!(got.as_chunks::<4>().0.iter().all(|p| (p[0] as i32 - p[3] as i32).abs() <= 2), "{scale}");
        }
    }

    #[test]
    fn lines_land_on_pixels() {
        for s in [1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5] {
            for y in 0..400 {
                let y = y as f32 * 0.37;
                let q = |y: f32, h: f32| Quad::new(3.0, y, 50.0, h, [0.0; 4], 0.0, NO_CLIP).snapped(s).rect;
                let whole = |v: f32| (v * s - (v * s).round()).abs() < 0.01;
                // 哪儿的线都一样粗
                let line = q(y, 1.0);
                assert!(whole(line[1]) && ((line[3] - hair(s)) * s).abs() < 0.01, "{s} {y}");
                // 框里外两层，上下的边一样粗
                let (out, inn) = (q(y, 30.0), q(y + hair(s), 30.0 - hair(s) * 2.0));
                assert!((inn[1] - out[1] - hair(s)).abs() < 0.01 && (out[1] + out[3] - inn[1] - inn[3] - hair(s)).abs() < 0.01, "{s} {y}");
                // 圆点不扁
                let dot = Quad::new(y * 1.7, y, 7.0, 7.0, [0.0; 4], 3.5, NO_CLIP).snapped(s).rect;
                assert!((dot[2] - dot[3]).abs() < 0.01, "{s} {y}");
                // 挨着的两块不留缝、不重叠
                let (a, b) = (q(y, 20.0), q(y + 20.0, 20.0));
                assert!((a[1] + a[3] - b[1]).abs() < 0.01, "{s} {y}");
            }
        }
    }
}
