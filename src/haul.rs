//! 人去了别处、关了窗口，手上没做完的在后面接着做：按了发送没交到的（跟助手说的也是）、等附件传完再发的、改了没存上的、没传完的附件、没取完的文件。
//! 原来那条线还通着就接着用，不用再登录一次；断了的自己再连，越隔越久。做完就散。
//! 附件传到哪了、没发成的话都记在草稿里（kept.rs）；人又回到那里的，交还给那个窗口。

use std::io;
use std::time::Instant;

use crate::aide::Aide;
use crate::ask::Loose;
use crate::brain::{Attachment, Brain};
use crate::fleet::next_try;
use crate::kept::{Eager, Kept, aside};
use crate::places::Place;
use crate::proto::Conn;

/// 不是没网、没回应的，再试也多半一样：试这么几次
const TRIES: u32 = 3;
const BACK: &str = "没发出去的放回草稿里了";

/// 断了几时再连：隔得越来越久
#[derive(Default)]
struct Redial {
    due: Option<Instant>,
    /// 一连几次没连上了
    tries: u32,
}

impl Redial {
    fn now(&mut self) -> bool {
        self.due.take_if(|at| *at <= Instant::now()).is_some()
    }

    /// 连着（on）的重新数，没线了（cold）的过一会儿再连。不再试了的回 false
    fn goes_on(&mut self, on: bool, cold: bool, why: &str) -> bool {
        if on {
            self.tries = 0;
        } else if cold && self.due.is_none() {
            self.due = next_try(why, self.tries, TRIES);
            self.tries += 1;
        }
        !cold || self.due.is_some()
    }
}

/// 出了什么事、有没有放回草稿的：怎么说
fn told(why: Option<String>, back: bool) -> Option<String> {
    match (why, back) {
        (Some(why), true) => Some(format!("{why}。{BACK}")),
        (None, true) => Some(BACK.into()),
        (why, false) => why,
    }
}

pub struct Haul {
    pub place: Place,
    /// 走的时候用着的那个
    pub brain: Brain,
    /// 收着的几句，能发了就发
    pub eager: Vec<Eager>,
    /// 有话要发：做完了列表里会多一段、换先后
    pub talks: bool,
    redial: Redial,
}

impl Haul {
    pub fn new(place: Place, mut brain: Brain, files: Vec<Attachment>, eager: Vec<Eager>) -> Haul {
        brain.leave_behind(files);
        let due = (!brain.has_conn()).then(Instant::now);
        let talks = !eager.is_empty() || !brain.unsent().is_empty();
        Haul { place, brain, eager, talks, redial: Redial { due, tries: 0 } }
    }

    pub fn drop_file(&mut self, id: &str) {
        self.brain.tow.retain(|f| f.id != id);
    }

    pub fn idle(&self) -> bool {
        self.eager.is_empty() && self.brain.tow.is_empty() && !self.brain.owes()
    }

    pub fn due(&self) -> Option<Instant> {
        self.redial.due.into_iter().chain(self.brain.doubt).min()
    }

    /// 退出就没了的
    pub fn at_stake(&self) -> Loose {
        let said = self.brain.unsent().into_iter().chain(self.eager.iter().map(Eager::said));
        [self.brain.loses().into_iter().collect(), said.collect(), self.brain.fetch.iter().map(|f| f.said()).collect()]
    }

    /// 不做了：没发出去的放回草稿。回要跟人说的
    pub fn put_back(&mut self, kept: &mut Kept) -> Option<String> {
        let (lost, half) = (self.brain.loses().join("、"), self.brain.fetch.as_ref().map_or(String::new(), |f| f.said()));
        let had = kept.take_back(&self.place, &mut self.brain) | kept.put_back(&self.place, &mut self.brain) | !self.eager.is_empty();
        self.eager.clear();
        self.brain = Brain::new();
        let named = [("没存上", lost), ("没取完", half)].into_iter().filter(|(_, what)| !what.is_empty()).map(|(how, what)| format!("{how}：{what}"));
        let said: Vec<String> = had.then(|| BACK.to_string()).into_iter().chain(named).collect();
        (!said.is_empty()).then(|| said.join("；"))
    }

    /// 往下做：到时候的去连，来了回话的接着。有要跟人说的（没发成、没连上）回一句
    pub fn follow(&mut self, connect: impl Fn(&Place) -> io::Result<Conn>, kept: &mut Kept) -> Option<String> {
        if self.redial.now() {
            self.brain.attach(connect(&self.place));
        }
        self.brain.poll();
        if !self.redial.goes_on(self.brain.connected(), !self.brain.has_conn(), &self.brain.why) {
            return self.put_back(kept).map(|said| format!("没连上，{said}"));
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
        told(self.brain.refused.take(), back)
    }
}

/// 跟那台的助手说了、还没交到的几句。助手一台一个，和在哪个目录没关系
pub struct Words {
    pub place: Place,
    pub aide: Aide,
    redial: Redial,
}

impl Words {
    pub fn new(place: Place, aide: Aide) -> Words {
        let due = aide.cold().then(Instant::now);
        Words { place, aide, redial: Redial { due, tries: 0 } }
    }

    pub fn due(&self) -> Option<Instant> {
        self.redial.due
    }

    /// 不交了：放回草稿；点的没有字，说一声
    pub fn put_back(&mut self, kept: &mut Kept) -> Option<String> {
        let shown = self.aide.unsent().ok();
        let (text, files) = self.aide.leave();
        self.keep(kept, text, files).then(|| BACK.into()).or_else(|| shown.map(|what| format!("没送到：{what}")))
    }

    fn keep(&self, kept: &mut Kept, text: String, files: Vec<Attachment>) -> bool {
        let had = !(text.is_empty() && files.is_empty());
        if had {
            kept.add(&aside(self.place.host.as_deref()), &text, files.into_iter().filter_map(|f| f.path).collect());
        }
        had
    }

    /// 往下做，同 Haul::follow
    pub fn follow(&mut self, connect: impl Fn(&Place) -> io::Result<Conn>, kept: &mut Kept) -> Option<String> {
        if self.redial.now() {
            self.aide.attach(connect(&self.place));
        }
        self.aide.poll();
        if !self.redial.goes_on(self.aide.connected(), self.aide.cold(), &self.aide.why) {
            return self.put_back(kept).map(|said| format!("没连上，{said}"));
        }
        let back = self.aide.give_up().is_some_and(|(text, files)| self.keep(kept, text, files));
        told(self.aide.note.take(), back)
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
            h.redial.due = h.redial.due.map(|at| at.min(Instant::now()));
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

    /// 正取着文件走开了：原来那条线接着取，断了自己再连，从断的地方接着；一直连不上的说停在哪
    #[test]
    #[ignore = "要 edith 的程序"]
    fn fetches_after_you_left() {
        let w = World::new("fetched");
        let (path, all) = file(&w, "大.bin", 1);
        let mut kept = Kept::load(&w.root.join("cfg"));
        let half = |keep: bool| {
            let mut b = w.client();
            until(&mut [&mut b], "连上", |b| idle(b[0]));
            b.fetch_file(&path.to_string_lossy(), &w.root.join("取回来"), keep).unwrap();
            until(&mut [&mut b], "取了一些", |b| b[0].fetch.as_ref().is_some_and(|f| f.got > 0));
            assert!(b.owes());
            Haul::new(place(&w), b, Vec::new(), Vec::new())
        };
        for cut in [false, true] {
            let mut h = half(cut);
            assert!(!h.talks && !h.idle() && h.at_stake()[2].iter().all(|f| f.starts_with("大.bin · 取了")) && h.at_stake()[2].len() == 1);
            let (t, dialed) = (Instant::now(), Cell::new(0));
            if cut {
                w.crash();
            }
            while h.brain.fetched.is_none() {
                assert!(t.elapsed() < Duration::from_secs(12), "取不完");
                std::thread::sleep(Duration::from_millis(2));
                h.redial.due = h.redial.due.map(|at| at.min(Instant::now()));
                let told = h.follow(|_| { dialed.set(dialed.get() + 1); w.conn() }, &mut kept);
                assert!(told.is_none());
            }
            assert!(!h.idle(), "取回来的还没交出去，不能就这么丢了");
            let got = h.brain.fetched.take().unwrap().unwrap();
            assert!((got.keep, dialed.get()) == (cut, cut as u32) && std::fs::read(&got.at).unwrap() == all && h.idle());
        }
        let mut h = half(true);
        w.crash();
        let told = run(&mut h, &mut kept, dead, |_| ()).unwrap();
        assert!(told.starts_with("没连上，没取完：大.bin · 取了"), "{told}");
        // 又回到那里：那个窗口接着取
        let (h, mut b) = (half(true), w.client());
        b.take_up(h.brain);
        until(&mut [&mut b], "取完", |b| b[0].fetched.is_some());
        assert!(std::fs::read(b.fetched.take().unwrap().unwrap().at).unwrap() == all);
    }

    /// 跟助手说了没交到就走开：那条线接着交，断了自己再连，只说一遍；一直连不上的、它不收的放回跟那台助手写着的里
    #[test]
    #[cfg(unix)]
    fn tells_the_assistant_after_you_left() {
        use crate::aide::tests::CUTS;
        let root = std::env::temp_dir().join(format!("edith-words-{}", crate::proto::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut kept = Kept::load(&root.join("cfg"));
        let args = ["-u", "-c", CUTS, &root.to_string_lossy()].map(str::to_string);
        let line = || Conn::spawn("python3", &args, &[], "测试".into(), || {});
        let log = || {
            let all = std::fs::read_to_string(root.join("log")).unwrap_or_default();
            let _ = std::fs::remove_file(root.join("log"));
            all.lines().map(|l| serde_json::from_str::<(String, String)>(l).unwrap()).collect::<Vec<_>>()
        };
        let place = Place { host: Some("那台".into()), dir: String::new() };
        // 走开的时候：连着的，或者正断着的
        let left = |texts: &[&str], on: bool| {
            let mut a = Aide::default();
            if on {
                a.attach(line());
                let t = Instant::now();
                while !a.connected() {
                    assert!(t.elapsed() < Duration::from_secs(12), "连不上");
                    a.poll();
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            texts.iter().for_each(|t| a.say_line(t));
            Words::new(place.clone(), a.carry().unwrap())
        };
        let run = |w: &mut Words, kept: &mut Kept, connect: &dyn Fn() -> io::Result<Conn>| {
            let (t, mut told) = (Instant::now(), None);
            while !w.aide.idle() {
                assert!(t.elapsed() < Duration::from_secs(12), "交不完");
                std::thread::sleep(Duration::from_millis(2));
                w.redial.due = w.redial.due.map(|at| at.min(Instant::now()));
                told = w.follow(|at| { assert_eq!(at.host.as_deref(), Some("那台")); connect() }, kept).or(told);
            }
            told
        };
        // 线通着：接着用，不再连
        let mut w = left(&["头一句", "第二句"], true);
        assert!(w.due().is_none() && w.aide.unsent().is_err(), "刚交出去的先不算没交到");
        assert!(run(&mut w, &mut kept, &|| panic!("线还通着，不用再连")).is_none());
        assert_eq!(log().iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["头一句", "第二句"]);
        // 还没连好就走开：连好了再交
        let mut a = Aide::default();
        a.attach(line());
        a.say_line("还没连好");
        let mut w = Words::new(place.clone(), a.carry().unwrap());
        assert!(!w.aide.connected() && w.due().is_none());
        assert!(run(&mut w, &mut kept, &|| panic!("正连着，不用再连")).is_none() && log().len() == 1);
        // 正断着：这就去连。交到一半又断：编号不变，那头认得
        std::fs::write(root.join("cut"), "").unwrap();
        let mut w = left(&["断着说的"], false);
        assert!(w.due().is_some_and(|at| at <= Instant::now()) && w.aide.unsent() == Ok("断着说的".into()));
        let dialed = Cell::new(0);
        let told = run(&mut w, &mut kept, &|| {
            dialed.set(dialed.get() + 1);
            if dialed.get() == 2 {
                std::fs::remove_file(root.join("cut")).unwrap();
            }
            line()
        });
        let said = log();
        assert!(told.is_none() && dialed.get() == 2 && said.len() == 2 && said[0] == said[1], "{said:?}");
        assert!(kept.draft("@那台").is_empty());
        // 一直连不上：放回去，接在写着的前面
        kept.put("@那台", "写了一半");
        dialed.set(0);
        let told = run(&mut left(&["说不出去"], false), &mut kept, &|| {
            dialed.set(dialed.get() + 1);
            dead()
        });
        assert_eq!((told.as_deref(), dialed.get()), (Some("没连上，没发出去的放回草稿里了"), TRIES + 1));
        assert_eq!(kept.draft("@那台"), "说不出去\n\n写了一半");
        assert!(kept.draft("@").is_empty() && log().is_empty());
        // 交了三回都断在它上面：不再交，说一声，放回去
        kept.put("@那台", "");
        std::fs::write(root.join("cut"), "").unwrap();
        let told = run(&mut left(&["弄断它的"], false), &mut kept, &line).unwrap();
        assert!(told.starts_with("和助手断开了") && told.ends_with(BACK), "{told}");
        assert_eq!((kept.draft("@那台"), log().len()), ("弄断它的", 3));
        // 没网、没回应的一直等着，不是试几次就算了；起都起不来的才算
        kept.put("@那台", "");
        let mut w = left(&["等网来的"], false);
        dialed.set(0);
        let told = run(&mut w, &mut kept, &|| {
            dialed.set(dialed.get() + 1);
            if dialed.get() > 9 {
                return Err(io::ErrorKind::NotFound.into());
            }
            Conn::spawn("sh", &["-c".into(), "echo 'ssh: connect to host x port 22: Operation timed out' >&2; exit 255".into()], &[], "测试".into(), || {})
        });
        assert_eq!((told.as_deref(), dialed.get(), kept.draft("@那台")), (Some("没连上，没发出去的放回草稿里了"), 10, "等网来的"));
        // 点的回答没有字能放回去：写清楚哪个没送到
        let mut a = Aide::default();
        a.answer(serde_json::json!({ "id": "Q", "answer": { "answers": ["甲"] } }), String::new());
        let mut w = Words::new(place.clone(), a.carry().unwrap());
        assert_eq!(w.put_back(&mut kept).as_deref(), Some("没送到：甲"));
        assert!(w.aide.idle() && kept.draft("@那台") == "等网来的");
        let _ = std::fs::remove_dir_all(&root);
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
