//! 人没看着、还在做的几件：换到别处、关了窗口以后在后面接着的（haul.rs），这个窗口里翻到别的会话、关了文件卡片的。
//! 左边机器名上面一件一行：是什么、到哪了，点了过去看；做完自己没了。

use std::time::{Duration, Instant};

use crate::brain::{Attachment, Brain};
use crate::cards::Card;
use crate::gfx::{NO_CLIP, Quad};
use crate::icon::Icon;
use crate::kept::{Eager, Kept, page};
use crate::places::{Place, leaf};
use crate::text::Src;
use crate::windows::Want;
use crate::{Hit, Opts, State, look, machines};

/// 一下子就做完的不列，免得列表跳一下
const SOON: Duration = Duration::from_millis(600);
/// 平时最多列几行，再多的合成一行，点了才都列出来
const MOST: usize = 3;
const ROW: f32 = 28.0;

#[derive(Clone, PartialEq, Debug)]
pub enum What {
    /// 从那台取这个文件；取完是不是存着
    Fetch(String, bool),
    /// 按了发送、还没交到的一句：哪段会话的，没有的是新对话那页的
    Line(Option<String>),
    /// 没按发送、附件还在传的草稿：同上
    Files(Option<String>),
    /// 跟那台的助手说的
    Aide,
}

/// 做着的一件
#[derive(Clone, PartialEq, Debug)]
pub struct Chore {
    /// 助手的只有机器
    pub place: Place,
    pub what: What,
    name: String,
    /// 百分之几；没有的是只等着交过去
    part: Option<u8>,
    /// 那条线通着
    on: bool,
}

/// 点了一件，到了那里再做的
pub enum Then {
    File(String),
    Aide,
}

impl Chore {
    pub fn aide(host: Option<String>, text: &str, on: bool) -> Chore {
        Chore { place: Place { host, dir: String::new() }, what: What::Aide, name: brief(text), part: None, on }
    }

    /// 还是那件，只是又做了一些
    fn is(&self, other: &Chore) -> bool {
        (&self.place, &self.what, &self.name) == (&other.place, &other.what, &other.name)
    }

    fn icon(&self) -> Icon {
        match self.what {
            What::Fetch(..) => Icon::Download,
            What::Files(_) => Icon::Clip,
            _ => Icon::Up,
        }
    }

    /// 右边的小字
    fn state(&self) -> String {
        match self.part {
            _ if !self.on => "等着连".into(),
            Some(n) => format!("{n}%"),
            None => "还没应".into(),
        }
    }

    /// 停在上面看到的，也是念给读屏软件的
    pub fn says(&self) -> String {
        let (on, sending) = (self.on, self.part.is_some());
        let how = match &self.what {
            What::Fetch(_, keep) => format!("{}，取完{}", if on { "正在取" } else { "连上接着取" }, if *keep { "放进「下载」" } else { "打开" }),
            What::Files(_) => format!("{}，和草稿一起留着", if on { "附件在传" } else { "附件连上接着传" }),
            What::Line(_) if sending => format!("{}，传完就发出去", if on { "附件在传" } else { "附件连上接着传" }),
            What::Line(_) => if on { "发出去了，那边还没应" } else { "连上就发出去" }.into(),
            What::Aide => if on { "跟助手说了，它还没应" } else { "连上就跟助手说" }.into(),
        };
        let part = self.part.map_or(String::new(), |n| format!(" · {n}%"));
        let at = match (&self.what, &self.place.host) {
            (What::Aide, Some(host)) => machines::title(host),
            (What::Aide, None) => "本机".into(),
            _ => self.place.detail(),
        };
        format!("{how}：{}{part}\n{at}", self.name)
    }
}

/// 列成一行的字
fn brief(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 这几个附件一共传了百分之几；都传完了的没有
fn part(files: &[Attachment], tow: &[Attachment]) -> Option<u8> {
    let sent = |f: &Attachment| if f.path.is_some() { f.size } else { tow.iter().find(|t| t.id == f.id).map_or(f.sent, |t| t.sent) };
    let (all, had) = files.iter().fold((0, 0), |n, f| (n.0 + f.size, n.1 + sent(f)));
    files.iter().any(|f| f.path.is_none()).then(|| (had as f64 / all.max(1) as f64 * 100.0) as u8)
}

/// b 在 place 做着、收着的几件。seen：人正看着的草稿、会话，那里自己写着
pub fn all(place: &Place, b: &Brain, eager: &[Eager], kept: &Kept, on: bool, seen: &[&str]) -> Vec<Chore> {
    let new = page(place);
    let of = |key: &str| (key != new).then(|| key.to_string());
    let one = |what: What, name: &str, part: Option<u8>| Chore { place: place.clone(), what, name: brief(name), part, on };
    let fetch = b.fetch.iter().map(|f| one(What::Fetch(f.path.clone(), f.keep), leaf(&f.path), Some(f.part().round() as u8)));
    let lines = eager.iter().filter(|e| !seen.contains(&e.of.as_str())).map(|e| one(What::Line(of(&e.of)), &e.said(), part(kept.files(&e.of), &b.tow)));
    let owed = b.owing().into_iter().filter(|(id, _)| !seen.contains(&id.as_str())).map(|(id, text)| one(What::Line(Some(id)), &text, None));
    let towed = kept.hung().filter(|(key, files)| !seen.contains(&key.as_str()) && !eager.iter().any(|e| e.of == *key) && files.iter().any(|f| b.tow.iter().any(|t| t.id == f.id)));
    let files = towed.filter_map(|(key, files)| {
        let more = if files.len() > 1 { format!(" 等 {} 个", files.len()) } else { String::new() };
        Some(one(What::Files(of(key)), &format!("{}{more}", files.first()?.name), Some(part(files, &b.tow)?)))
    });
    fetch.chain(lines).chain(owed).chain(files).collect()
}

/// 各从什么时候起看到的：还是那件的照旧
fn since(was: &[(Instant, Chore)], all: Vec<Chore>, now: Instant) -> Vec<(Instant, Chore)> {
    all.into_iter().map(|c| (was.iter().find(|w| w.1.is(&c)).map_or(now, |w| w.0), c)).collect()
}

/// n 件里列几件：点开了也最多占半个窗口（多高）
fn shown(n: usize, spread: bool, high: f32) -> usize {
    match n {
        _ if n <= MOST => n,
        _ if spread => n.min((high / 2.0 / ROW) as usize),
        _ => MOST - 1,
    }
}

impl State {
    /// 后面的各个窗口都列；这个窗口自己的，正看着的不列
    fn chores(&self) -> Vec<Chore> {
        let (kept, fleet) = (self.kept.borrow(), self.fleet.borrow());
        let mut out: Vec<Chore> = fleet.chores(&kept);
        if let Some(place) = &self.place {
            let key = self.draft_key();
            // 助手那页盖着会话
            let seen = if self.at_aide() { Vec::new() } else { vec![key.as_str(), self.brain.current().unwrap_or(&key)] };
            out.extend(all(place, &self.brain, &self.eager, &kept, self.linked(), &seen));
            let said = self.aide.unsent().ok().filter(|_| !self.at_aide());
            out.extend(said.map(|text| Chore::aide(place.host.clone(), &text, self.aide.linked())));
        }
        let shown = self.files.file.as_ref().filter(|_| self.card_on(Card::Files)).map(|v| self.brain.full(v.path()));
        out.retain(|c| !matches!(&c.what, What::Fetch(path, _) if (Some(path) == shown.as_ref() || self.stages.contains(path)) && Some(&c.place) == self.place.as_ref()));
        out
    }

    /// 又做了一些、做完了：重画
    pub fn follow_chores(&mut self) {
        let now = Instant::now();
        let new = since(&self.side.chores, self.chores(), now);
        new.iter().filter(|c| now < c.0 + SOON).for_each(|c| self.wake_by(c.0 + SOON));
        if new != self.side.chores {
            self.side.chores = new;
            self.window.request_redraw();
        }
    }

    fn listed_chores(&self) -> impl Iterator<Item = (usize, &Chore)> {
        self.side.chores.iter().enumerate().filter(|(_, c)| c.0.elapsed() >= SOON).map(|(i, c)| (i, &c.1))
    }

    pub fn chores_high(&self) -> f32 {
        let n = self.listed_chores().count();
        if n == 0 { 0.0 } else { (shown(n, self.side.spread, self.logical().1) + (n > MOST) as usize) as f32 * ROW + 8.0 }
    }

    pub fn draw_chores(&mut self, y: f32, quads: &mut Vec<Quad>) {
        let all: Vec<(usize, Chore)> = self.listed_chores().map(|(i, c)| (i, c.clone())).collect();
        if all.is_empty() {
            return;
        }
        let (wide, wash) = (self.side(), self.wash());
        quads.push(Quad::new(0.0, y, wide - 1.0, 1.0, wash(look::FILL2), 0.0, NO_CLIP));
        let row = |n: usize| [8.0, y + 5.0 + n as f32 * ROW, wide - 17.0, ROW - 2.0];
        let (shown, spread) = (shown(all.len(), self.side.spread, self.logical().1), self.side.spread);
        for (n, (i, c)) in all.iter().take(shown).enumerate() {
            let (r, says) = (row(n), c.says());
            if self.over(r) {
                quads.push(Quad::new(r[0], r[1], r[2], r[3], wash(look::FILL1), 6.0, NO_CLIP));
            }
            self.text.push(Src::Icon(c.icon(), 14), 16.0, r[1] + 6.0, NO_CLIP, look::DIM);
            let (key, lw, lh) = self.text.label(&c.state(), 11.0, false, None);
            let right = wide - 19.0 - lw;
            self.text.push(Src::Label(key), right, r[1] + (r[3] - lh) / 2.0, NO_CLIP, look::FAINT);
            self.words(&c.name, 13.5, false, 36.0, r[1] + 3.0, right - 44.0, NO_CLIP, look::SOFT);
            self.name(&says, r, None);
            self.hint(&says, r, NO_CLIP);
            self.hits.push((r, Hit::Chore(*i)));
        }
        if all.len() > MOST {
            let (r, rest) = (row(shown), &all[shown..]);
            if self.over(r) {
                quads.push(Quad::new(r[0], r[1], r[2], r[3], wash(look::FILL1), 6.0, NO_CLIP));
            }
            let label = if spread { "收起".into() } else { format!("还有 {} 件", rest.len()) };
            self.words(&label, 12.5, false, 36.0, r[1] + 4.0, wide - 55.0, NO_CLIP, look::FAINT);
            let says = rest.iter().map(|(_, c)| format!("{} · {}", c.name, c.state())).collect::<Vec<_>>().join("\n");
            if !rest.is_empty() {
                self.hint(&says, r, NO_CLIP);
            }
            self.hits.push((r, Hit::Chores));
        }
    }

    /// 点了一件：到那里去看
    pub fn see_chore(&mut self, i: usize) {
        let Some((_, c)) = self.side.chores.get(i).cloned() else { return };
        let (mut place, mut id) = (c.place, None);
        match c.what {
            What::Fetch(path, _) => self.side.then = Some(Then::File(path)),
            What::Aide if self.place.as_ref().is_some_and(|p| p.host == place.host) => {
                self.side.then = Some(Then::Aide);
                return;
            }
            What::Aide => {
                let host = place.host.take();
                place = self.last_on(host.as_deref().unwrap_or("")).unwrap_or(Place { host, dir: "~".into() });
                self.side.then = Some(Then::Aide);
            }
            What::Line(to) | What::Files(to) if self.place.as_ref() == Some(&place) => return self.see_line(to),
            What::Line(to) | What::Files(to) => id = to,
        }
        if self.place.as_ref() != Some(&place) {
            self.side.going = Some((place, id));
        }
    }

    /// 在这里的一段：打开它；没有的是新对话那页
    fn see_line(&mut self, id: Option<String>) {
        (self.page, self.back, self.menu) = (None, None, None);
        match id {
            Some(id) if self.elsewhere.contains(&id) => self.want = Some(Want::Front(id)),
            Some(id) => self.open(&id),
            None => {
                let key = self.place.as_ref().map(page);
                let Some(blank) = self.eager.iter().find(|e| Some(&e.of) == key.as_ref()).and_then(|e| e.blank.clone()) else { return self.new_conversation() };
                self.close_find();
                self.park();
                self.brain.blank_again(&blank);
                self.unpark();
            }
        }
    }

    /// 到了：打开那个文件、助手那页。先问着要不要走的等答了再说
    pub fn follow_then(&mut self, o: &Opts) {
        if self.side.going.is_some() || self.side.asked.is_some() || self.side.agreed.is_some() {
            return;
        }
        // 打开着的是哪段还没定：那时文件会跟着换掉
        match self.side.then.take_if(|then| self.picked || matches!(then, Then::Aide)) {
            Some(Then::File(path)) => {
                (self.page, self.back) = (None, None);
                self.open_file(&path, 0, false);
                self.show_card(Card::Files);
            }
            Some(Then::Aide) => self.open_aide(o),
            None => return,
        }
        self.window.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opener::Fetch;
    use crate::proto::new_id;

    fn at(host: Option<&str>, dir: &str) -> Place {
        Place { host: host.map(str::to_string), dir: dir.into() }
    }

    fn file(id: &str, size: u64, sent: u64, done: bool) -> Attachment {
        Attachment { id: id.into(), name: format!("{id}.mp4"), path: done.then(|| format!("/那边/{id}")), size, sent, ..Attachment::default() }
    }

    fn told(all: &[Chore]) -> Vec<(What, String, String)> {
        all.iter().map(|c| (c.what.clone(), c.name.clone(), c.state())).collect()
    }

    /// 取着的、等着发的、只挂着附件的各一件；正看着的那段不列；断着的写等着连
    #[test]
    fn lists_what_nobody_is_looking_at() {
        let root = std::env::temp_dir().join(format!("edith-chores-{}", new_id()));
        let (mut kept, place) = (Kept::load(&root), at(Some("那台"), "/w"));
        let mut b = Brain::new();
        let mut f = Fetch::new("/w/演示.mp4", &root.join("opened"), true).unwrap();
        f.take(&[7; 60], 400, 1).unwrap();
        b.fetch = Some(f);
        // 传完了的一个、传了一半的一个：传着的那份数得更新
        kept.hold("甲", &[file("一", 100, 0, true), file("二", 300, 10, false)]);
        kept.hold("乙", &[file("三", 100, 0, false), file("四", 100, 0, false)]);
        kept.hold("丙", &[file("五", 100, 0, true)]);
        kept.hold(&page(&place), &[file("六", 200, 0, false)]);
        kept.hold("别处的", &[file("七", 200, 0, false)]);
        b.tow = vec![file("二", 300, 80, false), file("三", 100, 50, false), file("四", 100, 0, false), file("六", 200, 2, false)];
        let eager = |of: &str, text: &str| Eager { of: of.into(), blank: None, text: text.into(), files: 2, later: false };
        let waits = [eager("甲", "看看\n  这两个"), eager("丙", "")];
        let line = |id: &str| What::Line(Some(id.into()));
        let fetch = || (What::Fetch("/w/演示.mp4".into(), true), "演示.mp4".to_string(), "15%".to_string());
        let all_of = |on: bool, seen: &[&str]| all(&place, &b, &waits, &kept, on, seen);
        assert_eq!(told(&all_of(true, &[])), [
            fetch(),
            (line("甲"), "看看 这两个".into(), "45%".into()),
            (line("丙"), "看看附件".into(), "还没应".into()),
            (What::Files(Some("乙".into())), "三.mp4 等 2 个".into(), "25%".into()),
            (What::Files(None), "六.mp4".into(), "1%".into()),
        ]);
        assert_eq!(told(&all_of(true, &["甲", "丙", "乙"])), [fetch(), (What::Files(None), "六.mp4".into(), "1%".into())]);
        assert_eq!(told(&all_of(true, &["甲", "丙", &page(&place)])), [fetch(), (What::Files(Some("乙".into())), "三.mp4 等 2 个".into(), "25%".into())]);
        assert!(all_of(false, &[]).iter().all(|c| c.state() == "等着连" && c.place == place));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 断着时说的几句：各是哪段的；从卡片另开的，在开它的那段里看
    #[test]
    fn knows_whose_line_it_is() {
        let root = std::env::temp_dir().join(format!("edith-chores-{}", new_id()));
        let (kept, place, mut b) = (Kept::load(&root), at(None, "/w"), Brain::new());
        assert!(b.send("头一句".into(), false));
        let id = b.current().unwrap().to_string();
        b.spawn("主", "另开做的", "");
        let line = |id: &str, text: &str| (What::Line(Some(id.into())), text.to_string(), "等着连".to_string());
        assert_eq!(told(&all(&place, &b, &[], &kept, false, &[])), [line(&id, "头一句"), line("主", "另开做的")]);
        assert_eq!(told(&all(&place, &b, &[], &kept, false, &[&id])), [line("主", "另开做的")]);
        assert_eq!(b.unsent(), ["头一句", "另开做的"]);
        // 点了过去：那边还没有它，这里照样是那段新的，那句还等着
        b.new_conversation();
        assert!(!b.holding());
        b.open(&id);
        assert_eq!((b.current(), b.blank(), b.holding(), b.unread()), (Some(id.as_str()), true, true, false));
        // 从卡片另开的没有这一说；那边有了的照常打开
        let kid = b.spawn("主", "又一件", "");
        b.open(&kid);
        assert!(!b.blank());
        b.open("别的");
        assert!(!b.blank());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn says_what_comes_next() {
        let one = |what: What, part: Option<u8>, on: bool| Chore { place: at(None, "/w"), what, name: "甲".into(), part, on }.says();
        for (what, part, on, says) in [
            (What::Fetch("/甲".into(), true), Some(8), true, "正在取，取完放进「下载」：甲 · 8%\n/w"),
            (What::Fetch("/甲".into(), false), Some(8), false, "连上接着取，取完打开：甲 · 8%\n/w"),
            (What::Line(None), Some(8), true, "附件在传，传完就发出去：甲 · 8%\n/w"),
            (What::Line(None), Some(8), false, "附件连上接着传，传完就发出去：甲 · 8%\n/w"),
            (What::Line(None), None, true, "发出去了，那边还没应：甲\n/w"),
            (What::Line(None), None, false, "连上就发出去：甲\n/w"),
            (What::Files(None), Some(8), true, "附件在传，和草稿一起留着：甲 · 8%\n/w"),
            (What::Files(None), Some(8), false, "附件连上接着传，和草稿一起留着：甲 · 8%\n/w"),
            (What::Aide, None, true, "跟助手说了，它还没应：甲\n本机"),
            (What::Aide, None, false, "连上就跟助手说：甲\n本机"),
        ] {
            assert_eq!(one(what, part, on), says);
        }
        assert!(Chore::aide(Some("那台".into()), "甲 \n 乙", false).says().ends_with("甲 乙\n那台"));
    }

    /// 又传了一些还是那件：不重新等；换了一件的重新算。列几件：点开了也不占满
    #[test]
    fn stays_put_while_it_moves() {
        let t = Instant::now();
        let later = t + Duration::from_secs(1);
        let c = |name: &str, part: u8| Chore { place: at(None, "/w"), what: What::Files(None), name: name.into(), part: Some(part), on: true };
        let was = since(&[], vec![c("甲", 1), c("乙", 1)], t);
        assert_eq!(was, [(t, c("甲", 1)), (t, c("乙", 1))]);
        assert_eq!(since(&was, vec![c("乙", 9), c("丙", 1), Chore { place: at(Some("那台"), "/w"), ..c("甲", 1) }], later).iter().map(|c| c.0).collect::<Vec<_>>(), [t, later, later]);
        assert_eq!([0, 1, 3, 4, 9].map(|n| shown(n, false, 800.0)), [0, 1, 3, 2, 2]);
        assert_eq!([3, 4, 9, 40].map(|n| shown(n, true, 560.0)), [3, 4, 9, 10]);
    }
}
