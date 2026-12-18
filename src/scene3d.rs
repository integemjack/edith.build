//! 3D 总览的 GPU 部分：一种实例画三样东西——粗线段（屏幕空间加宽）、辉光、实心点。
//! 叠加混合，不用深度缓冲；离相机远的按雾淡出；带时间的点在回放没到时藏起来。

use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable, Debug, Default)]
pub struct Inst {
    pub a: [f32; 4],     // 起点 xyz，点的 w = 出现时间
    pub b: [f32; 4],     // 线段终点 xyz
    pub color: [f32; 4], // 线性颜色 + 透明度
    pub kind: [f32; 4],  // x: 0 线段 1 辉光 2 实心点；y: 线宽（逻辑像素）或大小；z: 1 = 按时间藏
}

impl Inst {
    pub fn seg(a: [f32; 3], b: [f32; 3], color: [f32; 4], width: f32) -> Inst {
        Inst { a: [a[0], a[1], a[2], 0.0], b: [b[0], b[1], b[2], 0.0], color, kind: [0.0, width, 0.0, 0.0] }
    }
    pub fn glow(p: [f32; 3], color: [f32; 4], size: f32) -> Inst {
        Inst { a: [p[0], p[1], p[2], 0.0], b: [0.0; 4], color, kind: [1.0, size, 0.0, 0.0] }
    }
    pub fn dot(p: [f32; 3], color: [f32; 4], size: f32) -> Inst {
        Inst { a: [p[0], p[1], p[2], 0.0], b: [0.0; 4], color, kind: [2.0, size, 0.0, 0.0] }
    }
    pub fn timed_dot(p: [f32; 3], t: f32, color: [f32; 4], size: f32) -> Inst {
        Inst { a: [p[0], p[1], p[2], t], b: [0.0; 4], color, kind: [2.0, size, 1.0, 0.0] }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct Uniform {
    pub vp: [[f32; 4]; 4],
    pub cam: [f32; 4],
    pub view: [f32; 4], // 视口物理像素宽、高，回放时间，缩放比
    pub fog: [f32; 4],
}

const WGSL: &str = r#"
struct U { vp: mat4x4<f32>, cam: vec4<f32>, view: vec4<f32>, fog: vec4<f32> };
@group(0) @binding(0) var<uniform> u: U;
struct I { @location(0) a: vec4<f32>, @location(1) b: vec4<f32>, @location(2) color: vec4<f32>, @location(3) kind: vec4<f32> };
struct O { @builtin(position) pos: vec4<f32>, @location(0) color: vec4<f32>, @location(1) uv: vec2<f32>, @location(2) mode: f32 };
fn fogf(p: vec3<f32>) -> f32 {
  let d = distance(p, u.cam.xyz);
  return clamp(1.0 - (d - u.fog.x) / (u.fog.y - u.fog.x), 0.0, 1.0);
}
@vertex fn vs(@builtin(vertex_index) vi: u32, i: I) -> O {
  let c = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
  var o: O;
  o.mode = i.kind.x;
  o.uv = c * 2.0 - 1.0;
  let px = u.view.xy;
  if (i.kind.x < 0.5) {
    let ca = u.vp * vec4<f32>(i.a.xyz, 1.0);
    let cb = u.vp * vec4<f32>(i.b.xyz, 1.0);
    if (ca.w <= 0.05 || cb.w <= 0.05) { o.pos = vec4<f32>(2.0, 2.0, 2.0, 1.0); o.color = vec4<f32>(0.0); return o; }
    let na = ca.xy / ca.w;
    let nb = cb.xy / cb.w;
    var dir = (nb - na) * px;
    let len = length(dir);
    if (len < 0.0001) { dir = vec2<f32>(1.0, 0.0); } else { dir = dir / len; }
    let nrm = vec2<f32>(-dir.y, dir.x);
    let p = mix(ca, cb, c.x);
    let w = i.kind.y * u.view.w;
    let off = nrm * (c.y * 2.0 - 1.0) * w / px;
    o.pos = vec4<f32>(p.xy + off * p.w, 0.5 * p.w, p.w);
    o.color = vec4<f32>(i.color.rgb, i.color.a * fogf(mix(i.a.xyz, i.b.xyz, c.x)));
    return o;
  }
  let cp = u.vp * vec4<f32>(i.a.xyz, 1.0);
  var size = i.kind.y;
  if (i.kind.z > 0.5) {
    let age = u.view.z - i.a.w;
    if (age < 0.0) { size = 0.0; } else if (age < 3.0) { size = size * 2.2; }
  }
  if (cp.w <= 0.05) { size = 0.0; }
  let s = size * u.view.w * 260.0 / max(cp.w, 0.05);
  let off = o.uv * s / px;
  o.pos = vec4<f32>(cp.xy + off * cp.w, 0.5 * cp.w, cp.w);
  var fade = fogf(i.a.xyz);
  if (i.kind.z > 0.5 && u.view.z - i.a.w > 3.0) { fade = fade * 0.55; }
  o.color = vec4<f32>(i.color.rgb, i.color.a * fade);
  return o;
}
@fragment fn fs(o: O) -> @location(0) vec4<f32> {
  if (o.mode < 0.5) { return vec4<f32>(o.color.rgb * o.color.a, o.color.a); }
  let r = length(o.uv);
  if (r > 1.0) { discard; }
  var a: f32;
  if (o.mode < 1.5) { a = pow(1.0 - r, 2.4); } else { a = clamp((1.0 - r) * 2.5, 0.0, 1.0); }
  a = a * o.color.a;
  return vec4<f32>(o.color.rgb * a, a);
}
"#;

pub struct Scene3d {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    statics: wgpu::Buffer,
    static_n: usize,
    dynamic: wgpu::Buffer,
    dyn_cap: usize,
    dyn_n: usize,
}

fn make(device: &wgpu::Device, n: usize, label: &str) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (n.max(1) * std::mem::size_of::<Inst>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl Scene3d {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Scene3d {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("scene3d"), source: wgpu::ShaderSource::Wgsl(WGSL.into()) });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene3d uniform"),
            size: std::mem::size_of::<Uniform>() as u64,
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
        let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene3d"),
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
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState { color: add, alpha: add }), write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            cache: None,
            multiview_mask: None,
        });
        Scene3d { pipeline, uniform, bind, statics: make(device, 1, "statics"), static_n: 0, dynamic: make(device, 1024, "dynamic"), dyn_cap: 1024, dyn_n: 0 }
    }

    pub fn set_statics(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, v: &[Inst]) {
        self.statics = make(device, v.len(), "statics");
        queue.write_buffer(&self.statics, 0, bytemuck::cast_slice(v));
        self.static_n = v.len();
    }

    pub fn update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, u: &Uniform, v: &[Inst]) {
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(u));
        if v.len() > self.dyn_cap {
            self.dyn_cap = v.len().next_power_of_two();
            self.dynamic = make(device, self.dyn_cap, "dynamic");
        }
        if !v.is_empty() {
            queue.write_buffer(&self.dynamic, 0, bytemuck::cast_slice(v));
        }
        self.dyn_n = v.len();
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        if self.static_n > 0 {
            pass.set_vertex_buffer(0, self.statics.slice(..));
            pass.draw(0..4, 0..self.static_n as u32);
        }
        if self.dyn_n > 0 {
            pass.set_vertex_buffer(0, self.dynamic.slice(..));
            pass.draw(0..4, 0..self.dyn_n as u32);
        }
    }
}
