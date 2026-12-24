//! 客户端自己的更新：每小时看一次发布，有新的就下好、核对好、解在旁边等着；点了「重启更新」或者退出时换上。
//! 只有打包出来的（编的时候给了 EDITH_DESKTOP_TAG）才查；开发时编的不查。
//! 核对：下载走 HTTPS，对发布里的 SHA-256；macOS 再要求签名完好、和正在跑的是同一个开发者签的；新程序先试跑 --version。

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use crate::net;

pub const TAG: Option<&str> = option_env!("EDITH_DESKTOP_TAG");

/// 报给大脑、助手的版本：发布的是标签，自己编的是工程里写的
pub fn version() -> &'static str {
    TAG.map_or(env!("CARGO_PKG_VERSION"), |t| t.trim_start_matches('v'))
}

const RELEASES: &str = "https://github.com/integemjack/edith.build/releases";
const EXE: &str = if cfg!(windows) { "edith-desktop.exe" } else { "edith-desktop" };

/// 下好、核对过、等着换上的
#[derive(Clone, Debug)]
pub struct Ready {
    pub tag: String,
    /// 换掉哪个：macOS 是整个 .app，别的系统是程序所在的目录
    root: PathBuf,
    /// 解在旁边的临时目录、里面新的那份
    stage: PathBuf,
    fresh: PathBuf,
}

fn root() -> Result<PathBuf, String> {
    // Windows 上 canonicalize 出来的带 \\?\ 前缀，它的 tar 在那样写的目录里解不开
    let exe = std::env::current_exe().and_then(|p| if cfg!(windows) { Ok(p) } else { p.canonicalize() }).map_err(|e| e.to_string())?;
    let root = if cfg!(target_os = "macos") { exe.ancestors().nth(3).filter(|p| p.extension().is_some_and(|e| e == "app")) } else { exe.parent() };
    let root = root.ok_or("不是从安装包里跑的")?;
    if root.components().any(|c| c.as_os_str() == "AppTranslocation") {
        return Err("系统把它放在只读的临时位置跑：拖到「应用程序」里再打开".into());
    }
    Ok(root.to_path_buf())
}

fn stage_of(root: &Path) -> PathBuf {
    // 和要换的在同一个盘上，换的时候只是改名
    if cfg!(target_os = "macos") { root.with_file_name(format!(".EDITH-update-{}", std::process::id())) } else { root.join(format!(".update-{}", std::process::id())) }
}

/// 看一次；有新的就准备好。没有新的回 None
fn check(current: &str, cache: &Path) -> Result<Option<Ready>, String> {
    let releases = std::env::var("EDITH_DESKTOP_RELEASES").unwrap_or_else(|_| RELEASES.into());
    let sums = net::text(&format!("{releases}/latest/download/SHA256SUMS"))?;
    let platform = net::here().ok_or("没有给这种机器的包")?;
    let Some(package) = net::pick(&sums, "EDITH", &platform).filter(|p| net::older(current, &p.tag)) else { return Ok(None) };
    let root = root()?;
    let stage = stage_of(&root);
    std::fs::create_dir_all(&stage).map_err(|e| format!("{} 写不了，自动更新不了：{e}", stage.parent().unwrap_or(&root).display()))?;
    let done = (|| {
        let file = cache.join(&package.file);
        net::download(&format!("{releases}/download/{}/{}", package.tag, package.file), &file, &package.sha256, |_| {})?;
        net::extract(&file, &stage)?;
        let _ = std::fs::remove_file(&file); // 解好了就不用留着
        let fresh = std::fs::read_dir(&stage).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).find(|p| p.is_dir()).ok_or("包里是空的")?;
        let program = if cfg!(target_os = "macos") { fresh.join("Contents/MacOS").join(EXE) } else { fresh.join(EXE) };
        if cfg!(target_os = "macos") {
            same_signer(&root, &fresh)?;
        }
        let out = net::command(&program).arg("--version").stdin(Stdio::null()).output().map_err(|e| format!("新版本跑不起来：{e}"))?;
        if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != package.tag {
            return Err(format!("新版本跑不起来：{}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(Ready { tag: package.tag.clone(), root: root.clone(), stage: stage.clone(), fresh })
    })();
    if done.is_err() {
        let _ = std::fs::remove_dir_all(&stage);
    }
    done.map(Some)
}

/// 新的签名完好，而且和现在的是同一个开发者（现在的没有正式签名就只看完好）
fn same_signer(old: &Path, new: &Path) -> Result<(), String> {
    let ok = net::command("codesign").args(["--verify", "--strict", "--deep"]).arg(new).output().map_err(|e| e.to_string())?;
    if !ok.status.success() {
        return Err(format!("新版本的签名不对：{}", String::from_utf8_lossy(&ok.stderr).trim()));
    }
    let team = |app: &Path| {
        let out = net::command("codesign").args(["-d", "--verbose=2"]).arg(app).output().ok()?;
        let team = String::from_utf8_lossy(&out.stderr).lines().find_map(|l| l.strip_prefix("TeamIdentifier=").map(str::to_string))?;
        Some(team).filter(|t| t != "not set")
    };
    match (team(old), team(new)) {
        (Some(a), b) if b.as_ref() != Some(&a) => Err("新版本不是同一个开发者签的，没有用它".into()),
        _ => Ok(()),
    }
}

/// 开着时一直看：头一次等一会儿，之后每小时；准备好了、没成功都告诉界面，准备好了就不再看
pub fn watch(cache: PathBuf, tell: impl Fn(Result<Ready, String>) + Send + 'static) {
    let Some(current) = TAG else { return };
    clean();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        loop {
            match check(current, &cache) {
                Ok(Some(r)) => return tell(Ok(r)),
                Ok(None) => {}
                Err(e) => {
                    eprintln!("看有没有新版本没成功：{e}");
                    tell(Err(e));
                }
            }
            std::thread::sleep(Duration::from_secs(3600));
        }
    });
}

/// 上次换下来、当时还在跑删不掉的（Windows）
fn clean() {
    if cfg!(windows) && let Ok(root) = root() {
        for e in std::fs::read_dir(root).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".old")) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

impl Ready {
    /// 换上；没换成的恢复原样
    pub fn apply(&self) -> Result<(), String> {
        let done = if cfg!(target_os = "macos") { self.swap(&self.fresh, &self.root, &self.stage.join("old")) } else { self.apply_files() };
        let _ = std::fs::remove_dir_all(&self.stage);
        done
    }

    fn swap(&self, new: &Path, to: &Path, aside: &Path) -> Result<(), String> {
        let had = to.exists();
        if had {
            std::fs::rename(to, aside).map_err(|e| format!("换不下 {}：{e}", to.display()))?;
        }
        std::fs::rename(new, to).map_err(|e| {
            if had {
                let _ = std::fs::rename(aside, to);
            }
            format!("换不上 {}：{e}", to.display())
        })
    }

    /// 一个一个文件换：目录里可能有用户自己放的东西，不整个挪
    fn apply_files(&self) -> Result<(), String> {
        let mut names: Vec<_> = std::fs::read_dir(&self.fresh).map_err(|e| e.to_string())?.flatten().map(|e| e.file_name()).collect();
        names.sort_by_key(|n| n == EXE); // 界面的程序最后换：换到一半断了，下次开的还是旧的，再换一遍
        for name in names {
            let to = self.root.join(&name);
            let aside = self.root.join(format!("{}.old", name.to_string_lossy()));
            let _ = std::fs::remove_file(&aside);
            self.swap(&self.fresh.join(&name), &to, &aside)?;
            let _ = std::fs::remove_file(&aside); // Windows 上还在跑的删不掉，下次开时删
        }
        Ok(())
    }

    pub fn relaunch(&self) {
        let started = if cfg!(target_os = "macos") { net::command("open").arg("-n").arg(&self.root).spawn() } else { net::command(self.root.join(EXE)).spawn() };
        if let Err(e) = started {
            eprintln!("起不来新版本：{e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_files_and_leaves_the_rest() {
        let root = std::env::temp_dir().join(format!("edith-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (stage, fresh) = (root.join(".update"), root.join(".update/EDITH-v2"));
        std::fs::create_dir_all(&fresh).unwrap();
        for (path, text) in [(root.join(EXE), "旧"), (root.join("我的.txt"), "留着"), (fresh.join(EXE), "新"), (fresh.join("edith.version"), "v2")] {
            std::fs::write(path, text).unwrap();
        }
        let ready = Ready { tag: "v2".into(), root: root.clone(), stage: stage.clone(), fresh };
        ready.apply_files().unwrap();
        let read = |n: &str| std::fs::read_to_string(root.join(n)).unwrap();
        assert_eq!((read(EXE), read("我的.txt"), read("edith.version")), ("新".into(), "留着".into(), "v2".into()));
        assert!(!root.join(format!("{EXE}.old")).exists());
        // 新的不见了：旧的放回去
        assert!(ready.swap(&root.join("没有"), &root.join(EXE), &root.join("aside")).is_err());
        assert_eq!(read(EXE), "新");
        let _ = std::fs::remove_dir_all(&root);
    }
}
