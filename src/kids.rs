//! Windows 上 shell 起的那些进程：在跑的是哪个，放到后台的是哪些。
//! 同 edith-friday 的 kids.rs（两份一样，一起改）。

use std::sync::Arc;
use std::time::{Duration, SystemTime};

pub struct Kid {
    pub pid: u32,
    pub name: String,
    pub began: SystemTime,
    /// 开窗口的程序、另开了一个控制台的：shell 不等它，终端关了也照跑
    pub apart: bool,
    /// Start-Job 起的
    pub job: bool,
    /// 一直开着，完了还问得到退出码
    pub held: Option<Arc<Open>>,
}

#[cfg(not(windows))]
pub struct Open;

/// 文件是什么时候写的、进程是什么时候起的，记得没那么准
const LAG: Duration = Duration::from_millis(20);

/// 在跑的是哪个，放到后台的是哪些。on：还没跑完的那行是什么时候打的，停在提示符上是 None；
/// shell：别的都没有，就是它自己在忙；before：头一回打字之前就有的
pub fn sort(kids: Vec<Kid>, on: Option<SystemTime>, shell: u32, before: &[u32]) -> (Option<u32>, Vec<Kid>) {
    let (new, old): (Vec<Kid>, Vec<Kid>) = kids.into_iter().filter(|k| !k.apart).partition(|k| on.is_some_and(|at| k.began + LAG >= at));
    let front = on.map(|_| new.iter().min_by_key(|k| k.began).map_or(shell, |k| k.pid));
    (front, old.into_iter().filter(|k| !before.contains(&k.pid)).collect())
}

/// 这个 exe 是不是开窗口的
fn windowed(exe: &[u8]) -> Option<bool> {
    let at = u32::from_le_bytes(exe.get(0x3c..0x40)?.try_into().ok()?) as usize;
    let kind = exe.get(at..at + 4).filter(|head| *head == b"PE\0\0").and_then(|_| exe.get(at + 24 + 68..at + 24 + 70))?;
    Some(kind == [2, 0])
}

#[cfg(windows)]
pub use system::{Open, all, name, stop};

#[cfg(windows)]
mod system {
    use std::ffi::c_void;
    use std::io::Read;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::{Kid, windowed};

    type Handle = *mut c_void;

    #[repr(C)]
    struct Entry {
        size: u32,
        usage: u32,
        pid: u32,
        heap: usize,
        module: u32,
        threads: u32,
        parent: u32,
        priority: i32,
        flags: u32,
        exe: [u16; 260],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, entry: *mut Entry) -> i32;
        fn Process32NextW(snapshot: Handle, entry: *mut Entry) -> i32;
        fn OpenProcess(access: u32, inherit: i32, process: u32) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn GetProcessTimes(process: Handle, began: *mut u64, ended: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
        fn QueryFullProcessImageNameW(process: Handle, flags: u32, name: *mut u16, size: *mut u32) -> i32;
        fn TerminateProcess(process: Handle, code: u32) -> i32;
        fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(process: Handle, class: i32, data: *mut c_void, size: u32, got: *mut u32) -> i32;
    }

    #[derive(Debug)]
    pub struct Open(Handle);

    // 把手哪个线程用都行
    unsafe impl Send for Open {}
    unsafe impl Sync for Open {}

    impl Open {
        /// 完了的才有
        pub fn code(&self) -> Option<i32> {
            let mut code = 0;
            // 259：还在跑（STILL_ACTIVE）
            (unsafe { GetExitCodeProcess(self.0, &mut code) } != 0 && code != 259).then_some(code as i32)
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// 都有哪些进程：编号、谁起的、程序名
    pub fn table() -> Vec<(u32, u32, String)> {
        let mut all = Vec::new();
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(2, 0);
            if snapshot as isize == -1 {
                return all;
            }
            let snapshot = Open(snapshot);
            let mut entry: Entry = std::mem::zeroed();
            entry.size = size_of::<Entry>() as u32;
            let mut more = Process32FirstW(snapshot.0, &mut entry) != 0;
            while more {
                let name = entry.exe;
                let end = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
                all.push((entry.pid, entry.parent, String::from_utf16_lossy(&name[..end]).to_lowercase()));
                more = Process32NextW(snapshot.0, &mut entry) != 0;
            }
        }
        all
    }

    fn open(pid: u32, access: u32) -> Option<Open> {
        let process = unsafe { OpenProcess(access, 0, pid) };
        (!process.is_null()).then_some(Open(process))
    }

    /// 只问几样（PROCESS_QUERY_LIMITED_INFORMATION）
    const ASK: u32 = 0x1000;

    fn began(process: &Open) -> Option<SystemTime> {
        let mut times = [0u64; 4];
        let [began, ended, kernel, user] = &mut times;
        // 从 1601 年起，100 纳秒一格
        (unsafe { GetProcessTimes(process.0, began, ended, kernel, user) } != 0).then_some(())?;
        let since = times[0].checked_sub(116_444_736_000_000_000)?;
        Some(UNIX_EPOCH + Duration::new(since / 10_000_000, (since % 10_000_000) as u32 * 100))
    }

    /// 它的命令行
    fn line(process: &Open) -> Option<String> {
        let (mut data, mut got) = (vec![0usize; 8192], 0);
        let size = size_of_val(&data[..]);
        // 前两格是长度、字在哪；字跟在后面
        if unsafe { NtQueryInformationProcess(process.0, 60, data.as_mut_ptr().cast(), size as u32, &mut got) } < 0 {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u16>(), size / 2) };
        let head = 2 * size_of::<usize>() / 2;
        Some(String::from_utf16_lossy(bytes.get(head..head + bytes[0] as usize / 2)?))
    }

    /// Start-Job 起的：藏着自己的控制台，可 shell 没了它也没了
    fn job(process: &Open, name: &str) -> bool {
        ["powershell.exe", "pwsh.exe"].contains(&name) && line(process).is_some_and(|l| l.split_whitespace().any(|w| w == "-s"))
    }

    /// 看不到程序的（别的用户的、商店里的）也算：不在这个终端里
    fn apart(process: &Open) -> bool {
        let (mut path, mut size) = ([0u16; 1024], 1024);
        if unsafe { QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut size) } == 0 {
            return true;
        }
        let mut head = Vec::new();
        let read = std::fs::File::open(String::from_utf16_lossy(&path[..size as usize])).and_then(|file| file.take(4096).read_to_end(&mut head));
        read.is_err() || windowed(&head).unwrap_or(false)
    }

    /// shell 起过、还在的
    pub fn all(shell: u32) -> Vec<Kid> {
        let table = table();
        // 编号会重用：比它还早的不是它起的
        let Some(first) = open(shell, ASK).and_then(|p| began(&p)) else { return Vec::new() };
        let kid = |(pid, _, name): &(u32, u32, String)| {
            let process = open(*pid, ASK)?;
            let own = table.iter().any(|(_, parent, name)| parent == pid && ["conhost.exe", "openconsole.exe"].contains(&name.as_str()));
            let job = own && job(&process, name);
            let apart = if own { !job } else { apart(&process) };
            Some(Kid { pid: *pid, name: name.strip_suffix(".exe").unwrap_or(name).into(), began: began(&process)?, apart, job, held: Some(Arc::new(process)) })
        };
        table.iter().filter(|(pid, parent, _)| *parent == shell && *pid != shell).filter_map(kid).filter(|k| k.began >= first).collect()
    }

    pub fn name(pid: u32) -> Option<String> {
        let (_, _, name) = table().into_iter().find(|one| one.0 == pid)?;
        Some(name.strip_suffix(".exe").unwrap_or(&name).into())
    }

    /// 让 shell 起的这一个停下，连它起的
    pub fn stop(shell: u32, pid: u32) {
        if !all(shell).iter().any(|k| k.pid == pid && !k.apart) {
            return;
        }
        let table = table();
        let mut group = vec![pid];
        let mut at = 0;
        while let Some(parent) = group.get(at).copied() {
            let first = open(parent, ASK).and_then(|p| began(&p));
            let own = |pid: u32| open(pid, ASK).and_then(|p| began(&p)) >= first;
            let more: Vec<u32> = table.iter().filter(|(pid, of, _)| *of == parent && !group.contains(pid) && own(*pid)).map(|(pid, ..)| *pid).collect();
            group.extend(more);
            at += 1;
        }
        // PROCESS_TERMINATE
        for process in group.into_iter().filter_map(|pid| open(pid, 1)) {
            unsafe { TerminateProcess(process.0, 1) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_front_from_behind() {
        let at = |secs: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
        let kid = |pid: u32, began: u64, apart: bool| Kid { pid, name: format!("k{pid}"), began: at(began), apart, job: false, held: None };
        let sorted = |on: Option<u64>| {
            let kids = vec![kid(4, 40, false), kid(3, 30, false), kid(2, 20, false), kid(1, 10, false), kid(9, 35, true)];
            let (front, behind) = sort(kids, on.map(at), 100, &[1]);
            (front, behind.into_iter().map(|k| k.pid).collect::<Vec<_>>())
        };
        // 停在提示符上：剩下的都是放到后台的。开窗口的、头一回打字之前就有的不算
        assert_eq!(sorted(None), (None, vec![4, 3, 2]));
        // 打了以后才起的是它在跑的，先起的那个领头；都没有就是 shell 自己在忙
        assert_eq!(sorted(Some(30)), (Some(3), vec![2]));
        assert_eq!(sorted(Some(36)), (Some(4), vec![3, 2]));
        assert_eq!(sorted(Some(50)), (Some(100), vec![4, 3, 2]));
    }

    #[test]
    fn knows_a_windowed_program() {
        let exe = |kind: u8| {
            let mut exe = vec![0; 300];
            exe[0x3c] = 0x80;
            exe[0x80..0x84].copy_from_slice(b"PE\0\0");
            exe[0x80 + 24 + 68] = kind;
            exe
        };
        assert_eq!([windowed(&exe(2)), windowed(&exe(3)), windowed(b"MZ"), windowed(&[0xff; 300])], [Some(true), Some(false), None, None]);
    }

    /// 自己起的几个：命令行的、开窗口的、另开控制台的、PowerShell 的后台任务；停下连它起的一起
    #[cfg(windows)]
    #[test]
    fn sees_real_ones() {
        use std::os::windows::process::CommandExt;
        let me = std::process::id();
        let quiet = |c: &mut std::process::Command, input: std::process::Stdio| crate::net::spawn(c.stdin(input).stdout(std::process::Stdio::null())).unwrap();
        let null = std::process::Stdio::null;
        // 自己没有控制台时，起的命令行程序会另开一个
        let _ = unsafe { windows::Win32::System::Console::AllocConsole() };
        let mut plain = quiet(std::process::Command::new("cmd").args(["/c", "ping -n 60 127.0.0.1 > nul"]), null());
        let mut window = quiet(&mut std::process::Command::new("charmap"), null());
        let mut own = quiet(std::process::Command::new("ping").args(["-n", "60", "127.0.0.1"]).creation_flags(0x0800_0000), null());
        let mut job = quiet(std::process::Command::new("powershell").args(["-s", "-NoLogo", "-NoProfile"]).creation_flags(0x0800_0000), std::process::Stdio::piped());
        std::thread::sleep(Duration::from_secs(3));
        let kids = all(me);
        let has = |pid: u32| kids.iter().find(|k| k.pid == pid).map(|k| (k.name.as_str(), k.apart, k.began.elapsed().is_ok_and(|age| age.as_secs() < 60)));
        let seen = [has(plain.id()), has(window.id()), has(own.id()), has(job.id())];
        let under = || system::table().iter().filter(|(_, of, name)| *of == plain.id() && name == "ping.exe").count();
        let before = under();
        stop(me, plain.id());
        stop(me, window.id());
        // 说了结束，过一会儿才从表里去掉
        let since = std::time::Instant::now();
        while under() > 0 && since.elapsed().as_secs() < 10 {
            std::thread::sleep(Duration::from_millis(50));
        }
        let left = under();
        let still = window.try_wait().unwrap().is_none();
        for one in [&mut plain, &mut window, &mut own, &mut job] {
            let _ = one.kill();
            let _ = one.wait();
        }
        assert_eq!(seen, [Some(("cmd", false, true)), Some(("charmap", true, true)), Some(("ping", true, true)), Some(("powershell", false, true))]);
        assert!(before > 0 && left == 0 && still, "{before} {left} {still}");
    }
}
