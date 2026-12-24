//! 从文件夹装插件：把它打成 zip 交过去（装在大脑那台，那台可能不是这台）。只写够用的那点 zip 格式。

use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::{Compression, Crc, write::DeflateEncoder};

/// 一个插件最多多大：再大的多半是选错了文件夹
const LIMIT: u64 = 20 << 20;
const SKIP: [&str; 4] = [".git", "__MACOSX", "__pycache__", ".DS_Store"];

/// 填的是这台电脑上的位置（不是网址）：展开成完整的路径
pub fn local(text: &str) -> Option<PathBuf> {
    let text = text.trim().trim_matches(['"', '\'']);
    if let Some(rest) = text.strip_prefix('~') {
        let home = std::env::home_dir()?;
        return rest.is_empty().then(|| home.clone()).or_else(|| Some(home.join(rest.strip_prefix(['/', '\\'])?)));
    }
    let path = Path::new(text);
    (path.is_absolute() || text.starts_with('/')).then(|| path.to_path_buf())
}

/// (名字, zip)：文件夹打包，zip 照读
pub fn read(path: &Path) -> Result<(String, Vec<u8>), String> {
    let name = path.file_name().map_or_else(|| "plugin".into(), |n| n.to_string_lossy().into_owned());
    let meta = std::fs::metadata(path).map_err(|_| format!("这台电脑上没有 {}", path.display()))?;
    if meta.is_file() {
        if meta.len() > LIMIT {
            return Err("太大了：一个插件最多 20 MB".into());
        }
        return std::fs::read(path).map(|b| (name, b)).map_err(|e| format!("读不了：{e}"));
    }
    let mut files = Vec::new();
    walk(path, "", &mut 0, &mut files)?;
    if files.is_empty() {
        return Err("这个文件夹是空的".into());
    }
    zip(&files).map(|b| (name, b)).map_err(|e| format!("打不成包：{e}"))
}

fn walk(dir: &Path, prefix: &str, total: &mut u64, files: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("读不了 {}：{e}", dir.display()))?;
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        // 链接不跟：可能指到文件夹外面
        let Ok(kind) = e.file_type().map(|k| (k.is_dir(), k.is_file())) else { continue };
        if SKIP.contains(&name.as_str()) || kind == (false, false) {
            continue;
        }
        let inner = format!("{prefix}{name}");
        if kind.0 {
            walk(&e.path(), &format!("{inner}/"), total, files)?;
            continue;
        }
        *total += e.metadata().map_or(0, |m| m.len());
        if *total > LIMIT || files.len() > 5000 {
            return Err("太大了：一个插件最多 20 MB、五千个文件。是不是选到了外面那层文件夹".into());
        }
        files.push((inner, e.path()));
    }
    Ok(())
}

fn zip(files: &[(String, PathBuf)]) -> std::io::Result<Vec<u8>> {
    let (mut out, mut index) = (Vec::new(), Vec::new());
    for (name, path) in files {
        let bytes = std::fs::read(path)?;
        let mut crc = Crc::new();
        crc.update(&bytes);
        let mut packed = DeflateEncoder::new(Vec::new(), Compression::default());
        packed.write_all(&bytes)?;
        let packed = packed.finish()?;
        #[cfg(unix)]
        let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(path)?.permissions());
        #[cfg(not(unix))]
        let mode = 0o100644u32;
        let at = out.len() as u32;
        // 两处都有的那段：要 2.0、名字是 UTF-8、deflate、时间（1980-01-01）、校验、大小、名字多长、没有附加的
        let mut both = Vec::new();
        for n in [20u16, 0x800, 8, 0, 0x21] {
            both.extend(n.to_le_bytes());
        }
        for n in [crc.sum(), packed.len() as u32, bytes.len() as u32, name.len() as u32] {
            both.extend(n.to_le_bytes());
        }
        out.extend(b"PK\x03\x04");
        out.extend(&both);
        out.extend(name.as_bytes());
        out.extend(packed);
        index.extend(b"PK\x01\x02\x14\x03");
        index.extend(&both);
        index.extend([0; 6]);
        index.extend((mode << 16).to_le_bytes());
        index.extend(at.to_le_bytes());
        index.extend(name.as_bytes());
    }
    let (at, n) = (out.len() as u32, files.len() as u16);
    out.extend(&index);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(n.to_le_bytes());
    out.extend(n.to_le_bytes());
    out.extend((index.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0; 2]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_places_from_addresses() {
        for text in ["https://github.com/a/b", "github.com/a/b", "", "a/b", "~x"] {
            assert_eq!(local(text), None, "{text}");
        }
        assert_eq!(local(" '/a b/c' ").unwrap(), Path::new("/a b/c"));
        assert!(local("~/x").unwrap().ends_with("x") && local("~/x").unwrap().is_absolute());
    }

    /// 打的包系统自带的 tar / unzip 解得开，中文名、能不能跑都在
    #[cfg(unix)]
    #[test]
    fn packs_a_folder() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("edith-bundle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["ant/scripts", "ant/.git", "ant/__pycache__", "ant/.claude-plugin", "out"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let write = |name: &str, text: &str| std::fs::write(root.join("ant").join(name), text).unwrap();
        write(".claude-plugin/plugin.json", "{}");
        write("说明 一.md", &"甲乙丙".repeat(500));
        write("scripts/run.sh", "echo");
        write("空的", "");
        write(".git/HEAD", "x");
        write("__pycache__/a.pyc", "x");
        std::fs::set_permissions(root.join("ant/scripts/run.sh"), PermissionsExt::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("/etc", root.join("ant/外面")).unwrap();
        let (name, bytes) = read(&root.join("ant")).unwrap();
        assert_eq!(name, "ant");
        std::fs::write(root.join("a.zip"), &bytes).unwrap();
        let tool = if cfg!(target_os = "macos") { ("tar", vec!["-xf", "a.zip", "-C", "out"]) } else { ("unzip", vec!["-q", "a.zip", "-d", "out"]) };
        assert!(std::process::Command::new(tool.0).args(tool.1).current_dir(&root).status().unwrap().success());
        let mut got = Vec::new();
        walk(&root.join("out"), "", &mut 0, &mut got).unwrap();
        assert_eq!(got.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), [".claude-plugin/plugin.json", "scripts/run.sh", "空的", "说明 一.md"]);
        assert_eq!(std::fs::read_to_string(&got[3].1).unwrap(), "甲乙丙".repeat(500));
        assert_eq!(got[1].1.metadata().unwrap().permissions().mode() & 0o777, 0o755);
        // zip 照读；没有的说清楚
        assert_eq!(read(&root.join("a.zip")).unwrap(), ("a.zip".into(), bytes));
        assert!(read(&root.join("没有")).unwrap_err().contains("这台电脑上没有"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
