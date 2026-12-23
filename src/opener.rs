//! 这里看不了的（视频、声音、PDF、Office 文档）交给系统的程序打开。
//! 只认这几类：文件多半是模型写的，程序、脚本一打开就会跑。远程的先取回来。

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::{Hit, State, brain};

/// 能交给系统打开的是什么；别的是 None
pub fn kind(path: &str) -> Option<&'static str> {
    let ext = Path::new(path).extension()?.to_str()?.to_lowercase();
    Some(match ext.as_str() {
        "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi" => "视频",
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "opus" => "声音",
        "pdf" => "PDF",
        "docx" | "xlsx" | "pptx" => "文档",
        _ => return None,
    })
}

pub fn size(bytes: u64) -> String {
    match bytes as f64 / 1048576.0 {
        mb if mb >= 1024.0 => format!("{:.1} GB", mb / 1024.0),
        mb if mb >= 0.95 => format!("{mb:.1} MB"),
        mb => format!("{:.0} KB", (mb * 1024.0).max(1.0)),
    }
}

/// 正在从那台取回来的
pub struct Fetch {
    pub path: String,
    to: PathBuf,
    file: std::fs::File,
    pub got: u64,
    pub size: u64,
    from: crate::Instant,
}

impl Fetch {
    /// dir：放在哪（一天前取的顺手清掉）
    pub fn new(path: &str, dir: &Path) -> std::io::Result<Fetch> {
        std::fs::create_dir_all(dir)?;
        for old in std::fs::read_dir(dir)?.flatten() {
            let age = old.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|age| age.as_secs() > 86_400) {
                let _ = std::fs::remove_file(old.path());
            }
        }
        let name: String = path.rsplit(['/', '\\']).next().unwrap_or("").chars().filter(|c| !c.is_control() && !"<>:\"|?*".contains(*c)).collect();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_millis());
        let to = dir.join(format!("{stamp}-{name}"));
        Ok(Fetch { path: path.into(), file: std::fs::File::create_new(&to)?, to, got: 0, size: 0, from: crate::Instant::now() })
    }

    /// 又来一截；取完了回放在哪
    pub fn take(&mut self, bytes: &[u8], size: u64) -> Result<Option<PathBuf>, String> {
        self.file.write_all(bytes).map_err(|e| format!("存不下：{e}"))?;
        self.got += bytes.len() as u64;
        self.size = size;
        match (self.got >= size, bytes.is_empty()) {
            (true, _) => Ok(Some(self.to.clone())),
            (false, true) => Err("没取全，再试一次".into()),
            _ => Ok(None),
        }
    }

    pub fn drop_it(self) {
        let _ = std::fs::remove_file(&self.to);
    }
}

/// 链接指到别处的，看真正的那个是什么
fn open_file(path: &Path) -> Result<(), String> {
    let real = std::fs::canonicalize(path).map_err(|e| format!("打不开：{e}"))?;
    if !real.is_file() || kind(&real.to_string_lossy()).is_none() {
        return Err("这个文件不能直接打开".into());
    }
    crate::open_with_system(&path.to_string_lossy());
    Ok(())
}

impl State {
    pub fn press_open(&mut self, hit: Hit) -> bool {
        if !matches!(hit, Hit::OpenFile) {
            return false;
        }
        let Some(path) = self.viewing_file().map(|v| self.brain.full(v.path())).filter(|p| kind(p).is_some()) else { return true };
        if self.place.as_ref().is_some_and(|p| p.host.is_none()) {
            if let Err(why) = open_file(Path::new(&path)) {
                self.say(why);
            }
        } else if let Some(fetch) = self.brain.fetch.take() {
            // 再点一下是停下（双击的第二下不算）；在取别的就先等它
            if fetch.path == path && fetch.from.elapsed().as_millis() > 600 {
                fetch.drop_it();
            } else if fetch.path == path {
                self.brain.fetch = Some(fetch);
            } else {
                self.say(format!("还在取「{}」，取完再开这个", fetch.path.rsplit(['/', '\\']).next().unwrap_or("")));
                self.brain.fetch = Some(fetch);
            }
        } else if let Err(why) = self.brain.fetch_file(&path, &self.places.dir().join("opened")) {
            self.say(why);
        }
        true
    }

    /// 取回来了：打开
    pub fn follow_fetch(&mut self) {
        match self.brain.fetched.take() {
            Some(Ok(at)) => {
                if let Err(why) = open_file(&at) {
                    self.say(why);
                }
            }
            Some(Err(why)) => self.say(why),
            None => {}
        }
    }

    /// 按钮上写什么
    pub fn open_label(&self, path: &str) -> Option<String> {
        let what = kind(path)?;
        let full = self.brain.full(path);
        Some(match &self.brain.fetch {
            Some(f) if f.path == full => format!("停下 · 取了 {:.0}%", f.got as f64 / f.size.max(1) as f64 * 100.0),
            _ if matches!(what, "视频" | "声音") => "播放".into(),
            _ => "打开".into(),
        })
    }
}

impl brain::Brain {
    pub fn fetch_file(&mut self, path: &str, dir: &Path) -> Result<(), String> {
        self.fetch = Some(Fetch::new(path, dir).map_err(|e| format!("存不下：{e}"))?);
        self.fetch_on();
        Ok(())
    }

    /// 等的就是这一截
    pub fn fetching(&self, path: &str, offset: u64) -> bool {
        self.fetch.as_ref().is_some_and(|f| f.path == path && f.got == offset)
    }

    /// 来了一截，或者没取成
    pub fn fetch_got(&mut self, got: Result<(Vec<u8>, u64), String>) {
        let Some(fetch) = self.fetch.as_mut() else { return };
        match got.and_then(|(bytes, size)| fetch.take(&bytes, size)) {
            Ok(None) => self.fetch_on(),
            done => {
                let fetch = self.fetch.take().unwrap();
                if done.is_err() {
                    fetch.drop_it();
                }
                self.fetched = done.transpose();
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
        assert_eq!([0, 300 << 10, 12_900_000, 3 << 30].map(size), ["1 KB", "300 KB", "12.3 MB", "3.0 GB"]);
        // 名字像视频、其实指到脚本的不开
        let dir = std::env::temp_dir().join(format!("edith-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("x.sh"), "echo").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("x.sh"), dir.join("x.mp4")).unwrap();
            assert!(open_file(&dir.join("x.mp4")).is_err());
        }
        // 一截一截取；断在半路的删掉
        let mut f = Fetch::new("/那边/演:示.mp4", &dir.join("got")).unwrap();
        assert_eq!(f.take(b"abc", 5), Ok(None));
        let at = f.take(b"de", 5).unwrap().unwrap();
        assert!(at.to_string_lossy().ends_with("-演示.mp4") && std::fs::read(&at).unwrap() == b"abcde");
        assert!(f.take(b"", 9).is_err());
        f.drop_it();
        assert!(!at.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
