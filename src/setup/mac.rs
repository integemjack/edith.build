//! 从磁盘映像、「下载」里打开的：问要不要移到「应用程序」，还是只运行这一次（每次打开都问）。
//! 移 = 拷过去、核对签名、换上、打开新的；原来的进废纸篓，磁盘映像推出。那里已经有一样新、更新的就不拷，打开那里的。

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
use objc2_foundation::{NSFileManager, NSString, NSURL};

use super::{ASKED, Do, Face, Job, Now, Press, Tell};
use crate::places::Places;
use crate::{net, tray, update};

const ID: &str = "com.integem.edith.desktop";

pub struct Move {
    /// 正在跑的这份；它本来在哪（刚下载的，系统会换到一个只读的地方来跑）
    app: PathBuf,
    from: PathBuf,
    to: PathBuf,
    /// 这份、那里那份的版本
    mine: String,
    have: Option<String>,
    /// 只运行这一次
    pub stay: bool,
}

/// 系统把刚下载的程序挪到只读的临时位置跑：本来在哪
fn original(app: &Path) -> PathBuf {
    use std::ffi::c_void;
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecTranslocateCreateOriginalPathForURL(url: *const NSURL, error: *mut *mut c_void) -> *mut NSURL;
    }
    if !app.components().any(|c| c.as_os_str() == "AppTranslocation") {
        return app.into();
    }
    // 给的、回的都是 CFURL，和 NSURL 是一回事；回的归我们放
    let url = unsafe { objc2::rc::Retained::from_raw(SecTranslocateCreateOriginalPathForURL(&*url(app), std::ptr::null_mut())) };
    url.and_then(|u| u.path()).map_or_else(|| app.into(), |p| p.to_string().into())
}

fn url(path: &Path) -> objc2::rc::Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// 那个 .app 的标识、版本
fn about(app: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(app.join("Contents/Info.plist")).ok()?;
    let get = |key: &str| Some(text.split_once(&format!("<key>{key}</key>"))?.1.split_once("<string>")?.1.split_once("</string>")?.0.to_string());
    Some((get("CFBundleIdentifier")?, get("CFBundleShortVersionString")?))
}

/// 正从 to 跑着的
fn running(to: &Path) -> Vec<objc2::rc::Retained<NSRunningApplication>> {
    let all = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(ID));
    let there = |a: &NSRunningApplication| a.bundleURL().and_then(|u| u.path()).is_some_and(|p| Path::new(&p.to_string()) == to);
    all.iter().filter(|a| there(a)).collect()
}

/// 有多大
fn size(dir: &Path) -> u64 {
    let Ok(all) = std::fs::read_dir(dir) else { return std::fs::symlink_metadata(dir).map_or(0, |m| m.len()) };
    all.flatten().map(|e| if e.file_type().is_ok_and(|t| t.is_dir()) { size(&e.path()) } else { e.metadata().map_or(0, |m| m.len()) }).sum()
}

/// 用系统打开（测试时换个程序：EDITH_OPEN）
fn open(app: &Path) -> Result<(), String> {
    // 开着的叫到前面来；没开着的非得新起一个——标识和我们一样，不然叫出来的是我们自己
    if let Some(a) = running(app).first() {
        a.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
        return Ok(());
    }
    let given = std::env::var("EDITH_OPEN").ok().filter(|g| !g.is_empty());
    let out = net::output(net::command(given.as_deref().unwrap_or("open")).arg("-n").arg(app)).map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(format!("打不开 {}：{}", app.display(), String::from_utf8_lossy(&out.stderr).trim())) }
}

impl Move {
    /// 不在「应用程序」里的才要问；自己编的、直接跑的程序文件不算
    pub fn needed() -> Option<Move> {
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        let app = exe.ancestors().nth(3).filter(|p| p.extension().is_some_and(|e| e == "app"))?.to_path_buf();
        let from = original(&app);
        // 「应用程序」不一定在系统盘：外接盘上也有人建
        if from.parent()?.components().any(|c| c.as_os_str() == "Applications") {
            return None;
        }
        let (_, mine) = about(&app)?;
        let folder = std::env::var_os("EDITH_APPLICATIONS").map(PathBuf::from).unwrap_or_else(|| {
            let all = PathBuf::from("/Applications");
            // 不是管理员的写不了公用的那个：放自己的
            if update::writable(&all) { all } else { std::env::home_dir().unwrap_or_default().join("Applications") }
        });
        let to = folder.join("EDITH.app");
        let have = about(&to).map(|a| a.1);
        Some(Move { app, from, to, mine, have, stay: false })
    }

    /// 那里的不比这份旧
    fn enough(&self) -> bool {
        self.have.as_ref().is_some_and(|have| !net::older(&format!("v{have}"), &format!("v{}", self.mine)))
    }

    fn work(&self, tell: &Tell) -> Result<(), String> {
        let saying = "正在移到「应用程序」…";
        tell.part(saying, 0.0);
        if about(&self.to).map_or_else(|| self.to.exists(), |a| a.0 != ID) {
            return Err(format!("{} 是别的程序，没有动它。把它改个名字再试", self.to.display()));
        }
        let folder = self.to.parent().ok_or("没有「应用程序」")?;
        let stage = folder.join(format!(".EDITH-move-{}", std::process::id()));
        std::fs::create_dir_all(&stage).map_err(|e| format!("{} 写不了：{e}", folder.display()))?;
        let done = self.put(&stage, &|part| tell.part(saying, part), &|| tell.part(ASKED, 0.95));
        let _ = std::fs::remove_dir_all(&stage);
        done?;
        open(&self.to)?;
        self.tidy();
        Ok(())
    }

    fn put(&self, stage: &Path, part: &dyn Fn(f32), asked: &dyn Fn()) -> Result<(), String> {
        let fresh = stage.join("EDITH.app");
        let all = size(&self.app).max(1);
        let mut copy = net::spawn(net::command("ditto").arg(&self.app).arg(&fresh).stderr(Stdio::piped())).map_err(|e| e.to_string())?;
        while copy.try_wait().map_err(|e| e.to_string())?.is_none() {
            part(size(&fresh) as f32 / all as f32 * 0.9);
            std::thread::sleep(Duration::from_millis(60));
        }
        let out = copy.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("拷不过去：{}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        part(0.92);
        // 系统问过「要打开吗」才跑到这里：记号不带过去，不再问一遍，也不再从只读的地方跑
        let _ = net::output(net::command("xattr").args(["-dr", "com.apple.quarantine"]).arg(&fresh));
        update::same_signer(&self.app, &fresh)?;
        part(0.95);
        self.close_old(asked)?;
        part(0.95);
        // 旧的退出时会把下好的更新换上：这时候可能已经比这份新了
        if about(&self.to).is_some_and(|a| net::older(&format!("v{}", self.mine), &format!("v{}", a.1))) {
            return Ok(());
        }
        update::swap(&fresh, &self.to, &stage.join("old"))
    }

    /// 那里的旧的开着：请它退，草稿它自己存
    /// asked：它正问着人
    fn close_old(&self, asked: &dyn Fn()) -> Result<(), String> {
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        for a in running(&self.to) {
            let pid = a.processIdentifier();
            let gone = || {
                let gone = a.isTerminated() || unsafe { kill(pid, 0) } != 0;
                if !gone {
                    std::thread::sleep(Duration::from_millis(100));
                }
                gone
            };
            // 我们在前面，它自己到不了前面来：头一回看见它在问，替它叫出来
            let mut seen = false;
            let asking = || {
                if !std::mem::replace(&mut seen, true) {
                    asked();
                    a.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
                }
                true
            };
            let ask = || {
                a.terminate();
                true
            };
            tray::see_off(&Places::load(None).dir(), Duration::from_secs(20), ask, gone, asking).done("旧的 EDITH 还开着，退不掉。它在问你什么的话先回答，要不就自己把它退出，再试一次")?;
        }
        Ok(())
    }

    /// 原来的那份收走：磁盘映像推出（得等我们退了），别的进废纸篓。收不走就留着，不算没成
    fn tidy(&self) {
        let disk = self.from.strip_prefix("/Volumes").ok().and_then(|p| p.components().next()).map(|name| Path::new("/Volumes").join(name));
        let images = net::output(net::command("hdiutil").arg("info")).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if let Some(disk) = disk.filter(|d| images.lines().any(|l| l.ends_with(&format!("\t{}", d.display())))) {
            let wait = "while kill -0 $1 2>/dev/null; do sleep 0.2; done; for i in 1 2 3 4 5; do hdiutil detach -quiet \"$2\" && break; sleep 1; done";
            let mut sh = net::command("sh");
            let _ = net::spawn(sh.args(["-c", wait, "sh", &std::process::id().to_string()]).arg(disk).current_dir("/").stdout(Stdio::null()).stderr(Stdio::null()));
        } else if let Err(e) = NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url(&self.from), None) {
            eprintln!("原来的那份还在 {}：{}", self.from.display(), e.localizedDescription());
        }
    }
}

impl Job for Move {
    fn face(&self, now: &Now) -> Face {
        let text = match &self.have {
            Some(have) if self.enough() && *have == self.mine => "「应用程序」里已经有这一版了".into(),
            Some(have) if self.enough() => format!("「应用程序」里已经有更新的 {have}，这份是 {}", self.mine),
            Some(have) => format!("「应用程序」里的是旧的 {have}，移过去换成 {}", self.mine),
            None => "还没放进「应用程序」。移过去才能自动更新，下次也好找".into(),
        };
        let failed = matches!(now, Now::Failed(_));
        Face {
            title: if failed { "没移成".into() } else { "EDITH".into() },
            text,
            main: if failed { "再试一次" } else if self.enough() { "打开那里的" } else { "移到「应用程序」并打开" },
            other: "只运行这一次",
            ..Default::default()
        }
    }

    fn press(&mut self, what: Press, _: &Now) -> Do {
        if what == Press::Other {
            self.stay = true;
            return Do::Leave;
        }
        let me = Move { app: self.app.clone(), from: self.from.clone(), to: self.to.clone(), mine: self.mine.clone(), have: self.have.clone(), stay: false };
        Do::Work(Box::new(move |tell| if me.enough() { open(&me.to) } else { me.work(tell) }))
    }

    fn ends(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_there() {
        let mut m = Move { app: "/a/EDITH.app".into(), from: "/a/EDITH.app".into(), to: "/Applications/EDITH.app".into(), mine: "0.1.14".into(), have: None, stay: false };
        for (have, enough, word) in [(None, false, "还没放进"), (Some("0.1.9"), false, "旧的 0.1.9"), (Some("0.1.14"), true, "已经有这一版"), (Some("0.2.0"), true, "更新的 0.2.0")] {
            m.have = have.map(Into::into);
            let face = m.face(&Now::Ready);
            assert!(m.enough() == enough && face.text.contains(word), "{}", face.text);
            assert_eq!(face.main == "打开那里的", enough);
        }
        // 没被系统挪过的，在哪就是哪
        assert_eq!(original(Path::new("/a/EDITH.app")), Path::new("/a/EDITH.app"));
        assert!(Move::needed().is_none(), "自己编的不问");
    }
}
