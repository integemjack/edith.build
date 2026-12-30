//! 智能体卡片的列表，和 Friday 的「后台任务」一样：派出去的按轮排，新的在上，谁派的谁缩在谁下面；
//! 点开看任务、结论、一步步做了什么。下面接着这段会话的后台命令、定时任务。另外两样看法（2D 缩放图、3D 总览）在 agents.rs。

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::brain::{self, Tool};
use crate::cards::Card;
use crate::files::ROW;
use crate::gfx::{NO_CLIP, Quad, rgba, tint};
use crate::icon::Icon;
use crate::ring::Place;
use crate::text::Src;
use crate::timeline::{Rec, since};
use crate::{Hit, State, agents, inside, look, loops, wrap};

/// 这张卡片怎么看
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub enum Look {
    #[default]
    List,
    Flat,
    Solid,
}

/// 第几个：brain.agents、terms 里的后台命令、aide.loops 里的
#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Do {
    See(Look),
    /// 这一轮的、它派出的：收起、展开
    Turn(i64),
    Fold(usize),
    /// 点开看；回上一层（None 是回列表）
    Open(usize),
    Back(Option<usize>),
    /// 任务（false）、结论（true）：全写出来、复制
    Whole(bool),
    Copy(bool),
    /// 第几步的全文
    Step(usize),
    /// 第几步的第几个图片、声音、视频
    Media(usize, usize),
    Stop(usize),
    /// 等额度、等网的这一个现在再试
    Retry(usize),
    /// 它还没看的第几句不要了
    Unsay(usize),
    Job(usize),
    EndJob(usize),
}

#[derive(Default)]
pub struct Roster {
    /// 说的是哪段会话（换窗口时跟着走，新窗口开头还没打开会话）
    of: Option<String>,
    /// 点开着哪个
    pub at: Option<String>,
    scroll: f32,
    /// 点开前滚到哪，回来还在那
    before: f32,
    /// 上一帧一共多高
    tall: f32,
    area: [f32; 4],
    /// 和平时反着的几轮（平时：最新的、有在跑的展开）
    flipped: HashSet<i64>,
    shut: HashSet<String>,
    whole: [bool; 2],
    steps: HashSet<usize>,
    /// 一次派了几个的：滚到它们那一轮（记着头一个是谁）
    seek: Option<String>,
}

/// 一个占两行
const HIGH: f32 = 48.0;
const GAP: f32 = 4.0;
/// 下级缩进多少
const STEP: f32 = 20.0;
/// 任务、结论先写几行
const FEW: usize = 3;

#[derive(PartialEq, Debug)]
enum Line {
    /// 哪一轮：什么时候说的、第几轮（最新的是 0）、说了什么、几个、几层
    Turn { at: i64, n: usize, said: String, count: usize, layers: usize, open: bool },
    /// more：左边几层的竖线还往下走（第几位是第几层）；last：同一个派的里最后一个
    Node { i: usize, depth: usize, more: u8, last: bool, kids: usize, open: bool },
}

/// 谁派的谁：后派的在前，一起派的照派的先后
struct Family<'a> {
    all: &'a [Rec],
    since: Vec<i64>,
    kids: HashMap<Option<&'a str>, Vec<usize>>,
}

impl<'a> Family<'a> {
    fn new(all: &'a [Rec]) -> Self {
        let since = since(all);
        let known: HashSet<&str> = all.iter().map(|r| r.id.as_str()).collect();
        let mut kids: HashMap<Option<&str>, Vec<usize>> = HashMap::new();
        for (i, r) in all.iter().enumerate() {
            kids.entry(r.parent.as_deref().filter(|p| known.contains(p))).or_default().push(i);
        }
        for own in kids.values_mut() {
            own.sort_by_key(|i| (Reverse(since[*i]), all[*i].slot));
        }
        Family { all, since, kids }
    }

    fn of<'s>(&'s self, parent: Option<&'s str>) -> &'s [usize] {
        self.kids.get(&parent).map_or(&[], |own| own)
    }
}

/// 一个个排进 out；返回一共几层
fn nodes(f: &Family, own: &[usize], depth: usize, more: u8, shut: &HashSet<String>, out: &mut Vec<Line>) -> usize {
    let mut layers = 0;
    for (k, &i) in own.iter().enumerate() {
        let id = f.all[i].id.as_str();
        let kids = if depth < 7 { f.of(Some(id)) } else { &[] };
        let (last, open) = (k + 1 == own.len(), !shut.contains(id));
        out.push(Line::Node { i, depth, more, last, kids: kids.len(), open });
        let mut hidden = Vec::new();
        let more = if last || depth == 0 { more } else { more | 1 << depth };
        layers = layers.max(1 + nodes(f, kids, depth + 1, more, shut, if open { &mut *out } else { &mut hidden }));
    }
    layers
}

/// 这一轮派出的有几个、有没有在跑的（连下级）
fn tally(f: &Family, own: &[usize]) -> (usize, bool) {
    own.iter().fold((0, false), |(n, busy), i| {
        let (more, inner) = tally(f, f.of(Some(&f.all[*i].id)));
        (n + 1 + more, busy || inner || f.all[*i].running())
    })
}

/// 排成一行行。asks：用户说的每一句（Unix 毫秒）
fn lay(all: &[Rec], asks: &[(i64, String)], flipped: &HashSet<i64>, shut: &HashSet<String>) -> Vec<Line> {
    let f = Family::new(all);
    let turn = |i: usize| asks.partition_point(|a| a.0 / 1000 <= f.since[i]);
    let mut out = Vec::new();
    let mut newest = true;
    for own in f.of(None).chunk_by(|a, b| turn(*a) == turn(*b)) {
        let n = turn(own[0]);
        let (at, said) = n.checked_sub(1).map_or((0, String::new()), |n| asks[n].clone());
        let (count, busy) = tally(&f, own);
        let open = (newest || busy) != flipped.contains(&at);
        newest = false;
        let mut under = Vec::new();
        let layers = nodes(&f, own, 0, 0, shut, &mut under);
        out.push(Line::Turn { at, n: if n == asks.len() { 0 } else { n }, said, count, layers, open });
        out.extend(under.into_iter().filter(|_| open));
    }
    out
}

/// 主智能体派的第 i 个在哪一轮（那句什么时候说的，更早的是 0）
fn round(all: &[Rec], asks: &[(i64, String)], i: usize) -> i64 {
    let since = since(all)[i];
    asks.partition_point(|a| a.0 / 1000 <= since).checked_sub(1).map_or(0, |n| asks[n].0)
}

/// Markdown 的记号去掉，只留字
pub fn plain(line: &str) -> String {
    let line = line.trim_end();
    let bare = match () {
        _ if line.starts_with("```") => "",
        _ if line.starts_with('#') => line.trim_start_matches('#').trim_start(),
        _ => line,
    };
    let bare = match bare.trim_start().strip_prefix("- ").or_else(|| bare.trim_start().strip_prefix("* ")) {
        Some(item) => format!("· {item}"),
        None => bare.to_string(),
    };
    bare.replace("**", "").replace('`', "")
}

/// 交回的话里最要紧的一句：「结论：」那行，没有就头一行
fn gist(reply: &str) -> String {
    let lines: Vec<String> = reply.lines().map(|l| plain(l).trim_start_matches(['·', '>', ' ']).trim().to_string()).filter(|l| !l.is_empty()).collect();
    let said = lines.iter().enumerate().find_map(|(i, l)| {
        let rest = l.strip_prefix("结论")?.trim_start_matches(['：', ':', ' ']);
        if rest.is_empty() { lines.get(i + 1).cloned() } else { Some(rest.to_string()) }
    });
    said.or_else(|| lines.first().cloned()).unwrap_or_default()
}

fn model(usage: &Value) -> &str {
    usage["model"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("")
}

/// 每秒几个 token；太短的算不准
fn speed(usage: &Value) -> Option<String> {
    let took = usage["generateTime"].as_f64().filter(|t| *t >= 0.1)?;
    Some(format!("{:.0} t/s", usage["generatedTokens"].as_f64().filter(|n| *n > 0.0)? / took))
}

/// 点开看的那行灰字，一样一样的
fn spent(r: &Rec) -> Vec<String> {
    let count = |key: &str| r.usage[key].as_u64().unwrap_or(0);
    let mut parts = vec![model(&r.usage).to_string(), speed(&r.usage).unwrap_or_default()];
    for (key, name) in [("generatedTokens", "生成"), ("promptTokens", "输入"), ("cachedTokens", "缓存")] {
        if count(key) > 0 {
            parts.push(format!("{name} {}", brain::tokens(count(key))));
        }
    }
    let tools = r.track.steps.iter().filter(|s| s.kind == "tool").count();
    if tools > 0 {
        parts.push(format!("{tools} 次工具"));
    }
    parts.retain(|p| !p.is_empty());
    parts
}

fn lasted(ms: i64) -> String {
    if ms < 60_000 { format!("{} 秒", ms / 1000) } else { agents::fmt_t(ms as f32 / 1000.0) }
}

/// 「3 个 · 运行中 1」
fn count(all: usize, busy: usize, what: &str) -> String {
    if busy > 0 { format!("{all} 个 · {what} {busy}") } else { format!("{all} 个") }
}

/// 每一步下面放哪几个：前面哪一步放过的不再放
fn shows(steps: &[crate::timeline::Entry]) -> Vec<Vec<usize>> {
    let mut seen = HashSet::new();
    steps.iter().map(|s| (0..s.media.len()).filter(|n| seen.insert(s.media[*n].as_str())).collect()).collect()
}

/// 各放在哪（从左上角算）、一共多高：图几张的排两列，声音、视频一个一行
fn seats(all: &[String], wide: f32) -> (Vec<[f32; 4]>, f32) {
    const GAP: f32 = 8.0;
    let many = all.iter().filter(|p| brain::is_image(p)).count() > 1;
    let tile = if many { (wide - GAP) / 2.0 } else { wide }.min(crate::doc::PIC_W);
    let (mut x, mut y, mut low) = (0.0, 0.0, 0.0);
    let mut out = Vec::new();
    for path in all {
        let image = brain::is_image(path);
        let (w, h) = if image { (tile, tile * crate::doc::PIC_H / crate::doc::PIC_W) } else { crate::player::fitted(path, wide) };
        if x > 0.0 && (!image || x + w > wide + 0.5) {
            (x, y) = (0.0, low + GAP);
        }
        out.push([x, y, w, h]);
        low = low.max(y + h);
        x = if image { x + w + GAP } else { wide };
    }
    (out, low)
}

impl State {
    /// 点开着的那个是第几个
    fn opened_agent(&self) -> Option<usize> {
        let at = self.roster.at.as_deref()?;
        self.crew().iter().position(|r| r.id == at)
    }

    /// 选着的那个（列表里点开的、图上选中的）还在跑：能停、能补一句
    pub fn running_agent(&self) -> Option<&Rec> {
        let pn = &self.panel;
        let id = match pn.look {
            _ if !pn.shown => return None,
            Look::List => self.roster.at.as_deref()?,
            _ => &pn.tree.s.agents.get(pn.tree.sel)?.key,
        };
        self.crew().iter().find(|r| r.id == id && r.running())
    }

    /// 它要做的事在等用户点头
    pub fn asking_for(&self, r: &Rec) -> Option<String> {
        self.crew_asks(&r.id)
    }

    /// 第二行：在做什么、交回了什么，和它的颜色
    pub fn doing_now(&self, r: &Rec) -> (String, u32) {
        if let Some(what) = self.asking_for(r) {
            return (format!("等你批准：{what}"), look::AMBER);
        }
        if let Some(words) = r.rests() {
            return (words, look::DIM);
        }
        match r.state.as_str() {
            "waiting" => ("排队等着".into(), look::FAINT),
            "running" => {
                let now = r.track.steps.last().filter(|s| s.kind == "text" || s.kind == "tool" && s.ms.is_none()).map(|s| s.label.clone());
                (now.unwrap_or_else(|| "正在思考".into()), look::DIM)
            }
            "failed" => (gist(&r.reply), look::RED),
            _ => (gist(&r.reply), look::DIM),
        }
    }

    pub fn press_roster(&mut self, what: Do) {
        let id = |st: &State, i: usize| st.crew().get(i).map(|r| r.id.clone());
        let ro = &mut self.roster;
        match what {
            Do::See(to) => {
                let at = ro.at.clone().filter(|_| self.panel.look == Look::List);
                self.panel.see(to, at);
                self.kept.borrow_mut().see_agents(to);
            }
            Do::Turn(at) => {
                if !ro.flipped.remove(&at) {
                    ro.flipped.insert(at);
                }
            }
            Do::Fold(i) => {
                if let Some(id) = id(self, i)
                    && !self.roster.shut.remove(&id)
                {
                    self.roster.shut.insert(id);
                }
            }
            Do::Open(i) => {
                if let Some(id) = id(self, i) {
                    if self.roster.at.is_none() {
                        self.roster.before = self.roster.scroll;
                    }
                    self.look_at(Some(id));
                }
            }
            Do::Back(to) => {
                let up = to.and_then(|i| id(self, i));
                let home = up.is_none().then_some(self.roster.before);
                self.look_at(up);
                self.roster.scroll = home.unwrap_or(0.0);
            }
            Do::Whole(which) => ro.whole[which as usize] ^= true,
            Do::Copy(which) => {
                if let Some(r) = self.opened_agent().map(|i| &self.crew()[i]) {
                    let text = if which { r.reply.clone() } else { r.task.clone() };
                    self.copy(text);
                }
            }
            Do::Step(i) => {
                if !ro.steps.remove(&i) {
                    ro.steps.insert(i);
                }
            }
            Do::Media(k, n) => {
                let steps = self.opened_agent().map(|i| &self.crew()[i].track.steps);
                if let Some(path) = steps.and_then(|s| s.get(k)?.media.get(n)).cloned() {
                    if brain::is_image(&path) {
                        self.viewing = Some(path);
                    } else {
                        self.heard = self.roster.at.clone().map(|id| (Card::Tree, id));
                        self.play(&path);
                    }
                }
            }
            Do::Stop(i) => {
                if let Some(id) = id(self, i) {
                    self.stop_helper(&id);
                }
            }
            Do::Retry(i) => {
                if let Some(id) = id(self, i) {
                    self.retry_helper(&id);
                }
            }
            Do::Unsay(k) => {
                if let Some(r) = self.opened_agent().map(|i| &self.crew()[i])
                    && let Some(item) = r.inbox.get(k)
                {
                    let (id, item) = (r.id.clone(), item.0.clone());
                    self.untell_helper(&id, &item);
                }
            }
            Do::Job(i) => {
                if let Some(job) = self.jobs().get(i) {
                    let id = job.id.clone();
                    self.see_job(id);
                }
            }
            Do::EndJob(i) => {
                if let Some(job) = self.jobs().get(i) {
                    let id = job.id.clone();
                    self.end_job(&id);
                }
            }
        }
    }

    fn look_at(&mut self, id: Option<String>) {
        let ro = &mut self.roster;
        (ro.at, ro.scroll, ro.whole) = (id, 0.0, [false; 2]);
        ro.steps.clear();
        self.tell.take();
    }

    /// 从对话里点过来的：一个就打开它，几个就到它们那一轮；正看着图的在图上选中
    pub fn look_for(&mut self, ids: &[String]) {
        let here = self.crew_of();
        if self.roster.of != here {
            self.roster = Roster { of: here, ..Roster::default() };
        }
        if self.panel.look != Look::List {
            return self.panel.see(self.panel.look, ids.first().cloned());
        }
        if self.roster.at.is_none() {
            self.roster.before = self.roster.scroll;
        }
        self.look_at(ids.first().filter(|_| ids.len() == 1).cloned());
        self.roster.seek = ids.first().filter(|_| ids.len() > 1).cloned();
    }

    /// 鼠标在列表上：滚它
    pub fn wheel_roster(&mut self, x: f32, y: f32, dy: f32) -> bool {
        let on = self.panel.look == Look::List && self.card_on(Card::Tree) && inside(self.roster.area, x, y);
        if on {
            self.roster.scroll -= dy;
        }
        on
    }

    pub fn roll_roster(&mut self, to: impl Fn(f32) -> f32) {
        self.roster.scroll = to(self.roster.scroll);
    }

    /// 标题栏里那行灰字
    pub fn roster_note(&self) -> String {
        let all = self.crew();
        let busy = all.iter().filter(|r| r.running()).count();
        match (all.len(), busy) {
            (0, _) => String::new(),
            (n, 0) => format!("{n} 个"),
            (n, busy) => format!("{n} 个 · 在跑 {busy}"),
        }
    }

    pub fn draw_roster(&mut self, r: [f32; 4], quads: &mut Vec<Quad>) {
        let here = self.crew_of();
        if here.is_some() && self.roster.of != here {
            self.roster = Roster { of: here, ..Roster::default() };
        }
        let at = self.opened_agent();
        // 还在跑的下面留着补一句
        let tell = at.is_some_and(|i| self.crew()[i].running());
        let r = [r[0], r[1], r[2], r[3] - if tell { 46.0 } else { 0.0 }];
        self.roster.area = r;
        let rails = self.rail_count();
        self.roster.scroll = self.scrolled_in(Place::Agents, r, self.roster.tall, self.roster.scroll);
        let clip = [r[0], r[1], r[0] + r[2], r[1] + r[3]];
        let (x, w, top) = (r[0] + 12.0, r[2] - 24.0, r[1] + 6.0 - self.roster.scroll);
        let end = match at {
            Some(i) => self.draw_one(i, x, top, w, clip, quads),
            None => self.draw_all(x, top, w, clip, quads),
        };
        self.end_zone(Place::Agents);
        self.draw_rails(rails, quads);
        let tall = end - top + 12.0;
        if (tall - self.roster.tall).abs() > 0.5 {
            // 多高画完才知道：滚动条、滚到底要按新的再摆一遍
            self.roster.tall = tall;
            self.window.request_redraw();
        }
        if tell {
            self.draw_tell([r[0] + 12.0, r[1] + r[3] + 6.0, r[2] - 24.0, 32.0], quads);
        }
        if self.crew().iter().any(Rec::running) || self.jobs().iter().any(|j| j.running) {
            self.wake_by(Instant::now() + Duration::from_secs(1));
        }
    }

    fn draw_all(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let mut lines = lay(self.crew(), &self.crew_asked(), &self.roster.flipped, &self.roster.shut);
        let seek = self.roster.seek.take().and_then(|id| self.crew().iter().position(|r| r.id == id));
        if let Some(at) = seek.map(|i| round(self.crew(), &self.crew_asked(), i))
            && lines.iter().any(|l| matches!(l, Line::Turn { at: own, open: false, .. } if *own == at))
        {
            // 那一轮收着：展开
            if !self.roster.flipped.remove(&at) {
                self.roster.flipped.insert(at);
            }
            lines = lay(self.crew(), &self.crew_asked(), &self.roster.flipped, &self.roster.shut);
        }
        let asked = self.crew().iter().filter(|r| self.asking_for(r).is_some()).count();
        let failed = self.crew().iter().filter(|r| r.state == "failed").count();
        let mut left = x;
        for (n, name, color) in [(asked, "待确认", look::AMBER), (failed, "失败", look::RED)] {
            if n > 0 {
                let (k, lw, lh) = self.text.label(&format!("{name} {n}"), 12.0, false, None);
                let b = [left, y, lw + 28.0, 22.0];
                quads.push(Quad::new(b[0], b[1], b[2], b[3], tint(color, 0.14), 11.0, clip));
                quads.push(Quad::new(b[0] + 9.0, y + 8.0, 6.0, 6.0, rgba(color, 1.0), 3.0, clip));
                self.text.push(Src::Label(k), b[0] + 19.0, y + (22.0 - lh) / 2.0, clip, look::SOFT);
                left += b[2] + 6.0;
            }
        }
        if left > x {
            y += 30.0;
        }
        // 后台命令、定时任务说的是会话的
        let (jobs, tasks) = if self.crewed() { Default::default() } else { (self.jobs(), self.loops_here()) };
        if lines.is_empty() && jobs.is_empty() && tasks.is_empty() {
            let (k, lw, _) = self.text.label(&self.crew_void(), 13.0, false, Some(w));
            self.text.push(Src::Label(k), x + (w - lw) / 2.0, clip[1] + (clip[3] - clip[1]) * 0.4, clip, look::FAINT);
            return y;
        }
        for line in lines {
            match line {
                Line::Turn { at, n, said, count, layers, open } => {
                    let r = [x, y, w, ROW];
                    y += ROW + 2.0;
                    if r[1] + ROW < clip[1] || r[1] > clip[3] {
                        continue;
                    }
                    if self.over(r) && self.mouse.1 > clip[1] {
                        quads.push(Quad::fill(r, look::FILL1, 6.0, clip));
                    }
                    self.words(if open { "▾" } else { "▸" }, 13.0, false, x + 4.0, r[1] + 3.5, 14.0, clip, look::DIM);
                    let much = if layers > 1 { format!("{count} 个 · {layers} 层") } else { format!("{count} 个") };
                    let right = self.text_right(&much, x + w - 6.0, r[1] + 4.5, clip, look::FAINT);
                    let which = match n {
                        _ if at == 0 => "更早".into(),
                        0 => "本轮".into(),
                        n => format!("第 {n} 轮"),
                    };
                    let lw = self.words(&which, 12.0, true, x + 20.0, r[1] + 5.0, 80.0, clip, look::SOFT);
                    self.words(&said, 12.0, false, x + 28.0 + lw, r[1] + 5.0, right - x - lw - 40.0, clip, look::DIM);
                    self.name(&format!("{which} {said} {much}"), crate::bones::clip_rect(r, clip), Some(open));
                    self.hit_in(r, clip, Hit::Agents(Do::Turn(at)));
                }
                Line::Node { i, depth, more, last, kids, open } => {
                    if seek == Some(i) {
                        // 那一轮的头一行到最上面
                        self.roster.scroll += y - ROW - 8.0 - clip[1];
                        self.window.request_redraw();
                    }
                    let left = x + depth as f32 * STEP;
                    let line = |k: usize| x + (k as f32 - 1.0) * STEP + 17.0;
                    let mut stroke = |r: [f32; 4]| quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL3, 1.0), 0.0, clip));
                    for k in 1..depth {
                        if more >> k & 1 == 1 {
                            stroke([line(k), y - GAP, 1.0, HIGH + GAP]);
                        }
                    }
                    if depth > 0 {
                        stroke([line(depth), y - GAP, 1.0, if last { HIGH / 2.0 + GAP } else { HIGH + GAP }]);
                        stroke([line(depth), y + HIGH / 2.0, left - line(depth) - 2.0, 1.0]);
                    }
                    if y + HIGH > clip[1] && y < clip[3] {
                        self.draw_node(i, [left, y, x + w - left, HIGH], (kids > 0).then_some((kids, open)), clip, quads);
                    }
                    y += HIGH + GAP;
                }
            }
        }
        self.draw_background(&jobs, &tasks, x, y, w, clip, quads)
    }

    /// 两行的一个：图标、名字（模型、几个下级）、用量，下面是在做什么或者结论
    fn draw_node(&mut self, i: usize, r: [f32; 4], kids: Option<(usize, bool)>, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(a) = self.crew().get(i) else { return };
        let now = self.brain.now();
        let (what, color) = self.doing_now(a);
        let (running, state, rests) = (a.running(), a.mood().to_string(), a.rest.is_some());
        let asks = color == look::AMBER;
        let name = a.name.clone();
        let about: Vec<String> = [
            model(&a.usage).to_string(),
            match a.kind.as_str() {
                "parallel" => "并行".into(),
                "workflow" => "工作流".into(),
                _ => String::new(),
            },
            kids.map_or(String::new(), |k| format!("{} 个下级", k.0)),
        ]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect();
        let used = a.usage["generatedTokens"].as_u64().unwrap_or(0) + a.usage["promptTokens"].as_u64().unwrap_or(0);
        let much = match () {
            _ if state == "waiting" => String::new(),
            _ if running => [speed(&a.usage), Some(lasted(a.took(now)))].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            _ if used > 0 => brain::tokens(used),
            _ => lasted(a.took(now)),
        };
        let over = self.over(r) && self.mouse.1 > clip[1] && self.mouse.1 < clip[3];
        if over {
            quads.push(Quad::fill(r, look::FILL1, 10.0, clip));
        }
        quads.push(crate::gfx::ring(r, self.scale(), 10.0, clip));
        if asks || state == "failed" {
            quads.push(Quad::new(r[0], r[1], r[2], r[3], tint(color, 0.08), 10.0, clip));
        }
        self.hit_in(r, clip, Hit::Agents(Do::Open(i)));
        let sign = [r[0] + 10.0, r[1] + if kids.is_some() { 7.0 } else { 16.0 }, 16.0, 16.0];
        self.draw_state(&state, asks, sign, clip);
        if let Some((_, open)) = kids {
            let b = [r[0] + 6.0, r[1] + 24.0, 24.0, 22.0];
            self.small_sign(if open { Icon::Expand } else { Icon::Right }, if open { "收起它派出的" } else { "展开它派出的" }, b, clip, look::DIM);
            self.hit_in(b, clip, Hit::Agents(Do::Fold(i)));
        }
        let (x, mut right) = (r[0] + 36.0, r[0] + r[2] - 12.0);
        if over && running {
            let b = [right - 20.0, r[1] + 12.0, 24.0, 24.0];
            self.small_sign(Icon::Stop, "停掉", b, clip, look::SOFT);
            self.hit_in(b, clip, Hit::Agents(Do::Stop(i)));
            right -= 28.0;
            if rests {
                let b = [b[0] - 28.0, b[1], 24.0, 24.0];
                self.small_sign(Icon::Refresh, "现在再试", b, clip, look::SOFT);
                self.hit_in(b, clip, Hit::Agents(Do::Retry(i)));
                right -= 28.0;
            }
        }
        let edge = if much.is_empty() { right } else { self.text_right(&much, right, r[1] + 7.0, clip, look::FAINT) - 8.0 };
        let lw = self.words(&name, 13.0, false, x, r[1] + 6.0, (edge - x).max(20.0), clip, look::INK);
        let room = edge - x - lw - 10.0;
        if room > 40.0 && !about.is_empty() {
            self.words(&about.join(" · "), 12.0, false, x + lw + 8.0, r[1] + 7.0, room, clip, look::FAINT);
        }
        self.words(&what, 12.0, false, x, r[1] + 26.0, (right - x).max(20.0), clip, color);
    }

    /// 在跑的转圈；完了的是一个小图标
    fn draw_state(&mut self, state: &str, asks: bool, r: [f32; 4], clip: [f32; 4]) {
        let (icon, color) = match state {
            _ if asks => (Icon::Chat, look::AMBER),
            "running" => {
                if r[1] > clip[1] - r[3] && r[1] < clip[3] {
                    self.shapes.spinner(r, clip, look::DIM);
                }
                return;
            }
            "waiting" => (Icon::Clock, look::FAINT),
            "done" => (Icon::Check, look::GREEN),
            "failed" => (Icon::Close, look::RED),
            _ => (Icon::Stop, look::FAINT),
        };
        self.text.push(Src::Icon(icon, 16), r[0], r[1], clip, color);
    }

    /// 一节的小标题
    fn section(&mut self, name: &str, x: f32, y: f32, clip: [f32; 4]) -> f32 {
        self.words(name, 12.0, true, x + 4.0, y + 8.0, 200.0, clip, look::DIM);
        y + 28.0
    }

    /// 智能体开在后台的命令（新的在上）、给这段会话定的时
    fn draw_background(&mut self, jobs: &[crate::term::Job], tasks: &[usize], x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let now = self.brain.now();
        if !jobs.is_empty() {
            self.text_right(&count(jobs.len(), jobs.iter().filter(|j| j.running).count(), "运行中"), x + w - 4.0, y + 8.0, clip, look::FAINT);
            y = self.section("后台命令", x, y, clip);
        }
        for (i, job) in jobs.iter().enumerate().rev() {
            let r = [x, y, w, HIGH];
            y += HIGH + GAP;
            if r[1] + HIGH < clip[1] || r[1] > clip[3] {
                continue;
            }
            let state = match job.exit {
                _ if job.running => "running",
                Some(0) => "done",
                Some(_) => "failed",
                None => "stopped",
            };
            let took = (job.started > 0).then(|| lasted(now - job.started * 1000));
            let note = match (job.exit, took) {
                (_, Some(took)) if job.running => format!("运行中 · 跑了 {took}"),
                _ if job.running => "运行中".into(),
                (Some(code), _) => format!("已结束，退出码 {code}"),
                _ => "已结束".into(),
            };
            let stop = if job.running { (Icon::Stop, "停掉") } else { (Icon::Close, "收掉") };
            self.hint(&format!("{}\n点一下在终端里看", job.command.trim_end()), [r[0], r[1], r[2] - 40.0, HIGH], clip);
            self.draw_task(r, Some(state), job.command.lines().next().unwrap_or(""), true, &note, Some((stop, Hit::Agents(Do::EndJob(i)))), Some(Hit::Agents(Do::Job(i))), clip, quads);
        }
        if !tasks.is_empty() {
            let busy = tasks.iter().filter(|i| self.aide.loops.as_ref().and_then(|l| l.get(**i)).is_some_and(|t| t["runStartedAt"].is_string())).count();
            self.text_right(&count(tasks.len(), busy, "正在做"), x + w - 4.0, y + 8.0, clip, look::FAINT);
            y = self.section("定时任务", x, y, clip);
        }
        for &i in tasks {
            let r = [x, y, w, HIGH];
            y += HIGH + GAP;
            let Some(t) = self.aide.loops.as_ref().and_then(|l| l.get(i)).cloned() else { continue };
            if r[1] + HIGH < clip[1] || r[1] > clip[3] {
                continue;
            }
            let (paused, running) = (t["paused"] == true, t["runStartedAt"].is_string());
            let name = format!("#{} {}", t["number"], t["content"].as_str().unwrap_or("").lines().next().unwrap_or(""));
            self.hint(&loops::whole(&t), [r[0], r[1], r[2] - 40.0, HIGH], clip);
            let key = if paused { (Icon::Play, "恢复") } else { (Icon::Pause, "暂停") };
            self.draw_task(r, running.then_some("running"), &name, false, &loops::note(&t), Some((key, Hit::LoopPause(i))), None, clip, quads);
        }
        y
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_task(&mut self, r: [f32; 4], state: Option<&str>, name: &str, mono: bool, note: &str, key: Option<((Icon, &str), Hit)>, hit: Option<Hit>, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let over = hit.is_some() && self.over(r) && self.mouse.1 > clip[1] && self.mouse.1 < clip[3];
        if over {
            quads.push(Quad::fill(r, look::FILL1, 10.0, clip));
        }
        quads.push(crate::gfx::ring(r, self.scale(), 10.0, clip));
        if let Some(hit) = hit {
            self.hit_in(r, clip, hit);
        }
        let sign = [r[0] + 10.0, r[1] + 16.0, 16.0, 16.0];
        match state {
            Some(state) => self.draw_state(state, false, sign, clip),
            None => self.text.push(Src::Icon(Icon::Clock, 16), sign[0], sign[1], clip, look::DIM),
        }
        let (x, mut right) = (r[0] + 36.0, r[0] + r[2] - 10.0);
        if let Some(((icon, label), hit)) = key {
            let b = [right - 24.0, r[1] + 12.0, 24.0, 24.0];
            self.small_sign(icon, label, b, clip, look::SOFT);
            self.hit_in(b, clip, hit);
            right -= 30.0;
        }
        if mono {
            let (k, _, _) = self.text.mono_in(name, 12.0, false);
            self.text.push(Src::Label(k), x, r[1] + 7.0, [clip[0], clip[1], right.min(clip[2]), clip[3]], look::INK);
        } else {
            self.words(name, 13.0, false, x, r[1] + 6.0, right - x, clip, look::INK);
        }
        self.words(note, 12.0, false, x, r[1] + 26.0, right - x, clip, look::DIM);
    }

    /// 点开的那个：在谁下面、用了多少、任务、结论、它派出的、一步步（新的在上）
    fn draw_one(&mut self, i: usize, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        // 上面一串：回列表、上一层、再上一层
        let mut chain = Vec::new();
        let mut up = self.crew()[i].parent.clone();
        while let Some(at) = up.and_then(|p| self.crew().iter().position(|r| r.id == p)).filter(|at| !chain.contains(at)) {
            chain.push(at);
            up = self.crew()[at].parent.clone();
        }
        let mut left = x;
        let steps: Vec<(String, Option<usize>)> = std::iter::once(("‹ 列表".to_string(), None)).chain(chain.iter().rev().map(|at| (self.crew()[*at].name.clone(), Some(*at)))).collect();
        for (name, to) in steps {
            if left > x {
                left += self.words("›", 12.0, false, left, y + 4.0, 12.0, clip, look::FAINT) + 2.0;
            }
            let (k, lw, lh) = self.text.label(&name, 12.0, false, Some((x + w - left - 16.0).clamp(20.0, 160.0)));
            let b = [left, y, lw + 12.0, 24.0];
            if self.over(b) {
                quads.push(Quad::fill(b, look::FILL2, 6.0, clip));
            }
            self.text.push(Src::Label(k), left + 6.0, y + (24.0 - lh) / 2.0, clip, look::DIM);
            self.hit_in(b, clip, Hit::Agents(Do::Back(to)));
            left += b[2] + 2.0;
        }
        y += 32.0;

        let a = &self.crew()[i];
        let (what, color) = self.doing_now(a);
        let (name, state, running, line) = (a.name.clone(), a.mood().to_string(), a.running(), spent(a));
        let rests = a.rest.is_some();
        let (task, reply, inbox) = (a.task.clone(), a.reply.clone(), a.inbox.clone());
        let took = lasted(a.took(self.brain.now()));
        let asks = color == look::AMBER;
        self.draw_state(&state, asks, [x + 4.0, y + 2.0, 16.0, 16.0], clip);
        let room = w - if rests { 148.0 } else if running { 64.0 } else { 28.0 };
        self.words(&name, 15.0, true, x + 28.0, y, room, clip, look::INK);
        if running {
            self.button_in(x + w - 28.0, y - 4.0, "停掉", look::FILL2, look::INK, Hit::Agents(Do::Stop(i)), clip, quads);
        }
        if rests {
            let hit = Hit::Agents(Do::Retry(i));
            let wide = self.button_w("现在再试", hit, look::FILL2);
            self.button_in(x + w - 36.0 - wide, y - 4.0, "现在再试", look::FILL2, look::INK, hit, clip, quads);
        }
        y += 24.0;
        // 一行放不下在两样之间折
        let mut row = String::new();
        for part in line.into_iter().chain([took]) {
            let longer = if row.is_empty() { part.clone() } else { format!("{row} · {part}") };
            if self.text.label(&longer, 12.0, false, None).1 > w - 30.0 && !row.is_empty() {
                self.words(&row, 12.0, false, x + 28.0, y, w - 28.0, clip, look::DIM);
                (row, y) = (part, y + 18.0);
            } else {
                row = longer;
            }
        }
        self.words(&row, 12.0, false, x + 28.0, y, w - 28.0, clip, look::DIM);
        y += 18.0;
        if running {
            self.words(&what, 12.0, false, x + 28.0, y, w - 28.0, clip, if asks { look::AMBER } else { look::SOFT });
            y += 18.0;
        }
        y = self.draw_text("任务", &task, false, look::INK, x, y + 8.0, w, clip, quads);
        for (k, (_, text)) in inbox.iter().enumerate() {
            let r = [x, y, w, 30.0];
            quads.push(Quad::fill(r, look::FILL1, 6.0, clip));
            self.words(&format!("还没看：{text}"), 12.0, false, x + 10.0, y + 7.0, w - 48.0, clip, look::DIM);
            let b = [x + w - 28.0, y + 3.0, 24.0, 24.0];
            self.small_sign(Icon::Undo, "撤回", b, clip, look::SOFT);
            self.hit_in(b, clip, Hit::Agents(Do::Unsay(k)));
            y += 34.0;
        }
        if !running && !reply.trim().is_empty() {
            let (title, color) = match state.as_str() {
                "failed" => ("没做成", look::RED),
                "stopped" => ("停掉了", look::INK),
                _ => ("结论", look::INK),
            };
            y = self.draw_text(title, &reply, true, color, x, y, w, clip, quads);
        }
        let kids = Family::new(self.crew()).of(Some(&self.crew()[i].id)).to_vec();
        if !kids.is_empty() {
            y = self.section(&format!("它派出的（{}）", kids.len()), x, y, clip);
            for k in kids {
                self.draw_node(k, [x, y, w, HIGH], None, clip, quads);
                y += HIGH + GAP;
            }
        }
        let count = self.crew()[i].track.steps.len();
        if count > 0 {
            y = self.section("过程", x, y, clip);
        }
        let shows = shows(&self.crew()[i].track.steps);
        for k in (0..count).rev() {
            y = self.draw_step(i, k, x, y, w, clip, quads);
            y = self.draw_shows(i, k, &shows[k], x + 24.0, y, w - 24.0, clip, quads);
        }
        y
    }

    /// 这一步读到、写出来的，接在它下面。只画、只去读露着的
    #[allow(clippy::too_many_arguments)]
    fn draw_shows(&mut self, i: usize, k: usize, shows: &[usize], x: f32, y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        if shows.is_empty() {
            return y;
        }
        let all: Vec<String> = shows.iter().map(|n| self.crew()[i].track.steps[k].media[*n].clone()).collect();
        let (seats, tall) = seats(&all, w);
        for ((path, n), s) in all.iter().zip(shows).zip(seats) {
            let r = [x + s[0], y + 4.0 + s[1], s[2], s[3]];
            if r[1] + r[3] < clip[1] || r[1] > clip[3] {
                continue;
            }
            self.hit_in(r, clip, Hit::Agents(Do::Media(k, *n)));
            if brain::is_image(path) {
                self.name(&format!("图 {}", crate::places::leaf(path)), crate::bones::clip_rect(r, clip), None);
                self.draw_thumb(path, r, false, clip, quads);
            } else {
                self.name(&self.play_label(path), crate::bones::clip_rect(r, clip), None);
                self.draw_player(path, r, clip, quads);
            }
        }
        y + tall + 12.0
    }

    /// 一段字：先写几行，点「展开全文」都写出来；标题后面能复制
    #[allow(clippy::too_many_arguments)]
    fn draw_text(&mut self, title: &str, text: &str, which: bool, color: u32, x: f32, y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let whole = self.roster.whole[which as usize];
        let mut y = self.section(title, x, y, clip);
        let b = [x + w - 26.0, y - 24.0, 24.0, 22.0];
        self.small_sign(Icon::Copy, &format!("复制{title}"), b, clip, look::DIM);
        self.hit_in(b, clip, Hit::Agents(Do::Copy(which)));
        let head: Vec<String> = if whole { text.lines().map(plain).collect() } else { text.lines().take(40).map(|l| plain(&l.chars().take(600).collect::<String>())).collect() };
        let head = head.join("\n");
        let mut lines: Vec<String> = wrap(&head, 13.0, w - 30.0).into_iter().filter(|l| !l.trim().is_empty()).collect();
        let more = lines.len() > FEW;
        if !whole {
            lines.truncate(FEW);
        }
        let tall = lines.len() as f32 * 20.0 + 16.0 + if more { 24.0 } else { 0.0 };
        quads.push(Quad::fill([x, y, w, tall], look::FILL1, 10.0, clip));
        let mut at = y + 8.0;
        for l in &lines {
            if at + 20.0 > clip[1] && at < clip[3] {
                self.words(l, 13.0, false, x + 12.0, at, w - 20.0, clip, color);
            }
            at += 20.0;
        }
        if more {
            let label = if whole { "收起" } else { "展开全文" };
            let (k, lw, _) = self.text.label(label, 12.0, false, None);
            let b = [x + 6.0, at, lw + 12.0, 22.0];
            let over = self.over(b);
            self.text.push(Src::Label(k), x + 12.0, at + 3.0, clip, if over { look::INK } else { look::ACCENT });
            self.hit_in(b, clip, Hit::Agents(Do::Whole(which)));
        }
        y += tall + 4.0;
        y
    }

    fn draw_step(&mut self, i: usize, k: usize, x: f32, y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let r = [x, y, w, ROW];
        let open = self.roster.steps.contains(&k);
        let s = &self.crew()[i].track.steps[k];
        if y < clip[3] && (y + ROW > clip[1] || open) {
            let busy = s.kind == "tool" && s.ms.is_none();
            let icon = match s.kind {
                "thinking" => Icon::Brain,
                "text" => Icon::Chat,
                _ => brain::icon_of(&s.name),
            };
            let label = if s.kind == "thinking" { format!("思考 {}", s.label) } else if s.kind == "text" { plain(&s.label) } else { s.label.clone() };
            let (ok, ms) = (s.ok, s.ms.unwrap_or(0));
            let full = !s.said.trim().is_empty() || !s.input.is_null();
            if full {
                if self.over(r) && self.mouse.1 > clip[1] && self.mouse.1 < clip[3] {
                    quads.push(Quad::fill(r, look::FILL1, 6.0, clip));
                }
                self.hit_in(r, clip, Hit::Agents(Do::Step(k)));
                self.name("", crate::bones::clip_rect(r, clip), Some(open));
            }
            let mut right = x + w - 8.0;
            if busy {
                self.shapes.spinner([right - 13.0, y + 6.5, 13.0, 13.0], clip, look::DIM);
                right -= 20.0;
            } else if ms >= 1000 {
                right = self.text_right(&lasted(ms), right, y + 4.5, clip, look::FAINT) - 8.0;
            }
            self.text.push(Src::Icon(icon, 14), x + 6.0, y + 6.0, clip, if ok { look::DIM } else { look::RED });
            self.words(&label, 12.5, false, x + 28.0, y + 4.5, right - x - 28.0, clip, if ok { look::SOFT } else { look::RED });
        }
        if !open {
            return y + ROW;
        }
        // 全文：工具和对话里点开看到的一样，说的话去掉 Markdown 的记号
        let s = &self.crew()[i].track.steps[k];
        let tool = Tool { name: s.name.clone(), arguments: s.input.clone(), result: s.said.clone(), ..Tool::default() };
        let mono = s.kind == "tool";
        let (size, high) = if mono { (12.0, 17.0) } else { (12.5, 19.0) };
        let lines: Vec<(String, u32)> = match mono {
            true => brain::opened_lines(&tool).into_iter().flat_map(|(l, c)| wrap(if l.is_empty() { " " } else { &l }, size, w - 48.0).into_iter().map(move |l| (l, c))).collect(),
            false => wrap(&tool.result.lines().map(plain).collect::<Vec<_>>().join("\n"), size, w - 48.0).into_iter().map(|l| (l, look::SOFT)).collect(),
        };
        let tall = lines.len() as f32 * high + 16.0;
        let top = y + ROW + 2.0;
        quads.push(Quad::fill([x + 24.0, top, w - 24.0, tall], look::FILL1, 6.0, clip));
        for (n, (l, color)) in lines.iter().enumerate() {
            let at = top + 8.0 + n as f32 * high;
            if at + high > clip[1] && at < clip[3] {
                if mono {
                    let (key, _, _) = self.text.mono_in(l, size, false);
                    self.text.push(Src::Label(key), x + 34.0, at, [clip[0], clip[1], x + w - 6.0, clip[3]], *color);
                } else {
                    self.words(l, size, false, x + 34.0, at, w - 40.0, clip, *color);
                }
            }
        }
        top + tall + 6.0
    }

    /// 三样看法的标签；返回右边到哪
    pub fn draw_looks(&mut self, mut x: f32, y: f32, right: f32, quads: &mut Vec<Quad>) -> f32 {
        let now = self.panel.look;
        let all = [(Look::List, "列表", "列表"), (Look::Flat, "2D 缩放图", "2D"), (Look::Solid, "3D 总览", "3D")];
        let wide: f32 = all.iter().map(|a| self.text.label(a.1, 13.0, true, None).1 + 22.0).sum();
        let tight = x + wide > right;
        for (to, long, short) in all {
            let on = now == to;
            let (k, lw, lh) = self.text.label(if tight { short } else { long }, 13.0, on, None);
            let r = [x, y, lw + 18.0, 28.0];
            if on || self.over(r) {
                quads.push(Quad::fill(r, if on { look::FILL2 } else { look::FILL1 }, 6.0, NO_CLIP));
            }
            self.text.push(Src::Label(k), x + 9.0, y + (28.0 - lh) / 2.0, NO_CLIP, if on { look::INK } else { look::DIM });
            if tight && short != long {
                self.explain(long, r, NO_CLIP);
            }
            self.hits.push((r, Hit::Agents(Do::See(to))));
            self.picked(r, on);
            x += r[2] + 2.0;
        }
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rec(id: &str, parent: Option<&str>, sec: i64, state: &str) -> Rec {
        Rec { id: id.into(), name: id.into(), parent: parent.map(str::to_string), started: sec * 1000, state: state.into(), ..Default::default() }
    }

    /// 写成一行行好比对
    fn show(all: &[Rec], lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| match l {
                Line::Turn { n, said, count, layers, open, .. } => format!("{}{n} {said} {count}/{layers}", if *open { "▾" } else { "▸" }),
                Line::Node { i, depth, more, last, kids, open } => {
                    let left: String = (1..*depth).map(|k| if more >> k & 1 == 1 { "│" } else { " " }).collect();
                    let own = if *depth == 0 { "" } else if *last { "└" } else { "├" };
                    format!("{left}{own}{}{}", all[*i].name, if *kids > 0 { if *open { " ▾" } else { " ▸" } } else { "" })
                }
            })
            .collect()
    }

    #[test]
    fn newest_turn_first_and_children_under_their_parent() {
        let all = [
            rec("旧", None, 10, "done"),
            rec("甲", None, 105, "done"),
            rec("乙", None, 105, "done"),
            rec("乙一", Some("乙"), 110, "done"),
            rec("乙二", Some("乙"), 112, "done"),
            rec("深", Some("乙二"), 113, "running"),
            rec("后来", None, 120, "done"),
            rec("没了上级", Some("不在了"), 121, "done"),
        ];
        let asks = [(5_000, "头一句".to_string()), (104_900, "第二句".to_string())];
        let none = HashSet::new();
        let got = lay(&all, &asks, &none, &none.iter().map(|_: &i64| String::new()).collect());
        assert_eq!(show(&all, &got), ["▾0 第二句 7/3", "没了上级", "后来", "甲", "乙 ▾", "├乙二 ▾", "│└深", "└乙一", "▸1 头一句 1/1"]);
        // 收起来的不画；收着的旧的一轮点开
        let got = lay(&all, &asks, &HashSet::from([5_000]), &HashSet::from(["乙".to_string()]));
        assert_eq!(show(&all, &got), ["▾0 第二句 7/3", "没了上级", "后来", "甲", "乙 ▸", "▾1 头一句 1/1", "旧"]);
        // 旧的一轮里还有在跑的：平时也展开
        let old = [rec("旧", None, 10, "running"), rec("新", None, 120, "done")];
        assert_eq!(show(&old, &lay(&old, &asks, &HashSet::new(), &HashSet::new())), ["▾0 第二句 1/1", "新", "▾1 头一句 1/1", "旧"]);
        // 一起派的跨了一秒：还是照派的先后
        let batch = |id: &str, sec, slot| Rec { call: "c1".into(), slot, ..rec(id, None, sec, "done") };
        let two = [batch("一", 110, 0), batch("二", 111, 1), rec("三", None, 111, "done")];
        assert_eq!(Family::new(&two).of(None), [2, 0, 1]);
        // 重开时读回来的也是这个先后
        let mut back: Vec<Rec> = two.into_iter().rev().collect();
        crate::timeline::line_up(&mut back);
        assert_eq!(back.iter().map(|r| r.id.as_str()).collect::<String>(), "一二三");
        // 派完又说了几句：不算本轮
        let asks = [asks[0].clone(), asks[1].clone(), (900_000, "第三句".into())];
        assert_eq!(show(&all, &lay(&all, &asks, &HashSet::new(), &HashSet::new()))[0], "▾2 第二句 7/3");
        assert!(lay(&[], &asks, &HashSet::new(), &HashSet::new()).is_empty());
        // 从对话里点过来的认得出在哪一轮
        let (mut at, mut seen) = (None, 0);
        for line in lay(&all, &asks, &HashSet::from([asks[0].0]), &HashSet::new()) {
            match line {
                Line::Turn { at: own, .. } => at = Some(own),
                Line::Node { i, depth: 0, .. } => (seen, _) = (seen + 1, assert_eq!(Some(round(&all, &asks, i)), at)),
                _ => {}
            }
        }
        assert!(seen > 2);
    }

    /// 图几张的排两列，声音、视频一个一行；放过的不再放
    #[test]
    fn seats_what_a_step_shows() {
        let all = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let (at, tall) = seats(&all(&["a.png"]), 400.0);
        assert_eq!((at, tall), (vec![[0.0, 0.0, 240.0, 150.0]], 150.0));
        assert_eq!(seats(&all(&["a.png"]), 160.0).0, [[0.0, 0.0, 160.0, 100.0]]);
        let (at, tall) = seats(&all(&["a.png", "b.png", "c.png", "说.mp3", "d.png", "片.mp4"]), 328.0);
        assert_eq!(at[..5], [[0.0, 0.0, 160.0, 100.0], [168.0, 0.0, 160.0, 100.0], [0.0, 108.0, 160.0, 100.0], [0.0, 216.0, 300.0, 52.0], [0.0, 276.0, 160.0, 100.0]]);
        assert_eq!((at[5][0], at[5][1], at[5][2], tall), (0.0, 384.0, 328.0, 384.0 + at[5][3]));
        // 视频的画面一直是 16 比 9
        assert_eq!(at[5][3] - 58.0, (328.0 - 12.0) * 9.0 / 16.0);
        assert_eq!(seats(&[], 300.0), (vec![], 0.0));
        // 宽得很：图挨着排，声音前后还是各一行
        let at = seats(&all(&["a.png", "b.png", "说.mp3", "d.png"]), 1000.0).0;
        assert_eq!(at.iter().map(|s| (s[0], s[1])).collect::<Vec<_>>(), [(0.0, 0.0), (248.0, 0.0), (0.0, 158.0), (0.0, 218.0)]);

        let mut r = rec("甲", None, 1, "done");
        for (n, media) in [vec!["/w/图.png"], vec![], vec!["/w/图.png", "/w/片.mp4", "/w/片.mp4"]].into_iter().enumerate() {
            let id = n.to_string();
            r.track.push("tool", (&id, "write_file"), 1000, Some(0), "写", true);
            r.track.steps[n].media = all(&media);
        }
        assert_eq!(shows(&r.track.steps), [vec![0], vec![], vec![1]]);
    }

    #[test]
    fn says_the_conclusion_and_what_it_used() {
        assert_eq!(gist("## 查完了\n\n**结论：** 两处都对 `a.rs`\n细节……"), "两处都对 a.rs");
        assert_eq!(["# 标题", "- `a` 是 **甲**", "```rust", "  缩进的", "#标签"].map(plain), ["标题", "· a 是 甲", "", "  缩进的", "标签"]);
        assert_eq!((gist("# 结论\n\n- 能用"), gist("\n- 就一行\n别的"), gist("")), ("能用".into(), "就一行".into(), String::new()));
        let mut r = rec("甲", None, 10, "done");
        assert!(spent(&r).is_empty());
        r.usage = json!({ "model": "org/glm-5", "generatedTokens": 1200, "promptTokens": 30_000, "cachedTokens": 0, "generateTime": 24.0 });
        assert_eq!(spent(&r).join(" · "), format!("glm-5 · 50 t/s · 生成 {} · 输入 {}", brain::tokens(1200), brain::tokens(30_000)));
        r.usage["generateTime"] = json!(0.01);
        assert_eq!(speed(&r.usage), None);
        assert_eq!((lasted(900), lasted(59_900), lasted(65_000)), ("0 秒".into(), "59 秒".into(), "1:05".into()));
    }
}
