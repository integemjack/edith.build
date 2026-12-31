//! 下载、核对、解包：都交给系统自带的 curl 和 tar（macOS、Windows 10 起、常见的 Linux 都有），程序里不带 TLS。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// 起子程序；Windows 上不弹黑窗口。标准输入是空的，要用的自己接
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// macOS 上开一根管道、标成不往下传是两步：别的线程正好在这中间起程序，那个程序就也拿着这根管道，这边要等它结束才读得到头。
/// 所以那边开管道、起程序一次只来一个。里面不能再调这里的（会等自己）
pub fn alone<T>(work: impl FnOnce() -> T) -> T {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = cfg!(target_os = "macos").then(|| ONE.lock().unwrap_or_else(PoisonError::into_inner));
    work()
}

/// 同 c.spawn()。起程序都走这里、下面那个才管用：别处直接起的，clippy 会说（clippy.toml）
#[allow(clippy::disallowed_methods)]
pub fn spawn(c: &mut Command) -> std::io::Result<Child> {
    alone(|| c.spawn())
}

/// 同 c.output()
pub fn output(c: &mut Command) -> std::io::Result<Output> {
    spawn(c.stdout(Stdio::piped()).stderr(Stdio::piped()))?.wait_with_output()
}

/// Windows 上 PATH 里可能先碰到 Git 带的 tar（不认 zip）：点名用系统的
pub fn system(name: &str) -> PathBuf {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        return root.join("System32").join(format!("{name}.exe"));
    }
    name.into()
}

/// 系统里设的 HTTPS 代理：curl 只认环境变量，从访达 / 开始菜单打开时没有
fn proxy() -> Option<String> {
    if ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"].iter().any(|k| std::env::var_os(k).is_some()) {
        return None;
    }
    let run = |program: &str, args: &[&str]| {
        let out = output(command(program).args(args)).ok()?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    if cfg!(target_os = "macos") {
        mac_proxy(&run("scutil", &["--proxy"])?)
    } else if cfg!(windows) {
        windows_proxy(&run("reg", &["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings"])?)
    } else {
        None
    }
}

fn mac_proxy(text: &str) -> Option<String> {
    let get = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)?.trim().strip_prefix(": ").map(str::to_string));
    if get("HTTPSEnable")? != "1" {
        return None;
    }
    Some(format!("http://{}:{}", get("HTTPSProxy")?, get("HTTPSPort")?))
}

fn windows_proxy(text: &str) -> Option<String> {
    let get = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key).filter(|r| r.starts_with(' '))?.split_whitespace().nth(1).map(str::to_string));
    if get("ProxyEnable")? != "0x1" {
        return None;
    }
    // 「主机:端口」，或者「http=…;https=…」
    let server = get("ProxyServer")?;
    let one = ["https=", "http="].iter().find_map(|k| server.split(';').find_map(|p| p.strip_prefix(k))).unwrap_or(&server);
    Some(if one.contains("://") { one.to_string() } else { format!("http://{one}") })
}

fn curl(url: &str, more: &[&str]) -> Command {
    let mut c = command(system("curl"));
    c.args(["-fsSL", "--proto", "=https,file", "--proto-redir", "=https", "--connect-timeout", "20"]).args(more);
    if let Some(p) = proxy() {
        c.args(["--proxy", &p]);
    }
    c.args(["--", url]).stderr(Stdio::piped());
    c
}

fn failed(out: &Output) -> String {
    let said = String::from_utf8_lossy(&out.stderr);
    let said = said.trim().lines().last().unwrap_or("没说原因").trim_start_matches("curl: ");
    // 常见的几样说成人话
    match out.status.code() {
        Some(5) => "找不到代理那台机器".into(),
        Some(6) => "找不到服务器，看看有没有网".into(),
        Some(7) => "连不上服务器，看看网络或者代理".into(),
        Some(22) => format!("服务器没给：{}", said.rsplit(": ").next().unwrap_or(said)),
        Some(18 | 28 | 52 | 56) => "网太慢，或者断了".into(),
        Some(35 | 60) => format!("加密连接没建成：{said}"),
        _ => said.to_string(),
    }
}

/// 小文件：读成字
pub fn text(url: &str) -> Result<String, String> {
    let out = output(&mut curl(url, &["--retry", "2", "--speed-limit", "200", "--speed-time", "60"])).map_err(|e| format!("跑不了 curl：{e}"))?;
    if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) } else { Err(failed(&out)) }
}

/// 响应头里说的一共多大（转过几道的看最后那道）；没说是 0
fn told(head: &Path) -> u64 {
    let text = std::fs::read(head).unwrap_or_default();
    let text = String::from_utf8_lossy(&text).to_lowercase();
    text.lines().filter_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok()).next_back().unwrap_or(0)
}

/// 慢得反常的换几回连接
const SWITCHES: u32 = 4;

/// 一段段下到 part。去 GitHub 的线路时好时坏：同一个包这条连接几秒、那条几分钟，慢的、断了的换一条从断的地方接着下；
/// 换了几回还慢就是线路慢，由它慢慢下。go：从哪接着、是不是由它慢（写到标准输出）；on：这一段从哪起、下到哪了
fn pieces(part: &Path, sha256: &str, go: impl Fn(u64, bool) -> Command, on: impl Fn(u64, u64)) -> Result<(), String> {
    let size = || std::fs::metadata(part).map_or(0, |m| m.len());
    let open = |new: bool| std::fs::OpenOptions::new().create(true).write(true).append(!new).truncate(new).open(part).map_err(|e| format!("写不了 {}：{e}", part.display()));
    open(true)?;
    for n in 0.. {
        let from = size();
        let mut child = spawn(go(from, n >= SWITCHES).stdout(open(false)?).stderr(Stdio::piped())).map_err(|e| format!("跑不了 curl：{e}"))?;
        while child.try_wait().map_err(|e| e.to_string())?.is_none() {
            on(from, size());
            std::thread::sleep(Duration::from_millis(200));
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if matches(part, sha256) {
            return Ok(());
        }
        let last = n >= SWITCHES + 2;
        if out.status.success() {
            // 接起来的不对：不认从哪接着的，从头来
            if from == 0 || last {
                return Err("下载的包校验不对（SHA-256），没有用它".into());
            }
            open(true)?;
        } else if last || !passing(&out) {
            return Err(failed(&out));
        } else if out.status.code() != Some(28) {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    unreachable!()
}

/// 再来一次也许就行：连不上、断了、太慢，服务器一时忙不过来
fn passing(out: &Output) -> bool {
    match out.status.code() {
        Some(22) => [" 429", " 500", " 502", " 503", " 504"].iter().any(|n| String::from_utf8_lossy(&out.stderr).contains(n)),
        Some(code) => [5, 6, 7, 16, 18, 28, 35, 52, 55, 56, 92].contains(&code),
        None => false,
    }
}

/// 下载到 file，核对 SHA-256；以前下过、对得上的不再下。progress 收到下了多少字节、一共多少（不知道是 0）
pub fn download(url: &str, file: &Path, sha256: &str, progress: impl Fn(u64, u64)) -> Result<(), String> {
    if matches(file, sha256) {
        return Ok(());
    }
    let dir = file.parent().ok_or("下载到哪没说清")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("建不了 {}：{e}", dir.display()))?;
    let part = file.with_extension(format!("part-{}", std::process::id()));
    // 到那个目录里去写：英文 Windows 上的 curl 打不开写着中文的路径
    let name = format!("head-{}-{}", std::process::id(), &sha256[..sha256.len().min(8)]);
    let head = dir.join(&name);
    let all = std::cell::Cell::new(0);
    let result = pieces(&part, sha256, |from, slow| {
        let _ = std::fs::remove_file(&head); // 上一段的不算
        let (from, [speed, time]) = (format!("{from}-"), if slow { ["200", "60"] } else { ["50000", "8"] });
        let mut c = curl(url, &["-D", &name, "-r", &from, "--speed-limit", speed, "--speed-time", time]);
        c.current_dir(dir);
        c
    }, |from, now| {
        // 换连接的那一下还不知道：用上一段知道的
        all.set(match told(&head) { 0 => all.get(), rest => from + rest });
        progress(now, all.get())
    })
    .and_then(|_| std::fs::rename(&part, file).map_err(|e| e.to_string()));
    let _ = std::fs::remove_file(&head);
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

pub fn matches(file: &Path, sha256: &str) -> bool {
    let hash = || -> std::io::Result<String> {
        let mut h = Sha256::new();
        std::io::copy(&mut std::fs::File::open(file)?, &mut h)?;
        Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    };
    hash().is_ok_and(|h| h.eq_ignore_ascii_case(sha256))
}

/// tar.gz / zip 解到 into（要先建好）
pub fn extract(archive: &Path, into: &Path) -> Result<(), String> {
    let mut tar = command(system("tar"));
    if cfg!(windows) {
        // 它的 tar 打不开系统语言写不出的路径（英文系统上的中文用户名）：到里面去解，包从标准输入给
        tar.args(["-xf", "-"]).current_dir(into).stdin(std::fs::File::open(archive).map_err(|e| e.to_string())?);
    } else {
        tar.arg("-xf").arg(archive).arg("-C").arg(into);
    }
    let out = output(&mut tar).map_err(|e| format!("跑不了 tar：{e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("解不开 {}：{}", archive.display(), String::from_utf8_lossy(&out.stderr).trim())) }
}

/// 发布里的一个包
#[derive(Clone, PartialEq, Debug)]
pub struct Package {
    /// 发布标签：v0.1.62
    pub tag: String,
    pub file: String,
    pub sha256: String,
}

/// SHA256SUMS 里 `<name>-<标签>-<平台>.tar.gz`（或者 .zip）那一个
pub fn pick(sums: &str, name: &str, platform: &str) -> Option<Package> {
    pick_as(sums, name, platform, &[".tar.gz", ".zip"])
}

/// 指定要哪种包
pub fn pick_as(sums: &str, name: &str, platform: &str, kinds: &[&str]) -> Option<Package> {
    sums.lines().find_map(|line| {
        let (sha, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        let rest = file.strip_prefix(name)?.strip_prefix('-')?;
        let stem = kinds.iter().find_map(|k| rest.strip_suffix(k))?;
        let tag = stem.strip_suffix(platform)?.strip_suffix('-')?;
        (is_tag(tag) && sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit())).then(|| Package { tag: tag.into(), file: file.into(), sha256: sha.to_lowercase() })
    })
}

fn numbers(tag: &str) -> Option<Vec<u64>> {
    tag.strip_prefix('v')?.split('.').map(|n| n.parse().ok()).collect()
}

pub fn is_tag(tag: &str) -> bool {
    numbers(tag).is_some()
}

/// have 比 want 旧；have 不是标签（没记、开发版）也算旧
pub fn older(have: &str, want: &str) -> bool {
    match (numbers(have), numbers(want)) {
        (Some(a), Some(b)) => a < b,
        (None, Some(_)) => true,
        _ => false,
    }
}

/// `uname -s -m` 说的 → 发布包的平台名；没有给它的包就是 None
pub fn platform(system: &str, machine: &str) -> Option<String> {
    let os = match system.to_lowercase().as_str() {
        "linux" => "linux",
        "darwin" | "macos" => "macos",
        "windows" => "windows",
        _ => return None,
    };
    let arch = match machine.to_lowercase().as_str() {
        "x86_64" | "amd64" | "x64" => "x64",
        "aarch64" | "arm64" => "arm64",
        "x86" | "i386" | "i486" | "i586" | "i686" if os != "macos" => "x86",
        "loongarch64" if os == "linux" => "loong64",
        m @ ("riscv64" | "ppc64le" | "s390x") if os == "linux" => return Some(format!("linux-{m}")),
        m if os == "linux" && m.starts_with("armv7") => "armv7",
        m if os == "linux" && m.starts_with("armv6") => "armv6",
        _ => return None,
    };
    Some(format!("{os}-{arch}"))
}

/// 这台机器的
pub fn here() -> Option<String> {
    // 32 位 ARM 只编 armv7 的，Rust 只说是 arm
    platform(std::env::consts::OS, if cfg!(target_arch = "arm") { "armv7" } else { std::env::consts::ARCH })
}

/// 改 EDITH_SSH 的测试一条一条来：同时跑会连到别的测试的假 ssh 上
#[cfg(all(test, unix))]
pub static FAKE_SSH: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 刚起来的机器上 PowerShell 头一次要半分钟才出提示符，几个一起头一次起一分多钟：先起一个，要用它的测试都等这个
#[cfg(all(test, windows))]
pub static POWERSHELL: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| output(std::process::Command::new("powershell").args(["-NoLogo", "-Command", "exit"])).is_ok());

#[cfg(test)]
mod tests {
    use super::*;

    /// 装在中文目录里（Windows 自带的 tar 认不得系统语言以外的字）
    #[test]
    fn unpacks_into_any_folder() {
        let root = std::env::temp_dir().join(format!("edith-desktop-解包-{}", std::process::id()));
        let into = root.join("家");
        std::fs::create_dir_all(&into).unwrap();
        std::fs::write(root.join("a.txt"), "在").unwrap();
        let made = std::process::Command::new("tar").args(["-czf", "p.tar.gz", "a.txt"]).current_dir(&root).status();
        assert!(made.unwrap().success());
        std::fs::rename(root.join("p.tar.gz"), root.join("包.tar.gz")).unwrap();
        extract(&root.join("包.tar.gz"), &into).unwrap();
        assert_eq!(std::fs::read_to_string(into.join("a.txt")).unwrap(), "在");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 慢的、断了的从断的地方接着下；换几回还慢就由它慢。假的 curl：第几回来的、从哪接着
    #[cfg(unix)]
    #[test]
    fn goes_on_over_another_connection() {
        let part = std::env::temp_dir().join(crate::proto::new_id());
        let sha = |text: &str| Sha256::digest(text).iter().map(|b| format!("{b:02x}")).collect::<String>();
        let get = |says: &[&str]| {
            let asked = std::cell::RefCell::new(Vec::new());
            let done = pieces(&part, &sha("abcdef"), |from, slow| {
                let mut all = asked.borrow_mut();
                all.push((from, slow));
                let mut c = command("sh");
                c.args(["-c", says[(all.len() - 1).min(says.len() - 1)]]);
                c
            }, |_, _| {});
            (done, asked.into_inner())
        };
        // 慢了、断了
        let (done, asked) = get(&["printf ab; exit 28", "printf cd; exit 56", "printf ef"]);
        assert_eq!((done, asked), (Ok(()), vec![(0, false), (2, false), (4, false)]));
        assert_eq!(std::fs::read_to_string(&part).unwrap(), "abcdef");
        // 下全了才说断了的：也算
        assert_eq!(get(&["printf abcdef; exit 56"]), (Ok(()), vec![(0, false)]));
        // 不认从哪接着的：从头来
        assert_eq!(get(&["printf ab; exit 28", "printf abcdef"]), (Ok(()), vec![(0, false), (2, false), (0, false)]));
        // 一直慢：后来由它慢
        let (done, asked) = get(&["printf a; exit 28", "exit 28", "exit 28", "exit 28", "printf bcdef"]);
        assert_eq!((done, asked.last()), (Ok(()), Some(&(1, true))));
        // 总不行的有个头；没有这个文件、包不对的不再试；服务器忙的再试
        let (done, asked) = get(&["exit 28"]);
        assert!(done.unwrap_err().contains("网太慢") && asked.len() == 7);
        assert_eq!(get(&["echo 'curl: (22) The requested URL returned error: 404' >&2; exit 22"]).1.len(), 1);
        assert_eq!(get(&["printf xx"]).1.len(), 1);
        assert_eq!(get(&["echo 'curl: (22) The requested URL returned error: 503' >&2; exit 22", "printf abcdef"]).0, Ok(()));
        let _ = std::fs::remove_file(&part);
    }

    /// 转过一道的看最后那道；没说多大是 0
    #[test]
    fn reads_the_size_from_the_headers() {
        let file = std::env::temp_dir().join(format!("edith-desktop-头-{}", std::process::id()));
        std::fs::write(&file, "HTTP/2 302\r\ncontent-length: 0\r\nlocation: x\r\n\r\nHTTP/2 200\r\nContent-Length: 12345\r\n\r\n").unwrap();
        assert_eq!(told(&file), 12345);
        std::fs::write(&file, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
        assert_eq!(told(&file), 0);
        let _ = std::fs::remove_file(&file);
        assert_eq!(told(&file), 0);
    }

    #[test]
    fn picks_the_package_for_a_platform() {
        let sha = "ab".repeat(32);
        let sums = format!("{sha}  edith-v0.1.62-linux-arm64.tar.gz\n{sha} *edith-v0.1.62-windows-x64.zip\n{sha}  edith-friday-v0.9-linux-x64.tar.gz\nxx  edith-v0.1.62-linux-x64.tar.gz\n");
        assert_eq!(pick(&sums, "edith", "linux-arm64"), Some(Package { tag: "v0.1.62".into(), file: "edith-v0.1.62-linux-arm64.tar.gz".into(), sha256: sha.clone() }));
        assert_eq!(pick(&sums, "edith", "windows-x64").unwrap().file, "edith-v0.1.62-windows-x64.zip");
        assert_eq!(pick(&sums, "edith", "linux-x64"), None, "校验和不像样的不要，别的程序的也不要");
    }

    #[test]
    fn compares_tags() {
        assert!(older("v0.1.9", "v0.1.62") && !older("v0.1.62", "v0.1.62") && !older("v0.2.0", "v0.1.62"));
        assert!(older("", "v0.1.1") && older("unknown", "v0.1.1") && !older("v0.1.1", "nightly"));
    }

    #[test]
    fn knows_platforms() {
        let p = |s, m| platform(s, m).unwrap_or_default();
        assert_eq!([p("Linux", "x86_64"), p("Darwin", "arm64"), p("Linux", "armv7l"), p("linux", "riscv64"), p("Windows", "AMD64")], ["linux-x64", "macos-arm64", "linux-armv7", "linux-riscv64", "windows-x64"]);
        assert_eq!([p("FreeBSD", "amd64"), p("Darwin", "i386"), p("Linux", "mips")], ["", "", ""]);
        assert!(here().is_some());
    }

    #[test]
    fn reads_system_proxies() {
        let mac = "<dictionary> {\n  HTTPSEnable : 1\n  HTTPSPort : 7890\n  HTTPSProxy : 127.0.0.1\n}";
        assert_eq!(mac_proxy(mac).as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(mac_proxy("HTTPSEnable : 0\nHTTPSPort : 1\nHTTPSProxy : x"), None);
        let win = "    ProxyEnable    REG_DWORD    0x1\r\n    ProxyServer    REG_SZ    http=a:1;https=b:2\r\n";
        assert_eq!(windows_proxy(win).as_deref(), Some("http://b:2"));
        assert_eq!(windows_proxy(&win.replace("http=a:1;https=b:2", "127.0.0.1:7890")).as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(windows_proxy(&win.replace("0x1", "0x0")), None);
    }
}
