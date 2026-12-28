//! 登录 shell 里的 PATH。从访达、桌面图标打开的程序没有终端里的那些（brew、cargo、nvm），大脑跑命令会找不到。
//!
//! 问一次要把 shell 的启动脚本跑完，几百毫秒，装了 oh-my-zsh 的更久，每次连接都等它，开窗口、换目录就都慢了。
//! 所以问来的记在这台的 login-path 里：启动脚本没动过就先用着，开起来几秒后在后台再问一次，留给下回。
//! 没记着的（头一回、启动脚本改了）马上在后台问，之后的连接就有了。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

/// 问来的，和问的时候启动脚本的样子
static KNOWN: Mutex<Option<(String, String)>> = Mutex::new(None);
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// 问来放在 $p。写进文件，不接它的输出：启动脚本里放了后台程序的，会一直占着输出。最多等 5 秒，问不来就是空的
const ASK: &str = r#"p=; f="$(mktemp)" && {
{ EDITH_TO="$f" DISABLE_AUTO_UPDATE=true "${SHELL:-/bin/sh}" -ilc 'printf "%s\n" "$PATH" > "$EDITH_TO"'; [ -s "$f" ] || echo > "$f"; } </dev/null >/dev/null 2>&1 &
n=0; while [ ! -s "$f" ] && [ $n -lt 100 ]; do sleep 0.05; n=$((n+1)); done
p="$(head -n 1 "$f")"; rm -f "$f"; }
"#;

/// 从终端里开的已经有了；Windows 上本来就是全的
fn has() -> bool {
    !cfg!(unix) || std::env::var_os("TERM").is_some()
}

/// 开起来时：记着的能用就用上
pub fn ready(dir: &Path) {
    if has() {
        return;
    }
    let (file, now) = (FILE.get_or_init(|| dir.join("login-path")).clone(), marks());
    let known = std::fs::read_to_string(&file).ok().and_then(|t| recall(&t, &now));
    let wait = Duration::from_secs(if known.is_some() { 5 } else { 0 });
    *KNOWN.lock().unwrap() = known.map(|path| (now, path));
    learn(file, wait);
}

fn learn(file: PathBuf, wait: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        let marks = marks(); // 问之前的：问的时候改了，下回就重新问
        if let Some(path) = ask(&mut Command::new("/bin/sh")) {
            let _ = std::fs::write(&file, format!("{marks}\n{path}\n"));
            *KNOWN.lock().unwrap() = Some((marks, path));
        }
    });
}

/// 带着登录 shell 的 PATH 起它：怎么起、另外给的环境变量
pub fn wrap(program: String, args: Vec<String>) -> (String, Vec<String>, Vec<(String, String)>) {
    if has() {
        return (program, args, Vec::new());
    }
    let mut known = KNOWN.lock().unwrap();
    // 开着的时候改过启动脚本：重新问
    if known.take_if(|(then, _)| *then != marks()).is_some()
        && let Some(file) = FILE.get()
    {
        learn(file.clone(), Duration::ZERO);
    }
    if let Some((_, path)) = &*known {
        return (program, args, vec![("PATH".into(), path.clone())]);
    }
    drop(known);
    // 还不知道：在子进程里问完再起，不挡界面
    let script = format!("{ASK}[ -n \"$p\" ] && PATH=\"$p\" && export PATH\nexec \"$0\" \"$@\"");
    ("/bin/sh".into(), ["-c".into(), script, program].into_iter().chain(args).collect(), Vec::new())
}

fn ask(sh: &mut Command) -> Option<String> {
    sh.arg("-c").arg(format!("{ASK}printf %s \"$p\"")).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let out = crate::net::spawn(sh).ok()?.wait_with_output().ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    path.contains('/').then_some(path)
}

/// 记着的：启动脚本还是那时候的样子才算
fn recall(text: &str, now: &str) -> Option<String> {
    let mut lines = text.lines();
    (lines.next()? == now).then(|| lines.next().map(str::to_string))?.filter(|p| p.contains('/'))
}

/// 会改 PATH 的那些文件现在的样子
fn marks() -> String {
    let home = std::env::home_dir().unwrap_or_default();
    let zdot = std::env::var_os("ZDOTDIR").map_or_else(|| home.clone(), PathBuf::from);
    let own = [".profile", ".bash_profile", ".bash_login", ".bashrc", ".config/fish/config.fish", ".config/fish/conf.d", ".config/fish/fish_variables", ".nvm/alias/default"];
    let all = [".zshenv", ".zprofile", ".zshrc", ".zlogin"].iter().map(|f| zdot.join(f)).chain(own.iter().map(|f| home.join(f)));
    let etc = ["paths", "paths.d", "profile", "profile.d", "bash.bashrc", "bashrc", "zshenv", "zprofile", "zshrc", "zsh/zshenv", "zsh/zprofile", "zsh/zshrc", "environment"];
    let mark = |p: PathBuf| {
        let Ok(m) = std::fs::metadata(p) else { return "-".into() };
        let at = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
        format!("{}.{}", at.as_millis(), m.len())
    };
    let seen: Vec<String> = all.chain(etc.iter().map(|f| Path::new("/etc").join(f))).map(mark).collect();
    format!("{} {}", std::env::var("SHELL").unwrap_or_default(), seen.join(" "))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn shell(name: &str, body: &str) -> PathBuf {
        let file = std::env::temp_dir().join(format!("edith-shell-{}-{name}", std::process::id()));
        std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        file
    }

    fn asked(shell: &Path) -> (Option<String>, Duration) {
        let at = std::time::Instant::now();
        let got = ask(Command::new("/bin/sh").env("SHELL", shell));
        let _ = std::fs::remove_file(shell);
        (got, at.elapsed())
    }

    /// 启动脚本里放了后台程序，占着输出不放：照样马上问得到，它打的别的东西也混不进来
    #[test]
    fn background_programs_do_not_hold_it() {
        let (got, took) = asked(&shell("busy", "sleep 20 &\necho 欢迎回来\nPATH=/opt/了不起/bin:/usr/bin:/bin\nexport PATH\nshift\neval \"$1\""));
        assert_eq!(got.as_deref(), Some("/opt/了不起/bin:/usr/bin:/bin"));
        assert!(took < Duration::from_secs(4), "{took:?}");
    }

    /// 问不出来的（nologin、不认这几个参数的）：马上算了，不是等到点
    #[test]
    fn gives_up_when_the_shell_cannot() {
        let (got, took) = asked(&shell("none", "exit 1"));
        assert_eq!(got, None);
        assert!(took < Duration::from_secs(4), "{took:?}");
    }

    #[test]
    fn forgets_when_the_startup_files_change() {
        assert_eq!(recall("a b\n/usr/bin:/bin\n", "a b").as_deref(), Some("/usr/bin:/bin"));
        assert_eq!(recall("a b\n/usr/bin:/bin\n", "a c"), None);
        assert_eq!(recall("a b\n\n", "a b"), None);
        assert_eq!(recall("", ""), None);
    }
}
