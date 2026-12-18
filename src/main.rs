//! EDITH 桌面端技术验证：winit + wgpu + glyphon。
//! 左边对话（真实长文、流式、输入法），右边 Agent 树（2D 缩放图 / 3D 总览，同一份回放）。
//! 不动时不重画；--bench 跑脚本量帧耗时，--shot 截图。

mod agents;
mod chat;
mod composer;
mod gfx;
mod scene3d;
mod text;

use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use agents::{Overview3d, Replay, Timeline2d};
use chat::Chat;
use composer::Composer;
use gfx::{rgba, Gpu, Quad, QuadRenderer, NO_CLIP};
use scene3d::Scene3d;
use text::{Src, TextSys};

const BG: u32 = 0x16171A;
const PANEL: u32 = 0x1E2024;

#[derive(Clone, Default)]
struct Opts {
    docs: String,
    data: String,
    bench: Option<String>,
    frames: usize,
    rate: f32,
    one_paragraph: bool,
    shot: Option<String>,
    shot_after: usize,
    panel3d: bool,
    t: Option<f32>,
    session: usize,
    width: f64,
    height: f64,
    quit_after: Option<f32>,
}

fn opts() -> Opts {
    let mut o = Opts {
        docs: "/Volumes/My Disk/agent/qt/docs".into(),
        data: "data/sessions.json".into(),
        frames: 600,
        rate: 2000.0,
        shot_after: 30,
        width: 1440.0,
        height: 900.0,
        ..Default::default()
    };
    let a: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < a.len() {
        let v = a.get(i + 1).cloned().unwrap_or_default();
        let mut took_value = true;
        match a[i].as_str() {
            "--docs" => o.docs = v,
            "--data" => o.data = v,
            "--bench" => o.bench = Some(v),
            "--frames" => o.frames = v.parse().unwrap_or(600),
            "--rate" => o.rate = v.parse().unwrap_or(2000.0),
            "--shot" => o.shot = Some(v),
            "--shot-after" => o.shot_after = v.parse().unwrap_or(30),
            "--panel" => o.panel3d = v == "3d",
            "--t" => o.t = v.parse().ok(),
            "--session" => o.session = v.parse().unwrap_or(0),
            "--quit-after" => o.quit_after = v.parse().ok(),
            "--size" => {
                let mut p = v.split('x');
                o.width = p.next().and_then(|x| x.parse().ok()).unwrap_or(1440.0);
                o.height = p.next().and_then(|x| x.parse().ok()).unwrap_or(900.0);
            }
            "--one-paragraph" => {
                o.one_paragraph = true;
                took_value = false;
            }
            _ => took_value = false,
        }
        i += if took_value { 2 } else { 1 };
    }
    o
}

fn load_docs(dir: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
                .filter_map(|e| Some((e.file_name().to_string_lossy().to_string(), std::fs::read_to_string(e.path()).ok()?)))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[derive(Default)]
struct Stats {
    cpu: Vec<f64>,
    layout: Vec<f64>,
    acquire: Vec<f64>,
    interval: Vec<f64>,
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    s[((s.len() - 1) as f64 * p).round() as usize]
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Panel2d,
    Panel3d,
    Play,
    Speed,
    Session,
}

struct State {
    window: Arc<Window>,
    gpu: Gpu,
    quads: QuadRenderer,
    scene: Scene3d,
    text: TextSys,
    chat: Chat,
    composer: Composer,
    replay: Replay,
    tl: Timeline2d,
    ov: Overview3d,
    panel3d: bool,
    mods: ModifiersState,
    mouse: (f32, f32),
    hits: Vec<([f32; 4], Hit)>,
    stats: Stats,
    frame_no: usize,
    last: Instant,
    started: Instant,
    docs: Vec<(String, String)>,
    bench_frames: usize,
    chat_rect: [f32; 4],
    view_rect: [f32; 4],
}

struct App {
    o: Opts,
    st: Option<State>,
}

fn fmt_t(t: f32) -> String {
    let t = t.max(0.0) as u32;
    format!("{}:{:02}", t / 60, t % 60)
}

impl State {
    fn scale(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    fn logical(&self) -> (f32, f32) {
        let s = self.scale();
        (self.gpu.config.width as f32 / s, self.gpu.config.height as f32 / s)
    }

    fn load_session(&mut self, i: usize) {
        self.replay.cur = i % self.replay.sessions.len();
        self.replay.now = 0.0;
        self.replay.sel = 0;
        self.replay.follow = true;
        self.replay.playing = true;
        let statics = self.ov.setup(&self.replay.sessions[self.replay.cur]);
        self.scene.set_statics(&self.gpu.device, &self.gpu.queue, &statics);
        let (w, _) = self.logical();
        self.tl.reset(w * 0.44, self.replay.s().end);
    }

    fn send(&mut self) {
        let t = self.composer.take();
        if t.trim().is_empty() {
            return;
        }
        self.chat.push_message(true, &t);
        self.chat.at_bottom = true;
        // 假回复：拿一篇文档当流式输出（约每秒 90 字，接近真实模型）
        let src = self.docs.iter().find(|d| d.0 == "REMOTE.md").map(|d| d.1.chars().take(6000).collect::<String>()).unwrap_or_else(|| "收到。".into());
        self.chat.start_stream(&src, 90.0);
    }

    fn composer_rect(&self) -> [f32; 4] {
        let c = self.chat_rect;
        let w = (c[2] - 48.0).min(760.0);
        let h = (self.composer.lines_h.min(chat::LINE * 8.0) + 24.0).max(48.0);
        [c[0] + (c[2] - w) / 2.0, c[1] + c[3] - h - 16.0, w, h]
    }

    fn update_ime_area(&self) {
        let r = self.composer_rect();
        let (x, y) = (r[0] + 16.0 + self.composer.caret.0, r[1] + 12.0 + self.composer.caret.1);
        self.window.set_ime_cursor_area(LogicalPosition::new(x as f64, y as f64), LogicalSize::new(2.0, chat::LINE as f64));
    }

    fn relayout_composer(&mut self) {
        let w = self.composer_rect()[2] - 32.0;
        self.composer.layout(&mut self.text.fs, w);
        self.update_ime_area();
    }

    fn bench_step(&mut self, kind: &str, o: &Opts) {
        let f = self.bench_frames;
        match kind {
            "stream" if f == 0 => {
                let mut src: String = self.docs.iter().map(|d| d.1.as_str()).collect::<Vec<_>>().join("\n");
                if o.one_paragraph {
                    src = src.replace('\n', " ");
                }
                self.chat.at_bottom = true;
                self.chat.start_stream(&src, o.rate);
            }
            "scroll" => {
                let fs = &mut self.text.fs;
                if f == 0 {
                    self.chat.scroll_to_fraction(0.0, fs);
                    self.chat.at_bottom = false;
                } else {
                    self.chat.scroll_by(self.chat_rect[3] * 0.33, fs);
                }
            }
            "jump" => {
                // 每帧跳到另一个位置：最坏情况（几乎每帧都是没排过的段）
                let fr = (f as f32 * 0.618_034) % 1.0;
                let fs = &mut self.text.fs;
                self.chat.scroll_to_fraction(fr, fs);
                self.chat.at_bottom = false;
            }
            "replay" if f == 0 => {
                self.replay.speed = 100.0;
                self.replay.playing = true;
            }
            _ => {}
        }
        self.bench_frames += 1;
    }

    fn render(&mut self, o: &Opts) -> bool {
        let t_frame = Instant::now();
        let dt = (t_frame - self.last).as_secs_f32().min(0.1);
        if self.frame_no > 0 {
            self.stats.interval.push((t_frame - self.last).as_secs_f64() * 1000.0);
        }
        self.last = t_frame;
        if let Some(b) = o.bench.clone() {
            self.bench_step(&b, o);
        }
        self.chat.tick(dt);
        self.replay.tick(dt);
        let scale = self.scale();
        let (w, h) = self.logical();
        let mut cw = (w * 0.56).round();
        if o.bench.as_deref() == Some("resize") {
            cw = (w * 0.56 + (self.bench_frames as f32 * 0.21).sin() * w * 0.2).round();
        }
        self.chat_rect = [0.0, 0.0, cw, h];
        let p = [cw, 0.0, w - cw, h];
        self.text.begin();
        let mut under: Vec<Quad> = Vec::new();
        let mut over: Vec<Quad> = Vec::new();
        self.hits.clear();

        // ---- 左：对话 ----
        self.relayout_composer();
        let cr = self.composer_rect();
        let list = [0.0, 0.0, cw, cr[1] - 6.0];
        self.chat.draw(list, &mut self.text, &mut under);
        under.push(Quad::new(cr[0], cr[1], cr[2], cr[3], rgba(0x24272C, 1.0), 16.0, NO_CLIP));
        let cclip = [cr[0], cr[1], cr[0] + cr[2], cr[1] + cr[3]];
        self.composer.draw(cr[0] + 16.0, cr[1] + 12.0, cclip, &mut self.text, &mut under, true);

        // ---- 右：Agent 树 ----
        under.push(Quad::new(p[0], p[1], p[2], p[3], rgba(PANEL, 1.0), 0.0, NO_CLIP));
        under.push(Quad::new(p[0], p[1], 1.0, p[3], rgba(0x2C2F35, 1.0), 0.0, NO_CLIP));
        let hy = 10.0;
        let mut x = p[0] + 14.0;
        for (label, hit, on) in [("2D 缩放图", Hit::Panel2d, !self.panel3d), ("3D 总览", Hit::Panel3d, self.panel3d)] {
            let (k, lw, lh) = self.text.label(label, 13.0, on, None);
            let r = [x, hy, lw + 20.0, 28.0];
            under.push(Quad::new(r[0], r[1], r[2], r[3], rgba(if on { 0x2E3238 } else { PANEL }, 1.0), 6.0, NO_CLIP));
            self.text.push(Src::Label(k), x + 10.0, hy + (28.0 - lh) / 2.0, NO_CLIP, if on { 0xE9E6DF } else { 0x8D9098 });
            self.hits.push((r, hit));
            x += r[2] + 4.0;
        }
        let play = if self.replay.playing { "暂停" } else { "播放" };
        let speed = format!("{}×", self.replay.speed as u32);
        for (label, hit) in [(play, Hit::Play), (speed.as_str(), Hit::Speed)] {
            let (k, lw, lh) = self.text.label(label, 13.0, false, None);
            let r = [x + 8.0, hy, lw + 20.0, 28.0];
            under.push(Quad::new(r[0], r[1], r[2], r[3], rgba(0x26292E, 1.0), 6.0, NO_CLIP));
            self.text.push(Src::Label(k), r[0] + 10.0, hy + (28.0 - lh) / 2.0, NO_CLIP, 0xCFCCC5);
            self.hits.push((r, hit));
            x = r[0] + r[2] - 4.0;
        }
        {
            let s = self.replay.s();
            let busy = s.agents.iter().filter(|a| !a.main && a.state(self.replay.now) == agents::St::Run).count();
            let line = format!("{} · {}/{} · {} 个在跑", s.title, fmt_t(self.replay.now), fmt_t(s.end), busy);
            let maxw = (p[0] + p[2] - x - 30.0).max(60.0);
            let (k, lw, lh) = self.text.label(&line, 12.0, false, Some(maxw));
            let r = [x + 14.0, hy, lw + 8.0, 28.0];
            self.text.push(Src::Label(k), x + 18.0, hy + (28.0 - lh) / 2.0, NO_CLIP, 0x8D9098);
            self.hits.push((r, Hit::Session));
        }
        let view = [p[0] + 1.0, 48.0, p[2] - 1.0, p[3] - 48.0];
        self.view_rect = view;
        let prog = (self.replay.now / self.replay.s().end).clamp(0.0, 1.0);
        under.push(Quad::new(view[0], view[1] - 2.0, view[2], 2.0, rgba(0x2C2F35, 1.0), 0.0, NO_CLIP));
        under.push(Quad::new(view[0], view[1] - 2.0, view[2] * prog, 2.0, rgba(0x5AA9FF, 1.0), 0.0, NO_CLIP));
        let time = self.started.elapsed().as_secs_f32();
        let mut scene_u = None;
        if self.panel3d {
            let (u, inst) = self.ov.frame(&self.replay, view, scale, time, &mut self.text);
            scene_u = Some((u, inst));
            self.ov.label_plates(&self.text, &mut over);
        } else {
            self.tl.draw(view, &self.replay, &mut self.text, &mut under);
        }
        // ---- 性能读数 ----
        let n = self.stats.cpu.len();
        let recent = &self.stats.cpu[n.saturating_sub(120)..];
        let hud = format!(
            "CPU {:.1} ms（近 120 帧 p95 {:.1}）· 排版 {:.2} ms · 段 {}/{} · {:.2}M 字",
            recent.last().copied().unwrap_or(0.0),
            pct(recent, 0.95),
            self.chat.stats.layout_ms,
            self.chat.stats.visible,
            self.chat.segs.len(),
            self.chat.total_chars as f64 / 1e6
        );
        let (k, lw, lh) = self.text.label(&hud, 11.0, false, None);
        let (hx, hy2) = (p[0] + 12.0, h - lh - 10.0);
        over.push(Quad::new(hx - 6.0, hy2 - 3.0, lw + 12.0, lh + 6.0, rgba(BG, 0.85), 6.0, NO_CLIP));
        self.text.push(Src::Label(k), hx, hy2, NO_CLIP, 0x7A7E86);

        let under_n = under.len();
        under.extend_from_slice(&over);
        self.quads.upload(&self.gpu.device, &self.gpu.queue, [w, h], scale, &under);
        if let Some((u, inst)) = &scene_u {
            self.scene.update(&self.gpu.device, &self.gpu.queue, u, inst);
        }
        {
            let chat = &self.chat;
            let composer = &self.composer;
            let res = (self.gpu.config.width, self.gpu.config.height);
            self.text.prepare(&self.gpu.device, &self.gpu.queue, res, scale, |s| match s {
                Src::Seg(i) => chat.segs.get(i).map(|x| &x.buffer),
                Src::Composer => Some(&composer.buffer),
                Src::Label(_) => None,
            });
        }
        let t_acq = Instant::now();
        let frame = match self.gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                let (fw, fh) = (self.gpu.config.width, self.gpu.config.height);
                self.gpu.resize(fw, fh);
                return true;
            }
            _ => return true,
        };
        let acquire = t_acq.elapsed().as_secs_f64() * 1000.0;
        let view_tex = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        {
            let bg = rgba(BG, 1.0);
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_tex,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: bg[0] as f64, g: bg[1] as f64, b: bg[2] as f64, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.quads.draw(&mut pass, 0..under_n);
            if scene_u.is_some() {
                let (fw, fh) = (self.gpu.config.width, self.gpu.config.height);
                let vx = (view[0] * scale).max(0.0);
                let vy = (view[1] * scale).max(0.0);
                let vw = (view[2] * scale).min(fw as f32 - vx).max(1.0);
                let vh = (view[3] * scale).min(fh as f32 - vy).max(1.0);
                pass.set_viewport(vx, vy, vw, vh, 0.0, 1.0);
                pass.set_scissor_rect(vx as u32, vy as u32, vw as u32, vh as u32);
                self.scene.draw(&mut pass);
                pass.set_viewport(0.0, 0.0, fw as f32, fh as f32, 0.0, 1.0);
                pass.set_scissor_rect(0, 0, fw, fh);
            }
            self.quads.draw(&mut pass, under_n..self.quads.count);
            self.text.render(&mut pass);
        }
        self.gpu.queue.submit(Some(enc.finish()));
        let cpu = t_frame.elapsed().as_secs_f64() * 1000.0 - acquire;
        self.stats.cpu.push(cpu);
        self.stats.layout.push(self.chat.stats.layout_ms);
        self.stats.acquire.push(acquire);
        self.frame_no += 1;
        let mut quit = false;
        if let Some(secs) = o.quit_after {
            if self.started.elapsed().as_secs_f32() >= secs {
                if let Some(path) = &o.shot {
                    gfx::capture(&self.gpu, &frame.texture, path);
                }
                println!("输入框：{:?}　组字：{:?}", self.composer.text, self.composer.preedit);
                quit = true;
            }
        } else if let Some(path) = &o.shot {
            if self.frame_no == o.shot_after && self.gpu.can_capture {
                gfx::capture(&self.gpu, &frame.texture, path);
                quit = o.bench.is_none();
            }
        }
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        self.text.trim();
        if o.bench.is_some() && self.bench_frames >= o.frames {
            self.report(o);
            quit = true;
        }
        !quit
    }

    fn report(&self, o: &Opts) {
        let s = &self.stats;
        let skip = 5.min(s.cpu.len());
        let cpu = &s.cpu[skip..];
        let lay = &s.layout[skip..];
        let iv = &s.interval[skip.min(s.interval.len())..];
        println!(
            "{{\"bench\":\"{}\",\"oneParagraph\":{},\"frames\":{},\"cpu_p50\":{:.2},\"cpu_p95\":{:.2},\"cpu_max\":{:.2},\"layout_p50\":{:.2},\"layout_p95\":{:.2},\"layout_max\":{:.2},\"interval_p50\":{:.2},\"interval_p95\":{:.2},\"over_16ms\":{},\"segs\":{},\"chars\":{}}}",
            o.bench.as_deref().unwrap_or(""),
            o.one_paragraph,
            cpu.len(),
            pct(cpu, 0.5),
            pct(cpu, 0.95),
            pct(cpu, 1.0),
            pct(lay, 0.5),
            pct(lay, 0.95),
            pct(lay, 1.0),
            pct(iv, 0.5),
            pct(iv, 0.95),
            cpu.iter().filter(|x| **x > 16.0).count(),
            self.chat.segs.len(),
            self.chat.total_chars
        );
    }

    fn needs_frames(&self, o: &Opts) -> bool {
        self.chat.stream.is_some() || self.replay.playing || o.quit_after.is_some() || o.bench.is_some() || (o.shot.is_some() && self.frame_no < o.shot_after)
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.st.is_some() {
            return;
        }
        let t0 = Instant::now();
        let attrs = Window::default_attributes().with_title("EDITH · 技术验证").with_inner_size(LogicalSize::new(self.o.width, self.o.height));
        let window = Arc::new(el.create_window(attrs).expect("window"));
        window.set_ime_allowed(true);
        let gpu = pollster::block_on(Gpu::new(window.clone(), el.owned_display_handle()));
        eprintln!("GPU：{}（{:?}），能截图：{}", gpu.adapter_name, gpu.config.format, gpu.can_capture);
        let quads = QuadRenderer::new(&gpu.device, gpu.config.format);
        let scene = Scene3d::new(&gpu.device, gpu.config.format);
        let mut text = TextSys::new(&gpu.device, &gpu.queue, gpu.config.format);
        let docs = load_docs(&self.o.docs);
        let t1 = Instant::now();
        let mut chat = Chat::new();
        for (name, body) in &docs {
            chat.push_message(true, &format!("讲讲 {name}"));
            chat.push_message(false, body);
        }
        eprintln!("对话：{} 条消息、{} 段、{:.2}M 字，建段 {:.0} ms", docs.len() * 2, chat.segs.len(), chat.total_chars as f64 / 1e6, t1.elapsed().as_secs_f64() * 1000.0);
        if self.o.bench.as_deref() == Some("probe") {
            chat.width = (self.o.width * 0.56) as f32;
            let mut v = chat.probe(&mut text.fs);
            let total: f64 = v.iter().map(|x| x.0).sum();
            v.sort_by(|a, b| b.0.total_cmp(&a.0));
            println!("全部 {} 段排一遍 {:.0} ms；最慢：", v.len(), total);
            for (ms, ch, ln, i) in v.iter().take(6) {
                let first: String = chat.segs[*i].buffer.lines[0].text().chars().take(40).collect();
                println!("  {ms:.1} ms  {ch} 字 {ln} 行  段 {i}「{first}」");
            }
            el.exit();
            return;
        }
        let composer = Composer::new(&mut text.fs);
        let sessions = agents::load(&self.o.data);
        let replay = Replay { sessions, cur: 0, now: 0.0, playing: true, speed: 30.0, sel: 0, follow: true };
        let mut st = State {
            window,
            gpu,
            quads,
            scene,
            text,
            chat,
            composer,
            replay,
            tl: Timeline2d::new(),
            ov: Overview3d::new(),
            panel3d: self.o.panel3d,
            mods: ModifiersState::empty(),
            mouse: (0.0, 0.0),
            hits: Vec::new(),
            stats: Stats::default(),
            frame_no: 0,
            last: Instant::now(),
            started: Instant::now(),
            docs,
            bench_frames: 0,
            chat_rect: [0.0; 4],
            view_rect: [0.0; 4],
        };
        st.load_session(self.o.session);
        if let Some(t) = self.o.t {
            st.replay.now = st.replay.s().end * t;
            st.replay.playing = self.o.bench.is_some();
        }
        eprintln!("启动到第一帧前：{:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
        st.window.request_redraw();
        self.st = Some(st);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, ev: WindowEvent) {
        let o = self.o.clone();
        let Some(st) = self.st.as_mut() else { return };
        let mut redraw = true;
        match ev {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) => st.gpu.resize(s.width, s.height),
            WindowEvent::RedrawRequested => {
                redraw = false;
                if !st.render(&o) {
                    el.exit();
                    return;
                }
                if st.needs_frames(&o) {
                    st.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                st.mods = m.state();
                redraw = false;
            }
            WindowEvent::CursorMoved { position, .. } => {
                let s = st.scale();
                let (x, y) = (position.x as f32 / s, position.y as f32 / s);
                let (dx, dy) = (x - st.mouse.0, y - st.mouse.1);
                st.mouse = (x, y);
                redraw = false;
                if let Some(d) = st.tl.drag.as_mut() {
                    if (x - d.0).abs() > 3.0 {
                        d.2 = true;
                        st.replay.follow = false;
                        st.tl.t0 = d.1 - (x - d.0) / st.tl.pps;
                    }
                    redraw = true;
                }
                if let Some(d) = st.ov.drag.as_mut() {
                    if (x - d.0).abs() + (y - d.1).abs() > 3.0 {
                        d.5 = true;
                    }
                    if d.6 {
                        st.replay.follow = false;
                        st.ov.tz += (dx - dy) * 0.12;
                    } else {
                        st.ov.theta -= dx * 0.006;
                        st.ov.phi = (st.ov.phi - dy * 0.006).clamp(0.15, std::f32::consts::PI - 0.15);
                    }
                    redraw = true;
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let s = st.scale();
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x * 40.0, y * 40.0),
                    MouseScrollDelta::PixelDelta(p) => (p.x as f32 / s, p.y as f32 / s),
                };
                let (mx, my) = st.mouse;
                if mx < st.chat_rect[2] {
                    let fs = &mut st.text.fs;
                    st.chat.scroll_by(-dy, fs);
                } else if my > st.view_rect[1] {
                    if st.panel3d {
                        st.ov.dist = (st.ov.dist * (-dy * 0.0025).exp()).clamp(10.0, 160.0);
                    } else {
                        st.tl.wheel(&mut st.replay, -dx, -dy, mx);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let (mx, my) = st.mouse;
                let in_view = mx >= st.view_rect[0] && my >= st.view_rect[1];
                match state {
                    ElementState::Pressed => {
                        let hit = st.hits.iter().find(|(r, _)| mx >= r[0] && mx <= r[0] + r[2] && my >= r[1] && my <= r[1] + r[3]).map(|h| h.1);
                        match hit {
                            Some(Hit::Panel2d) => st.panel3d = false,
                            Some(Hit::Panel3d) => st.panel3d = true,
                            Some(Hit::Play) => {
                                if !st.replay.playing && st.replay.now >= st.replay.s().end {
                                    st.replay.now = 0.0;
                                }
                                st.replay.playing = !st.replay.playing;
                            }
                            Some(Hit::Speed) => st.replay.speed = if st.replay.speed >= 100.0 { 10.0 } else if st.replay.speed >= 30.0 { 100.0 } else { 30.0 },
                            Some(Hit::Session) => {
                                let n = st.replay.cur + 1;
                                st.load_session(n);
                            }
                            None if in_view => {
                                if st.panel3d {
                                    st.ov.drag = Some((mx, my, 0.0, 0.0, 0.0, false, button == MouseButton::Right || st.mods.shift_key()));
                                } else {
                                    st.tl.drag = Some((mx, st.tl.t0, false));
                                }
                            }
                            None => {}
                        }
                    }
                    ElementState::Released => {
                        if let Some(d) = st.tl.drag.take() {
                            if !d.2 {
                                if let Some(id) = st.tl.lane_at(my) {
                                    st.replay.sel = id;
                                }
                            }
                        }
                        if let Some(d) = st.ov.drag.take() {
                            if !d.5 {
                                if let Some(id) = st.ov.pick(mx, my) {
                                    st.replay.sel = id;
                                }
                            }
                        }
                    }
                }
            }
            WindowEvent::Ime(ime) => {
                if std::env::var("EDITH_IME_LOG").is_ok() {
                    eprintln!("ime {ime:?}");
                }
                match ime {
                    Ime::Preedit(s, r) => st.composer.set_preedit(s, r),
                    Ime::Commit(s) => {
                        st.composer.set_preedit(String::new(), None);
                        st.composer.insert(&s);
                    }
                    Ime::Disabled => st.composer.set_preedit(String::new(), None),
                    Ime::Enabled => {}
                }
                st.relayout_composer();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                if std::env::var("EDITH_IME_LOG").is_ok() {
                    eprintln!("key {:?} text={:?}", event.logical_key, event.text);
                }
                let cmd = st.mods.super_key() || st.mods.control_key();
                match &event.logical_key {
                    Key::Named(NamedKey::Enter) => {
                        if st.mods.shift_key() {
                            st.composer.insert("\n");
                        } else {
                            st.send();
                        }
                    }
                    Key::Named(NamedKey::Backspace) => st.composer.backspace(),
                    Key::Named(NamedKey::Delete) => st.composer.delete(),
                    Key::Named(NamedKey::ArrowLeft) => st.composer.left(),
                    Key::Named(NamedKey::ArrowRight) => st.composer.right(),
                    Key::Named(NamedKey::Home) => st.composer.home(),
                    Key::Named(NamedKey::End) => st.composer.end(),
                    Key::Character(c) if cmd => match c.as_str() {
                        "v" => {
                            if let Ok(t) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                                st.composer.insert(&t);
                            }
                        }
                        "1" => st.panel3d = false,
                        "2" => st.panel3d = true,
                        "p" => st.replay.playing = !st.replay.playing,
                        "q" => el.exit(),
                        _ => {}
                    },
                    _ => {
                        if let Some(t) = &event.text {
                            if !cmd && t.chars().all(|c| !c.is_control()) {
                                st.composer.insert(t);
                            }
                        }
                    }
                }
                st.relayout_composer();
            }
            _ => redraw = false,
        }
        if redraw {
            st.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        el.set_control_flow(ControlFlow::Wait);
    }
}

fn main() {
    let o = opts();
    let el = EventLoop::new().expect("event loop");
    el.set_control_flow(ControlFlow::Wait);
    let mut app = App { o, st: None };
    el.run_app(&mut app).expect("run");
}
