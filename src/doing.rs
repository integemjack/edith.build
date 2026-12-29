//! 「正在处理」：对话最下面、卡片再下面，写它现在在干什么——立体的环（换了事自己变过去）、一句话、多久了。会话和助手页一样。
//! 在跑的操作只写在这里，跑完了才进上面的对话：一步的就写在这一行，几步一起的、派出去的子智能体一个一行。

use std::time::{Duration, Instant};

use crate::brain::{self, Block, How, Tool};
use crate::chat::{column, draw_row, row_area};
use crate::doc::{self, Row, ROW_TEXT};
use crate::icon::Icon;
use crate::shapes::{of_tool, Shape, Sign};
use crate::timeline::{spawns, Rec};
use crate::usage::Rest;
use crate::{agents, gfx, look, wrap, Hit, Quad, Src, State};

/// 环多大、一行多高（和对话里的一行一样）
const RING: f32 = 24.0;
pub const HIGH: f32 = 28.0;
/// 用过的工具至少说这么久：读个文件几毫秒就完了；助手用完了才报
const TOLD: Duration = Duration::from_millis(1100);
/// 跑了这么久（秒）才写它是什么：几毫秒就完的写了马上又没了，跟着闪、跟着跳
const LASTS: f32 = 0.4;
/// 最多列几行、点开了最多写几行
const MOST: usize = 6;
const LINES: usize = 10;

#[derive(Default)]
pub struct Strip {
    /// 哪段会话的（助手页是空的）
    of: Option<String>,
    now: Option<Doing>,
    /// 助手：这一次从什么时候开始想的
    since: Option<Instant>,
    /// 最后用的工具、什么时候看见的（打开时就在的不算）
    used: (String, Option<Instant>),
    /// 助手的：那个工具是哪类（用完了状态里就没了）
    last_used: Shape,
}

impl Strip {
    /// 在跑的第几件点开着没有；点了到卡片里看的没有
    pub fn open(&self, n: usize) -> Option<bool> {
        self.now.as_ref()?.steps.get(n).filter(|s| !s.row.leads).map(|s| s.row.open)
    }

    /// 这个工具还该说着吗：头一次看见就从现在算起，刚打开就在的是以前的
    fn told(&mut self, id: &str, of: Option<&str>) -> Option<Instant> {
        if self.used.0 != id {
            self.used = (id.to_string(), (self.of.as_deref() == of).then(Instant::now));
        }
        self.used.1.filter(|at| at.elapsed() < TOLD)
    }
}

/// 在干什么、怎么说、干了几秒；在跑的几件
#[derive(Clone, Default)]
struct Doing {
    shape: Shape,
    /// 空的：就一件，头一行写它
    words: String,
    secs: f32,
    steps: Vec<Step>,
    /// 太多了没列出来的几件
    rest: usize,
}

/// 在跑的一件：那行、什么样子、多久了；点开了的里面写什么（plain：想的，不是等宽的）
#[derive(Clone, Default)]
struct Step {
    row: Row,
    shape: Shape,
    secs: f32,
    more: Vec<(String, u32)>,
    plain: bool,
}

impl Step {
    fn of(t: &Tool, how: &How, shape: Shape, secs: f32) -> Step {
        let row = brain::row(t, how);
        // 提到会话的只写名字，编号不写
        let row = Row { text: crate::kin::mentions(&row.text).0, ..row };
        let more = if row.open { brain::opened_lines(t) } else { Vec::new() };
        let shape = if row.state == doc::State::Going { shape } else { Shape::Wait };
        // 排着队的写在说明里了
        let state = if row.state == doc::State::Queued { doc::State::Going } else { row.state };
        Step { row: Row { state, ..row }, shape, secs, more, plain: false }.timed()
    }

    /// 正在想的（完整显示时才有）：旁边是最新的一行，点开看最后几行
    fn thought(key: String, text: &str, open: bool, secs: f32) -> Step {
        let newest = text.lines().rev().map(str::trim).find(|l| !l.is_empty()).filter(|_| !open).unwrap_or("");
        let row = Row { key, icon: Icon::Brain, title: THINKING.into(), text: newest.chars().take(200).collect(), state: doc::State::Going, open, ..Row::default() };
        let mut more: Vec<_> = text.trim().lines().rev().take(if open { LINES } else { 0 }).map(|l| (l.to_string(), look::DIM)).collect();
        more.reverse();
        Step { row, shape: Shape::Think, secs, more, plain: true }.timed()
    }

    fn timed(mut self) -> Step {
        if self.secs >= 2.0 {
            self.row.count = agents::fmt_t(self.secs);
        }
        self
    }

    /// 点开了的那些折成 w 宽的几行，太多的只留几行：想的留最后的，别的留开头的
    fn fit(&mut self, w: f32) {
        if self.more.is_empty() {
            return;
        }
        let all = self.more.len();
        self.more.truncate(LINES);
        let short = |l: &str| if l.is_empty() { " ".to_string() } else { l.chars().take(1000).collect() };
        let mut lines: Vec<(String, u32)> = self.more.iter().flat_map(|(l, c)| wrap(&short(l), 12.0, w).into_iter().map(|l| (l, *c))).collect();
        if self.plain {
            lines.drain(..lines.len().saturating_sub(LINES));
        } else if all > LINES || lines.len() > LINES {
            lines.truncate(LINES);
            lines.push((if all > LINES { format!("……还有 {} 行", all - LINES) } else { "……".into() }, look::FAINT));
        }
        self.more = lines;
    }

    fn high(&self) -> f32 {
        HIGH + if self.more.is_empty() { 0.0 } else { self.more.len() as f32 * LINE + 2.0 * PAD + 4.0 }
    }
}

/// 点开了的里面：一行多高、离框多远
const LINE: f32 = 18.0;
const PAD: f32 = 8.0;

impl Doing {
    fn new((shape, words): (Shape, String), secs: f32) -> Doing {
        Doing { shape, words, secs, ..Doing::default() }
    }

    /// 就这一件：头一行写它
    fn just(steps: Vec<Step>) -> Doing {
        Doing { shape: steps[0].shape, steps, ..Doing::default() }
    }

    /// 加上派出去的几个。只等着其中一个的，那一行就够了
    fn with(mut self, out: Vec<Step>) -> Doing {
        if out.len() == 1 && self.words == team(1, None).1 {
            self.words.clear();
        }
        self.steps.extend(out);
        self
    }

    /// 摆在 w 宽里：太多的收掉，点开了的折行
    fn fit(&mut self, w: f32) {
        self.rest = self.steps.len().saturating_sub(MOST);
        self.steps.truncate(MOST);
        self.steps.iter_mut().for_each(|s| s.fit(w - 2.0 * doc::BOX));
    }

    fn high(&self) -> f32 {
        let lines = !self.words.is_empty() as usize + (self.rest > 0) as usize;
        lines as f32 * HIGH + self.steps.iter().map(Step::high).sum::<f32>()
    }
}

const THINKING: &str = "思考中…";
const WORKING: &str = "正在处理";
const WRITING: &str = "写回答";

/// 派出去的几个还没交回，里面停在那儿的几个、等什么
pub fn team(all: usize, rests: Option<(usize, Rest)>) -> (Shape, String) {
    match rests {
        Some((n, rest)) if n >= all => (Shape::Wait, format!("{n} 个子智能体{}", rest.team())),
        Some((n, rest)) => (Shape::Team, format!("{} 个子智能体在干，{n} 个{}", all - n, rest.team().split('，').next().unwrap_or(""))),
        None => (Shape::Team, format!("{all} 个子智能体在干")),
    }
}

/// 几段子会话在干，其中几段在等你
fn kids(all: usize, waits: usize) -> (Shape, String) {
    match waits {
        0 => (Shape::Team, format!("{all} 段子会话在干")),
        n if n == all => (Shape::Wait, format!("{n} 段子会话在等你")),
        n => (Shape::Team, format!("{} 段子会话在干，{n} 段在等你", all - n)),
    }
}

#[cfg(test)]
#[test]
fn says_which_kids_wait_for_you() {
    assert_eq!(kids(2, 0), (Shape::Team, "2 段子会话在干".into()));
    assert_eq!(kids(1, 1), (Shape::Wait, "1 段子会话在等你".into()));
    assert_eq!(kids(3, 1), (Shape::Team, "2 段子会话在干，1 段在等你".into()));
}

/// 自己在跑的几步怎么写：一步的就是头一行；几步的头一行写几步，下面一行一个。刚起的先不写是什么
fn several(own: Vec<Step>, secs: f32) -> Doing {
    let (n, shape) = (own.len(), own[own.len() - 1].shape);
    let steps = lasting(own);
    match n {
        1 if steps.len() == 1 => Doing::just(steps),
        1 => Doing::new((shape, WORKING.into()), secs),
        _ => Doing { steps, ..Doing::new((shape, format!("{WORKING} {n} 步")), secs) },
    }
}

fn lasting(own: Vec<Step>) -> Vec<Step> {
    own.into_iter().filter(|s| s.secs >= LASTS).collect()
}

impl State {
    /// 派出去还没交回的，一个一行：它这会儿在做什么；要做的那件等你点头的，卡片里写着
    fn out(&self) -> Vec<Step> {
        let how = How { open: &self.open, full: !self.at_aide() && self.kept.borrow().full(), asks: Vec::new() };
        let now = self.brain.now();
        let step = |r: &Rec| {
            let row = r.row();
            let (status, brief) = if self.asking_for(r).is_some() { ("等你确认", String::new()) } else { (row.status, self.doing_now(r).0) };
            Step::of(&Tool { status, brief, ..row }, &how, r.track.shape(), r.took(now) as f32 / 1000.0)
        };
        self.crew().iter().filter(|r| r.running() && !r.nested()).map(step).collect()
    }

    /// 自己在跑的几步：等你点头、回答的在卡片里，不算
    fn own(&self, out: bool) -> Vec<Step> {
        let how = How { open: &self.open, full: self.kept.borrow().full(), asks: self.brain.asks() };
        let now = self.brain.now();
        let (msgs, from) = self.brain.messages();
        let tools = msgs[from..].iter().flat_map(|m| &m.blocks).filter_map(|b| if let Block::Tool(t) = b { Some(t) } else { None });
        // 派活的那步：派出去的已经一个一行了
        let own = tools.filter(|t| brain::going(t, &how) && !how.asks.iter().any(|a| a.0 == t.id) && !(out && spawns(&t.name)));
        own.map(|t| {
            let secs = self.brain.running_since(&t.id).map_or(LASTS, |at| (now - at).max(0) as f32 / 1000.0);
            Step::of(t, &how, of_tool(&t.name), secs)
        })
        .collect()
    }

    fn doing(&mut self) -> Option<Doing> {
        let out = self.out();
        let own = self.own(!out.is_empty());
        let doing = self.says_now(&own, !out.is_empty())?;
        if own.iter().any(|s| s.secs < LASTS) {
            self.wake_by(Instant::now() + Duration::from_secs_f32(LASTS));
        }
        Some(doing.with(out))
    }

    fn says_now(&mut self, own: &[Step], out: bool) -> Option<Doing> {
        let (stopping, away) = (self.brain.stopping(), !self.brain.connected());
        let team = || team(self.brain.hands(), self.brain.team_resting());
        let since = |at: i64| (self.brain.now() - at).max(0) as f32 / 1000.0;
        let gone = || (Shape::Wait, "断开了，那边可能还在干".to_string());
        // 停在那儿等你的：等了多久
        let stuck = self.brain.your_turn().map(|(words, at)| (words, (at > 0).then(|| since(at))));
        if !self.brain.generating() {
            if away {
                return out.then(|| Doing::new(gone(), 0.0));
            }
            // 它自己说完了，派出去的、子会话还没完
            let began = self.brain.agents.iter().filter(|a| a.running()).map(|a| since(a.started)).reduce(f32::max);
            let all = self.kids_doing();
            let waits = all.iter().filter(|k| k.1).count();
            let (says, secs) = match (stuck, began) {
                (Some((words, waited)), _) => ((Shape::Wait, words.into()), waited.or(began).unwrap_or(0.0)),
                (_, Some(secs)) if waits == 0 => (team(), secs),
                _ if all.is_empty() => return None,
                _ => (kids(all.len(), waits), 0.0),
            };
            return Some(if stopping { Doing::new((Shape::Wait, "正在停止…".into()), 0.0) } else { Doing::new(says, secs) });
        }
        let (msgs, from) = self.brain.messages();
        let live = &msgs[from..];
        let began = live.iter().find(|m| m.at > 0).map_or(0, |m| m.at);
        let secs = if began > 0 { since(began) } else { 0.0 };
        let still = |says: (Shape, String), secs: f32| Some(Doing { steps: lasting(own.to_vec()), ..Doing::new(says, secs) });
        if stopping {
            return still((Shape::Wait, "正在停止…".into()), secs);
        } else if let Some((words, waited)) = stuck {
            return still((Shape::Wait, words.into()), waited.unwrap_or(secs));
        } else if away {
            return still(gone(), 0.0);
        } else if let Some(rest) = self.brain.resting() {
            return still((Shape::Wait, rest.words()), secs);
        } else if !own.is_empty() {
            return Some(several(own.to_vec(), secs));
        }
        let tools = || live.iter().flat_map(|m| &m.blocks).rev().filter_map(|b| if let Block::Tool(t) = b { Some(t) } else { None });
        // 派出去的它在等着
        if out && tools().any(|t| t.status == "在跑" && spawns(&t.name)) {
            return Some(Doing::new(team(), secs));
        }
        if let Some((t, at)) = tools().next().and_then(|t| Some((t, self.strip.told(&t.key(), self.brain.current())?))) {
            let says = (of_tool(&t.name), WORKING.into());
            self.wake_by(at + TOLD);
            return Some(Doing::new(says, secs));
        }
        let last = live.last().filter(|m| !m.user);
        if let Some(m) = last
            && let Some(n) = brain::thinking(m).filter(|_| self.kept.borrow().full())
            && let Block::Think(t) = &m.blocks[n]
        {
            let key = brain::thought_key(m, n);
            let open = self.open.contains(&key);
            return Some(Doing::just(vec![Step::thought(key, t, open, secs)]));
        }
        let writes = matches!(last.and_then(|m| m.blocks.last()), Some(Block::Text(t)) if !t.trim().is_empty());
        Some(Doing::new(if writes { (Shape::Text, WRITING.into()) } else { (Shape::Think, THINKING.into()) }, secs))
    }

    /// 助手在干什么：说着话的时候在卡片里（aide_card），这里不重复；派出去还没交回的照样一个一行
    fn aide_doing(&mut self) -> Option<Doing> {
        let out = self.out();
        match self.aide_says() {
            None if out.is_empty() => None,
            says => Some(says.unwrap_or_else(|| Doing::new(team(out.len(), None), 0.0)).with(out)),
        }
    }

    fn aide_says(&mut self) -> Option<Doing> {
        let a = &self.aide;
        let wait = |words: String, secs: f32| Some(Doing::new((Shape::Wait, words), secs));
        if !a.connected() || !a.reacting() || a.talk.is_some() {
            self.strip.since = None;
            // 它自己说完了，派出去的还没交回
            let (all, rests, secs) = a.helpers().filter(|_| a.connected() && a.talk.is_none())?;
            if let Some(waited) = a.begged(secs) {
                return wait("等你确认".into(), waited);
            }
            return Some(Doing::new(team(all, rests), secs));
        }
        let secs = self.strip.since.get_or_insert_with(Instant::now).elapsed().as_secs_f32();
        if let Some(waited) = a.begged(secs) {
            return wait("等你确认".into(), waited);
        }
        if let Some(rest) = a.resting() {
            return wait(rest.words(), secs);
        }
        let (using, writing) = (a.using(), a.writing());
        let id = using.as_ref().map_or(self.strip.used.0.clone(), |t| t.id.clone());
        let told = self.strip.told(&id, Some(""));
        if let Some(t) = using {
            self.strip.last_used = of_tool(&t.name);
            let how = How { open: &self.open, full: false, asks: Vec::new() };
            // 给了它什么要等用完了才知道，没有可点开的
            let mut step = Step::of(&t, &how, self.strip.last_used, self.strip.used.1.map_or(secs, |at| at.elapsed().as_secs_f32()));
            step.row.key.clear();
            if step.secs < LASTS {
                self.wake_by(Instant::now() + Duration::from_secs_f32(LASTS));
            }
            return Some(several(vec![step], secs));
        }
        Some(match told {
            Some(at) => {
                self.wake_by(at + TOLD);
                Doing::new((self.strip.last_used, WORKING.into()), secs)
            }
            _ if writing => Doing::new((Shape::Text, WRITING.into()), secs),
            _ => Doing::new((Shape::Think, THINKING.into()), secs),
        })
    }

    /// 在干的几段子会话：编号、是不是在等你。从卡片开出去的不算，卡片自己写着
    pub fn kids_doing(&self) -> Vec<(&str, bool)> {
        let carded = self.sent_out();
        self.brain.kids_at_work().filter(|s| !carded.iter().any(|kid| kid.id == s.id)).map(|s| (s.id.as_str(), self.asked_by(s).is_some())).collect()
    }

    /// 看看在干什么。每帧摆对话之前一次
    pub fn follow_doing(&mut self, aide: bool) {
        let of = if aide { Some(String::new()) } else { self.brain.current().map(str::to_string) };
        let doing = if aide { self.aide_doing() } else { self.doing() };
        self.strip.of = of;
        // 说完了的最后一条下面有一排按钮；正在干的没有
        self.chat.foot = if aide || self.brain.generating() { 0.0 } else { HIGH };
        self.strip.now = doing;
    }

    /// 排版前：在 w 宽里占多高。助手页没在干什么也留着一行，不然一开始想就往上跳
    pub fn seat_doing(&mut self, w: f32) -> f32 {
        let Some(now) = &mut self.strip.now else { return if self.at_aide() { HIGH } else { 0.0 } };
        now.fit(w);
        now.high()
    }

    /// 点了在跑的第几件：派出去的到卡片里看，别的在原地展开、收起
    pub fn open_going(&mut self, n: usize) {
        let Some(key) = self.strip.now.as_ref().and_then(|now| Some(now.steps.get(n)?.row.key.clone())) else { return };
        if !self.visit_crew(&key) && !self.open.remove(&key) {
            self.open.insert(key);
        }
    }

    /// 画在卡片下面
    pub fn draw_doing(&mut self, list: [f32; 4], quads: &mut Vec<Quad>) {
        let clip = [list[0], list[1], list[0] + list[2], list[1] + list[3]];
        let Some(now) = self.strip.now.clone() else { return };
        let Some([x, y]) = self.chat.end.map(|[x, y]| [x, y + self.chat.foot + self.chat.cards]).filter(|e| e[1] < clip[3]) else { return };
        let (w, mut y) = (column(list)[1], y);
        if !now.words.is_empty() {
            self.draw_says(&now, [x, y, w], clip, quads);
            y += HIGH;
        }
        for (n, step) in now.steps.iter().enumerate() {
            // 就一件的那个环一直是它，换了事自己变过去
            let key = if n == 0 && now.words.is_empty() { "now".into() } else { format!("now:{}", step.row.key) };
            self.draw_going(n, &key, step, [x, y, w], clip, quads);
            y += step.high();
        }
        if now.rest > 0 {
            let words = format!("还有 {} 个", now.rest);
            let r = [x - 6.0, y, ROW_TEXT + self.text.label(&words, 12.5, false, None).1 + 12.0, HIGH];
            let color = if self.over(r) { look::INK } else { look::DIM };
            self.words(&words, 12.5, false, x + ROW_TEXT, y + 5.5, w, clip, color);
            self.hit_in(r, clip, Hit::Tree);
        }
        self.wake_by(Instant::now() + Duration::from_secs_f32(1.0 - now.secs.max(now.steps.first().map_or(0.0, |s| s.secs)).fract() + 0.01));
    }

    fn draw_going(&mut self, n: usize, key: &str, step: &Step, [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) {
        let row = &step.row;
        let (title, name, lh) = self.text.label(&row.title, 13.0, true, Some(w * 0.6));
        let gap = if row.text.is_empty() { 0.0 } else { 8.0 };
        let room = (w - ROW_TEXT - row.tail() - name - gap).max(0.0);
        let (text, wide, _) = self.text.label(&row.text, 13.0, false, Some(room));
        let words = name + gap + wide.min(room);
        let at = [x, y, words, HIGH];
        draw_row(row, false, at, clip, self.chat.mouse, &mut self.text, quads);
        self.shapes.put(key, Sign { shape: step.shape, run: true, bad: false }, [x - 4.0, y + (HIGH - RING) / 2.0, RING, RING], clip, 1.0);
        self.text.push(Src::Label(title), x + ROW_TEXT, y + (HIGH - lh) / 2.0, clip, look::SOFT);
        self.text.push(Src::Label(text), x + ROW_TEXT + name + gap, y + (HIGH - lh) / 2.0, clip, look::DIM);
        if !row.key.is_empty() {
            let r = row_area(row, at);
            self.name(&row.says(), r, None);
            self.hit_in(r, clip, Hit::Going(n));
        }
        if !step.more.is_empty() {
            let top = y + HIGH + 2.0;
            quads.push(gfx::ring([x, top, w, step.high() - HIGH - 4.0], self.scale(), 10.0, clip));
            for (i, (l, color)) in step.more.iter().enumerate() {
                let y = top + PAD + i as f32 * LINE;
                let (k, ..) = if step.plain { self.text.label(l, 12.0, false, None) } else { self.text.mono_in(l, 12.0, false) };
                self.text.push(Src::Label(k), x + doc::BOX, y, clip, *color);
            }
        }
    }

    /// 头一行：环、一句话、多久了，停在那儿的再放几个按钮
    fn draw_says(&mut self, now: &Doing, [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) {
        let (words, secs) = (&now.words, now.secs);
        self.shapes.put("now", Sign { shape: now.shape, run: true, bad: false }, [x - 4.0, y + (HIGH - RING) / 2.0, RING, RING], clip, 1.0);
        let at = x + ROW_TEXT;
        // 派出去的在干：点它看每一个在做什么
        let team = words.contains("个子智能体") && self.crew_known();
        let (person, kid) = (words.contains("等你"), words.ends_with("在等你"));
        let wide = self.text.label(words, 12.5, false, None).1;
        let r = [x - 6.0, y, ROW_TEXT + wide + 12.0, HIGH];
        let color = match () {
            _ if (team || kid) && self.over(r) => look::INK,
            _ if person => look::AMBER,
            _ => look::DIM,
        };
        let lw = self.words(words, 12.5, false, at, y + 5.5, w - 160.0, clip, color);
        if team {
            self.hit_in(r, clip, Hit::Tree);
            self.hint("看它们在做什么", r, clip);
        } else if kid {
            self.hit_in(r, clip, Hit::KidWaits);
            self.hint("去看它等你做什么", r, clip);
        }
        if secs >= 2.0 {
            self.words(&agents::fmt_t(secs), 12.0, false, at + lw + 10.0, y + 6.0, 80.0, clip, look::FAINT);
        }
        // 停在那儿等额度、等网的
        let rests = if self.at_aide() {
            let team = || !self.aide.reacting() && self.aide.helpers().is_some_and(|(_, rests, _)| rests.is_some());
            self.aide.resting().is_some() || team()
        } else {
            (self.brain.resting().is_some() || !self.brain.generating() && self.brain.team_resting().is_some()) && !self.brain.stopping()
        };
        // 自己闲着、只有子会话在干：下面没有停下的按钮，在这里一次都停
        if !self.at_aide() && !self.brain.moving() && !self.kids_doing().is_empty() && !self.brain.stopping() {
            self.buttons(at + lw + 84.0, y, &[("都停下", look::FILL2, Hit::StopKids)], clip, quads);
        } else if rests && !person {
            let gone = self.text.label(&agents::fmt_t(secs), 12.0, false, None).1;
            let mut left = at + lw + 10.0 + gone + 12.0;
            self.button_in(left, y, "现在再试", look::FILL2, look::INK, Hit::RetryNow, clip, quads);
            // 常常一等几个小时，电脑关了就没人接了
            left += self.button_w("现在再试", Hit::RetryNow, look::FILL2) + 8.0;
            let (label, hit) = ("重启后也接着做", Hit::AfterBoot(false));
            let wide = self.button_w(label, hit, look::FILL2);
            if self.lapses() && left + wide <= clip[2] - 20.0 {
                self.button_in(left, y, label, look::FILL2, look::INK, hit, clip, quads);
                self.hint("电脑重启、登录后，它在后台自己起来接着做，没有窗口", [left, y, wide, 28.0], clip);
            }
        }
    }

    /// 只有立体图标在动：上一帧摆好的都留着，换个时间再画一遍
    pub fn spin(&mut self) {
        if std::mem::take(&mut self.spinning) && !self.hidden && !self.covered {
            self.on_gpu(State::spin_once);
        }
    }

    fn spin_once(&mut self) {
        let Some((at, view)) = self.laid else { return };
        let (wgpu::CurrentSurfaceTexture::Success(frame) | wgpu::CurrentSurfaceTexture::Suboptimal(frame)) = self.gpu.frame() else {
            return self.window.request_redraw();
        };
        self.shapes.tick(&self.gpu.queue);
        self.paint(&frame.texture, at, view);
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        if self.shapes.due() {
            self.window.request_redraw();
        }
        self.keep_spinning();
    }

    pub fn keep_spinning(&mut self) {
        self.spinning = self.shapes.moving();
        self.spin_at = self.spinning.then(|| Instant::now() + self.shapes.pace(self.focused));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn tool(id: &str, name: &str, brief: &str, status: &'static str) -> Tool {
        Tool { id: id.into(), name: name.into(), brief: brief.into(), status, ..Tool::default() }
    }

    fn step(id: &str, name: &str, status: &'static str, secs: f32) -> Step {
        let none = HashSet::new();
        Step::of(&tool(id, name, "x", status), &How { open: &none, full: false, asks: Vec::new() }, of_tool(name), secs)
    }

    #[test]
    fn one_step_is_the_head_line_and_several_have_their_own() {
        // 一步：头一行就是它，跑多久写在它后面
        let one = several(vec![step("a", "run_shell", "在跑", 3.0)], 9.0);
        assert_eq!((one.words.as_str(), one.shape, one.steps.len(), one.steps[0].row.count.as_str(), one.high()), ("", Shape::Run, 1, "0:03", HIGH));
        // 刚起的先不说是什么
        let new = several(vec![step("a", "run_shell", "在跑", 0.1)], 9.0);
        assert_eq!((new.words.as_str(), new.shape, new.steps.len(), new.high()), (WORKING, Shape::Run, 0, HIGH));
        // 几步：头一行说几步，样子跟最后一步；刚起的先不列，免得几毫秒就完的列了又没了
        let own = [("a", "read_file", 0.1), ("b", "run_shell", 0.5), ("c", "web_search", 5.0)].map(|(id, name, secs)| step(id, name, "在跑", secs));
        let many = several(own.to_vec(), 9.0);
        assert_eq!((many.words.as_str(), many.shape, many.secs), ("正在处理 3 步", of_tool("web_search"), 9.0));
        assert_eq!(many.steps.iter().map(|s| (s.row.key.as_str(), s.row.count.as_str())).collect::<Vec<_>>(), [("b", ""), ("c", "0:05")]);
        assert_eq!(many.high(), 3.0 * HIGH);
    }

    #[test]
    fn the_ones_sent_out_are_listed_below() {
        let out = |n: usize| (0..n).map(|i| step(&format!("agent:{i}"), "子智能体", "在跑", 1.0)).collect::<Vec<_>>();
        let waits = || Doing::new(team(1, None), 4.0);
        // 只等着一个：那一行就够了
        assert_eq!((waits().with(out(1)).words.as_str(), waits().with(out(1)).steps.len()), ("", 1));
        // 几个的、自己还在想的，头一行照样写
        assert_eq!(Doing::new(team(2, None), 4.0).with(out(2)).words, "2 个子智能体在干");
        assert_eq!(Doing::new((Shape::Think, THINKING.into()), 4.0).with(out(1)).words, THINKING);
        // 太多的只列几个，说还有几个
        let mut many = Doing::new(team(9, None), 4.0).with(out(9));
        many.fit(400.0);
        assert_eq!((many.steps.len(), many.rest, many.high()), (MOST, 3, (MOST + 2) as f32 * HIGH));
        // 等着的图标是等的样子；等你点头的写着
        assert_eq!([step("a", "x", "等着", 0.0), step("a", "x", "等你确认", 0.0)].map(|s| (s.shape, s.row.state)), [(Shape::Wait, doc::State::Going), (Shape::Wait, doc::State::Asks("待确认"))]);
    }

    #[test]
    fn an_opened_step_keeps_a_few_lines() {
        let open = HashSet::from(["a".to_string()]);
        let how = How { open: &open, full: false, asks: Vec::new() };
        let long = (0..30).map(|i| format!("第 {i} 行")).collect::<Vec<_>>().join("\n");
        let mut s = Step::of(&Tool { result: long.clone(), ..tool("a", "run_shell", "x", "在跑") }, &how, Shape::Run, 0.0);
        assert!(s.row.open && s.high() > HIGH);
        s.fit(400.0);
        // 写出来的留开头，说还有几行
        assert_eq!((s.more.len(), s.more[LINES].0.starts_with("……还有 ")), (LINES + 1, true));
        assert_eq!(s.high(), HIGH + (LINES + 1) as f32 * LINE + 2.0 * PAD + 4.0);
        // 想的留最后的；收着时旁边是最新的一行
        let mut t = Step::thought("t".into(), &long, true, 0.0);
        t.fit(400.0);
        assert_eq!((t.more.len(), t.more[LINES - 1].0.as_str(), t.row.text.as_str()), (LINES, "第 29 行", ""));
        assert_eq!(Step::thought("t".into(), &long, false, 0.0).row.text, "第 29 行");
        // 一行很长的折开，也只留这么多
        let mut wide = Step::thought("t".into(), &"很长的一行".repeat(300), true, 0.0);
        wide.fit(100.0);
        assert_eq!(wide.more.len(), LINES);
    }
}
