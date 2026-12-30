//! 有能接着做的：对话最后弹一张卡片，写明继续哪一块，点「开始」就做，点关闭就不做。
//! 谁说的：大脑里的智能体做完一轮说的（工具 offer_next）；没有的话，助手看过这段以后说的（那张卡片在助手页也能点）。
//! 跟这段会话无关的：卡片是「新建会话」，挑好模型另开一段做，算这段的子会话。点了「开始」人还在这段，卡片变成那段的标题和
//! 「运行中」：在跑的时候关不掉，点一下过去看；跑完了才能关。
//! 卡片上的齿轮：以后自动继续——不再问，做完一块直接做下一块（大脑记着，连着最多五轮）；做到一半 EDITH 没了的，再起来自己接上。
//! 电脑重启的，要后台程序开机后自己起来才有人接（aide.rs 的 startup，默认关）：没开的在齿轮里、等额度的那行上当场能开。

use serde_json::{Value, json};

use super::*;
use crate::aide::Ask;
use crate::brain::Job;
use crate::fleet::raw;
use crate::inset::Seat;
use crate::kept::Started;
use crate::look;
use crate::shapes::{Shape, Sign};

/// 智能体说接着做哪一块用的工具
pub const TOOL: &str = "offer_next";

/// 能接着做的一块
struct Offer {
    text: String,
    /// 在助手页：说的是哪段会话
    from: String,
    /// 另开一段会话做
    apart: bool,
    /// 助手说的：是它哪张卡片、点哪个算开始
    by: Option<(String, String)>,
}

/// 从卡片另开出去的一段：叫什么；在跑的在干什么、写什么、从什么时候开始的
pub struct Kid {
    pub id: String,
    title: String,
    run: Option<(Shape, &'static str, i64)>,
}

/// 一段一行，多高
const KID: f32 = 44.0;
/// 刚开的：列表里还没有的先当在跑，最多这么久（毫秒）；列出来了、还没动的也等一下
const LISTED: i64 = 20_000;
const MOVED: i64 = 3_000;

/// 助手那张卡片里的
fn proposed(card: &Value) -> Option<Offer> {
    let text = |v: &Value| v.as_str().filter(|t| !t.is_empty()).map(str::to_string);
    let by = Some((text(&card["id"])?, text(&card["questions"][0]["options"][0]["label"])?));
    Some(Offer { text: text(&card["proposal"])?, from: text(&card["session"]).unwrap_or_default(), apart: card["proposalApart"] == true, by })
}

/// 齿轮里的几样：开没开「自动继续」、电脑重启后是不是就没人接了
fn gears(on: bool, lapses: bool) -> Vec<(&'static str, Hit)> {
    let boot = lapses.then_some((if on { "电脑重启后也继续" } else { "以后自动继续，电脑重启后也是" }, Hit::AfterBoot(!on)));
    let auto = (if on { "不再自动继续" } else { "以后自动继续" }, Hit::AutoNext(!on));
    if on { boot.into_iter().chain([auto]).collect() } else { [auto].into_iter().chain(boot).collect() }
}

impl State {
    /// 眼前能接着做的一块：打开着的会话的；在助手页是它正问着的那张
    fn offer(&self) -> Option<Offer> {
        if self.at_aide() {
            return proposed(self.aide.asked()?);
        }
        let id = self.brain.current().filter(|_| !self.brain.moving())?;
        match self.brain.next() {
            Some((text, apart)) => Some(Offer { text: text.into(), from: String::new(), apart, by: None }).filter(|o| !self.kept.borrow().closed(id, &o.text)),
            None => proposed(self.aide.offered(id)?).map(|o| Offer { from: String::new(), ..o }),
        }
    }

    /// 从这段（在助手页是助手）的卡片另开出去的，先开的在前。跑完了的：关掉了、后面又说过话的不再摆着；助手页有回执，只摆在跑的
    pub fn sent_out(&self) -> Vec<Kid> {
        let aide = self.at_aide();
        let of = self.brain.current().filter(|_| !aide);
        if of.is_none() && !aide {
            return Vec::new();
        }
        let kept = self.kept.borrow();
        let mut all = self.aide.begun(of);
        all.extend(of.into_iter().flat_map(|id| kept.started(id)).map(|s| (s.id.clone(), s.text.clone(), s.at)));
        all.sort_by_key(|k| k.2);
        let (now, said) = (self.brain.now(), self.brain.said_at());
        let one = |(id, text, at): (String, String, i64)| {
            let first = || (text.lines().next().unwrap_or("").to_string(), Some(Shape::Think), None);
            let held = self.brain.held(&id);
            let (title, shape, asks) = self.standing(&id).or_else(|| (held || now - at < LISTED).then(first))?;
            let shape = shape.or((now - at < MOVED).then_some(Shape::Think));
            if shape.is_none() && (aide || said > at || kept.is_away(&id)) {
                return None;
            }
            let word = match asks {
                Some(true) => "等你回答",
                Some(false) => "等你确认",
                None if held => "连上了就开始",
                None => "运行中",
            };
            let run = shape.map(|s| (s, word, self.brain.began(&id).max(at)));
            Some(Kid { id, title, run })
        };
        all.into_iter().filter_map(one).collect()
    }

    /// 换地方、要退了，还没连上：没开成的几段，卡片放回去；没说成的几句留着当草稿
    pub fn put_back_held(&mut self) {
        let (kids, said, rest) = self.brain.drop_held();
        self.put_back_said();
        let mut kept = self.kept.borrow_mut();
        kids.iter().for_each(|id| kept.unstart(id));
        rest.into_iter().for_each(|(id, (text, files))| kept.add(&id, &text, files));
        if let Some(p) = self.place.as_ref().filter(|_| !said.is_empty()) {
            let (texts, files): (Vec<_>, Vec<_>) = said.into_iter().unzip();
            kept.add(&format!("{}:{}", p.host.as_deref().unwrap_or(""), p.dir), &texts.join("\n\n"), files.concat());
        }
    }

    /// 没发成的放回输入框；已经又写了别的就接在前面
    pub fn put_back_said(&mut self) {
        if let Some(text) = self.brain.returned.take() {
            let now = std::mem::take(&mut self.composer.text);
            self.composer.set(&if now.is_empty() { text } else { format!("{text}\n\n{now}") });
        }
    }

    /// 这一段是从「新建会话」的卡片开出去的
    pub fn from_card(&self, id: &str) -> bool {
        self.kept.borrow().has_started(id) || self.aide.begun(None).iter().any(|k| k.0.eq_ignore_ascii_case(id))
    }

    /// 另开出去的几段，一段一行；返回多高
    pub fn draw_kids(&mut self, w: f32, seat: Seat, under: &mut Vec<Quad>) -> f32 {
        let kids = self.sent_out();
        let h = kids.len() as f32 * KID;
        let Some((x, y, clip)) = (if h > 0.0 { self.plate(seat, w, h, under) } else { None }) else { return h };
        let now = self.brain.now();
        for (i, kid) in kids.into_iter().enumerate() {
            let y = y + i as f32 * KID;
            let r = [x, y, w, KID];
            if i > 0 {
                under.push(Quad::fill([x + 14.0, y, w - 28.0, 1.0], look::FILL2, 0.0, clip));
            }
            let over = self.over(r) && (clip[1]..clip[3]).contains(&self.mouse.1);
            let mut right = x + w - 14.0;
            let word = kid.run.map_or("跑完了", |r| r.1);
            self.name(&format!("{}，{word}", kid.title), r, None);
            self.hit_in(r, clip, Hit::KidOpen(i));
            match kid.run {
                Some((shape, _, began)) => {
                    self.shapes.put(&format!("kid:{}", kid.id), Sign { shape, run: true, bad: false }, [x + 10.0, y + 10.0, 24.0, 24.0], clip, 1.0);
                    let secs = (now - began).max(0) as f32 / 1000.0;
                    if secs >= 2.0 {
                        right = self.text_right(&agents::fmt_t(secs), right, y + 15.0, clip, look::FAINT) - 8.0;
                    }
                    self.wake_by(Instant::now() + Duration::from_secs_f32(1.0 - secs.fract() + 0.01));
                }
                None => {
                    self.text.push(Src::Icon(icon::Icon::Check, 16), x + 14.0, y + 14.0, clip, look::DIM);
                    right = self.corner_in(right + 6.0, y + 8.0, "关闭", Hit::KidShut(i), look::DIM, clip, under) - 6.0;
                }
            }
            let left = self.text_right(word, right, y + 15.0, clip, if word.starts_with("等你") { look::AMBER } else { look::DIM });
            self.words(&kid.title, 14.0, false, x + 44.0, y + 13.0, left - x - 60.0, clip, if over { look::ACCENT } else { look::INK });
        }
        h
    }

    pub fn draw_next(&mut self, w: f32, seat: Seat, under: &mut Vec<Quad>) -> Option<f32> {
        let offer = self.offer()?;
        let room = w - 28.0;
        let lines = wrap(&offer.text, 14.0, room);
        let h = 40.0 + lines.len() as f32 * 21.0 + 48.0;
        let Some((x, y, clip)) = self.plate(seat, w, h, under) else { return Some(h) };
        let left = self.close_sign(x + w, y, Hit::NextDrop, clip, under);
        if !offer.apart {
            self.gear(left, y, clip, under);
        }
        let x = x + 14.0;
        let title = match (offer.apart, offer.from.as_str()) {
            (true, "") => "新建会话 · 跟这段对话无关".to_string(),
            (true, from) => format!("新建会话 · 跟 {from} 无关"),
            (_, "") => "可以接着做".to_string(),
            (_, from) => format!("可以接着做 · {from}"),
        };
        self.words(&title, 12.0, false, x, y + 13.0, room - 80.0, clip, look::DIM);
        for (i, line) in lines.iter().enumerate() {
            self.words(line, 14.0, false, x, y + 40.0 + i as f32 * 21.0, room, clip, look::INK);
        }
        let right = x + room - self.button_w("开始", Hit::NextGo, look::ACCENT);
        self.button_in(right, y + h - 38.0, "开始", look::ACCENT, look::BG, Hit::NextGo, clip, under);
        if offer.apart && !self.brain.models.is_empty() {
            let foot = y + h - 38.0;
            let left = self.draw_offer([right - 8.0, foot], Pref::For(Job::Fresh), clip, under);
            self.explain("新会话用哪个模型", [left, foot, right - 8.0 - left, 28.0], clip);
        }
        Some(h)
    }

    /// 关闭左边的齿轮；旧的大脑不会自己接着做，没有
    pub fn gear(&mut self, right: f32, y: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        if self.brain.auto.is_some() {
            self.corner_in(right, y + 6.0, "选项", Hit::NextMore, look::DIM, clip, quads);
        }
    }

    /// 电脑一重启就没人接着做了：后台程序不会自己起来
    pub fn lapses(&self) -> bool {
        self.aide.connected() && self.aide.startup == Some(false)
    }

    pub fn press_next(&mut self, hit: Hit, o: &Opts) -> bool {
        match hit {
            Hit::KidOpen(i) => {
                if let Some(kid) = self.sent_out().into_iter().nth(i) {
                    self.visit(&raw(&kid.id).to_lowercase(), o);
                }
            }
            Hit::Going(n) => self.open_going(n),
            Hit::KidWaits => {
                if let Some(id) = self.kids_doing().into_iter().find(|k| k.1).map(|k| raw(k.0).to_lowercase()) {
                    self.visit(&id, o);
                }
            }
            Hit::KidShut(i) => {
                if let Some(kid) = self.sent_out().into_iter().nth(i).filter(|k| k.run.is_none()) {
                    self.kept.borrow_mut().put_away(&kid.id);
                }
            }
            Hit::NextGo => self.go_on(),
            Hit::NextDrop => match self.offer() {
                Some(Offer { by: Some((card, _)), .. }) => self.answer_offer(card, ""),
                Some(offer) => self.drop_offer(&offer.text),
                None => {}
            },
            Hit::NextMore => {
                let on = self.brain.auto == Some(true);
                self.pop_with(gears(on, self.lapses()), String::new(), None);
            }
            Hit::AfterBoot(also) => {
                self.aide.act("loops.setStartup", json!({ "on": true }), Ask::Boot);
                if also {
                    self.press_next(Hit::AutoNext(true), o);
                }
            }
            Hit::AutoNext(on) => {
                self.brain.set_auto(on);
                // 助手核对出没做到的也一样，不再先问
                if on && self.aide.connected() && self.aide.state["config"]["autoContinue"] == false {
                    self.aide.tell("改设置", "assistant.settings.update", json!({ "autoContinue": true }));
                }
                let torn = on && self.torn();
                if torn || on && self.offer().is_some_and(|o| !o.apart) {
                    if torn { self.pick_up() } else { self.go_on() }
                    self.say("以后有能接着做的就直接做。要关：设置 › 智能体".into());
                }
            }
            _ => return false,
        }
        true
    }

    fn go_on(&mut self) {
        let Some(offer) = self.offer() else { return };
        if let Some((card, yes)) = offer.by {
            return self.answer_offer(card, &yes);
        }
        self.chat.at_bottom = true;
        if offer.apart {
            let Some(from) = self.brain.current().map(str::to_string) else { return };
            let engine = self.fresh.take().unwrap_or_default();
            let id = self.brain.spawn(&from, &offer.text, &engine);
            let at = self.brain.now();
            return self.kept.borrow_mut().start(Started { from, text: offer.text, id, at });
        }
        // 就当是你说的一句；输入框里附着的是别的话的
        let files = std::mem::take(&mut self.brain.files);
        self.brain.send(format!("接着做：{}", offer.text), false);
        self.brain.files = files;
    }

    /// 不做了，记着：关了再开也不再弹
    fn drop_offer(&mut self, text: &str) {
        let id = self.brain.current().unwrap_or_default().to_string();
        self.kept.borrow_mut().close(&id, text);
    }

    fn answer_offer(&mut self, card: String, answer: &str) {
        let engine = self.fresh.take().unwrap_or_default();
        if !self.aide.connected() {
            self.say("还没连上助手，连上就交给它".into());
        }
        self.aide.answer(json!({ "id": card, "engine": engine, "answer": { "answers": [answer] } }), String::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_assistants_card() {
        let card = |proposal: Value| json!({ "id": "a1", "proposal": proposal, "questions": [{ "options": [{ "label": "是" }, { "label": "否" }] }] });
        let offer = proposed(&card(json!("补上测试"))).unwrap();
        assert_eq!((offer.text.as_str(), offer.apart, offer.by), ("补上测试", false, Some(("a1".into(), "是".into()))));
        let mut other = card(json!("另一个项目的图没压缩"));
        other["proposalApart"] = json!(true);
        assert!(proposed(&other).unwrap().apart);
        assert!(proposed(&card(Value::Null)).is_none(), "问你怎么选的不算");
    }

    /// 齿轮里：没开的先是开；开机后没人接的多一样
    #[test]
    fn offers_to_go_on_after_a_reboot() {
        let shows = |on, lapses| gears(on, lapses).into_iter().map(|g| g.0).collect::<Vec<_>>();
        assert_eq!(shows(false, false), ["以后自动继续"]);
        assert_eq!(shows(false, true), ["以后自动继续", "以后自动继续，电脑重启后也是"]);
        assert_eq!(shows(true, true), ["电脑重启后也继续", "不再自动继续"]);
        assert_eq!(shows(true, false), ["不再自动继续"]);
        assert!(matches!(gears(false, true)[1].1, Hit::AfterBoot(true)) && matches!(gears(true, true)[0].1, Hit::AfterBoot(false)));
    }

    /// 点了「开始」那张卡片就不再出；没开成放回去；跑完的关掉就记住，关了再开也是
    #[test]
    fn remembers_what_it_started() {
        let dir = std::env::temp_dir().join(format!("edith-started-{}", std::process::id()));
        let mut k = crate::kept::Kept::load(&dir);
        k.start(Started { from: "a".into(), text: "压图".into(), id: "k1".into(), at: 5 });
        k.start(Started { from: "a".into(), text: "改名".into(), id: "k2".into(), at: 6 });
        k.unstart("k2");
        k.put_away("k1");
        let k = crate::kept::Kept::load(&dir);
        assert_eq!((k.closed("a", "压图"), k.closed("a", "改名"), k.closed("b", "压图")), (true, false, false));
        assert_eq!((k.started("a").map(|s| s.id.as_str()).collect::<Vec<_>>(), k.is_away("k1"), k.is_away("k2")), (vec!["k1"], true, false));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
