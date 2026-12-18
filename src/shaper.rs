//! 后台排版：一个线程拿主线程字体库的克隆（字体 id 一样），把段的行排好整份交回。
//! 看得见的先排（优先级高），然后是滚动方向前后的段（预排）。同一段的新请求顶掉旧的。

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use cosmic_text::{Buffer, BufferLine, FontSystem, Metrics};

pub struct Job {
    pub key: u64,
    pub ver: u32,
    pub lines: Vec<BufferLine>,
    pub w: f32,
    pub prio: u64,
}

pub struct Done {
    pub key: u64,
    pub ver: u32,
    pub buffer: Buffer,
    pub w: f32,
    pub height: f32,
    pub max_w: f32,
    pub ms: f64,
}

type Queue = Arc<(Mutex<Vec<Job>>, Condvar)>;

pub struct Shaper {
    q: Queue,
    rx: Receiver<Done>,
    pub shaped: u64,
    pub shape_ms: f64,
}

impl Shaper {
    pub fn new(fs: &FontSystem, wake: impl Fn() + Send + 'static) -> Shaper {
        let q: Queue = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let (tx, rx): (Sender<Done>, Receiver<Done>) = channel();
        let locale = fs.locale().to_string();
        let db = fs.db().clone();
        let q2 = q.clone();
        std::thread::Builder::new()
            .name("shaper".into())
            .spawn(move || {
                let mut fs = FontSystem::new_with_locale_and_db(locale, db);
                loop {
                    let job = {
                        let (m, cv) = &*q2;
                        let mut v = m.lock().unwrap();
                        while v.is_empty() {
                            v = cv.wait(v).unwrap();
                        }
                        let best = (0..v.len()).max_by_key(|&i| v[i].prio).unwrap();
                        v.swap_remove(best)
                    };
                    let t = Instant::now();
                    let mut b = Buffer::new_empty(Metrics::new(crate::chat::FONT, crate::chat::LINE));
                    b.lines = job.lines;
                    b.set_size(Some(job.w), None);
                    b.shape_until_scroll(&mut fs, false);
                    let (mut h, mut mw) = (0f32, 0f32);
                    for r in b.layout_runs() {
                        h = r.line_top + r.line_height;
                        mw = mw.max(r.line_w);
                    }
                    let done = Done { key: job.key, ver: job.ver, buffer: b, w: job.w, height: h, max_w: mw, ms: t.elapsed().as_secs_f64() * 1000.0 };
                    if tx.send(done).is_err() {
                        return;
                    }
                    wake();
                }
            })
            .expect("shaper thread");
        Shaper { q, rx, shaped: 0, shape_ms: 0.0 }
    }

    /// 排一段；同一段（key）已经在排队的换成这个
    pub fn push(&self, job: Job) {
        let (m, cv) = &*self.q;
        let mut v = m.lock().unwrap();
        if let Some(old) = v.iter_mut().find(|j| j.key == job.key) {
            *old = job;
        } else {
            v.push(job);
        }
        cv.notify_one();
    }

    /// 只留 keep(优先级) 为真的（滚走了的预排不要了）
    pub fn retain_above_fn(&self, keep: impl Fn(u64) -> bool) {
        self.q.0.lock().unwrap().retain(|j| keep(j.prio));
    }

    pub fn try_recv(&mut self) -> Option<Done> {
        let d = self.rx.try_recv().ok()?;
        self.shaped += 1;
        self.shape_ms += d.ms;
        Some(d)
    }

    pub fn recv_until(&mut self, deadline: Instant) -> Option<Done> {
        let now = Instant::now();
        if now >= deadline {
            return self.try_recv();
        }
        match self.rx.recv_timeout(deadline - now) {
            Ok(d) => {
                self.shaped += 1;
                self.shape_ms += d.ms;
                Some(d)
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    pub fn queued(&self) -> usize {
        self.q.0.lock().unwrap().len()
    }
}

#[allow(dead_code)]
pub fn _assert_send() {
    fn s<T: Send>() {}
    s::<Buffer>();
    s::<Duration>();
}

#[cfg(test)]
mod tests {
    use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};

    fn glyphs(fs: &mut FontSystem, text: &str) -> Vec<(String, u16, usize)> {
        glyphs_in(fs, text, Family::Monospace)
    }

    fn glyphs_in(fs: &mut FontSystem, text: &str, fam: Family) -> Vec<(String, u16, usize)> {
        let mut b = Buffer::new(fs, Metrics::new(13.0, 20.0));
        b.set_size(Some(2000.0), None);
        b.set_text(text, &Attrs::new().family(fam), Shaping::Advanced, None);
        b.shape_until_scroll(fs, false);
        let mut out = Vec::new();
        for r in b.layout_runs() {
            for g in r.glyphs {
                let name = fs.db().face(g.font_id).map(|f| f.post_script_name.clone()).unwrap_or_default();
                out.push((name, g.glyph_id, g.start));
            }
        }
        out
    }

    #[test]
    fn cloned_db_shapes_the_same() {
        let mut main = FontSystem::new();
        main.db_mut().set_sans_serif_family("PingFang SC");
        main.db_mut().set_monospace_family("Menlo");
        let line = "| 本文 | 目录与模块、线程模型、JSON 同构规则、QML ↔ C++ 约定 |";
        let a = glyphs(&mut main, line);
        let mut worker = FontSystem::new_with_locale_and_db(main.locale().to_string(), main.db().clone());
        let b = glyphs(&mut worker, line);
        let fonts = |v: &Vec<(String, u16, usize)>| {
            let mut s: Vec<String> = v.iter().map(|x| x.0.clone()).collect();
            s.dedup();
            s
        };
        println!("main  : {} glyphs, fonts {:?}", a.len(), fonts(&a));
        println!("worker: {} glyphs, fonts {:?}", b.len(), fonts(&b));
        println!("main zero glyphs: {}, worker zero glyphs: {}", a.iter().filter(|g| g.1 == 0).count(), b.iter().filter(|g| g.1 == 0).count());
        assert_eq!(a, b);
        let mut named: Vec<String> = glyphs_in(&mut main, line, Family::Name("Menlo")).into_iter().map(|g| g.0).collect();
        named.dedup();
        println!("named Menlo: {named:?}");
    }
}

#[cfg(test)]
mod grow_tests {
    use cosmic_text::{Attrs, AttrsList, Buffer, BufferLine, FontSystem, LineEnding, Metrics, Shaping};

    fn runs(b: &Buffer) -> (usize, f32) {
        let mut h = 0.0;
        let mut n = 0;
        for r in b.layout_runs() {
            n += 1;
            h = r.line_top + r.line_height;
        }
        (n, h)
    }

    #[test]
    fn growing_buffer() {
        let mut fs = FontSystem::new();
        let mut b = Buffer::new_empty(Metrics::new(15.0, 22.0));
        b.lines.clear();
        for round in 0..3 {
            for k in 0..3 {
                b.lines.push(BufferLine::new(format!("第 {round} 轮第 {k} 行"), LineEnding::Lf, AttrsList::new(&Attrs::new()), Shaping::Advanced));
            }
            b.set_size(Some(600.0), None);
            crate::chat::mark_dirty(&mut b);
            b.shape_until_scroll(&mut fs, false);
            assert_eq!(runs(&b).0, b.lines.len(), "第 {round} 轮加的行没排");
        }
    }
}
