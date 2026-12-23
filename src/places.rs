//! 打开过的地方：本机的目录、某台机器（ssh）上的目录。一个窗口开着一个；记在这台的配置里，下次接着开上次的。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 路径最后一段的名字：两种斜杠都认（那台可能是 Windows）
pub fn leaf(path: &str) -> &str {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("")
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Place {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub dir: String,
}

impl Place {
    /// 目录名（家目录、根目录就写它自己）
    pub fn name(&self) -> String {
        let last = leaf(&self.dir);
        if last.is_empty() { self.dir.clone() } else { last.to_string() }
    }

    pub fn detail(&self) -> String {
        let home = std::env::home_dir().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
        let dir = match self.dir.strip_prefix(&home) {
            Some(rest) if self.host.is_none() && !home.is_empty() && (rest.is_empty() || rest.starts_with(['/', '\\'])) => format!("~{rest}"),
            _ => self.dir.clone(),
        };
        match &self.host {
            Some(host) => format!("{host} · {dir}"),
            None => dir,
        }
    }
}

pub struct Places {
    file: PathBuf,
    pub recent: Vec<Place>,
}

impl Places {
    /// dir：配置放哪（测试用；平时按系统的习惯）
    pub fn load(dir: Option<&str>) -> Places {
        let home = std::env::home_dir().unwrap_or_default();
        let dir = dir.map(PathBuf::from).unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                home.join("Library/Application Support/EDITH Desktop")
            } else if cfg!(windows) {
                std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or(home).join("EDITH Desktop")
            } else {
                std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or(home.join(".config")).join("edith-desktop")
            }
        });
        let file = dir.join("places.json");
        let recent = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Places { file, recent }
    }

    /// 别的窗口可能也记过了：改之前先读一遍
    fn reread(&mut self) {
        if let Some(now) = std::fs::read_to_string(&self.file).ok().and_then(|t| serde_json::from_str(&t).ok()) {
            self.recent = now;
        }
    }

    /// 配置放哪（下载的包也放这）
    pub fn dir(&self) -> PathBuf {
        self.file.parent().map(PathBuf::from).unwrap_or_default()
    }

    /// 连上了：挪到最前面，最多记 20 个
    pub fn opened(&mut self, place: &Place) {
        if self.recent.first() == Some(place) {
            return;
        }
        self.reread();
        self.recent.retain(|p| p != place);
        self.recent.insert(0, place.clone());
        self.recent.truncate(20);
        self.save();
    }

    pub fn forget(&mut self, i: usize) {
        if i < self.recent.len() {
            let gone = self.recent.remove(i);
            self.reread();
            self.recent.retain(|p| *p != gone);
            self.save();
        }
    }

    /// 选的哪套配色（没选过是空的）
    pub fn scheme(&self) -> String {
        std::fs::read_to_string(self.dir().join("look")).map(|t| t.trim().to_string()).unwrap_or_default()
    }

    pub fn keep_scheme(&self, name: &str) {
        let _ = std::fs::create_dir_all(self.dir());
        if let Err(e) = std::fs::write(self.dir().join("look"), name) {
            eprintln!("记不下配色：{e}");
        }
    }

    fn save(&self) {
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(self.file.parent().unwrap())?;
            // 先写旁边再换上：写到一半断了不会丢掉原来的
            let part = self.file.with_extension("part");
            std::fs::write(&part, serde_json::to_vec_pretty(&self.recent)?)?;
            std::fs::rename(&part, &self.file)
        };
        if let Err(e) = write() {
            eprintln!("记不下打开过的目录：{e}");
        }
    }
}

/// ~/.ssh/config 里写了名字的机器（带通配符的、否定的不算）
pub fn ssh_hosts() -> Vec<String> {
    let text = std::fs::read_to_string(std::env::home_dir().unwrap_or_default().join(".ssh/config")).unwrap_or_default();
    hosts_in(&text)
}

fn hosts_in(config: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in config.lines() {
        let mut words = line.split(|c: char| c.is_whitespace() || c == '=').filter(|w| !w.is_empty());
        if !words.next().is_some_and(|w| w.eq_ignore_ascii_case("host")) {
            continue;
        }
        for name in words.take_while(|w| !w.starts_with('#')).map(|w| w.trim_matches('"')) {
            if !name.contains(['*', '?', '!']) && !out.iter().any(|o| o == name) {
                out.push(name.to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_the_latest_first() {
        let dir = std::env::temp_dir().join(format!("edith-places-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let at = |d: &str, h: Option<&str>| Place { host: h.map(str::to_string), dir: d.into() };
        let mut p = Places::load(dir.to_str());
        for place in [at("/a", None), at("/a", Some("m")), at("/b", None), at("/a", None)] {
            p.opened(&place);
        }
        let again = Places::load(dir.to_str());
        assert_eq!(again.recent, [at("/a", None), at("/b", None), at("/a", Some("m"))]);
        assert_eq!((at("/x/项目/", None).name(), at("/", None).name(), at("~/p", Some("m")).detail()), ("项目".into(), "/".into(), "m · ~/p".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_ssh_hosts() {
        assert_eq!(hosts_in("Host a b # 说明\n  HostName 1.2.3.4\nHost *\nhost=c\nHost !d web-?\nHost a"), ["a", "b", "c"]);
    }

    #[test]
    fn windows_do_not_undo_each_other() {
        let dir = std::env::temp_dir().join(format!("edith-places-two-{}", std::process::id()));
        let (mut a, mut b) = (Places::load(dir.to_str()), Places::load(dir.to_str()));
        let place = |dir: &str| Place { host: None, dir: dir.into() };
        a.opened(&place("/甲"));
        b.opened(&place("/乙"));
        assert_eq!(b.recent.iter().map(|p| p.dir.as_str()).collect::<Vec<_>>(), ["/乙", "/甲"]);
        // 甲那边还是老样子，删一个也不把乙那边记的冲掉
        a.forget(0);
        assert_eq!(Places::load(dir.to_str()).recent, [place("/乙")]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
