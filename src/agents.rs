//! Agent 树：回放数据（同对比原型的 sessions.json）、2D 缩放图、3D 总览（相机、布局、标签、点选）。

use glam::{Mat4, Vec2, Vec3, Vec4};
use serde::Deserialize;

use crate::look;
use crate::gfx::{rgba, Quad};
use crate::scene3d::{Inst, Uniform};
use crate::text::{Src, TextSys};

#[derive(Deserialize)]
struct RawSession {
    title: String,
    turns: Vec<(f32, String, String)>,
    agents: Vec<RawAgent>,
    end: f32,
}

#[derive(Deserialize)]
struct RawAgent {
    id: usize,
    parent: Option<usize>,
    name: String,
    kind: String,
    status: String,
    start: f32,
    end: f32,
    steps: Vec<serde_json::Value>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Think,
    Text,
    Tool,
    Spawn,
}

pub struct Step {
    pub t: f32,
    pub d: f32,
    pub kind: StepKind,
    pub label: String,
    pub fail: bool,
}

pub struct Agent {
    pub id: usize,
    /// 大脑里的 id（主智能体、回放的是空的）
    pub key: String,
    pub parent: Option<usize>,
    pub name: String,
    pub main: bool,
    /// 真的正在干（回放的按时间算）
    pub live: bool,
    /// 派出去了，还在排队
    pub wait: bool,
    pub fail: bool,
    pub task: String,
    pub reply: String,
    pub start: f32,
    pub end: f32,
    pub steps: Vec<Step>,
}

pub struct Session {
    pub title: String,
    pub turns: Vec<(f32, String)>,
    pub agents: Vec<Agent>,
    pub end: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum St {
    Pending,
    Run,
    Idle,
    Done,
    Fail,
}

impl Agent {
    pub fn step_index(&self, t: f32) -> Option<usize> {
        let i = self.steps.partition_point(|s| s.t <= t);
        if i == 0 { None } else { Some(i - 1) }
    }
    pub fn step_at(&self, t: f32) -> Option<&Step> {
        let s = &self.steps[self.step_index(t)?];
        if t < s.t + s.d { Some(s) } else { None }
    }
    pub fn state(&self, t: f32) -> St {
        if t < self.start {
            St::Pending
        } else if self.main {
            // 太短的步子画长过一点，会伸到结尾外面：到头了就不算
            if self.live || (t < self.end && self.step_at(t).is_some()) { St::Run } else { St::Idle }
        } else if t < self.end {
            if self.wait { St::Idle } else { St::Run }
        } else if self.fail {
            St::Fail
        } else {
            St::Done
        }
    }
}

pub fn load(path: &str) -> Vec<Session> {
    let raw: Vec<RawSession> = serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_else(|e| panic!("读不到 {path}：{e}"))).expect("解析回放数据");
    raw.into_iter()
        .map(|s| Session {
            title: s.title,
            turns: s.turns.into_iter().map(|t| (t.0, t.1)).collect(),
            end: s.end,
            agents: s
                .agents
                .into_iter()
                .map(|a| Agent {
                    id: a.id,
                    key: String::new(),
                    live: false,
                    wait: false,
                    task: String::new(),
                    reply: String::new(),
                    parent: a.parent,
                    name: a.name,
                    main: a.kind == "main",
                    fail: a.status == "fail",
                    start: a.start,
                    end: a.end,
                    steps: a
                        .steps
                        .iter()
                        .map(|v| Step {
                            t: v[0].as_f64().unwrap_or(0.0) as f32,
                            d: v[1].as_f64().unwrap_or(0.0) as f32,
                            kind: match v[2].as_str().unwrap_or("") {
                                "think" => StepKind::Think,
                                "text" => StepKind::Text,
                                "spawn" => StepKind::Spawn,
                                _ => StepKind::Tool,
                            },
                            label: v[3].as_str().unwrap_or("").to_string(),
                            fail: v[4].as_str() == Some("fail"),
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect()
}

pub const C_MAIN: u32 = look::MAIN;
pub const C_RUN: u32 = look::BLUE;
pub const C_DONE: u32 = look::DIM;
pub const C_FAIL: u32 = look::RED;
pub const C_THINK: u32 = look::VIOLET;
pub const C_TEXT: u32 = look::INK;
pub const C_TOOL: u32 = look::CYAN;
pub const C_SPAWN: u32 = look::YELLOW;

pub fn step_color(s: &Step) -> u32 {
    match s.kind {
        StepKind::Spawn => C_SPAWN,
        _ if s.fail => C_FAIL,
        StepKind::Think => C_THINK,
        StepKind::Text => C_TEXT,
        StepKind::Tool => C_TOOL,
    }
}

pub fn agent_color(a: &Agent, st: St) -> u32 {
    if a.main {
        C_MAIN
    } else {
        match st {
            St::Run => C_RUN,
            St::Fail => C_FAIL,
            _ => C_DONE,
        }
    }
}

fn fmt_t(t: f32) -> String {
    let t = t.max(0.0) as u32;
    format!("{}:{:02}", t / 60, t % 60)
}

pub struct Replay {
    pub sessions: Vec<Session>,
    pub cur: usize,
    pub now: f32,
    pub playing: bool,
    pub speed: f32,
    pub sel: usize,
    pub follow: bool,
}

impl Replay {
    pub fn s(&self) -> &Session {
        &self.sessions[self.cur]
    }
    pub fn tick(&mut self, dt: f32) {
        if self.playing {
            self.now += dt * self.speed;
            let end = self.s().end;
            if self.now >= end {
                self.now = end;
                self.playing = false;
            }
        }
    }
}

// ---------------- 2D ----------------

pub struct Timeline2d {
    pub t0: f32,
    pub pps: f32,
    lanes: Vec<usize>,
    lane_h: f32,
    rect: [f32; 4],
    top: f32,
    pub drag: Option<(f32, f32, bool)>,
    /// 没自己缩放过：跟着会话变长，一直看得到全程
    pub fit: bool,
}

const GUTTER: f32 = 118.0;

impl Timeline2d {
    pub fn new() -> Timeline2d {
        Timeline2d { t0: 0.0, pps: 2.0, lanes: Vec::new(), lane_h: 20.0, rect: [0.0; 4], top: 0.0, drag: None, fit: true }
    }

    pub fn reset(&mut self, w: f32, end: f32) {
        self.pps = ((w - GUTTER) / end.min(300.0)).max(0.15);
        self.fit = true;
    }

    fn x(&self, t: f32) -> f32 {
        self.rect[0] + GUTTER + (t - self.t0) * self.pps
    }

    pub fn wheel(&mut self, r: &mut Replay, dx: f32, dy: f32, mx: f32) {
        if dx.abs() > dy.abs() {
            self.t0 += dx / self.pps;
            r.follow = false;
            return;
        }
        self.fit = false;
        let lx = mx - self.rect[0] - GUTTER;
        let t_at = self.t0 + lx / self.pps;
        self.pps = (self.pps * (-dy * 0.0022).exp()).clamp(0.05, 400.0);
        if !r.follow || lx < 0.0 {
            self.t0 = t_at - lx / self.pps;
        }
    }

    pub fn lane_at(&self, y: f32) -> Option<usize> {
        let i = ((y - self.top) / self.lane_h).floor();
        if i < 0.0 {
            return None;
        }
        self.lanes.get(i as usize).copied()
    }

    pub fn draw(&mut self, rect: [f32; 4], r: &Replay, text: &mut TextSys, quads: &mut Vec<Quad>) {
        self.rect = rect;
        let s = r.s();
        let now = r.now;
        let clip = [rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]];
        let plot = [rect[0] + GUTTER, rect[1], rect[0] + rect[2], rect[1] + rect[3]];
        let w = rect[2] - GUTTER;
        if r.follow {
            self.t0 = now - w * 0.82 / self.pps;
        }
        let mut lanes: Vec<usize> = s.agents.iter().filter(|a| a.start <= now).map(|a| a.id).collect();
        lanes.sort_by(|&x, &y| if x == 0 { std::cmp::Ordering::Less } else if y == 0 { std::cmp::Ordering::Greater } else { s.agents[x].start.total_cmp(&s.agents[y].start).then(x.cmp(&y)) });
        self.lanes = lanes;
        let n = self.lanes.len().max(1) as f32;
        let axis = 30.0;
        self.top = rect[1] + axis + 10.0;
        let lh = ((rect[3] - axis - 24.0) / n).clamp(11.0, 26.0);
        self.lane_h = lh;
        let span = w / self.pps;
        // 刻度
        let step_t = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1200.0].into_iter().find(|v| v * self.pps > 70.0).unwrap_or(1800.0);
        let mut t = (self.t0 / step_t).ceil() * step_t;
        while t < self.t0 + span {
            let x = self.x(t);
            quads.push(Quad::new(x, self.top - 4.0, 1.0, n * lh + 4.0, rgba(look::FILL2, 1.0), 0.0, plot));
            let (k, _, _) = text.label(&fmt_t(t), 11.0, false, None);
            text.push(Src::Label(k), x + 3.0, rect[1] + 8.0, plot, look::FAINT);
            t += step_t;
        }
        for (tt, _) in &s.turns {
            let x = self.x(*tt);
            quads.push(Quad::new(x - 3.0, self.top - 14.0, 6.0, 6.0, rgba(C_MAIN, 0.9), 3.0, plot));
        }
        let fine = self.pps > 6.0;
        // 派出连线
        for a in &s.agents {
            let Some(p) = a.parent else { continue };
            if now < a.start {
                continue;
            }
            let (Some(pl), Some(cl)) = (self.lanes.iter().position(|&x| x == p), self.lanes.iter().position(|&x| x == a.id)) else { continue };
            let x = self.x(a.start);
            let (y0, y1) = (self.top + pl as f32 * lh + lh / 2.0, self.top + cl as f32 * lh + lh / 2.0);
            quads.push(Quad::new(x, y0.min(y1), 1.0, (y1 - y0).abs(), rgba(C_SPAWN, 0.45), 0.0, plot));
        }
        let lanes = std::mem::take(&mut self.lanes);
        for (li, &id) in lanes.iter().enumerate() {
            let a = &s.agents[id];
            let y = self.top + li as f32 * lh;
            let st = a.state(now);
            if id == r.sel {
                quads.push(Quad::new(rect[0], y, rect[2], lh, rgba(look::ACCENT, 0.09), 0.0, clip));
            }
            let e = a.end.min(now);
            let (xa, xb) = (self.x(a.start), self.x(e));
            let bh = (lh - 6.0).max(4.0);
            if xb >= plot[0] && xa <= plot[2] {
                let alpha = if a.main { 0.28 } else if fine { 0.18 } else if st == St::Run { 0.85 } else { 0.45 };
                quads.push(Quad::new(xa, y + (lh - bh) / 2.0, (xb - xa).max(1.5), bh, rgba(agent_color(a, st), alpha), 2.0, plot));
                if fine || a.main {
                    let i0 = a.step_index(self.t0).unwrap_or(0);
                    let i1 = a.step_index(now.min(self.t0 + span)).map(|i| i + 1).unwrap_or(0);
                    let mut last_px = f32::MIN;
                    for sp in &a.steps[i0.min(a.steps.len())..i1.min(a.steps.len())] {
                        let sx = self.x(sp.t);
                        let ex = self.x((sp.t + sp.d).min(now)).min(plot[2]);
                        let sw = (ex - sx - if fine { 1.0 } else { 0.0 }).max(1.5);
                        if !fine && sx < last_px + 0.75 {
                            continue; // 缩得很小时同一像素只画一个
                        }
                        last_px = sx;
                        let hh = if sp.kind == StepKind::Spawn { bh * 0.3 } else if a.main && !fine { bh * 0.5 } else { bh };
                        let al = if st == St::Run || a.main { 0.95 } else { 0.55 };
                        quads.push(Quad::new(sx, y + (lh - hh) / 2.0, sw, hh, rgba(step_color(sp), al), 1.5, plot));
                        if fine && sw > 54.0 && lh >= 15.0 {
                            let (k, _, lh2) = text.label(&sp.label, 11.0, false, Some(sw - 6.0));
                            text.push(Src::Label(k), sx + 3.0, y + (lh - lh2) / 2.0, [sx, y, sx + sw - 2.0, y + lh], look::BG);
                        }
                    }
                }
                if st == St::Run && !a.main {
                    quads.push(Quad::new(xb - 3.5, y + lh / 2.0 - 3.5, 7.0, 7.0, rgba(C_RUN, 1.0), 3.5, plot));
                }
            }
            // 名字
            let c = if st == St::Pending { look::FILL3 } else { agent_color(a, st) };
            quads.push(Quad::new(rect[0] + 9.0, y + lh / 2.0 - 3.5, 7.0, 7.0, rgba(c, 1.0), 3.5, clip));
            let (k, _, h2) = text.label(&a.name, if lh < 14.0 { 10.5 } else { 11.5 }, id == r.sel, Some(GUTTER - 26.0));
            let tc = if id == r.sel { look::INK } else if st == St::Run || a.main { look::SOFT } else { look::DIM };
            text.push(Src::Label(k), rect[0] + 20.0, y + (lh - h2) / 2.0, [rect[0], y, rect[0] + GUTTER - 4.0, y + lh], tc);
        }
        self.lanes = lanes;
        let xn = self.x(now);
        quads.push(Quad::new(xn, self.top - 18.0, 1.5, n * lh + 18.0, rgba(C_RUN, 0.9), 0.0, plot));
    }
}

// ---------------- 3D ----------------

/// 右手系、深度 0..1（wgpu 的裁剪空间）
fn perspective_rh(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (fov_y * 0.5).tan();
    let r = far / (near - far);
    Mat4::from_cols(Vec4::new(f / aspect, 0.0, 0.0, 0.0), Vec4::new(0.0, f, 0.0, 0.0), Vec4::new(0.0, 0.0, r, -1.0), Vec4::new(0.0, 0.0, r * near, 0.0))
}

fn look_at_rh(eye: Vec3, center: Vec3, up: Vec3) -> Mat4 {
    let f = (center - eye).normalize();
    let s = f.cross(up).normalize();
    let u = s.cross(f);
    Mat4::from_cols(
        Vec4::new(s.x, u.x, -f.x, 0.0),
        Vec4::new(s.y, u.y, -f.y, 0.0),
        Vec4::new(s.z, u.z, -f.z, 0.0),
        Vec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

pub struct Overview3d {
    pub theta: f32,
    pub phi: f32,
    pub dist: f32,
    pub tz: f32,
    k: f32,
    pos: Vec<Vec2>,
    pub drag: Option<(f32, f32, f32, f32, f32, bool, bool)>,
    heads: Vec<(usize, f32, f32)>,
    rect: [f32; 4],
    pub vp: Mat4,
}

impl Overview3d {
    pub fn new() -> Overview3d {
        Overview3d { theta: 0.75, phi: 1.12, dist: 52.0, tz: 0.0, k: 0.1, pos: Vec::new(), drag: None, heads: Vec::new(), rect: [0.0; 4], vp: Mat4::IDENTITY }
    }

    fn z(&self, t: f32) -> f32 {
        -t * self.k
    }

    /// 换会话时：布局 + 不变的实例（每一步一个点、用户说话处的环）
    pub fn setup(&mut self, s: &Session) -> Vec<Inst> {
        self.k = (230.0 / s.end).min(0.22f32.max(14.0 / s.end)); // 几秒的会话也拉开，不挤成一团
        let mut kids: Vec<&Agent> = s.agents.iter().filter(|a| !a.main).collect();
        kids.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.id.cmp(&b.id)));
        self.pos = vec![Vec2::ZERO; s.agents.len()];
        for (i, a) in kids.iter().enumerate() {
            let ang = i as f32 * 0.62 + 0.4;
            let r = 9.0 + i as f32 * 0.32;
            self.pos[a.id] = Vec2::new(ang.cos() * r, ang.sin() * r * 0.78);
        }
        let mut v = Vec::new();
        let mut k = 0u32;
        for a in &s.agents {
            let p = self.pos[a.id];
            for sp in &a.steps {
                let jitter = if a.main { 0.9 } else { 0.45 } * if sp.kind == StepKind::Tool { 1.0 } else { 0.5 };
                let ang = k as f32 * 2.39996;
                let size = if sp.kind == StepKind::Spawn { 2.2 } else if sp.fail { 1.6 } else { 1.0 };
                v.push(Inst::timed_dot([p.x + ang.cos() * jitter, p.y + ang.sin() * jitter, self.z(sp.t)], sp.t, rgba(step_color(sp), 0.9), size));
                k += 1;
            }
        }
        for (t, _) in &s.turns {
            let z = self.z(*t);
            let n = 28;
            for i in 0..n {
                let a0 = i as f32 / n as f32 * std::f32::consts::TAU;
                let a1 = (i + 1) as f32 / n as f32 * std::f32::consts::TAU;
                v.push(Inst::seg([a0.cos() * 1.7, a0.sin() * 1.7, z], [a1.cos() * 1.7, a1.sin() * 1.7, z], rgba(C_MAIN, 0.35), 1.0));
            }
        }
        v
    }

    /// 跟随时自动取景：把最近 4 分钟（和其间开着的子智能体）整个装进画面；滚轮缩放是在这之上的倍数。
    pub fn camera(&mut self, r: &Replay, aspect: f32) -> (Mat4, Vec3) {
        let s = r.s();
        let zn = self.z(r.now);
        let from = (r.now - 240.0).max(0.0);
        let z0 = self.z(from);
        let mut rxy: f32 = 3.0;
        for a in &s.agents {
            if a.start <= r.now && a.end >= from {
                rxy = rxy.max(self.pos[a.id].length() + 2.0);
            }
        }
        let half_z = (z0 - zn).abs() / 2.0 + 2.0;
        let rad = (rxy * rxy + half_z * half_z).sqrt();
        let fov: f32 = 50f32.to_radians();
        let half = (fov / 2.0).min(((fov / 2.0).tan() * aspect).atan());
        let auto = rad / half.sin();
        if r.follow {
            self.tz = (z0 + zn) / 2.0;
        }
        let dist = auto * self.dist / 52.0;
        let target = Vec3::new(0.0, 0.0, self.tz);
        let eye = target + Vec3::new(dist * self.phi.sin() * self.theta.sin(), dist * self.phi.cos(), dist * self.phi.sin() * self.theta.cos());
        let view = look_at_rh(eye, target, Vec3::Y);
        let proj = perspective_rh(fov, aspect, 0.1, 1000.0);
        (proj * view, eye)
    }

    fn bez(a: Vec3, c: Vec3, b: Vec3, t: f32) -> Vec3 {
        a * (1.0 - t) * (1.0 - t) + c * 2.0 * (1.0 - t) * t + b * t * t
    }

    /// 每帧：会动的实例 + 标签；rect 是面板（逻辑像素）
    pub fn frame(&mut self, r: &Replay, rect: [f32; 4], scale: f32, time: f32, text: &mut TextSys) -> (Uniform, Vec<Inst>) {
        self.rect = rect;
        let s = r.s();
        let now = r.now;
        let (vp, eye) = self.camera(r, rect[2] / rect[3].max(1.0));
        self.vp = vp;
        let zn = self.z(now);
        let mut v = Vec::new();
        let pulse = 0.75 + 0.25 * (time * 6.0).sin();
        // 「现在」的环
        let n = 72;
        for i in 0..n {
            let a0 = i as f32 / n as f32 * std::f32::consts::TAU;
            let a1 = (i + 1) as f32 / n as f32 * std::f32::consts::TAU;
            v.push(Inst::seg([a0.cos() * 21.0, a0.sin() * 21.0, zn], [a1.cos() * 21.0, a1.sin() * 21.0, zn], rgba(C_RUN, 0.12), 1.0));
        }
        // 派出 / 交回的弧线
        for a in &s.agents {
            let Some(p) = a.parent else { continue };
            if now < a.start {
                continue;
            }
            let (pp, q) = (self.pos[p], self.pos[a.id]);
            let za = self.z(a.start);
            let (ps, qs) = (Vec3::new(pp.x, pp.y, za), Vec3::new(q.x, q.y, za));
            let c = Vec3::new((pp.x + q.x) / 2.0, (pp.y + q.y) / 2.0 + 3.0, za + 1.2);
            let steps = 16;
            for i in 0..steps {
                let (t0, t1) = (i as f32 / steps as f32, (i + 1) as f32 / steps as f32);
                v.push(Inst::seg(Self::bez(ps, c, qs, t0).into(), Self::bez(ps, c, qs, t1).into(), rgba(C_SPAWN, 0.5), 1.0));
            }
            if now >= a.end {
                let ze = self.z(a.end);
                let (qe, pe) = (Vec3::new(q.x, q.y, ze), Vec3::new(pp.x, pp.y, ze));
                let c2 = Vec3::new((pp.x + q.x) / 2.0, (pp.y + q.y) / 2.0 - 2.0, ze);
                let col = rgba(if a.fail { C_FAIL } else { C_DONE }, 0.3);
                for i in 0..steps {
                    let (t0, t1) = (i as f32 / steps as f32, (i + 1) as f32 / steps as f32);
                    v.push(Inst::seg(Self::bez(qe, c2, pe, t0).into(), Self::bez(qe, c2, pe, t1).into(), col, 1.0));
                }
                let since = now - a.end;
                if since < 6.0 {
                    let p = Self::bez(qe, c2, pe, since / 6.0);
                    v.push(Inst::glow(p.into(), rgba(if a.fail { C_FAIL } else { look::INK }, 0.9), 4.0));
                }
            }
        }
        // 每个智能体：轨迹、头、辉光、标签
        self.heads.clear();
        let w = rect[2];
        let h = rect[3];
        let mut placed: Vec<[f32; 4]> = Vec::new();
        let mut order: Vec<&Agent> = s.agents.iter().collect();
        order.sort_by_key(|a| (a.id != r.sel, !a.main, a.state(now) != St::Run));
        for a in order {
            if now < a.start {
                continue;
            }
            let st = a.state(now);
            let p = self.pos[a.id];
            let e = self.z(a.end.min(now));
            let col = agent_color(a, st);
            let lit = st == St::Run || a.main;
            v.push(Inst::seg([p.x, p.y, self.z(a.start)], [p.x, p.y, e], rgba(col, if lit { 0.9 } else { 0.35 }), if a.main { 2.0 } else { 1.5 }));
            let head = [p.x, p.y, e];
            let sc = if st == St::Run { pulse * if a.main { 1.3 } else { 1.15 } + 0.2 } else if a.id == r.sel { 1.0 } else { 0.7 };
            v.push(Inst::dot(head, rgba(col, 1.0), if a.main { 3.2 } else { 2.2 } * sc));
            if st == St::Run || a.id == r.sel {
                v.push(Inst::glow(head, rgba(if a.id == r.sel && st != St::Run { look::INK } else { col }, if st == St::Run { 0.8 * pulse } else { 0.4 }), 9.0));
            }
            // 投到屏幕：给点选和标签用
            let c = vp * Vec4::new(head[0], head[1], head[2], 1.0);
            if c.w <= 0.05 {
                continue;
            }
            let (sx, sy) = (rect[0] + (c.x / c.w * 0.5 + 0.5) * w, rect[1] + (-c.y / c.w * 0.5 + 0.5) * h);
            self.heads.push((a.id, sx, sy));
            if std::env::var("EDITH_DEBUG3D").is_ok() {
                eprintln!("head {} {:?} pos={:?} clip=({:.1},{:.1},{:.1},{:.1}) screen=({sx:.0},{sy:.0}) st={}", a.id, a.name, head, c.x, c.y, c.z, c.w, st as u8);
            }
            if !(st == St::Run || a.id == r.sel || a.main) || sx < rect[0] - 40.0 || sx > rect[0] + w || sy < rect[1] || sy > rect[1] + h {
                continue;
            }
            let what = match (a.step_at(now), st) {
                (Some(sp), _) => format!("{} · {}", a.name, sp.label),
                (None, St::Idle) => format!("{} · 等着", a.name),
                (None, St::Fail) => format!("{} · 没做成", a.name),
                (None, St::Done) => format!("{} · 做完", a.name),
                _ => a.name.clone(),
            };
            let (k, lw, lh) = text.label(&what, 12.0, a.id == r.sel, Some(250.0));
            // 避让：先放右边，挤了或出界放左边，再不行就不画（选中的和主智能体优先，见下面的排序）
            let cands = [(sx + 12.0, sy - lh / 2.0), (sx - 12.0 - lw - 12.0, sy - lh / 2.0)];
            let fits = |x: f32, y: f32, placed: &Vec<[f32; 4]>| {
                x >= rect[0] + 4.0
                    && x + lw + 12.0 <= rect[0] + w - 4.0
                    && placed.iter().all(|q| x + lw + 12.0 < q[0] || x > q[2] || y + lh + 3.0 < q[1] || y > q[3])
            };
            let Some(&(lx, ly)) = cands.iter().find(|c| fits(c.0, c.1, &placed)) else { continue };
            placed.push([lx, ly - 2.0, lx + lw + 12.0, ly + lh + 3.0]);
            text.push(Src::Label(k), lx + 6.0, ly + 1.0, [rect[0], rect[1], rect[0] + w, rect[1] + h], if a.main && st != St::Run { look::SOFT } else { look::INK });
            let _ = scale;
        }
        let u = Uniform {
            vp: vp.to_cols_array_2d(),
            cam: [eye.x, eye.y, eye.z, 0.0],
            view: [rect[2] * scale, rect[3] * scale, now, scale],
            fog: [(eye - Vec3::new(0.0, 0.0, self.tz)).length() * 0.9, (eye - Vec3::new(0.0, 0.0, self.tz)).length() * 2.6, 0.0, 0.0],
        };
        (u, v)
    }

    /// 标签底板（在文字下面画）
    pub fn label_plates(&self, text: &TextSys, quads: &mut Vec<Quad>) {
        let clip = [self.rect[0], self.rect[1], self.rect[0] + self.rect[2], self.rect[1] + self.rect[3]];
        for it in text.items.iter().rev() {
            let crate::text::Src::Label(k) = it.src else { continue };
            if it.clip != clip {
                continue;
            }
            if let Some(l) = text.labels.get(&k) {
                quads.push(Quad::new(it.x - 6.0, it.y - 2.0, l.w + 12.0, l.h + 3.0, rgba(look::BG, 0.8), 6.0, clip));
            }
        }
    }

    pub fn pick(&self, x: f32, y: f32) -> Option<usize> {
        let mut best = None;
        let mut bd = 28.0 * 28.0;
        for &(id, sx, sy) in &self.heads {
            let d = (sx - x).powi(2) + (sy - y).powi(2);
            if d < bd {
                bd = d;
                best = Some(id);
            }
        }
        best
    }
}
