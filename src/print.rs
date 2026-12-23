//! 声纹（设置 › 助手 › 语音下面）：把三句话各念一遍，登记你的声音；和助手说话时旁边的人说的不当成你说的。
//! 听写、算声纹都在大脑那台（edith-friday 接本地语音），这边只管麦克风和画。

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::voice::{HEARD, Talk};
use crate::{Hit, State, look};

/// 念哪三句（同 Friday）
const LINES: [&str; 3] = [
    "今天天气不错，我想出去走一走，顺便买点水果回来。",
    "帮我看一下各个会话现在怎么样了，有问题马上告诉我。",
    "明天上午十点提醒我开会，记得把昨天的进度整理一下。",
];
/// 等着再点一下确认的是「删掉」
const DROP: usize = 9000;

/// 正在登记的这一回
#[derive(Default)]
pub struct Enroll {
    talk: Option<Talk>,
    told: Option<Receiver<String>>,
    /// 麦克风现在多响（0～1 的 f32）
    level: Arc<AtomicU32>,
    count: usize,
    short: bool,
    /// 那头的本地语音跑起来了
    ready: bool,
    heard: String,
    /// 完了：成了，或者为什么没成
    over: Option<Result<(), String>>,
}

impl Enroll {
    fn hear(&mut self, v: &Value) {
        self.count = v["count"].as_u64().map_or(self.count, |n| n as usize);
        self.short = v["short"] == true;
        self.ready |= v["ready"] == true;
        if let Some(text) = v["text"].as_str() {
            self.heard = text.to_string();
        }
        if v["active"] == false {
            (self.talk, self.told) = (None, None);
            self.over = Some(match v["error"].as_str().unwrap_or("") {
                "" if self.count >= LINES.len() => Ok(()),
                "" => Err("没登记完就断了".into()),
                why => Err(why.to_string()),
            });
        }
    }

    /// 现在怎么样、要不要紧
    fn told(&self) -> (String, u32) {
        match &self.over {
            Some(Ok(())) => ("登记好了".into(), look::GREEN),
            Some(Err(why)) => (why.clone(), look::RED),
            None if !self.ready => ("正在打开那台的本地语音，头一回要等一会儿…".into(), look::DIM),
            None if self.short => ("这句太短，没算。整句念完再停".into(), look::AMBER),
            None => (format!("念第 {} 句", self.count + 1), look::DIM),
        }
    }
}

impl State {
    /// 点了这几样；归这里管的回 true
    pub fn press_print(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::PrintStart => {
                if self.aide.on_call() || self.dictation.is_some() {
                    self.say("正在用麦克风，停了再登记".into());
                    return true;
                }
                self.stop_enroll();
                self.unconfirm();
                if !matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Print)) {
                    self.sheet(Page::new(Kind::Print));
                }
                let mut e = Enroll::default();
                self.aide.ask("voice.dictate", json!({ "sampleRate": HEARD, "enroll": true }), Ask::Enroll);
                let (talk, told) = crate::dictate::listen(self.aide.sender(), self.proxy.clone(), {
                    let level = e.level.clone();
                    move |loud| level.store(loud.to_bits(), Relaxed)
                });
                (e.talk, e.told) = (talk, Some(told));
                self.aide.enroll = Some(e);
            }
            Hit::PrintDo(what) => {
                self.unconfirm();
                self.aide.ask("voice.print", json!({ "do": what }), Ask::Print);
            }
            _ => return false,
        }
        true
    }

    fn stop_enroll(&mut self) {
        if self.aide.enroll.take().is_some_and(|e| e.over.is_none()) {
            self.aide.ask("voice.dictateStop", json!({ "cancel": true }), Ask::Dictate);
        }
    }

    pub fn follow_print(&mut self) {
        let news = std::mem::take(&mut self.aide.enrolled);
        let page = self.page.as_ref().map(|p| &p.kind);
        // 问一次登记过没有；装上本地语音之后再问
        if matches!(page, Some(Kind::AideSettings)) && self.aide.connected() && self.aide.has_speech() && !self.aide.printed {
            self.aide.printed = true;
            self.aide.ask("voice.print", json!({}), Ask::Print);
        }
        let here = matches!(page, Some(Kind::Print));
        let Some(e) = &mut self.aide.enroll else { return };
        // 从那页走开就不登记了
        if !here {
            return self.stop_enroll();
        }
        news.iter().for_each(|v| e.hear(v));
        if let Some(why) = e.told.as_ref().and_then(|t| t.try_recv().ok()) {
            e.hear(&json!({ "active": false, "error": why }));
            self.aide.ask("voice.dictateStop", json!({ "cancel": true }), Ask::Dictate);
            return;
        }
        if e.over.is_none() {
            // 音量条跟着动
            let soon = Instant::now() + Duration::from_millis(66);
            self.wake_by(soon);
        } else if e.over == Some(Ok(())) {
            self.aide.printed = false;
        }
    }

    /// 语音那段下面：你的声纹。那台算不了、网关太旧的不列；回画到哪了
    pub fn draw_print(&mut self, [x, mut y, w]: [f32; 3], confirm: Option<usize>, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let config = self.aide.state["config"].clone();
        if self.aide.has_speech() {
            self.words("你说完停多久算一句说完", 12.5, false, x, y + 4.0, w, clip, look::DIM);
            let now = config["voicePatience"].as_i64().unwrap_or(1);
            let all = [(0, "短，很快就接话"), (1, "标准"), (2, "长，边想边说")].map(|(n, label)| (label, n == now, Hit::AideNumber("voicePatience", n)));
            y = self.picks(&all, [x, y + 30.0, w], clip, quads);
        }
        let print = self.aide.print.clone();
        if print["supported"] != true || !self.aide.has_speech() {
            return y;
        }
        self.words("你的声纹", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        let any = print["enrolled"] == true;
        let buttons = if confirm == Some(DROP) {
            vec![("删掉", look::RED_BG, Hit::PrintDo("clear")), ("留着", look::FILL3, Hit::Unconfirm)]
        } else if any {
            let mut all = vec![("重新登记", look::FILL2, Hit::PrintStart), ("删掉…", look::FILL2, Hit::Confirm(DROP))];
            if print["adapted"] == true {
                all.insert(0, ("恢复成登记时的", look::FILL2, Hit::PrintDo("reset")));
            }
            all
        } else {
            vec![("登记", look::TINT, Hit::PrintStart)]
        };
        let left = self.buttons(x + w, y + 8.0, &buttons, clip, quads);
        self.words(
            if any { print["text"].as_str().unwrap_or("") } else { "念三句话，它就认得你的声音，旁边的人说话不算你说的" },
            12.5,
            false,
            x + 74.0,
            y + 15.0,
            left - x - 86.0,
            clip,
            look::DIM,
        );
        y += 48.0;
        if any {
            let on = config["voiceOnlyEnrolled"] != false;
            y = self.switches(&[(on, "只回应你的声音", "别人说的它只当背景听着，不照着做", Hit::AideSwitch("voiceOnlyEnrolled"))], [x, y, w], clip, quads) + 10.0;
            if on {
                self.words("认得多严", 12.5, false, x, y + 4.0, w, clip, look::DIM);
                let now = config["voiceprintStrictness"].as_i64().unwrap_or(1);
                let all = [(0, "宽松，感冒了也认得"), (1, "标准"), (2, "严格，声音像的也不认")].map(|(n, label)| (label, n == now, Hit::AideNumber("voiceprintStrictness", n)));
                y = self.picks(&all, [x, y + 30.0, w], clip, quads);
            }
        }
        y
    }

    /// 念三句话的那页
    pub fn draw_enroll(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, mut y) = self.draw_head(area, 640.0, "登记声纹", "在安静的地方，用平常说话的声音各念一遍，念完一句停一下。只存在助手那台机器上", quads);
        let Some(e) = &self.aide.enroll else { return };
        let (count, level, live) = (e.count, f32::from_bits(e.level.load(Relaxed)), e.over.is_none() && e.talk.is_some());
        let (heard, (line, color), done) = (e.heard.clone(), e.told(), e.over.clone());
        // 没成的要从头来
        let count = if matches!(done, Some(Err(_))) { 0 } else { count };
        self.card([x, y, w, LINES.len() as f32 * 52.0], 52.0, NO_CLIP, quads);
        for (i, text) in LINES.iter().enumerate() {
            let (mark, ink) = match i.cmp(&count) {
                std::cmp::Ordering::Less => ("✓", look::GREEN),
                std::cmp::Ordering::Equal if done.is_none() => ("›", look::ACCENT),
                _ => ("", look::FAINT),
            };
            self.words(mark, 15.0, true, x + 16.0, y + 15.0, 18.0, NO_CLIP, ink);
            self.words(text, 15.0, false, x + 40.0, y + 15.0, w - 56.0, NO_CLIP, if i == count && done.is_none() { look::INK } else { look::DIM });
            y += 52.0;
        }
        y += 16.0;
        // 麦克风有没有声音
        quads.push(Quad::new(x, y, w, 6.0, rgba(look::FILL2, 1.0), 3.0, NO_CLIP));
        if live && level > 0.01 {
            quads.push(Quad::new(x, y, (w * level).max(6.0), 6.0, rgba(look::ACCENT, 1.0), 3.0, NO_CLIP));
        }
        y += 20.0;
        for line in crate::wrap(&line, 13.5, w) {
            self.words(&line, 13.5, false, x, y, w, NO_CLIP, color);
            y += 21.0;
        }
        if !heard.is_empty() && done != Some(Ok(())) {
            self.words(&format!("听到：{heard}"), 12.5, false, x, y + 4.0, w, NO_CLIP, look::DIM);
        }
        y += 34.0;
        let buttons: &[(&str, u32, Hit)] = match done {
            Some(Ok(())) => &[("完成", look::TINT, Hit::BackToList)],
            Some(Err(_)) => &[("重新来", look::TINT, Hit::PrintStart), ("取消", look::FILL2, Hit::BackToList)],
            None => &[("取消", look::FILL2, Hit::BackToList)],
        };
        self.buttons(x + w, y, buttons, NO_CLIP, quads);
    }
}

/// 一小段有多响：说话声大约占到一半以上
pub fn loud(pcm: &[i16]) -> f32 {
    let sum: f32 = pcm.iter().map(|v| (*v as f32 / 32768.0).powi(2)).sum();
    ((sum / pcm.len().max(1) as f32).sqrt() * 5.0).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_an_enrollment() {
        let mut e = Enroll::default();
        assert!(e.told().0.contains("正在打开"));
        e.hear(&json!({ "active": true, "ready": true, "count": 0, "short": true, "text": "嗯" }));
        assert!(e.told().0.contains("太短"));
        e.hear(&json!({ "active": true, "ready": true, "count": 2, "short": false, "text": "帮我看一下" }));
        assert_eq!((e.told().0.as_str(), e.heard.as_str()), ("念第 3 句", "帮我看一下"));
        e.hear(&json!({ "active": false, "count": 3, "text": "", "error": "几句不像同一个人" }));
        assert_eq!(e.over, Some(Err("几句不像同一个人".into())));
        // 够三句、没出错才算成
        let mut e = Enroll::default();
        e.hear(&json!({ "active": false, "error": "" }));
        assert!(matches!(e.over, Some(Err(_))));
        e.hear(&json!({ "active": false, "count": 3, "error": "" }));
        assert_eq!(e.over, Some(Ok(())));
    }

    #[test]
    fn louder_is_longer() {
        assert_eq!(loud(&[]), 0.0);
        assert!(loud(&[300; 320]) < 0.1 && loud(&[6000; 320]) > 0.5 && loud(&[30000; 320]) == 1.0);
    }
}
