//! 往后跳时画面从哪解起：mp4 / mov 的目录里写着哪几张是整张的（关键画面），系统从跳到的那里以前最近的一张解起。
//! 声音那个库不读这张表，这里自己读；读不出来的（分成一段一段的 mp4）不猜。

use std::io::{Read, Seek, SeekFrom};

/// 目录最大读多少：一部十几小时的也就十几兆
const MOST: u64 = 64 << 20;
/// 跳到的地方紧挨着关键画面：有的系统会从再前面一张解起（ffmpeg 会多往回找 0.13 秒）
pub const SLACK: f64 = 0.2;

/// 画面那一轨里的关键画面
pub struct Leap {
    /// 显示在第几秒、解在第几秒（都照文件里自己的钟）；每张都是整张的是 None
    keys: Option<Vec<(f64, f64)>>,
    /// 文件里的钟比放出来的快几秒：头上剪掉过的是正的，前面空着一段的是负的
    ahead: f64,
}

impl Leap {
    /// 要放第 at 秒：从第几秒解起（照文件里自己的钟）
    pub fn from(&self, at: f64) -> f64 {
        // 剪掉过的那几秒，有的系统不算：两种都够
        let at = at + self.ahead.min(0.0) - SLACK;
        match &self.keys {
            None => at.max(0.0),
            Some(keys) => keys.iter().rev().find(|k| k.0 <= at).map_or(0.0, |k| k.1),
        }
    }

    /// 第 at 秒在文件自己的钟上最晚是第几秒
    pub fn till(&self, at: f64) -> f64 {
        at + self.ahead.max(0.0)
    }
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// 一层一层的：里面叫这个名字的几块
fn inside<'a>(mut b: &'a [u8], name: &'a [u8; 4]) -> impl Iterator<Item = &'a [u8]> {
    std::iter::from_fn(move || {
        loop {
            let long = u32_at(b, 0)? as usize;
            let (this, found) = (b.get(8..long)?, &b[4..8] == name);
            b = &b[long..];
            if found {
                return Some(this);
            }
        }
    })
}

/// 顺着几层往里找头一个
fn within<'a>(b: &'a [u8], names: &[&'a [u8; 4]]) -> Option<&'a [u8]> {
    names.iter().try_fold(b, |b, name| inside(b, name).next())
}

/// 一秒分成几份
fn scale(b: &[u8]) -> Option<f64> {
    let n = u32_at(b, if *b.first()? == 1 { 20 } else { 12 })?;
    (n > 0).then_some(n as f64)
}

/// 「几张、各多少」一行一行写的表
fn runs(b: &[u8]) -> Option<Vec<(u32, u32)>> {
    let rows = b.get(8..)?.as_chunks::<8>().0.iter().take(u32_at(b, 4)? as usize);
    rows.map(|r| Some((u32_at(r, 0)?, u32_at(r, 4)?))).collect()
}

fn track(trak: &[u8], movie: f64) -> Option<Leap> {
    let mdia = within(trak, &[b"mdia"])?;
    let scale = scale(within(mdia, &[b"mdhd"])?)?;
    let stbl = within(mdia, &[b"minf", b"stbl"])?;
    let each = runs(within(stbl, &[b"stts"])?)?;
    // 分成一段一段的，这里是空的
    if each.iter().map(|r| r.0 as u64).sum::<u64>() < 2 {
        return None;
    }
    let mut ahead = 0.0;
    if let Some(cut) = within(trak, &[b"edts", b"elst"]) {
        let (wide, step) = if *cut.first()? == 1 { (true, 20) } else { (false, 12) };
        for row in cut.get(8..)?.chunks_exact(step).take(u32_at(cut, 4)? as usize) {
            let (long, from) = if wide { (u64_at(row, 0)? as f64, u64_at(row, 8)? as i64) } else { (u32_at(row, 0)? as f64, u32_at(row, 4)? as i32 as i64) };
            if from >= 0 {
                ahead += from as f64 / scale;
                break;
            }
            ahead -= long / movie;
        }
    }
    let Some(keys) = within(stbl, &[b"stss"]) else { return Some(Leap { keys: None, ahead }) };
    let nth = keys.get(8..)?.as_chunks::<4>().0.iter().take(u32_at(keys, 4)? as usize).filter_map(|b| u32_at(b, 0)?.checked_sub(1));
    let late = within(stbl, &[b"ctts"]).and_then(runs).unwrap_or_default();
    // 三张表都从前往后，一起走一遍
    let (mut a, mut b) = ((0, 0u64, 0u64), (0, 0u64));
    let mut all = Vec::new();
    for n in nth.map(u64::from) {
        while let Some(&(count, delta)) = each.get(a.0).filter(|r| n >= a.1 + r.0 as u64) {
            a = (a.0 + 1, a.1 + count as u64, a.2 + count as u64 * delta as u64);
        }
        while let Some(&(count, _)) = late.get(b.0).filter(|r| n >= b.1 + r.0 as u64) {
            b = (b.0 + 1, b.1 + count as u64);
        }
        let Some(&(_, delta)) = each.get(a.0).filter(|_| n >= a.1) else { break };
        let when = a.2 + (n - a.1) * delta as u64;
        // 老的写法里没有负的，写了的当负的看
        let wait = late.get(b.0).map_or(0, |r| r.1 as i32) as f64;
        all.push(((when as f64 + wait) / scale, when as f64 / scale));
    }
    (!all.is_empty()).then_some(Leap { keys: Some(all), ahead })
}

/// 读文件的目录；不是 mp4 / mov、看不懂的是 None
pub fn read(from: &mut (impl Read + Seek)) -> Option<Leap> {
    let mut at = 0;
    loop {
        from.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0; 16];
        from.read_exact(&mut head[..8]).ok()?;
        let mut long = u32_at(&head, 0)? as u64;
        let mut skip = 8;
        if long == 1 {
            from.read_exact(&mut head[8..]).ok()?;
            (long, skip) = (u64_at(&head, 8)?, 16);
        }
        if &head[4..8] == b"moov" {
            let mut moov = Vec::new();
            let long = if long == 0 { u64::MAX } else { long.checked_sub(skip)? };
            let had = from.take(long.min(MOST)).read_to_end(&mut moov).ok()? as u64;
            // 太大的、断在半截的不猜
            if had >= MOST || long != u64::MAX && had < long {
                return None;
            }
            let movie = scale(within(&moov, &[b"mvhd"])?)?;
            return inside(&moov, b"trak").filter(|t| within(t, &[b"mdia", b"hdlr"]).and_then(|h| h.get(8..12)) == Some(b"vide")).find_map(|t| track(t, movie));
        }
        if long < skip {
            return None;
        }
        at = at.checked_add(long)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn block(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes()[..], name, body].concat()
    }

    fn table(rows: &[&[u32]]) -> Vec<u8> {
        [&[0; 4][..], &(rows.len() as u32).to_be_bytes(), &rows.iter().flat_map(|r| r.iter().flat_map(|n| n.to_be_bytes())).collect::<Vec<_>>()].concat()
    }

    const LONG: &[&[u32]] = &[&[100, 1], &[50, 2]];

    /// 一秒 10 份的一轨；long：几张、各几份，cut：剪过的，late：晚几份显示，keys：哪几张是整张的
    fn film(kind: &[u8; 4], long: &[&[u32]], cut: Option<&[&[u32]]>, late: &[&[u32]], keys: Option<&[&[u32]]>) -> Vec<u8> {
        let clock = |n: u32| [&[0; 12][..], &n.to_be_bytes(), &[0; 8]].concat();
        let mut lists = [block(b"stts", &table(long)), block(b"ctts", &table(late))].concat();
        if let Some(keys) = keys {
            lists.extend(block(b"stss", &table(keys)));
        }
        let of = [block(b"mdhd", &clock(10)), block(b"hdlr", &[&[0; 8][..], kind, &[0; 12]].concat()), block(b"minf", &block(b"stbl", &lists))].concat();
        let edit = cut.map_or(Vec::new(), |rows| block(b"edts", &block(b"elst", &table(rows))));
        [block(b"tkhd", &[0; 20]), edit, block(b"mdia", &of)].concat()
    }

    fn open(tracks: &[Vec<u8>]) -> Option<Leap> {
        let mut moov = block(b"mvhd", &[&[0; 12][..], &1000u32.to_be_bytes()].concat());
        tracks.iter().for_each(|t| moov.extend(block(b"trak", t)));
        // 前面隔着一块用 64 位写长度的
        let data = [&1u32.to_be_bytes()[..], b"mdat", &24u64.to_be_bytes(), &[7; 8]].concat();
        read(&mut Cursor::new([block(b"ftyp", b"isom"), data, block(b"moov", &moov), block(b"free", &[])].concat()))
    }

    #[test]
    fn finds_the_whole_pictures() {
        // 真的片子：晚两张显示，头上剪掉这两张
        let l = read(&mut Cursor::new(crate::film::tests::RARE)).unwrap();
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        assert!(near(l.ahead, 2.0 / 15.0) && l.keys.as_ref().unwrap().len() == 4);
        for (at, want) in [(0.0, 0.0), (9.0, 0.0), (10.5, 10.0), (34.9, 10.0), (35.5, 35.0), (49.0, 35.0), (59.0, 50.0)] {
            assert!(near(l.from(at), want), "{at} {}", l.from(at));
        }
        // 声音那轨不看；第 1、31、121 张：120 张后面的一张两份
        let keys: &[&[u32]] = &[&[1], &[31], &[121]];
        let sound = film(b"soun", LONG, None, &[], None);
        let l = open(&[sound.clone(), film(b"vide", LONG, None, &[], Some(keys))]).unwrap();
        assert_eq!((l.keys.clone().unwrap(), l.ahead), (vec![(0.0, 0.0), (3.0, 3.0), (14.0, 14.0)], 0.0));
        assert_eq!((l.from(3.1), l.from(3.3), l.from(99.0)), (0.0, 3.0, 14.0), "紧挨着的从前一张取");
        // 晚 5 份显示的（后面的换成不晚）；写成负的也认
        let l = open(&[film(b"vide", LONG, None, &[&[40, 5], &[70, 1], &[15, -2i32 as u32], &[200, 9]], Some(keys))]).unwrap();
        assert_eq!(l.keys.clone().unwrap(), [(0.5, 0.0), (3.5, 3.0), (13.8, 14.0)]);
        assert_eq!((l.from(3.6), l.from(3.8)), (0.0, 3.0));
        // 前面空 2 秒、从第 1 秒剪起；只剪的；只空的
        let shift = |rows: &[&[u32]]| open(&[film(b"vide", LONG, Some(rows), &[], Some(keys))]).unwrap();
        let l = shift(&[&[2000, u32::MAX, 0], &[9000, 10, 0], &[1000, 90, 0]]);
        assert_eq!((l.ahead, l.from(4.1), l.from(4.3), l.till(5.0)), (-1.0, 0.0, 3.0, 5.0));
        let l = shift(&[&[9000, 10, 0]]);
        assert_eq!((l.ahead, l.from(2.5), l.from(3.3), l.till(5.0)), (1.0, 0.0, 3.0, 6.0), "剪掉的不算也够");
        // 没有这张表：每张都是整张的
        let l = open(&[film(b"vide", LONG, None, &[], None)]).unwrap();
        assert!(near(l.from(7.0), 6.8) && l.from(0.0) == 0.0);
        // 一段一段的：目录里一张也没写，不当成每张都是整张的
        assert!(open(&[film(b"vide", &[], None, &[], None)]).is_none());
        // 没有画面的、断在半截的、不是的
        assert!(open(&[sound]).is_none());
        let half = &crate::film::tests::LONG[..crate::film::tests::LONG.len() - 200];
        for bad in [half, b"\0\0\0\0ftyp", b"\0\0\0\x03moov", b"ID3", b""] {
            assert!(read(&mut Cursor::new(bad)).is_none());
        }
    }
}
