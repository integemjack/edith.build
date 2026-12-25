//! Windows 上装、卸。-setup.exe（setup/）把程序解到临时目录，带着 --install 起里面这个；卸载是装好的那个带着 --uninstall。
//! 只给自己装，不要管理员：缺省在 %LOCALAPPDATA%\Programs\EDITH，以后自动更新在那里原地换（update.rs）。
//! 不开窗口的：/S，装到别处：/D=目录。

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink};
use windows::core::{GUID, HSTRING, Interface, PWSTR};
use winit::event_loop::EventLoop;

use super::{Do, Face, Job, Now, Press, Tell};
use crate::places::Places;
use crate::{UserEvent, fonts, net, tray, update};

/// 系统「已安装的应用」里那一条。以前是 Inno Setup 写的，名字照旧：装新的就换掉旧的，不会列出两条
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\EDITH-Desktop_is1";
const EXE: &str = "edith-desktop.exe";
/// 装的就是这几个
const FILES: [&str; 3] = [EXE, "edith.exe", "edith.version"];

// ---------------- 注册表、快捷方式 ----------------

fn written(name: &str) -> Option<String> {
    let mut text = vec![0u16; 1024];
    let mut size = (text.len() * 2) as u32;
    let got = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(KEY), &HSTRING::from(name), RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut size)) };
    got.is_ok().then(|| String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]))
}

fn write(name: &str, value: &str) -> Result<(), String> {
    write_in(KEY, name, value)
}

fn write_in(key: &str, name: &str, value: &str) -> Result<(), String> {
    let text: Vec<u16> = value.encode_utf16().chain([0]).collect();
    put(key, name, REG_SZ.0, text.as_ptr().cast(), text.len() * 2)
}

fn write_number(name: &str, value: u32) -> Result<(), String> {
    put(KEY, name, REG_DWORD.0, (&raw const value).cast(), 4)
}

fn put(key: &str, name: &str, kind: u32, data: *const c_void, size: usize) -> Result<(), String> {
    let done = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), kind, Some(data), size as u32) };
    done.ok().map_err(|e| format!("写不进注册表：{}", e.message()))
}

/// 系统通知上写谁发的、画什么图标：按这个名字在这里找
pub const NOTICES: &str = "Integem.EDITH.Desktop";
const NAMED: &str = r"Software\Classes\AppUserModelId\Integem.EDITH.Desktop";
/// 点了通知，系统凭这个号来叫（notify.rs）
pub const BELL: GUID = GUID::from_u128(0x3F9713C9_E44E_4195_96C3_F49DDDD86500);

fn bell() -> String {
    format!(r"Software\Classes\CLSID\{{{BELL:?}}}")
}

/// 弹通知之前登记一次
pub fn name_notices() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let icon = Places::load(None).dir().join("notice.png");
        let _ = std::fs::write(&icon, include_bytes!("../../assets/icon-256.png"));
        let me = std::env::current_exe().unwrap_or_default();
        let all = [
            (NAMED, "DisplayName", "EDITH"),
            (NAMED, "IconUri", &icon.to_string_lossy()),
            (NAMED, "CustomActivator", &format!("{{{BELL:?}}}")),
            (&(bell() + r"\LocalServer32"), "", &format!("\"{}\"", me.display())),
        ];
        for (key, name, value) in all {
            if let Err(e) = write_in(key, name, value) {
                eprintln!("{e}");
            }
        }
    });
}

/// 自动更新换过了：「已安装的应用」里写的版本跟着改
pub fn updated(root: &Path, tag: &str) {
    if written("InstallLocation").is_some_and(|at| same(Path::new(&at), root)) {
        let _ = write("DisplayVersion", tag.trim_start_matches('v'));
    }
}

fn same(a: &Path, b: &Path) -> bool {
    let plain = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_lowercase();
    plain(a) == plain(b)
}

/// 系统的目录在哪（桌面可能挪到了 OneDrive 里）
fn folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let text: PWSTR = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        path.map(PathBuf::from)
    }
}

/// 开始菜单里的、桌面上的
fn links() -> [Option<PathBuf>; 2] {
    [&FOLDERID_Programs, &FOLDERID_Desktop].map(|id| Some(folder(id)?.join("EDITH.lnk")))
}

fn link(at: &Path, exe: &Path) -> Result<(), String> {
    let make = || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe))?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
    };
    make().map_err(|e| format!("放不了图标 {}：{}", at.display(), e.message()))
}

// ---------------- 装 ----------------

/// 开着的那个多半藏在任务栏右下角：请它自己退，草稿它会存好。正在干的活在大脑那边，不受影响
fn close_running() -> Result<(), String> {
    if tray::leave(&Places::load(None).dir()) { Ok(()) } else { Err("EDITH 还开着，退不掉。在任务栏右下角的图标上退出它，再试一次".into()) }
}

fn install(from: &Path, to: &Path, desktop: bool, tell: &dyn Fn(&str, f32)) -> Result<(), String> {
    use std::io::{Read, Write};
    tell("正在退出开着的 EDITH…", 0.0);
    close_running()?;
    let cannot = |e: std::io::Error| format!("{} 写不了，换个地方再试：{e}", to.display());
    let stage = to.join(format!(".update-{}", std::process::id()));
    std::fs::create_dir_all(&stage).map_err(cannot)?;
    // 先全放在旁边，再一个个换上：半路断了旧的还能用
    let copy = || {
        let all: u64 = FILES.iter().map(|f| std::fs::metadata(from.join(f)).map(|m| m.len())).sum::<Result<_, _>>().map_err(|e| format!("安装包里少东西，重新下载一次：{e}"))?;
        let (mut done, mut piece) = (0, vec![0; 1 << 20]);
        for name in FILES {
            let mut read = std::fs::File::open(from.join(name)).map_err(|e| e.to_string())?;
            let mut write = std::fs::File::create(stage.join(name)).map_err(cannot)?;
            loop {
                let n = read.read(&mut piece).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                write.write_all(&piece[..n]).map_err(cannot)?;
                done += n as u64;
                tell("正在放程序…", done as f32 / all.max(1) as f32 * 0.9);
            }
        }
        update::put(&stage, to)?;
        Ok(all)
    };
    let size: Result<u64, String> = copy();
    let _ = std::fs::remove_dir_all(&stage);
    let size = size?;
    // 以前 Inno Setup 装的：它的卸载程序不用了
    for old in ["unins000.exe", "unins000.dat", "unins000.msg"] {
        let _ = std::fs::remove_file(to.join(old));
    }
    tell("正在放图标…", 0.93);
    let exe = to.join(EXE);
    let [menu, table] = links();
    link(&menu.ok_or("找不到开始菜单在哪")?, &exe)?;
    if let Some(at) = table.filter(|_| desktop) {
        link(&at, &exe)?;
    }
    tell("正在登记…", 0.97);
    let quoted = format!("\"{}\" --uninstall", exe.display());
    // 这次换了地方装：原来那里的收走
    let before = written("InstallLocation").map(PathBuf::from).filter(|at| !same(at, to) && !same(at, from) && at.join(EXE).exists());
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(KEY)) };
    for (name, value) in [
        ("DisplayName", "EDITH"),
        ("DisplayVersion", update::version()),
        ("DisplayIcon", &exe.to_string_lossy()),
        ("Publisher", "Integem"),
        ("URLInfoAbout", "https://github.com/integemjack/edith.build"),
        ("InstallLocation", &to.to_string_lossy()),
        ("UninstallString", &quoted),
        ("QuietUninstallString", &format!("{quoted} /S")),
    ] {
        write(name, value)?;
    }
    for (name, value) in [("NoModify", 1), ("NoRepair", 1), ("EstimatedSize", (size / 1024) as u32)] {
        write_number(name, value)?;
    }
    if let Some(Err(e)) = before.map(|at| clear(&at)) {
        eprintln!("原来装的那份没删干净：{e}");
    }
    tell("装好了", 1.0);
    Ok(())
}

struct Install {
    from: PathBuf,
    to: PathBuf,
    desktop: bool,
    /// 现在装着的是哪一版
    have: Option<String>,
    size: u64,
}

impl Install {
    fn new(to: Option<PathBuf>) -> Install {
        let from = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.to_path_buf())).unwrap_or_default();
        // 装过的还装在那里
        let before = written("InstallLocation").map(|at| PathBuf::from(at.trim_end_matches('\\'))).filter(|at| at.join(EXE).exists());
        let have = before.as_ref().and_then(|_| written("DisplayVersion"));
        // 上次没要桌面图标的，这次也不要
        let desktop = before.is_none() || links()[1].as_ref().is_some_and(|l| l.exists());
        let usual = || std::env::var_os("LOCALAPPDATA").map(PathBuf::from).or_else(std::env::home_dir).unwrap_or_default().join("Programs").join("EDITH");
        let size = FILES.iter().map(|f| std::fs::metadata(from.join(f)).map_or(0, |m| m.len())).sum();
        Install { from, to: to.or(before).unwrap_or_else(usual), desktop, have, size }
    }
}

impl Job for Install {
    fn face(&self, now: &Now) -> Face {
        let mine = update::version();
        let size = format!("约 {} MB", self.size.div_ceil(1 << 20));
        let text = match (&self.have, now) {
            (_, Now::Done) => format!("已安装到 {}", self.to.display()),
            (Some(have), _) if have == mine => format!("再装一遍 {mine} · {size}"),
            (Some(have), _) if net::older(&format!("v{have}"), &format!("v{mine}")) => format!("将从 {have} 升级到 {mine} · {size}"),
            (Some(have), _) => format!("现在装的是更新的 {have}，会换回 {mine}"),
            (None, _) => format!("版本 {mine} · {size} · 只为你安装，不需要管理员"),
        };
        let (title, main, note) = match now {
            Now::Done => ("安装完成", "开始使用", "开始菜单里也有了"),
            Now::Failed(_) => ("安装失败", "再试一次", ""),
            _ => ("EDITH", "立即安装", ""),
        };
        let other = if matches!(now, Now::Failed(_)) { "换个地方装" } else { "" };
        Face { title: title.into(), text, main, other, risky: false, place: Some((self.to.display().to_string(), self.desktop)), note }
    }

    fn press(&mut self, what: Press, now: &Now) -> Do {
        match what {
            Press::Tick => self.desktop = !self.desktop,
            Press::Change | Press::Other => {
                let near = self.to.ancestors().find(|p| p.is_dir()).unwrap_or(&self.to);
                return Do::Pick(near.into());
            }
            _ if *now == Now::Done => {
                let mut c = net::command(self.to.join(EXE));
                // 系统给下载来的安装程序挂的兼容设置会传给它起的程序：不带过去。也别占着临时目录
                c.env_remove("__COMPAT_LAYER").current_dir(std::env::home_dir().unwrap_or_else(|| self.to.clone()));
                if let Err(e) = c.spawn() {
                    eprintln!("打不开：{e}");
                }
                return Do::Leave;
            }
            _ => {
                let (from, to, desktop) = (self.from.clone(), self.to.clone(), self.desktop);
                return Do::Work(Box::new(move |tell: &Tell| install(&from, &to, desktop, &|what, part| tell.part(what, part))));
            }
        }
        Do::Nothing
    }

    /// 选的是个别的目录：在里面建一个 EDITH
    fn picked(&mut self, dir: PathBuf) {
        self.to = if dir.join(EXE).exists() || dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("EDITH")) { dir } else { dir.join("EDITH") };
    }
}

// ---------------- 卸 ----------------

/// 只删我们放的；目录里还有别的就留着目录
fn clear(root: &Path) -> Result<(), String> {
    let ours = |name: &str| FILES.contains(&name) || FILES.iter().any(|f| name.strip_suffix(".old") == Some(f)) || name.starts_with("unins000.");
    let mut left = String::new();
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let done = match () {
            _ if name.starts_with(".update-") => std::fs::remove_dir_all(e.path()),
            // 正在跑的删不掉，能挪走
            _ if ours(&name) => std::fs::remove_file(e.path()).or_else(|_| std::fs::rename(e.path(), gone(&name)).or_else(|_| std::fs::rename(e.path(), root.join(format!("{name}.gone"))))),
            _ => Ok(()),
        };
        if let Err(e) = done {
            left = format!("{name} 删不掉：{e}");
        }
    }
    if !left.is_empty() {
        return Err(left);
    }
    let _ = std::fs::remove_dir(root);
    Ok(())
}

fn uninstall(root: &Path, tell: &dyn Fn(&str, f32)) -> Result<(), String> {
    tell("正在退出开着的 EDITH…", 0.0);
    close_running()?;
    tell("正在删除…", 0.4);
    for at in links().into_iter().flatten() {
        let _ = std::fs::remove_file(at);
    }
    clear(root)?;
    for key in [KEY, NAMED, &bell()] {
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
    }
    tell("卸载好了", 1.0);
    Ok(())
}

/// 正在跑的（就是我们自己）挪到这里，等退了再删（sweep）
fn gone(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("EDITH-gone-{}-{name}", std::process::id()))
}

/// 我们退了以后：删掉挪走的
fn sweep(root: &Path) {
    let files = FILES.iter().flat_map(|f| [gone(f), root.join(format!("{f}.gone"))]).filter(|p| p.exists());
    let mut say: Vec<String> = files.map(|p| format!("del /f /q \"{}\"", p.display())).collect();
    if say.is_empty() {
        return;
    }
    say.push(format!("rd \"{}\"", root.display()));
    let once = format!("ping -n 3 127.0.0.1 >nul & {}", say.join(" & "));
    let _ = net::command(net::system("cmd")).raw_arg(format!("/d /c \"{once} & {once}\"")).current_dir(std::env::temp_dir()).spawn();
}

struct Uninstall(PathBuf);

impl Job for Uninstall {
    fn face(&self, now: &Now) -> Face {
        let (title, text, main) = match now {
            Now::Done => ("已卸载", "EDITH 已从这台电脑移除", "完成"),
            Now::Failed(_) => ("卸载失败", "", "再试一次"),
            _ => ("卸载 EDITH", "只删程序。会话、设置和大脑都留着，装回来接着用", "卸载"),
        };
        let other = if *now == Now::Done { "" } else { "取消" };
        Face { title: title.into(), text: text.into(), main, other, risky: *now != Now::Done, ..Default::default() }
    }

    fn press(&mut self, what: Press, now: &Now) -> Do {
        if what == Press::Other || *now == Now::Done {
            return Do::Leave;
        }
        let root = self.0.clone();
        Do::Work(Box::new(move |tell: &Tell| uninstall(&root, &|what, part| tell.part(what, part))))
    }
}

// ---------------- 从命令行来 ----------------

/// 是叫来装、卸的：干完回退出码
pub fn called() -> Option<i32> {
    let mut all = std::env::args().skip(1);
    let install_it = match all.next()?.as_str() {
        "--install" => true,
        "--uninstall" => false,
        _ => return None,
    };
    let rest: Vec<String> = all.collect();
    let quiet = rest.iter().any(|a| a.eq_ignore_ascii_case("/S"));
    // /D= 后面到头都是目录，没加引号的空格也算
    let to = rest.iter().position(|a| a.to_uppercase().starts_with("/D=")).map(|i| PathBuf::from(&rest[i..].join(" ")[3..]));
    let silent = |what: &str, _: f32| println!("{what}");
    let root = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.to_path_buf())).unwrap_or_default();
    // 别占着要删的目录
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let done = match (install_it, quiet) {
        (true, true) => {
            let i = Install::new(to);
            install(&i.from, &i.to, i.desktop, &silent)
        }
        (false, true) => uninstall(&root, &silent),
        (true, false) => ended(super::run(&mut events(), "EDITH 安装程序", Install::new(to)).1),
        (false, false) => ended(super::run(&mut events(), "卸载 EDITH", Uninstall(root.clone())).1),
    };
    if !install_it {
        sweep(&root);
    }
    Some(match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    })
}

fn events() -> EventLoop<(u32, UserEvent)> {
    fonts::start();
    EventLoop::with_user_event().build().expect("event loop")
}

/// 没装完就关了窗口的，也算没成
fn ended(now: Now) -> Result<(), String> {
    match now {
        Now::Done => Ok(()),
        Now::Failed(why) => Err(why),
        _ => Err("没有装".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_folder() {
        let root = std::env::temp_dir().join(format!("edith-pick-{}", std::process::id()));
        let mut i = Install { from: root.clone(), to: root.clone(), desktop: true, have: None, size: 5 << 20 };
        i.picked(root.join("工具"));
        assert_eq!(i.to, root.join("工具").join("EDITH"));
        i.picked(root.join("edith"));
        assert_eq!(i.to, root.join("edith"));
        // 装在别的名字下的，还装在那里
        std::fs::create_dir_all(root.join("旧的")).unwrap();
        std::fs::write(root.join("旧的").join(EXE), "").unwrap();
        i.picked(root.join("旧的"));
        assert_eq!(i.to, root.join("旧的"));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(i.face(&Now::Ready).text.contains("约 5 MB"), "{}", i.face(&Now::Ready).text);
        assert!(same(Path::new("C:\\A\\EDITH\\"), Path::new("c:\\a\\edith")));
    }
}
