//! 内容还没到时的占位（和 Friday 的骨架屏一样）：几条灰的，一道光从左往右扫过去，内容来了淡掉。
//! 画在立体图标那一层（shapes.rs）：扫的时候不重摆界面。

use std::time::{Duration, Instant};

use crate::{State, look};

/// 等了这么久还没来才画：本机的一眨眼就好，不闪一下
const LATE: Duration = Duration::from_millis(120);

/// 读屏软件念的
pub const READING: &str = "正在读";

/// 一条：左、上、宽、高、圆角
type Bone = [f32; 5];

/// 对话：从下往上排满，几行字、一张工具卡片、右边的气泡轮着来
fn talk([x, y, w, h]: [f32; 4]) -> Vec<Bone> {
    enum Item {
        Lines(&'static [f32]),
        Card,
        Bubble(f32),
    }
    use Item::*;
    let pattern = [
        Lines(&[1.0, 0.96, 0.9, 0.62]), Card, Lines(&[0.94, 0.7]), Bubble(0.42),
        Lines(&[1.0, 0.97, 0.92, 0.95, 0.5]), Bubble(0.3), Card, Lines(&[0.88, 0.6]), Bubble(0.5),
    ];
    let (mut out, mut end) = (Vec::new(), y + h - 20.0);
    for item in pattern.iter().cycle() {
        if w < 80.0 || end < y + 30.0 {
            break;
        }
        match item {
            Lines(all) => {
                let top = end - all.len() as f32 * 22.0;
                out.extend(all.iter().enumerate().map(|(i, part)| [x, top + i as f32 * 22.0 + 6.0, w * part, 10.0, 5.0]));
                end = top - 24.0;
            }
            Card => {
                out.push([x, end - 36.0, w, 36.0, 10.0]);
                end -= 48.0;
            }
            Bubble(part) => {
                out.push([x + w * (1.0 - part), end - 42.0, w * part, 42.0, 16.0]);
                end -= 66.0;
            }
        }
    }
    out.retain(|b| b[1] >= y);
    out
}

/// 会话列表：几组「标题 + 几行」，每行右边是时间
fn list([x, y, w, h]: [f32; 4]) -> Vec<Bone> {
    let parts = [0.72, 0.55, 0.84, 0.48, 0.66, 0.78, 0.5];
    let (mut out, mut at, mut row) = (Vec::new(), y + 4.0, 0);
    for rows in [4, 3, 5, 2].iter().cycle() {
        if at + 60.0 > y + h {
            break;
        }
        out.push([x, at + 11.0, w * 0.34, 9.0, 4.5]);
        at += 32.0;
        for _ in 0..*rows {
            if at + 28.0 > y + h {
                break;
            }
            out.push([x, at + 9.0, (w - 48.0) * parts[row % parts.len()], 10.0, 5.0]);
            out.push([x + w - 26.0, at + 10.0, 26.0, 8.0, 4.0]);
            (at, row) = (at + 28.0, row + 1);
        }
        at += 8.0;
    }
    out
}

/// 文件、终端那样的一行行
fn lines([x, y, w, h]: [f32; 4]) -> Vec<Bone> {
    let parts = [0.55, 0.8, 0.35, 0.7, 0.9, 0.45, 0.6, 0.3];
    let n = ((h - 18.0) / 18.0).max(0.0) as usize;
    (0..n).map(|i| [x, y + 10.0 + i as f32 * 18.0, (w * parts[i % parts.len()]).max(20.0), 8.0, 4.0]).collect()
}

/// 占哪一种
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Talk,
    List,
    Lines,
}

impl State {
    /// 等到该画占位的时候了吗；没到就到时候再来
    pub fn late(&mut self, since: Instant) -> bool {
        let late = since.elapsed() >= LATE;
        if !late {
            self.wake_by(since + LATE);
        }
        late
    }

    /// 打开着的会话还没到
    pub fn opening(&mut self) -> bool {
        let since = self.opened.req.filter(|_| (self.brain.has_conn() || self.linked()) && self.brain.unread());
        since.is_some_and(|since| self.late(since))
    }

    /// r：灰条排在哪块里；clip：露出来的
    pub fn bones(&mut self, kind: Kind, r: [f32; 4], clip: [f32; 4]) {
        let all = match kind {
            Kind::Talk => talk(r),
            Kind::List => list(r),
            Kind::Lines => lines(r),
        };
        let span = [r[0], r[0] + r[2]];
        // 深色里光是更亮的一道，浅色里是往底色去；会话列表的底本来就灰一点
        let colors = match (look::dark(), kind) {
            (true, Kind::List) => [look::FILL3, look::FILL1],
            (true, _) => [look::FILL1, look::FILL2],
            (false, Kind::List) => [look::FILL3, look::FILL1],
            (false, _) => [look::FILL1, look::BG],
        };
        for [x, y, w, h, radius] in all {
            self.shapes.bone([x, y, w, h], radius, clip, span, colors);
        }
        self.name(READING, clip_rect(r, clip), None);
    }
}

/// 露在外面的那一块；全在外面的宽、高不是正的
pub fn clip_rect(r: [f32; 4], clip: [f32; 4]) -> [f32; 4] {
    let (x, y) = (r[0].max(clip[0]), r[1].max(clip[1]));
    [x, y, (r[0] + r[2]).min(clip[2]) - x, (r[1] + r[3]).min(clip[3]) - y]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_the_room_and_stays_inside() {
        let r = [100.0, 50.0, 500.0, 600.0];
        for (make, least) in [(talk as fn([f32; 4]) -> Vec<Bone>, 12), (list, 20), (lines, 30)] {
            let all = make(r);
            assert!(all.len() >= least, "{} 条", all.len());
            assert!(all.iter().all(|b| b[0] >= r[0] && b[1] >= r[1] && b[0] + b[2] <= r[0] + r[2] + 0.5 && b[1] + b[3] <= r[1] + r[3]));
            assert!(make([0.0, 0.0, 500.0, 12.0]).is_empty(), "放不下就不画");
        }
        assert!(talk([0.0, 0.0, 40.0, 600.0]).is_empty());
    }
}
