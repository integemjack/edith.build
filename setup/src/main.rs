//! Windows 的安装程序（EDITH-…-setup.exe）的外壳：自己后面接着压好的程序，解到临时目录，起里面的
//! edith-desktop.exe --install 来装（src/setup/windows.rs，窗口也是它画的），等它完了把临时目录删掉。参数原样带过去。
//! 打包：edith-setup --pack <装着程序的目录> <出到哪>
#![cfg_attr(windows, windows_subsystem = "windows")]
#![allow(clippy::disallowed_methods)]

use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Error, Read, Result, Seek, SeekFrom, Write, copy};
use std::path::{Path, PathBuf};
use std::process::Command;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

/// 最后面写着压好的有多长，再是这个
const MARK: &[u8; 8] = b"EDITHSET";
const PROGRAM: &str = if cfg!(windows) { "edith-desktop.exe" } else { "edith-desktop" };

/// 每个文件：一行「大小 名字」，后面是内容
fn pack(me: &Path, dir: &Path, out: &Path) -> Result<()> {
    let mut to = BufWriter::new(File::create(out)?);
    let before = copy(&mut File::open(me)?, &mut to)?;
    let mut press = GzEncoder::new(to, Compression::best());
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    files.sort();
    for path in &files {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        writeln!(press, "{} {name}", path.metadata()?.len())?;
        copy(&mut File::open(path)?, &mut press)?;
    }
    let mut to = press.finish()?;
    let size = to.stream_position()? - before;
    to.write_all(&size.to_le_bytes())?;
    to.write_all(MARK)?;
    to.flush()
}

fn unpack(me: &Path, dir: &Path) -> Result<()> {
    let broken = || Error::other("安装包不完整，重新下载一次");
    let mut from = File::open(me)?;
    let end = from.seek(SeekFrom::End(-16)).map_err(|_| broken())?;
    let (mut size, mut mark) = ([0; 8], [0; 8]);
    from.read_exact(&mut size)?;
    from.read_exact(&mut mark)?;
    let size = u64::from_le_bytes(size);
    if &mark != MARK || size > end {
        return Err(broken());
    }
    from.seek(SeekFrom::Start(end - size))?;
    let mut files = BufReader::new(GzDecoder::new(from.take(size)));
    loop {
        let mut line = String::new();
        if files.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let (size, name) = line.trim_end().split_once(' ').ok_or_else(broken)?;
        let size = size.parse().map_err(|_| broken())?;
        if name.contains(['/', '\\', ':']) {
            return Err(broken());
        }
        if copy(&mut (&mut files).take(size), &mut File::create(dir.join(name))?)? != size {
            return Err(broken());
        }
    }
}

fn install(me: &Path) -> Result<i32> {
    let dir = std::env::temp_dir().join(format!("EDITH-setup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let done = unpack(me, &dir).and_then(|()| Command::new(dir.join(PROGRAM)).arg("--install").args(std::env::args_os().skip(1)).status());
    // 程序刚退，文件过一会儿才放开
    for _ in 0..20 {
        if std::fs::remove_dir_all(&dir).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Ok(done?.code().unwrap_or(1))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let done = std::env::current_exe().and_then(|me| match &args[1..] {
        [what, dir, out] if what == "--pack" => pack(&me, dir.as_ref(), out.as_ref()).map(|()| 0),
        _ => install(&me),
    });
    let code = done.unwrap_or_else(|e| {
        if !args.iter().any(|a| a.eq_ignore_ascii_case("/S")) {
            say(&format!("没装成：{e}"));
        }
        eprintln!("{e}");
        2
    });
    std::process::exit(code);
}

#[cfg(windows)]
fn say(text: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(window: usize, text: *const u16, title: *const u16, kind: u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    unsafe { MessageBoxW(0, wide(text).as_ptr(), wide("EDITH 安装程序").as_ptr(), 0x10) };
}

#[cfg(not(windows))]
fn say(_: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_and_unpacks() {
        let root = std::env::temp_dir().join(format!("edith-setup-test-{}", std::process::id()));
        let (from, to) = (root.join("装 的"), root.join("解的"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        let big: Vec<u8> = (0..300_000u32).flat_map(u32::to_le_bytes).collect();
        for (name, data) in [("edith.version", b"v1\n".as_slice()), ("a b.bin", &big), ("空的", b"")] {
            std::fs::write(from.join(name), data).unwrap();
        }
        std::fs::write(root.join("me"), "外壳").unwrap();
        let out = root.join("setup");
        pack(&root.join("me"), &from, &out).unwrap();
        assert!(std::fs::read(&out).unwrap().starts_with("外壳".as_bytes()));
        unpack(&out, &to).unwrap();
        for name in ["edith.version", "a b.bin", "空的"] {
            assert!(std::fs::read(from.join(name)).unwrap() == std::fs::read(to.join(name)).unwrap(), "{name}");
        }
        // 没下完的、没接东西的：说一声，不装
        let whole = std::fs::read(&out).unwrap();
        std::fs::write(&out, &whole[..whole.len() - 100]).unwrap();
        assert!(unpack(&out, &to).is_err() && unpack(&root.join("me"), &to).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
