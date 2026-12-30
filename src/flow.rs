//! 边取边放：那台机器上的一个文件取到了哪几截、放的那头等着哪一截。
//! 写进来的是 opener.rs，一截一截问；读的是 player.rs，读到还没取的就等着，下一截先取它。

use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

#[derive(Default)]
struct Held {
    /// 取到了的，从前往后，不挨着
    have: Vec<Range<u64>>,
    /// 一共多大；第一截来了才知道
    size: Option<u64>,
    want: Option<u64>,
    /// 最近一截到哪
    last: u64,
    /// 一秒多少字节，照几截算的
    speed: f64,
    counted: usize,
    /// 不取了，或者那边的变了、从头来
    gone: bool,
}

#[derive(Default)]
pub struct Flow {
    held: Mutex<Held>,
    moved: Condvar,
}

impl Held {
    /// at 起连着有到哪；at 那里还没有是 None
    fn end(&self, at: u64) -> Option<u64> {
        self.have.iter().find(|r| r.contains(&at)).map(|r| r.end)
    }

    /// at 起第一处没有的：从哪到哪
    fn gap(&self, at: u64) -> Range<u64> {
        let from = self.end(at).unwrap_or(at);
        let to = self.have.iter().map(|r| r.start).find(|s| *s > from).or(self.size).unwrap_or(u64::MAX);
        from..to.max(from)
    }

    fn whole(&self) -> bool {
        self.size.is_some_and(|size| self.gap(0).start >= size)
    }

    fn missing(&self, from: u64) -> u64 {
        let size = self.size.unwrap_or(0);
        let had: u64 = self.have.iter().map(|r| r.end.min(size).saturating_sub(r.start.max(from))).sum();
        size.saturating_sub(from).saturating_sub(had)
    }
}

impl Flow {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 来了一截，已经写进文件了
    pub fn add(&self, at: u64, len: u64, size: u64) {
        let mut h = self.held();
        (h.size, h.last) = (Some(size), at + len);
        if len > 0 {
            // 接得上的并成一截
            let mut new = at..at + len;
            h.have.retain(|r| {
                let apart = r.end < new.start || r.start > new.end;
                if !apart {
                    new = new.start.min(r.start)..new.end.max(r.end);
                }
                apart
            });
            let i = h.have.partition_point(|r| r.start < new.start);
            h.have.insert(i, new);
        }
        h.want = h.want.filter(|w| h.end(*w).is_none());
        drop(h);
        self.moved.notify_all();
    }

    /// 下一截取哪：等着的先取；不然接着刚取的往后，后面有了的回头补前面的
    pub fn next(&self, most: u64) -> (u64, u64) {
        let h = self.held();
        let size = h.size.unwrap_or(u64::MAX);
        let gap = [h.want, Some(h.last), Some(0)].into_iter().flatten().map(|at| h.gap(at)).find(|g| g.start < size).unwrap_or(h.gap(0));
        (gap.start, most.min(gap.end - gap.start).max(1))
    }

    /// 这一截来得多快
    pub fn took(&self, bytes: usize, t: Duration) {
        let mut h = self.held();
        let now = bytes as f64 / t.as_secs_f64().max(0.001);
        h.speed = if h.speed > 0.0 { h.speed * 0.6 + now * 0.4 } else { now };
        h.counted += 1;
    }

    /// 头几截小，多半花在路上：还说不准多快
    pub fn unsure(&self) -> bool {
        self.held().counted < 5
    }

    /// 有人等着
    #[cfg(test)]
    pub fn wanted(&self) -> bool {
        self.held().want.is_some()
    }

    pub fn got(&self) -> u64 {
        self.held().have.iter().map(|r| r.end - r.start).sum()
    }

    pub fn whole(&self) -> bool {
        self.held().whole()
    }

    /// 不会再来了：等着的都别等
    pub fn cut(&self) {
        self.held().gone = true;
        self.moved.notify_all();
    }

    pub fn gone(&self) -> bool {
        self.held().gone
    }

    /// 取到了的几截，各在整个的几成到几成
    pub fn parts(&self) -> Vec<(f32, f32)> {
        let h = self.held();
        let size = h.size.unwrap_or(0).max(1) as f64;
        h.have.iter().map(|r| ((r.start as f64 / size) as f32, (r.end as f64 / size).min(1.0) as f32)).collect()
    }

    /// 从 at 秒放起、一共 long 秒：再等几秒，后面的就赶在放到之前取得完。0 是现在就能放，还不知道多快是 None
    pub fn wait_for(&self, at: f64, long: f64) -> Option<f64> {
        let h = self.held();
        // 不知道多长：有多少放多少
        if long <= 0.0 {
            return Some(0.0);
        }
        let from = h.size.unwrap_or(0) as f64 * (at / long).clamp(0.0, 1.0);
        let missing = h.missing(from as u64) as f64;
        if missing == 0.0 && h.size.is_some() {
            return Some(0.0);
        }
        (h.speed > 0.0).then(|| (missing / h.speed - (long - at) * 0.9).max(0.0))
    }

    /// 等到 at 那里有了（没有那么长的也算）；不取了、stop 说别等了是 None。有了的回连着到哪、一共多大
    fn wait(&self, at: u64, stop: &dyn Fn() -> bool, slow: &dyn Fn()) -> Option<(u64, u64)> {
        let mut first = true;
        loop {
            // stop、slow 要锁磁带：不能拿着这边的锁叫
            if stop() {
                return None;
            }
            {
                let mut h = self.held();
                if h.gone {
                    return None;
                }
                if let Some(size) = h.size {
                    let end = if at >= size { Some(at) } else { h.end(at) };
                    if let Some(end) = end {
                        return Some((end, size));
                    }
                }
                h.want = Some(h.want.map_or(at, |w| w.min(at)));
                if !first {
                    drop(self.moved.wait_timeout(h, Duration::from_millis(50)));
                }
            }
            if std::mem::take(&mut first) {
                slow();
            }
        }
    }

    /// 等到整个都有了
    pub fn wait_whole(&self, stop: &dyn Fn() -> bool) -> bool {
        loop {
            if stop() {
                return false;
            }
            let h = self.held();
            if h.gone || h.whole() {
                return !h.gone;
            }
            drop(self.moved.wait_timeout(h, Duration::from_millis(50)));
        }
    }
}

/// 读的那头怎么等
#[derive(Clone)]
pub struct Line {
    pub flow: Arc<Flow>,
    /// 别等了
    pub stop: Arc<dyn Fn() -> bool + Send + Sync>,
    /// 要等了，说一声
    pub slow: Arc<dyn Fn() + Send + Sync>,
    /// 读到哪了
    at: Arc<AtomicU64>,
}

impl Line {
    pub fn new(flow: Arc<Flow>, stop: impl Fn() -> bool + Send + Sync + 'static, slow: impl Fn() + Send + Sync + 'static) -> Line {
        Line { flow, stop: Arc::new(stop), slow: Arc::new(slow), at: Arc::default() }
    }

    fn wait(&self, at: u64) -> Option<(u64, u64)> {
        self.flow.wait(at, &*self.stop, &*self.slow)
    }

    /// 等到读到的地方再往后这么多也有了
    pub fn more(&self, most: u64) {
        let mut end = self.at.load(Relaxed);
        let to = end + most;
        while end < to {
            match self.wait(end) {
                Some((more, size)) if more < size => end = more,
                _ => return,
            }
        }
    }
}

/// 当一个完整的文件读：没取到的地方等着
pub struct Reader {
    line: Line,
    file: std::fs::File,
    at: u64,
    size: u64,
}

impl Reader {
    /// 要等第一截来，才知道多大
    pub fn new(line: Line, file: std::fs::File) -> Option<Reader> {
        let (_, size) = line.wait(0)?;
        Some(Reader { line, file, at: 0, size })
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let (end, _) = self.line.wait(self.at).ok_or_else(|| std::io::Error::other("不等了"))?;
        let most = (end.min(self.size) - self.at).min(buf.len() as u64) as usize;
        self.file.seek(SeekFrom::Start(self.at))?;
        let n = self.file.read(&mut buf[..most])?;
        self.at += n as u64;
        self.line.at.store(self.at, Relaxed);
        Ok(n)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.size.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| std::io::Error::other("跳到开头以前了"))?;
        Ok(self.at)
    }
}

impl symphonia::core::io::MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 先取等着的那里，再接着往后，最后回头补前面的；几截接上了算一截
    #[test]
    fn fetches_what_is_waited_for() {
        let f = Flow::default();
        assert_eq!((f.next(10), f.whole(), f.wait_for(0.0, 9.0)), ((0, 10), false, None));
        f.add(0, 10, 100);
        assert_eq!((f.next(10), f.got(), f.parts()), ((10, 10), 10, vec![(0.0, 0.1)]));
        f.held().want = Some(70);
        assert_eq!(f.next(10), (70, 10));
        f.add(70, 10, 100);
        assert_eq!(f.held().want, None);
        assert_eq!(f.next(30), (80, 20), "接着往后，不多要");
        // 等着的已经有了、后面也到头了：补前面第一处没有的，补到有的为止
        f.add(80, 20, 100);
        assert_eq!((f.next(1000), f.got(), f.whole()), ((10, 60), 40, false));
        f.add(10, 30, 100);
        assert_eq!((f.next(1000), f.parts().len()), ((40, 30), 2));
        f.add(40, 30, 100);
        assert_eq!((f.whole(), f.got(), f.parts()), (true, 100, vec![(0.0, 1.0)]));
        // 空的一截就算取完了；同一截来两回不多算
        let f = Flow::default();
        f.add(0, 0, 0);
        assert!(f.whole());
        let f = Flow::default();
        (f.add(0, 10, 100), f.add(0, 10, 100));
        f.add(10, 0, 100);
        f.add(50, 0, 100);
        assert_eq!((f.got(), f.parts().len()), (10, 1), "空的一截不动别的");
    }

    /// 赶得上就不用等：剩下的取完要多久、放完要多久，留一成
    #[test]
    fn waits_until_it_can_keep_up() {
        let f = Flow::default();
        f.add(0, 100, 1000);
        assert_eq!(f.wait_for(0.0, 100.0), None, "还不知道多快");
        f.took(100, Duration::from_secs(1));
        assert_eq!((f.wait_for(0.0, 100.0), f.wait_for(5.0, 0.0)), (Some(0.0), Some(0.0)));
        // 剩 900，一秒 5 个：要 180 秒，放完只要 90
        for _ in 0..40 {
            f.took(5, Duration::from_secs(1));
        }
        assert!(!f.unsure() && Flow::default().unsure());
        assert!((f.wait_for(0.0, 100.0).unwrap() - 90.0).abs() < 1.0, "{:?}", f.wait_for(0.0, 100.0));
        // 放到后面：前面没有的不算；后面都有了马上能放
        f.add(900, 100, 1000);
        assert!((f.wait_for(80.0, 100.0).unwrap() - 2.0).abs() < 0.5, "{:?}", f.wait_for(80.0, 100.0));
        assert_eq!(f.wait_for(90.0, 100.0), Some(0.0));
    }

    /// 读到没取到的地方等着，要的就是那里；不等了、不取了都报错，不当成到头了
    #[test]
    fn reads_and_waits() {
        let path = std::env::temp_dir().join(format!("edith-flow-{}", crate::proto::new_id()));
        std::fs::write(&path, b"abcde\0\0\0ij").unwrap();
        let (flow, off, slow) = (Arc::new(Flow::default()), Arc::new(std::sync::atomic::AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        flow.add(0, 5, 10);
        flow.add(8, 2, 10);
        let (o, s) = (off.clone(), slow.clone());
        let line = Line::new(flow.clone(), move || o.load(Relaxed), move || _ = s.fetch_add(1, Relaxed));
        let mut r = Reader::new(line, std::fs::File::open(&path).unwrap()).unwrap();
        let mut all = [0; 20];
        assert_eq!((r.read(&mut all).unwrap(), &all[..5]), (5, &b"abcde"[..]), "只给有的");
        assert_eq!((r.seek(SeekFrom::End(-2)).unwrap(), r.read(&mut all).unwrap(), r.read(&mut all).unwrap()), (8, 2, 0));
        assert_eq!(slow.load(Relaxed), 0);
        r.seek(SeekFrom::Start(5)).unwrap();
        let f = flow.clone();
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            let asked = f.next(9);
            f.add(5, 3, 10);
            asked
        });
        assert_eq!((r.read(&mut all).unwrap(), slow.load(Relaxed)), (5, 1), "等到了，后面接着的也一起给");
        assert_eq!(late.join().unwrap(), (5, 3));
        // 空的文件：不用等，读着就是到头
        let empty = Arc::new(Flow::default());
        empty.add(0, 0, 0);
        assert_eq!(Reader::new(Line::new(empty, || false, || {}), std::fs::File::open(&path).unwrap()).unwrap().read(&mut all).unwrap(), 0);
        let new = Arc::new(Flow::default());
        new.add(0, 5, 10);
        for gone in [false, true] {
            off.store(!gone, Relaxed);
            let o = off.clone();
            let mut r = Reader::new(Line::new(new.clone(), || false, || {}), std::fs::File::open(&path).unwrap()).unwrap();
            r.line.stop = Arc::new(move || o.load(Relaxed));
            r.seek(SeekFrom::Start(6)).unwrap();
            if gone {
                new.cut();
            }
            assert!(r.read(&mut all).is_err() && !new.wait_whole(&|| !gone));
        }
        let _ = std::fs::remove_file(&path);
    }
}
