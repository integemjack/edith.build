//! 装、移、卸用的那个小窗口：图标和标题一直在那儿，只有下半截换（照 Friday 的安装程序，440×340）。
//! macOS 上从磁盘映像、「下载」里打开时，问要不要移到「应用程序」（setup/mac.rs）；Windows 上安装、卸载（setup/windows.rs）。

#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(windows)]
pub mod windows;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use accesskit::{Action, Node, NodeId, Rect, Role, TreeId, TreeInfo, TreeUpdate};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
#[cfg(windows)]
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::window::{CursorIcon, Window, WindowButtons, WindowId};

use crate::gfx::{Cuts, Gpu, NO_CLIP, Quad, QuadRenderer, rgba};
use crate::icon::Icon;
use crate::pictures::{Look, Pictures};
use crate::reader::Reader;
use crate::text::{Src, TextSys};
use crate::windows::Post;
use crate::{UserEvent, crash, frame, inside, look, wrap};

const SIZE: (f32, f32) = (440.0, 340.0);
const PICTURE: &str = "图标";
/// 系统的关闭按钮在最上面这几行里（Windows 11，caption.rs）
const HEAD: f32 = 32.0;

/// 到哪一步了
#[derive(Clone, Debug, PartialEq)]
pub enum Now {
    Ready,
    /// 正在干什么、干了几成
    Busy(String, f32),
    Done,
    Failed(String),
}

/// 这一步窗口里写什么；空的不画
#[derive(Default)]
pub struct Face {
    pub title: String,
    pub text: String,
    /// 大按钮、它下面那行小字的
    pub main: &'static str,
    pub other: &'static str,
    /// 大按钮是删东西的（红的）
    pub risky: bool,
    /// 装到哪；下面能打勾的几样：叫什么、勾着没有、按了是什么
    pub place: Option<(String, Vec<(&'static str, bool, Press)>)>,
    /// 最下面一行小字
    pub note: &'static str,
}

#[derive(Clone, Copy, PartialEq, Debug)]
#[cfg_attr(target_os = "macos", allow(dead_code))] // 打勾的只有 Windows 上有
pub enum Press {
    Main,
    Other,
    Change,
    Tick,
    All,
    Close,
}

/// 往窗口报走到哪了
pub struct Tell(Sender<Told>, Post);

#[cfg_attr(target_os = "macos", allow(dead_code))]
enum Told {
    Part(String, f32),
    End(Result<(), String>),
    Dir(PathBuf),
    /// 换别人来干了，窗口藏起来：它完了我们也走
    Hide,
}

impl Tell {
    pub fn part(&self, what: &str, part: f32) {
        self.send(Told::Part(what.into(), part));
    }

    #[cfg(windows)]
    pub fn hide(&self) {
        self.send(Told::Hide);
    }

    fn send(&self, told: Told) {
        let _ = self.0.send(told);
        let _ = self.1.send_event(UserEvent::Wake);
    }
}

/// 按了以后
#[cfg_attr(target_os = "macos", allow(dead_code))] // 选目录、打勾只有 Windows 上有
pub enum Do {
    Nothing,
    /// 关窗口
    Leave,
    /// 到后台去干
    Work(Box<dyn FnOnce(&Tell) -> Result<(), String> + Send>),
    /// 选个目录
    Pick(PathBuf),
}

/// 窗口替谁开的
pub trait Job {
    fn face(&self, now: &Now) -> Face;
    fn press(&mut self, what: Press, now: &Now) -> Do;
    fn picked(&mut self, _dir: PathBuf) {}
    /// 窗口一出来就干
    fn eager(&self) -> bool {
        false
    }
    /// 干完了：还要给人看一眼就回 false，直接关窗口回 true
    fn ends(&self) -> bool {
        false
    }
}

struct View {
    window: Arc<Window>,
    gpu: Gpu,
    quads: QuadRenderer,
    text: TextSys,
    pictures: Pictures,
    reader: Reader,
    cutter: Option<Cuts>,
}

struct Little<J> {
    job: J,
    title: &'static str,
    now: Now,
    post: Post,
    told: (Sender<Told>, Receiver<Told>),
    view: Option<View>,
    /// 能按的：在哪、按了是什么、叫什么
    hits: Vec<([f32; 4], Press, String)>,
    mouse: (f32, f32),
    down: Option<Press>,
    hidden: bool,
    /// 键盘走到第几个
    ring: Option<usize>,
}

/// 开着窗口干完这件事（或者人关了它）才回来
pub fn run<J: Job>(el: &mut EventLoop<(u32, UserEvent)>, title: &'static str, job: J) -> (J, Now) {
    let post = Post { proxy: el.create_proxy(), win: u32::MAX };
    let mut w = Little { job, title, now: Now::Ready, post, told: channel(), view: None, hits: Vec::new(), mouse: (-1.0, -1.0), down: None, hidden: false, ring: None };
    if let Err(e) = el.run_app_on_demand(&mut w) {
        eprintln!("小窗口断开了：{e}");
    }
    (w.job, w.now)
}

impl<J: Job> ApplicationHandler<(u32, UserEvent)> for Little<J> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.view.is_some() {
            return;
        }
        let size = LogicalSize::new(SIZE.0, SIZE.1);
        let attrs = frame::bare(Window::default_attributes()).with_title(self.title).with_inner_size(size).with_resizable(false).with_enabled_buttons(WindowButtons::CLOSE);
        let window = Arc::new(el.create_window(attrs.with_visible(false)).expect("window"));
        if let Some(m) = window.current_monitor().or(el.primary_monitor()) {
            let (at, all, own) = (m.position(), m.size(), window.outer_size());
            let mid = |from: i32, all: u32, own: u32| from + (all.saturating_sub(own) / 2) as i32;
            window.set_outer_position(PhysicalPosition::new(mid(at.x, all.width, own.width), mid(at.y, all.height, own.height)));
        }
        #[cfg(windows)]
        frame::badge(&window);
        let reader = Reader::new(el, &window, &self.post);
        look::put_on("neutral", crate::system_dark(&window));
        #[cfg(windows)]
        {
            crate::caption::looks(&window, 0.0, HEAD * window.scale_factor() as f32, look::BG);
            frame::seat(&window);
            // 边是系统的：里面还要这么大
            if frame::merged() {
                let (want, all, own) = (size.to_physical::<u32>(window.scale_factor()), window.outer_size(), window.inner_size());
                let _ = window.request_inner_size(PhysicalSize::new(want.width + all.width - own.width, want.height + all.height - own.height));
            }
        }
        let wake = || {
            let p = self.post.clone();
            move || {
                let _ = p.send_event(UserEvent::Wake);
            }
        };
        let gpu = Gpu::new(&window, el.owned_display_handle(), Arc::new(wake())).unwrap_or_else(|e| crash::no_picture(&e));
        let (quads, text) = (QuadRenderer::new(&gpu.device, gpu.config.format), TextSys::new(&gpu.device, &gpu.queue, gpu.config.format, false));
        let pictures = Pictures::new(&gpu.device, gpu.config.format, wake());
        let cutter = frame::merged().then(|| Cuts::new(&gpu.device, gpu.config.format));
        self.view = Some(View { window, gpu, quads, text, pictures, reader, cutter });
        // 画好了再露出来，不闪一下白的
        self.draw();
        if let Some(v) = &self.view {
            v.window.set_visible(true);
            v.window.focus_window();
            v.window.request_redraw();
        }
        if self.job.eager() {
            self.press(el, Press::Main);
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, (_, ev): (u32, UserEvent)) {
        if let UserEvent::Act(req) = &ev
            && matches!(req.action, Action::Click)
            && let Some(what) = (req.target_node.0 as usize).checked_sub(BUTTON as usize).and_then(|i| self.hits.get(i)).map(|h| h.1)
        {
            self.press(el, what);
        }
        while let Ok(told) = self.told.1.try_recv() {
            match told {
                Told::Part(what, part) => self.now = Now::Busy(what, part),
                Told::End(done) => {
                    self.now = done.map_or_else(Now::Failed, |()| Now::Done);
                    if self.hidden || self.now == Now::Done && self.job.ends() {
                        el.exit();
                    }
                }
                Told::Hide => {
                    self.hidden = true;
                    self.view.iter().for_each(|v| v.window.set_visible(false));
                }
                Told::Dir(dir) => self.job.picked(dir),
            }
        }
        self.again();
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, ev: WindowEvent) {
        let over = self.over();
        let Some(v) = &mut self.view else { return };
        v.reader.adapter.process_event(&v.window, &ev);
        let scale = v.window.scale_factor() as f32;
        match ev {
            WindowEvent::RedrawRequested | WindowEvent::Occluded(false) => return self.draw(),
            WindowEvent::CloseRequested => self.press(el, Press::Close),
            WindowEvent::Resized(to) if to.width > 0 => v.gpu.resize(to.width, to.height),
            WindowEvent::ThemeChanged(_) => look::put_on("neutral", crate::system_dark(&v.window)),
            WindowEvent::CursorMoved { position: p, .. } => {
                self.mouse = (p.x as f32 / scale, p.y as f32 / scale);
                if self.over() == over {
                    return;
                }
            }
            WindowEvent::CursorLeft { .. } => self.mouse = (-1.0, -1.0),
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                (self.down, self.ring) = (over, None);
                if self.down.is_none() {
                    let _ = v.window.drag_window(); // 空的地方拖着走
                }
            }
            WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Left, .. } => {
                if let Some(what) = self.down.take().filter(|d| over == Some(*d)) {
                    self.press(el, what);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let at = self.ring.and_then(|i| self.hits.get(i)).map(|h| h.1);
                match event.logical_key {
                    Key::Named(NamedKey::Tab) if !self.hits.is_empty() => self.ring = Some(self.ring.map_or(0, |i| (i + 1) % self.hits.len())),
                    Key::Named(NamedKey::Enter) if !event.repeat => self.press(el, at.unwrap_or(Press::Main)),
                    Key::Named(NamedKey::Space) if !event.repeat && at.is_some() => self.press(el, at.unwrap_or(Press::Main)),
                    Key::Named(NamedKey::Escape) => self.press(el, Press::Close),
                    _ => return,
                }
            }
            WindowEvent::ScaleFactorChanged { .. } | WindowEvent::Focused(_) => {}
            _ => return,
        }
        self.again();
    }
}

const ROOT: u64 = 1;
const BUTTON: u64 = 10;

impl<J: Job> Little<J> {
    fn again(&self) {
        if let Some(v) = &self.view {
            v.window.request_redraw();
        }
    }

    fn over(&self) -> Option<Press> {
        self.hits.iter().rev().find(|h| inside(h.0, self.mouse.0, self.mouse.1)).map(|h| h.1)
    }

    fn press(&mut self, el: &ActiveEventLoop, what: Press) {
        // 干到一半不许关，也没别的可按
        if matches!(self.now, Now::Busy(..)) {
            return;
        }
        if what == Press::Close {
            return el.exit();
        }
        let tell = Tell(self.told.0.clone(), self.post.clone());
        match self.job.press(what, &self.now) {
            Do::Nothing => {}
            Do::Leave => el.exit(),
            Do::Work(work) => {
                (self.now, self.ring) = (Now::Busy(String::new(), 0.0), None);
                std::thread::spawn(move || {
                    let done = work(&tell);
                    tell.send(Told::End(done));
                });
            }
            Do::Pick(from) => {
                std::thread::spawn(move || {
                    if let Some(dir) = rfd::FileDialog::new().set_directory(from).pick_folder() {
                        tell.send(Told::Dir(dir));
                    }
                });
            }
        }
        self.again();
    }

    fn draw(&mut self) {
        let (over, ring, w) = (self.over(), self.ring, SIZE.0);
        let face = self.job.face(&self.now);
        let Some(v) = &mut self.view else { return };
        let dark = look::dark();
        let pick = |light: u32, night: u32| if dark { night } else { light };
        let (back, ink, faint, line) = (pick(0xFFFFFF, 0x1C1C1E), pick(0x1C1C1E, 0xFFFFFF), pick(0x6E6E73, 0x98989D), pick(0xE8EAED, 0x3A3A3C));
        let (brand, green, red) = (pick(0x7B61FF, 0x8E78FF), 0x10B981, 0xE11D48);
        let scale = v.window.scale_factor() as f32;
        let mut quads: Vec<Quad> = Vec::new();
        self.hits.clear();
        v.text.begin();
        v.pictures.begin(&v.gpu.device, &v.gpu.queue);
        // 顶上一层很淡的品牌色，到一半多一点收干净
        let (from, high) = (pick(0xF1EDFF, 0x2B2545), (SIZE.1 * 0.55) as usize);
        // 系统的按钮底下只有一种颜色：那几行不渐变
        let flat = if frame::merged() { HEAD as usize } else { 0 };
        #[cfg(windows)]
        crate::caption::looks(&v.window, 0.0, HEAD * scale, from);
        for y in 0..high {
            let mix = |s: u32| {
                let (a, b) = ((from >> s & 255) as f32, (back >> s & 255) as f32);
                ((a + (b - a) * y.saturating_sub(flat) as f32 / (high - flat) as f32).round() as u32) << s
            };
            quads.push(Quad::fill([0.0, y as f32, w, 1.0], mix(16) | mix(8) | mix(0), 0.0, NO_CLIP));
        }
        let busy = matches!(self.now, Now::Busy(..));
        // 图标；做完了、没成的右下角加一个
        let hero = [(w - 76.0) / 2.0, 42.0, 76.0, 76.0];
        if let Look::Ready(..) = v.pictures.look(PICTURE, true) {
            v.pictures.push(PICTURE, true, hero, NO_CLIP, 0.0);
        }
        for path in v.pictures.wanted() {
            v.pictures.loaded(&path, Some(include_bytes!("../assets/icon-256.png").to_vec()));
        }
        // 盖在图标上面的
        let mut pin: Vec<Quad> = Vec::new();
        let badge = match self.now {
            Now::Done => Some((green, Icon::Check)),
            Now::Failed(_) => Some((red, Icon::Close)),
            _ => None,
        };
        if let Some((color, icon)) = badge {
            let r = [hero[0] + 53.0, hero[1] + 53.0, 26.0, 26.0];
            pin.push(Quad::fill([r[0] - 3.0, r[1] - 3.0, 32.0, 32.0], back, 16.0, NO_CLIP));
            pin.push(Quad::fill(r, color, 13.0, NO_CLIP));
            v.text.top = true;
            v.text.push(Src::Icon(icon, 16), r[0] + 5.0, r[1] + 5.0, NO_CLIP, 0xFFFFFF);
            v.text.top = false;
        }
        let mut words = |text: &str, size: f32, bold: bool, mid: f32, y: f32, room: f32, color: u32| {
            let (key, wide, _) = v.text.label(text, size, bold, Some(room));
            v.text.push(Src::Label(key), mid - wide / 2.0, y, NO_CLIP, color);
            wide
        };
        let mut said = vec![face.title.clone()];
        words(&face.title, 22.0, true, w / 2.0, 130.0, w - 56.0, ink);
        let (text, color) = match &self.now {
            Now::Failed(why) => (why.clone(), red),
            Now::Busy(what, _) => (what.clone(), faint),
            _ => (face.text.clone(), faint),
        };
        let mut lines = wrap(&text, 12.5, w - 64.0);
        if lines.len() > 3 {
            lines.truncate(3);
            lines[2].push('…');
        }
        for (i, one) in lines.iter().enumerate() {
            words(one, 12.5, false, w / 2.0, 166.0 + i as f32 * 17.0, w - 40.0, color);
        }
        said.push(text);
        let y = if lines.len() > 2 { 226.0 } else { 214.0 };
        if let Now::Busy(_, part) = &self.now {
            let bar = [(w - 264.0) / 2.0, y + 19.0, 264.0, 6.0];
            quads.push(Quad::fill(bar, line, 3.0, NO_CLIP));
            quads.push(Quad::fill([bar[0], bar[1], (bar[2] * part.clamp(0.0, 1.0)).max(6.0), 6.0], brand, 3.0, NO_CLIP));
            words(&format!("{:.0}%", part.clamp(0.0, 1.0) * 100.0), 11.0, false, w / 2.0, y + 34.0, 80.0, faint);
        } else {
            if !face.main.is_empty() {
                let wide = words(face.main, 15.0, true, w / 2.0, y + 12.0, w - 80.0, 0xFFFFFF);
                let wide = (wide + 48.0).max(208.0);
                let r = [(w - wide) / 2.0, y, wide, 44.0];
                quads.push(Quad::fill(r, if face.risky { red } else { brand }, 22.0, NO_CLIP));
                if over == Some(Press::Main) {
                    quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(0x000000, 0.12), 22.0, NO_CLIP));
                }
                self.hits.push((r, Press::Main, face.main.into()));
            }
            if !face.other.is_empty() {
                let lit = over == Some(Press::Other);
                let wide = words(face.other, 13.0, false, w / 2.0, y + 58.0, w - 80.0, if lit { ink } else { faint });
                self.hits.push(([(w - wide) / 2.0 - 12.0, y + 52.0, wide + 24.0, 30.0], Press::Other, face.other.into()));
            }
        }
        if let (Some((place, ticks)), Now::Ready) = (&face.place, &self.now) {
            let wide = words("更改", 12.0, false, w - 40.0, 282.0, 60.0, brand);
            let r = [w - 40.0 - wide / 2.0 - 6.0, 276.0, wide + 12.0, 28.0];
            self.hits.push((r, Press::Change, "更改装在哪".into()));
            // 放不下时留两头
            let room = r[0] - 38.0;
            let mut chars: Vec<char> = place.chars().collect();
            let mut path = place.clone();
            let mut wide = v.text.label(&path, 12.0, false, None).1;
            while wide > room && chars.len() > 8 {
                chars.remove(chars.len() / 2);
                let (a, b) = chars.split_at(chars.len() / 2);
                path = a.iter().chain(&['…']).chain(b).collect();
                wide = v.text.label(&path, 12.0, false, None).1;
            }
            let (key, ..) = v.text.label(&path, 12.0, false, None);
            v.text.push(Src::Label(key), 28.0, 282.0, NO_CLIP, faint);
            said.push(place.clone());
            let mut x = 28.0;
            for (word, on, what) in ticks {
                let mark = [x, 309.0, 16.0, 16.0];
                let (key, wide, _) = v.text.label(word, 12.0, false, None);
                v.text.push(Src::Label(key), x + 24.0, 309.0, NO_CLIP, faint);
                quads.push(Quad::fill(mark, if *on { brand } else { line }, 4.0, NO_CLIP));
                if *on {
                    v.text.push(Src::Icon(Icon::Check, 12), mark[0] + 2.0, mark[1] + 2.0, NO_CLIP, 0xFFFFFF);
                } else {
                    quads.push(Quad::fill([mark[0] + 1.0, mark[1] + 1.0, 14.0, 14.0], back, 3.0, NO_CLIP));
                }
                self.hits.push(([x - 6.0, 303.0, wide + 36.0, 28.0], *what, (*word).into()));
                x += wide + 48.0;
            }
        } else if !face.note.is_empty() && !busy {
            let (key, wide, _) = v.text.label(face.note, 11.5, false, None);
            v.text.push(Src::Label(key), (w - wide) / 2.0, 304.0, NO_CLIP, faint);
            said.push(face.note.into());
        }
        if frame::own() {
            let r = [w - 40.0, 8.0, 32.0, 32.0];
            if over == Some(Press::Close) && !busy {
                quads.push(Quad::fill(r, line, 8.0, NO_CLIP));
            }
            v.text.push(Src::Icon(Icon::Close, 16), r[0] + 8.0, r[1] + 8.0, NO_CLIP, if busy { line } else { faint });
            self.hits.push((r, Press::Close, "关闭".into()));
        }
        if let Some((r, ..)) = ring.and_then(|i| self.hits.get(i)) {
            let r = [r[0] - 3.0, r[1] - 3.0, r[2] + 6.0, r[3] + 6.0];
            quads.push(Quad { line: 2.0, ..Quad::fill(r, brand, r[3] / 2.0, NO_CLIP) });
        }
        let below = quads.len();
        quads.extend(pin);

        // ---- 画 ----
        let screen = [v.gpu.config.width as f32 / scale, v.gpu.config.height as f32 / scale];
        v.quads.upload(&v.gpu.device, &v.gpu.queue, screen, scale, &quads);
        v.pictures.upload(&v.gpu.queue, screen, scale);
        #[cfg(windows)]
        if let Some(c) = &mut v.cutter {
            let wide = crate::caption::buttons(&v.window) / scale;
            c.upload(&v.gpu.queue, screen, scale, &[crate::gfx::hole([screen[0] - wide, 0.0, wide, HEAD])]);
        }
        v.text.prepare(&v.gpu.device, &v.gpu.queue, (v.gpu.config.width, v.gpu.config.height), scale, |_| None);
        use wgpu::CurrentSurfaceTexture as Got;
        let shown = match v.gpu.frame() {
            Got::Success(t) | Got::Suboptimal(t) => t,
            // 刚露出来、被挡着时系统不给画面：过一会儿再画，不然一直是白的
            got => {
                if !matches!(got, Got::Occluded | Got::Timeout) {
                    v.gpu.configure();
                }
                let post = self.post.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    let _ = post.send_event(UserEvent::Wake);
                });
                return;
            }
        };
        let view = shown.texture.create_view(&Default::default());
        let mut enc = v.gpu.device.create_command_encoder(&Default::default());
        {
            let [r, g, b, _] = rgba(back, 1.0).map(f64::from);
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            v.quads.draw(&mut pass, 0..below);
            v.pictures.draw(&mut pass, false);
            v.text.render(&mut pass, 0);
            v.quads.draw(&mut pass, below..quads.len());
            v.text.render(&mut pass, 1);
            if let Some(c) = &v.cutter {
                c.draw(&mut pass);
            }
        }
        v.gpu.queue.submit(Some(enc.finish()));
        v.window.pre_present_notify();
        v.gpu.queue.present(shown);
        v.text.trim();
        v.window.set_cursor(if over.is_some() && !busy { CursorIcon::Pointer } else { CursorIcon::Default });

        // ---- 给读屏软件 ----
        let (hits, name) = (&self.hits, self.title);
        v.reader.adapter.update_if_active(|| {
            let mut root = Node::new(Role::Window);
            root.set_label(name);
            let mut nodes = Vec::new();
            for (i, text) in said.iter().filter(|t| !t.is_empty()).enumerate() {
                let mut n = Node::new(Role::Label);
                n.set_value(text.as_str());
                nodes.push((NodeId(2 + i as u64), n));
            }
            for (i, (r, _, word)) in hits.iter().enumerate().filter(|_| !busy) {
                let mut n = Node::new(Role::Button);
                n.set_label(word.as_str());
                n.add_action(Action::Click);
                let [x, y, w, h] = r.map(|v| (v * scale) as f64);
                n.set_bounds(Rect { x0: x, y0: y, x1: x + w, y1: y + h });
                nodes.push((NodeId(BUTTON + i as u64), n));
            }
            root.set_children(nodes.iter().map(|n| n.0).collect::<Vec<_>>());
            let focus = ring.filter(|i| *i < hits.len() && !busy).map_or(NodeId(ROOT), |i| NodeId(BUTTON + i as u64));
            nodes.push((NodeId(ROOT), root));
            TreeUpdate { nodes, tree: Some(TreeInfo::new(NodeId(ROOT))), tree_id: TreeId::ROOT, focus }
        });
    }
}
