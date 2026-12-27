//! 说过话的会话，输入框下面那个目录：点开能在访达 / 资源管理器里打开、复制地址、给这段会话另外加一个目录、在系统的终端里打开。
//! 换目录是没说过话的才有（menus.rs 的 dir_choices）。

use std::process::Command;

use crate::icon::Icon;
use crate::machines::After;
use crate::places::{Place, titles};
use crate::{Choice, HEAD, Post, State, UserEvent};

const OPEN: &str = "open";
const COPY: &str = "copy";
const ADD: &str = "add";
const TERMINAL: &str = "terminal";

/// 菜单里这一项的图标
pub fn sign(value: &str) -> Icon {
    match value {
        COPY => Icon::Link,
        ADD => Icon::Plus,
        TERMINAL => Icon::Terminal,
        _ => Icon::Folder,
    }
}

impl State {
    /// 目录的菜单里有什么：另外加过的列在「添加新目录」下面，那边的 edith 还不会加的没有这一项
    pub fn here_choices(&self) -> (Vec<Choice>, usize) {
        let one = |value: &str, label: &str| (value.to_string(), label.to_string(), String::new());
        let line = || one(HEAD, "");
        let mut all = vec![one(OPEN, "打开目录"), line(), one(COPY, "复制目录地址")];
        if let Some(dirs) = self.brain.dirs() {
            all.push(one(ADD, "添加新目录"));
            let dirs: Vec<Place> = dirs.iter().map(|dir| self.beside(dir)).collect();
            if !dirs.is_empty() {
                all.push(one(HEAD, "这段会话另外加的"));
            }
            all.extend(dirs.iter().zip(titles(&dirs)).map(|(p, title)| (p.dir.clone(), title, p.brief(46))));
        }
        all.extend([line(), one(TERMINAL, "打开系统终端")]);
        (all, usize::MAX)
    }

    /// 同一台机器上的另一个目录
    fn beside(&self, dir: &str) -> Place {
        Place { host: self.place.as_ref().and_then(|p| p.host.clone()), dir: dir.into() }
    }

    pub fn choose_here(&mut self, value: &str) -> After {
        let Some(place) = self.place.clone() else { return After::Nothing };
        match value {
            OPEN => self.open_dir(&place),
            COPY => self.copy(place.dir),
            ADD => match (&place.host, self.brain.current().map(str::to_string)) {
                (Some(host), Some(id)) => {
                    // 多半在旁边：从上一层找起
                    let above = place.dir.trim_end_matches(['/', '\\']).rsplit_once(['/', '\\']).map(|d| d.0).filter(|d| !d.is_empty());
                    self.open_folders(host, above.unwrap_or(&place.dir));
                    if let Some(f) = self.folders() {
                        f.adds = Some(id);
                    }
                }
                (None, Some(id)) => return After::Add(id),
                _ => {}
            },
            TERMINAL => {
                if let Err(why) = terminal(&place) {
                    self.say(why);
                }
            }
            dir => self.open_dir(&self.beside(dir)),
        }
        After::Nothing
    }

    /// 在访达 / 资源管理器里打开；别的机器上的，工作目录开右边的文件卡片，别的复制地址
    fn open_dir(&mut self, place: &Place) {
        match &place.host {
            None if !std::path::Path::new(&place.dir).is_dir() => self.say(format!("目录找不到了：{}", place.dir)),
            None => crate::open_with_system(&place.dir),
            Some(_) if self.place.as_ref() == Some(place) && self.brain.manage => self.show_card(crate::cards::Card::Files),
            Some(host) => {
                let said = format!("目录在 {} 上，地址已复制", crate::machines::title(host));
                self.copy(place.dir.clone());
                self.say(said);
            }
        }
    }

    /// 系统的选目录窗口，选好了加给这段会话
    pub fn pick_more(&self, id: String, proxy: &Post) {
        let mut dialog = rfd::AsyncFileDialog::new().set_title("给这段会话添加一个目录").set_parent(&*self.window);
        if let Some(above) = self.place.as_ref().and_then(|p| std::path::Path::new(&p.dir).parent()) {
            dialog = dialog.set_directory(above);
        }
        let (picked, proxy) = (dialog.pick_folder(), proxy.clone());
        std::thread::spawn(move || {
            if let Some(dir) = pollster::block_on(picked) {
                let _ = proxy.send_event(UserEvent::Also(id, dir.path().to_string_lossy().into_owned()));
            }
        });
    }
}

/// 在系统自己的终端里打开：本机的进到目录里，别的机器上的 ssh 过去
fn terminal(place: &Place) -> Result<(), String> {
    let far = crate::term::far_shell(place);
    if far.is_none() && !std::path::Path::new(&place.dir).is_dir() {
        return Err(format!("目录找不到了：{}", place.dir));
    }
    // 测试用：换个程序开（EDITH_OPEN）
    let given = std::env::var("EDITH_OPEN").unwrap_or_default();
    if !given.is_empty() {
        let mut c = Command::new(given);
        c.arg("terminal").args(far.map_or(vec![place.dir.clone()], |(program, args)| [vec![program], args].concat()));
        crate::launch(c, "终端");
        return Ok(());
    }
    start(place, far)
}

#[cfg(target_os = "macos")]
fn start(place: &Place, far: Option<(String, Vec<String>)>) -> Result<(), String> {
    let what = match far {
        None => place.dir.clone(),
        // 「终端」只认文件：写一个连过去的，它一跑就把自己删掉
        Some((program, args)) => {
            use std::os::unix::fs::PermissionsExt;
            let file = std::env::temp_dir().join(format!("edith-{}.command", crate::proto::new_id()));
            std::fs::write(&file, script(&program, &args)).and_then(|()| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700))).map_err(|e| format!("打不开终端：{e}"))?;
            file.to_string_lossy().into_owned()
        }
    };
    let mut c = Command::new("open");
    c.args(["-a", "Terminal"]).arg(what);
    crate::launch(c, "终端");
    Ok(())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn script(program: &str, args: &[String]) -> String {
    let words: Vec<String> = [program].into_iter().chain(args.iter().map(String::as_str)).map(|w| format!("'{}'", w.replace('\'', r"'\''"))).collect();
    format!("#!/bin/sh\nrm -f \"$0\"\nclear\nexec {}\n", words.join(" "))
}

/// 直接开一个新的控制台：用户在 Windows 里把默认终端设成哪个就是哪个
#[cfg(windows)]
fn start(place: &Place, far: Option<(String, Vec<String>)>) -> Result<(), String> {
    let home = std::env::home_dir().unwrap_or_default().to_string_lossy().into_owned();
    match far {
        Some((program, args)) => shell(&program, &args.iter().map(|w| word(w)).collect::<Vec<_>>().join(" "), &home),
        None => shell("powershell.exe", "", &place.dir),
    }
    Ok(())
}

/// 像双击那样打开：目录、文件、网址，或者带着参数起一个程序。
/// 以前用 rundll32 url.dll,FileProtocolHandler：它不认系统语言以外的字，英文系统上中文名的目录、文件悄悄打不开。
/// 另起一个线程：系统可能要去问扩展、网上的盘，不能卡着窗口
#[cfg(windows)]
pub fn shell(what: &str, args: &str, dir: &str) {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::{
        Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    };
    use windows_core::{HSTRING, PCWSTR};
    let (what, args, dir) = (HSTRING::from(what), HSTRING::from(args), HSTRING::from(dir));
    let given = |w: &HSTRING| if w.is_empty() { PCWSTR::null() } else { PCWSTR(w.as_ptr()) };
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpFile: given(&what),
            lpParameters: given(&args),
            lpDirectory: given(&dir),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        if let Err(e) = ShellExecuteExW(&mut info) {
            eprintln!("打不开 {what}：{}", e.message());
        }
        CoUninitialize();
    });
}

/// Windows 的命令行里的一个词
#[cfg_attr(not(windows), allow(dead_code))]
fn word(w: &str) -> String {
    if !w.is_empty() && !w.contains([' ', '\t', '"']) {
        return w.to_string();
    }
    let (mut out, mut slashes) = (String::from("\""), 0);
    for c in w.chars() {
        match c {
            '\\' => slashes += 1,
            // 引号前面的反斜杠要成双，引号自己再加一个
            '"' => out.push_str(&"\\".repeat(slashes + 1)),
            _ => {}
        }
        slashes = if c == '\\' { slashes } else { 0 };
        out.push(c);
    }
    out.push_str(&"\\".repeat(slashes));
    out.push('"');
    out
}

/// Linux 上的终端：叫什么、在哪个目录里开怎么说（空的照我们给的当前目录）、后面跟命令时前面写什么
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
const TERMINALS: [(&str, &str, &str); 15] = [
    ("xdg-terminal-exec", "", ""),
    ("x-terminal-emulator", "", "-e"),
    ("ptyxis", "--working-directory=", "--"),
    ("kgx", "--working-directory=", "--"),
    ("gnome-terminal", "--working-directory=", "--"),
    ("konsole", "--workdir=", "-e"),
    ("xfce4-terminal", "--working-directory=", "-x"),
    ("mate-terminal", "--working-directory=", "-x"),
    ("deepin-terminal", "--work-directory=", "-e"),
    ("lxterminal", "--working-directory=", "-e"),
    ("alacritty", "", "-e"),
    ("kitty", "", ""),
    ("foot", "", ""),
    ("wezterm", "", "-e"),
    ("xterm", "", "-e"),
];

/// 用哪个终端、怎么起它。desktop：现在的桌面（XDG_CURRENT_DESKTOP），KDE 上先用它自己的
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn pick(desktop: &str, has: impl Fn(&str) -> bool, dir: Option<&str>, run: &[String]) -> Option<(String, Vec<String>)> {
    let own = TERMINALS.iter().filter(|t| t.0 == "konsole" && desktop.contains("KDE"));
    let (name, at, before) = own.chain(&TERMINALS).find(|t| has(t.0))?;
    let mut args: Vec<String> = dir.filter(|_| !at.is_empty()).map(|dir| format!("{at}{dir}")).into_iter().collect();
    if *name == "ptyxis" {
        args.insert(0, "--new-window".into());
    }
    if !run.is_empty() {
        args.extend([*before].into_iter().filter(|b| !b.is_empty()).map(str::to_string));
        args.extend(run.iter().cloned());
    }
    Some((name.to_string(), args))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn start(place: &Place, far: Option<(String, Vec<String>)>) -> Result<(), String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let has = |name: &str| std::env::split_paths(&path).any(|dir| dir.join(name).is_file());
    let dir = far.is_none().then_some(place.dir.as_str());
    let run = far.map(|(program, args)| [vec![program], args].concat()).unwrap_or_default();
    let (program, args) = pick(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(), has, dir, &run).ok_or("这台上没找到终端程序")?;
    let mut c = Command::new(program);
    c.args(args);
    if let Some(dir) = dir {
        c.current_dir(dir);
    }
    crate::launch(c, "终端");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_whatever_terminal_there_is() {
        let go = |desktop: &str, all: &[&str], dir: Option<&str>, run: &[&str]| {
            let run: Vec<String> = run.iter().map(|s| s.to_string()).collect();
            pick(desktop, |name| all.contains(&name), dir, &run).map(|(name, args)| format!("{name} {}", args.join(" ")))
        };
        assert_eq!(go("ubuntu:GNOME", &["gnome-terminal", "konsole"], Some("/a b"), &[]).unwrap(), "gnome-terminal --working-directory=/a b");
        assert_eq!(go("KDE", &["x-terminal-emulator", "konsole"], Some("/a"), &[]).unwrap(), "konsole --workdir=/a");
        assert_eq!(go("GNOME", &["ptyxis"], Some("/a"), &[]).unwrap(), "ptyxis --new-window --working-directory=/a");
        assert_eq!(go("", &["xterm"], None, &["ssh", "-t", "h"]).unwrap(), "xterm -e ssh -t h");
        assert_eq!(go("", &["kitty"], None, &["ssh", "h"]).unwrap(), "kitty ssh h");
        assert_eq!(go("", &[], Some("/a"), &[]), None);
    }

    #[test]
    fn quotes_for_both_shells() {
        assert_eq!(script("ssh", &["-t".into(), "cd 'a b'; ls".into()]), "#!/bin/sh\nrm -f \"$0\"\nclear\nexec 'ssh' '-t' 'cd '\\''a b'\\''; ls'\n");
        assert_eq!([word("-t"), word("a b"), word(r#"say "hi""#), word(r"c:\a b\"), word("")], ["-t", r#""a b""#, r#""say \"hi\"""#, r#""c:\a b\\""#, r#""""#]);
    }
}
