//! 助手页右边的「会话」：这台机器上各段会话在干什么（助手自己看的也是这一份）。点一行打开那段，「发话」直接发给它，不经过助手。

use std::collections::HashSet;
use std::time::Instant;

use serde_json::Value;

use crate::composer::Go;
use crate::doc::Line;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::shapes::{Shape, of_tool};
use crate::{Hit, Opts, State, inside, look};

const ROW: f32 = 48.0;
const UNNAMED: &str = "新对话";

#[derive(Clone, Default)]
pub struct Row {
    id: String,
    /// 「#3f2a」
    short: String,
    title: String,
    dir: String,
    status: String,
    /// 自己停下了，派出去的还在干；都在等额度
    team: bool,
    rests: bool,
    /// 在用哪个工具
    tool: String,
    /// 在干什么：一行
    pub line: String,
}

impl Row {
    /// 在忙的：在跑、在等你、等额度，派出去的还在干
    pub fn busy(&self) -> bool {
        self.team || !matches!(self.status.as_str(), "idle" | "error" | "")
    }

    /// 没人在干、不等人
    fn idle(&self) -> bool {
        self.status == "idle" && !self.team
    }

    /// 在等人：回答（真）、确认（假）
    pub fn asks(&self) -> Option<bool> {
        matches!(self.status.as_str(), "approval" | "question").then(|| self.status == "question")
    }

    /// 前面那个图标；空闲的没有
    pub fn shape(&self) -> Option<Shape> {
        Some(match self.status.as_str() {
            "running" if self.tool.is_empty() => Shape::Think,
            "running" => of_tool(&self.tool),
            "approval" | "question" => Shape::Wait,
            "quota" => Shape::Clock,
            "error" => Shape::Fail,
            _ if self.rests => Shape::Clock,
            _ if self.team => Shape::Team,
            _ => return None,
        })
    }
}

#[derive(Clone, Default)]
pub struct Board {
    rows: Vec<Row>,
    /// 点过开关没有；没点过的窗口够宽就开着
    open: Option<bool>,
    /// 空闲的也列出来
    idle: bool,
    pub scroll: f32,
    /// 上回画在哪（没画是空的）
    at: [f32; 4],
    /// 列着的会话变了：写着的短号重新认一遍
    pub fresh: bool,
    /// 有一段开始忙、忙完了：左边列着别的目录的话要重新列一遍
    pub moved: bool,
    /// 连上之后忙完的，还没又忙起来、还没看过
    pub finished: HashSet<String>,
    /// 上回知道时哪几段在忙、在等人（断开又连上时照它比；头一次连上还没有）
    last: Option<[HashSet<String>; 2]>,
    /// 又有动静的，还没说（news.rs）
    pub news: Vec<News>,
}

/// 开始等你了，或者忙完了（done）
#[derive(Clone)]
pub struct News {
    pub id: String,
    pub done: bool,
    pub at: Instant,
}

impl Board {
    /// 那台有会话在忙
    pub fn busy(&self) -> bool {
        self.rows.iter().any(Row::busy)
    }

    pub fn set(&mut self, board: &Value) {
        let text = |v: &Value, key: &str| v[key].as_str().unwrap_or("").to_string();
        let all = board["machines"].as_array().into_iter().flatten().flat_map(|m| m["entries"].as_array().into_iter().flatten());
        let before = std::mem::take(&mut self.rows);
        self.rows = all
            .map(|e| {
                let mut line = vec![text(e, "statusText")];
                line.extend([text(e, "line").lines().next().unwrap_or("").trim().to_string()].into_iter().filter(|l| !l.is_empty()));
                if e["dispatched"] == true {
                    line.push("助手派的".into());
                }
                let title = Some(text(e, "title")).filter(|t| !t.is_empty()).unwrap_or(UNNAMED.into());
                let count = |key: &str| e[key].as_u64().unwrap_or(0);
                let (team, rests) = (count("team") > 0, count("team") > 0 && count("resting") >= count("team"));
                Row { id: text(e, "conversationID").to_lowercase(), short: text(e, "shortID"), title, dir: text(e, "workingDirectory"), status: text(e, "status"), team, rests, tool: text(e, "tool"), line: line.join(" · ") }
            })
            .collect();
        let ids = |rows: &[Row]| rows.iter().map(|r| r.id.clone()).collect::<HashSet<_>>();
        self.fresh |= ids(&before) != ids(&self.rows);
        let (now, asks) = (self.which(Row::busy), self.which(|r| r.asks().is_some()));
        let last = self.last.replace([now.clone(), asks.clone()]);
        let known = last.is_some();
        let [was, asked] = last.unwrap_or_default();
        // 刚开的头一轮还没名字：它每动一下重新列一遍，存档里有名字了就换上
        let named = |r: &Row| r.title != UNNAMED || !r.busy() || before.iter().any(|b| b.id == r.id && b.line == r.line);
        self.moved |= was != now || !self.rows.iter().all(named);
        let done: Vec<String> = was.difference(&now).cloned().collect();
        if known {
            let new = |id: &String, done| News { id: id.clone(), done, at: Instant::now() };
            let here = done.iter().filter(|id| self.of(id).is_some()).map(|id| new(id, true));
            let all: Vec<News> = here.chain(asks.difference(&asked).map(|id| new(id, false))).collect();
            self.news.extend(all);
        }
        self.finished.extend(done);
        self.finished.retain(|id| !now.contains(id));
    }

    /// 看过了：不再标它做完了没看
    pub fn saw(&mut self, id: &str) -> bool {
        !self.finished.is_empty() && self.finished.remove(&id.to_lowercase())
    }

    /// 有动静的：在忙的、在等你的、忙完了还没看的
    pub fn stirring(&self) -> impl Iterator<Item = (&str, Option<&Row>)> {
        let busy = self.rows.iter().filter(|r| r.busy()).map(|r| (r.id.as_str(), Some(r)));
        busy.chain(self.finished.iter().map(|id| (id.as_str(), None)))
    }

    /// 和那台断开了：在干什么都不知道了
    pub fn clear(&mut self) {
        self.rows.clear();
    }

    fn which(&self, is: impl Fn(&Row) -> bool) -> HashSet<String> {
        self.rows.iter().filter(|r| is(r)).map(|r| r.id.clone()).collect()
    }

    /// 是列着的第几段（Hit::BoardOpen 用）
    pub fn at_row(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.id.eq_ignore_ascii_case(id))
    }

    pub fn of(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.id.eq_ignore_ascii_case(id))
    }

    /// 名字、短号里有这几个字的：叫什么、在干什么、短号；在忙的先
    pub fn named(&self, part: &str) -> Vec<(String, String, String)> {
        let part = part.to_lowercase();
        let hit = move |r: &&Row| r.title.to_lowercase().contains(&part) || r.short.contains(&part);
        let (busy, idle): (Vec<&Row>, Vec<&Row>) = self.rows.iter().filter(hit).partition(|r| !r.idle());
        busy.into_iter().chain(idle).map(|r| (r.title.clone(), format!("{}　{}", r.short, r.line), r.short.clone())).collect()
    }

    /// 几段在干活（等额度的到点自己接着做，也算）、几段在等用户
    pub fn working(&self) -> (usize, usize) {
        let waits = |r: &&Row| matches!(r.status.as_str(), "approval" | "question");
        (self.rows.iter().filter(|r| r.busy() && !waits(r)).count(), self.rows.iter().filter(waits).count())
    }

    /// 「#3f2a 再跑一遍」是直接发给哪段的；对不上、对上两段的都不算
    fn told(&self, text: &str) -> Option<&Row> {
        let (id, _) = text.trim_start().strip_prefix('#')?.split_once(char::is_whitespace)?;
        self.seek(id)
    }

    /// 编号开头几位（短号也行）是哪段；没有、对上两段的都不算
    pub fn seek(&self, id: &str) -> Option<&Row> {
        let id = id.replace('-', "").to_lowercase();
        let mut all = self.rows.iter().filter(|r| id.len() > 2 && r.id.replace('-', "").starts_with(&id));
        all.next().filter(|_| all.next().is_none())
    }

    /// 话里写着的短号（#3f2a）换成能点的链接：单子上没有的、写在代码里的、网址里的不换
    pub fn linked(&self, lines: &mut [Line]) {
        let mut fenced = false;
        for line in lines {
            let text = match line {
                Line::Body(t) => {
                    let fence = t.trim_start().starts_with("```") || t.trim_start().starts_with("~~~");
                    fenced ^= fence;
                    if fenced || fence {
                        continue;
                    }
                    t
                }
                Line::Note(t) | Line::Middle(t, false) => t,
                Line::Row(row) => {
                    for t in [&mut row.title, &mut row.text].into_iter().filter(|t| t.contains('#')) {
                        *t = self.link(t);
                    }
                    continue;
                }
                _ => continue,
            };
            if text.contains('#') {
                *text = self.link(text);
            }
        }
    }

    fn link(&self, text: &str) -> String {
        let (mut out, mut from, mut code) = (String::with_capacity(text.len()), 0, false);
        for (at, c) in text.char_indices() {
            code ^= c == '`';
            if c != '#' || code || at < from || text[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || "/[&_#".contains(c)) {
                continue;
            }
            let id = &text[at + 1..];
            let id = &id[..id.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(id.len())];
            let end = at + 1 + id.len();
            if text[end..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            if let Some(row) = self.seek(id).filter(|_| id.len() > 3) {
                out += &format!("{}[#{id}]({}{})", &text[from..at], crate::kin::GOTO, row.id);
                from = end;
            }
        }
        out + &text[from..]
    }

    /// 滚轮在它上面
    pub fn wheel(&mut self, x: f32, y: f32, dy: f32) -> bool {
        let over = inside(self.at, x, y);
        if over {
            self.scroll -= dy;
        }
        over
    }
}

/// 去掉开头的「#3f2a 」
fn rest(text: &str) -> &str {
    match text.trim_start().strip_prefix('#').and_then(|t| t.split_once(char::is_whitespace)) {
        Some((id, rest)) if id.chars().all(|c| c.is_ascii_hexdigit()) => rest.trim_start(),
        _ => text,
    }
}

impl State {
    /// 别的目录的会话哪段在跑、在等你，助手那边的状态板知道（助手关着也记）；没连就悄悄连上。
    /// 头一回去的机器先看大脑连不连得上：多半还没装 EDITH，跟着去也是白登录一次
    pub fn follow_board(&mut self, o: &Opts) {
        let host = self.place.as_ref().and_then(|p| p.host.as_deref());
        let been = self.brain.connected() || host.is_none_or(crate::machines::known);
        if been && self.aide.sender().is_none() && self.aide.status.is_empty() {
            self.reach_aide(o);
        }
        if std::mem::take(&mut self.aide.board.moved) {
            self.brain.list_others();
        }
    }

    /// 助手页分成两半：说话的、列会话的（没开是 None）
    pub fn split_aide(&self, area: [f32; 4]) -> ([f32; 4], Option<[f32; 4]>) {
        let b = &self.aide.board;
        if !self.aide.usable() || b.rows.is_empty() || !b.open.unwrap_or(area[2] >= 900.0) {
            return (area, None);
        }
        let w = (area[2] * 0.5).min(300.0);
        ([area[0], area[1], area[2] - w, area[3]], Some([area[0] + area[2] - w, area[1], w, area[3]]))
    }

    /// 输入框里写的是直接发给哪段的：叫什么
    pub fn told_directly(&self) -> Option<String> {
        self.aide.board.told(&self.page.as_ref()?.fields.first()?.text).map(|r| r.title.clone())
    }

    pub fn press_board(&mut self, hit: Hit, o: &Opts) -> bool {
        match hit {
            Hit::Board => self.aide.board.open = Some(self.aide.board.at[2] == 0.0),
            Hit::BoardIdle => self.aide.board.idle ^= true,
            Hit::BoardOpen(i) => {
                if let Some(id) = self.aide.board.rows.get(i).map(|r| r.id.clone()) {
                    self.visit(&id, o);
                }
            }
            Hit::BoardTell(to) => {
                let short = to.and_then(|i| self.aide.board.rows.get(i)).map(|r| format!("{} ", r.short)).unwrap_or_default();
                if let Some(p) = self.page.as_mut() {
                    let text = format!("{short}{}", rest(&p.fields[0].text));
                    p.focus = 0;
                    p.fields[0].set(&text);
                    p.fields[0].go(Go::End, false);
                }
            }
            _ => return false,
        }
        true
    }

    /// 点了一段会话（编号，开头几位也行）：打开它。单独一段的窗口里：到完整的窗口里打开
    pub fn visit(&mut self, id: &str, o: &Opts) {
        let found = self.brain.summaries.iter().position(|s| s.id.to_lowercase().starts_with(id));
        let row = self.aide.board.seek(id).cloned();
        match (found, row) {
            (Some(i), _) if self.alone.is_some() => self.want = Some(crate::windows::Want::Visit(self.brain.summaries[i].id.clone())),
            (Some(i), _) => self.open_row(i),
            (_, Some(row)) if self.alone.is_some() && !row.dir.is_empty() => {
                let host = self.place.as_ref().and_then(|p| p.host.clone());
                self.want = Some(crate::windows::Want::Alone(row.id, Some(crate::places::Place { host, dir: row.dir }), None));
            }
            (_, Some(row)) if row.dir.is_empty() => self.say("不知道它在哪个目录".into()),
            // 别的目录里的：换过去再打开
            (_, Some(row)) => self.go_dir(row.dir, Some(row.id), o),
            _ => self.say("这段会话不在了，或者在别的目录里".into()),
        }
    }

    /// 编号（开头几位）是哪段：标题
    pub fn title_of(&self, id: &str) -> Option<String> {
        let here = self.brain.all_listed().find(|s| s.id.to_lowercase().starts_with(id)).map(|s| s.title.clone());
        here.or_else(|| self.aide.board.seek(id).map(|r| r.title.clone()))
    }

    /// 标题那行放不放开关
    pub fn has_board(&self) -> bool {
        self.aide.usable() && !self.aide.board.rows.is_empty()
    }

    pub fn draw_board(&mut self, at: Option<[f32; 4]>, quads: &mut Vec<Quad>) {
        let Some([ax, ay, aw, ah]) = at else {
            self.aide.board.at = [0.0; 4];
            return;
        };
        self.aide.board.at = [ax, ay, aw, ah];
        quads.push(Quad::new(ax, ay, 1.0, ah, rgba(look::FILL1, 1.0), 0.0, NO_CLIP));
        let (x, w) = (ax + 12.0, aw - 24.0);
        self.words("会话", 13.0, true, x + 8.0, ay + 14.0, w, NO_CLIP, look::SOFT);
        let (top, bottom) = (ay + 40.0, ay + ah - 8.0);
        let clip = [ax, top, ax + aw, bottom];

        let rows = self.aide.board.rows.clone();
        let idle = rows.iter().filter(|r| r.idle()).count();
        let shown = |r: &Row, open: bool| !r.idle() || open;
        let open = self.aide.board.idle;
        let foot = idle > 0;
        let high = rows.iter().filter(|r| shown(r, open)).count() as f32 * ROW + if foot { 34.0 } else { 0.0 };
        let b = &mut self.aide.board;
        b.scroll = b.scroll.clamp(0.0, (high - (bottom - top)).max(0.0));
        let mut y = top - b.scroll;
        let at = b.scroll;
        self.rail(crate::rail::Of::Board, [top, ay + ah, ax + aw], bottom - top, high, at);
        let here = self.place.as_ref().map(|p| p.dir.clone()).unwrap_or_default();
        let mut footed = !foot;
        for (i, row) in rows.iter().enumerate() {
            // 要紧的在前、空闲的在后：头一段空闲的上面放那行开关
            if row.idle() && !footed {
                footed = true;
                let r = [x, y + 2.0, w, 28.0];
                self.words(&format!("空闲 {idle} 段 {}", if open { "▴" } else { "▾" }), 12.5, false, x + 8.0, y + 8.0, w, clip, look::DIM);
                self.hit_in(r, clip, Hit::BoardIdle);
                y += 34.0;
            }
            if !shown(row, open) {
                continue;
            }
            if y + ROW > top && y < bottom {
                self.board_row(i, row, &here, [x, y, w], clip, quads);
            }
            y += ROW;
        }
    }

    fn board_row(&mut self, i: usize, row: &Row, here: &str, [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) {
        let r = [x, y + 1.0, w, ROW - 2.0];
        let over = self.over(r) && self.mouse.1 > clip[1];
        if over {
            quads.push(Quad::fill(r, look::FILL1, 10.0, clip));
        }
        self.hit_in(r, clip, Hit::BoardOpen(i));
        match row.shape() {
            Some(shape) => self.shapes.keep(&format!("board:{}", row.id), shape, [x + 4.0, y + (ROW - 24.0) / 2.0, 24.0, 24.0], clip),
            None => quads.push(Quad::new(x + 12.5, y + 12.0, 7.0, 7.0, rgba(look::FILL3, 1.0), 3.5, clip)),
        }
        let right = if over { self.buttons(x + w - 6.0, y + 10.0, &[("发话", look::FILL3, Hit::BoardTell(Some(i)))], clip, quads) - 6.0 } else { x + w - 8.0 };
        self.words(&row.title, 13.5, false, x + 34.0, y + 6.0, right - x - 34.0, clip, look::INK);
        let dir = crate::places::leaf(&row.dir);
        // 别的目录里的写上目录
        let line = if row.dir == here || dir.is_empty() { row.line.clone() } else { format!("{dir} · {}", row.line) };
        self.words(&line, 11.5, false, x + 34.0, y + 26.0, right - x - 34.0, clip, look::DIM);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// 话里写着的短号：单子上有的能点，代码、网址、颜色、对上两段的原样
    #[test]
    fn short_ids_become_links() {
        let one = |id: &str| json!({ "conversationID": id, "shortID": "", "title": "甲", "status": "idle" });
        let mut b = Board::default();
        b.set(&json!({ "machines": [{ "entries": [one("3F2A1111-2222"), one("5D0C1111-2222"), one("5D0C2222-2222")] }] }));
        assert!(std::mem::take(&mut b.fresh));
        let link = |t: &str| {
            let mut lines = [Line::Note(t.into())];
            b.linked(&mut lines);
            let [Line::Note(t)] = lines else { panic!() };
            t
        };
        assert_eq!(link("#3f2a 跑单测，（#3F2A）#3f2a1。"), "[#3f2a](session:3f2a1111-2222) 跑单测，（[#3F2A](session:3f2a1111-2222)）[#3f2a1](session:3f2a1111-2222)。");
        for same in ["#3f2", "#3f2ab", "#3f2az", "`#3f2a`", "https://a.b/#3f2a", "[#3f2a](x)", "#5d0c", "#beef", "a#3f2a", "没有"] {
            assert_eq!(link(same), same);
        }
        assert_eq!(crate::kin::mentions(&link("`a` 说 #3f2a 好了")).0, "`a` 说 #3f2a 好了");
        // 代码块里的不换，出了代码块接着换
        let mut lines = ["```", "#3f2a", "```", "#3f2a"].map(|t| Line::Body(t.into()));
        b.linked(&mut lines);
        assert_eq!(lines.map(|l| matches!(l, Line::Body(t) if t.contains(crate::kin::GOTO))), [false, false, false, true]);
        // 单子没变就不用重新认；多一段要
        b.set(&json!({ "machines": [{ "entries": [one("5D0C1111-2222"), one("3F2A1111-2222"), one("5D0C2222-2222")] }] }));
        assert!(!b.fresh);
        b.set(&json!({ "machines": [{ "entries": [one("5D0C1111-2222"), one("3F2A1111-2222"), one("BEEF2222-2222")] }] }));
        assert!(b.fresh);
    }

    #[test]
    fn reads_the_board() {
        let one = |id: &str, status: &str| json!({ "conversationID": id, "shortID": format!("#{}", id[..4].to_lowercase()), "title": "", "workingDirectory": "/a/b", "status": status, "statusText": "在跑", "line": "跑命令 make\n第二行", "dispatched": true });
        let mut b = Board::default();
        b.set(&json!({ "machines": [{ "entries": [one("3F2A1111-2222", "running"), one("3F2B1111-2222", "idle")] }] }));
        assert_eq!((b.working(), b.rows[0].title.as_str(), b.rows[0].line.as_str()), ((1, 0), "新对话", "在跑 · 跑命令 make · 助手派的"));
        let shape = |status: &str, tool: &str| Row { status: status.into(), tool: tool.into(), ..Row::default() }.shape();
        assert_eq!([shape("running", ""), shape("running", "run_shell"), shape("approval", "run_shell"), shape("idle", "")], [Some(Shape::Think), Some(Shape::Run), Some(Shape::Wait), None]);
        assert_eq!(b.told("#3f2a 再跑一遍").map(|r| r.id.as_str()), Some("3f2a1111-2222"));
        assert_eq!(b.told("#3F2A11112222 好").map(|r| r.id.as_str()), Some("3f2a1111-2222"));
        // 对上两段、没写完、太短、不是开头的
        assert!(["#3f2 好", "#3f2a", "#3f 好", "看看 #3f2a 的", "#beef 好"].iter().all(|t| b.told(t).is_none()));
        assert!(std::mem::take(&mut b.moved) && b.finished.is_empty() && b.of("3F2A1111-2222").is_some_and(Row::busy));
        // 没变的不重新列；换了一段在跑：停了的那段算忙完，又跑起来就不算了
        b.set(&json!({ "machines": [{ "entries": [one("3F2A1111-2222", "approval"), one("3F2B1111-2222", "error")] }] }));
        assert!(!b.moved && b.working() == (0, 1));
        b.set(&json!({ "machines": [{ "entries": [one("3F2A1111-2222", "idle"), one("3F2B1111-2222", "running")] }] }));
        assert!(std::mem::take(&mut b.moved) && b.finished.iter().eq(["3f2a1111-2222"]));
        b.set(&json!({ "machines": [{ "entries": [one("3F2A1111-2222", "question"), one("3F2B1111-2222", "idle")] }] }));
        assert!(b.finished.iter().eq(["3f2b1111-2222"]));
        // 没名字的在跑：动一下就重新列，没动不列
        b.moved = false;
        b.set(&json!({ "machines": [{ "entries": [one("3F2A1111-2222", "question"), one("3F2B1111-2222", "idle")] }] }));
        assert!(!b.moved);
        let mut asks = one("3F2A1111-2222", "question");
        asks["line"] = json!("换了一句");
        b.set(&json!({ "machines": [{ "entries": [asks, one("3F2B1111-2222", "idle")] }] }));
        assert!(b.moved);
        // 自己停下了、派出去的还在干：算在忙，交回了才算忙完
        let mut team = one("3F2A1111-2222", "idle");
        team["team"] = json!(2);
        b.set(&json!({ "machines": [{ "entries": [team.clone(), one("3F2B1111-2222", "idle")] }] }));
        assert!(b.working() == (1, 0) && b.rows[0].shape() == Some(Shape::Team) && !b.finished.contains("3f2a1111-2222"));
        // 有一个在等额度还算在干，都在等的不算
        for (resting, shape) in [(1, Shape::Team), (2, Shape::Clock)] {
            team["resting"] = json!(resting);
            b.set(&json!({ "machines": [{ "entries": [team.clone(), one("3F2B1111-2222", "idle")] }] }));
            assert!(b.working() == (1, 0) && b.rows[0].shape() == Some(shape));
        }
        b.set(&json!({ "machines": [{ "entries": [one("3F2A1111-2222", "idle"), one("3F2B1111-2222", "idle")] }] }));
        assert!(b.working() == (0, 0) && b.rows[0].shape().is_none() && b.finished.contains("3f2a1111-2222"));
        // 刚连上时已经在等的不叫；之后开始等你、忙完了各叫一次，正在等的换一句不再叫
        let news: Vec<_> = b.news.iter().map(|n| (&n.id[..4], n.done)).collect();
        assert_eq!(news, [("3f2a", false), ("3f2a", true), ("3f2b", true), ("3f2a", false), ("3f2a", true)]);
        // 断开时还在跑、又连上时已经完了：也算忙完，也叫；看过就不标了
        b.set(&json!({ "machines": [{ "entries": [one("3F2A1111-2222", "running"), one("3F2B1111-2222", "running")] }] }));
        b.news.clear();
        b.clear();
        assert!(b.finished.is_empty() && b.stirring().next().is_none());
        b.set(&json!({ "machines": [{ "entries": [one("3F2A1111-2222", "idle"), one("3F2B1111-2222", "question")] }] }));
        assert_eq!(b.news.iter().map(|n| (&n.id[..4], n.done)).collect::<Vec<_>>(), [("3f2a", true), ("3f2b", false)]);
        assert_eq!(b.stirring().map(|(id, r)| (&id[..4], r.and_then(Row::asks))).collect::<Vec<_>>(), [("3f2b", Some(true)), ("3f2a", None)]);
        assert!(b.saw("3F2A1111-2222") && !b.saw("3F2A1111-2222") && b.stirring().count() == 1);
        assert_eq!([rest("#3f2a 再跑一遍"), rest("再跑一遍"), rest("#标题 好")], ["再跑一遍", "再跑一遍", "#标题 好"]);
    }

    #[test]
    fn finds_a_session_to_tell() {
        let mut b = Board::default();
        let row = |id: &str, title: &str, status: &str| serde_json::json!({ "conversationID": id, "shortID": format!("#{id}"), "title": title, "status": status, "statusText": status });
        b.set(&serde_json::json!({ "machines": [{ "entries": [row("2db6", "画的图", "idle"), row("58e3", "改图标", "running"), row("e333", "查日志", "idle")] }] }));
        let named = |part: &str| b.named(part).into_iter().map(|w| w.2).collect::<Vec<_>>();
        // 在忙的先；名字、短号都能找
        assert_eq!(named(""), ["#58e3", "#2db6", "#e333"]);
        assert_eq!(named("图"), ["#58e3", "#2db6"]);
        assert_eq!(named("E33"), ["#e333"]);
        assert!(named("没有的").is_empty());
    }
}
