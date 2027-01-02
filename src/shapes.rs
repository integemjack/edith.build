//! 立体图标：从头到尾只有一个形体——Friday 图标那个波浪环，着色器里现算（距离场 + 光照），不是图片。
//! 在想、读、写、跑命令……各是它的一个姿势（粗细、起伏、压扁、后仰、歪着）；换状态就是从一个姿势连着变到另一个。
//! 视频电话里助手的画面是同一套（edith.tools 的 tools/friday/src/face.rs，那边用 CPU 算），改了姿势、颜色两边一起改。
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
    Home,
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
/// 占位的灰条（着色器里也是）；内容来了多久淡掉（秒）
const BONE: f32 = 98.0;
/// 闪的点（着色器里也是）；亮一下暗一下多久（秒，着色器里也是）
const DOT: f32 = 97.0;
const BLINK: f32 = 1.2;
const FADE: f32 = 0.18;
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

/// 着色器里的 U：窗口多大、放大几倍、几点了、底是不是深色（最后一个凑数，要是 8 字节的倍数）
type World = [f32; 6];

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
        Shape::Home => [0.5, 0.0],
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
    pipeline: crate::gfx::Later,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    buffer: wgpu::Buffer,
    room: usize,
    all: Vec<Inst>,
    /// 上一帧的灰条：这一帧没有了就淡掉
    bones: Vec<Inst>,
    poses: HashMap<String, Pose>,
    t0: Instant,
    now: f32,
    frame: u64,
    /// 到这时候为止还有没变完、没停稳的
    busy_until: f32,
    running: bool,
    /// 有点在闪
    blinking: bool,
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
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4];
        let (pipeline, uniform, bind) = crate::gfx::pipeline::<World, Inst>(device, format, "shapes", WGSL, &attrs, crate::gfx::OVER, None);
        Shapes {
            pipeline,
            uniform,
            bind,
            buffer: crate::gfx::instances::<Inst>(device, 32),
            room: 32,
            all: Vec::new(),
            bones: Vec::new(),
            poses: HashMap::new(),
            t0: Instant::now(),
            now: 0.0,
            frame: 0,
            busy_until: 0.0,
            running: false,
            blinking: false,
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

    /// 从头摆一帧
    pub fn begin(&mut self) {
        self.calm = crate::calm::calm();
        if self.calm {
            self.poses.clear();
        }
        // 没有在动的：时间从头数，开几天也不会因为数太大而一顿一顿
        if self.poses.is_empty() && !self.running && !self.blinking && self.bones.is_empty() {
            self.t0 = Instant::now();
        }
        self.frame += 1;
        self.now = self.t0.elapsed().as_secs_f32();
        self.bones = self.all.drain(..).filter(|i| i.shape[0] == BONE).collect();
        (self.running, self.blinking, self.busy_until, self.next, self.again) = (false, false, 0.0, false, None);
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

    /// 一个小圆点；blink：一亮一暗地闪，不然一直亮着
    pub fn dot(&mut self, r: [f32; 4], clip: [f32; 4], color: u32, blink: bool) {
        let blink = blink && !self.calm;
        self.blinking |= blink;
        let [red, green, blue, _] = crate::gfx::rgba(color, 1.0);
        // 靠 CPU 画的只有亮、暗两下，不慢慢变
        let how = if !blink { 0.0 } else if self.soft { 1.0 } else { 2.0 };
        self.all.push(Inst { rect: r, clip, shape: [DOT, how, 0.0, 0.0], look: [0.0, 1.0, 0.0, 0.0], speed: [red, green, blue, 0.0] });
    }

    /// 占位的灰条，一道光从左往右扫过去。span：光从哪扫到哪；colors：条、光
    pub fn bone(&mut self, r: [f32; 4], radius: f32, clip: [f32; 4], span: [f32; 2], colors: [u32; 2]) {
        self.running |= !self.soft && !self.calm;
        let [fill, shine] = colors.map(|c| crate::gfx::rgba(c, 1.0));
        let still = if self.soft || self.calm { 0.0 } else { 1.0 };
        self.all.push(Inst { rect: r, clip, shape: [BONE, 0.0, radius, still], look: [fill[0], fill[1], fill[2], span[0]], speed: [shine[0], shine[1], shine[2], span[1]] });
    }

    /// 上一帧还有灰条、这一帧没有：内容来了，灰条盖在上面淡掉
    fn fade(&mut self) {
        let old = std::mem::take(&mut self.bones);
        if self.calm || self.soft || self.all.iter().any(|i| i.shape[0] == BONE) {
            return;
        }
        for mut i in old {
            if i.shape[1] == 0.0 {
                i.shape[1] = self.now + FADE;
            }
            if i.shape[1] > self.now {
                self.busy_until = self.busy_until.max(i.shape[1]);
                self.all.push(i);
            }
        }
    }

    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, screen: [f32; 2], scale: f32) {
        self.fade();
        let frame = self.frame;
        self.poses.retain(|_, p| p.seen == frame);
        if self.all.len() > self.room {
            self.room = self.all.len().next_power_of_two();
            self.buffer = crate::gfx::instances::<Inst>(device, self.room);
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
        queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&self.world(self.now)));
    }

    fn world(&self, now: f32) -> World {
        let [w, h, scale] = self.drawn;
        [w, h, scale, now, if crate::look::dark() { 1.0 } else { 0.0 }, 0.0]
    }

    /// 还有在动的
    pub fn moving(&self) -> bool {
        !self.all.is_empty() && (self.running || self.blinking || self.changing())
    }

    /// 隔多久画下一帧：正在变的要顺；平时慢慢转的一秒 30 帧，正好屏幕每两帧画一次，间隔才匀；别的窗口在前面时更少
    pub fn pace(&self, front: bool) -> Duration {
        if !self.running && !self.changing() {
            // 只有点在闪；靠 CPU 画的等到该亮、该暗的时候才画
            let half = BLINK / 2.0;
            return if self.soft { Duration::from_secs_f32(half - self.now % half + 0.02) } else { Duration::from_millis(100) };
        }
        Duration::from_millis(if self.soft { 80 } else if self.changing() { 16 } else if front { 33 } else { 100 })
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

    /// 能画了（没有要画的也算）
    pub fn ready(&self) -> bool {
        self.all.is_empty() || self.pipeline.ready()
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.all.is_empty() {
            return;
        }
        pass.set_pipeline(self.pipeline.get());
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        pass.draw(0..4, 0..self.all.len() as u32);
    }
}

const WGSL: &str = r#"
// dark：底是深色的
struct U { screen: vec2<f32>, scale: f32, time: f32, dark: f32 };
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
  @location(7) @interpolate(flat) rect: vec4<f32>,
  // 下面是环的：姿势（Body），转到哪、左右前后歪多少、动得多厉害，等你、没成
  @location(8) @interpolate(flat) ring: vec4<f32>,
  @location(9) @interpolate(flat) more: vec4<f32>,
  @location(10) @interpolate(flat) size: vec4<f32>,
  @location(11) @interpolate(flat) wave: vec4<f32>,
  @location(12) @interpolate(flat) view: vec4<f32>,
  @location(13) @interpolate(flat) mood: vec2<f32>,
};
@vertex fn vs(@builtin(vertex_index) vi: u32, i: I) -> O {
  let c = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
  let p = i.rect.xy + c * i.rect.zw;
  var o: O;
  o.pos = vec4<f32>(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
  o.uv = vec2<f32>(c.x * 2.0 - 1.0, 1.0 - c.y * 2.0) * 1.08;
  o.p = p; o.clip = i.clip; o.shape = i.shape; o.look = i.look; o.speed = i.speed; o.rect = i.rect;
  o.px = 2.16 / (i.rect.z * u.scale); // 一个像素在形体那边多大
  if (i.shape.x > 96.0) { return o; }
  let dt = max(u.time - i.shape.z, 0.0);
  let x = clamp(dt / 0.6, 0.0, 1.0);
  let ease = x * x * (3.0 - 2.0 * x);
  // 稍微过头一点再弹回来
  let m = ease + 0.35 * ease * (1.0 - x);
  let ka = u32(i.shape.x); let kb = u32(i.shape.y); let runs = u32(i.shape.w);
  let la = f32(runs & 1u); let lb = f32(runs >> 1u);
  let live = mix(la, lb, ease);
  var b = blend(pose(ka, la), pose(kb, lb), m);
  // 小了看不清那么细的起伏：收一点，轮廓才干净
  b.ring.z *= mix(1.0, 0.80, smoothstep(0.02, 0.05, o.px));
  // 转到哪了：从开始变那一刻接着转，快慢慢慢换过去（和 shapes.rs 的 turned() 一样）
  let slip = 0.2 * (1.0 - exp(-dt / 0.2));
  let spin = i.look.z + i.speed.z * dt + (i.speed.x - i.speed.z) * slip;
  var flip = i.look.w + i.speed.w * dt + (i.speed.y - i.speed.w) * slip;
  if (i.speed.w == 0.0) { flip = mix(flip, 0.0, ease); }
  flip -= 0.38 * sin(2.0 * flip); // 正着的时候慢，侧过来只剩一条的时候快
  // 大的那个看得清，侧身侧得多、慢
  let big = mix(f32(ka == 18u), f32(kb == 18u), ease);
  let yaw = -0.24 + live * mix(0.26 * sin(u.time * 1.5), 0.36 + 0.95 * sin(u.time * 0.8), big) + flip + select(0.0, 0.55 * sin(3.14159 * ease), ka != kb);
  let pitch = 0.40 + live * mix(0.10 * cos(u.time * 1.1), 0.45 * cos(u.time * 0.55), big);

  let is = vec2<f32>(f32(ka == 8u), f32(kb == 8u)); let bad = vec2<f32>(f32(ka == 11u), f32(kb == 11u));
  let red = max(i.look.x, mix(bad.x, bad.y, ease));
  let wait = mix(is.x, is.y, ease);
  o.ring = b.ring; o.more = b.more; o.size = b.size; o.wave = b.wave;
  o.view = vec4<f32>(spin, yaw, pitch, live); o.mood = vec2<f32>(wait, red);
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
  var b = Body(vec4<f32>(0.55, 0.160, 0.036, 0.006), vec4<f32>(0.0), vec4<f32>(1.0, 1.0, 0.0, 0.0), vec4<f32>(0.0));
  switch k {
    case 0u: { let o = 0.026 * l * sin(t * 2.6); b.ring.x += o; b.ring.y -= 0.6 * o; } // 在想：慢慢转，一呼一吸
    case 1u: { // 读：压成扁扁一条，一行行扫过去
      b.ring = vec4<f32>(0.55, 0.155, 0.014, 0.0); b.size = vec4<f32>(1.0, 0.56, 0.11 * l * sin(t * 2.4), 0.0);
    }
    case 2u: { // 写：斜着，一头重，像笔尖一样划
      b.ring = vec4<f32>(0.50, 0.150, 0.012, 0.0); b.more.y = 0.03;
      b.size = vec4<f32>(1.12, 0.62, 0.11 * l * sin(t * 7.0), 0.05 * l * sin(t * 14.0)); b.wave = vec4<f32>(0.0, 0.0, 0.10, 0.75);
    }
    case 3u: { b.ring = vec4<f32>(0.50, 0.160, 0.056, 0.0); } // 跑命令：瓣长出来像齿轮，转得快
    case 4u: { // 找：撑大、变细，像镜框一样绕小圈
      b.ring = vec4<f32>(0.68, 0.085, 0.008, 0.0); b.size = vec4<f32>(1.0, 1.0, 0.10 * l * cos(t * 3.0), 0.10 * l * sin(t * 3.0));
    }
    case 5u: { b.ring = vec4<f32>(0.58, 0.140, 0.020, 0.0); } // 网页：左右翻着转，像地球
    case 6u: { b.ring.z = 0.024; b.wave.y = 0.018 + 0.022 * l; } // 写回答：波纹沿着环走
    case 7u: { b.ring = vec4<f32>(0.45, 0.180, 0.0, 0.072); } // 派出去：鼓成三个头
    case 8u: { // 等你：圆圆的，跳一跳，落地压扁一点
      let up = abs(sin(t * 3.2)); let land = l * (1.0 - smoothstep(0.0, 0.35, up));
      b.ring = vec4<f32>(0.54, 0.150, 0.0, 0.0);
      b.size = vec4<f32>(1.0 + 0.07 * land, 1.0 - 0.14 * land, 0.0, 0.12 * l * up - 0.05 * l);
    }
    case 9u: { b.ring = vec4<f32>(0.50, 0.160, 0.024, 0.0); b.wave.y = 0.014 + 0.050 * l; } // 听、说：花瓣各跳各的
    case 10u: { b.ring = vec4<f32>(0.20, 0.300, 0.026, 0.0); } // 做完：收拢，中间合上
    case 11u: { // 没成：瘪了，塌下去
      b.ring = vec4<f32>(0.53, 0.115, 0.014, 0.026); b.more = vec4<f32>(0.0, 0.02, 0.16, 0.0);
      b.size = vec4<f32>(1.02, 0.66, 0.0, -0.16); b.wave.w = -0.28;
    }
    case 12u: { b.ring = vec4<f32>(0.48, 0.165, 0.052, 0.0); b.more.w = 0.40 + 0.40 * l * sin(t * 2.0); } // 画图：花瓣一开一合
    case 14u: { b.ring = vec4<f32>(0.56, 0.130, 0.012, 0.0); b.more.z = 0.24 + 0.16 * l * sin(t * 2.4); } // 记忆：像片薄饼一样起伏
    case 15u: { b.ring.z = 0.020; b.wave.z = 0.72 + 0.36 * l * sin(t * 2.4); } // 列目录：往后仰，一开一合
    case 16u: { b.ring = vec4<f32>(0.57, 0.105, 0.0, 0.0); b.wave.x = 0.080; } // 时间：一个鼓包沿着环走，像表针
    case 17u: { b.ring = vec4<f32>(0.46, 0.155, 0.0, 0.0); b.more.y = 0.070; b.size.y = 0.80; b.wave.w = 0.6 + 0.6 * l * sin(t * 2.6); } // 密钥：长长的，来回拧
    case 18u: { // 新对话中间那个大的：原样的环，边转边左右前后侧过身来，花瓣轻轻起伏
      let o = 0.016 * l * sin(t * 1.3); b.ring.x += o; b.ring.y -= 0.6 * o;
      b.wave.y = 0.012 * l; b.more.z = 0.13 * l * sin(t * 0.9);
    }
    default: { b.ring = vec4<f32>(0.49, 0.165, 0.0, 0.0); b.more.x = 0.050; } // 别的工具：四个角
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
  let q = local(p, b); let far = length(q.xy); let on = atan2(q.y, q.x);
  // 瓣从前到后拧过去一点：正面还是那圈波浪，侧过来是一道道斜棱，光顺着棱走
  let a = on - spin + 0.45 * q.z;
  let petal = cos(7.0 * a) - 0.09 * cos(14.0 * a);
  let r = max(b.ring.y + b.ring.z * petal + b.ring.w * cos(3.0 * a + 0.6) + b.more.x * cos(4.0 * a) + b.more.y * cos(2.0 * on)
    + b.wave.x * (pow(0.5 + 0.5 * cos(a - 1.5708), 4.0) * 1.6 - 0.4) + b.wave.y * petal * sin(u.time * 6.0 + 2.0 * a), 0.03);
  let z = q.z - b.more.z * sin(2.0 * a) * far - b.more.w * (far - 0.55);
  // 厚薄一圈都一样，只有外沿在起伏：是一圈波浪边，不是一串珠子
  let k = r / (0.55 * b.ring.y + 0.33 * r);
  return (length(vec2<f32>(far - b.ring.x - r, z * k)) - r) / max(k, 1.0) * 0.62 * min(b.size.x, b.size.y);
}

fn rgb(h: u32) -> vec3<f32> { return pow(vec3<f32>(f32((h >> 16u) & 255u), f32((h >> 8u) & 255u), f32(h & 255u)) / 255.0, vec3<f32>(2.2)); }
// 图标的颜色：沿一圈紫、绿、粉、蓝，中间走相邻的色（直接混会发灰）。只有等你、没成的往黄、红偏，好一眼认出来
fn tint(p: vec3<f32>, b: Body, spin: f32, wait: f32, bad: f32) -> vec3<f32> {
  let q = local(p, b);
  let a = fract((atan2(q.y, q.x) - spin * 0.5) / TAU + 1.0);
  var own = mix(rgb(0x7A50FFu), rgb(0x12D0B0u), smoothstep(0.0, 0.28, a));
  own = mix(own, rgb(0x9A8CFFu), smoothstep(0.28, 0.40, a));
  own = mix(own, rgb(0xFF3D95u), smoothstep(0.40, 0.53, a));
  own = mix(own, rgb(0x2492FFu), smoothstep(0.53, 0.77, a));
  own = mix(own, rgb(0x7A50FFu), smoothstep(0.77, 1.0, a));
  let warm = mix(rgb(0xFF7A12u), rgb(0xFFC02Bu), clamp(0.5 + 0.6 * p.y, 0.0, 1.0));
  let red = mix(rgb(0xC81E2Cu), rgb(0xFF5A52u), clamp(0.5 + 0.6 * p.y, 0.0, 1.0));
  return mix(mix(own, warm, 0.94 * wait), red, 0.94 * bad);
}
// 屋里的灯：左上一扇大窗、右边一条细灯，照在釉面上的样子。soft：边上多糊（小了就糊一点，不闪）
fn lit(d: vec3<f32>, soft: f32) -> f32 {
  let k = normalize(vec3<f32>(-0.42, 0.72, 0.55));
  let x = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), k)); let y = cross(k, x);
  let f = max(dot(d, k), 0.001);
  let at = abs(vec2<f32>(dot(d, x), dot(d, y)) / f) - vec2<f32>(0.62, 0.26);
  let window = (1.0 - smoothstep(-soft, soft, at.x)) * (1.0 - smoothstep(-soft, soft, at.y)) * step(0.01, f);
  let strip = smoothstep(0.86 - soft * 0.4, 0.93, dot(d, normalize(vec3<f32>(0.90, -0.12, 0.22))));
  return window + 0.45 * strip;
}

// 从屏幕上这一点看进去是什么。px：这个点管多大；dot1：一个像素多大
fn seen(uv: vec2<f32>, px: f32, dot1: f32, b: Body, view: vec4<f32>, mood: vec2<f32>) -> vec4<f32> {
  let spin = view.x; let yaw = view.y; let pitch = view.z; let wait = mood.x; let red = mood.y; let live = view.w;
  // 正着看过去的一束光，形体自己歪着
  // 近的大一点、远的小一点
  var ro = vec3<f32>(uv * 0.80, 1.5); var rd = normalize(vec3<f32>(uv * 0.20 / 1.5, -1.0));
  ro = vec3<f32>(ro.x, turn(ro.yz, -pitch)); rd = vec3<f32>(rd.x, turn(rd.yz, -pitch));
  let v = turn(ro.xz, yaw); ro = vec3<f32>(v.x, ro.y, v.y);
  let w = turn(rd.xz, yaw); rd = vec3<f32>(w.x, rd.y, w.y);
  var t = 0.45; var near = 9.0; var at = 0.0;
  for (var i = 0; i < 56; i++) {
    let d = scene(ro + rd * t, b, spin);
    if (d < near) { near = d; at = t; }
    if (d < px * 0.2 || t > 2.6) { break; }
    t += d;
  }
  // 碰着了的一点不透：不然贴着面的地方漏出底色，一圈圈的
  let cover = 1.0 - smoothstep(px * 0.2, px, near);
  // 没碰着的不能在这里提前 return：外面套着取四个点的循环，老一点的 Windows 上没有显卡时（系统自带的软件画）编不了，一画整个设备就没了
  var all = vec4<f32>(0.0);
  if (cover > 0.0) {
    // 停在离面还差一点的地方，大了看得出一圈圈细纹：再走近几步
    if (near < px * 0.2) { for (var i = 0; i < 4; i++) { at += 1.4 * scene(ro + rd * at, b, spin); } }
    let p = ro + rd * at;
    let h = 0.004 + 0.45 * dot1; let k = vec2<f32>(1.0, -1.0);
    // 小了，一瓣一个亮点就碎了：光照着起伏小一些的那个环算，亮的连成一道
    var e = b; let calm = 1.0 - 0.70 * smoothstep(0.02, 0.05, dot1); e.ring.z *= calm; e.wave.y *= calm;
    let g = normalize(k.xyy * scene(p + k.xyy * h, e, spin) + k.yyx * scene(p + k.yyx * h, e, spin) + k.yxy * scene(p + k.yxy * h, e, spin) + k.xxx * scene(p + k.xxx * h, e, spin));
    // 凹进去的地方暗一点：洞里边、两瓣中间
    let hollow = clamp(0.35 + 0.65 * (scene(p + g * 0.10, b, spin) + scene(p + g * 0.22, b, spin)) / 0.19, 0.0, 1.0);
    // 法线转回屏幕这边再打光：形体转，灯不转
    let g1 = turn(g.xz, -yaw); let g2 = turn(vec2<f32>(g.y, g1.y), pitch);
    let s = vec3<f32>(g1.x, g2.x, g2.y);
    var c = tint(p, b, spin, wait, red);
    // 干完了的淡一点，正在干的才鲜亮
    let gray = dot(c, vec3<f32>(0.3, 0.55, 0.15));
    c = mix(mix(vec3<f32>(gray), c, 0.93), c, max(live, red));
    let lamp = normalize(vec3<f32>(-0.42, 0.72, 0.55));
    let front = clamp(s.z, 0.0, 1.0);
    let day = clamp(0.42 + 0.58 * dot(s, lamp), 0.0, 1.0);
    // 光从左上进去，从右下透出来：像彩色玻璃，背光那边反而更鲜
    let through = pow(clamp(0.5 - 0.5 * dot(s, lamp), 0.0, 1.0), 2.0) * (0.35 + 0.65 * front);
    let rim = pow(1.0 - front, 4.0);
    let bounce = reflect(vec3<f32>(0.0, 0.0, -1.0), s);
    let shine = lit(bounce, 0.05 + 2.2 * dot1) * (0.55 + 0.45 * rim);
    var out = c * (0.42 + 0.84 * day * day) * hollow + c * 0.55 * through;
    // 边上一道：浅底上收深，深底上提亮
    out = mix(out, mix(c * 0.62, c * 1.25 + vec3<f32>(0.05), u.dark), rim * 0.6);
    out += (vec3<f32>(0.80) + c * 0.15) * shine * mix(0.5, 1.0, hollow);
    all = vec4<f32>(min(out, vec3<f32>(1.0)) * cover, cover);
  }
  return all;
}

@fragment fn fs(o: O) -> @location(0) vec4<f32> {
  if (o.p.x < o.clip.x || o.p.y < o.clip.y || o.p.x > o.clip.z || o.p.y > o.clip.w) { discard; }
  if (o.shape.x > 96.0 && o.shape.x < 98.0) { // 闪的点
    let d = length(o.p - o.rect.xy - o.rect.zw * 0.5) - 0.5 * o.rect.z;
    let t = fract(u.time / 1.2);
    let wave = select(1.0, select(0.5 + 0.5 * cos(TAU * t), step(t, 0.5), o.shape.y < 1.5), o.shape.y > 0.5);
    let a = clamp(0.5 - d * u.scale, 0.0, 1.0) * mix(0.18, 1.0, wave);
    return vec4<f32>(o.speed.xyz * a, a);
  }
  if (o.shape.x > 97.0 && o.shape.x < 99.0) { // 占位的灰条：扫过去的光照窗口的横向位置算，几条是同一道
    let half = o.rect.zw * 0.5; let r = min(o.shape.z, min(half.x, half.y));
    let q = abs(o.p - o.rect.xy - half) - half + vec2<f32>(r);
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
    let start = o.look.w - 48.0;
    let at = start + fract(u.time / 1.3) * (o.speed.w + 120.0 - start);
    let light = max(1.0 - abs(o.p.x - at) / 120.0, 0.0) * o.shape.w;
    let gone = select(1.0, clamp((o.shape.y - u.time) / 0.18, 0.0, 1.0), o.shape.y > 0.0);
    let a = clamp(0.5 - d * u.scale, 0.0, 1.0) * gone;
    return vec4<f32>(mix(o.look.xyz, o.speed.xyz, light) * a, a);
  }
  if (o.shape.x > 98.0) { // 平的圈：一头淡一头浓，顺时针转
    let off = abs(length(o.uv) - 0.74) - 0.13;
    let a = 1.0 - fract(atan2(o.uv.y, o.uv.x) / TAU + u.time * 1.1);
    let on = (1.0 - smoothstep(-o.px * 0.5, o.px * 0.5, off)) * mix(0.08, 0.95, 1.0 - a);
    return vec4<f32>(pow(o.speed.xyz, vec3<f32>(2.2)) * on, on);
  }
  // 小的一个像素取四个点，大的一个就够
  let many = select(1, 4, o.px > 0.02);
  let px = select(o.px, o.px * 0.5, many > 1);
  var spot = select(vec2<f32>(0.0), vec2<f32>(-0.125, -0.375), many > 1);
  let b = Body(o.ring, o.more, o.size, o.wave);
  var sum = vec4<f32>(0.0);
  for (var n = 0; n < many; n++) {
    sum += seen(o.uv + spot * o.px, px, o.px, b, o.view, o.mood);
    spot = vec2<f32>(-spot.y, spot.x); // 四个点互相转四分之一圈
  }
  sum = sum / f32(many) * o.look.y;
  if (sum.a <= 0.0) { discard; }
  return sum;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: u32 = Shape::Home as u32 + 1;

    /// 每个形体停着、动着、变到下一个的中间，画出来都得有东西。图在 out/shapes.png（没有显卡的机器跳过）
    #[test]
    fn every_shape_shows_and_never_vanishes_midway() {
        let Some((_alone, device, queue)) = crate::gfx::alone() else { return };
        let mut s = Shapes::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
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
        queue.write_buffer(&s.uniform, 0, bytemuck::cast_slice(&s.world(now)));
        let rgba = crate::gfx::offscreen(&device, &queue, (w, h), wgpu::Color::TRANSPARENT, |pass| s.draw(pass));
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

    /// 闪的点：亮的时候看得清，暗的时候也还在；不闪的一直亮着。只有点在闪时隔久一点才画
    #[test]
    fn a_dot_blinks_and_stays_cheap() {
        let Some((_alone, device, queue)) = crate::gfx::alone() else { return };
        let mut s = Shapes::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
        s.begin();
        s.calm = false;
        assert!(!s.moving());
        s.dot([4.0, 4.0, 8.0, 8.0], crate::gfx::NO_CLIP, 0x3366FF, false);
        assert!(!s.moving(), "不闪的不用重画");
        s.dot([20.0, 4.0, 8.0, 8.0], crate::gfx::NO_CLIP, 0x3366FF, true);
        assert!(s.moving() && s.pace(true) == Duration::from_millis(100));
        s.upload(&device, &queue, [32.0, 16.0], 1.0);
        let seen = |t: f32| {
            queue.write_buffer(&s.uniform, 0, bytemuck::cast_slice(&s.world(t)));
            let rgba = crate::gfx::offscreen(&device, &queue, (32, 16), wgpu::Color::TRANSPARENT, |pass| s.draw(pass));
            [8, 24].map(|x: usize| rgba[(8 * 32 + x) * 4 + 3])
        };
        let ([still, bright], [same, dim]) = (seen(BLINK), seen(BLINK * 1.5));
        assert!(still == 255 && same == 255 && bright > 250 && (30..90).contains(&dim), "{still} {bright} {same} {dim}");
        // 靠 CPU 画的：下一次正好在该换的时候
        (s.soft, s.now) = (true, BLINK * 0.25);
        assert!((0.3..0.35).contains(&s.pace(true).as_secs_f32()));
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
