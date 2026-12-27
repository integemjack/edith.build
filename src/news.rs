//! 不在这个目录里的会话有动静了：别的目录、别的机器上的开始等你、做完了，也叫你一声；菜单栏图标里、收着的列表按钮上也看得到。
//! 窗口自己开着的目录由它的大脑说（`Brain::alert`），这里只管状态板上知道的。

use std::time::Duration;

use winit::window::UserAttentionType;

use crate::board::{News, Row};
use crate::brain::Summary;
use crate::fleet::{Lists, raw};
use crate::places::Place;
use crate::{App, State, machines, notify};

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

    /// 每批事件之后：正看着的那段各处都算看过了；别处有动静的叫一声
    pub fn follow_news(&mut self) {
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
            if notify::show(&format!("{title} · {at}"), if done { "做完了" } else { "在等你" }, notify::To { place: Some(place), id }) {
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
