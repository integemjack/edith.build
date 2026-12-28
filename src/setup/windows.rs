//! Windows 上装、卸。-setup.exe（setup/）把程序解到临时目录，带着 --install 起里面这个；卸载是装好的那个带着 --uninstall。
//! 缺省只给自己装，不要管理员：在 %LOCALAPPDATA%\Programs\EDITH，以后自动更新在那里原地换（update.rs）。
//! 也能给这台电脑上所有人装：在 Program Files，要管理员——以管理员身份再起一个自己，这个窗口藏起来等它；更新是跑新的安装程序。
//! 不开窗口的：/S，装到别处：/D=目录，给谁装：/ALLUSERS、/CURRENTUSER。

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_DWORD, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::System::Threading::{GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_ProgramFiles, FOLDERID_Programs, FOLDERID_PublicDesktop, IShellLinkW, KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, GetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PWSTR};
use winit::event_loop::EventLoop;

use super::{ASKED, Do, Face, Job, Now, Press, Tell};
use crate::places::Places;
use crate::{UserEvent, fonts, net, tray, update};

/// 系统「已安装的应用」里那一条。以前是 Inno Setup 写的，名字照旧：装新的就换掉旧的，不会列出两条
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\EDITH-Desktop_is1";
const EXE: &str = "edith-desktop.exe";
/// 装的就是这几个
const FILES: [&str; 3] = [EXE, "edith.exe", "edith.version"];

// ---------------- 注册表、快捷方式 ----------------

/// 装给谁
#[derive(Clone, Copy, PartialEq, Debug)]
enum For {
    Me,
    /// 这台电脑上所有人：要管理员
    All,
}

impl For {
    fn hive(self) -> HKEY {
        if self == For::All { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER }
    }

    /// 登记的那一条里写着的
    fn written(self, name: &str) -> Option<String> {
        let mut text = vec![0u16; 1024];
        let mut size = (text.len() * 2) as u32;
        let got = unsafe { RegGetValueW(self.hive(), &HSTRING::from(KEY), &HSTRING::from(name), RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut size)) };
        got.is_ok().then(|| String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]))
    }

    /// 装着的在哪
    fn home(self) -> Option<PathBuf> {
        self.written("InstallLocation").map(|at| PathBuf::from(at.trim_end_matches('\\'))).filter(|at| at.join(EXE).exists())
    }

    /// 没挑过地方的装在哪
    fn usual(self) -> PathBuf {
        let mine = || std::env::var_os("LOCALAPPDATA").map(PathBuf::from).or_else(std::env::home_dir).unwrap_or_default().join("Programs");
        if self == For::All { folder(&FOLDERID_ProgramFiles).unwrap_or_else(|| r"C:\Program Files".into()) } else { mine() }.join("EDITH")
    }

    /// 开始菜单里的、桌面上的
    fn links(self) -> [Option<PathBuf>; 2] {
        let ids = if self == For::All { [&FOLDERID_CommonPrograms, &FOLDERID_PublicDesktop] } else { [&FOLDERID_Programs, &FOLDERID_Desktop] };
        ids.map(|id| Some(folder(id)?.join("EDITH.lnk")))
    }

    fn forget(self) {
        let _ = unsafe { RegDeleteTreeW(self.hive(), &HSTRING::from(KEY)) };
    }
}

fn write_in(hive: HKEY, key: &str, name: &str, value: &str) -> Result<(), String> {
    let text: Vec<u16> = value.encode_utf16().chain([0]).collect();
    put(hive, key, name, REG_SZ.0, text.as_ptr().cast(), text.len() * 2)
}

fn put(hive: HKEY, key: &str, name: &str, kind: u32, data: *const c_void, size: usize) -> Result<(), String> {
    let done = unsafe { RegSetKeyValueW(hive, &HSTRING::from(key), &HSTRING::from(name), kind, Some(data), size as u32) };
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
            if let Err(e) = write_in(HKEY_CURRENT_USER, key, name, value) {
                eprintln!("{e}");
            }
        }
    });
}

/// 自动更新换过了：「已安装的应用」里写的版本跟着改
pub fn updated(root: &Path, tag: &str) {
    if For::Me.home().is_some_and(|at| same(&at, root)) {
        let _ = write_in(HKEY_CURRENT_USER, KEY, "DisplayVersion", tag.trim_start_matches('v'));
    }
}

/// 在这里的是给所有人装的
pub fn for_all(root: &Path) -> bool {
    For::All.home().is_some_and(|at| same(&at, root))
}

fn same(a: &Path, b: &Path) -> bool {
    let plain = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_lowercase();
    plain(a) == plain(b)
}

/// 系统的目录在哪（桌面可能挪到了 OneDrive 里）
pub fn folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let text: PWSTR = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        path.map(PathBuf::from)
    }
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

// ---------------- 管理员 ----------------

/// 已经是管理员了，不用再问。测试的机器上总是：设了 EDITH_ASK_ADMIN 就当还不是
fn admin() -> bool {
    let mut token = HANDLE::default();
    let mut up = TOKEN_ELEVATION::default();
    let mut size = 0;
    let got = unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_ok_and(|()| {
            let got = GetTokenInformation(token, TokenElevation, Some((&raw mut up).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut size);
            let _ = CloseHandle(token);
            got.is_ok()
        })
    };
    got && up.TokenIsElevated != 0 && std::env::var_os("EDITH_ASK_ADMIN").is_none()
}

/// 以管理员身份跑（系统会来问），等它完，回它的退出码；begun：问过了、起来了。
/// 要在自己的窗口还在最前面时叫：不然系统问的那个框只在任务栏上闪
pub fn as_admin(program: &Path, args: &str, begun: impl FnOnce()) -> Result<u32, String> {
    let (verb, file, args) = (HSTRING::from("runas"), HSTRING::from(program), HSTRING::from(args));
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut ask = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            hwnd: GetForegroundWindow(),
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(args.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        if let Err(e) = ShellExecuteExW(&mut ask) {
            return Err(if e.code() == ERROR_CANCELLED.to_hresult() { "没有得到管理员的同意".into() } else { format!("起不来管理员的那一个：{}", e.message()) });
        }
        begun();
        let mut code = 1;
        WaitForSingleObject(ask.hProcess, INFINITE);
        let _ = GetExitCodeProcess(ask.hProcess, &mut code);
        let _ = CloseHandle(ask.hProcess);
        Ok(code)
    }
}

/// 管理员的那一个干完了、人点的是「开始使用」：由外面这个来开，不然开出来的也是管理员
const OPEN: u32 = 10;

/// 换管理员的来干同一件事：它自己开窗口，我们的藏起来
fn hand_over(args: &str, tell: &Tell) -> Result<u32, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    tell.part("正在退出开着的 EDITH…", 0.0);
    close_running(true, &|what, part| tell.part(what, part))?;
    tell.part("等你同意用管理员权限…", 0.0);
    match as_admin(&me, args, || tell.hide())? {
        code @ (0 | OPEN) => Ok(code),
        _ => Err("没有做完".into()),
    }
}

// ---------------- 装 ----------------

/// 开着的那个多半藏在任务栏右下角：请它自己退，草稿它会存好。正在干的活在大脑那边，不受影响。
/// 它要先问人的（终端里还有在跑的），seen：有人看着我们的窗口就等到人答了
fn close_running(seen: bool, tell: &dyn Fn(&str, f32)) -> Result<(), String> {
    // 准它到我们前面来，不然问的那个窗口只在任务栏上闪
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let mut told = false;
    let asking = || {
        if !std::mem::replace(&mut told, true) {
            tell(ASKED, 0.0);
        }
        seen
    };
    tray::leave(&Places::load(None).dir(), asking).done("EDITH 还开着，退不掉。它在问你什么的话先回答，要不就在任务栏右下角的图标上退出它，再试一次")
}

/// 要装成什么样
#[derive(Clone)]
struct Plan {
    from: PathBuf,
    to: PathBuf,
    who: For,
    desktop: bool,
    /// 自动更新来的：开着的那个等着我们装好，自己会重开，不请它退
    update: bool,
}

fn install(Plan { from, to, who, desktop, update }: &Plan, seen: bool, tell: &dyn Fn(&str, f32)) -> Result<(), String> {
    use std::io::{Read, Write};
    if !update {
        tell("正在退出开着的 EDITH…", 0.0);
        close_running(seen, tell)?;
    }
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
    let [menu, table] = who.links();
    link(&menu.ok_or("找不到开始菜单在哪")?, &exe)?;
    if let Some(at) = table.filter(|_| *desktop) {
        link(&at, &exe)?;
    }
    tell("正在登记…", 0.97);
    let quoted = format!("\"{}\" --uninstall", exe.display());
    // 这次换了地方装：原来那里的收走
    let before = who.home().filter(|at| !same(at, to) && !same(at, from));
    who.forget();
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
        write_in(who.hive(), KEY, name, value)?;
    }
    for (name, value) in [("NoModify", 1), ("NoRepair", 1), ("EstimatedSize", (size / 1024) as u32)] {
        put(who.hive(), KEY, name, REG_DWORD.0, (&raw const value).cast(), 4)?;
    }
    if let Some(Err(e)) = before.map(|at| clear(&at)) {
        eprintln!("原来装的那份没删干净：{e}");
    }
    tell("装好了", 1.0);
    Ok(())
}

/// 给所有人装好以后：自己原来只给自己装的那份收走，不然开始菜单里有两个。要由人自己的那个来做，管理员可能是另一个账号
fn drop_mine(to: &Path) {
    let Some(at) = For::Me.home() else { return };
    if !same(&at, to)
        && let Err(e) = clear(&at)
    {
        eprintln!("原来装的那份没删干净：{e}");
    }
    for at in For::Me.links().into_iter().flatten() {
        let _ = std::fs::remove_file(at);
    }
    For::Me.forget();
}

struct Install {
    plan: Plan,
    /// 我就是管理员的那一个：来了直接装
    helper: bool,
    /// 点了「开始使用」
    open: bool,
    size: u64,
}

impl Install {
    fn new(to: Option<PathBuf>, who: Option<For>, has: impl Fn(&str) -> bool) -> Install {
        let from = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.to_path_buf())).unwrap_or_default();
        // 装过的还照原来的装：只给自己装过的在前
        let old = [For::Me, For::All].into_iter().find(|w| w.home().is_some_and(|at| to.as_ref().is_none_or(|to| same(&at, to))));
        let who = who.or(old).or([For::Me, For::All].into_iter().find(|w| w.home().is_some())).unwrap_or(For::Me);
        // 上次没要桌面图标的，这次也不要；管理员的那一个照外面那个勾的
        let desktop = !has("/NODESKTOP") && (has("/ADMIN") && !has("/UPDATE") || who.home().is_none() || who.links()[1].as_ref().is_some_and(|l| l.exists()));
        let size = FILES.iter().map(|f| std::fs::metadata(from.join(f)).map_or(0, |m| m.len())).sum();
        let to = to.or(who.home()).unwrap_or_else(|| who.usual());
        Install { plan: Plan { from, to, who, desktop, update: has("/UPDATE") }, helper: has("/ADMIN"), open: false, size }
    }

    /// 装给别人：没挑过地方的，地方跟着换
    fn give(&mut self, who: For) {
        let at = |w: For| w.home().unwrap_or_else(|| w.usual());
        if same(&self.plan.to, &at(self.plan.who)) {
            self.plan.to = at(who);
        }
        self.plan.who = who;
    }

    /// 要另起一个管理员的来装
    fn outside(&self) -> bool {
        self.plan.who == For::All && !self.helper && !admin()
    }

    /// 给它的话：同样的事
    fn words(&self, quiet: bool) -> String {
        let Plan { to, desktop, update, .. } = &self.plan;
        let mark = |on: bool, word: &'static str| if on { word } else { "" };
        format!("--install /ADMIN /ALLUSERS{}{}{} \"/D={}\"", mark(quiet, " /S"), mark(!desktop, " /NODESKTOP"), mark(*update, " /UPDATE"), to.display())
    }

    fn silent(&self) -> Result<(), String> {
        if self.outside() {
            let me = std::env::current_exe().map_err(|e| e.to_string())?;
            match as_admin(&me, &self.words(true), || ())? {
                0 => {}
                code => return Err(format!("没装成（{code}）")),
            }
        } else {
            install(&self.plan, false, &|what, _| println!("{what}"))?;
        }
        if self.plan.who == For::All && !self.helper {
            drop_mine(&self.plan.to);
        }
        Ok(())
    }
}

/// 打开装好的
fn launch(at: &Path) {
    let mut c = net::command(at.join(EXE));
    // 系统给下载来的安装程序挂的兼容设置会传给它起的程序：不带过去。也别占着临时目录
    c.env_remove("__COMPAT_LAYER").current_dir(std::env::home_dir().unwrap_or_else(|| at.into()));
    if let Err(e) = c.spawn() {
        eprintln!("打不开：{e}");
    }
}

impl Job for Install {
    fn face(&self, now: &Now) -> Face {
        let Plan { to, who, desktop, .. } = &self.plan;
        let mine = update::version();
        let size = format!("约 {} MB", self.size.div_ceil(1 << 20));
        let have = who.home().and_then(|_| who.written("DisplayVersion"));
        let whom = if *who == For::All { " · 给所有人装，系统会问管理员" } else { "" };
        let text = match (&have, now) {
            (_, Now::Done) => format!("已安装到 {}", to.display()),
            (Some(have), _) if have == mine => format!("再装一遍 {mine} · {size}{whom}"),
            (Some(have), _) if net::older(&format!("v{have}"), &format!("v{mine}")) => format!("将从 {have} 升级到 {mine} · {size}{whom}"),
            (Some(have), _) => format!("现在装的是更新的 {have}，会换回 {mine}"),
            (None, _) => format!("版本 {mine} · {size}{}", if whom.is_empty() { " · 只为你安装，不需要管理员" } else { whom }),
        };
        let (title, main, note) = match now {
            Now::Done => ("安装完成", "开始使用", "开始菜单里也有了"),
            Now::Failed(_) => ("安装失败", "再试一次", ""),
            _ => ("EDITH", "立即安装", ""),
        };
        let other = match now {
            Now::Failed(_) if *who == For::All && !self.helper => "只给自己装",
            Now::Failed(_) => "换个地方装",
            _ => "",
        };
        let mut ticks = vec![("在桌面上放图标", *desktop, Press::Tick)];
        // 已经给所有人装着的就升级那一份，不在两处各装一份
        if For::All.home().is_none() {
            ticks.push(("给这台电脑上所有人装", *who == For::All, Press::All));
        }
        Face { title: title.into(), text, main, other, risky: false, place: Some((to.display().to_string(), ticks)), note }
    }

    fn eager(&self) -> bool {
        self.helper
    }

    fn press(&mut self, what: Press, now: &Now) -> Do {
        match what {
            Press::Tick => self.plan.desktop = !self.plan.desktop,
            Press::All => self.give(if self.plan.who == For::All { For::Me } else { For::All }),
            Press::Other if self.plan.who == For::All && !self.helper => {
                self.give(For::Me);
                return self.press(Press::Main, now);
            }
            Press::Change | Press::Other => {
                let near = self.plan.to.ancestors().find(|p| p.is_dir()).unwrap_or(&self.plan.to);
                return Do::Pick(near.into());
            }
            _ if *now == Now::Done => {
                self.open = true;
                return Do::Leave;
            }
            _ if self.outside() => {
                let (words, to) = (self.words(false), self.plan.to.clone());
                return Do::Work(Box::new(move |tell: &Tell| {
                    let code = hand_over(&words, tell)?;
                    drop_mine(&to);
                    if code == OPEN {
                        launch(&to);
                    }
                    Ok(())
                }));
            }
            _ => {
                let (plan, mine) = (self.plan.clone(), !self.helper);
                return Do::Work(Box::new(move |tell: &Tell| {
                    install(&plan, true, &|what, part| tell.part(what, part))?;
                    if plan.who == For::All && mine {
                        drop_mine(&plan.to);
                    }
                    Ok(())
                }));
            }
        }
        Do::Nothing
    }

    /// 选的是个别的目录：在里面建一个 EDITH
    fn picked(&mut self, dir: PathBuf) {
        self.plan.to = if dir.join(EXE).exists() || dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("EDITH")) { dir } else { dir.join("EDITH") };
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
            _ if ours(&name) => update::patient(|| std::fs::remove_file(e.path()).or_else(|_| std::fs::rename(e.path(), gone(&name)).or_else(|_| std::fs::rename(e.path(), root.join(format!("{name}.gone")))))),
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

fn uninstall(root: &Path, who: For, seen: bool, tell: &dyn Fn(&str, f32)) -> Result<(), String> {
    tell("正在退出开着的 EDITH…", 0.0);
    close_running(seen, tell)?;
    tell("正在删除…", 0.4);
    for at in who.links().into_iter().flatten() {
        let _ = std::fs::remove_file(at);
    }
    clear(root)?;
    who.forget();
    for key in [NAMED, &bell()] {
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

struct Uninstall {
    root: PathBuf,
    who: For,
    /// 我就是管理员的那一个：来了直接卸
    helper: bool,
}

impl Job for Uninstall {
    fn face(&self, now: &Now) -> Face {
        let (title, text, main) = match now {
            Now::Done => ("已卸载", "EDITH 已从这台电脑移除", "完成"),
            Now::Failed(_) => ("卸载失败", "", "再试一次"),
            _ if self.who == For::All => ("卸载 EDITH", "给这台电脑上所有人装的，系统会问管理员。只删程序，会话、设置和大脑都留着", "卸载"),
            _ => ("卸载 EDITH", "只删程序。会话、设置和大脑都留着，装回来接着用", "卸载"),
        };
        let other = if *now == Now::Done { "" } else { "取消" };
        Face { title: title.into(), text: text.into(), main, other, risky: *now != Now::Done, ..Default::default() }
    }

    fn eager(&self) -> bool {
        self.helper
    }

    fn press(&mut self, what: Press, now: &Now) -> Do {
        if what == Press::Other || *now == Now::Done {
            return Do::Leave;
        }
        if self.who == For::All && !self.helper && !admin() {
            return Do::Work(Box::new(|tell: &Tell| hand_over("--uninstall /ADMIN", tell).map(drop)));
        }
        let (root, who) = (self.root.clone(), self.who);
        Do::Work(Box::new(move |tell: &Tell| uninstall(&root, who, true, &|what, part| tell.part(what, part))))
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
    let has = |word: &str| rest.iter().any(|a| a.eq_ignore_ascii_case(word));
    let quiet = has("/S");
    // /D= 后面到头都是目录，没加引号的空格也算
    let to = rest.iter().position(|a| a.to_uppercase().starts_with("/D=")).map(|i| PathBuf::from(&rest[i..].join(" ")[3..]));
    let whose = [("/ALLUSERS", For::All), ("/CURRENTUSER", For::Me)].into_iter().find(|(word, _)| has(word)).map(|w| w.1);
    let root = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.to_path_buf())).unwrap_or_default();
    // 别占着要删的目录
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let mut code = 0;
    let done = if install_it {
        let i = Install::new(to, whose, has);
        if quiet {
            i.silent()
        } else {
            let (i, now) = super::run(&mut events(), "EDITH 安装程序", i);
            match i.open {
                true if i.helper => code = OPEN as i32,
                true => launch(&i.plan.to),
                false => {}
            }
            ended(now)
        }
    } else {
        let who = if for_all(&root) { For::All } else { For::Me };
        if !quiet {
            ended(super::run(&mut events(), "卸载 EDITH", Uninstall { root: root.clone(), who, helper: has("/ADMIN") }).1)
        } else if who == For::All && !has("/ADMIN") && !admin() {
            let me = root.join(EXE);
            as_admin(&me, "--uninstall /S /ADMIN", || ()).and_then(|code| if code == 0 { Ok(()) } else { Err(format!("没卸成（{code}）")) })
        } else {
            uninstall(&root, who, false, &|what, _| println!("{what}"))
        }
    };
    if !install_it {
        sweep(&root);
    }
    Some(match done {
        Ok(()) => code,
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
        let plan = Plan { from: root.clone(), to: root.clone(), who: For::Me, desktop: true, update: false };
        let mut i = Install { plan, helper: false, open: false, size: 5 << 20 };
        i.picked(root.join("工具"));
        assert_eq!(i.plan.to, root.join("工具").join("EDITH"));
        i.picked(root.join("edith"));
        assert_eq!(i.plan.to, root.join("edith"));
        // 装在别的名字下的，还装在那里
        std::fs::create_dir_all(root.join("旧的")).unwrap();
        std::fs::write(root.join("旧的").join(EXE), "").unwrap();
        i.picked(root.join("旧的"));
        assert_eq!(i.plan.to, root.join("旧的"));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(i.face(&Now::Ready).text.contains("约 5 MB"), "{}", i.face(&Now::Ready).text);
        // 没挑过地方的，装给谁变了地方跟着变；挑过的不动
        let at = i.plan.to.clone();
        i.give(For::All);
        assert_eq!((i.plan.who, &i.plan.to), (For::All, &at));
        i.plan = Plan { to: For::Me.usual(), who: For::Me, ..i.plan };
        i.give(For::All);
        assert!(i.plan.to.ends_with("EDITH") && i.plan.to != For::Me.usual(), "{:?}", i.plan.to);
        i.plan.desktop = false;
        assert_eq!(i.words(true), format!("--install /ADMIN /ALLUSERS /S /NODESKTOP \"/D={}\"", i.plan.to.display()));
        assert!(same(Path::new("C:\\A\\EDITH\\"), Path::new("c:\\a\\edith")));
    }
}
