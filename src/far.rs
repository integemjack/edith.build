//! 远程那台的登录 shell 是哪种，照它的写法拼命令。Linux、macOS 是 sh 那一类；Windows 的 SSH 默认进 cmd，也能设成 PowerShell、bash。
//! 头一次碰到的先当成 sh，那边不认就换 PowerShell 再说一次（install::there），问清是哪种记在 machines.rs，以后直接照它来。

use base64::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shell {
    /// sh 那一类；还不知道的也先当成它
    #[default]
    Sh,
    Cmd,
    PowerShell,
    /// Windows 上换成了 bash：平常的命令照 sh 写，装东西还是用 PowerShell
    Bash,
}

/// 同一件事的两种写法
pub struct Script<'a> {
    /// 整个放在单引号里：里面不能有单引号
    pub sh: &'a str,
    pub windows: &'a str,
}

/// 进得去就行
pub const HELLO: Script = Script { sh: "echo EDITH-SETUP installed ok", windows: r#"Say "installed ok""# };

/// sh 脚本的开头：装了 Git 的 Windows 上也有个 sh，那台还是要照 Windows 的来
/// （uname 是 MINGW64_NT-10.0 这样的）。先换一行：cmd 只看第一行，不会拿后面的 | > 去拆
const ODD: &str = "\ncase $(uname -s) in *_NT*) echo EDITH-SETUP shell windows; exit 0;; esac\n";
/// 上面那句报的：sh 跑得起来，却是 Windows
pub const WINDOWS: &str = "windows";

/// PowerShell 脚本的开头：说的话是 UTF-8；顺便报默认的 shell 是哪个
const HEAD: &str = r#"$ProgressPreference='SilentlyContinue'; $OutputEncoding=[Console]::OutputEncoding=New-Object Text.UTF8Encoding $false
function Say($m) { "EDITH-SETUP $m" }
function Fail($m) { Say "fail $m"; exit 1 }
function Hear {
  $h = [Console].Assembly.GetType('Microsoft.Win32.Win32Native').GetMethod('GetStdHandle', [Reflection.BindingFlags]40).Invoke($null, @(-10))
  $h = New-Object Microsoft.Win32.SafeHandles.SafeFileHandle $h, $false
  foreach ($a in $true, $false) { try { return New-Object IO.StreamReader (New-Object IO.FileStream $h, 'Read', 4096, $a), (New-Object Text.UTF8Encoding $false) } catch { } }
}
Say ("shell " + [IO.Path]::GetFileNameWithoutExtension([string](Get-ItemProperty 'HKLM:\SOFTWARE\OpenSSH' -ErrorAction SilentlyContinue).DefaultShell))
"#;

impl Shell {
    pub fn plain(&self) -> bool {
        *self == Shell::Sh
    }

    pub fn windows(self) -> bool {
        self != Shell::Sh
    }

    /// 那台报的默认 shell（空的是没改过：cmd）
    pub fn told(name: &str) -> Shell {
        match name.to_lowercase().as_str() {
            "powershell" | "pwsh" => Shell::PowerShell,
            "bash" | "sh" | "zsh" => Shell::Bash,
            _ => Shell::Cmd,
        }
    }

    /// 跑一段脚本
    pub fn run(self, script: &Script) -> String {
        if self.windows() { powershell(&format!("{HEAD}{}", script.windows)) } else { format!("sh -c '{ODD}{}'", script.sh) }
    }

    /// 跑那台的 edith。没装的都说一句 not found、退出码 127
    pub fn edith(self, home: Option<&str>, program: Option<&str>, args: &[&str]) -> String {
        let words = |quote: fn(&str) -> String, end: &str| args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ") + end;
        match self {
            Shell::Sh | Shell::Bash => {
                let home = home.map(|h| format!("EDITH_HOME={} ", crate::quoted(h))).unwrap_or_default();
                format!("{home}exec {} {}", crate::quoted(program.unwrap_or("~/.edith/bin/edith")), words(crate::quoted, ""))
            }
            Shell::Cmd => {
                let home = home.map(|h| format!("set \"EDITH_HOME={}\"&& ", cmd(h).trim_matches('"'))).unwrap_or_default();
                let program = cmd(program.unwrap_or(r"~\.edith\bin\edith.exe"));
                format!("{home}if exist {program} ({program} {}) else (echo edith: not found 1>&2& exit 127)", words(cmd, ""))
            }
            Shell::PowerShell => {
                let home = home.map(|h| format!("$env:EDITH_HOME={}; ", ps(h))).unwrap_or_default();
                let program = ps(program.unwrap_or(r"~\.edith\bin\edith.exe"));
                format!("{home}$e={program}; if (Test-Path -LiteralPath $e) {{ & $e {}; exit $LASTEXITCODE }} else {{ [Console]::Error.WriteLine('edith: not found'); exit 127 }}", words(ps, ""))
            }
        }
    }

    /// 开一个终端，停在 dir 里
    pub fn terminal(self, dir: &str) -> String {
        if matches!(self, Shell::Cmd | Shell::PowerShell) {
            let go = format!("try {{ Set-Location -LiteralPath {} -ErrorAction Stop }} catch {{ '工作目录找不到了，现在在家目录' }}", ps(dir));
            return format!("powershell -NoLogo -NoExit -EncodedCommand {}", encoded(&go));
        }
        let go = |shell: &str| format!("cd {} 2>/dev/null || echo 工作目录找不到了，现在在家目录; exec {shell} -l", crate::quoted(dir));
        // 带终端时 Windows 的 sshd 不给整句加引号，bash 只拿得到头一个词：做成一个词，里面没有空格和引号
        if self == Shell::Bash { format!("source${{IFS}}<(base64${{IFS}}-d<<<{})", BASE64_STANDARD.encode(go("bash"))) } else { go("\"${SHELL:-/bin/sh}\"") }
    }
}

/// 从哪个 shell 里都能起的一句 PowerShell：脚本编成一串字母，不用管各家的引号
pub fn powershell(script: &str) -> String {
    format!("powershell -NoProfile -NonInteractive -InputFormat None -ExecutionPolicy Bypass -EncodedCommand {}", encoded(script))
}

fn encoded(script: &str) -> String {
    BASE64_STANDARD.encode(script.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>())
}

/// 家目录开头的，去掉那个 ~（后面留着的以 \ 打头）
fn at_home(word: &str) -> Option<String> {
    let rest = word.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))?;
    Some(rest.replace('/', "\\"))
}

/// 结尾的 \ 会把后面那个引号吃掉
fn whole(word: String) -> String {
    let tail = word.len() - word.trim_end_matches('\\').len();
    word + &"\\".repeat(tail)
}

/// 给 cmd 的一个词
fn cmd(word: &str) -> String {
    let word = at_home(word).map_or(word.to_string(), |rest| format!("%USERPROFILE%{rest}"));
    format!("\"{}\"", whole(word.replace('"', "")))
}

/// 给 PowerShell 的一个词
fn ps(word: &str) -> String {
    let quote = |w: &str| format!("'{}'", w.replace(['\'', '‘', '’'], "''"));
    at_home(word).map_or_else(|| quote(word), |rest| format!("($env:USERPROFILE+{})", quote(&rest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaks_each_shell() {
        let attach = ["--stdio", "attach", r"D:\书 房\"];
        assert_eq!(Shell::Sh.edith(Some("/tmp/家"), None, &["attach", "~/it's"]), r"EDITH_HOME='/tmp/家' exec ~/'.edith/bin/edith' 'attach' ~/'it'\''s'");
        assert_eq!(
            Shell::Cmd.edith(Some(r"C:\t"), None, &attach),
            r#"set "EDITH_HOME=C:\t"&& if exist "%USERPROFILE%\.edith\bin\edith.exe" ("%USERPROFILE%\.edith\bin\edith.exe" "--stdio" "attach" "D:\书 房\\") else (echo edith: not found 1>&2& exit 127)"#
        );
        let ps = Shell::PowerShell.edith(None, None, &["attach", "~", "D:\\it's"]);
        assert!(ps.starts_with(r"$e=($env:USERPROFILE+'\.edith\bin\edith.exe'); if") && ps.contains(r"& $e 'attach' ($env:USERPROFILE+'') 'D:\it''s'; exit"), "{ps}");
        // sshd 把整句放在双引号里交给 powershell -c：里面不能再有
        assert!(!ps.contains('"'));
        assert_eq!(Shell::Bash.edith(None, None, &["--version"]), Shell::Sh.edith(None, None, &["--version"]));
        assert_eq!(Shell::Sh.terminal("~/书 房"), "cd ~/'书 房' 2>/dev/null || echo 工作目录找不到了，现在在家目录; exec \"${SHELL:-/bin/sh}\" -l");
        let bash = Shell::Bash.terminal(r"D:\书 房");
        assert!(bash.starts_with("source${IFS}<(") && !bash.contains([' ', '"', '\'']), "{bash}");
    }

    #[test]
    fn a_script_fits_in_one_line_of_cmd() {
        for script in [&crate::install::INSPECT, &crate::install::DEPLOY, &crate::login::PUT_KEY, &crate::folders::THERE, &HELLO] {
            let line = Shell::Cmd.run(script);
            assert!(line.len() < 8000 && !line.contains('\n') && !script.sh.contains('\''), "{}", line.len());
        }
        assert_eq!(encoded("a好"), "YQB9WQ==");
        assert_eq!([Shell::told(""), Shell::told("PowerShell"), Shell::told("bash")], [Shell::Cmd, Shell::PowerShell, Shell::Bash]);
    }

    /// 装作 Windows 的 ssh：sh 那句不认（GBK 的报错、退出码 1），PowerShell 的照念。头一次两样都试，以后直接说对的
    #[test]
    #[cfg(unix)]
    fn finds_out_it_is_windows() {
        use crate::{install, machines};
        let _alone = crate::net::FAKE_SSH.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("edith-far-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (ssh, log) = (root.join("ssh"), root.join("log"));
        std::fs::write(root.join("no"), encoding_rs::GB18030.encode("'sh' 不是内部或外部命令，也不是可运行的程序\r\n或批处理文件。\r\n").0).unwrap();
        let text = format!(
            "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\necho \"${{3%% *}}\" >> '{0}/log'\ncase \"$3\" in powershell*) cat '{0}/yes';; *) cat '{0}/no' >&2; exit 1;; esac\n",
            root.display()
        );
        std::fs::write(&ssh, text).unwrap();
        std::process::Command::new("chmod").arg("+x").arg(&ssh).status().unwrap();
        std::fs::write(root.join("yes"), "EDITH-SETUP shell powershell\r\nEDITH-SETUP uname Windows AMD64\r\nEDITH-SETUP have unknown\r\n").unwrap();
        unsafe { std::env::set_var("EDITH_SSH", &ssh) };
        let tried = || std::mem::take(&mut std::fs::read_to_string(&log).unwrap_or_default()).lines().map(str::to_string).collect::<Vec<_>>();
        // 装着、只是话说错了：不另装
        assert_eq!(install::ensure(Some("w234"), install::Want::Install, &root, &|_| {}), Ok(None));
        assert_eq!((tried(), machines::shell("w234")), (vec!["sh".to_string(), "powershell".into()], Shell::PowerShell));
        assert_eq!(install::ensure(Some("w234"), install::Want::Upgrade, &root, &|_| {}), Ok(None));
        assert_eq!(tried().len(), 3);
        // 选目录的也一样：头一句不认就换一种
        std::fs::write(root.join("yes"), "EDITH-SETUP shell \r\nEDITH-SETUP installed ok\r\nEDITH-AT ~\r\nEDITH-IN 甲 乙\r\nEDITH-END\r\n").unwrap();
        let look = |host: &str| {
            let mut folders = crate::folders::Folders::open(host, "", || {}).unwrap();
            let from = std::time::Instant::now();
            while folders.at.is_empty() && from.elapsed().as_secs() < 10 {
                folders.listen();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!((folders.at.as_str(), folders.dirs.len(), machines::shell(host)), ("~", 1, Shell::Cmd));
        };
        look("w234-b");
        // 装了 Git 的：sh 跑得起来，还是照 Windows 的来
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/uname"), "#!/bin/sh\necho MINGW64_NT-10.0-26100\n").unwrap();
        std::process::Command::new("chmod").arg("+x").arg(root.join("bin/uname")).status().unwrap();
        let text = format!(
            "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\ncase \"$3\" in powershell*) cat '{0}/yes';; *) PATH='{0}/bin:'$PATH exec sh -c \"$3\";; esac\n",
            root.display()
        );
        std::fs::write(&ssh, text).unwrap();
        assert_eq!(install::there(&machines::find("w234-d"), &HELLO, None, None).unwrap().installed, "ok");
        assert_eq!(machines::shell("w234-d"), Shell::Cmd);
        look("w234-e");
        // 两种都不认的说清楚
        std::fs::write(&ssh, "#!/bin/sh\necho 这里什么都不让跑 >&2\nexit 1\n").unwrap();
        let said = install::there(&machines::find("w234-c"), &HELLO, None, None).unwrap_err();
        assert_eq!(said, "在 w234-c 上跑不了脚本：这里什么都不让跑");
        unsafe { std::env::remove_var("EDITH_SSH") };
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 真的连一台：EDITH_FAR=那台；EDITH_FAR_EDITH、EDITH_FAR_HOME 是那台上用哪个 edith、数据放哪；给了 EDITH_PACKAGES 就先装一遍
    #[test]
    #[ignore]
    fn a_real_machine() {
        use crate::places::Place;
        use crate::{folders::Folders, install, machines, term::Terminal};
        use std::time::{Duration, Instant};
        let Ok(host) = std::env::var("EDITH_FAR") else { return };
        let given = |name: &str| std::env::var(name).ok();
        let (program, home) = (given("EDITH_FAR_EDITH"), given("EDITH_FAR_HOME"));
        install::there(&machines::find(&host), &HELLO, None, None).unwrap();
        let shell = machines::shell(&host);
        println!("◆ {host} 的 shell：{shell:?}");
        let cache = std::env::temp_dir().join("edith-far-cache");
        if given("EDITH_PACKAGES").is_some() {
            let ensure = |want| install::ensure(Some(&host), want, &cache, &|said| println!("  {said}"));
            println!("◆ 装：{:?}", ensure(install::Want::Install).unwrap());
            assert_eq!(ensure(install::Want::Upgrade), Ok(None));
            println!("◆ 再装一遍（正在用着也换得上）：{:?}", ensure(install::Want::Install).unwrap());
        }
        // 只放在试验用的机器上：真会加进那台认的公钥里
        if let Some(key) = given("EDITH_FAR_KEY") {
            let key = std::fs::File::open(key).unwrap();
            let said = install::there(&machines::find(&host), &crate::login::PUT_KEY, Some(&key), None).unwrap();
            assert_eq!((said.installed.as_str(), said.failed.as_str()), ("key", ""));
        }
        // 选目录：家目录、往上到盘、建一个
        let mut f = Folders::open(&host, "", || {}).unwrap();
        let wait = |f: &mut Folders| {
            let from = Instant::now();
            while f.at.is_empty() && from.elapsed().as_secs() < 30 {
                f.listen();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        // 一开就先念了家目录
        wait(&mut f);
        let go = |f: &mut Folders, dir: &str| {
            f.at.clear();
            f.go(dir);
            wait(f);
            println!("◆ {dir} → {}：{} 个", f.at, f.dirs.len());
            (f.at.clone(), f.dirs.clone())
        };
        assert_eq!(go(&mut f, "~").0, "~");
        if shell != Shell::Sh {
            assert!(go(&mut f, "C:\\/..").1.contains(&"C:".to_string()));
            assert!(go(&mut f, "//..").1.contains(&"C:".to_string()));
            assert_eq!(go(&mut f, "/C:").0, "C:\\");
            assert!(go(&mut f, "C:\\/Windows").0.ends_with("Windows"));
        }
        let new = format!("~/AppData/Local/Temp/edith 试 {}", std::process::id());
        let dir = go(&mut f, &format!("+{new}")).0;
        assert!(dir.contains("edith 试"), "{dir}");
        drop(f);
        // 连上大脑、问一句就走，再连还是同一个；ssh 不被大脑拽住
        let mut last = String::new();
        for round in 0..2 {
            let from = Instant::now();
            let (ssh, args) = install::ssh(&host, &shell.edith(home.as_deref(), program.as_deref(), &["--stdio", "attach", &dir]));
            let conn = crate::proto::Conn::spawn(&ssh, &args, &[], "那台".into(), || {}).unwrap();
            conn.all(crate::brain::introduce(false), &[("sessions.list", serde_json::json!({}))]).unwrap();
            println!("◆ 第 {} 次连上：{:?}", round + 1, from.elapsed());
            let (ssh, args) = install::ssh(&host, &shell.edith(home.as_deref(), program.as_deref(), &["instances"]));
            let out = std::process::Command::new(ssh).args(args).output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout).into_owned();
            println!("{said}");
            assert!(round == 0 || said == last, "换了一个大脑：{said}");
            assert!(said.contains("edith 试"), "{said}");
            last = said;
        }
        // 没装的说得清
        let (ssh, args) = install::ssh(&host, &shell.edith(None, Some("~/没有/edith.exe"), &["--version"]));
        let out = std::process::Command::new(ssh).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(127));
        assert!(install::lacking(&install::legible(&out.stderr)), "{}", install::legible(&out.stderr));
        // 终端停在那个目录里
        let mut t = Terminal::open(&Place { host: Some(host), dir }, || {}).unwrap();
        t.resize(120, 20);
        let from = Instant::now();
        while !t.screen().contains('>') && !t.screen().contains('$') && from.elapsed().as_secs() < 30 {
            t.poll();
            std::thread::sleep(Duration::from_millis(50));
        }
        t.paste("echo (1+2)");
        t.write("\r");
        std::thread::sleep(Duration::from_secs(2));
        t.poll();
        println!("{}", t.screen().trim_end());
        assert!(t.screen().replace(' ', "").contains("edith试"));
    }
}
