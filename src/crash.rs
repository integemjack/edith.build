//! 程序自己出事：崩了留一份记录、下次开时说一声；显卡设备没了从头来；一开始就画不出来的说明白再退。

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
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

impl State {
    /// 显卡设备没了：换一个，画面上的东西都重新放上去。换不成的（驱动还在装）过一秒再试。能接着画吗
    pub fn regain(&mut self) -> bool {
        if !self.gpu.lost.load(Ordering::Relaxed) {
            return true;
        }
        if let Err(e) = self.gpu.regain(&self.window) {
            eprintln!("还画不出来：{e}");
            self.wake_by(Instant::now() + Duration::from_secs(1));
            return false;
        }
        let (device, queue, format) = (&self.gpu.device, &self.gpu.queue, self.gpu.config.format);
        self.quads = crate::QuadRenderer::new(device, format);
        self.corners = self.corners.is_some().then(|| crate::gfx::Corners::new(device, format));
        self.shapes.renew(device, format, self.gpu.soft);
        self.text.renew(device, queue, format, self.window.scale_factor() > 1.25);
        self.pictures.renew(device, format);
        self.panel.scene = crate::Scene3d::new(device, format);
        self.panel.scene.set_statics(device, queue, &look::at_night(|| self.panel.ov.setup(&self.panel.tree.s)));
        self.laid = None;
        self.aide.watching = None; // 网页的画面重新要
        eprintln!("换了显卡设备，接着画：{}", self.gpu.adapter_name);
        true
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
        // 接住了的不算
        assert_eq!(guarded(|| -> Option<u8> { panic!("公式排不了") }), None);
        assert!(guarded(|| Some(CAUGHT.get())) == Some(true) && !CAUGHT.get());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
