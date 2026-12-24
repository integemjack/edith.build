//! 立体图标：在想、读、写、跑命令……各是一个 3D 形体，着色器里现算（距离场 + 光照），不是图片。
//! 换状态时形体自己变过去：前一个熔成一滴、转一圈，长成下一个。
//! 只有它们在动时不重摆界面：上一帧摆好的留着，换个时间再画一遍（main.rs 的 spin）。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use bytemuck::{Pod, Zeroable};

/// 次序和着色器里的 shape() 对着
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u32)]
pub enum Shape {
    #[default]
    Think,
    Read,
    Write,
    Run,
    Search,
    Web,
    Text,
    Team,
    Wait,
    Hear,
    Done,
    Fail,
    Image,
    Tool,
    Memory,
    Folder,
    Clock,
    Key,
}

/// 一行前面放哪个、还在干吗、没成吗
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Sign {
    pub shape: Shape,
    pub run: bool,
    pub bad: bool,
}

/// 这个工具是哪一类
pub fn of_tool(name: &str) -> Shape {
    let (owner, action) = name.split_once("__").unwrap_or(("", name));
    if !owner.is_empty() && !owner.starts_with("friday") {
        return Shape::Tool;
    }
    match action {
        "read_file" | "read_history" | "read_agent_log" | "use_skill" => Shape::Read,
        "write_file" | "edit_file" => Shape::Write,
        "list_directory" => Shape::Folder,
        "find_files" | "search_files" | "search_keywords" | "web_search" => Shape::Search,
        "run_shell" | "run_in_terminal" | "read_terminal" | "close_terminal" => Shape::Run,
        "fetch_url" => Shape::Web,
        _ if action.starts_with("browser") => Shape::Web,
        "delegate_task" | "run_parallel_tasks" | "run_workflow" | "rework_agent" | "message_agent" => Shape::Team,
        "save_memory" | "search_memory" => Shape::Memory,
        "generate_image" | "generate_video" => Shape::Image,
        "get_current_time" | "loop" => Shape::Clock,
        // 助手的
        "list_sessions" | "read_session" => Shape::Read,
        "create_session" | "send_to_session" | "manage_session" => Shape::Team,
        "send_voice" | "voiceprint" | "call_user" => Shape::Hear,
        "answer_question" | "resolve_approval" => Shape::Done,
        "ask_user" => Shape::Wait,
        "request_secret" => Shape::Key,
        _ => Shape::Tool,
    }
}

/// 变过去要多久、动起来和停下来各要多久（秒）。和着色器里的一样
const TURN: f32 = 0.55;
const EASE: f32 = 0.4;
/// 列表里停着的：换过一次，这么久以后才再换（秒）
const REST: f32 = 1.4;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable, Debug)]
struct Inst {
    rect: [f32; 4],
    clip: [f32; 4],
    /// 从哪个、变到哪个、什么时候开始变、什么时候动起来 / 停下来的
    shape: [f32; 4],
    /// 在动吗、没成吗、多不透明、动了多久（停下来那一刻的；在动的是从什么时候动起来的）
    look: [f32; 4],
}

/// 一个地方的图标现在到哪了
struct Pose {
    from: Shape,
    to: Shape,
    turned: f32,
    run: bool,
    flipped: f32,
    ran: f32,
    /// 上一次画是第几帧
    seen: u64,
}

pub struct Shapes {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    buffer: wgpu::Buffer,
    room: usize,
    all: Vec<Inst>,
    poses: HashMap<String, Pose>,
    t0: Instant,
    now: f32,
    frame: u64,
    /// 到这时候为止还有没变完、没停稳的
    busy_until: f32,
    running: bool,
    /// 有一个变完了还要接着变
    next: bool,
    /// 停着的什么时候该再换
    again: Option<f32>,
    drawn: [f32; 3],
    /// 不动：直接换（calm.rs）
    calm: bool,
    /// 画面靠 CPU 算：平时停着，换的时候才变，少几帧
    pub soft: bool,
}

impl Shapes {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Shapes {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("shapes"), source: wgpu::ShaderSource::Wgsl(WGSL.into()) });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shapes uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { bind_group_layouts: &[Some(&layout)], ..Default::default() });
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shapes"),
            layout: Some(&pl),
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
        Shapes {
            pipeline,
            uniform,
            bind,
            buffer: Self::make(device, 32),
            room: 32,
            all: Vec::new(),
            poses: HashMap::new(),
            t0: Instant::now(),
            now: 0.0,
            frame: 0,
            busy_until: 0.0,
            running: false,
            next: false,
            again: None,
            drawn: [1.0, 1.0, 1.0],
            calm: false,
            soft: false,
        }
    }

    /// 换了显卡设备：样子接着原来的
    pub fn renew(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat, soft: bool) {
        *self = Shapes { poses: std::mem::take(&mut self.poses), t0: self.t0, frame: self.frame, soft, ..Shapes::new(device, format) };
    }

    fn make(device: &wgpu::Device, n: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shapes"),
            size: (n * std::mem::size_of::<Inst>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// 从头摆一帧
    pub fn begin(&mut self) {
        self.calm = crate::calm::calm();
        if self.calm {
            self.poses.clear();
        }
        self.frame += 1;
        self.now = self.t0.elapsed().as_secs_f32();
        self.all.clear();
        (self.running, self.busy_until, self.next, self.again) = (false, 0.0, false, None);
    }

    /// 放一个。key：哪个地方的（换了形状就从原来那个变过去）；solid：多不透明
    pub fn put(&mut self, key: &str, sign: Sign, r: [f32; 4], clip: [f32; 4], solid: f32) {
        self.place(key, sign, r, clip, solid, false);
    }

    /// 放一个停着的：换了形状才动那一下。一列好多个、一直有人在干的地方用
    pub fn keep(&mut self, key: &str, shape: Shape, r: [f32; 4], clip: [f32; 4]) {
        self.place(key, Sign { shape, run: false, bad: false }, r, clip, 1.0, true);
    }

    fn place(&mut self, key: &str, sign: Sign, r: [f32; 4], clip: [f32; 4], solid: f32, keep: bool) {
        if r[1] > clip[3] || r[1] + r[3] < clip[1] || solid <= 0.0 {
            return;
        }
        let now = self.now;
        // 头一次看见的：就是这样，不用变；停着的不用记
        if !self.poses.contains_key(key) && (sign.run || keep) && !self.calm {
            let quiet = self.soft || keep;
            self.poses.insert(key.into(), Pose { from: sign.shape, to: sign.shape, turned: -9.0, run: !quiet, flipped: if quiet { -9.0 } else { now }, ran: now, seen: 0 });
        }
        let still = Pose { from: sign.shape, to: sign.shape, turned: -9.0, run: false, flipped: -9.0, ran: 0.0, seen: 0 };
        let pose = match self.poses.get_mut(key) {
            Some(p) => {
                p.seen = self.frame;
                let run = sign.run && !self.soft;
                // 变到一半不改主意：变完了再去下一个，不会跳
                let ready = p.turned + if keep { REST } else { TURN };
                if p.to != sign.shape && now >= ready {
                    (p.from, p.to, p.turned) = (p.to, sign.shape, now);
                }
                if p.to != sign.shape && keep {
                    self.again = Some(self.again.map_or(ready, |at| at.min(ready)));
                } else {
                    self.next = self.next || p.to != sign.shape;
                }
                if p.run != run {
                    (p.run, p.flipped, p.ran) = (run, now, if run { now } else { now - p.ran });
                }
                &*p
            }
            None => &still,
        };
        self.running |= pose.run;
        self.busy_until = self.busy_until.max(pose.turned + TURN).max(pose.flipped + EASE);
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        self.all.push(Inst {
            rect: r,
            clip,
            shape: [pose.from as u32 as f32, pose.to as u32 as f32, pose.turned, pose.flipped],
            look: [flag(pose.run), flag(sign.bad), solid, pose.ran],
        });
    }

    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, screen: [f32; 2], scale: f32) {
        let frame = self.frame;
        self.poses.retain(|_, p| p.seen == frame);
        if self.all.len() > self.room {
            self.room = self.all.len().next_power_of_two();
            self.buffer = Self::make(device, self.room);
        }
        if !self.all.is_empty() {
            queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.all));
        }
        self.drawn = [screen[0], screen[1], scale];
        self.tick(queue);
    }

    /// 只把时间往前拨
    pub fn tick(&mut self, queue: &wgpu::Queue) {
        self.now = self.t0.elapsed().as_secs_f32();
        let [w, h, scale] = self.drawn;
        queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&[w, h, scale, self.now]));
    }

    pub fn calm(&self) -> bool {
        self.calm
    }

    /// 还有在动的
    pub fn moving(&self) -> bool {
        !self.all.is_empty() && (self.running || self.changing())
    }

    /// 有正在变、正在停下来的
    pub fn changing(&self) -> bool {
        self.now < self.busy_until
    }

    /// 过多久有停着的要再换：到时候重摆一帧
    pub fn again(&self) -> Option<Duration> {
        self.again.map(|at| Duration::from_secs_f32((at - self.now).max(0.0) + 0.01))
    }

    /// 该接着变下一个了：得重摆一帧
    pub fn due(&self) -> bool {
        self.next && self.now >= self.busy_until
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.all.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        pass.draw(0..4, 0..self.all.len() as u32);
    }
}

const WGSL: &str = r#"
struct U { screen: vec2<f32>, scale: f32, time: f32 };
@group(0) @binding(0) var<uniform> u: U;
struct I { @location(0) rect: vec4<f32>, @location(1) clip: vec4<f32>, @location(2) shape: vec4<f32>, @location(3) look: vec4<f32> };
struct O {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) p: vec2<f32>,
  @location(2) @interpolate(flat) clip: vec4<f32>,
  @location(3) @interpolate(flat) shape: vec4<f32>,
  @location(4) @interpolate(flat) look: vec4<f32>,
  @location(5) @interpolate(flat) px: f32,
};
@vertex fn vs(@builtin(vertex_index) vi: u32, i: I) -> O {
  let c = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
  let p = i.rect.xy + c * i.rect.zw;
  var o: O;
  o.pos = vec4<f32>(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
  o.uv = vec2<f32>(c.x * 2.0 - 1.0, 1.0 - c.y * 2.0) * 1.08;
  o.p = p; o.clip = i.clip; o.shape = i.shape; o.look = i.look;
  o.px = 2.16 / (i.rect.z * u.scale); // 一个像素在形体那边多大
  return o;
}

const TAU = 6.2831853;
fn turn(p: vec2<f32>, a: f32) -> vec2<f32> { let c = cos(a); let s = sin(a); return vec2<f32>(c * p.x + s * p.y, c * p.y - s * p.x); }
fn ball(p: vec3<f32>, r: f32) -> f32 { return length(p) - r; }
fn rod(p: vec3<f32>, a: vec3<f32>, b: vec3<f32>, r: f32) -> f32 {
  let d = b - a; let q = p - a;
  return length(q - d * clamp(dot(q, d) / dot(d, d), 0.0, 1.0)) - r;
}
fn slab(p: vec3<f32>, h: vec3<f32>, r: f32) -> f32 { let q = abs(p) - h + vec3<f32>(r); return length(max(q, vec3<f32>(0.0))) + min(max(q.x, max(q.y, q.z)), 0.0) - r; }
fn hoop(p: vec3<f32>, r: f32, w: f32) -> f32 { return length(vec2<f32>(length(p.xy) - r, p.z)) - w; }
fn melt(a: f32, b: f32, k: f32) -> f32 { let h = max(k - abs(a - b), 0.0) / k; return min(a, b) - h * h * k * 0.25; }

// 一类一个形体，大约装在半径 1 的球里。t：在动时才走的时间
fn shape(k: u32, p: vec3<f32>, t: f32) -> f32 {
  switch k {
    case 0u: { // 在想：波浪环转着，中间的球一呼一吸
      let a = atan2(p.y, p.x) - t * 0.9;
      let w = 0.78 * cos(7.0 * a) + 0.22 * cos(3.0 * a + 0.6);
      let r = 0.25 + 0.045 * w;
      return min((length(vec2<f32>(length(p.xy) - 0.36 - r, p.z)) - r) * 0.8, ball(p, 0.27 + 0.035 * sin(t * 2.6)));
    }
    case 1u: { // 读：摊开的书，一页翻过去
      let q = vec3<f32>(abs(p.x), p.y, p.z);
      let c = vec3<f32>(turn(q.xz, 0.42), q.y);
      let cover = slab(vec3<f32>(c.x - 0.44, c.z, c.y + 0.12), vec3<f32>(0.44, 0.60, 0.10), 0.06);
      let f = fract(t * 0.55);
      let g = turn(p.xz, 0.42 + (3.14159 - 0.84) * smoothstep(0.15, 0.85, f));
      let page = slab(vec3<f32>(g.x - 0.40, p.y, g.y), vec3<f32>(0.38, 0.52, 0.035), 0.03);
      return min(cover, page);
    }
    case 2u: { // 写：一支笔，划来划去
      var q = p; q.x = q.x - 0.10 * sin(t * 7.0); q.y = q.y - 0.05 * sin(t * 14.0);
      let s = vec3<f32>(turn(q.xy, -0.72), q.z);
      let tip = clamp((s.y + 0.95) / 0.45, 0.0, 1.0);
      let body = max(length(s.xz) - 0.05 - 0.19 * tip, abs(s.y) - 0.92);
      let band = max(abs(length(s.xz) - 0.22) - 0.05, abs(s.y - 0.55) - 0.07);
      return min(body * 0.8 - 0.02, band);
    }
    case 3u: { // 跑命令：> 和一闪一闪的光标
      let a = 0.5 + 0.5 * cos(t * 5.0);
      let arrow = min(rod(p, vec3<f32>(-0.68, 0.52, 0.0), vec3<f32>(-0.10, 0.02, 0.0), 0.17), rod(p, vec3<f32>(-0.68, -0.48, 0.0), vec3<f32>(-0.10, 0.02, 0.0), 0.17));
      return min(arrow, rod(p, vec3<f32>(0.18, -0.50, 0.0), vec3<f32>(0.18 + 0.50 * a + 0.02, -0.50, 0.0), 0.15));
    }
    case 4u: { // 找：放大镜，绕小圈
      let q = p - 0.10 * vec3<f32>(cos(t * 3.0) - 1.0, sin(t * 3.0), 0.0);
      let c = q - vec3<f32>(-0.16, 0.16, 0.0);
      return melt(hoop(c, 0.46, 0.13), rod(c, vec3<f32>(0.40, -0.40, 0.0), vec3<f32>(0.80, -0.80, 0.0), 0.15), 0.12);
    }
    case 5u: { // 网页：转着的地球仪
      let q = vec3<f32>(turn(p.xz, t * 1.3 + 0.35), p.y);
      let g = vec3<f32>(q.x, q.z, q.y);
      let rings = min(min(hoop(g, 0.78, 0.085), hoop(g.zyx, 0.78, 0.085)), hoop(g.xzy, 0.78, 0.085));
      return min(rings, ball(p, 0.40));
    }
    case 6u: { // 在写回答：几行字往外长
      var d = 9.0;
      for (var i = 0; i < 3; i++) {
        let y = 0.48 - 0.48 * f32(i);
        let full = select(0.70, 0.18, i == 2);
        let l = mix(full, -0.45 + (full + 0.45) * (0.5 + 0.5 * sin(t * 3.0 - f32(i) * 1.1)), clamp(t, 0.0, 1.0));
        d = min(d, rod(p, vec3<f32>(-0.68, y, 0.0), vec3<f32>(l, y, 0.0), 0.155));
      }
      return d;
    }
    case 7u: { // 派子智能体：三个绕着一个
      var d = ball(p, 0.26);
      for (var i = 0; i < 3; i++) {
        let a = t * 1.7 + 1.5708 + f32(i) * TAU / 3.0;
        d = melt(d, ball(p - 0.66 * vec3<f32>(cos(a), sin(a), 0.35 * sin(a * 2.0)), 0.25), 0.22);
      }
      return d;
    }
    case 8u: { // 等你：感叹号，跳一跳
      let q = p - vec3<f32>(0.0, 0.10 * abs(sin(t * 3.2)), 0.0);
      let w = 0.15 + 0.09 * clamp((q.y + 0.1) / 0.8, 0.0, 1.0);
      return min(rod(q, vec3<f32>(0.0, 0.66, 0.0), vec3<f32>(0.0, -0.08, 0.0), w) * 0.9, ball(q - vec3<f32>(0.0, -0.66, 0.0), 0.21));
    }
    case 9u: { // 在听、在说：音柱
      var d = 9.0;
      for (var i = 0; i < 5; i++) {
        let f = f32(i) - 2.0;
        let h = 0.56 - 0.19 * abs(f) + clamp(t, 0.0, 1.0) * 0.22 * sin(t * 6.0 + f * 1.9);
        d = min(d, rod(p, vec3<f32>(f * 0.36, -h, 0.0), vec3<f32>(f * 0.36, h, 0.0), 0.13));
      }
      return d;
    }
    case 10u: { return min(rod(p, vec3<f32>(-0.66, 0.00, 0.0), vec3<f32>(-0.18, -0.48, 0.0), 0.19), rod(p, vec3<f32>(-0.18, -0.48, 0.0), vec3<f32>(0.68, 0.48, 0.0), 0.19)); }
    case 11u: { return min(rod(p, vec3<f32>(-0.52, -0.52, 0.0), vec3<f32>(0.52, 0.52, 0.0), 0.19), rod(p, vec3<f32>(-0.52, 0.52, 0.0), vec3<f32>(0.52, -0.52, 0.0), 0.19)); }
    case 12u: { // 画图：画框、山、太阳升起来
      let frame = max(slab(p, vec3<f32>(0.90, 0.74, 0.14), 0.12), -slab(p, vec3<f32>(0.70, 0.54, 0.5), 0.06));
      let hill = min(rod(p, vec3<f32>(-0.62, -0.50, 0.0), vec3<f32>(-0.10, 0.02, 0.0), 0.13), rod(p, vec3<f32>(-0.10, 0.02, 0.0), vec3<f32>(0.45, -0.52, 0.0), 0.13));
      return min(min(frame, hill), ball(p - vec3<f32>(0.34, 0.20 + 0.08 * sin(t * 2.0), 0.0), 0.17));
    }
    case 14u: { // 记忆：三层叠着，轮着浮起来
      var d = 9.0;
      for (var i = 0; i < 3; i++) {
        let q = p - vec3<f32>(0.0, 0.50 - 0.50 * f32(i) + 0.05 * sin(t * 3.0 + f32(i) * 1.3), 0.0);
        let e = vec2<f32>(length(q.xz) - 0.56, abs(q.y) - 0.09);
        d = min(d, min(max(e.x, e.y), 0.0) + length(max(e, vec2<f32>(0.0))) - 0.08);
      }
      return d;
    }
    case 15u: { // 列目录：文件夹，盖子一开一合
      let back = min(slab(p - vec3<f32>(0.0, -0.04, -0.10), vec3<f32>(0.84, 0.58, 0.09), 0.08), slab(p - vec3<f32>(-0.42, 0.52, -0.10), vec3<f32>(0.40, 0.18, 0.09), 0.08));
      let q = p - vec3<f32>(0.0, -0.60, 0.06);
      let c = turn(q.yz, -0.22 - 0.16 * sin(t * 2.4));
      return min(back, slab(vec3<f32>(q.x, c.x - 0.46, c.y), vec3<f32>(0.84, 0.46, 0.08), 0.07));
    }
    case 16u: { // 时间：表，针在走
      let face = min(hoop(p, 0.72, 0.13), ball(p, 0.13));
      let a = 1.5708 - t * 2.2; let b = 0.15 - t * 0.18;
      return min(face, min(rod(p, vec3<f32>(0.0), 0.50 * vec3<f32>(cos(a), sin(a), 0.0), 0.085), rod(p, vec3<f32>(0.0), 0.34 * vec3<f32>(cos(b), sin(b), 0.0), 0.095)));
    }
    case 17u: { // 密钥
      let q = vec3<f32>(turn(p.xy, 0.70), p.z);
      let stem = rod(q, vec3<f32>(-0.12, 0.0, 0.0), vec3<f32>(0.84, 0.0, 0.0), 0.12);
      let teeth = min(rod(q, vec3<f32>(0.46, 0.0, 0.0), vec3<f32>(0.46, -0.30, 0.0), 0.10), rod(q, vec3<f32>(0.80, 0.0, 0.0), vec3<f32>(0.80, -0.26, 0.0), 0.10));
      return min(hoop(q - vec3<f32>(-0.48, 0.0, 0.0), 0.31, 0.13), min(stem, teeth));
    }
    default: { // 别的工具：一块方的，转着
      let q = vec3<f32>(turn(p.xz, t * 1.4 + 0.65), p.y);
      return slab(vec3<f32>(q.x, q.z, q.y), vec3<f32>(0.56), 0.15);
    }
  }
}

fn rgb(h: u32) -> vec3<f32> { return pow(vec3<f32>(f32((h >> 16u) & 255u), f32((h >> 8u) & 255u), f32(h & 255u)) / 255.0, vec3<f32>(2.2)); }
// 上下两种颜色；在想的用一整圈（和图标一样）
fn pair(k: u32) -> vec2<u32> {
  switch k {
    case 1u: { return vec2<u32>(0x5CB8FFu, 0x3B6BFFu); }
    case 2u: { return vec2<u32>(0xFFB545u, 0xFF6A3Du); }
    case 3u: { return vec2<u32>(0x3FE0A0u, 0x12A5A0u); }
    case 4u: { return vec2<u32>(0x46D5F5u, 0x3478FFu); }
    case 5u: { return vec2<u32>(0x49C8FFu, 0x5B5BFFu); }
    case 6u: { return vec2<u32>(0xA87BFFu, 0x4C8DFFu); }
    case 7u: { return vec2<u32>(0xB06CFFu, 0xFF4FA0u); }
    case 8u: { return vec2<u32>(0xFFC83Du, 0xFF8A1Eu); }
    case 9u: { return vec2<u32>(0xFF5FA8u, 0x8C5BFFu); }
    case 10u: { return vec2<u32>(0x55E08Au, 0x17B26Au); }
    case 11u: { return vec2<u32>(0xFF7A70u, 0xE0343Cu); }
    case 12u: { return vec2<u32>(0xFF8AC2u, 0xFF9A3Du); }
    case 14u: { return vec2<u32>(0x7FE0C8u, 0x7A6CFFu); }
    case 15u: { return vec2<u32>(0x7CC4FFu, 0x4A86F0u); }
    case 16u: { return vec2<u32>(0x9AA8FFu, 0x5C6BE8u); }
    case 17u: { return vec2<u32>(0xFFD45Cu, 0xE79A1Fu); }
    default: { return vec2<u32>(0x8FA2FFu, 0x7450F0u); }
  }
}
fn tint(k: u32, p: vec3<f32>, t: f32) -> vec3<f32> {
  if (k == 0u) {
    if (length(p) < 0.345) { return rgb(0x3A3192u); }
    let a = fract((atan2(p.y, p.x) - t * 0.25) / TAU + 1.0) * 4.0;
    var c = array<vec3<f32>, 5>(rgb(0x7A5CFFu), rgb(0x22CFB4u), rgb(0xFF3F9Eu), rgb(0x2391FFu), rgb(0x7A5CFFu));
    let i = u32(a);
    return mix(c[i], c[i + 1u], smoothstep(0.0, 1.0, fract(a)));
  }
  let c = pair(k);
  return mix(rgb(c.y), rgb(c.x), clamp(0.5 + 0.5 * p.y - 0.25 * p.x, 0.0, 1.0));
}

struct Now { a: u32, b: u32, m: f32, w: f32, t: f32, rest: f32 };
fn scene(p: vec3<f32>, n: Now) -> f32 {
  var d = shape(n.b, p, n.t);
  // 停下来：从停的那个样子收回到平时的样子
  if (n.rest > 0.0) { d = mix(d, shape(n.b, p, 0.0), n.rest); }
  if (n.m >= 1.0) { return d; }
  // 中间熔成一滴：细的形体不会断开、消失
  return mix(mix(shape(n.a, p, n.t), d, n.m), ball(p, 0.60), 0.82 * n.w) * 0.8;
}

@fragment fn fs(o: O) -> @location(0) vec4<f32> {
  if (o.p.x < o.clip.x || o.p.y < o.clip.y || o.p.x > o.clip.z || o.p.y > o.clip.w) { discard; }
  let x = clamp((u.time - o.shape.z) / 0.55, 0.0, 1.0);
  let e = clamp((u.time - o.shape.w) / 0.4, 0.0, 1.0);
  let ease = e * e * (3.0 - 2.0 * e);
  let live = select(1.0 - ease, ease, o.look.x > 0.5);  // 动得多厉害
  var n: Now;
  n.a = u32(o.shape.x); n.b = u32(o.shape.y);
  n.m = x * x * (3.0 - 2.0 * x);
  n.w = 4.0 * n.m * (1.0 - n.m);
  n.t = 0.0; n.rest = 0.0;
  if (o.look.x > 0.5) { n.t = u.time - o.look.w; } else if (e < 1.0) { n.t = o.look.w; n.rest = ease; }
  let sway = live * sin(u.time * 1.5);
  let yaw = -0.42 + 0.34 * sway + n.m * TAU * step(x, 0.9999);
  let pitch = 0.34 + 0.10 * live * cos(u.time * 1.1);

  // 正着看过去的一束光，形体自己歪着
  var ro = vec3<f32>(o.uv, 1.5); var rd = vec3<f32>(0.0, 0.0, -1.0);
  ro = vec3<f32>(ro.x, turn(ro.yz, -pitch)); rd = vec3<f32>(rd.x, turn(rd.yz, -pitch));
  let a = turn(ro.xz, yaw); ro = vec3<f32>(a.x, ro.y, a.y);
  let b = turn(rd.xz, yaw); rd = vec3<f32>(b.x, rd.y, b.y);
  var t = 0.0; var near = 9.0; var at = 0.0;
  for (var i = 0; i < 48; i++) {
    let d = scene(ro + rd * t, n);
    if (d < near) { near = d; at = t; }
    if (d < o.px * 0.2 || t > 3.2) { break; }
    t += d;
  }
  let cover = 1.0 - smoothstep(0.0, o.px, near);
  if (cover <= 0.0) { discard; }
  let p = ro + rd * at;
  let h = 0.012; let k = vec2<f32>(1.0, -1.0);
  let g = normalize(k.xyy * scene(p + k.xyy * h, n) + k.yyx * scene(p + k.yyx * h, n) + k.yxy * scene(p + k.yxy * h, n) + k.xxx * scene(p + k.xxx * h, n));
  // 法线转回屏幕这边再打光：形体转，灯不转
  let g1 = turn(g.xz, -yaw); let g2 = turn(vec2<f32>(g.y, g1.y), pitch);
  let s = vec3<f32>(g1.x, g2.x, g2.y);
  var c = mix(tint(n.a, p, n.t), tint(n.b, p, n.t), n.m);
  if (o.look.y > 0.5) { c = mix(rgb(0xD8323Au), rgb(0xFF7A70u), clamp(0.5 + 0.5 * p.y, 0.0, 1.0)); }
  // 干完了的淡一点，正在干的才鲜亮
  let gray = dot(c, vec3<f32>(0.3, 0.55, 0.15));
  c = mix(mix(vec3<f32>(gray), c, 0.80), c, max(live, max(n.w, o.look.y)));
  let lamp = normalize(vec3<f32>(-0.45, 0.75, 0.62));
  let soft = 0.5 + 0.5 * dot(s, lamp);
  let bounce = reflect(vec3<f32>(0.0, 0.0, -1.0), s);
  let shine = smoothstep(0.80, 0.97, dot(bounce, lamp));
  let edge = pow(1.0 - clamp(s.z, 0.0, 1.0), 3.0);
  c = c * (0.34 + 0.95 * soft * soft) + c * edge * 0.55 + (c * 0.5 + vec3<f32>(0.28)) * shine;
  let alpha = cover * o.look.z;
  return vec4<f32>(min(c, vec3<f32>(1.0)) * alpha, alpha);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: u32 = Shape::Key as u32 + 1;

    /// 每个形体停着、动着、变到下一个的中间，画出来都得有东西。图在 out/shapes.png（没有显卡的机器跳过）
    #[test]
    fn every_shape_shows_and_never_vanishes_midway() {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else { return };
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let mut s = Shapes::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
        // 停着、动着两刻、变的六刻、列表里那么大的
        const COLS: u32 = 10;
        const CELL: u32 = 96;
        let (w, h) = (COLS * CELL, ALL * CELL);
        let now = 100.0;
        for i in 0..ALL {
            for col in 0..COLS {
                let next = (i + 1) % ALL;
                let (to, turned, run, flipped, ran) = match col {
                    0 => (i, -9.0, 0.0, -9.0, 0.0),
                    1 | 2 => (i, -9.0, 1.0, 50.0, now - 0.7 * col as f32),
                    3..=8 => (next, now - TURN * (col - 2) as f32 / 7.0, 1.0, 50.0, now - 2.0),
                    _ => (i, -9.0, 1.0, 50.0, now - 0.9),
                };
                let size = if col == 9 { 40.0 } else { 88.0 };
                let pad = (CELL as f32 - size) / 2.0;
                s.all.push(Inst {
                    rect: [(col * CELL) as f32 + pad, (i * CELL) as f32 + pad, size, size],
                    clip: [0.0, 0.0, w as f32, h as f32],
                    shape: [i as f32, to as f32, turned, flipped],
                    look: [run, 0.0, 1.0, ran],
                });
            }
        }
        s.upload(&device, &queue, [w as f32, h as f32], 1.0);
        queue.write_buffer(&s.uniform, 0, bytemuck::cast_slice(&[w as f32, h as f32, 1.0, now]));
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
        let back = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (stride * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            s.draw(&mut pass);
        }
        enc.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &back, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) } },
            size,
        );
        queue.submit(Some(enc.finish()));
        back.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let data = back.slice(..).get_mapped_range().unwrap();
        let rgba: Vec<u8> = (0..h).flat_map(|y| data[(y * stride) as usize..(y * stride + w * 4) as usize].to_vec()).collect();
        if std::fs::create_dir_all("out").is_ok() {
            let _ = std::fs::write("out/shapes.png", crate::gfx::png(&rgba, w, h).unwrap());
        }
        for i in 0..ALL {
            for col in 0..COLS {
                let solid = (0..CELL * CELL).filter(|n| rgba[(((i * CELL + n / CELL) * w + col * CELL + n % CELL) * 4 + 3) as usize] > 128).count();
                let least = if col == 9 { 120 } else { 700 };
                assert!(solid > least, "第 {i} 个形体第 {col} 格只有 {solid} 个点");
            }
        }
    }

    #[test]
    fn every_tool_has_a_shape() {
        for (name, shape) in [
            ("read_file", Shape::Read),
            ("run_shell", Shape::Run),
            ("friday_browser__browser_act", Shape::Web),
            ("friday__search_memory", Shape::Memory),
            ("github__read_file", Shape::Tool),
            ("没见过的", Shape::Tool),
        ] {
            assert_eq!(of_tool(name), shape, "{name}");
        }
    }
}
