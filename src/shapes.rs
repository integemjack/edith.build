//! 立体图标：从头到尾只有一个形体——Friday 图标那个波浪环，着色器里现算（距离场 + 光照），不是图片。
//! 在想、读、写、跑命令……各是它的一个姿势（粗细、起伏、压扁、后仰、歪着）；换状态就是从一个姿势连着变到另一个。
//! 只有它们在动时不重摆界面：上一帧摆好的留着，换个时间再画一遍（main.rs 的 spin）。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use bytemuck::{Pod, Zeroable};

/// 次序和着色器里的 pose() 对着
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

/// 变过去要多久（动起来、停下来也是）（秒）。和着色器里的一样
const TURN: f32 = 0.6;
/// 转的圈写在形状那格里的编号（着色器里也是）
const SPINNER: f32 = 99.0;
/// 列表里停着的：换过一次，这么久以后才再换（秒）
const REST: f32 = 1.4;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable, Debug)]
struct Inst {
    rect: [f32; 4],
    clip: [f32; 4],
    /// 从哪个姿势、到哪个、什么时候开始变的、（之前在动 1）+（现在在动 2）
    shape: [f32; 4],
    /// 没成吗、多不透明、开始变那一刻自转到哪、翻到哪
    look: [f32; 4],
    /// 之前和现在：自转多快、翻多快
    speed: [f32; 4],
}

/// 一个地方的图标现在到哪了
struct Pose {
    from: (Shape, bool),
    to: (Shape, bool),
    turned: f32,
    /// 开始变那一刻转到哪了
    spin: f32,
    flip: f32,
    /// 上一次画是第几帧
    seen: u64,
}

/// 一秒转多少（弧度）：环自己转、整个左右翻。停着的不转
fn speed((shape, run): (Shape, bool)) -> [f32; 2] {
    if !run {
        return [0.0, 0.0];
    }
    match shape {
        Shape::Think => [0.9, 0.0],
        Shape::Run => [2.6, 0.0],
        Shape::Web => [0.5, 2.2],
        Shape::Team => [1.8, 0.0],
        Shape::Tool => [0.4, 1.2],
        Shape::Text => [1.5, 0.0],
        Shape::Clock => [-2.6, 0.0],
        Shape::Wait | Shape::Key => [0.0, 0.0],
        _ => [0.4, 0.0],
    }
}

/// 现在转到哪了（和着色器里的 turned() 一样）
fn turned(p: &Pose, now: f32) -> (f32, f32) {
    let dt = (now - p.turned).max(0.0);
    let ([a, x], [b, y]) = (speed(p.from), speed(p.to));
    let slip = 0.2 * (1.0 - (-dt / 0.2).exp());
    let flip = if y == 0.0 { 0.0 } else { p.flip + y * dt + (x - y) * slip };
    ((p.spin + b * dt + (a - b) * slip) % std::f32::consts::TAU, (flip + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI)
}

pub struct Shapes {
    pipeline: Option<wgpu::RenderPipeline>,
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
        // 立体的太复杂，有的软件渲染建不起来（32 位 Windows）：换平的。拿建不起来的去画，整帧都没了
        Self::with(device, format, &["fs", "plain"])
    }

    /// looks：画法，从前往后哪个建得起来用哪个
    fn with(device: &wgpu::Device, format: wgpu::TextureFormat, looks: &[&str]) -> Shapes {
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
        let mut pipeline = None;
        for look in looks {
            let scopes = [wgpu::ErrorFilter::Internal, wgpu::ErrorFilter::Validation].map(|f| device.push_error_scope(f));
            let made = Self::pipeline(device, format, &layout, &shader, look);
            match scopes.into_iter().rev().filter_map(|s| pollster::block_on(s.pop())).last() {
                None => {
                    pipeline = Some(made);
                    break;
                }
                Some(e) => eprintln!("图标的画法 {look} 用不了：{e}"),
            }
        }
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

    fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat, layout: &wgpu::BindGroupLayout, shader: &wgpu::ShaderModule, look: &str) -> wgpu::RenderPipeline {
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { bind_group_layouts: &[Some(layout)], ..Default::default() });
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4];
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shapes"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs"),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<Inst>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &attrs })],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(look),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            cache: None,
            multiview_mask: None,
        })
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
        // 没有在动的：时间从头数，开几天也不会因为数太大而一顿一顿
        if self.poses.is_empty() {
            self.t0 = Instant::now();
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
        if r[1] > clip[3] || r[1] + r[3] < clip[1] || solid == 0.0 {
            return;
        }
        let now = self.now;
        let run = sign.run && !self.soft && !self.calm;
        let want = (sign.shape, run);
        // 头一次看见的：就是这样，不用变；停着的不用记
        let fresh = Pose { from: want, to: want, turned: -9.0, spin: 0.0, flip: 0.0, seen: 0 };
        if !self.poses.contains_key(key) && (sign.run || keep) && !self.calm {
            // 从停着的样子动起来
            let from = Pose { from: (sign.shape, false), turned: now, ..fresh };
            self.poses.insert(key.into(), from);
        }
        let pose = match self.poses.get_mut(key) {
            Some(p) => {
                p.seen = self.frame;
                // 变到一半不改主意：变完了再去下一个，不会跳
                let ready = p.turned + if keep { REST } else { TURN };
                if p.to != want && now >= ready {
                    (p.spin, p.flip) = turned(p, now);
                    (p.from, p.to, p.turned) = (p.to, want, now);
                }
                if p.to != want && keep {
                    self.again = Some(self.again.map_or(ready, |at| at.min(ready)));
                } else {
                    self.next = self.next || p.to != want;
                }
                &*p
            }
            None => &fresh,
        };
        self.running |= pose.to.1;
        if pose.from != pose.to {
            self.busy_until = self.busy_until.max(pose.turned + TURN);
        }
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        let ([a, x], [b, y]) = (speed(pose.from), speed(pose.to));
        self.all.push(Inst {
            rect: r,
            clip,
            shape: [pose.from.0 as u32 as f32, pose.to.0 as u32 as f32, pose.turned, flag(pose.from.1) + 2.0 * flag(pose.to.1)],
            look: [flag(sign.bad), solid, pose.spin, pose.flip],
            speed: [a, x, b, y],
        });
    }

    /// 在跑的那行右边转的圈（平的，和立体的环不是一回事）
    pub fn spinner(&mut self, r: [f32; 4], clip: [f32; 4], color: u32) {
        let c = crate::look::hex(color);
        let rgb = [16, 8, 0].map(|s| (c >> s & 255) as f32 / 255.0);
        self.running |= !self.soft && !self.calm;
        self.all.push(Inst { rect: r, clip, shape: [SPINNER, 0.0, 0.0, 0.0], look: [0.0, 1.0, 0.0, 0.0], speed: [rgb[0], rgb[1], rgb[2], 0.0] });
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
        let Some(pipeline) = self.pipeline.as_ref().filter(|_| !self.all.is_empty()) else { return };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        pass.draw(0..4, 0..self.all.len() as u32);
    }
}

const WGSL: &str = r#"
struct U { screen: vec2<f32>, scale: f32, time: f32 };
@group(0) @binding(0) var<uniform> u: U;
struct I { @location(0) rect: vec4<f32>, @location(1) clip: vec4<f32>, @location(2) shape: vec4<f32>, @location(3) look: vec4<f32>, @location(4) speed: vec4<f32> };
struct O {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) p: vec2<f32>,
  @location(2) @interpolate(flat) clip: vec4<f32>,
  @location(3) @interpolate(flat) shape: vec4<f32>,
  @location(4) @interpolate(flat) look: vec4<f32>,
  @location(5) @interpolate(flat) px: f32,
  @location(6) @interpolate(flat) speed: vec4<f32>,
};
@vertex fn vs(@builtin(vertex_index) vi: u32, i: I) -> O {
  let c = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
  let p = i.rect.xy + c * i.rect.zw;
  var o: O;
  o.pos = vec4<f32>(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
  o.uv = vec2<f32>(c.x * 2.0 - 1.0, 1.0 - c.y * 2.0) * 1.08;
  o.p = p; o.clip = i.clip; o.shape = i.shape; o.look = i.look; o.speed = i.speed;
  o.px = 2.16 / (i.rect.z * u.scale); // 一个像素在形体那边多大
  return o;
}

const TAU = 6.2831853;
fn turn(p: vec2<f32>, a: f32) -> vec2<f32> { let c = cos(a); let s = sin(a); return vec2<f32>(c * p.x + s * p.y, c * p.y - s * p.x); }

// 环的一个姿势。ring：离中心多远、多粗、外沿 7 瓣和 3 瓣起伏多大；more：4 瓣、2 瓣、马鞍形的翘、花瓣往前收；
// size：横竖压多扁、挪到哪；wave：一边鼓出来的包、花瓣各跳各的、往后仰、歪
struct Body { ring: vec4<f32>, more: vec4<f32>, size: vec4<f32>, wave: vec4<f32> };

// 每种状态是同一个环的一个姿势。l：动得多厉害（停着是 0）
fn pose(k: u32, l: f32) -> Body {
  let t = u.time;
  var b = Body(vec4<f32>(0.38, 0.235, 0.035, 0.010), vec4<f32>(0.0), vec4<f32>(1.0, 1.0, 0.0, 0.0), vec4<f32>(0.0));
  switch k {
    case 0u: { let o = 0.028 * l * sin(t * 2.6); b.ring.x += o; b.ring.y -= 0.6 * o; } // 在想：慢慢转，一呼一吸
    case 1u: { // 读：压成扁扁一条，一行行扫过去
      b.ring = vec4<f32>(0.42, 0.20, 0.010, 0.0); b.size = vec4<f32>(0.98, 0.52, 0.13 * l * sin(t * 2.4), 0.0);
    }
    case 2u: { // 写：斜着，一头重，像笔尖一样划
      b.ring = vec4<f32>(0.36, 0.20, 0.012, 0.0); b.more.y = 0.03;
      b.size = vec4<f32>(1.10, 0.62, 0.13 * l * sin(t * 7.0), 0.06 * l * sin(t * 14.0)); b.wave = vec4<f32>(0.0, 0.0, 0.10, 0.75);
    }
    case 3u: { b.ring = vec4<f32>(0.34, 0.225, 0.090, 0.0); } // 跑命令：瓣长出来像齿轮，转得快
    case 4u: { // 找：撑大、变细，像镜框一样绕小圈
      b.ring = vec4<f32>(0.62, 0.115, 0.006, 0.0); b.size = vec4<f32>(1.0, 1.0, 0.11 * l * cos(t * 3.0), 0.11 * l * sin(t * 3.0));
    }
    case 5u: { b.ring = vec4<f32>(0.46, 0.185, 0.018, 0.0); } // 网页：左右翻着转，像地球
    case 6u: { b.ring.z = 0.018; b.wave.y = 0.030 + 0.030 * l; } // 写回答：波纹沿着环走
    case 7u: { b.ring = vec4<f32>(0.30, 0.235, 0.0, 0.110); } // 派出去：鼓成三个头
    case 8u: { // 等你：圆圆的，跳一跳，落地压扁一点
      let up = abs(sin(t * 3.2)); let land = l * (1.0 - smoothstep(0.0, 0.35, up));
      b.ring = vec4<f32>(0.40, 0.21, 0.0, 0.0);
      b.size = vec4<f32>(1.0 + 0.07 * land, 1.0 - 0.14 * land, 0.0, 0.13 * l * up - 0.05 * l);
    }
    case 9u: { b.ring = vec4<f32>(0.34, 0.215, 0.025, 0.0); b.wave.y = 0.02 + 0.075 * l; } // 听、说：花瓣各跳各的
    case 10u: { b.ring = vec4<f32>(0.05, 0.415, 0.040, 0.0); } // 做完：收拢，中间合上
    case 11u: { // 没成：瘪了，塌下去
      b.ring = vec4<f32>(0.42, 0.145, 0.045, 0.050); b.more = vec4<f32>(0.0, 0.03, 0.18, 0.0);
      b.size = vec4<f32>(1.02, 0.66, 0.0, -0.16); b.wave.w = -0.28;
    }
    case 12u: { b.ring = vec4<f32>(0.34, 0.225, 0.075, 0.0); b.more.w = 0.45 + 0.45 * l * sin(t * 2.0); } // 画图：花瓣一开一合
    case 14u: { b.ring = vec4<f32>(0.44, 0.17, 0.012, 0.0); b.more.z = 0.24 + 0.16 * l * sin(t * 2.4); } // 记忆：像片薄饼一样起伏
    case 15u: { b.ring.z = 0.012; b.wave.z = 0.72 + 0.36 * l * sin(t * 2.4); } // 列目录：往后仰，一开一合
    case 16u: { b.ring = vec4<f32>(0.44, 0.150, 0.0, 0.0); b.wave.x = 0.105; } // 时间：一个鼓包沿着环走，像表针
    case 17u: { b.ring = vec4<f32>(0.33, 0.20, 0.0, 0.0); b.more.y = 0.100; b.size.y = 0.80; b.wave.w = 0.6 + 0.6 * l * sin(t * 2.6); } // 密钥：长长的，来回拧
    default: { b.ring = vec4<f32>(0.33, 0.235, 0.0, 0.0); b.more.x = 0.075; } // 别的工具：四个角
  }
  return b;
}
fn blend(a: Body, b: Body, m: f32) -> Body {
  return Body(mix(a.ring, b.ring, vec4<f32>(m)), mix(a.more, b.more, vec4<f32>(m)), mix(a.size, b.size, vec4<f32>(m)), mix(a.wave, b.wave, vec4<f32>(m)));
}

// 环自己的坐标：挪开、后仰、歪、压扁
fn local(p: vec3<f32>, b: Body) -> vec3<f32> {
  let y = turn(vec2<f32>(p.y - b.size.w, p.z), b.wave.z);
  return vec3<f32>(turn(vec2<f32>(p.x - b.size.z, y.x), b.wave.w) / b.size.xy, y.y);
}
fn scene(p: vec3<f32>, b: Body, spin: f32) -> f32 {
  let q = local(p, b); let far = length(q.xy); let on = atan2(q.y, q.x); let a = on - spin;
  let petal = cos(7.0 * a);
  let r = max(b.ring.y + b.ring.z * petal + b.ring.w * cos(3.0 * a + 0.6) + b.more.x * cos(4.0 * a) + b.more.y * cos(2.0 * on)
    + b.wave.x * (pow(0.5 + 0.5 * cos(a - 1.5708), 4.0) * 1.6 - 0.4) + b.wave.y * petal * sin(u.time * 6.0 + 2.0 * a), 0.03);
  let z = q.z - b.more.z * sin(2.0 * a) * far - b.more.w * (far - 0.55);
  return (length(vec2<f32>(far - b.ring.x - r, z)) - r) * 0.62 * min(b.size.x, b.size.y);
}

fn rgb(h: u32) -> vec3<f32> { return pow(vec3<f32>(f32((h >> 16u) & 255u), f32((h >> 8u) & 255u), f32(h & 255u)) / 255.0, vec3<f32>(2.2)); }
// 图标的颜色：沿一圈紫、绿、粉、蓝。只有等你、没成的往黄、红偏，好一眼认出来
fn tint(p: vec3<f32>, b: Body, spin: f32, wait: f32, bad: f32) -> vec3<f32> {
  let q = local(p, b);
  let a = fract((atan2(q.y, q.x) - spin * 0.5) / TAU + 1.0) * 4.0;
  var c = array<vec3<f32>, 5>(rgb(0x7A5CFFu), rgb(0x22CFB4u), rgb(0xFF3F9Eu), rgb(0x2391FFu), rgb(0x7A5CFFu));
  let i = u32(a);
  let own = mix(c[i], c[i + 1u], smoothstep(0.0, 1.0, fract(a)));
  let warm = mix(rgb(0xFF8A1Eu), rgb(0xFFC83Du), clamp(0.5 + 0.5 * p.y, 0.0, 1.0));
  let red = mix(rgb(0xD8323Au), rgb(0xFF7A70u), clamp(0.5 + 0.5 * p.y, 0.0, 1.0));
  return mix(mix(own, warm, 0.85 * wait), red, 0.92 * bad);
}

fn out(o: O) -> bool { return o.p.x < o.clip.x || o.p.y < o.clip.y || o.p.x > o.clip.z || o.p.y > o.clip.w; }
// 平的圈：离中心多远、多粗、转多快；一头淡一头浓，顺时针转
fn circle(o: O, r: f32, w: f32, c: vec3<f32>, faint: f32, fast: f32) -> vec4<f32> {
  let off = abs(length(o.uv) - r) - w;
  let a = fract(atan2(o.uv.y, o.uv.x) / TAU + u.time * fast);
  let on = (1.0 - smoothstep(-o.px * 0.5, o.px * 0.5, off)) * mix(faint, 0.95, a);
  return vec4<f32>(c * on, on);
}
// 立体的画不了的机器上：一样大的平环，在动的转，出错的红
@fragment fn plain(o: O) -> @location(0) vec4<f32> {
  if (out(o)) { discard; }
  if (o.shape.x > 98.0) { return circle(o, 0.74, 0.13, pow(o.speed.xyz, vec3<f32>(2.2)), 0.08, 1.1); }
  let runs = u32(o.shape.w) >> 1u;
  let c = mix(vec3<f32>(0.10, 0.22, 0.75), vec3<f32>(0.70, 0.08, 0.06), max(o.look.x, f32(u32(o.shape.y) == 11u)));
  return circle(o, 0.56, 0.20, c, select(0.95, 0.25, runs == 1u), 0.5 * f32(runs)) * o.look.y;
}
@fragment fn fs(o: O) -> @location(0) vec4<f32> {
  if (out(o)) { discard; }
  if (o.shape.x > 98.0) { return circle(o, 0.74, 0.13, pow(o.speed.xyz, vec3<f32>(2.2)), 0.08, 1.1); }
  let dt = max(u.time - o.shape.z, 0.0);
  let x = clamp(dt / 0.6, 0.0, 1.0);
  let ease = x * x * (3.0 - 2.0 * x);
  // 稍微过头一点再弹回来
  let m = ease + 0.35 * ease * (1.0 - x);
  let ka = u32(o.shape.x); let kb = u32(o.shape.y); let runs = u32(o.shape.w);
  let la = f32(runs & 1u); let lb = f32(runs >> 1u);
  let live = mix(la, lb, ease);
  let b = blend(pose(ka, la), pose(kb, lb), m);
  // 转到哪了：从开始变那一刻接着转，快慢慢慢换过去（和 shapes.rs 的 turned() 一样）
  let slip = 0.2 * (1.0 - exp(-dt / 0.2));
  let spin = o.look.z + o.speed.z * dt + (o.speed.x - o.speed.z) * slip;
  var flip = o.look.w + o.speed.w * dt + (o.speed.y - o.speed.w) * slip;
  if (o.speed.w == 0.0) { flip = mix(flip, 0.0, ease); }
  let yaw = -0.36 + 0.26 * live * sin(u.time * 1.5) + flip + select(0.0, 0.55 * sin(3.14159 * ease), ka != kb);
  let pitch = 0.34 + 0.10 * live * cos(u.time * 1.1);

  // 正着看过去的一束光，形体自己歪着
  var ro = vec3<f32>(o.uv, 1.5); var rd = vec3<f32>(0.0, 0.0, -1.0);
  ro = vec3<f32>(ro.x, turn(ro.yz, -pitch)); rd = vec3<f32>(rd.x, turn(rd.yz, -pitch));
  let v = turn(ro.xz, yaw); ro = vec3<f32>(v.x, ro.y, v.y);
  let w = turn(rd.xz, yaw); rd = vec3<f32>(w.x, rd.y, w.y);
  var t = 0.0; var near = 9.0; var at = 0.0;
  for (var i = 0; i < 56; i++) {
    let d = scene(ro + rd * t, b, spin);
    if (d < near) { near = d; at = t; }
    if (d < o.px * 0.2 || t > 3.2) { break; }
    t += d;
  }
  let cover = 1.0 - smoothstep(0.0, o.px, near);
  if (cover <= 0.0) { discard; }
  let p = ro + rd * at;
  let h = 0.012; let k = vec2<f32>(1.0, -1.0);
  let g = normalize(k.xyy * scene(p + k.xyy * h, b, spin) + k.yyx * scene(p + k.yyx * h, b, spin) + k.yxy * scene(p + k.yxy * h, b, spin) + k.xxx * scene(p + k.xxx * h, b, spin));
  // 法线转回屏幕这边再打光：形体转，灯不转
  let g1 = turn(g.xz, -yaw); let g2 = turn(vec2<f32>(g.y, g1.y), pitch);
  let s = vec3<f32>(g1.x, g2.x, g2.y);
  let is = vec2<f32>(f32(ka == 8u), f32(kb == 8u)); let bad = vec2<f32>(f32(ka == 11u), f32(kb == 11u));
  let red = max(o.look.x, mix(bad.x, bad.y, ease));
  var c = tint(p, b, spin, mix(is.x, is.y, ease), red);
  // 干完了的淡一点，正在干的才鲜亮
  let gray = dot(c, vec3<f32>(0.3, 0.55, 0.15));
  c = mix(mix(vec3<f32>(gray), c, 0.80), c, max(live, red));
  let lamp = normalize(vec3<f32>(-0.45, 0.75, 0.62));
  let soft = 0.5 + 0.5 * dot(s, lamp);
  let bounce = reflect(vec3<f32>(0.0, 0.0, -1.0), s);
  let shine = smoothstep(0.80, 0.97, dot(bounce, lamp));
  let edge = pow(1.0 - clamp(s.z, 0.0, 1.0), 3.0);
  c = c * (0.34 + 0.95 * soft * soft) + c * edge * 0.55 + (c * 0.5 + vec3<f32>(0.28)) * shine;
  let alpha = cover * o.look.y;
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
        shown(&["fs", "plain"], "shapes");
    }

    /// 立体的画不了的机器上那种平的
    #[test]
    fn plain_ones_show_too() {
        shown(&["没有这种", "plain"], "shapes-plain");
    }

    fn shown(looks: &[&str], name: &str) {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else { return };
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let mut s = Shapes::with(&device, wgpu::TextureFormat::Rgba8UnormSrgb, looks);
        // 停着、动着两刻、变的六刻、列表里那么大的
        const COLS: u32 = 10;
        const CELL: u32 = 96;
        let (w, h) = (COLS * CELL, ALL * CELL);
        let now = 100.0;
        for i in 0..ALL {
            for col in 0..COLS {
                let next = (i + 1) % ALL;
                let (to, turned, runs) = match col {
                    0 => (i, -9.0, 0.0),
                    1 | 2 => (i, -9.0 - col as f32, 3.0),
                    3..=8 => (next, now - TURN * (col - 2) as f32 / 7.0, 3.0),
                    _ => (i, -9.0, 0.0),
                };
                let size = if col == 9 { 40.0 } else { 88.0 };
                let pad = (CELL as f32 - size) / 2.0;
                s.all.push(Inst {
                    rect: [(col * CELL) as f32 + pad, (i * CELL) as f32 + pad, size, size],
                    clip: [0.0, 0.0, w as f32, h as f32],
                    shape: [i as f32, to as f32, turned, runs],
                    look: [0.0, 1.0, 0.0, 0.0],
                    speed: [0.6, 0.0, 0.6, 0.0],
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
            let _ = std::fs::write(format!("out/{name}.png"), crate::gfx::png(&rgba, w, h).unwrap());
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
