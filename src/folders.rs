//! 选远程机器上的目录（弹窗，同 Friday 的）：起一条 ssh，那头等着念路径，念一个列一个的子目录，也能建新的。
//! 从头到尾就这一条连接；弹窗关掉就断。

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use crate::composer::Composer;
use crate::far::{Script, Shell, WINDOWS};
use crate::gfx::Quad;
use crate::icon::Icon;
use crate::pages::{Kind, Page};
use crate::places::Place;
use crate::text::Src;
use crate::{Hit, NO_CLIP, State, UserEvent, install, look, machines, net};

/// 那头跑的，家目录底下的说成 ~/（和菜单里记的一样，不会记成两个）。念的是目录，前面带 + 的先建出来。每行打头的词是记号：登录脚本可能先说别的
pub const THERE: Script = Script {
    sh: r#"h=${HOME%/}; while IFS= read -r d; do m=; case "$d" in "+"*) m=1; d=${d#+};; esac; case "$d" in "~") d=${h:-/};; "~/"*) d=$h/${d#"~/"};; esac; if [ "$m" ] && ! mkdir "$d" 2>/dev/null; then echo EDITH-CANT; continue; fi; if cd "$d" 2>/dev/null && ls >/dev/null 2>&1; then p=$(pwd); case "$h:$p/" in :*) ;; *:"$h"/*) p="~${p#"$h"}";; esac; echo "EDITH-AT $p"; for f in */; do [ -d "$f" ] && echo "EDITH-IN ${f%/}"; done; echo EDITH-END; else echo EDITH-NO; fi; done"#,
    // 盘符再往上是「/」：列有哪几个盘。Windows 上大脑报的都是写全的路径，这里也写全，只有家目录说成 ~
    windows: r#"$u = New-Object Text.UTF8Encoding $false
$i = Hear
$o = New-Object IO.StreamWriter ([Console]::OpenStandardOutput()), $u; $o.AutoFlush = $true
$h = $env:USERPROFILE.TrimEnd('\')
while ($null -ne ($d = $i.ReadLine())) {
  $m = $d.StartsWith('+'); if ($m) { $d = $d.Substring(1) }
  if ($d -match '^~($|[/\\])') { $d = $h + $d.Substring(1) }
  if ($d -match '^/?([A-Za-z]:)[/\\]*$') { $d = $matches[1] + '\' }
  if ($d -match '^(/+(\.\.)?|[A-Za-z]:[/\\]+\.\.)$') {
    $o.WriteLine('EDITH-AT /')
    [IO.DriveInfo]::GetDrives() | Where-Object { $_.IsReady } | ForEach-Object { $o.WriteLine('EDITH-IN ' + $_.Name.TrimEnd('\')) }
    $o.WriteLine('EDITH-END'); continue
  }
  if ($m) { try { if (Test-Path -LiteralPath $d) { throw 'x' }; [void][IO.Directory]::CreateDirectory($d) } catch { $o.WriteLine('EDITH-CANT'); continue } }
  try {
    $p = [IO.Path]::GetFullPath($d); if ($p.Length -gt 3) { $p = $p.TrimEnd('\') }
    $all = (New-Object IO.DirectoryInfo $p).GetDirectories()
    $s = $p; if ($p -eq $h) { $s = '~' }
    $o.WriteLine("EDITH-AT $s")
    foreach ($f in $all) { if (-not ($f.Attributes -band 2) -and -not $f.Name.StartsWith('.')) { $o.WriteLine('EDITH-IN ' + $f.Name) } }
    $o.WriteLine('EDITH-END')
  } catch { $o.WriteLine('EDITH-NO') }
}"#,
};
/// 一层最多列几个
const MOST: usize = 500;
const ROW: f32 = 30.0;

#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Do {
    /// 进第几个、往上一层
    Into(usize),
    Up,
    /// 写新目录的名字、不写了；建它
    New(bool),
    Make,
    /// 就选现在这个
    Take,
}

enum Said {
    At(String, Vec<String>),
    /// 进不去；建不了
    No,
    Cant,
    /// 断了，为什么
    Gone(String),
}

pub struct Folders {
    pub host: String,
    pub at: String,
    pub dirs: Vec<String>,
    note: String,
    /// 断了；断是因为要密码
    closed: bool,
    pub locked: bool,
    waiting: bool,
    /// 正在写新目录的名字
    pub making: bool,
    /// 选好了是另外加给哪段会话的；不是换过去
    pub adds: Option<String>,
    /// 照哪种 shell 说的；最后念的是哪个目录
    shell: Shell,
    asked: String,
    wake: Arc<dyn Fn() + Send + Sync>,
    child: Child,
    to: ChildStdin,
    rx: Receiver<Said>,
}

impl Folders {
    pub fn open(host: &str, dir: &str, wake: impl Fn() + Send + Sync + 'static) -> Result<Folders, String> {
        Folders::dial(host, machines::shell(host), dir, Arc::new(wake))
    }

    fn dial(host: &str, shell: Shell, dir: &str, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Folders, String> {
        let (program, args) = install::ssh(host, &shell.run(&THERE));
        let mut child =
            net::spawn(net::command(program).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())).map_err(|e| format!("跑不了 ssh：{e}"))?;
        let (out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let (tx, rx) = channel();
        let (who, up) = (host.to_string(), wake.clone());
        std::thread::spawn(move || {
            let (mut at, mut dirs) = (String::new(), Vec::new());
            // 名字不一定是 UTF-8
            for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end_matches('\r');
                let said = match line.split_once(' ').unwrap_or((line, "")) {
                    ("EDITH-AT", path) => {
                        (at, dirs) = (path.to_string(), Vec::new());
                        continue;
                    }
                    ("EDITH-IN", name) => {
                        dirs.push(name.to_string());
                        continue;
                    }
                    ("EDITH-SETUP", rest) => {
                        // Windows 上的 sh 说完这句就走：换一种再来（again）
                        if let Some(name) = rest.trim().strip_prefix("shell").map(str::trim).filter(|name| *name != WINDOWS) {
                            machines::speaks(&who, Shell::told(name));
                        }
                        continue;
                    }
                    ("EDITH-END", _) => Said::At(std::mem::take(&mut at), std::mem::take(&mut dirs)),
                    ("EDITH-NO", _) => Said::No,
                    ("EDITH-CANT", _) => Said::Cant,
                    _ => continue,
                };
                if tx.send(said).is_err() {
                    return;
                }
                up();
            }
            let mut why = Vec::new();
            let _ = err.read_to_end(&mut why);
            let why = install::legible(&why).trim().lines().last().unwrap_or("连接断了").to_string();
            if tx.send(Said::Gone(why)).is_ok() {
                up();
            }
        });
        let to = child.stdin.take().unwrap();
        let mut folders = Folders { host: host.into(), at: String::new(), dirs: Vec::new(), note: String::new(), closed: false, locked: false, waiting: false, making: false, adds: None, shell, asked: String::new(), wake, child, to, rx };
        folders.go(dir);
        Ok(folders)
    }

    pub fn go(&mut self, dir: &str) {
        let dir = if dir.is_empty() { "~" } else { dir };
        self.waiting = writeln!(self.to, "{}", dir.replace('\n', " ")).is_ok();
        self.asked = dir.into();
        self.note.clear();
    }

    /// 登录进去了、一句没说就断的，是换了一种 shell：照另一种再来一次
    fn again(&mut self) -> bool {
        let odd = self.at.is_empty() && self.shell == machines::shell(&self.host) && self.child.wait().is_ok_and(|s| s.code().is_some_and(|code| code != 255));
        let other = if self.shell.windows() { Shell::Sh } else { Shell::Cmd };
        let Some(mut new) = odd.then(|| Folders::dial(&self.host, other, &self.asked, self.wake.clone()).ok()).flatten() else { return false };
        new.adds = self.adds.take();
        *self = new;
        true
    }

    /// 往里走一层；空的是往上
    pub fn step(&mut self, name: &str) {
        let path = if name.is_empty() { format!("{}/..", self.at) } else { format!("{}/{name}", self.at.trim_end_matches('/')) };
        self.go(&path);
    }

    /// 在这一层建一个，建好了就进去；名字不能用的回 false
    fn make(&mut self, name: &str) -> bool {
        if name.contains(['/', '\n']) || [".", ".."].contains(&name) {
            self.note = "名字里不能有 /".into();
            return false;
        }
        let path = format!("+{}/{name}", self.at.trim_end_matches('/'));
        self.go(&path);
        true
    }

    /// 那头说了什么；到了新的地方回 true
    pub fn listen(&mut self) -> bool {
        let mut moved = false;
        while let Ok(said) = self.rx.try_recv() {
            self.waiting = false;
            match said {
                Said::At(at, dirs) => (self.at, self.dirs, moved) = (at, dirs, true),
                Said::No => self.note = "进不去：没有这个目录，或者没有权限".into(),
                Said::Cant => self.note = "建不了：已经有了，或者没有权限".into(),
                Said::Gone(_) if self.again() => return false,
                Said::Gone(why) => {
                    self.closed = true;
                    self.locked = install::wants_password(&why);
                    self.note = install::explain(&self.host, &why).unwrap_or_else(|| format!("连不上：{why}"));
                }
            }
        }
        moved
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl State {
    pub fn folders(&mut self) -> Option<&mut Folders> {
        match self.page.as_mut().map(|p| &mut p.kind) {
            Some(Kind::Folders(f)) => Some(f),
            _ => None,
        }
    }

    /// 弹出来选那台上的目录，从 dir 开始
    pub fn open_folders(&mut self, host: &str, dir: &str) {
        self.brain.page_error.clear();
        let proxy = self.proxy.clone();
        match Folders::open(host, dir, move || _ = proxy.send_event(UserEvent::Wake)) {
            Ok(new) => {
                let mut p = Page::new(Kind::Folders(new));
                p.fields = (0..2).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
                p.fields[0].set(dir);
                self.sheet(p);
            }
            Err(e) => self.say(e),
        }
    }

    /// 弹窗里点了什么；选好了的回那个目录
    pub fn press_folders(&mut self, what: Do) -> Option<Place> {
        let Some(Page { kind: Kind::Folders(f), fields, focus, .. }) = self.page.as_mut() else { return None };
        match what {
            Do::Into(i) if !f.waiting => {
                if let Some(name) = f.dirs.get(i).cloned() {
                    f.step(&name);
                }
            }
            Do::Up if !f.waiting => f.step(""),
            Do::New(on) => {
                (f.making, *focus) = (on, usize::from(on));
                fields[1].take();
            }
            Do::Make if !f.waiting => {
                let name = fields[1].text.trim().to_string();
                if !name.is_empty() && f.make(&name) {
                    (f.making, *focus) = (false, 0);
                    fields[1].take();
                }
            }
            Do::Take => {
                let typed = fields[0].text.trim();
                let dir = if typed.is_empty() { f.at.clone() } else { typed.to_string() };
                let (host, adds) = (f.host.clone(), f.adds.take());
                if dir.is_empty() {
                    return None;
                }
                if dir == "/" && machines::shell(&host).windows() {
                    (f.note, f.adds) = ("先点进一个盘".into(), adds);
                    return None;
                }
                self.close_page();
                if let Some(id) = adds {
                    self.brain.add_dir(&id, dir);
                    return None;
                }
                return Some(Place { host: Some(host), dir });
            }
            _ => {}
        }
        None
    }

    /// 回车：在写新目录的名字就建它；改过路径就去那里看看，没改就是选它
    pub fn enter_folders(&mut self) -> Option<Place> {
        let Some(Page { kind: Kind::Folders(f), fields, focus, .. }) = self.page.as_mut() else { return None };
        if *focus == 1 {
            return self.press_folders(Do::Make);
        }
        let typed = fields[0].text.trim().to_string();
        if typed == f.at && !f.waiting {
            return self.press_folders(Do::Take);
        }
        f.go(&typed);
        None
    }

    pub fn draw_folders(&mut self, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let Some(f) = self.folders() else { return };
        let moved = f.listen();
        let (at, dirs, waiting, locked, making) = (f.at.clone(), f.dirs.clone(), f.waiting, f.locked, f.making);
        let (does, take) = if f.adds.is_some() { ("添加", "添加这个目录") } else { ("选", "选这个目录") };
        let title = format!("{does} {} 上的目录", machines::title(&f.host));
        let (note, color) = if !f.note.is_empty() {
            (f.note.clone(), look::AMBER)
        } else if waiting {
            (if at.is_empty() { "正在连…" } else { "正在读…" }.into(), look::DIM)
        } else if dirs.is_empty() {
            ("里面没有子目录".into(), look::DIM)
        } else {
            (String::new(), look::DIM)
        };
        if moved && let Some(p) = self.page.as_mut() {
            p.scroll = 0.0;
            p.fields[0].set(&at);
        }
        let inner = (w - 80.0).min(520.0);
        // 写新目录名字的那行占单子的地方：弹窗不变高
        let more = if making { 44.0 } else { 0.0 };
        let list = (h - 220.0).clamp(140.0, 300.0) - more;
        let [x, mut y] = self.small_box(w, h, [inner + 40.0, 160.0 + list + more], &title, quads);
        let mut all: Vec<(&str, u32, Hit)> = vec![("上一层", look::FILL2, Hit::Folders(Do::Up)), ("新建目录", look::FILL2, Hit::Folders(Do::New(!making)))];
        if at.is_empty() || at == "/" {
            all.remove(0);
        }
        let left = self.buttons(x + inner, y + 4.0, &all, NO_CLIP, quads);
        self.draw_field(0, [x, y, left - x - 2.0, 36.0], "那台上的目录，如 ~/项目", NO_CLIP, quads);
        y += 44.0;
        if making {
            let left = self.buttons(x + inner, y + 4.0, &[("取消", look::FILL2, Hit::Folders(Do::New(false))), ("创建", look::TINT, Hit::Folders(Do::Make))], NO_CLIP, quads);
            self.draw_field(1, [x, y, left - x - 2.0, 36.0], "新目录叫什么", NO_CLIP, quads);
            y += more;
        }
        let r = [x, y, inner, list];
        quads.push(Quad::fill(r, look::FILL2, 10.0, NO_CLIP));
        let clip = [x, y + 4.0, x + inner, y + list - 4.0];
        // 不到一屏的话写在单子中间，出了错的写在上面
        let mut ty = y + if dirs.is_empty() { (list - 60.0) / 2.0 } else { 10.0 };
        let lines = if note.is_empty() { Vec::new() } else { crate::wrap(&note, 12.5, inner - 28.0) };
        let shows = dirs.is_empty() || color == look::AMBER;
        for line in lines.iter().take(4).filter(|_| shows) {
            self.words(line, 12.5, false, x + 14.0, ty, inner - 28.0, clip, color);
            ty += 19.0;
        }
        if locked {
            self.button(x + 14.0, ty + 8.0, "用密码登录一次", look::TINT, look::INK, Hit::OpenLogin, quads);
        }
        let top = if dirs.is_empty() || lines.is_empty() || !shows { clip[1] } else { ty + 6.0 };
        let clip = [clip[0], top, clip[2], clip[3]];
        let shown = dirs.len().min(MOST);
        let mut ry = top - self.scrolled(top, clip[3], shown as f32 * ROW);
        for (i, name) in dirs.iter().enumerate().take(shown) {
            if ry + ROW > top && ry < clip[3] {
                let r = [x + 4.0, ry, inner - 8.0, ROW];
                if self.over(r) && self.mouse.1 > top && self.mouse.1 < clip[3] {
                    quads.push(Quad::fill(r, look::FILL3, 6.0, clip));
                }
                self.text.push(Src::Icon(Icon::Folder, 15), x + 14.0, ry + 7.5, clip, look::SOFT);
                self.words(name, 13.0, false, x + 38.0, ry + 6.0, inner - 72.0, clip, if waiting { look::DIM } else { look::INK });
                self.text.push(Src::Icon(Icon::Right, 12), x + inner - 24.0, ry + 9.0, clip, look::FAINT);
                self.hit_in(r, clip, Hit::Folders(Do::Into(i)));
            }
            ry += ROW;
        }
        self.seat_rails(x + inner);
        self.end_page();
        y += list + 20.0;
        self.buttons(x + inner, y, &[("取消", look::FILL2, Hit::ClosePicker), (take, look::TINT, Hit::Folders(Do::Take))], NO_CLIP, quads);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn walks_the_other_machine_on_one_connection() {
        let _one = net::FAKE_SSH.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("edith-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["home/甲 乙/里面", "home/-b", "home/it's", "home/.藏着"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("home/文件"), "").unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let fake = root.join("ssh");
        let text = format!("#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\necho 连一次 >> '{0}/log'\necho 欢迎登录\nHOME='{0}/home' exec sh -c \"$3\"\n", root.display());
        std::fs::write(&fake, text).unwrap();
        std::process::Command::new("chmod").arg("+x").arg(&fake).status().unwrap();
        unsafe { std::env::set_var("EDITH_SSH", &fake) };
        let mut f = Folders::open("那台", "", || {}).unwrap();
        let wait = |f: &mut Folders| {
            let from = crate::Instant::now();
            while f.waiting && from.elapsed().as_secs() < 10 {
                f.listen();
                std::thread::sleep(crate::Duration::from_millis(5));
            }
            let names = f.dirs.join("|");
            (f.at.strip_prefix(&*root.to_string_lossy()).unwrap_or(&f.at).to_string(), names, f.note.clone())
        };
        let (at, mut names, _) = wait(&mut f);
        let mut sorted: Vec<&str> = names.split('|').collect();
        sorted.sort();
        names = sorted.join("|");
        assert_eq!((at.as_str(), names.as_str()), ("~", "-b|it's|甲 乙"));
        f.step("甲 乙");
        assert_eq!(wait(&mut f), ("~/甲 乙".into(), "里面".into(), String::new()));
        f.step("");
        assert_eq!(wait(&mut f).0, "~");
        f.go("~/it's");
        assert_eq!(wait(&mut f), ("~/it's".into(), String::new(), String::new()));
        // 家目录外面的照写全
        f.go("~/..");
        assert_eq!((f.waiting, wait(&mut f).0.as_str()), (true, ""));
        // 建一个就进去；已经有的、名字里有斜杠的建不了
        f.go("~");
        wait(&mut f);
        assert!(f.make("新 的"));
        assert_eq!(wait(&mut f), ("~/新 的".into(), String::new(), String::new()));
        f.step("");
        wait(&mut f);
        assert!(f.make("新 的") && !f.make("a/b"));
        f.waiting = true;
        assert!(wait(&mut f).2.contains("已经有了"));
        f.go("~/it's");
        wait(&mut f);
        // 进不去的：留在原来那儿，说一声
        f.go("/没有这个");
        let (at, _, note) = wait(&mut f);
        assert!(at == "~/it's" && note.contains("进不去"));
        drop(f);
        assert_eq!(std::fs::read_to_string(root.join("log")).unwrap().lines().count(), 1);
        std::fs::write(&fake, "#!/bin/sh\necho 'Permission denied (publickey).' >&2\nexit 255\n").unwrap();
        let mut f = Folders::open("那台", "", || {}).unwrap();
        f.waiting = true;
        assert!(wait(&mut f).2.contains("Permission denied"));
        unsafe { std::env::remove_var("EDITH_SSH") };
        let _ = std::fs::remove_dir_all(&root);
    }
}
