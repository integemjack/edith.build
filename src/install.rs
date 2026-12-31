//! 在本机、远程机器上装好和升级 edith（大脑）。都装在那台的 `~/.edith/bin/edith`，版本记在旁边的 `.versions`——
//! 和 Friday 客户端装的是同一个地方、同一种记法，两边谁先装都行。
//! 远程的包也下到这台来核对，再经 ssh 的标准输入送过去：那台不用能上 GitHub，也不用有 curl。
//! 那台是 Windows 的，同样几段用 PowerShell 写一遍（far.rs）。
//! 换掉正在跑的大脑的程序文件没关系：它自己看得出来，手上没活时退出，界面重连时起的就是新的。

use std::fs::File;
use std::io::Seek;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use crate::far::{Script, Shell, WINDOWS};
use crate::machines::{self, Machine};
use crate::net::{self, Package};

const RELEASES: &str = "https://github.com/integemjack/edith/releases";
const EXE: &str = if cfg!(windows) { "edith.exe" } else { "edith" };

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Want {
    /// 没有、跑不起来、太旧接不上：装最新的
    Install,
    /// 有更新的才装
    Upgrade,
}

fn bin() -> PathBuf {
    std::env::home_dir().unwrap_or_default().join(".edith/bin")
}

/// 本机装好的 edith
pub fn local() -> Option<PathBuf> {
    Some(bin().join(EXE)).filter(|p| p.is_file())
}

fn recorded(versions: &str) -> String {
    versions.lines().find_map(|l| l.strip_prefix("edith ")).unwrap_or("").trim().to_string()
}

fn local_version() -> String {
    recorded(&std::fs::read_to_string(bin().join(".versions")).unwrap_or_default())
}

/// 安装包里带着一份 edith（和它的发布标签）：本机没有、或者更旧时放过去，头一次打开不用联网
pub fn seed() {
    let Some(dir) = std::env::current_exe().ok().and_then(|p| Some(p.canonicalize().ok()?.parent()?.to_path_buf())) else { return };
    let tag = [dir.join("edith.version"), dir.join("../Resources/edith.version")].iter().find_map(|p| std::fs::read_to_string(p).ok());
    let (carried, Some(tag)) = (dir.join(EXE), tag) else { return };
    // 装着但没记版本的（自己编的）不动
    let fresh = match local() {
        None => true,
        Some(_) => net::is_tag(&local_version()) && net::older(&local_version(), tag.trim()),
    };
    if fresh && carried.is_file() && let Err(e) = place(&carried, tag.trim()) {
        eprintln!("放不好自带的 edith：{e}");
    }
}

/// 拷到 ~/.edith/bin：先放旁边、试跑过再换上
fn place(program: &Path, tag: &str) -> Result<(), String> {
    let dir = bin();
    std::fs::create_dir_all(&dir).map_err(|e| format!("建不了 {}：{e}", dir.display()))?;
    let (new, to) = (dir.join(format!(".new-{}-{EXE}", std::process::id())), dir.join(EXE));
    let done = (|| {
        std::fs::copy(program, &new).map_err(|e| format!("写不了 {}：{e}", new.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755));
        }
        let run = net::output(net::command(&new).arg("--version")).map_err(|e| format!("edith 跑不起来：{e}"))?;
        if !run.status.success() {
            return Err(format!("edith 跑不起来：{}", String::from_utf8_lossy(&run.stderr).trim()));
        }
        if cfg!(windows) && to.exists() {
            // 正在跑的不能盖，能改名；上次留下的这次删
            for old in std::fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("edith.exe.old-")) {
                let _ = std::fs::remove_file(old.path());
            }
            std::fs::rename(&to, dir.join(format!("edith.exe.old-{}", std::process::id()))).map_err(|e| format!("换不下旧的：{e}"))?;
        }
        std::fs::rename(&new, &to).map_err(|e| format!("换不上 {}：{e}", to.display()))
    })();
    let _ = std::fs::remove_file(&new);
    done?;
    let file = dir.join(".versions");
    let others: String = std::fs::read_to_string(&file).unwrap_or_default().lines().filter(|l| !l.starts_with("edith ")).map(|l| format!("{l}\n")).collect();
    std::fs::write(&file, format!("{others}edith {tag}\n")).map_err(|e| format!("记不下版本：{e}"))
}

/// 从那台机器的输出里找我们打的那几行：（系统, 架构, 装着的版本——没有是空的、跑不起来是 broken）、装好的版本、没成的原因
#[derive(Default, Debug, PartialEq)]
pub struct Said {
    system: String,
    machine: String,
    have: String,
    /// Windows 才报：登录 shell 设成了哪个
    shell: Option<String>,
    pub installed: String,
    pub failed: String,
}

fn heard(output: &str) -> Said {
    let mut said = Said::default();
    // 登录脚本可能先说别的：从标记后面算
    for line in output.lines().filter_map(|l| l.split_once("EDITH-SETUP ").map(|p| p.1.trim())) {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "uname" => (said.system, said.machine) = rest.split_once(' ').map(|(a, b)| (a.into(), b.into())).unwrap_or_default(),
            "have" => said.have = rest.into(),
            "shell" => said.shell = Some(rest.into()),
            "installed" => said.installed = rest.into(),
            "fail" => said.failed = rest.into(),
            _ => {}
        }
    }
    said
}

pub const INSPECT: Script = Script {
    sh: r#"d="$HOME/.edith/bin"; echo "EDITH-SETUP uname $(uname -s) $(uname -m)"
if [ -e "$d/edith" ]; then
  if "$d/edith" --version >/dev/null 2>&1; then echo "EDITH-SETUP have $(sed -n "s/^edith //p" "$d/.versions" 2>/dev/null | head -n 1 | grep . || echo unknown)"; else echo "EDITH-SETUP have broken"; fi
fi
exit 0"#,
    windows: r#"$d = Join-Path $env:USERPROFILE '.edith\bin'; $e = Join-Path $d 'edith.exe'; $t = Join-Path $d '.versions'
$a = $env:PROCESSOR_ARCHITEW6432; if (-not $a) { $a = $env:PROCESSOR_ARCHITECTURE }
Say "uname Windows $a"
if (Test-Path -LiteralPath $e) {
  $v = 'unknown'
  if (Test-Path -LiteralPath $t) { Get-Content -LiteralPath $t | ForEach-Object { if ($_ -like 'edith v*') { $v = $_.Substring(6) } } }
  $ok = $false; try { & $e --version *> $null; $ok = $LASTEXITCODE -eq 0 } catch {}
  if (-not $ok) { $v = 'broken' }
  Say "have $v"
}
exit 0"#,
};

pub const DEPLOY: Script = Script {
    sh: r#"d="$HOME/.edith/bin"; s="$d/.stage-edith-$$"
fail() { rm -rf "$s"; echo "EDITH-SETUP fail $1"; exit 1; }
mkdir -p "$s" || fail "建不了 ~/.edith/bin"
tar -xzf - -C "$s" || fail "解不开包（要有 tar 和 gzip）"
f="$(find "$s" -type f -name edith | head -n 1)"; [ -n "$f" ] || fail "包里没有 edith"
chmod +x "$f"
o="$("$f" --version 2>&1)" || fail "在那台上跑不起来：$(printf %s "$o" | tr -s "\n" " " | head -c 400)"
mv -f "$f" "$d/edith" || fail "放不进 ~/.edith/bin"
rm -rf "$s"
t="$d/.versions"; { grep -v "^edith " "$t" 2>/dev/null; echo "edith @TAG@"; } > "$t.tmp" && mv -f "$t.tmp" "$t"
echo "EDITH-SETUP installed @TAG@"
exit 0"#,
    // 正在跑的不能盖，能改名；它的 tar 打不开系统语言写不出的路径，到里面去解
    windows: r#"$d = Join-Path $env:USERPROFILE '.edith\bin'; $e = Join-Path $d 'edith.exe'; $s = Join-Path $d ".stage-edith-$PID"
function Quit($m) { Set-Location $env:USERPROFILE; Remove-Item -LiteralPath $s -Recurse -Force -ErrorAction SilentlyContinue; Fail $m }
try { New-Item -ItemType Directory -Force -Path $s -ErrorAction Stop | Out-Null; Set-Location -LiteralPath $s } catch { Quit '建不了 .edith\bin' }
$n = 0; try { $w = [IO.File]::Create("$s\.pack"); (Hear).BaseStream.CopyTo($w); $n = $w.Length; $w.Close(); & "$env:SystemRoot\System32\tar.exe" -xf .pack 2>$null; $ok = $LASTEXITCODE -eq 0 } catch { $ok = $false }
if (-not $ok) { Quit "解不开包（收到 $n 字节；要 Windows 10 1803 以后的）" }
$f = Get-ChildItem -LiteralPath $s -Recurse -File -Filter edith.exe | Select-Object -First 1
if (-not $f) { Quit '包里没有 edith' }
$o = ''; $ok = $false; try { $o = (& $f.FullName --version 2>&1 | Out-String).Trim(); $ok = $LASTEXITCODE -eq 0 } catch { $o = "$_" }
if (-not $ok) { $o = $o -replace '\s+', ' '; Quit "在那台上跑不起来：$($o.Substring(0, [Math]::Min(300, $o.Length)))" }
Get-ChildItem -LiteralPath $d -Filter 'edith.exe.old-*' | Remove-Item -Force -ErrorAction SilentlyContinue
try {
  if (Test-Path -LiteralPath $e) { Move-Item -LiteralPath $e -Destination "$e.old-$PID" -Force -ErrorAction Stop }
  Move-Item -LiteralPath $f.FullName -Destination $e -Force -ErrorAction Stop
} catch { Quit "放不进 .edith\bin：$_" }
Set-Location $env:USERPROFILE; Remove-Item -LiteralPath $s -Recurse -Force -ErrorAction SilentlyContinue
$t = Join-Path $d '.versions'; $l = @(); if (Test-Path -LiteralPath $t) { $l = @(Get-Content -LiteralPath $t | Where-Object { $_ -notlike 'edith *' }) }
Set-Content -LiteralPath $t -Value ($l + 'edith @TAG@') -Encoding ascii
Say 'installed @TAG@'
exit 0"#,
};

/// 连远程用的 ssh 和它的参数；没连过的机器记下它的主机密钥，和记着的不一样就不连。script 是交给那台登录 shell 的一整句
pub fn ssh(host: &str, script: &str) -> (String, Vec<String>) {
    dial(&machines::find(host), script)
}

pub fn dial(to: &Machine, script: &str) -> (String, Vec<String>) {
    // -C 压着传：Ubuntu 的 sshd 只压得掉三成左右，也有用。半分钟没动静就当断了：断了重连不丢东西，不用多等
    let mut args = ["-T", "-C", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=accept-new", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=2"].map(str::to_string).to_vec();
    args.extend(to.to());
    args.push(script.into());
    (program(), args)
}

/// 起哪个 ssh（测试时换成假的）
pub fn program() -> String {
    std::env::var("EDITH_SSH").unwrap_or_else(|_| "ssh".into())
}

/// `explain` 说不认密钥时的那几个字
pub const DENIED: &str = "不认这台电脑的密钥";

/// 不认这台电脑的密钥
pub fn denied(why: &str) -> bool {
    why.contains("Permission denied (")
}

/// 不认密钥，但能用密码登录
pub fn wants_password(why: &str) -> bool {
    denied(why) && (why.contains("password") || why.contains("keyboard-interactive"))
}

/// 一连就被挡了：没开 SSH，也可能是那台限制了连得多快、同时连几条
pub fn turned_away(why: &str) -> bool {
    ["Connection refused", "Connection closed by", "Connection reset", "kex_exchange_identification"].iter().any(|w| why.contains(w))
}

/// 断开了，这么久里头一下就连得回来的（大脑换新版、网闪了一下）不当断了画：东西别没一下又回来
pub const BLINK: Duration = Duration::from_secs(4);

/// 断了多久、连过几下：还算只是闪了一下
pub fn blinks(cut: Option<Duration>, tries: u32) -> bool {
    tries == 1 && cut.is_some_and(|t| t < BLINK)
}

/// 没连上，但过一会儿再连也许就行：没网、没回应、被挡了一下。不认密钥、没装 EDITH 这些再连也一样
pub fn passing(why: &str) -> bool {
    let away = ["Could not resolve hostname", "Name or service not known", "timed out", "No route to host", "Network is unreachable", "Host is down", "not responding", "send disconnect", "closed by remote host"];
    turned_away(why) || away.iter().any(|w| why.contains(w)) || why == crate::proto::SILENT
}

/// 被挡了以后隔多久再来：常见的限制是半分钟里连几次，连得越勤越进不去
pub const LATER: Duration = Duration::from_secs(15);

/// 以前连上过的那台一时连不上：等一会儿再来，最多等半分多钟
pub fn patiently<T>(host: &str, mut go: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    for wait in [Duration::from_secs(2), LATER, LATER].iter().filter(|_| machines::known(host)) {
        match go() {
            Err(why) if passing(&why) => std::thread::sleep(*wait),
            done => return done,
        }
    }
    go()
}

/// ssh 自己说的那句换成看得懂的；不是 ssh 的话回 None
pub fn explain(host: &str, why: &str) -> Option<String> {
    let has = |all: &[&str]| all.iter().any(|w| why.contains(w));
    Some(match () {
        _ if has(&["Could not resolve hostname", "Name or service not known"]) => format!("找不到 {host} 这台机器：名字写错了，或者现在没有网"),
        // 限次数的防火墙也这么说
        _ if has(&["Connection refused"]) && machines::known(host) => format!("{host} 没让连：连得太快、太多被它挡了，或者那台的 SSH 没开着"),
        _ if has(&["Connection refused"]) => format!("{host} 没开 SSH，或者端口不对（端口写在地址后面：主机:端口）"),
        // 后两个是用着用着断的
        _ if has(&["timed out", "No route to host", "Network is unreachable", "Host is down", "not responding", "send disconnect"]) => format!("{host} 没回应：看看它开着没有，是不是在同一个网里"),
        _ if has(&["closed by remote host"]) => format!("{host} 把连接关了：多半在重启"),
        _ if turned_away(why) => format!("{host} 一连上就断了：连得太快、太多被它挡了，或者端口后面不是 SSH（{why}）"),
        _ if has(&["Host key verification failed"]) => format!("{host} 的主机密钥和上次记下的不一样，没有连。那台重装过系统的话，从 ~/.ssh/known_hosts 里删掉它那一行再连；没重装过，可能不是原来那台"),
        _ if denied(why) => {
            // 没写用户名时 ssh 用的是哪个，从它说的「谁@哪: Permission denied」里看
            let who = why.split('@').next().filter(|_| !host.contains('@')).map(|user| format!("（登录名用的 {user}，不对就写成 名字@{host}）"));
            format!("{host} {DENIED}{}", who.unwrap_or_default())
        }
        _ => return None,
    })
}

/// 那台没有 edith 这个程序（各种 shell 的说法）；还没问过那台用的是哪种 shell、说的它不认，也先当没有
pub fn lacking(why: &str) -> bool {
    let none = ["No such file", "no such file", "not found", "没有那个文件"];
    why.contains("edith") && none.iter().any(|w| why.contains(w)) || ["batch file.", "批处理文件。", "FullyQualifiedErrorId"].iter().any(|w| why.contains(w))
}

/// 别的机器说的话：不是 UTF-8 的多半是中文 Windows 的 cmd
pub fn legible(said: &[u8]) -> String {
    match std::str::from_utf8(said) {
        Ok(said) => said.into(),
        Err(_) => encoding_rs::GB18030.decode(said).0.into_owned(),
    }
}

/// 在那台上跑一段脚本，听它打的那几行。给了密码就只用密码登录，不试密钥。一时连不上的等一会儿再来。
/// 登录进去了、脚本却一句没说的，是换了一种 shell：照另一种再说一次，问清是哪种记下来
pub fn there(to: &Machine, script: &Script, input: Option<&File>, password: Option<&str>) -> Result<Said, String> {
    let known = machines::shell(&to.host);
    let other = if known.windows() { Shell::Sh } else { Shell::Cmd };
    let said = match speak(to, known, script, input, password)? {
        Ok(said) if said.shell.as_deref() != Some(WINDOWS) => said,
        no => speak(to, other, script, input, password)?.map_err(|why| format!("在 {} 上跑不了脚本：{}", to.host, no.err().unwrap_or(why)))?,
    };
    machines::speaks(&to.host, said.shell.as_deref().map_or(Shell::Sh, Shell::told));
    Ok(said)
}

/// 照这种 shell 说一次。外面的错是没登录进去，里面的是登录进去了但脚本没跑起来
fn speak(to: &Machine, shell: Shell, script: &Script, input: Option<&File>, password: Option<&str>) -> Result<Result<Said, String>, String> {
    let host = to.host.as_str();
    let (program, mut args) = dial(to, &shell.run(script));
    if password.is_some() {
        // 写在前面的算数
        let only = ["BatchMode=no", "NumberOfPasswordPrompts=1", "PubkeyAuthentication=no", "PreferredAuthentications=password,keyboard-interactive"];
        args.splice(0..0, only.iter().flat_map(|o| ["-o".to_string(), o.to_string()]));
    }
    let envs = password.map(crate::login::envs).unwrap_or_default();
    patiently(host, || {
        let stdin = match input {
            Some(mut file) => {
                file.rewind().map_err(|e| e.to_string())?;
                Stdio::from(file.try_clone().map_err(|e| e.to_string())?)
            }
            None => Stdio::null(),
        };
        let out = net::output(net::command(&program).args(&args).envs(envs.clone()).stdin(stdin)).map_err(|e| format!("跑不了 ssh：{e}"))?;
        let said = heard(&String::from_utf8_lossy(&out.stdout));
        if said == Said::default() {
            let why = legible(&out.stderr);
            let why = why.trim().lines().last().unwrap_or("什么都没说").to_string();
            // 255 是 ssh 自己的
            return if out.status.code().is_some_and(|code| code != 255) { Ok(Err(why)) } else { Err(why) };
        }
        Ok(Ok(said))
    })
    .map_err(|why| {
        if password.is_some() && denied(&why) {
            return "密码不对，或者那台不让用密码登录".into();
        }
        explain(host, &why).unwrap_or_else(|| format!("在 {host} 上跑不了脚本：{why}"))
    })
}

/// 最新的包：（本机上的文件, 标签）。EDITH_PACKAGES 指着一个目录时用那里的（文件名和发布的一样，测试、不能上网时用）
fn latest(platform: &str) -> Result<(Package, Option<PathBuf>), String> {
    if let Some(dir) = std::env::var_os("EDITH_PACKAGES").map(PathBuf::from) {
        let names = std::fs::read_dir(&dir).map_err(|e| format!("读不了 {}：{e}", dir.display()))?.flatten();
        let listed: String = names.map(|f| format!("{}  {}\n", "0".repeat(64), f.file_name().to_string_lossy())).collect();
        let mut found: Vec<Package> = listed.lines().filter_map(|l| net::pick(l, "edith", platform)).collect();
        found.sort_by(|a, b| if net::older(&a.tag, &b.tag) { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater });
        let package = found.pop().ok_or_else(|| format!("{} 里没有 {platform} 的 edith", dir.display()))?;
        let file = dir.join(&package.file);
        return Ok((package, Some(file)));
    }
    let sums = net::text(&format!("{RELEASES}/latest/download/SHA256SUMS")).map_err(|e| format!("读不到 edith 的发布信息：{e}"))?;
    Ok((net::pick(&sums, "edith", platform).ok_or_else(|| format!("最新的 edith 发布里没有 {platform} 的包"))?, None))
}

/// 传到哪了。ssh 先读进来一两兆攒着：读完了还没全送到
pub fn sent(mut file: &File, all: u64) -> String {
    let sent = file.stream_position().unwrap_or(0) * 100 / all.max(1);
    if sent < 100 { format!("传了 {sent}%") } else { "快传完了".into() }
}

/// 下了多少
pub fn got(got: u64, all: u64) -> String {
    if all > 0 { format!("{:.0}%", got.min(all) as f64 / all as f64 * 100.0) } else { format!("{:.1} MB", got as f64 / 1048576.0) }
}

/// 装上 / 升级，回装好的标签（不用装的回 None）。host 空的是本机。cache：下载的包放哪
pub fn ensure(host: Option<&str>, mut want: Want, cache: &Path, say: &dyn Fn(String)) -> Result<Option<String>, String> {
    let name = host.unwrap_or("本机");
    let (platform, have) = match host {
        None => (net::here(), if local().is_some() { local_version() } else { String::new() }),
        Some(host) => {
            let before = machines::shell(host);
            let said = there(&machines::find(host), &INSPECT, None, None)?;
            // 连不上只是因为话说错了：装着的能用就用它，旧的照样升级
            if before != machines::shell(host) && !matches!(said.have.as_str(), "" | "broken") {
                want = Want::Upgrade;
            }
            (net::platform(&said.system, &said.machine), said.have)
        }
    };
    let platform = platform.ok_or_else(|| format!("还没有给 {name} 这种机器的 edith"))?;
    // 没记版本的是自己编的、自己放的：接得上就不动它
    if want == Want::Upgrade && !net::is_tag(&have) {
        return Ok(None);
    }
    if want == Want::Install {
        say(format!("{name} 上还没有能用的 edith，正在准备安装…"));
    }
    let (package, file) = latest(&platform)?;
    if want == Want::Upgrade && !net::older(&have, &package.tag) {
        return Ok(None);
    }
    let file = match file {
        Some(file) => file,
        None => {
            let file = cache.join(&package.file);
            let url = format!("{RELEASES}/download/{}/{}", package.tag, package.file);
            net::download(&url, &file, &package.sha256, |have, all| say(format!("正在下载 edith {}（{}）…", package.tag, got(have, all))))
            .map_err(|e| format!("下载 edith 没成功：{e}"))?;
            file
        }
    };
    say(format!("正在把 edith {} 装到 {name}…", package.tag));
    match host {
        None => {
            let stage = cache.join(format!("stage-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&stage);
            std::fs::create_dir_all(&stage).map_err(|e| format!("建不了 {}：{e}", stage.display()))?;
            // 包里只有一层目录：<包名>/edith
            let done = net::extract(&file, &stage).and_then(|_| {
                let inner = std::fs::read_dir(&stage).into_iter().flatten().flatten().map(|e| e.path().join(EXE));
                let program = inner.chain([stage.join(EXE)]).find(|p| p.is_file()).ok_or("包里没有 edith")?;
                place(&program, &package.tag)
            });
            let _ = std::fs::remove_dir_all(&stage);
            done?;
        }
        Some(host) => {
            let file = File::open(&file).map_err(|e| e.to_string())?;
            let all = file.metadata().map_or(1, |m| m.len().max(1));
            let [sh, windows] = [DEPLOY.sh, DEPLOY.windows].map(|s| s.replace("@TAG@", &package.tag));
            let to = machines::find(host);
            let said = std::thread::scope(|s| {
                let job = s.spawn(|| there(&to, &Script { sh: &sh, windows: &windows }, Some(&file), None));
                // 慢的线路上要传好一会儿：ssh 读到哪了，两边看的是同一个位置
                let mut told = String::new();
                while !job.is_finished() {
                    std::thread::sleep(Duration::from_millis(100));
                    let much = sent(&file, all);
                    if much != std::mem::replace(&mut told, much.clone()) {
                        say(format!("正在把 edith {} 装到 {name}（{much}）…", package.tag));
                    }
                }
                job.join().unwrap_or_else(|_| Err("装的时候出错了".into()))
            })?;
            if said.installed != package.tag {
                return Err(format!("在 {host} 上装 edith 没成功：{}", if said.failed.is_empty() { "中途断了" } else { &said.failed }));
            }
        }
    }
    Ok(Some(package.tag))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_through_login_noise() {
        let said = heard("欢迎登录\nx EDITH-SETUP uname Linux x86_64\r\nEDITH-SETUP have unknown\n");
        assert_eq!(said, Said { system: "Linux".into(), machine: "x86_64".into(), have: "unknown".into(), ..Default::default() });
        assert_eq!(heard("EDITH-SETUP fail 解不开包（要有 tar 和 gzip）").failed, "解不开包（要有 tar 和 gzip）");
        assert_eq!(heard("bash: uname: 没有"), Said::default());
        assert_eq!(heard("EDITH-SETUP shell \r\nEDITH-SETUP uname Windows AMD64\r\n").shell.as_deref(), Some(""));
        assert_eq!(legible(&encoding_rs::GB18030.encode("不是内部或外部命令").0), "不是内部或外部命令");
    }

    #[test]
    fn says_why_ssh_failed() {
        let says = |why: &str| explain("me@box", why).unwrap_or_default();
        assert!(says("ssh: Could not resolve hostname box: nodename nor servname provided, or not known").starts_with("找不到"));
        assert!(says("ssh: connect to host box port 22: Connection refused").contains("没开 SSH"));
        assert!(says("ssh: connect to host box port 22: Operation timed out").contains("没回应"));
        assert!(says("Host key verification failed.").contains("known_hosts"));
        let no = "me@box: Permission denied (publickey,password).";
        assert!(says(no) == "me@box 不认这台电脑的密钥" && wants_password(no) && !wants_password("me@box: Permission denied (publickey)."));
        assert!(explain("box-94", no).unwrap().contains("登录名用的 me，不对就写成 名字@box-94"));
        // 那台上的命令说的不是 ssh 说的
        assert_eq!(explain("box", "sh: /root/.edith/bin/edith: Permission denied"), None);
        // 哪些过一会儿再连也许就行
        for why in ["Timeout, server box not responding.", "client_loop: send disconnect: Broken pipe", "Connection to box closed by remote host.", "kex_exchange_identification: read: Connection reset by peer", "ssh: connect to host box port 22: Connection refused", "ssh: Could not resolve hostname box: nodename nor servname provided"] {
            assert!(passing(why), "{why}");
        }
        assert!(!passing(no) && !passing("Host key verification failed.") && !passing("sh: /root/.edith/bin/edith: No such file or directory"));
    }

    /// 头一下、几秒里的才算闪了一下：头一下没连成、隔久了、没断过的都不算
    #[test]
    fn a_blink_is_short_and_only_the_first_try() {
        let at = |ms| Some(Duration::from_millis(ms));
        assert!(blinks(at(0), 1) && blinks(at(3900), 1));
        assert!(!blinks(at(4100), 1) && !blinks(at(1500), 2) && !blinks(None, 1) && !blinks(at(0), 0));
    }

    #[test]
    fn reads_versions() {
        assert_eq!(recorded("edith-friday v0.12.0\nedith v0.1.62\n"), "v0.1.62");
        assert_eq!(recorded(""), "");
    }

    /// 假的 ssh：在这台上换一个家目录跑那句话。装、升级、不用升级、装不上的都走一遍
    #[test]
    #[cfg(unix)]
    fn installs_and_upgrades_over_ssh() {
        let _alone = net::FAKE_SSH.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("edith-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, packages) = (root.join("远程 家"), root.join("包"));
        std::fs::create_dir_all(&packages).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let fake = root.join("ssh");
        std::fs::write(&fake, format!("#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\necho 欢迎登录\nHOME='{}' exec sh -c \"$3\"\n", home.display())).unwrap();
        std::process::Command::new("chmod").arg("+x").arg(&fake).status().unwrap();
        let pack = |tag: &str, body: &str| {
            let name = format!("edith-{tag}-{}", net::here().unwrap());
            std::fs::create_dir_all(root.join(&name)).unwrap();
            std::fs::write(root.join(&name).join("edith"), body).unwrap();
            let done = std::process::Command::new("tar").arg("-czf").arg(packages.join(format!("{name}.tar.gz"))).arg("-C").arg(&root).arg(&name).status().unwrap();
            assert!(done.success());
        };
        unsafe {
            std::env::set_var("EDITH_SSH", &fake);
            std::env::set_var("EDITH_PACKAGES", &packages);
        }
        let ensure = |want| ensure(Some("那台"), want, &root, &|_| {});
        let versions = || std::fs::read_to_string(home.join(".edith/bin/.versions")).unwrap_or_default();
        pack("v0.1.9", "#!/bin/sh\necho edith 9\n");
        assert_eq!(ensure(Want::Upgrade), Ok(None), "没装的不算升级");
        assert_eq!(ensure(Want::Install), Ok(Some("v0.1.9".into())));
        std::fs::write(home.join(".edith/bin/.versions"), "edith-friday v0.12.0\nedith v0.1.9\n").unwrap();
        assert_eq!(ensure(Want::Upgrade), Ok(None));
        pack("v0.1.10", "#!/bin/sh\necho edith 10\n");
        assert_eq!(ensure(Want::Upgrade), Ok(Some("v0.1.10".into())));
        assert_eq!(versions(), "edith-friday v0.12.0\nedith v0.1.10\n");
        // 跑不起来的不换上，旧的留着，也不留半截
        pack("v0.1.11", "#!/bin/sh\necho 缺库 >&2\nexit 1\n");
        let error = ensure(Want::Upgrade).unwrap_err();
        assert!(error.contains("缺库"), "{error}");
        assert!(std::fs::read_to_string(home.join(".edith/bin/edith")).unwrap().contains("edith 10"));
        let left: Vec<_> = std::fs::read_dir(home.join(".edith/bin")).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).filter(|n| n.contains("stage")).collect();
        assert!(left.is_empty(), "{left:?}");
        // 自己编的（没记版本）不动
        std::fs::write(home.join(".edith/bin/.versions"), "").unwrap();
        assert_eq!(ensure(Want::Upgrade), Ok(None));
        let _ = std::fs::remove_dir_all(&root);
    }
}
