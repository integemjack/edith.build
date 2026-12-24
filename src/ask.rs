//! 删会话之前弹出来问一句：盖住整个窗口（设置开着也盖），答了才接着用。

use crate::gfx::{self, NO_CLIP, Quad, rgba};
use crate::text::Src;
use crate::{Hit, State, kin, look, wrap};

const PAD: f32 = 22.0;
/// 名字太长的只写这么多字
const NAME: usize = 60;

/// 写的那几句、有哪几个按钮。kids：下面有几段子会话
fn words(title: &str, kids: usize, busy: bool) -> (String, String, Vec<(&'static str, u32, Hit)>) {
    let name: String = title.chars().take(NAME).collect();
    let more = if title.chars().count() > NAME { "…" } else { "" };
    let mut said = Vec::new();
    if kids > 0 {
        said.push(format!("它下面有 {kids} 段子会话，可以一起删，也可以留着。"));
    }
    if busy {
        said.push("还在干活的会先停下。".into());
    }
    said.push("删掉不能恢复。".into());
    let mut all = vec![("取消", look::FILL3, Hit::Unconfirm)];
    if kids > 0 {
        all.extend([("只删它", look::RED_BG, Hit::Remove(false)), ("一起删", look::RED_BG, Hit::Remove(true))]);
    } else {
        all.push(("删除", look::RED_BG, Hit::Remove(false)));
    }
    (format!("删除「{name}{more}」？"), said.join("\n"), all)
}

impl State {
    /// 前面有弹窗挡着：设置，或者正问着
    pub fn covered(&self) -> bool {
        self.in_sheet() || self.asking.is_some()
    }

    /// 问着的那段在别处删掉了就不问了
    pub fn still_asked(&mut self) -> bool {
        let there = self.asking.as_ref().is_some_and(|id| self.brain.summaries.iter().any(|s| s.id == *id));
        if !there {
            self.asking = None;
        }
        there
    }

    /// 答了：点在别处不算
    pub fn answer_remove(&mut self, hit: Option<Hit>) {
        let kids = match hit {
            Some(Hit::Remove(kids)) => Some(kids),
            Some(Hit::Unconfirm) => None,
            _ => return,
        };
        let (Some(id), Some(kids)) = (self.asking.take(), kids) else { return };
        if self.brain.current().is_some_and(|now| now == id || kids && self.brain.below(now, &id)) {
            self.cancel_edit();
            self.page = None;
        }
        self.brain.remove(&id, kids);
    }

    pub fn draw_ask(&mut self, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let all = &self.brain.summaries;
        let Some(at) = all.iter().position(|s| Some(&s.id) == self.asking.as_ref()) else { return };
        let kids = kin::tree(all, &Default::default(), None).iter().find(|k| k.at == at).map_or(0, |k| k.kids);
        let id = &all[at].id;
        let busy = self.brain.busy(id) || kids > 0 && all.iter().any(|s| self.brain.busy(&s.id) && self.brain.below(&s.id, id));
        let (title, said, buttons) = words(&all[at].title, kids, busy);
        let pw = (w - 40.0).min(380.0);
        let mut lines = Vec::new();
        for (text, size, bold, color) in [(title, 15.0, true, look::INK), (said, 13.0, false, look::SOFT)] {
            // 两截之间空一点
            let gap = if lines.is_empty() { 0.0 } else { 8.0 };
            for (i, l) in wrap(&text, size, pw - PAD * 2.0).iter().enumerate() {
                let (k, _, high) = self.text.label(l, size, bold, None);
                lines.push((k, if i == 0 { gap } else { 0.0 }, high, color));
            }
        }
        let ph = PAD * 2.0 + lines.iter().map(|l| l.1 + l.2).sum::<f32>() + 20.0 + 28.0;
        let (x, y) = (((w - pw) / 2.0).round(), ((h - ph) / 2.0).max(8.0).round());
        self.cover(w, h, [x, y, pw, ph], quads);
        let bg = if self.dark { look::FILL1 } else { look::BG };
        quads.push(Quad::new(x, y, pw, ph, rgba(bg, 1.0), 16.0, NO_CLIP));
        let mut ty = y + PAD;
        for (k, gap, high, color) in lines {
            self.text.push(Src::Label(k), x + PAD, ty + gap, NO_CLIP, color);
            ty += gap + high;
        }
        self.buttons(x + pw - PAD, y + ph - PAD - 28.0, &buttons, NO_CLIP, quads);
    }

    /// 弹窗后面压暗、都点不着；窗口边上一圈淡影、一道边
    pub fn cover(&mut self, w: f32, h: f32, [x, y, pw, ph]: [f32; 4], quads: &mut Vec<Quad>) {
        self.hits.clear();
        self.zones.clear();
        self.lanes_at = None;
        self.hits.push(([0.0, 0.0, w, h], Hit::Sheet));
        quads.push(Quad::new(0.0, 0.0, w, h, rgba(0, if self.dark { 0.5 } else { 0.28 }), 0.0, NO_CLIP));
        for grow in [14.0, 8.0, 3.0] {
            quads.push(Quad::new(x - grow, y - grow + 4.0, pw + grow * 2.0, ph + grow * 2.0, rgba(0, 0.05), 16.0 + grow, NO_CLIP));
        }
        quads.push(gfx::rim([x, y, pw, ph], self.scale(), 16.0, NO_CLIP));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_goes() {
        let labels = |kids, busy| {
            let (title, said, all) = words("甲", kids, busy);
            format!("{title}{said}{}", all.iter().map(|b| b.0).collect::<Vec<_>>().join("/"))
        };
        assert_eq!(labels(0, false), "删除「甲」？删掉不能恢复。取消/删除");
        assert_eq!(labels(2, true), "删除「甲」？它下面有 2 段子会话，可以一起删，也可以留着。\n还在干活的会先停下。\n删掉不能恢复。取消/只删它/一起删");
        // 一起删的那个才带下面的
        assert!(words("甲", 2, false).2.iter().all(|b| (b.0 == "一起删") == (b.2 == Hit::Remove(true))));
        assert_eq!(words(&"长".repeat(80), 0, false).0.chars().filter(|c| *c == '长').count(), NAME);
    }
}
