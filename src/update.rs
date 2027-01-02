//! 客户端自己的更新：每小时看一次发布，有新的就下好、核对好、解在旁边等着；没人在用、没在跑的时候自己换上再打开（`App::renews`），
//! 点了「点击更新」或者退出时也换。自己换的回到原来那段，不抢到前面来，藏着的还藏着（`Back`）。
//! 等着的时候也接着看，又有新的就换成那一版等着。
//! 设置里关了自动更新的，有新的只提一句，点了才下，下好马上换。到哪一步了写在会话列表下面和设置 › 通用 › 关于。
//! 只有打包出来的（编的时候给了 EDITH_DESKTOP_TAG）才查；开发时编的不查。
//! 核对：下载走 HTTPS，对发布里的 SHA-256；macOS 再要求签名完好、和正在跑的是同一个开发者签的；新程序先试跑 --version。
//! 用 .deb、.rpm 装的、Windows 上给所有人装的在系统目录里，自己写不了：下新的那种包，点了「点击更新」才装，密码由系统来问；
//! 窗口开着装，装好了才重开，没给密码的接着用。这种没人点不会自己换。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::cards::Card;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::icon::Icon;
use crate::text::Src;
use crate::{App, Hit, State, look, net};

pub const TAG: Option<&str> = option_env!("EDITH_DESKTOP_TAG");

/// 报给大脑、助手的版本：发布的是标签，自己编的是工程里写的
pub fn version() -> &'static str {
    TAG.map_or(env!("CARGO_PKG_VERSION"), |t| t.trim_start_matches('v'))
}

const RELEASES: &str = "https://github.com/integemjack/edith.build/releases";
const EXE: &str = if cfg!(windows) { "edith-desktop.exe" } else { "edith-desktop" };

/// 多久没人动鼠标、键盘才算没人在用；窗口在最前面的可能正看着，等久一点
const AWAY: Duration = Duration::from_secs(5 * 60);
const READING: Duration = Duration::from_secs(30 * 60);
/// 测试用：EDITH_AWAY=几秒，不等那么久
fn waits(usual: Duration) -> Duration {
    std::env::var("EDITH_AWAY").ok().and_then(|s| s.parse().ok()).map_or(usual, Duration::from_secs)
}

/// 没人用，可是还有在跑的：过多久再看
const AGAIN: Duration = Duration::from_secs(60);

/// 下好、核对过、等着换上的
#[derive(Clone, Debug)]
pub struct Ready {
    pub tag: String,
    /// 换掉哪个：macOS 是整个 .app，别的系统是程序所在的目录
    root: PathBuf,
    /// 解在旁边的临时目录、里面新的那份
    stage: PathBuf,
    fresh: PathBuf,
    /// 要管理员装的：新的那个包
    package: Option<PathBuf>,
    /// 点了「下载并更新」等着的：下好就换
    pub now: bool,
    /// 上次为什么没换成
    last: Option<String>,
}

/// 到哪一步了
#[derive(Clone, Debug, Default)]
pub enum Step {
    #[default]
    Idle,
    Checking,
    /// 已经是最新；什么时候看的（Unix 秒）
    Latest(i64),
    /// 有新的，等点了再下
    Found(String),
    /// 下了几成；说不出一共多大时是 None
    Loading(String, Option<f32>),
    Ready(Ready),
    /// 要管理员的，正在装
    Putting(String),
    Failed(String),
}

/// 叫看更新的那条线做的
pub enum Ask {
    /// 看一次（人点的：没成要说一声）
    Look,
    /// 下载，下好了就换
    Get,
    /// 下好了的，要管理员装上
    Put,
    Auto(bool),
}

/// 换新版前在哪，重新打开时照着回去
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Back {
    /// 打开着哪段；在助手那页
    open: Option<String>,
    aide: bool,
    /// 开着的卡片：智能体、文件（终端、网页的不替人开）
    tree: bool,
    files: bool,
    pub seat: Seat,
    /// 做完了还没看的：这个目录里的；各台的（空的是本机）
    unseen: HashSet<String>,
    finished: Vec<(Option<String>, HashSet<String>)>,
}

/// 窗口原来怎么放着
#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
pub enum Seat {
    /// 在最前面
    #[default]
    Front,
    /// 开着，在别的程序后面
    Behind,
    /// 收在程序坞、任务栏里
    Down,
    /// 关着窗口，只在菜单栏、托盘里
    Hidden,
}

impl Step {
    pub fn ready(&self) -> Option<&Ready> {
        if let Step::Ready(r) = self { Some(r) } else { None }
    }

    /// 在忙：按了没用
    fn busy(&self) -> bool {
        matches!(self, Step::Checking | Step::Loading(..) | Step::Putting(_))
    }

    /// 会话列表下面写的；没有要说的是 None
    pub fn news(&self) -> Option<String> {
        Some(match self {
            Step::Found(tag) => format!("有新版本 {tag}，点击下载并更新"),
            Step::Loading(tag, Some(part)) => format!("正在下载 {tag}… {:.0}%", part * 100.0),
            Step::Loading(tag, None) => format!("正在下载 {tag}…"),
            Step::Ready(r) => format!("点击更新到 {}", r.tag),
            Step::Putting(tag) => format!("正在更新到 {tag}，系统会问管理员"),
            Step::Failed(why) => format!("更新失败，点击重试：{why}"),
            Step::Idle | Step::Checking | Step::Latest(_) => return None,
        })
    }

    /// 设置里写的；auto：开着自动更新
    fn about(&self, auto: bool) -> String {
        match self {
            Step::Idle => "还没检查过".into(),
            Step::Checking => "正在检查…".into(),
            Step::Latest(at) => format!("已是最新（{} 检查）", crate::when::clock(*at, crate::when::today())),
            Step::Found(tag) => format!("有新版本 {tag}"),
            Step::Ready(r) => match &r.last {
                Some(why) => format!("{} 下好了。上次没换成：{why}", r.tag),
                None if r.package.is_some() => format!("{} 下好了，更新时要管理员同意", r.tag),
                None if auto => format!("{} 下好了，没人用、没在跑的时候自己换上", r.tag),
                None => format!("{} 下好了，不点的话退出时换上", r.tag),
            },
            Step::Failed(why) => format!("失败：{why}"),
            Step::Loading(..) | Step::Putting(_) => self.news().unwrap_or_default(),
        }
    }

    fn act(&self) -> &'static str {
        match self {
            Step::Found(_) => "下载并更新",
            Step::Ready(_) => "更新并重启",
            Step::Failed(_) => "重试",
            _ => "检查更新",
        }
    }
}

fn root() -> Result<PathBuf, String> {
    // Windows 上 canonicalize 出来的带 \\?\ 前缀，它的 tar 在那样写的目录里解不开
    let exe = std::env::current_exe().and_then(|p| if cfg!(windows) { Ok(p) } else { p.canonicalize() }).map_err(|e| e.to_string())?;
    let root = if cfg!(target_os = "macos") { exe.ancestors().nth(3).filter(|p| p.extension().is_some_and(|e| e == "app")) } else { exe.parent() };
    let root = root.ok_or("不是从安装包里跑的")?;
    if cfg!(target_os = "macos") && !root.parent().is_some_and(writable) {
        return Err("它在写不了的地方跑着：移到「应用程序」里才能自动更新".into());
    }
    Ok(root.to_path_buf())
}

/// 往这个目录里写得了
#[cfg(unix)]
pub fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn access(path: *const std::ffi::c_char, how: i32) -> i32;
    }
    const W_OK: i32 = 2;
    std::ffi::CString::new(dir.as_os_str().as_bytes()).is_ok_and(|p| unsafe { access(p.as_ptr(), W_OK) } == 0)
}

#[cfg(windows)]
fn writable(_: &Path) -> bool {
    true
}

/// 要管理员才能换的，换要用哪种包；自己写得了的没有
#[cfg(windows)]
fn packaged(root: &Path) -> Option<&'static str> {
    crate::setup::windows::for_all(root).then_some("-setup.exe")
}

/// 要管理员才能换的，换要用哪种包（tools/linux-packages.sh 装在这里）；自己写得了的没有
#[cfg(not(windows))]
fn packaged(root: &Path) -> Option<&'static str> {
    if !cfg!(target_os = "linux") || root != Path::new("/opt/edith-desktop") {
        return None;
    }
    if Path::new("/var/lib/dpkg/info/edith-desktop.list").exists() {
        return Some(".deb");
    }
    net::output(net::command("rpm").args(["-q", "edith-desktop"])).is_ok_and(|o| o.status.success()).then_some(".rpm")
}

fn stage_of(root: &Path, tag: &str) -> PathBuf {
    // 和要换的在同一个盘上，换的时候只是改名
    let name = format!("update-{}-{tag}", std::process::id());
    if cfg!(target_os = "macos") { root.with_file_name(format!(".EDITH-{name}")) } else { root.join(format!(".{name}")) }
}

fn releases() -> String {
    std::env::var("EDITH_DESKTOP_RELEASES").unwrap_or_else(|_| RELEASES.into())
}

/// 看一次有没有新的
fn check(current: &str) -> Result<Option<net::Package>, String> {
    let sums = net::text(&format!("{}/latest/download/SHA256SUMS", releases()))?;
    let platform = net::here().ok_or("没有给这种机器的包")?;
    let kind = packaged(&root()?);
    Ok(net::pick_as(&sums, "EDITH", &platform, kind.as_ref().map_or(&[".tar.gz", ".zip"], std::slice::from_ref)).filter(|p| net::older(current, &p.tag)))
}

/// 下好、核对好、解在旁边
fn get(package: &net::Package, cache: &Path, progress: impl Fn(u64, u64)) -> Result<Ready, String> {
    let root = root()?;
    let kind = packaged(&root);
    let stage = if kind.is_some() { cache.join(format!(".update-{}", std::process::id())) } else { stage_of(&root, &package.tag) };
    std::fs::create_dir_all(&stage).map_err(|e| format!("{} 写不了，自动更新不了：{e}", stage.parent().unwrap_or(&root).display()))?;
    let done = (|| {
        let file = cache.join(&package.file);
        net::download(&format!("{}/download/{}/{}", releases(), package.tag, package.file), &file, &package.sha256, progress)?;
        let ready = |fresh| Ready { tag: package.tag.clone(), root: root.clone(), stage: stage.clone(), fresh, package: kind.map(|_| file.clone()), now: false, last: None };
        let fresh = if kind.is_some_and(|k| k != ".deb") {
            return Ok(ready(stage.clone())); // 不好解开试跑。.rpm 装的时候系统会按里面写的看，安装程序就是新的那个自己在装
        } else if kind.is_some() {
            unpack_deb(&file, &stage)?
        } else {
            net::extract(&file, &stage)?;
            let _ = std::fs::remove_file(&file); // 解好了就不用留着
            std::fs::read_dir(&stage).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).find(|p| p.is_dir()).ok_or("包里是空的")?
        };
        let program = if cfg!(target_os = "macos") { fresh.join("Contents/MacOS").join(EXE) } else { fresh.join(EXE) };
        if cfg!(target_os = "macos") {
            same_signer(&root, &fresh)?;
        }
        let out = net::output(net::command(&program).arg("--version")).map_err(|e| format!("新版本跑不起来：{e}"))?;
        if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != package.tag {
            return Err(format!("新版本跑不起来：{}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(ready(fresh))
    })();
    // .deb 解开只是为了试跑
    if done.is_err() || kind.is_some() {
        let _ = std::fs::remove_dir_all(&stage);
    }
    done
}

/// .deb 解到旁边，回里面程序所在的目录
fn unpack_deb(deb: &Path, stage: &Path) -> Result<PathBuf, String> {
    let out = net::output(net::command("dpkg-deb").arg("-x").arg(deb).arg(stage)).map_err(|e| format!("跑不了 dpkg-deb：{e}"))?;
    if out.status.success() { Ok(stage.join("opt/edith-desktop")) } else { Err(format!("解不开 {}：{}", deb.display(), String::from_utf8_lossy(&out.stderr).trim())) }
}

/// 跑新的安装程序：要管理员，系统会问
#[cfg(windows)]
fn install(package: &Path, root: &Path) -> Result<(), String> {
    match crate::setup::windows::as_admin(package, &format!("/S /ALLUSERS /ADMIN /UPDATE \"/D={}\"", root.display()), || ())? {
        0 => Ok(()),
        code => Err(format!("安装程序没装成（{code}）。也可以自己双击装：{}", package.display())),
    }
}

/// 装 .deb、.rpm：要管理员，密码框是系统弹的。别的程序正装着东西就等它一会儿
#[cfg(not(windows))]
fn install(package: &Path, _: &Path) -> Result<(), String> {
    let (how, by_hand): (&[&str], _) = if package.extension().is_some_and(|e| e == "deb") {
        (&["apt-get", "-o", "DPkg::Lock::Timeout=120", "install", "-y"], "apt install")
    } else {
        // 不用 dnf、zypper：它们先刷新软件源，源慢的地方要等很久。
        // 包没有签名，新的 rpm（Fedora）不说一声就不收；下的时候对过发布里的 SHA-256
        (&["rpm", "-U", "--nosignature"], "rpm -U --nosignature")
    };
    let mut c = net::command("pkexec");
    let out = net::output(c.args(how).arg(package)).map_err(|e| format!("要管理员的密码，但是跑不了 pkexec：{e}"))?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(126) => Err("没有给密码".into()),
        Some(127) => Err(format!("没有问到管理员的密码。也可以自己装：sudo {by_hand} {}", package.display())),
        _ => Err(String::from_utf8_lossy(&out.stderr).lines().rfind(|l| !l.trim().is_empty()).unwrap_or("没说原因").trim().to_string()),
    }
}

/// 新的签名完好，而且和现在的是同一个开发者（现在的没有正式签名就只看完好）
pub fn same_signer(old: &Path, new: &Path) -> Result<(), String> {
    let ok = net::output(net::command("codesign").args(["--verify", "--strict", "--deep"]).arg(new)).map_err(|e| e.to_string())?;
    if !ok.status.success() {
        return Err(format!("新版本的签名不对：{}", String::from_utf8_lossy(&ok.stderr).trim()));
    }
    let team = |app: &Path| {
        let out = net::output(net::command("codesign").args(["-d", "--verbose=2"]).arg(app)).ok()?;
        let team = String::from_utf8_lossy(&out.stderr).lines().find_map(|l| l.strip_prefix("TeamIdentifier=").map(str::to_string))?;
        Some(team).filter(|t| t != "not set")
    };
    match (team(old), team(new)) {
        (Some(a), b) if b.as_ref() != Some(&a) => Err("新版本不是同一个开发者签的，没有用它".into()),
        _ => Ok(()),
    }
}

/// 开着时一直看：头一次等一会儿，之后每小时；到哪一步了都告诉界面，准备好了的也接着看有没有更新的。自己编的不看，回 None。last：上次为什么没换成
pub fn watch(cache: PathBuf, mut auto: bool, mut last: Option<String>, tell: impl Fn(Step) + Send + 'static) -> Option<Sender<Ask>> {
    let current = TAG?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut wait = Duration::from_secs(3);
        let mut found: Option<net::Package> = None;
        // 点了要下的没下成：再点一次还是要下
        let mut again = false;
        // 下好等着的那一版
        let mut held: Option<Ready> = None;
        loop {
            // 点了的、到点了的
            let (asked, want) = match rx.recv_timeout(wait) {
                // 下好了、要管理员的：装上再重开；没装成的点重试也到这里
                Ok(Ask::Look | Ask::Put) if held.is_some() => {
                    held.iter().for_each(|r| tell(put_in(r, &tell)));
                    continue;
                }
                Ok(Ask::Look | Ask::Put) => (true, std::mem::take(&mut again)),
                Ok(Ask::Get) => (true, true),
                Ok(Ask::Auto(on)) => {
                    auto = on;
                    // 打开时已经有新的等着：接着下
                    if !on || found.is_none() {
                        continue;
                    }
                    (false, false)
                }
                Err(RecvTimeoutError::Timeout) => (false, false),
                Err(RecvTimeoutError::Disconnected) => return,
            };
            wait = Duration::from_secs(3600);
            clean(&cache, held.as_ref().map_or("", |r| &r.tag));
            if held.is_some() && !auto {
                continue; // 关了自动下载：等着的这一版就够了
            }
            if asked && !want {
                tell(Step::Checking);
            }
            match if want && found.is_some() { Ok(found.take()) } else { check(held.as_ref().map_or(current, |r| &r.tag)) } {
                Ok(None) => {
                    found = None;
                    if held.is_none() {
                        tell(Step::Latest(now()));
                    }
                    continue;
                }
                Ok(package) => found = package,
                Err(e) => {
                    eprintln!("看有没有新版本没成功：{e}");
                    // 到点自己看的：多半是没网，下次再说
                    if asked {
                        tell(Step::Failed(e));
                    }
                    continue;
                }
            }
            let Some(package) = &found else { continue };
            if !auto && !want {
                tell(Step::Found(package.tag.clone()));
                continue;
            }
            // 已经有一版等着的不打扰，下好了直接换成新的那版
            let quiet = held.is_some();
            if !quiet {
                tell(Step::Loading(package.tag.clone(), None));
            }
            let said = std::cell::Cell::new(-1.0);
            let done = get(package, &cache, |got, all| {
                if quiet {
                    return;
                }
                let part = if all > 0 { (got as f32 / all as f32).min(1.0) } else { 0.0 };
                if part - said.get() >= 0.01 {
                    said.set(part);
                    tell(Step::Loading(package.tag.clone(), (all > 0).then_some(part)));
                }
            });
            match done {
                Ok(mut r) => {
                    (r.now, r.last) = (want, last.take());
                    tell(if want && r.package.is_some() { put_in(&r, &tell) } else { Step::Ready(r.clone()) });
                    if let Some(old) = held.replace(r) {
                        let _ = std::fs::remove_dir_all(old.stage);
                        let _ = old.package.map(std::fs::remove_file);
                    }
                    found = None;
                }
                Err(e) => {
                    eprintln!("更新没成功：{e}");
                    if quiet {
                        continue;
                    }
                    again = want;
                    tell(Step::Failed(e));
                }
            }
        }
    });
    Some(tx)
}

/// 要管理员的，窗口开着就装上：成了就重开，没成的说为什么
fn put_in(r: &Ready, tell: &impl Fn(Step)) -> Step {
    let Some(package) = &r.package else { return Step::Ready(Ready { now: true, ..r.clone() }) };
    tell(Step::Putting(r.tag.clone()));
    match install(package, &r.root) {
        Ok(()) => {
            let _ = std::fs::remove_file(package);
            Step::Ready(Ready { now: true, ..r.clone() })
        }
        Err(e) => {
            eprintln!("更新没成功：{e}");
            Step::Failed(e)
        }
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// 没换上就断了的（电脑重启、程序被结束）留下的，过一天删；下载来的包过一个月删；held 是等着的那一版，不动。
/// Windows 上还有上次换下来、当时在跑着删不掉的
fn clean(cache: &Path, held: &str) {
    const DAY: Duration = Duration::from_secs(24 * 3600);
    let ours = |name: &str| !held.is_empty() && name.contains(held);
    sweep(cache, DAY * 30, |name| !ours(name));
    let Ok(root) = root() else { return };
    let beside = if cfg!(target_os = "macos") { root.parent().unwrap_or(&root) } else { &root };
    // 放在「下载」里跑的：翻那里系统会来问，不翻
    if cfg!(target_os = "macos") && !beside.components().any(|c| c.as_os_str() == "Applications") {
        return;
    }
    sweep(beside, DAY, |name| [".update-", ".EDITH-update-", ".EDITH-move-"].iter().any(|p| name.starts_with(p)) && !ours(name));
    if cfg!(windows) {
        sweep(&root, Duration::ZERO, |name| name.ends_with(".old"));
    }
}

/// dir 里名字对得上、放了这么久的都删掉
fn sweep(dir: &Path, age: Duration, which: impl Fn(&str) -> bool) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| which(&e.file_name().to_string_lossy())) {
        if e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default() >= age) {
            let _ = if e.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
        }
    }
}

/// Windows 上刚写好的、刚退的程序常被杀毒软件扫着一两秒，这时改不了名、删不掉：等一会儿再试
pub fn patient(mut act: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        match act() {
            // 拒绝访问、别的程序正用着
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33)) && Instant::now() < until => std::thread::sleep(Duration::from_millis(200)),
            done => return done,
        }
    }
}

fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    patient(|| std::fs::rename(from, to))
}

/// to 换成 new；原来的挪到 aside，没换成就挪回来
pub fn swap(new: &Path, to: &Path, aside: &Path) -> Result<(), String> {
    let had = to.exists();
    if had {
        rename(to, aside).map_err(|e| format!("换不下 {}：{e}", to.display()))?;
    }
    rename(new, to).map_err(|e| {
        if had {
            let _ = rename(aside, to);
        }
        format!("换不上 {}：{e}", to.display())
    })
}

/// 把 fresh 里的一个一个换进 root：目录里可能有用户自己放的东西，不整个挪
pub fn put(fresh: &Path, root: &Path) -> Result<(), String> {
    let mut names: Vec<_> = std::fs::read_dir(fresh).map_err(|e| e.to_string())?.flatten().map(|e| e.file_name()).collect();
    names.sort_by_key(|n| n == EXE); // 界面的程序最后换：换到一半断了，下次开的还是旧的，再换一遍
    for name in names {
        let aside = root.join(format!("{}.old", name.to_string_lossy()));
        let _ = std::fs::remove_file(&aside);
        swap(&fresh.join(&name), &root.join(&name), &aside)?;
        let _ = std::fs::remove_file(&aside); // Windows 上还在跑的删不掉，下次开时删
    }
    Ok(())
}

impl Ready {
    /// 退出时换上；没换成的恢复原样
    pub fn apply(&self) -> Result<(), String> {
        if self.package.is_some() {
            return Ok(()); // 点了的已经装好了（put_in）；只是退出的不弹密码框，下次开时下好的还在
        }
        let done = if cfg!(target_os = "macos") { swap(&self.fresh, &self.root, &self.stage.join("old")) } else { put(&self.fresh, &self.root) };
        let _ = std::fs::remove_dir_all(&self.stage);
        #[cfg(windows)]
        if done.is_ok() {
            crate::setup::windows::updated(&self.root, &self.tag);
        }
        done
    }

    /// 再打开，回到原来的样子；没换成的开的还是旧的，让它说一声为什么。front：到最前面来
    pub fn relaunch(&self, failed: Option<&str>, front: bool) {
        let mut c = if cfg!(target_os = "macos") { net::command("open") } else { net::command(self.root.join(EXE)) };
        if cfg!(target_os = "macos") {
            c.args(if front { &["-n"][..] } else { &["-n", "-g"] }).arg(&self.root).arg("--args");
        }
        c.arg("--back");
        if let Some(why) = failed {
            c.args(["--update-failed", why]);
        }
        if let Err(e) = net::spawn(&mut c) {
            eprintln!("起不来新版本：{e}");
        }
    }
}

impl App {
    /// 新版下好了，没人在用、没在跑的：自己换上再打开。这会儿还不行的回什么时候再看
    pub fn renews(&mut self) -> Option<Instant> {
        // 开着好几个窗口的不替人关：再打开只有一个
        let [st] = &mut self.windows[..] else { return None };
        // 要管理员的等人点；上次没换成的别一遍遍试
        st.update.ready().filter(|r| r.package.is_none() && r.last.is_none())?;
        if st.quits.is_some() || st.relaunch || !st.kept.borrow().updates() {
            return None;
        }
        let due = st.stirred + waits(if st.focused { READING } else { AWAY });
        let now = Instant::now();
        if due > now {
            return Some(due);
        }
        if st.in_use() || crate::ask::holds() {
            return Some(now + waits(AGAIN));
        }
        eprintln!("没人在用，自己换上新版");
        st.quits = Some((true, false));
        self.unasked = true;
        None
    }
}

impl State {
    /// 换新版会打断的：在跑的会话、开着的终端、说着的话、放着的影音、打开着的弹窗
    fn in_use(&self) -> bool {
        let b = &self.brain;
        // 等你点头、等你回答的不算：大脑记着，换完还在
        let waits = |id: &str| b.approvals.iter().any(|a| a.session == id) || b.questions.iter().any(|q| q.session == id);
        let works = b.summaries.iter().any(|s| s.working && !waits(&s.id)) || self.aide.board.working().0 > 0 || b.afar.1.iter().any(|t| t.board.working().0 > 0);
        let says = self.dictation.is_some() || self.reading.is_some() || self.player.as_ref().is_some_and(|p| p.on()) || !self.aide.idles();
        let open = self.covered() || self.menu.is_some() || self.popup.is_some() || self.editing.is_some() || self.setup.is_some() || self.window.fullscreen().is_some();
        let dials = b.has_conn() && !b.connected();
        works || says || open || dials || b.fetch.is_some() || crate::peek::any()
    }

    /// 要重新打开了：记下现在在哪
    pub fn leaves_from(&self) -> Back {
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        let mut finished = self.fleet.borrow().finished();
        finished.retain(|f| f.0 != host);
        finished.push((host, self.aide.board.finished.clone()));
        finished.retain(|f| !f.1.is_empty());
        Back {
            open: self.to_open().or(self.brain.current().filter(|_| !self.brain.blank()).map(str::to_string)),
            aide: self.at_aide(),
            tree: self.card_on(Card::Tree),
            files: self.card_on(Card::Files),
            seat: match () {
                _ if self.hidden => Seat::Hidden,
                _ if self.window.is_minimized() == Some(true) => Seat::Down,
                _ if self.focused => Seat::Front,
                _ => Seat::Behind,
            },
            unseen: self.brain.unseen.clone(),
            finished,
        }
    }

    /// 刚打开、还没连：回到换新版前的样子
    pub fn comes_back(&mut self, back: Back, o: &crate::Opts) {
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        for (at, ids) in back.finished {
            if at == host { self.aide.board.finished = ids } else { self.fleet.borrow_mut().left(at, ids) }
        }
        self.brain.unseen = back.unseen;
        if self.place.is_none() {
            return;
        }
        self.open_there(back.open);
        if back.tree {
            self.show_card(Card::Tree);
        }
        if back.files {
            self.show_card(Card::Files);
        }
        if back.aide {
            self.open_aide(o);
        }
    }

    /// 会话列表下面占多高
    pub fn update_high(&mut self) -> f32 {
        let Some(text) = self.update.news() else { return 0.0 };
        let lines = crate::wrap(&text, 12.5, self.side() - 74.0).len().min(3) as f32;
        18.0 + lines * 18.0 + if matches!(self.update, Step::Loading(_, Some(_))) { 10.0 } else { 0.0 }
    }

    /// 会话列表下面那一块：到哪一步了，点了更新、重试；y 是上边
    pub fn draw_update(&mut self, y: f32, quads: &mut Vec<Quad>) {
        let Some(text) = self.update.news() else { return };
        let r = [8.0, y, self.side() - 17.0, self.update_high()];
        let (failed, loading) = (matches!(self.update, Step::Failed(_)), self.update.busy());
        let over = !loading && self.over(r);
        quads.push(crate::gfx::ring(r, self.scale(), 10.0, NO_CLIP));
        if over {
            quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL3, 0.4), 10.0, NO_CLIP));
        }
        let sign = [r[0] + 10.0, y + 9.0, 18.0, 18.0];
        match () {
            _ if loading => self.shapes.spinner(sign, NO_CLIP, look::DIM),
            _ if failed => self.text.push(Src::Icon(Icon::Warn, 18), sign[0], sign[1], NO_CLIP, look::AMBER),
            _ => self.text.push(Src::Icon(Icon::Download, 18), sign[0], sign[1], NO_CLIP, look::ACCENT),
        }
        let mut lines = crate::wrap(&text, 12.5, self.side() - 74.0);
        // 原因很长：只写得下三行，全的在提示里
        if lines.len() > 3 {
            lines.truncate(3);
            lines[2].push('…');
        }
        for (i, line) in lines.iter().enumerate() {
            self.words(line, 12.5, true, r[0] + 38.0, y + 9.0 + i as f32 * 18.0, r[2] - 46.0, NO_CLIP, look::INK);
        }
        if let Step::Loading(_, Some(part)) = self.update {
            let bar = [r[0] + 38.0, y + 13.0 + lines.len() as f32 * 18.0, r[2] - 50.0, 4.0];
            quads.push(Quad::fill(bar, look::FILL3, 2.0, NO_CLIP));
            quads.push(Quad::fill([bar[0], bar[1], (bar[2] * part).max(4.0), 4.0], look::ACCENT, 2.0, NO_CLIP));
        }
        self.name(&text, r, None);
        if !loading {
            let auto = self.kept.borrow().updates();
            self.hint(&if failed { text } else { self.update.about(auto) }, r, NO_CLIP);
            self.hits.push((r, Hit::Update));
        }
    }

    /// 设置 › 通用 › 关于的头一行：版本、到哪一步了、按钮
    pub fn draw_version(&mut self, [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) {
        let about = if TAG.is_none() { "自己编的，不会自动更新".into() } else { self.update.about(self.kept.borrow().updates()) };
        let act = [(self.update.act(), if self.update.ready().is_some() { look::TINT } else { look::FILL3 }, Hit::Update)];
        let mut left = self.buttons(x + w - 14.0, y + 12.0, if TAG.is_none() || self.update.busy() { &[] } else { &act }, clip, quads);
        if let Step::Loading(_, Some(part)) = self.update {
            left -= 120.0;
            quads.push(Quad::fill([left, y + 24.0, 120.0, 4.0], look::FILL3, 2.0, clip));
            quads.push(Quad::fill([left, y + 24.0, (120.0 * part).max(4.0), 4.0], look::ACCENT, 2.0, clip));
        }
        let room = left - x - 28.0;
        self.words(&format!("EDITH 桌面版 {}", TAG.unwrap_or("开发版")), 14.0, false, x + 14.0, y + 7.0, room, clip, look::INK);
        let color = if matches!(self.update, Step::Failed(_)) { look::AMBER } else { look::FAINT };
        self.words(&about, 11.5, false, x + 14.0, y + 28.0, room, clip, color);
        if self.over([x, y, room, 52.0]) {
            self.hint(&about, [x, y, room, 52.0], clip);
        }
    }

    /// 点了那一块、那个按钮；要重启换上的回 true
    pub fn press_update(&mut self) -> bool {
        let ask = match &self.update {
            Step::Ready(r) if r.package.is_none() => return true,
            Step::Ready(_) => Ask::Put,
            Step::Found(_) => Ask::Get,
            step if step.busy() => return false,
            _ => Ask::Look,
        };
        if let Some(to) = &self.updater {
            let _ = to.send(ask);
        }
        false
    }

    pub fn switch_updates(&mut self) {
        let on = !self.kept.borrow().updates();
        self.set_updates(on);
    }

    pub fn set_updates(&mut self, on: bool) {
        self.kept.borrow_mut().set_updates(on);
        if let Some(to) = &self.updater {
            let _ = to.send(Ask::Auto(on));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_where_it_is() {
        let ready = |last: Option<&str>| {
            let p = PathBuf::from("/x");
            Step::Ready(Ready { tag: "v0.0.2".into(), root: p.clone(), stage: p.clone(), fresh: p, package: None, now: false, last: last.map(str::to_string) })
        };
        let news = |s: &Step| s.news().unwrap_or_default();
        assert_eq!((news(&Step::Idle), news(&Step::Checking), news(&Step::Latest(0))), Default::default(), "没有要说的不占地方");
        assert_eq!(news(&Step::Found("v0.0.2".into())), "有新版本 v0.0.2，点击下载并更新");
        assert_eq!(news(&Step::Loading("v0.0.2".into(), Some(0.456))), "正在下载 v0.0.2… 46%");
        assert_eq!(news(&Step::Loading("v0.0.2".into(), None)), "正在下载 v0.0.2…");
        assert_eq!(news(&Step::Failed("没网".into())), "更新失败，点击重试：没网");
        assert_eq!(news(&Step::Putting("v0.0.2".into())), "正在更新到 v0.0.2，系统会问管理员");
        assert_eq!((news(&ready(None)).as_str(), ready(None).act()), ("点击更新到 v0.0.2", "更新并重启"));
        assert_eq!((ready(None).about(true), ready(None).about(false)), ("v0.0.2 下好了，没人用、没在跑的时候自己换上".into(), "v0.0.2 下好了，不点的话退出时换上".into()));
        assert_eq!(ready(Some("盘满了")).about(true), "v0.0.2 下好了。上次没换成：盘满了");
        assert!(ready(None).ready().is_some() && Step::Checking.busy() && !Step::Failed(String::new()).busy());
    }

    #[test]
    fn swaps_files_and_leaves_the_rest() {
        let root = std::env::temp_dir().join(format!("edith-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let fresh = root.join(".update/EDITH-v2");
        std::fs::create_dir_all(&fresh).unwrap();
        for (path, text) in [(root.join(EXE), "旧"), (root.join("我的.txt"), "留着"), (fresh.join(EXE), "新"), (fresh.join("edith.version"), "v2")] {
            std::fs::write(path, text).unwrap();
        }
        put(&fresh, &root).unwrap();
        let read = |n: &str| std::fs::read_to_string(root.join(n)).unwrap();
        assert_eq!((read(EXE), read("我的.txt"), read("edith.version")), ("新".into(), "留着".into(), "v2".into()));
        assert!(!root.join(format!("{EXE}.old")).exists());
        // 断了留下的：放够久的才删，别的不动
        std::fs::create_dir_all(root.join(".update-1-v0.0.1/里面")).unwrap();
        let ours = |n: &str| n.starts_with(".update-");
        sweep(&root, Duration::from_secs(3600), ours);
        assert!(root.join(".update-1-v0.0.1").exists());
        sweep(&root, Duration::ZERO, ours);
        assert!(!root.join(".update-1-v0.0.1").exists() && root.join("我的.txt").exists());
        // 新的不见了：旧的放回去
        assert!(swap(&root.join("没有"), &root.join(EXE), &root.join("aside")).is_err());
        assert_eq!(read(EXE), "新");
        let _ = std::fs::remove_dir_all(&root);
    }
}
