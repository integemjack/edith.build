//! 人去了别的机器、关了窗口，没传完的附件在后面接着传：原来那条线还通着就接着用，不用再登录一次；断了的自己再连，越隔越久。
//! 传到哪了、传完了都记在草稿里（kept.rs）；又打开那段的，交还给那个窗口传。

use std::io;
use std::time::Instant;

use crate::brain::{AFRESH, Attachment, Pace, introduce};
use crate::fleet::next_try;
use crate::places::Place;
use crate::proto::{Conn, Incoming};

/// 不是没网、没回应的，再试也多半一样：试这么几次
const TRIES: u32 = 3;

pub struct Haul {
    pub place: Place,
    files: Vec<Attachment>,
    conn: Option<Conn>,
    /// 路上的一块：回话认哪个、哪个附件的、多大、什么时候发的
    out: Option<(u64, String, u64, Instant)>,
    pace: Pace,
    /// 什么时候（再）连；一连几次没连上了
    pub due: Option<Instant>,
    tries: u32,
}

impl Haul {
    pub fn new(place: Place, files: Vec<Attachment>, line: Option<Conn>) -> Haul {
        let mut haul = Haul { place, files: Vec::new(), conn: None, out: None, pace: Pace::default(), due: Some(Instant::now()), tries: 0 };
        haul.more(files, line);
        haul
    }

    /// 又有几个；手上没有线的，用这条
    pub fn more(&mut self, files: Vec<Attachment>, line: Option<Conn>) {
        self.files.extend(files);
        if let Some(line) = line.filter(|_| self.conn.is_none()) {
            (self.conn, self.due) = (Some(line.go(&self.place.dir)), None);
        }
    }

    pub fn drop_file(&mut self, id: &str) {
        self.files.retain(|f| f.id != id);
    }

    pub fn idle(&self) -> bool {
        self.files.is_empty()
    }

    /// 往下做：到时候的去连，回了的传下一块。note：又传了一些、传完了，草稿里还有没有它
    pub fn follow(&mut self, connect: impl Fn(&Place) -> io::Result<Conn>, mut note: impl FnMut(&Attachment) -> bool) {
        if self.due.take_if(|at| *at <= Instant::now()).is_some() {
            self.conn = connect(&self.place).ok();
            if self.conn.is_none() {
                return self.files.clear();
            }
        }
        while let Some(conn) = &mut self.conn
            && let Some(message) = conn.next()
        {
            match message {
                Incoming::Request { id, method, params } if method == "initialize" => {
                    conn.reply(id, Ok(introduce(false)));
                    if params["early"] == true {
                        self.begin();
                    }
                }
                Incoming::Request { id, .. } => conn.reply(id, Err((-32601, "没有这个方法"))),
                Incoming::Event { method, .. } if method == "initialized" => self.begin(),
                Incoming::Reply { id, result } if self.out.as_ref().is_some_and(|o| o.0 == id) => {
                    let Some((_, file, len, sent)) = self.out.take() else { continue };
                    self.tries = 0;
                    if let Some(i) = self.files.iter().position(|f| f.id == file) {
                        let f = &mut self.files[i];
                        let on = match result {
                            Ok(r) => {
                                self.pace.took(len as usize, sent.elapsed());
                                f.took(len, &r);
                                note(f) && f.path.is_none()
                            }
                            // 不收的先不传了：打开那段时会再试，也说得出为什么
                            Err((_, why)) => {
                                f.sent = 0;
                                why.contains(AFRESH)
                            }
                        };
                        if !on {
                            self.files.remove(i);
                        }
                    }
                    self.put();
                }
                Incoming::Closed(why) => {
                    (self.conn, self.out) = (None, None);
                    self.due = next_try(&why, self.tries, TRIES);
                    self.tries += 1;
                    if self.due.is_none() {
                        self.files.clear();
                    }
                }
                _ => {}
            }
        }
    }

    /// 连好了
    fn begin(&mut self) {
        if self.out.is_none() {
            self.files.iter_mut().for_each(Attachment::resume);
            self.pace = Pace::default();
            self.put();
        }
    }

    /// 传下一块，一个一个来；读不了的不管了
    fn put(&mut self) {
        let Some(conn) = &mut self.conn else { return };
        while let Some(f) = self.files.first() {
            match f.next(&self.pace) {
                Ok((params, len)) => return self.out = Some((conn.request("files.put", params), f.id.clone(), len, Instant::now())),
                Err(_) => drop(self.files.remove(0)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::tests::{World, until};
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    /// 做到都传完、都不管了：各个附件每回说的（传到哪、放在哪）
    fn run(h: &mut Haul, connect: impl Fn() -> io::Result<Conn>, note: impl Fn(&Attachment) -> bool) -> Vec<Attachment> {
        let (t, all) = (Instant::now(), RefCell::new(Vec::new()));
        while !h.idle() {
            assert!(t.elapsed() < Duration::from_secs(12), "传不完：{:?}", all.borrow().last());
            std::thread::sleep(Duration::from_millis(2));
            // 不等那几秒
            h.due = h.due.map(|at| at.min(Instant::now()));
            h.follow(|_| connect(), |f| {
                all.borrow_mut().push(f.clone());
                note(f)
            });
        }
        all.into_inner()
    }

    /// 传到一半去了别的机器：原来那条线接着用，从停下的地方接着；断了的自己再连；那边清掉了的从头；没人要了、读不了的不传
    #[test]
    #[ignore = "要 edith 的程序"]
    fn goes_on_after_you_left() {
        let w = World::new("haul");
        let from = |name: &str, seed: u32| {
            let (path, all) = (w.root.join(name), (0..12_000_000u32).map(|n| ((n >> 8) ^ n ^ seed) as u8).collect::<Vec<_>>());
            std::fs::write(&path, &all).unwrap();
            (path, all)
        };
        let (one, two) = (from("甲.bin", 1), from("乙.bin", 2));
        let there = |f: &Attachment| std::fs::read(f.path.as_ref().unwrap()).unwrap();
        let place = Place { host: None, dir: w.root.join("work").to_string_lossy().into_owned() };
        // 传了一些就走
        let begun = |both: bool| {
            let mut b = w.client();
            b.attach_file(one.0.clone(), false).unwrap();
            until(&mut [&mut b], "传了一些", |b| b[0].files[0].sent > 0);
            if both {
                b.attach_file(two.0.clone(), false).unwrap();
            }
            b.stow();
            let (files, line) = (b.undone(), b.leave());
            assert!(line.is_some() && files[0].sent > 0 && files.len() == 1 + both as usize);
            (files, line)
        };
        let (files, line) = begun(true);
        let all = run(&mut Haul::new(place.clone(), files.clone(), line), || panic!("线还通着，不用再连"), |_| true);
        assert!(all[0].id == files[0].id && all[0].sent > files[0].sent, "从停下的地方接着");
        assert!(all.windows(2).any(|f| f[0].id == f[1].id && f[1].sent - f[0].sent > 64 << 10), "快的线路一块大一些");
        let done: Vec<&Attachment> = all.iter().filter(|f| f.path.is_some()).collect();
        assert!(done.len() == 2 && there(done[0]) == one.1 && there(done[1]) == two.1);
        // 传着又断了：再连，从断的地方接着；连着断几次也行，只要中间传动了
        let (files, line) = begun(false);
        let (dialed, had) = (Cell::new(0), Cell::new(0));
        let mut h = Haul::new(place.clone(), files, line);
        let all = run(&mut h, || {
            dialed.set(dialed.get() + 1);
            w.conn()
        }, |f| {
            assert!(f.sent > had.get(), "没有从头");
            had.set(f.sent);
            if dialed.get() < 5 {
                w.crash();
            }
            true
        });
        assert!(dialed.get() == 5 && there(all.last().unwrap()) == one.1, "连了 {} 次", dialed.get());
        // 那边把传了一半的清掉了；线早断了的：自己连上，从头传
        let (files, _) = begun(false);
        std::fs::remove_dir_all(w.root.join("home/uploads").join(&files[0].id)).unwrap();
        let all = run(&mut Haul::new(place.clone(), files.clone(), None), || w.conn(), |_| true);
        assert!(there(all.last().unwrap()) == one.1);
        // 走开以后文件改了：从头传改过的
        let (files, line) = begun(false);
        let one = from("甲.bin", 3);
        std::fs::File::options().write(true).open(&one.0).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
        let all = run(&mut Haul::new(place.clone(), files.clone(), line), || panic!("线还通着"), |_| true);
        assert!(there(all.last().unwrap()) == one.1);
        // 草稿里没有它了；连不上、起不来的试几次就算了；读不了的跳过去，后面的照样传
        assert_eq!(run(&mut Haul::new(place.clone(), files.clone(), None), || w.conn(), |_| false).len(), 1);
        dialed.set(0);
        let dead = || {
            dialed.set(dialed.get() + 1);
            Conn::spawn("sh", &["-c".into(), "exit 1".into()], &[], "测试".into(), || {})
        };
        assert!(run(&mut Haul::new(place.clone(), files.clone(), None), dead, |_| true).is_empty() && dialed.get() == TRIES + 1);
        assert!(run(&mut Haul::new(place.clone(), files.clone(), None), || Err(io::ErrorKind::NotFound.into()), |_| true).is_empty());
        let (files, line) = begun(true);
        std::fs::remove_file(&one.0).unwrap();
        let all = run(&mut Haul::new(place, files.clone(), line), || panic!("线还通着"), |_| true);
        assert!(all.iter().all(|f| f.id == files[1].id) && there(all.last().unwrap()) == two.1);
    }

    /// 一块一块来：那边说了两遍连好了也只传一份，不是回这一块的不算
    #[cfg(unix)]
    #[test]
    fn sends_one_piece_at_a_time() {
        let dir = std::env::temp_dir().join(format!("edith-haul-{}", crate::proto::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("甲"), [7; 200_000]).unwrap();
        let said = [r#"{"id":"a","method":"initialize","params":{"early":true}}"#, r#"{"method":"initialized"}"#, r#"{"id":99,"result":{"path":"/别的"}}"#];
        let script = format!("printf '%s\\n' {}; cat > '{}'", said.map(|l| format!("'{l}'")).join(" "), dir.join("收到").display());
        let file = Attachment { path: None, from: dir.join("甲"), ..Attachment::there("甲".into()) };
        let mut h = Haul::new(Place::default(), vec![file], None);
        let t = Instant::now();
        let got = || std::fs::read_to_string(dir.join("收到")).unwrap_or_default();
        while t.elapsed() < Duration::from_millis(600) || got().is_empty() {
            assert!(t.elapsed() < Duration::from_secs(10));
            h.follow(|_| Conn::spawn("sh", &["-c".into(), script.clone()], &[], "测试".into(), || {}), |_| panic!("还没回"));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!((got().matches("files.put").count(), h.idle()), (1, false));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
