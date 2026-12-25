//! 打开过的地方：本机的目录、某台机器（ssh）上的目录。一个窗口开着一个；记在这台的配置里，下次接着开上次的。

use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::machines;

/// 路径最后一段的名字：两种斜杠都认（那台可能是 Windows）
pub fn leaf(path: &str) -> &str {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("")
}

/// 读配置目录里的一份；没有、读不懂的是 None
pub fn read<T: DeserializeOwned>(file: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
}

/// 先写旁边再换上：写到一半断了不会丢掉原来的。写成了回 true
pub fn write(file: &Path, what: &impl Serialize) -> bool {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(file.parent().unwrap())?;
        let part = file.with_extension("part");
        std::fs::write(&part, serde_json::to_vec_pretty(what)?)?;
        std::fs::rename(&part, file)
    };
    write().map_err(|e| eprintln!("记不下 {}：{e}", file.display())).is_ok()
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

    /// 路径，家目录写成 ~
    pub fn short(&self) -> String {
        let home = std::env::home_dir().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
        match self.dir.strip_prefix(&home) {
            Some(rest) if self.host.is_none() && !home.is_empty() && (rest.is_empty() || rest.starts_with(['/', '\\'])) => format!("~{rest}"),
            _ => self.dir.clone(),
        }
    }

    /// 路径太长的只留后面几层：前面都差不多，后面才看得出是哪个
    pub fn brief(&self, most: usize) -> String {
        let whole = self.short();
        let long = |s: &str| s.chars().count() > most;
        if !long(&whole) {
            return whole;
        }
        let cuts = whole.char_indices().filter(|c| ['/', '\\'].contains(&c.1)).map(|c| &whole[c.0..]);
        format!("…{}", cuts.clone().find(|rest| !long(rest) && rest.len() > 1).or(cuts.last()).unwrap_or(&whole))
    }

    pub fn detail(&self) -> String {
        match &self.host {
            Some(host) => format!("{} · {}", machines::title(host), self.short()),
            None => self.short(),
        }
    }
}

/// 列在一起时叫什么：同名的后面写上一层是哪个（同 Friday）
pub fn titles(all: &[Place]) -> Vec<String> {
    let twin = |p: &Place| all.iter().filter(|o| o.name() == p.name()).count() > 1;
    let above = |p: &Place| leaf(p.dir.trim_end_matches(['/', '\\']).rsplit_once(['/', '\\']).map_or("", |d| d.0)).to_string();
    all.iter().map(|p| if twin(p) && !above(p).is_empty() { format!("{}（{}）", p.name(), above(p)) } else { p.name() }).collect()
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
        let recent = read(&file).unwrap_or_default();
        Places { file, recent }
    }

    /// 别的窗口可能也记过了：改之前先读一遍
    fn reread(&mut self) {
        if let Some(now) = read(&self.file) {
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
        write(&self.file, &self.recent);
    }

    /// 那台机器不要了：它上面的都不记了
    pub fn forget_host(&mut self, host: &str) {
        self.reread();
        self.recent.retain(|p| p.host.as_deref() != Some(host));
        write(&self.file, &self.recent);
    }

    pub fn forget(&mut self, i: usize) {
        if i < self.recent.len() {
            let gone = self.recent.remove(i);
            self.reread();
            self.recent.retain(|p| *p != gone);
            write(&self.file, &self.recent);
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
    fn tells_twins_apart() {
        let all: Vec<Place> = ["/a/web", "/b/web/", "/b/shop", "/web", "/"].iter().map(|d| Place { host: None, dir: d.to_string() }).collect();
        assert_eq!(titles(&all), ["web（a）", "web（b）", "shop", "web", "/"]);
        let brief = |dir: &str| Place { host: Some("m".into()), dir: dir.into() }.brief(10);
        assert_eq!((brief("/a/b/shop").as_str(), brief("/long/way/down/shop").as_str(), brief("/x/很长很长很长很长很长的名字").as_str()), ("/a/b/shop", "…/down/shop", "…/很长很长很长很长很长的名字"));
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
