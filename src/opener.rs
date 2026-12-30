//! 这里看不了的（视频、声音、PDF、Office 文档）交给系统的程序打开。
//! 只认这几类：文件多半是模型写的，程序、脚本一打开就会跑。远程的先取回来；什么文件都能取回来存着。

use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::flow::Flow;
use crate::places::leaf;
use crate::{Hit, State, brain};

/// 能交给系统打开的是什么；别的是 None
pub fn kind(path: &str) -> Option<&'static str> {
    let ext = Path::new(path).extension()?.to_str()?.to_lowercase();
    Some(match ext.as_str() {
        "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi" => "视频",
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "aif" | "aiff" | "caf" => "声音",
        "pdf" => "PDF",
        "docx" | "xlsx" | "pptx" => "文档",
        _ => return None,
    })
}

/// 正在从那台取回来的
pub struct Fetch {
    pub path: String,
    to: PathBuf,
    file: std::fs::File,
    /// 取到了哪几截；放着的那头也拿着它
    pub flow: Arc<Flow>,
    /// 正等着的那一截从哪起
    asked: u64,
    pub got: u64,
    pub size: u64,
    /// 那边的什么时候改的；断过、要接着取：先看它变没变
    stamp: u64,
    resumed: bool,
    from: crate::Instant,
    /// 取回来是存着，不是打开看看
    pub keep: bool,
    /// 取完交给系统的程序，不在这里放
    pub out: bool,
    done: bool,
}

/// 没取完就不要了的（停下、换了机器、退出）：半截的删掉
impl Drop for Fetch {
    fn drop(&mut self) {
        if !self.done {
            self.flow.cut();
            let _ = std::fs::remove_file(&self.to);
        }
    }
}

/// 正在放进「下载」的：是那台的哪个文件、放好了没有
pub type Storing = (String, std::sync::mpsc::Receiver<std::io::Result<PathBuf>>);

/// 取回来了：放在哪、是那台的哪个文件、是不是要存着
pub struct Got {
    pub at: PathBuf,
    path: String,
    pub keep: bool,
    out: bool,
}

impl Fetch {
    /// 取了百分之几
    pub fn part(&self) -> f64 {
        self.got as f64 / self.size.max(1) as f64 * 100.0
    }

    /// 断了、换到同一台的别的目录：连上了接着取
    pub fn resume(&mut self) {
        self.resumed = true;
    }

    /// 刚点的：双击的第二下不算停
    pub fn just(&self) -> bool {
        self.from.elapsed().as_millis() <= 600
    }

    /// 要丢的时候怎么说它
    pub fn said(&self) -> String {
        format!("{} · 取了 {:.0}%", leaf(&self.path), self.part())
    }

    /// dir：放在哪（一天前取的顺手清掉）
    pub fn new(path: &str, dir: &Path, keep: bool) -> std::io::Result<Fetch> {
        std::fs::create_dir_all(dir)?;
        sweep(dir, 1);
        let name: String = leaf(path).chars().filter(|c| !c.is_control() && !"<>:\"|?*".contains(*c)).collect();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_millis());
        let to = dir.join(format!("{stamp}-{name}"));
        let (file, flow) = (std::fs::File::create_new(&to)?, Arc::default());
        Ok(Fetch { path: path.into(), file, to, flow, asked: 0, got: 0, size: 0, stamp: 0, resumed: false, from: crate::Instant::now(), keep, out: false, done: false })
    }

    /// 取到的先写在这，没取完也读得到
    pub fn at(&self) -> &Path {
        &self.to
    }

    /// 下一截从哪起、要多少
    pub fn next(&mut self, most: u64) -> (u64, u64) {
        let (at, len) = self.flow.next(most);
        self.asked = at;
        (at, len)
    }

    /// 等着的那一截来了；取完了回放在哪
    pub fn take(&mut self, bytes: &[u8], size: u64, stamp: u64) -> Result<Option<PathBuf>, String> {
        let full = |e: std::io::Error| format!("存不下：{e}");
        let new = (size, stamp) != (self.size, self.stamp);
        (self.size, self.stamp) = (size, stamp);
        // 断着的时候那边的变了：接上去是坏的，从头取
        if std::mem::take(&mut self.resumed) && self.got > 0 && new {
            self.file.set_len(0).map_err(full)?;
            // 放着的那头拿着的是旧的
            self.flow.cut();
            (self.flow, self.got) = (Arc::default(), 0);
            return Ok(None);
        }
        self.file.seek(SeekFrom::Start(self.asked)).and_then(|_| self.file.write_all(bytes)).map_err(full)?;
        self.flow.add(self.asked, bytes.len() as u64, size);
        (self.got, self.done) = (self.flow.got(), self.flow.whole());
        match (self.done, bytes.is_empty()) {
            (true, _) => Ok(Some(self.to.clone())),
            (false, true) => Err("没取全，再试一次".into()),
            _ => Ok(None),
        }
    }
}

/// 我们自己放东西的 dir 里，放了 days 天以上的清掉
pub fn sweep(dir: &Path, days: u64) {
    for old in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(about) = old.metadata() else { continue };
        if about.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > days * 86_400) {
            let _ = if about.is_dir() { std::fs::remove_dir_all(old.path()) } else { std::fs::remove_file(old.path()) };
        }
    }
}

/// 平时下载的东西放哪
fn downloads() -> PathBuf {
    // 能挪到别的盘
    #[cfg(windows)]
    if let Some(at) = crate::setup::windows::folder(&windows::Win32::UI::Shell::FOLDERID_Downloads) {
        return at;
    }
    // 中文的系统上叫「下载」
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Ok(said) = crate::net::command("xdg-user-dir").arg("DOWNLOAD").output() {
        let path = PathBuf::from(String::from_utf8_lossy(&said.stdout).trim());
        if path.is_absolute() {
            return path;
        }
    }
    std::env::home_dir().unwrap_or_default().join("Downloads")
}

/// 挪到 dir 里；有同名的在后面加个数，不盖掉。stay：那份正放着，留着它
fn put(at: &Path, dir: &Path, stay: bool) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    // 取的时候前面加了时间
    let name = Path::new(name.split_once('-').map_or(&*name, |n| n.1));
    let (stem, ext) = (name.file_stem().unwrap_or_default().to_string_lossy(), name.extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy())));
    let mut to = dir.join(name);
    for n in 1.. {
        if !to.exists() {
            break;
        }
        to = dir.join(format!("{stem} ({n}){ext}"));
    }
    // 不在一个盘上挪不动；放不下的别留半个
    if stay || std::fs::rename(at, &to).is_err() {
        let copied = std::fs::copy(at, &to).inspect_err(|_| drop(std::fs::remove_file(&to)));
        if !stay {
            let _ = std::fs::remove_file(at);
        }
        copied?;
    }
    Ok(to)
}

/// 链接指到别处的，看真正的那个是什么
pub fn open_file(path: &Path) -> Result<(), String> {
    let real = std::fs::canonicalize(path).map_err(|e| format!("打不开：{e}"))?;
    if !real.is_file() || kind(&real.to_string_lossy()).is_none() {
        return Err("这个文件不能直接打开".into());
    }
    crate::open_with_system(&path.to_string_lossy());
    Ok(())
}

/// 双击它会跑起来的（脚本、程序、装东西的、指到别处的）
const RUNS: &str = " command tool terminal sh bash zsh csh fish ps1 psm1 bat cmd com exe scr msi vbs vbe jse wsf wsh hta lnk url reg jar desktop scpt applescript workflow action pkg mpkg dmg app webloc inetloc fileloc appimage run py pyw rb pl ";

/// 照平时的程序打开会不会变成跑它；start 是开头那一截
fn runs(path: &Path, about: &std::fs::Metadata, start: &[u8]) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let listed = |list: &str| !ext.is_empty() && list.contains(&format!(" {ext} "));
    // 标着能跑的。移动硬盘上可能个个都标着：认得出是文档、又不是脚本的不算
    #[cfg(unix)]
    let marked = std::os::unix::fs::PermissionsExt::mode(&about.permissions()) & 0o111 != 0 && (start.starts_with(b"#!") || !listed(crate::viewer::KNOWN));
    // Windows 上 .js 双击也是跑
    #[cfg(not(unix))]
    let marked = about.is_file() && !start.is_empty() && ext == "js";
    marked || listed(RUNS)
}

/// 用平时开它的那个程序打开；会跑起来的，字的用写字的程序开，别的不开
fn outside(path: &Path) -> Result<(), String> {
    let real = std::fs::canonicalize(path).map_err(|e| format!("打不开：{e}"))?;
    let about = std::fs::metadata(&real).map_err(|e| format!("打不开：{e}"))?;
    if !about.is_file() {
        return Err("这不是一个文件".into());
    }
    let mut start = Vec::new();
    std::fs::File::open(&real).and_then(|f| std::io::Read::read_to_end(&mut std::io::Read::take(f, 8192), &mut start)).map_err(|e| format!("打不开：{e}"))?;
    if ![path, &real].iter().any(|p| runs(p, &about, &start)) {
        crate::open_with_system(&path.to_string_lossy());
        return Ok(());
    }
    if start.contains(&0) || cfg!(all(unix, not(target_os = "macos"))) {
        return Err("打开它就跑起来了，没有打开".into());
    }
    crate::edit_with_system(&path.to_string_lossy());
    Ok(())
}

impl State {
    pub fn open_outside(&mut self, path: &str) {
        if let Err(why) = outside(Path::new(path)) {
            self.say(why);
        }
    }

    pub fn press_open(&mut self, hit: Hit) -> bool {
        if !matches!(hit, Hit::OpenFile) {
            return false;
        }
        let shown = self.viewer().map(|v| v.path().to_string());
        let Some(path) = shown.map(|p| self.brain.full(&p)).filter(|p| kind(p).is_some()) else { return true };
        self.heard = (!self.in_sheet()).then(|| (crate::cards::Card::Files, path.clone()));
        self.play(&path);
        true
    }

    /// 那台机器上的取回来：打开看看，或者存着
    pub fn fetch_there(&mut self, path: &str, keep: bool) {
        if self.storing.iter().any(|s| s.0 == path) {
            return;
        }
        if let Some(mut fetch) = self.brain.fetch.take() {
            // 取来放着的也要存：接着取，取完多存一份
            let more = fetch.path == path && keep && !fetch.keep;
            // 再点一下是停下（双击的第二下不算）；放着的只是不存了。在取别的就先等它
            if fetch.path == path && !more && !fetch.just() {
                fetch.keep = false;
                self.brain.fetch = self.at_it(path).then_some(fetch);
                return;
            }
            fetch.keep |= more;
            if fetch.path != path {
                self.say(format!("还在取「{}」，取完再取这个", leaf(&fetch.path)));
            }
            self.brain.fetch = Some(fetch);
        } else if let Err(why) = self.brain.fetch_file(path, &self.places.dir().join("opened"), keep) {
            self.say(why);
        }
    }

    /// 右键点的「存到这台」：菜单上看不到取了多少，在取着的就接着取，不当成停下
    pub fn keep_there(&mut self, path: &str) {
        if let Some(fetch) = self.brain.fetch.as_mut().filter(|f| f.path == path) {
            fetch.keep = true;
            let part = fetch.part();
            return self.say(format!("正在取「{}」，{part:.0}% 了", leaf(path)));
        }
        let free = self.brain.fetch.is_none();
        self.fetch_there(path, true);
        if free && self.brain.fetch.is_some() {
            self.say(format!("正在取「{}」…", leaf(path)));
        }
    }

    /// 取回来了：打开；要存着的放进「下载」（不在一个盘上要拷，在后台做）
    pub fn follow_fetch(&mut self) {
        let done: Vec<_> = self.storing.iter().enumerate().filter_map(|(i, s)| s.1.try_recv().ok().map(|r| (i, r))).collect();
        for (i, result) in done.into_iter().rev() {
            let (path, _) = self.storing.remove(i);
            match result {
                Ok(to) => {
                    self.say(format!("存在这台的「下载」里了：{}", leaf(&to.to_string_lossy())));
                    self.brought(&path, to);
                }
                Err(e) => self.say(format!("存不下：{e}")),
            }
        }
        if let Some(got) = self.brain.fetched.take() {
            self.landed(got);
        }
    }

    /// 取回来的一个：打开、存着，没取成的说一声
    pub fn landed(&mut self, got: Result<Got, String>) {
        match got {
            Ok(got) if got.keep => {
                let ((tx, rx), proxy) = (std::sync::mpsc::channel(), self.proxy.clone());
                // 也点了用系统的程序打开的：打开它，存一份
                let stay = self.at_it(&got.path) || got.out && open_file(&got.at).is_ok();
                self.storing.push((got.path, rx));
                std::thread::spawn(move || {
                    let _ = tx.send(put(&got.at, &downloads(), stay));
                    let _ = proxy.send_event(crate::UserEvent::Wake);
                });
            }
            Ok(got) => {
                // 边取边放着的不用管；还没放起来就翻走、又翻回来了的在这里放；别的交给系统打开
                if self.at_it(&got.path) {
                    return;
                }
                if !got.out && self.stages.contains(&got.path) {
                    self.put_on_deck(got.path, got.at, None);
                } else if let Err(why) = open_file(&got.at) {
                    self.say(why);
                }
            }
            Err(why) => self.say(why),
        }
    }

    /// 退出就停了的：取完了、还没放进「下载」的
    pub fn putting(&self) -> impl Iterator<Item = String> {
        self.storing.iter().map(|s| format!("{} · 正在存", leaf(&s.0)))
    }

    /// 存到这台：按钮上写什么
    pub fn keep_label(&self, full: &str) -> String {
        // 取来放着的，不算在存
        let playing = self.brain.fetch.as_ref().is_some_and(|f| f.path == full && !f.keep);
        self.fetched_part(full).filter(|_| !playing).unwrap_or_else(|| "存到这台".into())
    }

    fn fetched_part(&self, full: &str) -> Option<String> {
        if self.storing.iter().any(|s| s.0 == full) {
            return Some("正在存…".into());
        }
        let f = self.brain.fetch.as_ref().filter(|f| f.path == full)?;
        Some(format!("停下 · {}取了 {:.0}%", if self.linked() { "" } else { "断着，" }, f.part()))
    }

    /// 按钮上写什么
    pub fn open_label(&self, path: &str) -> Option<String> {
        let what = kind(path)?;
        let full = self.brain.full(path);
        let plays = matches!(what, "视频" | "声音");
        let plain = if self.sounds(&full) { "暂停" } else if plays { "播放" } else { "打开" };
        // 能放的：点了还没放起来的、取完给系统的程序的，才说取了多少
        let waits = match self.player.as_ref().filter(|p| p.path == full) {
            Some(player) => !player.begun(),
            None => !plays || self.brain.fetch.as_ref().is_some_and(|f| f.path == full && f.out),
        };
        Some(self.fetched_part(&full).filter(|_| waits).unwrap_or_else(|| plain.into()))
    }
}

impl brain::Brain {
    pub fn fetch_file(&mut self, path: &str, dir: &Path, keep: bool) -> Result<(), String> {
        self.fetch = Some(Fetch::new(path, dir, keep).map_err(|e| format!("存不下：{e}"))?);
        self.fetch_on();
        Ok(())
    }

    /// 别处取到一半的接过来（换到同一台的另一个目录、卡片换了窗口）；没连上的连上了再取
    pub fn take_fetch(&mut self, fetch: Option<Fetch>) {
        let Some(mut fetch) = fetch else { return };
        fetch.resume();
        self.fetch = Some(fetch);
        self.fetch_on();
    }

    /// 等的就是这一截
    pub fn fetching(&self, path: &str, offset: u64) -> bool {
        self.fetch.as_ref().is_some_and(|f| f.path == path && f.asked == offset)
    }

    /// 来了一截，或者没取成
    pub fn fetch_got(&mut self, got: Result<(Vec<u8>, u64, u64), String>) {
        let Some(fetch) = self.fetch.as_mut() else { return };
        match got.and_then(|(bytes, size, stamp)| fetch.take(&bytes, size, stamp)) {
            Ok(None) => self.fetch_on(),
            done => {
                let fetch = self.fetch.take().unwrap();
                let (path, keep, out) = (fetch.path.clone(), fetch.keep, fetch.out);
                self.fetched = done.transpose().map(|got| got.map(|at| Got { at, path, keep, out }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_media_and_never_programs() {
        assert_eq!(["a/演示.MP4", "b.mp3", "c.pdf", "d.xlsx"].map(kind), [Some("视频"), Some("声音"), Some("PDF"), Some("文档")]);
        assert!(["a.sh", "a.app", "a.command", "a.exe", "a.bat", "a.html", "a.docm", "mp4", "a.mp4.exe", "a.desktop"].iter().all(|p| kind(p).is_none()));
        // 名字像视频、其实指到脚本的不开；会跑起来的不照平时的开
        let dir = std::env::temp_dir().join(format!("edith-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("x.sh"), "echo").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("x.sh"), dir.join("x.mp4")).unwrap();
            assert!(open_file(&dir.join("x.mp4")).is_err());
            use std::os::unix::fs::PermissionsExt;
            let would = |name: &str, text: &[u8], mode: u32| {
                let file = dir.join(name);
                std::fs::write(&file, text).unwrap();
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
                runs(&file, &std::fs::metadata(&file).unwrap(), text)
            };
            assert_eq!([("a.html", 0o755), ("b.pdf", 0o777), ("c.rs", 0o644), ("README", 0o644), ("d.html", 0o755)].map(|(name, mode)| would(name, if name == "d.html" { b"#!/bin/sh" } else { b"x" }, mode)), [false, false, false, false, true]);
            assert_eq!([("a.sh", 0o644), ("b.command", 0o644), ("run", 0o755), ("x.odd", 0o755), ("e.py", 0o644)].map(|(name, mode)| would(name, b"x", mode)), [true; 5]);
            would("tool", b"\xcf\xfa\0\0", 0o755);
            assert_eq!(outside(&dir.join("tool")), Err("打开它就跑起来了，没有打开".into()));
            assert_eq!(outside(&dir), Err("这不是一个文件".into()));
        }
        // 一截一截取；断在半路的删掉
        let take = |f: &mut Fetch, bytes: &[u8], size: u64, stamp: u64| {
            f.next(9);
            f.take(bytes, size, stamp)
        };
        let mut f = Fetch::new("/那边/演:示.mp4", &dir.join("got"), false).unwrap();
        assert_eq!(take(&mut f, b"abc", 5, 1), Ok(None));
        let at = take(&mut f, b"de", 5, 2).unwrap().unwrap();
        assert!(at.to_string_lossy().ends_with("-演示.mp4") && std::fs::read(&at).unwrap() == b"abcde");
        // 没取完就不要了：半截的不留
        let mut half = Fetch::new("/那边/b.mp4", &dir.join("half"), true).unwrap();
        assert!(take(&mut half, b"abc", 5, 1).is_ok() && take(&mut half, b"", 5, 1).is_err());
        assert_eq!(half.said(), "b.mp4 · 取了 60%");
        // 断过再接：没变的接着写，变了的（一样大也算）从头来
        let old = half.flow.clone();
        half.resume();
        assert_eq!((take(&mut half, b"d", 5, 1), half.got, old.gone()), (Ok(None), 4, false));
        half.resume();
        assert_eq!((take(&mut half, b"e", 5, 2), half.got), (Ok(None), 0));
        assert!(old.gone() && !half.flow.gone(), "正放着旧的那头知道");
        assert_eq!((take(&mut half, b"ABC", 4, 2), half.got), (Ok(None), 3), "只看断开后头一截：平时就在长的文件照取");
        drop(half);
        assert_eq!(std::fs::read_dir(dir.join("half")).unwrap().count(), 0);
        drop(f);
        // 存着的：名字照原来的，有同名的不盖
        let home = dir.join("下载");
        let first = put(&at, &home, false).unwrap();
        assert!(!at.exists());
        std::fs::write(&at, b"new").unwrap();
        let second = put(&at, &home, true).unwrap();
        assert_eq!((first, std::fs::read(&second).unwrap()), (home.join("演示.mp4"), b"new".to_vec()));
        assert_eq!(second, home.join("演示 (1).mp4"));
        assert!(at.exists(), "正放着的那份留着");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
