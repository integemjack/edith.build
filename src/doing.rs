//! 输入框上面那一条：它现在在干什么——一个立体图标（换了事就变过去）、一句话、这一轮多久了。会话和助手页一样。

use std::time::{Duration, Instant};

use crate::brain::{self, Block};
use crate::gfx::NO_CLIP;
use crate::shapes::{of_tool, Shape, Sign};
use crate::{agents, look, Hit, Quad, State};

const HIGH: f32 = 36.0;
const ICON: f32 = 28.0;
/// 做完了留多久再收
const STAY: Duration = Duration::from_millis(1400);
/// 用过的工具至少说这么久：读个文件几毫秒就完了；助手用完了才报
const TOLD: Duration = Duration::from_millis(1100);

#[derive(Default)]
pub struct Strip {
    /// 哪段会话的（助手页是空的）
    of: Option<String>,
    /// 撑开了多少（0–1），上一帧是什么时候
    open: f32,
    last: Option<Instant>,
    sign: Sign,
    words: String,
    /// 什么时候做完的
    ended: Option<Instant>,
    /// 助手：这一次从什么时候开始想的
    since: Option<Instant>,
    /// 最后用的工具、什么时候看见的（打开时就在的不算）
    used: (String, Option<Instant>),
    /// 助手的：那个工具是哪类、怎么说（用完了状态里就没了）
    last_used: (Shape, String),
}

impl Strip {
    /// 这个工具还该说着吗：头一次看见就从现在算起，刚打开就在的是以前的
    fn told(&mut self, id: &str, of: Option<&str>) -> Option<Instant> {
        if self.used.0 != id {
            self.used = (id.to_string(), (self.of.as_deref() == of).then(Instant::now));
        }
        self.used.1.filter(|at| at.elapsed() < TOLD)
    }
}

/// 在干什么、怎么说、干了几秒
type Doing = (Shape, String, f32);

impl State {
    fn doing(&mut self) -> Option<Doing> {
        if !self.brain.generating() {
            // 它自己说完了，派出去的还没回来
            let Some(began) = self.brain.agents.iter().filter(|a| a.running()).map(|a| a.started).min() else {
                let n = self.brain.kids_busy();
                let stopping = self.brain.stopping();
                return (n > 0).then(|| if stopping { (Shape::Wait, "正在停下…".into(), 0.0) } else { (Shape::Team, format!("{n} 段子会话在干"), 0.0) });
            };
            let (shape, words) = if self.brain.stopping() { (Shape::Wait, "正在停下…".into()) } else { (Shape::Team, self.team_says()) };
            return Some((shape, words, (self.brain.now() - began).max(0) as f32 / 1000.0));
        }
        let stopping = self.brain.stopping();
        let (msgs, from) = self.brain.messages();
        let live = &msgs[from..];
        let began = live.iter().find(|m| m.at > 0).map_or(0, |m| m.at);
        let secs = if began > 0 { (self.brain.now() - began).max(0) as f32 / 1000.0 } else { 0.0 };
        let last = live.last().filter(|m| !m.user).and_then(|m| m.blocks.last());
        let going: Vec<_> = live.iter().flat_map(|m| &m.blocks).filter_map(|b| if let Block::Tool(t) = b { Some(t) } else { None }).filter(|t| t.status == "在跑").collect();
        let used = live.iter().flat_map(|m| &m.blocks).rev().find_map(|b| if let Block::Tool(t) = b { Some(t) } else { None });
        let told = used.and_then(|t| Some((t, self.strip.told(&t.id, self.brain.current())?)));
        let busy = self.brain.agents.iter().any(|a| a.running());
        let mut until = None;
        let (shape, words) = if stopping {
            (Shape::Wait, "正在停下…".into())
        } else if self.brain.asking().is_some() {
            (Shape::Wait, "等你点头".into())
        } else if let Some(q) = self.brain.questioned() {
            if q.secret.is_some() { (Shape::Key, "等你填密钥".into()) } else { (Shape::Wait, "等你回答".into()) }
        } else if let Some(t) = going.last() {
            let shape = of_tool(&t.name);
            let brief = if t.brief.is_empty() { String::new() } else { format!(" {}", t.brief) };
            match shape {
                Shape::Team if busy => (shape, self.team_says()),
                _ if going.len() > 1 => (shape, format!("{}{brief}（一起的还有 {} 件）", brain::tool_title(&t.name), going.len() - 1)),
                _ => (shape, format!("{}{brief}", brain::tool_title(&t.name))),
            }
        } else if let Some((t, at)) = told {
            until = Some(at + TOLD);
            (of_tool(&t.name), format!("{} {}", brain::tool_title(&t.name), t.brief).trim_end().to_string())
        } else if matches!(last, Some(Block::Text(t)) if !t.trim().is_empty()) {
            (Shape::Text, "在写".into())
        } else {
            (Shape::Think, "在想".into())
        };
        if let Some(at) = until {
            self.wake_by(at);
        }
        Some((shape, crate::kin::mentions(&words).0, secs))
    }

    fn team_says(&self) -> String {
        format!("{} 个子智能体在干", self.brain.agents.iter().filter(|a| a.running()).count())
    }

    /// 助手在干什么：说着话的时候在卡片里（aide_card），这里不重复
    fn aide_doing(&mut self) -> Option<Doing> {
        let a = &self.aide;
        if !a.connected() || !a.reacting() || a.talk.is_some() {
            self.strip.since = None;
            return None;
        }
        let secs = self.strip.since.get_or_insert_with(Instant::now).elapsed().as_secs_f32();
        let (using, writing) = (a.using(), a.writing());
        let id = using.as_ref().map_or(self.strip.used.0.clone(), |u| u.0.clone());
        let told = self.strip.told(&id, Some(""));
        if let Some((_, words, shape)) = &using {
            self.strip.last_used = (*shape, words.clone());
        }
        Some(match (using, told) {
            (Some((_, words, shape)), _) => (shape, words, secs),
            (_, Some(at)) => {
                self.wake_by(at + TOLD);
                let (shape, words) = self.strip.last_used.clone();
                (shape, words, secs)
            }
            _ if writing => (Shape::Text, "在写".into(), secs),
            _ => (Shape::Think, "在想".into(), secs),
        })
    }

    /// 这一条现在多高
    pub fn doing_h(&self) -> f32 {
        let x = self.strip.open;
        (HIGH * x * x * (3.0 - 2.0 * x)).round()
    }

    /// 看看在干什么，撑开、收起走一步。每帧摆对话之前一次
    pub fn follow_doing(&mut self, aide: bool) {
        let of = if aide { Some(String::new()) } else { self.brain.current().map(str::to_string) };
        let doing = if aide { self.aide_doing() } else { self.doing() };
        let going = doing.is_some();
        // 停在一句话上才叫做完（出错、停下的不是）
        let fine = going || aide || self.brain.messages().0.last().is_some_and(|m| matches!(m.blocks.last(), Some(Block::Text(t)) if !m.user && !t.trim().is_empty()));
        // 大脑中途没了：派出去的跟着没做完；它自己那一轮要等重新取来才知道，先不说
        let cut = !aide && self.strip.sign.shape == Shape::Team && self.brain.agents.iter().any(|a| a.reply.starts_with("EDITH 中途退出"));
        let known = aide || self.brain.connected();
        let now = Instant::now();
        // 换了一段：直接是那段的样子。新对话发出第一句才有编号，不算换
        if self.strip.of != of {
            if self.strip.of.is_some() {
                let used = std::mem::take(&mut self.strip.used);
                self.strip = Strip { open: if going { 1.0 } else { 0.0 }, used, since: self.strip.since, ..Strip::default() };
            }
            self.strip.of = of;
        }
        let s = &mut self.strip;
        let mut next = None;
        match doing {
            Some((shape, words, secs)) => {
                s.sign = Sign { shape, run: true, bad: false };
                s.words = if secs >= 2.0 { format!("{words}\n{}", agents::fmt_t(secs)) } else { words };
                s.ended = None;
                next = Some(now + Duration::from_secs_f32(1.0 - secs.fract() + 0.01));
            }
            None if s.open > 0.0 && s.ended.is_none() => {
                // 你让它停下的（Wait）不用说
                let told = known && s.sign.shape != Shape::Wait;
                if told {
                    (s.sign.shape, s.words) = if fine && !cut { (Shape::Done, "做完了".into()) } else { (Shape::Fail, "没做完".into()) };
                }
                s.ended = Some(if told { now } else { now.checked_sub(STAY).unwrap_or(now) });
            }
            None => {}
        }
        let stay = s.ended.map(|at| at + STAY).filter(|at| *at > now);
        next = next.or(stay);
        let want = if going || stay.is_some() { 1.0 } else { 0.0 };
        let step = s.last.map_or(0.016, |t| (now - t).as_secs_f32().min(0.05)) / 0.22;
        s.last = Some(now);
        if self.shapes.calm() {
            s.open = want;
        }
        if s.open != want {
            s.open = if s.open < want { (s.open + step).min(want) } else { (s.open - step).max(want) };
            self.window.request_redraw();
        }
        if want == 0.0 && s.open == 0.0 {
            (s.words, s.ended) = (String::new(), None);
        }
        if let Some(at) = next {
            self.wake_by(at);
        }
    }

    /// 画在 y 上面；回来的是它的上沿
    pub fn draw_doing(&mut self, x: f32, y: f32, w: f32, quads: &mut Vec<Quad>) -> f32 {
        let (h, open) = (self.doing_h(), self.strip.open);
        if h <= 0.0 {
            return y;
        }
        let top = y - h;
        // 撑开的时候从下面露出来
        let clip = [x, top, x + w, y];
        self.shapes.put("now", self.strip.sign, [x + 10.0, y - HIGH + (HIGH - ICON) / 2.0, ICON, ICON], NO_CLIP, open);
        let words = self.strip.words.clone();
        let (said, took) = words.split_once('\n').unwrap_or((&words, ""));
        let left = x + 10.0 + ICON + 8.0;
        let lw = self.words(said, 13.0, false, left, y - HIGH + 9.0, w - ICON - 90.0, clip, look::SOFT);
        self.words(took, 12.0, false, left + lw + 10.0, y - HIGH + 10.0, 60.0, clip, look::FAINT);
        // 自己闲着、只有子会话在干：下面没有停下的按钮，在这里一次都停
        if open == 1.0 && !self.at_aide() && !self.brain.moving() && self.brain.kids_busy() > 0 && !self.brain.stopping() {
            self.buttons(x + w - 10.0, y - HIGH + 4.0, &[("都停下", look::FILL2, Hit::StopKids)], clip, quads);
        }
        top
    }

    /// 只有立体图标在动：上一帧摆好的都留着，换个时间再画一遍
    pub fn spin(&mut self) {
        if !std::mem::take(&mut self.spinning) || self.hidden || self.covered {
            return;
        }
        let Some((at, view)) = self.laid else { return };
        let (wgpu::CurrentSurfaceTexture::Success(frame) | wgpu::CurrentSurfaceTexture::Suboptimal(frame)) = self.gpu.surface.get_current_texture() else {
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
        // 正在变的要顺，平时慢慢转的不用；别的窗口在前面时更不用
        let ms = if self.shapes.soft { 80 } else if self.shapes.changing() { 16 } else if self.focused { 42 } else { 100 };
        self.spin_at = self.spinning.then(|| Instant::now() + Duration::from_millis(ms));
    }
}
