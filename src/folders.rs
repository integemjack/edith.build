//! 连远程时一层层点着选目录：起一条 ssh，那头等着念路径，念一个列一个的子目录。
//! 从头到尾就这一条连接；关掉这页、换了主机就断。

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{Receiver, channel};

use crate::gfx::Quad;
use crate::pages::Kind;
use crate::{Hit, NO_CLIP, State, install, look, net};

/// 那头跑的（在 sh -c '…' 里，不能有单引号）。每行打头的词是记号：登录脚本可能先说别的
const THERE: &str = r#"while IFS= read -r d; do case "$d" in "~") d=$HOME;; "~/"*) d=$HOME/${d#"~/"};; esac; if cd "$d" 2>/dev/null && ls >/dev/null 2>&1; then echo "EDITH-AT $(pwd)"; for f in */; do [ -d "$f" ] && echo "EDITH-IN ${f%/}"; done; echo EDITH-END; else echo EDITH-NO; fi; done"#;
/// 一层最多列几个
const MOST: usize = 500;
const ROW: f32 = 34.0;

enum Said {
    At(String, Vec<String>),
    /// 进不去
    No,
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
    child: Child,
    to: ChildStdin,
    rx: Receiver<Said>,
}

impl Folders {
    pub fn open(host: &str, dir: &str, wake: impl Fn() + Send + 'static) -> Result<Folders, String> {
        let (program, args) = install::ssh(host, &format!("sh -c '{THERE}'"));
        let mut child =
            net::command(program).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("跑不了 ssh：{e}"))?;
        let (out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let (mut at, mut dirs) = (String::new(), Vec::new());
            // 名字不一定是 UTF-8
            for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line);
                let said = match line.split_once(' ').unwrap_or((&line, "")) {
                    ("EDITH-AT", path) => {
                        (at, dirs) = (path.to_string(), Vec::new());
                        continue;
                    }
                    ("EDITH-IN", name) => {
                        dirs.push(name.to_string());
                        continue;
                    }
                    ("EDITH-END", _) => Said::At(std::mem::take(&mut at), std::mem::take(&mut dirs)),
                    ("EDITH-NO", _) => Said::No,
                    _ => continue,
                };
                if tx.send(said).is_err() {
                    return;
                }
                wake();
            }
            let mut why = String::new();
            let _ = err.read_to_string(&mut why);
            let why = why.trim().lines().last().unwrap_or("连接断了").to_string();
            if tx.send(Said::Gone(why)).is_ok() {
                wake();
            }
        });
        let to = child.stdin.take().unwrap();
        let mut folders = Folders { host: host.into(), at: String::new(), dirs: Vec::new(), note: String::new(), closed: false, locked: false, waiting: false, child, to, rx };
        folders.go(dir);
        Ok(folders)
    }

    pub fn go(&mut self, dir: &str) {
        let dir = if dir.is_empty() { "~" } else { dir };
        self.waiting = writeln!(self.to, "{}", dir.replace('\n', " ")).is_ok();
        self.note.clear();
    }

    /// 往里走一层；空的是往上
    pub fn step(&mut self, name: &str) {
        let path = if name.is_empty() { format!("{}/..", self.at) } else { format!("{}/{name}", self.at.trim_end_matches('/')) };
        self.go(&path);
    }

    /// 那头说了什么；到了新的地方回 true
    pub fn listen(&mut self) -> bool {
        let mut moved = false;
        while let Ok(said) = self.rx.try_recv() {
            self.waiting = false;
            match said {
                Said::At(at, dirs) => (self.at, self.dirs, moved) = (at, dirs, true),
                Said::No => self.note = "进不去：没有这个目录，或者没有权限".into(),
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
            Some(Kind::Place { folders, .. }) => folders.as_mut(),
            _ => None,
        }
    }

    /// 点了「浏览」：从填着的目录开始
    pub fn look_folders(&mut self, wake: impl Fn() + Send + 'static) {
        let Some(p) = self.page.as_ref().filter(|p| p.fields.len() > 1) else { return };
        let (host, dir) = (p.fields[0].text.trim().to_string(), p.fields[1].text.trim().to_string());
        if host.is_empty() {
            return self.say("先填主机，或者点下面的一台".into());
        }
        if let Some(f) = self.folders().filter(|f| f.host == host && !f.closed) {
            return f.go(&dir);
        }
        match Folders::open(&host, &dir, wake) {
            Ok(new) => {
                let p = self.page.as_mut().unwrap();
                p.scroll = 0.0;
                if let Kind::Place { folders, .. } = &mut p.kind {
                    *folders = Some(new);
                }
            }
            Err(e) => self.say(e),
        }
    }

    pub fn step_folder(&mut self, i: Option<usize>) {
        if let Some(f) = self.folders().filter(|f| !f.waiting) {
            let name = i.map_or(Some(String::new()), |i| f.dirs.get(i).cloned());
            if let Some(name) = name {
                f.step(&name);
            }
        }
    }

    /// 主机下面的目录：现在在哪、上一层、里面有哪些
    pub fn draw_folders(&mut self, x: f32, y: f32, w: f32, bottom: f32, quads: &mut Vec<Quad>) {
        let go = if self.give_note().is_some() { "看看" } else { "连接" };
        let Some(f) = self.folders() else { return };
        let moved = f.listen();
        let (at, dirs, waiting, locked) = (f.at.clone(), f.dirs.clone(), f.waiting, f.locked);
        let note = if !f.note.is_empty() {
            (f.note.clone(), look::RED)
        } else if waiting {
            (if at.is_empty() { format!("正在连 {}…", f.host) } else { "正在读…".into() }, look::DIM)
        } else if dirs.is_empty() {
            (format!("里面没有子目录，点「{go}」就用这个"), look::DIM)
        } else {
            (format!("点进要用的那个，再点「{go}」"), look::DIM)
        };
        if moved && let Some(p) = self.page.as_mut() {
            p.scroll = 0.0;
            p.fields[1].set(&at);
        }
        let left = if at.is_empty() || at == "/" { x + w } else { self.buttons(x + w, y - 4.0, &[("上一层", look::FILL2, Hit::Folder(usize::MAX))], NO_CLIP, quads) };
        let mut top = y;
        for line in crate::wrap(&note.0, 12.5, left - x - 10.0).iter().take(4) {
            self.words(line, 12.5, false, x, top + 1.0, left - x - 10.0, NO_CLIP, note.1);
            top += 19.0;
        }
        top += 13.0;
        if locked {
            self.button(x, top, "用密码登录一次", look::TINT, look::INK, Hit::OpenLogin, quads);
        }
        let clip = [x - 10.0, top, x + w + 10.0, bottom - 16.0];
        let shown = dirs.len().min(MOST);
        let mut ry = top - self.scrolled(top, clip[3], shown as f32 * ROW);
        self.card([x, ry, w, shown as f32 * ROW], ROW, clip, quads);
        for (i, name) in dirs.iter().enumerate().take(shown) {
            if ry + ROW > top && ry < clip[3] {
                let r = [x + 4.0, ry + 2.0, w - 8.0, ROW - 4.0];
                if crate::inside(r, self.mouse.0, self.mouse.1) && self.mouse.1 > top && self.mouse.1 < clip[3] {
                    quads.push(Quad::new(r[0], r[1], r[2], r[3], crate::gfx::rgba(look::FILL2, 1.0), 6.0, clip));
                }
                self.words(name, 13.5, false, x + 14.0, ry + 7.0, w - 50.0, clip, if waiting { look::DIM } else { look::INK });
                self.words("›", 15.0, false, x + w - 22.0, ry + 5.0, 14.0, clip, look::FAINT);
                self.hit_in(r, clip, Hit::Folder(i));
            }
            ry += ROW;
        }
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
        assert_eq!((at.as_str(), names.as_str()), ("/home", "-b|it's|甲 乙"));
        f.step("甲 乙");
        assert_eq!(wait(&mut f), ("/home/甲 乙".into(), "里面".into(), String::new()));
        f.step("");
        assert_eq!(wait(&mut f).0, "/home");
        f.go("~/it's");
        assert_eq!(wait(&mut f), ("/home/it's".into(), String::new(), String::new()));
        // 进不去的：留在原来那儿，说一声
        f.go("/没有这个");
        let (at, _, note) = wait(&mut f);
        assert!(at == "/home/it's" && note.contains("进不去"));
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
