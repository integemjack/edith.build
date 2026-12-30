//! 人去了别处、关了窗口，手上没做完的在后面接着做：按了发送没交到的、等附件传完再发的、改了没存上的、没传完的附件。
//! 原来那条线还通着就接着用，不用再登录一次；断了的自己再连，越隔越久。做完就散。
//! 附件传到哪了、没发成的话都记在草稿里（kept.rs）；人又回到那里的，交还给那个窗口。

use std::io;
use std::time::Instant;

use crate::ask::Loose;
use crate::brain::{Attachment, Brain};
use crate::fleet::next_try;
use crate::kept::{Eager, Kept};
use crate::places::Place;
use crate::proto::Conn;

/// 不是没网、没回应的，再试也多半一样：试这么几次
const TRIES: u32 = 3;
const BACK: &str = "没发出去的放回草稿里了";

pub struct Haul {
    pub place: Place,
    /// 走的时候用着的那个
    pub brain: Brain,
    /// 收着的几句，能发了就发
    pub eager: Vec<Eager>,
    /// 有话要发：做完了列表里会多一段、换先后
    pub talks: bool,
    /// 什么时候（再）连；一连几次没连上了
    due: Option<Instant>,
    tries: u32,
}

impl Haul {
    pub fn new(place: Place, mut brain: Brain, files: Vec<Attachment>, eager: Vec<Eager>) -> Haul {
        brain.leave_behind(files);
        let due = (!brain.has_conn()).then(Instant::now);
        let talks = !eager.is_empty() || !brain.unsent().is_empty();
        Haul { place, brain, eager, talks, due, tries: 0 }
    }

    pub fn drop_file(&mut self, id: &str) {
        self.brain.tow.retain(|f| f.id != id);
    }

    pub fn idle(&self) -> bool {
        self.eager.is_empty() && self.brain.tow.is_empty() && !self.brain.owes()
    }

    pub fn due(&self) -> Option<Instant> {
        self.due.into_iter().chain(self.brain.doubt).min()
    }

    /// 退出就没了的
    pub fn at_stake(&self) -> Loose {
        [self.brain.loses().into_iter().collect(), self.brain.unsent().into_iter().chain(self.eager.iter().map(Eager::said)).collect(), Default::default()]
    }

    /// 不做了：没发出去的放回草稿。回要跟人说的
    pub fn put_back(&mut self, kept: &mut Kept) -> Option<String> {
        let lost = self.brain.loses();
        let had = kept.take_back(&self.place, &mut self.brain) | kept.put_back(&self.place, &mut self.brain) | !self.eager.is_empty();
        self.eager.clear();
        self.brain = Brain::new();
        let said: Vec<String> = had.then(|| BACK.to_string()).into_iter().chain((!lost.is_empty()).then(|| format!("没存上：{}", lost.join("、")))).collect();
        (!said.is_empty()).then(|| said.join("；"))
    }

    /// 往下做：到时候的去连，来了回话的接着。有要跟人说的（没发成、没连上）回一句
    pub fn follow(&mut self, connect: impl Fn(&Place) -> io::Result<Conn>, kept: &mut Kept) -> Option<String> {
        if self.due.take_if(|at| *at <= Instant::now()).is_some() {
            self.brain.attach(connect(&self.place));
        }
        self.brain.poll();
        if self.brain.connected() {
            self.tries = 0;
        } else if !self.brain.has_conn() && self.due.is_none() {
            self.due = next_try(&self.brain.why, self.tries, TRIES);
            self.tries += 1;
            if self.due.is_none() {
                return self.put_back(kept).map(|said| format!("没连上，{said}"));
            }
        }
        // 草稿里没有它了的不传
        self.brain.tow.retain(|f| kept.sent(f) && f.path.is_none());
        let mut back = false;
        for e in std::mem::take(&mut self.eager) {
            match kept.press(e, &mut self.brain) {
                Ok(sent) => back |= !sent,
                Err(e) => self.eager.push(e),
            }
        }
        back |= kept.take_back(&self.place, &mut self.brain);
        match (self.brain.refused.take(), back) {
            (Some(why), true) => Some(format!("{why}。{BACK}")),
            (None, true) => Some(BACK.into()),
            (why, false) => why,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::Pref;
    use crate::brain::tests::{World, idle, say, shows, until};
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::time::Duration;

    /// 做到都做完、都不管了；each 每圈看一眼。回最后说的那句
    fn run(h: &mut Haul, kept: &mut Kept, connect: impl Fn() -> io::Result<Conn>, mut each: impl FnMut(&Kept)) -> Option<String> {
        let (t, mut told) = (Instant::now(), None);
        while !h.idle() {
            assert!(t.elapsed() < Duration::from_secs(12), "做不完：{:?} {:?}", h.at_stake(), h.brain.tow);
            std::thread::sleep(Duration::from_millis(2));
            // 不等那几秒
            h.due = h.due.map(|at| at.min(Instant::now()));
            told = h.follow(|_| connect(), kept).or(told);
            each(kept);
        }
        told
    }

    fn dead() -> io::Result<Conn> {
        Conn::spawn("sh", &["-c".into(), "exit 1".into()], &[], "测试".into(), || {})
    }

    fn file(w: &World, name: &str, seed: u32) -> (PathBuf, Vec<u8>) {
        let (path, all) = (w.root.join(name), (0..12_000_000u32).map(|n| ((n >> 8) ^ n ^ seed) as u8).collect::<Vec<_>>());
        std::fs::write(&path, &all).unwrap();
        (path, all)
    }

    fn place(w: &World) -> Place {
        Place { host: None, dir: w.root.join("work").to_string_lossy().into_owned() }
    }

    /// 挂上一个，传了一些就走开：草稿里记着
    fn begun(b: &mut Brain, kept: &mut Kept, key: &str, text: &str, path: PathBuf) -> Vec<Attachment> {
        b.attach_file(path, false).unwrap();
        until(&mut [b], "传了一些", |b| b[0].files[0].sent > 0);
        let files = b.stow();
        kept.put(key, text);
        kept.hold(key, &files);
        files
    }

    /// 传到一半走开了：原来那条线接着用，从停下的地方接着；断了的自己再连；那边清掉了的从头；没人要了、读不了的不传
    #[test]
    #[ignore = "要 edith 的程序"]
    fn goes_on_after_you_left() {
        let w = World::new("haul");
        let (one, two) = (file(&w, "甲.bin", 1), file(&w, "乙.bin", 2));
        let there = |f: &Attachment| std::fs::read(f.path.as_ref().unwrap()).unwrap();
        let mut kept = Kept::load(&w.root.join("cfg"));
        let half = |kept: &mut Kept| {
            let mut b = w.client();
            begun(&mut b, kept, "段", "写了一半", one.0.clone());
            b
        };
        let haul = |b: Brain| { let left = b.undone(); Haul::new(place(&w), b, left, Vec::new()) };
        let mut b = half(&mut kept);
        b.attach_file(two.0.clone(), false).unwrap();
        kept.hold("另一段", &b.files);
        let mut had = b.undone().iter().find(|f| f.name == "甲.bin").unwrap().sent;
        assert_eq!(b.undone().len(), 2);
        let told = run(&mut haul(b), &mut kept, || panic!("线还通着，不用再连"), |kept| {
            assert!(kept.files("段")[0].sent >= had, "从停下的地方接着");
            had = kept.files("段")[0].sent;
        });
        assert!(told.is_none() && there(&kept.files("段")[0]) == one.1 && there(&kept.files("另一段")[0]) == two.1);
        assert_eq!(kept.draft("段"), "写了一半", "没按发送的不发");
        // 传着又断了：再连，从断的地方接着；连着断几次也行，只要中间连上过
        let (dialed, had, cut) = (Cell::new(0), Cell::new(0), Cell::new(0));
        run(&mut haul(half(&mut kept)), &mut kept, || {
            dialed.set(dialed.get() + 1);
            w.conn()
        }, |kept| {
            let sent = kept.files("段")[0].sent;
            assert!(sent >= had.get(), "没有从头");
            if sent > had.replace(sent) && cut.get() < 5 && cut.get() == dialed.get() {
                cut.set(cut.get() + 1);
                w.crash();
            }
        });
        assert!(dialed.get() == 5 && there(&kept.files("段")[0]) == one.1, "连了 {} 次", dialed.get());
        // 那边把传了一半的清掉了：从头传
        let b = half(&mut kept);
        w.crash();
        std::fs::remove_dir_all(w.root.join("home/uploads").join(&b.undone()[0].id)).unwrap();
        run(&mut haul(b), &mut kept, || w.conn(), |_| ());
        assert!(there(&kept.files("段")[0]) == one.1);
        // 断着的时候文件改了：从头传改过的
        let b = half(&mut kept);
        w.crash();
        let one = file(&w, "甲.bin", 3);
        std::fs::File::options().write(true).open(&one.0).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
        run(&mut haul(b), &mut kept, || w.conn(), |_| ());
        assert!(there(&kept.files("段")[0]) == one.1);
        // 草稿里没有它了：不传。连不上、起不来的试几次就算了，只是附件的不用说
        let b = half(&mut kept);
        kept.hold("段", &[]);
        let mut h = haul(b);
        assert!(h.follow(|_| panic!("线还通着"), &mut kept).is_none() && h.idle());
        for lost in [dead as fn() -> _, || Err(io::ErrorKind::NotFound.into())] {
            let mut b = half(&mut kept);
            drop(b.leave());
            dialed.set(0);
            let told = run(&mut haul(b), &mut kept, || {
                dialed.set(dialed.get() + 1);
                lost()
            }, |_| ());
            assert!(told.is_none() && dialed.get() == TRIES + 1 && kept.files("段")[0].path.is_none());
        }
        // 读不了的说一声，后面的照样传
        let mut b = half(&mut kept);
        b.attach_file(two.0.clone(), false).unwrap();
        kept.hold("另一段", &b.files);
        w.crash();
        std::fs::remove_file(&one.0).unwrap();
        let told = run(&mut haul(b), &mut kept, || w.conn(), |_| ());
        assert!(told.is_some_and(|t| t.starts_with("读不了 甲.bin")) && there(&kept.files("另一段")[0]) == two.1);
    }

    /// 按了发送、附件还没传完就走开：在后面传完、发到原来那段，中间断过也只发一遍；新对话照开。草稿又改过的、附件没传成的不发
    #[test]
    #[ignore = "要 edith 的程序"]
    fn sends_what_you_pressed() {
        let w = World::new("behind");
        let path = file(&w, "甲.bin", 1).0;
        let mut kept = Kept::load(&w.root.join("cfg"));
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        say(&mut b, "只聊天 头一句");
        let old = b.current().unwrap().to_string();
        let one = |of: &str, blank, text: &str| Eager { of: of.into(), blank, text: text.into(), files: 1, later: false };
        begun(&mut b, &mut kept, &old, "只聊天 走开了", path.clone());
        // 还没选过什么、没有编号的新对话页也算
        let mut c = w.client();
        assert!(c.conv.is_none());
        let blank = c.blank_here();
        let (new, page) = (blank.as_ref().unwrap().id.clone(), format!(":{}", place(&w).dir));
        c.choose(Pref::Mode, "plan");
        begun(&mut c, &mut kept, &page, "只聊天 新开的", path.clone());
        let mut all = [(b, one(&old, None, "只聊天 走开了"), &old, 4, "只聊天 走开了"), (c, one(&page, blank, "只聊天 新开的"), &new, 2, "只聊天 新开的")].map(|(b, e, id, n, text)| {
            let left = b.undone();
            (Haul::new(place(&w), b, left, vec![e]), id, n, text)
        });
        let mut see = w.client();
        for (h, id, n, text) in &mut all {
            assert_eq!(h.at_stake()[1].iter().collect::<Vec<_>>(), [*text], "这会儿退出就不发了");
            let cut = Cell::new(false);
            let told = run(h, &mut kept, || w.conn(), |kept| {
                if !cut.get() && kept.files(if *n == 2 { &page } else { &old }).iter().any(|f| f.sent > 6_000_000) {
                    cut.set(true);
                    w.crash();
                }
            });
            assert!(told.is_none() && cut.get() && h.at_stake() == Loose::default());
            until(&mut [&mut see], "断开、看到了", |b| !b[0].has_conn() || b[0].summaries.iter().any(|s| s.id == **id));
            see = w.client();
            see.open(id);
            until(&mut [&mut see], "说了", |b| idle(b[0]) && shows(b[0]).len() == *n);
            let (msgs, _) = see.messages();
            assert!(msgs[*n - 2].text() == *text && msgs[*n - 2].files.len() == 1);
            assert_eq!(see.conv.as_ref().unwrap().prefs.mode == "plan", *n == 2, "照那时选的权限");
        }
        assert!(kept.draft(&old).is_empty() && kept.files(&old).is_empty() && kept.files(&page).is_empty());
        // 又改过的不替人发；附件没传成的也是。话都还在草稿里
        for gone in [false, true] {
            let mut b = w.client();
            begun(&mut b, &mut kept, &old, "不该发", path.clone());
            let left = b.undone();
            if gone {
                w.crash();
                std::fs::remove_file(&path).unwrap();
            } else {
                kept.put(&old, "不该发，改了");
            }
            let told = run(&mut Haul::new(place(&w), b, left, vec![one(&old, None, "不该发")]), &mut kept, || w.conn(), |_| ());
            assert!(told.is_some_and(|t| t.starts_with("读不了") == gone && t.ends_with("没发出去的放回草稿里了")));
            assert!(kept.draft(&old).starts_with("不该发") && kept.files(&old).len() == 1);
        }
        assert!(!std::fs::read_to_string(w.root.join("requests.jsonl")).unwrap().contains("不该发"));
    }

    /// 断着按了发送、改了模式就走开：连上了照发照存，只一遍；一直连不上的放回草稿；又回到那里的交给那个窗口
    #[test]
    #[ignore = "要 edith 的程序"]
    fn hands_over_what_was_not_delivered() {
        let w = World::new("owed");
        let mut kept = Kept::load(&w.root.join("cfg"));
        let mut b = w.client();
        until(&mut [&mut b], "模型", |b| !b[0].models.is_empty() && idle(b[0]));
        say(&mut b, "只聊天 头一句");
        let id = b.current().unwrap().to_string();
        assert!(!b.owes());
        // 断着又说了一句、改了模式
        let left = |text: &str, mode: &str| {
            let mut b = w.client();
            b.open(&id);
            until(&mut [&mut b], "打开", |b| idle(b[0]) && b[0].conv.as_ref().is_some_and(|c| c.loaded));
            w.crash();
            until(&mut [&mut b], "断开", |b| !b[0].has_conn());
            b.send(text.into(), false);
            b.choose(Pref::Mode, mode);
            Haul::new(place(&w), b, Vec::new(), Vec::new())
        };
        let said = |n: usize, text: &str, mode: &str| {
            let mut c = w.client();
            c.open(&id);
            until(&mut [&mut c], "说了", |b| idle(b[0]) && shows(b[0]).len() == n);
            let (msgs, _) = c.messages();
            assert_eq!((msgs[n - 2].text(), c.conv.as_ref().unwrap().prefs.mode.as_str()), (text, mode));
        };
        let mut h = left("只聊天 断着说的", "plan");
        assert!(!h.idle() && h.at_stake()[0].len() == 1 && h.at_stake()[1].contains("只聊天 断着说的"));
        assert!(run(&mut h, &mut kept, || w.conn(), |_| ()).is_none());
        said(4, "只聊天 断着说的", "plan");
        // 一直连不上：话放回草稿，没存上的说一声
        let told = run(&mut left("只聊天 发不出去", "full"), &mut kept, dead, |_| ()).unwrap();
        assert!(told.starts_with("没连上，没发出去的放回草稿里了；没存上：权限"), "{told}");
        assert_eq!(kept.draft(&id), "只聊天 发不出去");
        // 回来了：没连上的、连着的窗口都接得过去，只发一遍
        for (n, ready) in [(6, false), (8, true)] {
            let (h, text) = (left(&format!("只聊天 {n}"), "full"), format!("只聊天 {n}"));
            let mut c = if ready { w.client() } else { Brain::new() };
            c.take_up(h.brain);
            if !ready {
                assert!(c.owes());
                c.attach(w.conn());
            }
            until(&mut [&mut c], "交了", |c| idle(c[0]) && !c[0].owes());
            said(n, &text, "full");
        }
    }

    /// 接过来的附件：这里已经挂着的不多传一份
    #[test]
    fn takes_each_file_once() {
        let half = |name: &str| Attachment { path: None, ..Attachment::there(name.into()) };
        let (mut b, mut old) = (Brain::new(), Brain::new());
        b.files = vec![half("甲")];
        old.leave_behind(vec![b.files[0].clone(), half("乙")]);
        b.take_up(old);
        assert_eq!(b.tow.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["乙"]);
        assert!(b.carries(&b.files[0].id) && b.carries(&b.tow[0].id) && !b.carries("别的"));
    }
}
