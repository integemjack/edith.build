//! Wayland 上往窗口里拖文件：winit 不管，从它那条线上自己接。接到的照别的系统的样子报（HoveredFile、DroppedFile）。

use std::io::Read;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_data_device, wl_data_device_manager::{DndAction, WlDataDeviceManager}, wl_data_offer::{self, WlDataOffer}, wl_registry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child};
use winit::event::WindowEvent;
use winit::event_loop::EventLoopProxy;
use winit::window::{Window, WindowId};

use crate::UserEvent;

const FILES: &str = "text/uri-list";

/// 拖着的（或者剪贴板里的）是什么
#[derive(Default)]
struct About {
    files: AtomicBool,
    /// 说好了是复制，放下以后能回「收完了」
    agreed: AtomicBool,
}

/// 正拖在哪个窗口上面、有哪些文件
struct Over {
    id: WindowId,
    serial: u32,
    offer: WlDataOffer,
    /// 单子正在来；空的是到了
    coming: Option<Receiver<Vec<u8>>>,
    asked: u32,
    files: Vec<PathBuf>,
    let_go: bool,
}

struct Told {
    over: Option<Over>,
    proxy: EventLoopProxy<(u32, UserEvent)>,
}

pub struct Drops {
    line: &'static Connection,
    queue: EventQueue<Told>,
    told: Told,
}

impl Drops {
    /// X11 上没有（那边 winit 会）
    pub fn new(window: &Window, proxy: EventLoopProxy<(u32, UserEvent)>) -> Option<Drops> {
        let line = crate::shade::reach(window)?.0;
        let listen = || -> Result<_, Box<dyn std::error::Error>> {
            let (globals, queue) = registry_queue_init::<Told>(line)?;
            let todo = queue.handle();
            let (seat, all): (WlSeat, WlDataDeviceManager) = (globals.bind(&todo, 1..=1, ())?, globals.bind(&todo, 3..=3, ())?);
            all.get_data_device(&seat, &todo, ());
            Ok(queue)
        };
        let queue = listen().inspect_err(|e| eprintln!("拖不进文件：{e}")).ok()?;
        Some(Drops { line, queue, told: Told { over: None, proxy } })
    }

    /// 收桌面说过的，该告诉窗口的回出去
    pub fn poll(&mut self) -> Vec<(WindowId, WindowEvent)> {
        let mut events = Vec::new();
        let was = self.told.over.as_ref().map(|o| o.id);
        let _ = self.line.backend().dispatch_inner_queue();
        let _ = self.queue.dispatch_pending(&mut self.told);
        let now = self.told.over.as_ref().map(|o| o.id);
        events.extend(was.filter(|_| was != now).map(|id| (id, WindowEvent::HoveredFileCancelled)));
        let Some(over) = &mut self.told.over else { return events };
        if let Some(said) = over.coming.as_ref().and_then(|c| c.try_recv().ok()) {
            // 从走 X11 的程序拖来的，KDE 时不时给空的：再问
            over.coming = (said.is_empty() && over.asked < 5).then(|| ask(&over.offer, self.line, &self.told.proxy));
            over.asked += 1;
            over.files = files(&said);
            if let Some(first) = over.files.first() {
                events.push((over.id, WindowEvent::HoveredFile(first.clone())));
            } else if over.coming.is_none() {
                // 网址之类的，不收
                over.offer.accept(over.serial, None);
                over.offer.set_actions(DndAction::empty(), DndAction::empty());
            }
        }
        if over.let_go && over.coming.is_none() {
            events.extend(over.files.drain(..).map(|f| (over.id, WindowEvent::DroppedFile(f))));
            if over.offer.data::<About>().is_some_and(|a| a.agreed.load(Relaxed)) {
                over.offer.finish();
            }
            over.offer.destroy();
            self.told.over = None;
        }
        events
    }
}

/// 问它要文件的单子。等它写要时间，不占着主线程
fn ask(offer: &WlDataOffer, line: &Connection, proxy: &EventLoopProxy<(u32, UserEvent)>) -> Receiver<Vec<u8>> {
    let from = std::io::pipe().map(|(from, to)| {
        offer.receive(FILES.into(), to.as_fd());
        let _ = line.flush();
        from // 自己那头（to）关了，不然读不到完
    });
    let ((tell, coming), proxy) = (channel(), proxy.clone());
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = from.and_then(|mut from| from.read_to_end(&mut said));
        if said.is_empty() {
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = tell.send(said);
        let _ = proxy.send_event((u32::MAX, UserEvent::Wake)); // 不给哪个窗口，叫醒就行
    });
    coming
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for Told {
    fn event(me: &mut Self, _: &wl_data_device::WlDataDevice, event: wl_data_device::Event, _: &(), line: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_device::Event::Enter { serial, surface, id: Some(offer), .. } => {
                if let Some(old) = me.over.take() {
                    old.offer.destroy();
                }
                if !offer.data::<About>().is_some_and(|a| a.files.load(Relaxed)) {
                    offer.accept(serial, None);
                    return offer.destroy();
                }
                offer.accept(serial, Some(FILES.into()));
                offer.set_actions(DndAction::Copy, DndAction::Copy);
                let id = WindowId::from(surface.id().as_ptr() as u64); // winit 就是这么编的
                me.over = Some(Over { id, serial, coming: Some(ask(&offer, line, &me.proxy)), offer, asked: 1, files: Vec::new(), let_go: false });
            }
            // 放下以后 KDE 也说一声走开了，那时还在收
            wl_data_device::Event::Leave => {
                if let Some(over) = me.over.take_if(|o| !o.let_go) {
                    over.offer.destroy();
                }
            }
            wl_data_device::Event::Drop => {
                if let Some(over) = &mut me.over {
                    over.let_go = true;
                }
            }
            // 剪贴板换了东西：不归这里管
            wl_data_device::Event::Selection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }

    event_created_child!(Told, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, About::default())
    ]);
}

impl Dispatch<WlDataOffer, About> for Told {
    fn event(_: &mut Self, _: &WlDataOffer, event: wl_data_offer::Event, about: &About, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_offer::Event::Offer { mime_type } if mime_type == FILES => about.files.store(true, Relaxed),
            wl_data_offer::Event::Action { dnd_action } => about.agreed.store(dnd_action == WEnum::Value(DndAction::Copy), Relaxed),
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Told {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
delegate_noop!(Told: ignore WlSeat);
delegate_noop!(Told: ignore WlDataDeviceManager);

/// 一行一个 file://机器名/路径，怪字写成 %E5；不在本机磁盘上的（网址）不要
fn files(said: &[u8]) -> Vec<PathBuf> {
    said.split(|b| matches!(b, b'\r' | b'\n' | 0))
        .filter_map(|line| line.strip_prefix(b"file://"))
        .filter_map(|line| Some(&line[line.iter().position(|b| *b == b'/')?..]))
        .map(|path| PathBuf::from(std::ffi::OsString::from_vec(crate::signin::unhex(path))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_dropped_list() {
        let said = "# 几个\r\nfile:///home/me/%E5%BA%97%20%E9%93%BA/a+b.txt\r\nfile://box/tmp/50%\r\nhttps://example.com/x.png\r\n".as_bytes();
        assert_eq!(files(said), [PathBuf::from("/home/me/店 铺/a+b.txt"), PathBuf::from("/tmp/50%")]);
        assert!(files(b"file://\n\n").is_empty());
    }
}
