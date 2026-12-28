//! 最后一条下面那行：它现在在干什么（和 Friday 的状态行一样）——立体的环（换了事自己变过去）、一句话、这一轮多久了。会话和助手页一样。

use std::time::{Duration, Instant};

use crate::brain::Block;
use crate::doc::ROW_TEXT;
use crate::shapes::{of_tool, Shape, Sign};
use crate::usage::Rest;
use crate::{agents, look, Hit, Quad, State};

/// 环多大、这一行多高
const RING: f32 = 24.0;
const HIGH: f32 = 24.0;
/// 底下再留一点：这一行里的按钮比字高，不留就被切掉一条边
const UNDER: f32 = 4.0;
/// 用过的工具至少说这么久：读个文件几毫秒就完了；助手用完了才报
const TOLD: Duration = Duration::from_millis(1100);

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
    /// 这个工具还该说着吗：头一次看见就从现在算起，刚打开就在的是以前的
    fn told(&mut self, id: &str, of: Option<&str>) -> Option<Instant> {
        if self.used.0 != id {
            self.used = (id.to_string(), (self.of.as_deref() == of).then(Instant::now));
        }
        self.used.1.filter(|at| at.elapsed() < TOLD)
    }
}

/// 在干什么、怎么说、干了几秒
#[derive(Clone)]
struct Doing(Shape, String, f32);

const THINKING: &str = "思考中…";
const WORKING: &str = "工具运行中";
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

impl State {
    fn doing(&mut self) -> Option<Doing> {
        let (stopping, away) = (self.brain.stopping(), !self.brain.connected());
        let team = || team(self.brain.hands(), self.brain.team_resting());
        let since = |at: i64| (self.brain.now() - at).max(0) as f32 / 1000.0;
        // 停在那儿等你的：等了多久
        let stuck = self.brain.your_turn().map(|(words, at)| (words, (at > 0).then(|| since(at))));
        if !self.brain.generating() {
            if away {
                return None;
            }
            // 它自己说完了，派出去的、子会话还没完
            let began = self.brain.agents.iter().filter(|a| a.running()).map(|a| since(a.started)).reduce(f32::max);
            let all = self.kids_doing();
            let waits = all.iter().filter(|k| k.1).count();
            let ((shape, words), secs) = match (stuck, began) {
                (Some((words, waited)), _) => ((Shape::Wait, words.into()), waited.or(began).unwrap_or(0.0)),
                (_, Some(secs)) if waits == 0 => (team(), secs),
                _ if all.is_empty() => return None,
                _ => (kids(all.len(), waits), 0.0),
            };
            return Some(if stopping { Doing(Shape::Wait, "正在停止…".into(), 0.0) } else { Doing(shape, words, secs) });
        }
        let (msgs, from) = self.brain.messages();
        let live = &msgs[from..];
        let began = live.iter().find(|m| m.at > 0).map_or(0, |m| m.at);
        let mut secs = if began > 0 { since(began) } else { 0.0 };
        let last = live.last().filter(|m| !m.user).and_then(|m| m.blocks.last());
        let tools = || live.iter().flat_map(|m| &m.blocks).rev().filter_map(|b| if let Block::Tool(t) = b { Some(t) } else { None });
        let told = tools().next().and_then(|t| Some((t, self.strip.told(&t.id, self.brain.current())?)));
        let mut until = None;
        let (shape, words) = if stopping {
            (Shape::Wait, "正在停止…".into())
        } else if let Some((words, waited)) = stuck {
            secs = waited.unwrap_or(secs);
            (Shape::Wait, words.into())
        } else if away {
            return Some(Doing(Shape::Wait, "断开了，那边可能还在干".into(), 0.0));
        } else if let Some(rest) = self.brain.resting() {
            (Shape::Wait, rest.words())
        } else if let Some(t) = tools().find(|t| t.status == "在跑") {
            let shape = of_tool(&t.name);
            (shape, if shape == Shape::Team && self.brain.agents.iter().any(|a| a.running()) { team().1 } else { WORKING.into() })
        } else if let Some((t, at)) = told {
            until = Some(at + TOLD);
            (of_tool(&t.name), WORKING.into())
        } else if matches!(last, Some(Block::Text(t)) if !t.trim().is_empty()) {
            (Shape::Text, WRITING.into())
        } else {
            (Shape::Think, THINKING.into())
        };
        if let Some(at) = until {
            self.wake_by(at);
        }
        Some(Doing(shape, words, secs))
    }

    /// 助手在干什么：说着话的时候在卡片里（aide_card），这里不重复
    fn aide_doing(&mut self) -> Option<Doing> {
        let a = &self.aide;
        if !a.connected() || !a.reacting() || a.talk.is_some() {
            self.strip.since = None;
            // 它自己说完了，派出去的还没交回
            let (all, rests, secs) = a.helpers().filter(|_| a.connected() && a.talk.is_none())?;
            if let Some(waited) = a.begged(secs) {
                return Some(Doing(Shape::Wait, "等你确认".into(), waited));
            }
            let (shape, words) = team(all, rests);
            return Some(Doing(shape, words, secs));
        }
        let secs = self.strip.since.get_or_insert_with(Instant::now).elapsed().as_secs_f32();
        if let Some(waited) = a.begged(secs) {
            return Some(Doing(Shape::Wait, "等你确认".into(), waited));
        }
        if let Some(rest) = a.resting() {
            return Some(Doing(Shape::Wait, rest.words(), secs));
        }
        let (using, writing) = (a.using(), a.writing());
        let id = using.as_ref().map_or(self.strip.used.0.clone(), |u| u.0.clone());
        let told = self.strip.told(&id, Some(""));
        if let Some((_, shape)) = using {
            self.strip.last_used = shape;
        }
        Some(match (using, told) {
            (Some((_, shape)), _) => Doing(shape, WORKING.into(), secs),
            (_, Some(at)) => {
                self.wake_by(at + TOLD);
                Doing(self.strip.last_used, WORKING.into(), secs)
            }
            _ if writing => Doing(Shape::Text, WRITING.into(), secs),
            _ => Doing(Shape::Think, THINKING.into(), secs),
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
        // 说完了、派出去的还没完：最后一条下面那排按钮照样有，再往下一行
        let after = !aide && doing.is_some() && !self.brain.generating();
        self.chat.foot = UNDER + HIGH * if after { 2.0 } else { 1.0 };
        self.strip.now = doing;
    }

    /// 画在最后一条下面。在想的那行露着的时候它自己说着，环放到它前面
    pub fn draw_doing(&mut self, list: [f32; 4], quads: &mut Vec<Quad>) {
        let clip = [list[0], list[1], list[0] + list[2], list[1] + list[3]];
        for r in self.chat.spins.clone() {
            self.shapes.spinner(r, clip, look::DIM);
        }
        let Some(Doing(shape, words, secs)) = self.strip.now.clone() else { return };
        let sign = Sign { shape, run: true, bad: false };
        if let Some(r) = self.chat.ring {
            return self.shapes.put("now", sign, r, clip, 1.0);
        }
        let Some([x, y]) = self.chat.end.filter(|e| e[1] < clip[3]) else { return };
        let y = y + 2.0 + self.chat.foot - HIGH - UNDER;
        // 和上面一行行操作对齐
        self.shapes.put("now", sign, [x + 6.0, y + (HIGH - RING) / 2.0, RING, RING], clip, 1.0);
        let at = x + ROW_TEXT;
        // 派出去的在干：点它看每一个在做什么
        let team = words.contains("个子智能体") && self.crew_known();
        let (person, kid) = (words.contains("等你"), words.ends_with("在等你"));
        let wide = self.text.label(&words, 12.5, false, None).1;
        let r = [x + 6.0, y, at - x - 6.0 + wide + 4.0, HIGH];
        let color = match () {
            _ if (team || kid) && self.over(r) => look::INK,
            _ if person => look::AMBER,
            _ => look::DIM,
        };
        let lw = self.words(&words, 12.5, false, at, y + 3.5, list[2] - 160.0, clip, color);
        if team {
            self.hit_in(r, clip, Hit::Tree);
            self.hint("看它们在做什么", r, clip);
        } else if kid {
            self.hit_in(r, clip, Hit::KidWaits);
            self.hint("去看它等你做什么", r, clip);
        }
        if secs >= 2.0 {
            self.words(&agents::fmt_t(secs), 12.0, false, at + lw + 10.0, y + 4.0, 80.0, clip, look::FAINT);
        }
        self.wake_by(Instant::now() + Duration::from_secs_f32(1.0 - secs.fract() + 0.01));
        // 停在那儿等额度、等网的
        let rests = if self.at_aide() {
            let team = || !self.aide.reacting() && self.aide.helpers().is_some_and(|(_, rests, _)| rests.is_some());
            self.aide.resting().is_some() || team()
        } else {
            (self.brain.resting().is_some() || !self.brain.generating() && self.brain.team_resting().is_some()) && !self.brain.stopping()
        };
        // 自己闲着、只有子会话在干：下面没有停下的按钮，在这里一次都停
        if !self.at_aide() && !self.brain.moving() && !self.kids_doing().is_empty() && !self.brain.stopping() {
            self.buttons(at + lw + 84.0, y - 2.0, &[("都停下", look::FILL2, Hit::StopKids)], clip, quads);
        } else if rests && !person {
            let gone = self.text.label(&agents::fmt_t(secs), 12.0, false, None).1;
            let mut left = at + lw + 10.0 + gone + 12.0;
            self.button_in(left, y - 2.0, "现在再试", look::FILL2, look::INK, Hit::RetryNow, clip, quads);
            // 常常一等几个小时，电脑关了就没人接了
            left += self.button_w("现在再试", Hit::RetryNow, look::FILL2) + 8.0;
            let (label, hit) = ("重启后也接着做", Hit::AfterBoot(false));
            let wide = self.button_w(label, hit, look::FILL2);
            if self.lapses() && left + wide <= clip[2] - 20.0 {
                self.button_in(left, y - 2.0, label, look::FILL2, look::INK, hit, clip, quads);
                self.hint("电脑重启、登录后，它在后台自己起来接着做，没有窗口", [left, y - 2.0, wide, 28.0], clip);
            }
        }
    }

    /// 只有立体图标在动：上一帧摆好的都留着，换个时间再画一遍
    pub fn spin(&mut self) {
        if !std::mem::take(&mut self.spinning) || self.hidden || self.covered {
            return;
        }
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
