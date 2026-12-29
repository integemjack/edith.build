//! 不在这个目录里的会话有动静了：别的目录、别的机器上的开始等你、做完了，也叫你一声；菜单栏图标里、收着的列表按钮上也看得到。
//! 窗口自己开着的目录由它的大脑说（`Brain::alert`），这里只管状态板上知道的。
//! 终端里在跑的命令跑完了也叫一声：远程的开在哪都算，那台的后台程序看着；本机的自己看（peek.rs）。

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::time::Duration;

use serde_json::Value;
use winit::window::UserAttentionType;

use crate::board::{News, Row};
use crate::brain::Summary;
use crate::fleet::{Lists, raw};
use crate::places::Place;
use crate::term::Afoot;
use crate::{App, State, machines, notify, usage};

/// 刚开的那段列表里还没有：等它列出来，最多这么久
const WAIT: Duration = Duration::from_secs(10);

/// 列表里的这一段（状态板上的编号都是小写、不带机器）
fn find<'a>(dirs: &'a Lists, id: &str) -> Option<(&'a str, &'a Summary)> {
    dirs.iter().find_map(|(dir, all)| Some((dir.as_str(), all.iter().find(|s| raw(&s.id).eq_ignore_ascii_case(id))?)))
}

/// 要不要叫：哪个目录的哪一段；还不知道（列表里没有）是 None。做完的子会话不叫：回话送回主会话，那边做完了再说；
/// 从「新建会话」卡片开的（apart）是单独的事，没人替它说，照叫
fn rings<'a>(news: &News, dirs: &'a Lists, apart: bool) -> Option<Option<(&'a str, &'a Summary)>> {
    let (dir, s) = find(dirs, &news.id)?;
    let kids = s.parent.as_ref().is_some_and(|p| dirs.iter().any(|d| d.0 == dir && d.1.iter().any(|s| s.id == *p)));
    Some((!news.done || !kids || apart).then_some((dir, s)))
}

/// 终端里在跑的（哪台、哪个终端、放到后台的哪一组）：什么时候起的、跑完说过没有。断着线时跑完的，连回来再说；一件只说一次
#[derive(Default)]
pub struct Left(HashMap<(String, String, u32), (i64, bool)>);

/// 跑完了的一件
#[derive(Debug)]
pub struct Over {
    pub place: Place,
    pub id: String,
    pub name: String,
    /// 跑了几秒
    pub took: i64,
    pub code: Option<i32>,
}

impl Over {
    /// 成没成、用了多久
    fn words(&self) -> String {
        let how = how(self.code);
        if self.took > 0 { format!("终端里{how}，用了 {}", usage::countdown(self.took)) } else { format!("终端里{how}") }
    }
}

/// 跑完了的怎么说。shell 没说退出码的只说跑完了
pub fn how(code: Option<i32>) -> String {
    match code {
        Some(c) if crate::codes::failed(c) => format!("出错了（退出码 {c}）"),
        Some(0) => "跑完了，没出错".into(),
        _ => "跑完了".into(),
    }
}

impl Left {
    /// 又看了一眼。tell：归这边说（只有别的电脑开着的归它说）
    pub fn note(&mut self, a: Afoot, tell: bool) -> Option<Over> {
        let was = self.0.entry((a.place.host.clone().unwrap_or_default(), a.id.clone(), a.group));
        if a.running {
            // 又跑起别的来了：上一条是人停的，这条不是。左边没画着那一行时也得认
            crate::term::halted(&a);
            // 列表可能是旧的（换窗口时先用着的）：说过的那件不从头来
            was.and_modify(|w| *w = if w.0 == a.since { *w } else { (a.since, false) }).or_insert((a.since, false));
            return None;
        }
        // 一打开就已经跑完的不说
        let Entry::Occupied(mut w) = was else { return None };
        let told = std::mem::replace(&mut w.get_mut().1, true);
        let tell = tell && crate::term::halted(&a).is_none();
        (!told && tell).then(|| Over { took: a.since - w.get().0, place: a.place, id: a.id, name: a.name, code: a.code })
    }

    /// host 那台现在有哪些；ours：这个程序自己开着的。别的电脑上停掉的（stopped）不说
    pub fn hear(&mut self, host: &str, list: &[Value], ours: impl Fn(&str) -> bool) -> Vec<Over> {
        let all = list.iter().flat_map(|t| Afoot::of(Some(host), t).into_iter().map(move |(a, _)| (t, a)));
        all.filter_map(|(t, a)| {
            let tell = (a.group > 0 || t["stopped"] != true) && (t["watched"] == false || ours(&a.id));
            self.note(a, tell)
        }).collect()
    }
}

impl State {
    /// 不在这个目录的，有动静的那几段：在哪、哪一段、在干什么（空的是做完了还没看）
    pub fn stirring(&self) -> impl Iterator<Item = (Place, &Summary, Option<&Row>)> {
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        let near = self.brain.others.iter().map(move |dirs| (host.clone(), &self.aide.board, dirs));
        let all = near.chain(self.brain.afar.1.iter().map(|t| (t.host.clone(), &*t.board, &*t.dirs)));
        all.flat_map(move |(host, board, dirs)| {
            board.stirring().filter_map(move |(id, row)| {
                let (dir, s) = find(dirs, id)?;
                let seen = row.is_none() && self.elsewhere.contains(&s.id);
                (!seen).then(|| (Place { host: host.clone(), dir: dir.into() }, s, row))
            })
        })
    }
}

impl App {
    /// 有没有窗口开着这个目录：那里的事它自己的大脑说
    pub fn covered(&self, place: &Place) -> bool {
        self.windows.iter().any(|s| s.place.as_ref().is_some_and(|p| p.host == place.host) && s.here() == place.dir)
    }

    /// 终端里的命令跑完了：没有窗口在前面就叫一声；在前面的，左边那一行变绿就够了
    fn follow_left(&mut self) {
        let Some(me) = self.windows.first().map(|s| s.kept.borrow_mut().me()) else { return };
        let ours = |id: &str| id.starts_with(&me) || crate::term::opened(id);
        // 一台听一个：有窗口在那台的听窗口的，先听连着的
        let mut near: Vec<&State> = self.windows.iter().filter(|s| !s.host().is_empty()).collect();
        near.sort_by_key(|s| !s.aide.connected());
        let mut heard: Vec<String> = Vec::new();
        let here: Vec<Afoot> = self.windows.iter().flat_map(|s| s.terms.doing()).collect();
        let mut over: Vec<Over> = here.into_iter().filter_map(|a| self.left.note(a, true)).collect();
        for st in near {
            if !heard.iter().any(|h| h == st.host()) {
                over.extend(self.left.hear(st.host(), &st.aide.terminals, ours));
                heard.push(st.host().into());
            }
        }
        for (host, list) in self.fleet.borrow().all_shells().filter(|(h, _)| !heard.iter().any(|x| x == h)) {
            over.extend(self.left.hear(host, list, ours));
        }
        if self.windows.iter().any(|s| s.focused) {
            return;
        }
        let Some(st) = self.windows.iter().find(|s| s.alone.is_none()) else { return };
        for o in over {
            let at = o.place.host.as_ref().map_or_else(|| o.place.name(), |h| machines::title(h));
            let title = format!("{} · {at}", notify::short(&o.name, 40));
            let words = o.words();
            if notify::show(&title, &words, notify::To { place: Some(o.place), id: o.id, shell: true }) {
                st.window.request_user_attention(Some(UserAttentionType::Informational));
            }
        }
    }

    /// 每批事件之后：正看着的那段各处都算看过了；别处有动静的叫一声
    pub fn follow_news(&mut self) {
        self.follow_left();
        let looking = self.windows.iter().find(|s| s.focused && s.page.is_none());
        if let Some((place, id)) = looking.and_then(|s| Some((s.place.clone()?, s.brain.current()?.to_string()))) {
            for st in self.windows.iter_mut().filter(|s| s.place.as_ref().is_some_and(|p| p.host == place.host)) {
                if st.aide.board.saw(&id) {
                    st.window.request_redraw();
                }
            }
            self.fleet.borrow_mut().saw(place.host.as_deref(), &id);
        }
        // 一台听一个：有窗口在那台的听窗口的
        let mut all = self.fleet.borrow_mut().news();
        let mut heard: Vec<Option<String>> = Vec::new();
        for st in self.windows.iter_mut().filter(|s| s.alone.is_none()) {
            let Some(host) = st.place.as_ref().map(|p| p.host.clone()) else { continue };
            let news = std::mem::take(&mut st.aide.board.news);
            if !heard.contains(&host) {
                all.retain(|(h, _)| *h != host);
                all.extend(news.into_iter().map(|n| (host.clone(), n)));
                heard.push(host);
            }
        }
        self.news.extend(all);
        if self.news.is_empty() {
            return;
        }
        let news = std::mem::take(&mut self.news);
        let mut ring = Vec::new();
        for (host, n) in news {
            let own = |s: &&State| s.place.as_ref().is_some_and(|p| p.host == host);
            if self.windows.iter().filter(own).any(|s| s.brain.summaries.iter().any(|s| s.id.eq_ignore_ascii_case(&n.id))) {
                continue;
            }
            let near = self.windows.iter().filter(own).filter_map(|s| s.brain.others.as_ref());
            let far = self.windows.iter().flat_map(|s| s.brain.afar.1.iter().filter(|t| t.host == host).map(|t| &*t.dirs));
            let apart = self.windows.iter().any(|s| s.from_card(&n.id));
            match near.chain(far).find_map(|dirs| rings(&n, dirs, apart)) {
                Some(one) => ring.extend(one.map(|(dir, s)| (Place { host, dir: dir.into() }, raw(&s.id).to_string(), s.title.clone(), n.done))),
                None if n.at.elapsed() < WAIT => self.news.push((host, n)),
                None => {}
            }
        }
        let Some(st) = self.windows.iter().find(|s| s.alone.is_none() && !s.front) else { return };
        for (place, id, title, done) in ring {
            let at = place.host.as_ref().map_or_else(|| place.name(), |h| machines::title(h));
            if notify::show(&format!("{title} · {at}"), if done { "做完了" } else { "在等你" }, notify::To { place: Some(place), id, shell: false }) {
                st.window.request_user_attention(Some(UserAttentionType::Informational));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use serde_json::json;

    use super::*;
    use crate::brain::summary;

    #[test]
    fn a_command_left_there_rings_once() {
        let at = |s: i64| format!("2026-12-28T10:{:02}:{:02}Z", s / 60, s % 60);
        let one = |id: &str, busy: bool, since: i64| json!({ "id": id, "conversationID": "", "running": true, "directory": "/w", "doing": "make", "busy": busy, "since": at(since), "watched": false });
        let with = |mut t: Value, key: &str, v: Value| {
            t[key] = v;
            t
        };
        let mut left = Left::default();
        let mut hear = |all: &[Value]| left.hear("x", all, |id| id == "我").iter().map(|o| (o.id.clone(), o.took)).collect::<Vec<_>>();
        let none: Vec<(String, i64)> = Vec::new();
        // 一打开就已经跑完的不说；在跑的跑完了说一次
        assert_eq!(hear(&[one("甲", false, 5), one("乙", true, 10)]), none);
        assert_eq!(hear(&[one("甲", false, 5), one("乙", true, 10)]), none);
        // 断着线：什么都没有，连回来才知道跑完了
        assert_eq!(hear(&[]), none);
        assert_eq!(hear(&[one("乙", false, 100)]), [("乙".into(), 90)]);
        assert_eq!(hear(&[one("乙", false, 100)]), none);
        // 旧的列表又说它在跑：还是那一件，不再说；下一件另算
        assert_eq!([hear(&[one("乙", true, 10)]), hear(&[one("乙", false, 100)])], [none.clone(), none.clone()]);
        assert_eq!([hear(&[one("乙", true, 120)]), hear(&[one("乙", false, 121)])], [none.clone(), vec![("乙".into(), 1)]]);
        // 别的电脑开着的归它说；我们自己开着的算
        let watched = |t: Value| with(t, "watched", json!(true));
        assert_eq!(hear(&[one("丙", true, 1), one("我", true, 1)]), none);
        assert_eq!(hear(&[watched(one("丙", false, 9)), watched(one("我", false, 9))]), [("我".into(), 8)]);
        // 从别的电脑上停掉的不说；下一件照说
        assert_eq!([hear(&[one("庚", true, 1)]), hear(&[with(one("庚", false, 9), "stopped", json!(true))])], [none.clone(), none.clone()]);
        assert_eq!([hear(&[one("庚", true, 20)]), hear(&[one("庚", false, 29)])], [none.clone(), vec![("庚".into(), 9)]]);
        // 放到后台的各算各的：前台的停掉了它照说，前台的还在跑它也说；停着的、旧的后台程序不说是哪一组的不算
        let behind = |t: Value, on: Value, done: Value| with(with(t, "background", on), "finished", done);
        let bg = |group: u32, s: i64| json!({ "group": group, "name": format!("后{group}"), "paused": false, "since": at(s) });
        let on = json!([bg(7, 2), bg(8, 3), with(bg(9, 3), "paused", json!(true)), { "name": "没说", "paused": false }]);
        assert_eq!(hear(&[behind(one("辛", true, 1), on, json!([bg(6, 5)]))]), none);
        assert_eq!(hear(&[behind(one("辛", true, 1), json!([bg(8, 3)]), json!([bg(6, 5), bg(7, 32), bg(9, 32)]))]), [("辛".into(), 30)]);
        let stopped = with(one("辛", false, 40), "stopped", json!(true));
        assert_eq!(hear(&[behind(stopped.clone(), Value::Null, json!([bg(7, 32), bg(8, 43)]))]), [("辛".into(), 40)]);
        assert_eq!(hear(&[behind(stopped, Value::Null, json!([bg(7, 32), bg(8, 43)]))]), none);
        // 会话的后台命令、旧的后台程序（没说在跑什么）、退掉了的不算
        let odd = |busy: bool, since: i64| [with(one("丁", busy, since), "conversationID", json!("S")), with(one("戊", busy, since), "doing", Value::Null), with(one("己", busy, since), "running", json!(busy))];
        assert_eq!([hear(&odd(true, 1)), hear(&odd(false, 9))], [none.clone(), none]);
    }

    #[test]
    fn says_how_it_went() {
        let words = |code: Option<i32>, took: i64| Over { place: Place { host: None, dir: "/w".into() }, id: "x".into(), name: "make".into(), took, code }.words();
        assert_eq!([words(None, 0), words(Some(0), 65), words(Some(2), 65)], ["终端里跑完了", "终端里跑完了，没出错，用了 1 分 5 秒", "终端里出错了（退出码 2），用了 1 分 5 秒"]);
        // 自己按 Ctrl+C、Ctrl+Z 弄停的不算出错；被人杀掉的算
        assert_eq!([130, 146, 148, -1073741510, 137, -1].map(crate::codes::failed), [false, false, false, false, true, true]);
        assert_eq!(words(Some(130), 0), "终端里跑完了");
        // 远程的由那台说；在跑的没有
        let t = |busy: bool, code: Value| json!({ "id": "a", "conversationID": "", "running": true, "directory": "/w", "doing": "make", "busy": busy, "code": code });
        let of = |t: &Value| Afoot::of(Some("x"), t).remove(0).0.failed();
        assert_eq!([of(&t(false, json!(2))), of(&t(false, json!(0))), of(&t(false, Value::Null)), of(&t(true, json!(2)))], [Some(2), None, None, None]);
    }

    #[test]
    fn rings_for_what_matters() {
        let one = |id: &str, parent: Option<&str>| summary(&json!({ "id": id, "title": id, "parent": parent }));
        let dirs: Lists = vec![("/a".into(), vec![one("AA@x", None), one("BB@x", Some("AA@x"))]), ("/b".into(), vec![one("CC@x", Some("AA@x"))])];
        let say = |id: &str, done| rings(&News { id: id.into(), done, at: Instant::now() }, &dirs, false).map(|one| one.is_some());
        // 做完的子会话不叫，在等你的还是叫；主会话不在一起的（带过来的）自己叫；没列出来的先等着
        assert_eq!([say("aa", true), say("bb", true), say("bb", false), say("cc", true), say("dd", true)], [Some(true), Some(false), Some(true), Some(true), None]);
        let kid = News { id: "bb".into(), done: true, at: Instant::now() };
        assert!(rings(&kid, &dirs, true).is_some_and(|one| one.is_some()), "卡片上开的做完了要叫");
        assert_eq!(find(&dirs, "cc").map(|f| f.0), Some("/b"));
    }
}
