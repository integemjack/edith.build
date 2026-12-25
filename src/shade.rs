//! Wayland 上的窗口：桌面只管摆，藏起来、影子都得自己来，winit 也没给。从它那条线上接着说（拖文件进来在 drops.rs）。

use std::io::Write;
use std::os::fd::AsFd;
use std::sync::{Mutex, OnceLock};

use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer::WlBuffer, wl_compositor::WlCompositor, wl_region::WlRegion, wl_registry, wl_shm, wl_shm_pool::WlShmPool, wl_subcompositor::WlSubcompositor, wl_subsurface::WlSubsurface, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use winit::window::Window;

/// winit 的那条线，和这个窗口在线上的样子；X11 上没有
pub fn reach(window: &Window) -> Option<(&'static Connection, WlSurface)> {
    // 一个程序只有一条；不放手，挂在上面的东西才有处说话
    static LINE: OnceLock<Connection> = OnceLock::new();
    let (w, d) = (window.window_handle().ok()?, window.display_handle().ok()?);
    let (RawWindowHandle::Wayland(w), RawDisplayHandle::Wayland(d)) = (w.as_raw(), d.as_raw()) else { return None };
    let line = LINE.get_or_init(|| Connection::from_backend(unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) }));
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), w.surface.as_ptr().cast()) }.ok()?;
    Some((line, WlSurface::from_id(line, id).ok()?))
}

/// 窗口自己藏不了：拿掉它的画面，桌面就当它没了，任务栏上那一格也没了；叫回来时换一个新的（frame::swap）
pub fn tuck(st: &mut crate::State) {
    let Some((line, on)) = reach(&st.window) else { return };
    // 画面先放手：拿掉以后再有一笔送到，桌面就断了我们的线
    st.gpu.leave();
    on.attach(None, 0, 0);
    on.commit();
    let _ = line.flush();
}

/// 影子往外伸多远、往窗口底下压多少（那里头已经是一个样了，能拉长）
const OUT: i32 = 40;
const UNDER: i32 = 40;
/// 一个角那块多大；画好的一整张：四个角，中间一行一列拉长
const CORNER: i32 = OUT + UNDER;
const SIDE: i32 = CORNER * 2 + 1;

/// 一张影子，挨个是不透明度。front：在最前面的重一些
fn picture(front: bool) -> Vec<u8> {
    // 近处实的一圈、远处散开的两层：（多散、往下多少、多重）
    let layers = if front { [(1.5, 1.0, 0.12), (6.0, 2.0, 0.10), (12.0, 5.0, 0.16)] } else { [(1.5, 1.0, 0.10), (6.0, 2.0, 0.06), (12.0, 4.0, 0.06)] };
    let half = SIDE as f32 / 2.0;
    let mut all = Vec::with_capacity((SIDE * SIDE) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let (x, y) = ((x as f32 + 0.5 - half).abs(), y as f32 + 0.5 - half);
            let a = layers.iter().map(|&(blur, down, heavy)| {
                // 离窗口的边多远（里面是负的）；越散的角越圆
                let r = 10.0 + blur * 1.5;
                let edge = half - OUT as f32 - r;
                let (x, y) = (x - edge, (y - down).abs() - edge);
                let far = x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - r;
                heavy / (1.0 + (1.7 * far / blur).exp())
            });
            all.push((a.sum::<f32>() * 255.0).round() as u8);
        }
    }
    all
}

/// 八块（中间那块不要）：在画好的那张上从哪切、摆在 w×h 的窗口旁边哪里，都是 [x, y, 宽, 高]
fn pieces(w: i32, h: i32) -> impl Iterator<Item = ([i32; 4], [i32; 4])> {
    let cut = [(0, CORNER), (CORNER, 1), (CORNER + 1, CORNER)];
    let put = |all: i32| [(-OUT, CORNER), (UNDER, (all - UNDER * 2).max(1)), (all - UNDER, CORNER)];
    let (across, down) = (put(w), put(h));
    (0..9).filter(|i| *i != 4).map(move |i| {
        let (c, r) = (i % 3, i / 3);
        ([cut[c].0, cut[r].0, cut[c].1, cut[r].1], [across[c].0, down[r].0, across[c].1, down[r].1])
    })
}

/// 桌面说的都不用听
struct Deaf;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Deaf {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
delegate_noop!(Deaf: ignore WlCompositor);
delegate_noop!(Deaf: ignore WlSubcompositor);
delegate_noop!(Deaf: ignore wl_shm::WlShm);
delegate_noop!(Deaf: ignore WlShmPool);
delegate_noop!(Deaf: ignore WlBuffer);
delegate_noop!(Deaf: ignore WlSurface);
delegate_noop!(Deaf: ignore WlSubsurface);
delegate_noop!(Deaf: ignore WlRegion);
delegate_noop!(Deaf: ignore WpViewporter);
delegate_noop!(Deaf: ignore WpViewport);

/// 画影子要用的，几个窗口共用
struct Kit {
    queue: Mutex<EventQueue<Deaf>>,
    todo: QueueHandle<Deaf>,
    compositor: WlCompositor,
    under: WlSubcompositor,
    viewer: WpViewporter,
    /// 在后面时的、在最前面时的
    pictures: [WlBuffer; 2],
}

impl Kit {
    fn new(line: &Connection) -> Result<Kit, Box<dyn std::error::Error>> {
        let (globals, queue) = registry_queue_init::<Deaf>(line)?;
        let todo = queue.handle();
        let (compositor, under, viewer) = (globals.bind(&todo, 1..=4, ())?, globals.bind(&todo, 1..=1, ())?, globals.bind(&todo, 1..=1, ())?);
        let shm: wl_shm::WlShm = globals.bind(&todo, 1..=1, ())?;
        let mut file = std::fs::File::from(rustix::fs::memfd_create("edith-shadow", rustix::fs::MemfdFlags::CLOEXEC)?);
        for front in [false, true] {
            let dots: Vec<u32> = picture(front).into_iter().map(|a| (a as u32) << 24).collect();
            file.write_all(bytemuck::cast_slice(&dots))?;
        }
        let one = SIDE * SIDE * 4;
        let pool = shm.create_pool(file.as_fd(), one * 2, &todo, ());
        let pictures = [0, one].map(|at| pool.create_buffer(at, SIDE, SIDE, SIDE * 4, wl_shm::Format::Argb8888, &todo, ()));
        pool.destroy();
        Ok(Kit { queue: Mutex::new(queue), todo, compositor, under, viewer, pictures })
    }
}

/// 一个窗口的影子
pub struct Shade {
    kit: &'static Kit,
    line: &'static Connection,
    on: WlSurface,
    parts: Vec<(WlSurface, WlSubsurface, WpViewport)>,
    now: Option<Look>,
    /// 线在它就在：窗口比影子先没时，收拾影子还要说话
    _alive: winit::event_loop::OwnedDisplayHandle,
}

/// 窗口多大（桌面的单位）、角多圆、在不在最前面（空的：铺满了，不要影子）、放大几倍
type Look = (i32, i32, i32, Option<bool>, f64);

impl Shade {
    pub fn new(window: &Window, alive: winit::event_loop::OwnedDisplayHandle) -> Option<Shade> {
        static KIT: OnceLock<Option<Kit>> = OnceLock::new();
        let (line, on) = reach(window)?;
        let kit = KIT.get_or_init(|| Kit::new(line).inspect_err(|e| eprintln!("窗口没有影子：{e}")).ok()).as_ref()?;
        let (todo, make) = (&kit.todo, &kit.compositor);
        let nothing = make.create_region(todo, ());
        let parts = pieces(0, 0).map(|(cut, _)| {
            let part = make.create_surface(todo, ());
            let hung = kit.under.get_subsurface(&part, &on, todo, ());
            hung.place_below(&on);
            part.set_input_region(Some(&nothing)); // 点到影子上的归底下的窗口
            let view = kit.viewer.get_viewport(&part, todo, ());
            view.set_source(cut[0] as f64, cut[1] as f64, cut[2] as f64, cut[3] as f64);
            (part, hung, view)
        });
        let parts = parts.collect();
        nothing.destroy();
        window.set_transparent(true); // 哪里不透由我们说（follow）
        Some(Shade { kit, line, on, parts, now: None, _alive: alive })
    }

    /// 跟着窗口变；和窗口接下来那一笔一起生效
    fn follow(&mut self, now: Look) {
        // 桌面说的不听，但要收走，不然一直攒着
        let _ = self.line.backend().dispatch_inner_queue();
        let _ = self.kit.queue.lock().unwrap().dispatch_pending(&mut Deaf);
        if self.now.replace(now) == Some(now) {
            return;
        }
        let (w, h, r, front, _) = now;
        for ((part, hung, view), (_, put)) in self.parts.iter().zip(pieces(w, h)) {
            hung.set_position(put[0], put[1]);
            view.set_destination(put[2], put[3]);
            part.attach(front.map(|f| &self.kit.pictures[f as usize]), 0, 0);
            part.damage(0, 0, i32::MAX, i32::MAX);
            part.commit();
        }
        // 除了四个角都不透：桌面不用去画底下的
        let solid = self.kit.compositor.create_region(&self.kit.todo, ());
        solid.add(r, 0, w - r * 2, h);
        solid.add(0, r, w, h - r * 2);
        self.on.set_opaque_region(Some(&solid));
        solid.destroy();
    }
}

impl Drop for Shade {
    fn drop(&mut self) {
        for (part, hung, view) in &self.parts {
            view.destroy();
            hung.destroy();
            part.destroy();
        }
    }
}

impl crate::State {
    /// 影子跟上这一帧
    pub fn cast(&mut self) {
        let (size, scale, full) = (self.window.inner_size(), self.window.scale_factor(), self.spread());
        let side = |v: u32| (v as f64 / scale).round() as i32;
        let r = (self.round() * self.zoom).round() as i32;
        let now = (side(size.width), side(size.height), r, (!full).then_some(self.focused), scale);
        if let Some(shade) = &mut self.shade {
            shade.follow(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shadow_fades_out_and_wraps_the_window() {
        for front in [false, true] {
            let all = picture(front);
            let at = |x: i32, y: i32| all[(y * SIDE + x) as usize];
            let mid = SIDE / 2;
            // 最外面一圈是空的，拉长也看不出边；贴着窗口的地方看得见，下面比上面重
            assert!((0..SIDE).all(|i| at(i, 0) == 0 && at(0, i) == 0 && at(SIDE - 1, i) == 0 && at(i, SIDE - 1) <= 1));
            assert!(at(mid, OUT - 1) > 10 && at(mid, SIDE - OUT) > at(mid, OUT - 1));
            // 压在窗口底下的那头已经平了，中间那一行一列能拉长
            assert_eq!((at(CORNER - 1, 10), at(mid, 10)), (at(CORNER + 1, 10), at(CORNER - 4, 10)));
        }
        // 拼起来正好一圈：不重叠、不留缝，往外伸一样远
        let all: Vec<[i32; 4]> = pieces(1000, 700).map(|p| p.1).collect();
        assert_eq!((all.len(), all[0], all[7]), (8, [-OUT, -OUT, CORNER, CORNER], [1000 - UNDER, 700 - UNDER, CORNER, CORNER]));
        assert_eq!(all.iter().map(|r| r[2] * r[3]).sum::<i32>(), (1000 + OUT * 2) * (700 + OUT * 2) - (1000 - UNDER * 2) * (700 - UNDER * 2));
    }
}
