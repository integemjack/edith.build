//! 程序自己出事：崩了留一份记录、下次开时说一声；显卡设备没了从头来；一开始就画不出来的说明白再退。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crate::State;
use crate::look;

const LOG: &str = "crash.log";

thread_local!(static CAUGHT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// 里面崩了只是这件事没做成，不算程序崩了：不写记录
pub fn guarded<T>(work: impl FnOnce() -> Option<T>) -> Option<T> {
    let before = CAUGHT.replace(true);
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
    CAUGHT.set(before);
    done.ok().flatten()
}

/// 界面线程崩了：在哪、说了什么写进 crash.log（别的线程崩了程序还在，解坏图片那种有人接着）
pub fn note(dir: PathBuf) {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        usual(info);
        if std::thread::current().name() == Some("main") && !CAUGHT.get() {
            let trace = std::backtrace::Backtrace::force_capture();
            let (at, tag, os) = (chrono::Local::now().format("%F %T"), crate::update::TAG.unwrap_or("dev"), std::env::consts::OS);
            let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(LOG), format!("{at}　{tag}　{os}\n{info}\n\n{trace}")));
        }
    }));
}

/// 上次是崩掉的：记录挪成 crash-last.log，只说一次
pub fn last(dir: &Path) -> Option<PathBuf> {
    let to = dir.join("crash-last.log");
    std::fs::rename(dir.join(LOG), &to).ok().map(|_| to)
}

/// 显卡用不了：说一声再退
pub fn no_picture(why: &str) -> ! {
    eprintln!("画不出界面：{why}");
    let text = format!("这台电脑的显卡用不了，画不出界面。更新显卡驱动，或者重启电脑再试。\n\n{why}");
    if std::env::var_os("EDITH_NO_DIALOG").is_none() {
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("EDITH").set_description(text).show();
    }
    std::process::exit(1)
}

/// 测试：接下来几帧画到一半崩（--ruin 秒,slip几）
pub static SLIP: AtomicU32 = AtomicU32::new(0);

pub fn slip() {
    if SLIP.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)).is_ok() {
        panic!("测试：画到一半崩了");
    }
}

/// 连着几帧都崩在里面：不是掉线
const SLIPS: u32 = 3;

/// 要了几回没要来：过多久再要。头几回可能只是谁还没放手，驱动装起来要几十秒
fn patience(tries: u32) -> Duration {
    Duration::from_millis((100 << tries.min(4)).min(1000))
}

impl State {
    /// 碰显卡的一段。设备正好没了，wgpu 里有几处直接崩：接住，当设备没了，从头来。连着几回一帧都没画成的让它崩，留下记录
    pub fn on_gpu<T>(&mut self, work: impl FnOnce(&mut State) -> T) -> Option<T> {
        if self.slips >= SLIPS {
            return Some(work(self));
        }
        let done = guarded(|| Some(work(self)));
        if done.is_none() {
            self.slips += 1;
            self.gpu.lost.store(true, Ordering::Relaxed);
            self.wake_by(Instant::now() + Duration::from_millis(200));
        }
        done
    }

    /// 设备没了：上面的东西全放手
    pub fn ungear(&mut self) {
        if !self.gpu.gone {
            self.gpu.let_go();
            self.regear();
            self.window.request_redraw();
        }
    }

    /// 显卡设备没了：换一个，画面上的东西都重新放上去。换不成的（驱动还在装）过一会儿再试。能接着画吗
    pub fn regain(&mut self) -> bool {
        if !self.gpu.lost.load(Ordering::Relaxed) {
            return true;
        }
        if let Some(at) = self.gpu.again.1.filter(|at| Instant::now() < *at) {
            self.wake_by(at);
            return false;
        }
        self.ungear();
        let tries = self.gpu.again.0;
        let back = guarded(|| Some(self.gpu.regain(&self.window).map(|()| self.regear())));
        if let Err(e) = back.unwrap_or(Err("又没了".into())) {
            if tries == 0 {
                eprintln!("还画不出来，过一会儿再试：{e}");
            }
            let at = Instant::now() + patience(tries);
            self.gpu.lost.store(true, Ordering::Relaxed);
            self.gpu.again = (tries + 1, Some(at));
            self.wake_by(at);
            return false;
        }
        self.aide.watching = None; // 网页的画面重新要
        eprintln!("换了显卡设备，接着画：{}（第 {} 回要来的）", self.gpu.adapter_name, tries + 1);
        true
    }

    /// 画面上的东西都放到这个设备上
    fn regear(&mut self) {
        let (device, queue, format) = (&self.gpu.device, &self.gpu.queue, self.gpu.config.format);
        self.quads = crate::QuadRenderer::new(device, format);
        self.corners = self.gpu.cuts.then(|| crate::gfx::Corners::new(device, format));
        self.shapes.renew(device, format, self.gpu.soft);
        self.text.renew(device, queue, format, self.window.scale_factor() > 1.25);
        self.pictures.renew(device, format);
        self.panel.scene = crate::Scene3d::new(device, format);
        self.panel.scene.set_statics(device, queue, &look::at_night(|| self.panel.ov.setup(&self.panel.tree.s)));
        self.laid = None;
    }
}

impl crate::App {
    /// 有窗口的显卡设备没了，都先放手（Windows 上几个窗口用的是同一个，gfx.rs 的 let_go）
    pub fn ungear(&mut self) {
        if self.windows.iter().any(|s| s.gpu.lost.load(Ordering::Relaxed) && !s.gpu.gone) {
            self.windows.iter_mut().filter(|s| cfg!(windows) || s.gpu.lost.load(Ordering::Relaxed)).for_each(State::ungear);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crash_is_told_once() {
        let dir = std::env::temp_dir().join(format!("edith-crash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(last(&dir), None);
        std::fs::write(dir.join(LOG), "x").unwrap();
        assert_eq!(last(&dir), Some(dir.join("crash-last.log")));
        assert_eq!(last(&dir), None);
        // 头几回赶紧再要，往后一秒一回
        assert_eq!([0, 1, 2, 3, 4, 50].map(|n| patience(n).as_millis()), [100, 200, 400, 800, 1000, 1000]);
        // 接住了的不算
        assert_eq!(guarded(|| -> Option<u8> { panic!("公式排不了") }), None);
        assert!(guarded(|| Some(CAUGHT.get())) == Some(true) && !CAUGHT.get());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
