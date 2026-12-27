//! 那台没装本地语音时跟助手说话（aide.rs）：听用系统自带的识别（ear.rs），念用系统自带的声音（mouth.rs）。
//! 只当自己是那台的一个本地语音，跟后台程序说的是同一套话（voice.listened、voice.spoken、voice.speak）：
//! 一句话要不要交、插话、停下、不念的那些，都还是它管。这里管断句：有声音才开始认，停顿够了算一句。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::ear::{self, Ear, Said};
use crate::mouth;
use crate::voice::HEARD;

/// 发给后台程序
pub type Tell = Arc<dyn Fn(&str, Value) + Send + Sync>;
/// 交给界面的：一段声音（第几回的，见 hush），或者为什么用不了
pub type Given = Result<(u32, Vec<u8>), String>;
pub type Give = Arc<dyn Fn(Given) + Send + Sync>;
/// 麦克风收到的送到哪
pub type Heard = Arc<Mutex<Option<Sender<In>>>>;

const fn ms(n: usize) -> usize {
    HEARD as usize / 1000 * n
}

/// 开口之前的也要：头一个字常常很轻
const BEFORE: usize = ms(400);
/// 响这么久才算开口
const OPENS: usize = ms(60);
/// 旁边一直有声音、等不到停顿：字这么久没变也算说完了；一个字都没有的当杂音
const SAME: usize = ms(2000);
const NOISE: usize = ms(8000);
/// 说完了等最后几个字：这么久没有新的就算了
const LAST: Duration = Duration::from_secs(5);

/// 这台能不能这样说
pub fn able() -> bool {
    ear::able() && mouth::able()
}

/// 同上，每帧画的时候问：只看一回
pub fn usual() -> bool {
    static ABLE: LazyLock<bool> = LazyLock::new(able);
    *ABLE
}

pub enum In {
    Heard(Vec<i16>),
    Ear(u32, Said),
    Over,
}

/// 念的：第几回的、快慢、写出来的字（没有是这一轮写完了）
struct Words(u32, f64, Option<String>);

pub struct Parley {
    ear: Sender<In>,
    mouth: Sender<Words>,
    tell: Tell,
    cut: Arc<AtomicU32>,
}

impl Parley {
    /// 准许了就开始听；pause：停多久算说完一句（毫秒）
    pub fn new(pause: u64, heard: Heard, tell: Tell, give: Give) -> Parley {
        let ((ear, ears), (mouth, words)) = (channel(), channel());
        let cut = Arc::new(AtomicU32::new(0));
        let (say, sound, now) = (tell.clone(), give.clone(), cut.clone());
        std::thread::spawn(move || {
            // 系统头一回合成要多等近一秒：趁还没开口先走一遍
            let _ = mouth::say("好", "zh", 1.0);
            speaks(words, &now, &say, &sound)
        });
        let (tx, say, why) = (ear.clone(), tell.clone(), give.clone());
        let open = move |n: u32| {
            let tx = tx.clone();
            let ear = Ear::new(Box::new(move |said| drop(tx.send(In::Ear(n, said)))));
            ear.map(|ear| Box::new(ear) as Box<dyn Hears>)
        };
        std::thread::spawn(move || Listener::new(ms(pause as usize), Box::new(open), say, why).run(ears));
        let mine = ear.clone();
        let asked = ear::allow(move |yes| {
            if yes {
                *heard.lock().unwrap() = Some(mine.clone());
            } else {
                give(Err("没装本地语音，也没让用系统的语音识别".into()));
            }
        });
        if !asked {
            // 问得了没有才会到这：刚断了网
            let _ = ear.send(In::Ear(0, Said::Over(Some("现在连不上".into()))));
        }
        Parley { ear, mouth, tell, cut }
    }

    /// 后台程序叫念的
    pub fn speak(&self, what: &Value, pace: f64) {
        let words = |text| drop(self.mouth.send(Words(self.cut.load(Relaxed), pace, text)));
        match what["type"].as_str() {
            Some("text") => words(Some(what["text"].as_str().unwrap_or("").into())),
            Some("flush") => words(None),
            Some("cancel") => {
                self.hush();
                (self.tell)("voice.spoken", json!({ "type": "cancelled" }));
            }
            _ => {}
        }
    }

    /// 正在念的、还没念的都不要了
    pub fn hush(&self) {
        self.cut.fetch_add(1, Relaxed);
    }

    /// 这段声音还要不要
    pub fn wants(&self, n: u32) -> bool {
        n == self.cut.load(Relaxed)
    }
}

impl Drop for Parley {
    fn drop(&mut self) {
        self.hush();
        let _ = self.ear.send(In::Over);
    }
}

// ---------------- 听 ----------------

/// 系统的识别；测试换成假的
trait Hears: Send {
    fn hear(&self, pcm: &[i16]);
    fn finish(&self);
}

impl Hears for Ear {
    fn hear(&self, pcm: &[i16]) {
        Ear::hear(self, pcm)
    }

    fn finish(&self) {
        Ear::finish(self)
    }
}

/// 说的一句
struct Turn {
    n: u32,
    ear: Box<dyn Hears>,
    /// 它准备好之前的先留着
    early: Option<Vec<i16>>,
    text: String,
    /// 一共多久、静了多久、字多久没变
    long: usize,
    quiet: usize,
    same: usize,
    /// 响了多少（每个采样加一次）
    loud: f32,
    closed: Option<Instant>,
    over: bool,
}

impl Turn {
    /// floor：旁边一直有的声音
    fn hear(&mut self, pcm: &[i16], floor: f32) {
        match &mut self.early {
            Some(early) => early.extend_from_slice(pcm),
            None => self.ear.hear(pcm),
        }
        self.long += pcm.len();
        self.same += pcm.len();
        let loud = crate::print::loud(pcm);
        self.loud += loud * pcm.len() as f32;
        self.quiet = if loud < f32::max(0.05, floor * 1.2) { self.quiet + pcm.len() } else { 0 };
    }

    fn close(&mut self) {
        // 还没准备好的等它好了再收
        if self.early.is_none() {
            self.ear.finish();
        }
        self.closed.get_or_insert_with(Instant::now);
    }
}

struct Listener {
    pause: usize,
    open: Box<dyn Fn(u32) -> Option<Box<dyn Hears>> + Send>,
    tell: Tell,
    give: Give,
    /// 说完了在等最后几个字的、正在说的
    turns: VecDeque<Turn>,
    n: u32,
    before: VecDeque<i16>,
    loud: usize,
    /// 旁边一直有的声音有多响：听了半天没有字的就是它，再开口得比它响
    floor: f32,
}

impl Listener {
    fn new(pause: usize, open: Box<dyn Fn(u32) -> Option<Box<dyn Hears>> + Send>, tell: Tell, give: Give) -> Listener {
        Listener { pause, open, tell, give, turns: VecDeque::new(), n: 0, before: VecDeque::new(), loud: 0, floor: 0.0 }
    }

    fn run(mut self, from: Receiver<In>) {
        loop {
            match from.recv_timeout(Duration::from_millis(500)) {
                Ok(In::Heard(pcm)) => self.heard(&pcm),
                Ok(In::Ear(n, said)) => self.said(n, said),
                Err(RecvTimeoutError::Timeout) => {}
                Ok(In::Over) | Err(RecvTimeoutError::Disconnected) => return,
            }
            self.settle();
        }
    }

    fn send(&self, kind: &str, text: &str) {
        (self.tell)("voice.listened", json!({ "type": kind, "text": text }));
    }

    fn heard(&mut self, pcm: &[i16]) {
        if let Some(t) = self.turns.back_mut().filter(|t| t.closed.is_none()) {
            t.hear(pcm, self.floor);
            let done = if t.text.is_empty() { t.long > NOISE } else { t.same > SAME };
            if t.quiet >= self.pause || done {
                t.close();
            }
            return;
        }
        self.before.extend(pcm);
        self.before.drain(..self.before.len().saturating_sub(BEFORE));
        let loud = crate::print::loud(pcm);
        self.loud = if loud > f32::max(0.06, self.floor * 1.6) { self.loud + pcm.len() } else { 0 };
        // 静下来了慢慢放低
        self.floor -= (self.floor - loud).max(0.0) * 0.05;
        if self.loud < OPENS {
            return;
        }
        self.loud = 0;
        self.n += 1;
        let Some(ear) = (self.open)(self.n) else { return self.lost("现在连不上") };
        let mut turn = Turn { n: self.n, ear, early: Some(Vec::new()), text: String::new(), long: 0, quiet: 0, same: 0, loud: 0.0, closed: None, over: false };
        turn.hear(&self.before.drain(..).collect::<Vec<_>>(), self.floor);
        self.turns.push_back(turn);
        self.send("speech_start", "");
    }

    fn said(&mut self, n: u32, said: Said) {
        let last = self.n == n;
        let Some(t) = self.turns.iter_mut().find(|t| t.n == n) else {
            if let Said::Over(Some(why)) = said {
                self.lost(&why);
            }
            return;
        };
        match said {
            Said::Ready => {
                t.ear.hear(&t.early.take().unwrap_or_default());
                if t.closed.is_some() {
                    t.close();
                }
            }
            Said::Text(text) if text != t.text => {
                (t.text, t.same) = (text.clone(), 0);
                t.closed = t.closed.map(|_| Instant::now()); // 来得晚，可是还在来
                if last {
                    self.send("partial", &text);
                }
            }
            Said::Text(_) => {}
            Said::Over(why) => {
                t.over = true;
                if let Some(why) = why.filter(|_| t.text.is_empty()) {
                    self.lost(&why);
                }
            }
        }
    }

    /// 完了的按先后交出去
    fn settle(&mut self) {
        let had = self.turns.len();
        while self.turns.front().is_some_and(|t| t.over || t.closed.is_some_and(|at| at.elapsed() > LAST)) {
            let t = self.turns.pop_front().unwrap();
            if t.text.is_empty() && t.long > NOISE {
                self.floor = t.loud / t.long as f32;
            }
            self.send(if t.text.is_empty() { "speech_end" } else { "final" }, &t.text);
        }
        // 又开口了：上一句的字来得晚，那头会当成你说完了
        if self.turns.len() < had && !self.turns.is_empty() {
            self.send("speech_start", "");
        }
    }

    fn lost(&self, why: &str) {
        (self.give)(Err(format!("系统的语音识别用不了：{why}")));
    }
}

// ---------------- 念 ----------------

/// 写好的整句到哪为止。代码块、公式、表格要整个写完：拆开了就认不出来，会照着念
fn whole(text: &str) -> usize {
    let (mut end, mut line, mut last) = (0, 0, ' ');
    let (mut fence, mut table) = (None, false);
    for (i, c) in text.char_indices() {
        if i == line && std::mem::take(&mut table) && c != '|' {
            end = i;
        }
        if c == '\n' {
            let row = text[line..i].trim_start();
            fence = match fence {
                Some(mark) => Some(mark).filter(|m| !row.contains(m)),
                None if row.starts_with("```") => Some("```"),
                None => (row.matches("$$").count() == 1).then_some("$$"),
            };
            (line, table) = (i + 1, row.starts_with('|'));
        }
        // 英文的后面要有空格，「1. 」、网址里的问号不算
        let gap = c.is_whitespace() && ("?!;".contains(last) || last == '.' && text[..i - 1].ends_with(|c: char| c.is_alphabetic()));
        if fence.is_none() && !table && !text[line.min(i)..].starts_with('|') {
            if "。！？；\n".contains(c) || gap {
                end = i + c.len_utf8();
            } else {
                if "?!;".contains(last) && !c.is_ascii() {
                    end = i;
                }
                if end == i && "」』”）)\"".contains(c) {
                    end = i + c.len_utf8();
                }
            }
        }
        last = c;
    }
    end
}

/// 头一句不等写完：说够五个字、有个停顿就先念到那里（同本地语音的切法）。代码、公式、表格、标题这些照旧等整个的
fn start(text: &str) -> usize {
    if text.trim_start().starts_with(['`', '$', '|', '#', '>', '-', '*']) {
        return 0;
    }
    let mut words = 0;
    for (i, c) in text.char_indices() {
        if words >= 5 && "，、：".contains(c) {
            return i + c.len_utf8();
        }
        if "`$|[*\n".contains(c) {
            return 0;
        }
        words += c.is_alphanumeric() as usize;
    }
    0
}

/// 边写边念：写好一句念一句，念着的时候又写好的几句下一回一起念
fn speaks(from: Receiver<Words>, cut: &AtomicU32, tell: &Tell, give: &Give) {
    // 还没念的；这一轮念过的（看说的是哪种话）
    let (mut text, mut said, mut now) = (String::new(), String::new(), 0);
    let mut next = None;
    while let Some(Words(n, pace, more)) = next.take().or_else(|| from.recv().ok()) {
        if n != now {
            (text, said, now) = (String::new(), String::new(), n);
        }
        let flush = more.is_none();
        text += &more.unwrap_or_default();
        if !flush {
            // 又写了的一起看
            next = from.try_recv().ok();
            if next.is_some() {
                continue;
            }
        }
        let end = match whole(&text) {
            _ if flush => text.len(),
            0 if said.is_empty() => start(&text),
            end => end,
        };
        let ready = mouth::words(&text.drain(..end).collect::<String>());
        said += &ready;
        for part in mouth::parts(&ready) {
            if cut.load(Relaxed) != n {
                break;
            }
            match mouth::say(&part, mouth::tongue(&said), pace) {
                Ok(pcm) => give(Ok((n, pcm))),
                Err(why) => return give(Err(why)),
            }
        }
        if flush {
            said.clear();
            if cut.load(Relaxed) == n {
                tell("voice.spoken", json!({ "type": "done" }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Log = Arc<Mutex<Vec<String>>>;

    struct Fake(Log, u32);

    impl Hears for Fake {
        fn hear(&self, pcm: &[i16]) {
            self.0.lock().unwrap().push(format!("听{} {}", self.1, pcm.len() / ms(1)));
        }

        fn finish(&self) {
            self.0.lock().unwrap().push(format!("收{}", self.1));
        }
    }

    fn listener() -> (Listener, Log, Log) {
        let (ears, told) = (Log::default(), Log::default());
        let (e, t, g) = (ears.clone(), told.clone(), told.clone());
        let l = Listener::new(
            ms(450),
            Box::new(move |n| Some(Box::new(Fake(e.clone(), n)))),
            Arc::new(move |_, v| t.lock().unwrap().push(format!("{} {}", v["type"].as_str().unwrap(), v["text"].as_str().unwrap()).trim().into())),
            Arc::new(move |r| g.lock().unwrap().push(r.unwrap_err())),
        );
        (l, ears, told)
    }

    fn sound(l: &mut Listener, long: usize, level: i16) {
        for _ in 0..long / 20 {
            l.heard(&vec![level; ms(20)]);
            l.settle();
        }
    }

    fn says(l: &mut Listener, n: u32, said: Said) {
        l.said(n, said);
        l.settle();
    }

    fn took(log: &Log) -> Vec<String> {
        std::mem::take(&mut *log.lock().unwrap())
    }

    #[test]
    fn a_pause_ends_the_sentence() {
        let (mut l, ears, told) = listener();
        // 静着、敲一下桌子：不开始
        sound(&mut l, 1000, 0);
        sound(&mut l, 40, 3000);
        sound(&mut l, 1000, 0);
        assert!(took(&told).is_empty() && took(&ears).is_empty());
        // 开口：前面那一小段也要；它准备好之前的不丢
        sound(&mut l, 100, 3000);
        assert_eq!(took(&told), ["speech_start"]);
        assert!(took(&ears).is_empty());
        says(&mut l, 1, Said::Ready);
        assert_eq!(took(&ears), ["听1 440"]);
        says(&mut l, 1, Said::Text("看一下".into()));
        says(&mut l, 1, Said::Text("看一下".into()));
        // 说着话的小停顿不算
        sound(&mut l, 300, 0);
        sound(&mut l, 100, 3000);
        assert!(took(&ears).iter().all(|e| e.starts_with('听')));
        sound(&mut l, 440, 0);
        assert!(took(&ears).iter().all(|e| e.starts_with('听')));
        sound(&mut l, 20, 0);
        assert_eq!(took(&ears), ["听1 20", "收1"]);
        // 最后几个字来了才交；这时又开口了，后一句等前一句
        sound(&mut l, 80, 3000);
        says(&mut l, 2, Said::Ready);
        says(&mut l, 2, Said::Text("再".into()));
        says(&mut l, 1, Said::Text("看一下日志".into()));
        says(&mut l, 2, Said::Over(None));
        assert_eq!(took(&told), ["partial 看一下", "speech_start", "partial 再"]);
        says(&mut l, 1, Said::Over(None));
        assert_eq!(took(&told), ["final 看一下日志", "final 再"]);
    }

    #[test]
    fn a_late_sentence_does_not_end_the_next() {
        let (mut l, _, told) = listener();
        sound(&mut l, 100, 3000);
        says(&mut l, 1, Said::Ready);
        says(&mut l, 1, Said::Text("先跑测试".into()));
        sound(&mut l, 700, 0);
        sound(&mut l, 100, 3000);
        assert_eq!(took(&told), ["speech_start", "partial 先跑测试", "speech_start"]);
        says(&mut l, 1, Said::Over(None));
        assert_eq!(took(&told), ["final 先跑测试", "speech_start"]);
    }

    #[test]
    fn noise_does_not_go_on_forever() {
        let (mut l, ears, told) = listener();
        // 一直响、没有字
        sound(&mut l, 8040, 1500);
        says(&mut l, 1, Said::Ready);
        assert_eq!(took(&ears).last().unwrap(), "收1", "准备好得晚也收得了");
        says(&mut l, 1, Said::Over(None));
        assert_eq!(took(&told), ["speech_start", "speech_end"]);
        // 就是旁边的声音：不再当成开口，比它响的才是
        sound(&mut l, 3000, 1500);
        assert!(took(&told).is_empty());
        // 有字，后面一直有杂音
        sound(&mut l, 100, 3000);
        says(&mut l, 2, Said::Ready);
        says(&mut l, 2, Said::Text("好".into()));
        sound(&mut l, 1900, 3000);
        assert!(!took(&ears).contains(&"收2".to_string()));
        sound(&mut l, 120, 3000);
        assert!(took(&ears).contains(&"收2".to_string()));
        // 最后几个字一直不来：有的先交
        l.turns[0].closed = Instant::now().checked_sub(LAST + LAST);
        l.settle();
        assert_eq!(took(&told), ["speech_start", "partial 好", "final 好"]);
        // 认不了了
        sound(&mut l, 100, 3000);
        says(&mut l, 3, Said::Over(Some("没有网".into())));
        assert_eq!(took(&told), ["speech_start", "系统的语音识别用不了：没有网", "speech_end"]);
    }

    #[test]
    fn finds_whole_sentences() {
        for (text, ready) in [("好。再", "好。"), ("他说「好。」然后", "他说「好。」"), ("还没说完，", ""), ("Done. Next", "Done. "), ("1. 先装", ""), ("v1.2", ""), ("一\n二", "一\n"), ("好吗?我看看", "好吗?"), ("看 https://a.cn/b?c=d 这页", ""), ("Ok? Yes", "Ok? "), ("这样：\n```sh\nls; pwd\n好。\n", "这样：\n"), ("```\nls\n```\n好", "```\nls\n```\n"), ("$$\nx。\n", ""), ("```\nkill $$\n```\n。", "```\nkill $$\n```\n。"), ("|a|b|\n|-|-|\n|好。|2|\n", ""), ("|a|\n|-|\n|好。|\n完了", "|a|\n|-|\n|好。|\n")] {
            assert_eq!(&text[..whole(text)], ready, "{text}");
        }
    }

    #[test]
    fn starts_at_the_first_pause() {
        for (text, ready) in [("昨晚的备份做完了，一共", "昨晚的备份做完了，"), ("好，我先看看日志，再", "好，我先看看日志，"), ("好，先看", ""), ("- 昨晚的备份做完了，", ""), ("看 `ls` 出来的，", ""), ("一共 1,000 个文件，", "一共 1,000 个文件，"), ("见[这一页的说明，", ""), ("昨晚的**备份做完了，", "")] {
            assert_eq!(&text[..start(text)], ready, "{text}");
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn speaks_while_it_is_being_written() {
        let (tx, rx) = channel();
        let (cut, log) = (Arc::new(AtomicU32::new(0)), Log::default());
        let (c, t, g) = (cut.clone(), log.clone(), log.clone());
        for (n, text) in [(0, Some("好，先看")), (0, Some("日志。再")), (0, None), (1, Some("不要了。")), (1, None), (2, Some("嗯。")), (2, None)] {
            tx.send(Words(n, 1.0, text.map(str::to_string))).unwrap();
        }
        drop(tx);
        // 第 1 回的在念之前就不要了
        let give: Give = Arc::new(move |r| {
            let (n, pcm) = r.unwrap();
            c.store(2, Relaxed);
            g.lock().unwrap().push(format!("{n} {}", pcm.len() > 10000));
        });
        speaks(rx, &cut, &(Arc::new(move |_: &str, v: Value| t.lock().unwrap().push(v["type"].as_str().unwrap().into())) as Tell), &give);
        assert_eq!(took(&log), ["0 true", "2 true", "done"]);
    }
}
