//! 定时任务：到点了往那段会话里说一句。建的、跑的都是 edith-friday（助手住的那个，和 Friday 是同一份），
//! 这里只列出来、暂停、马上跑、删，走助手那条连接。对话里打「/loop …」建。

use serde_json::{Value, json};

use crate::gfx::NO_CLIP;
use crate::settings::ROW;
use crate::aide::Ask;
use crate::brain::parse_iso;
use crate::gfx::Quad;
use crate::{Hit, State, look, when};


pub fn is_loop(text: &str) -> bool {
    text.trim().strip_prefix("/loop").is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// 多久一次（和网关、Friday 的说法一样）
fn schedule(t: &Value) -> String {
    let minutes = t["minutes"].as_i64().unwrap_or(0);
    match t["kind"].as_str().unwrap_or("") {
        "self" => "自己定节奏".into(),
        "interval" if minutes == 1440 => "每天一次".into(),
        "interval" if minutes % 1440 == 0 => format!("每 {} 天", minutes / 1440),
        "interval" if minutes % 60 == 0 => format!("每 {} 小时", minutes / 60),
        "interval" => format!("每 {minutes} 分钟"),
        "weekly" => {
            let (days, at) = (t["days"].as_u64().unwrap_or(0), t["minuteOfDay"].as_u64().unwrap_or(0));
            let which = match days {
                0b111_1111 => "每天".to_string(),
                0b001_1111 => "工作日".to_string(),
                0b110_0000 => "周末".to_string(),
                _ => format!("每周{}", "一二三四五六日".chars().enumerate().filter(|(i, _)| days >> i & 1 == 1).map(|(_, c)| c.to_string()).collect::<Vec<_>>().join("、")),
            };
            format!("{which} {}:{:02}", at / 60, at % 60)
        }
        "once" => format!("{} 一次", when::clock(parse_iso(t["at"].as_str().unwrap_or("")), when::today())),
        _ => String::new(),
    }
}

/// 只做一次的没做成（错过了、没发出去、断了）：助手那头暂停着留下的，不是人暂停的
fn failed(t: &Value) -> bool {
    let last = t["history"].as_array().and_then(|h| h.last()).and_then(|h| h["status"].as_str());
    t["paused"] == true && t["trigger"]["kind"] == "once" && matches!(last, Some("failed" | "missed"))
}

/// 智能体卡片里的第二行：多久一次、现在怎么样（哪段会话不用说，就是这段）
pub fn note(t: &Value) -> String {
    let mut here = t.clone();
    here["targetLabel"] = json!("");
    // 上次说了什么在提示里
    here["lastResult"] = json!("");
    let by = if t["createdBy"].as_str().is_some_and(|by| by != "user") { if t["createdBy"] == "assistant" { "助手建的" } else { "智能体建的" } } else { "" };
    [&schedule(&t["trigger"]), by, &detail(&here)].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// 鼠标停在上面写的：全文、上次什么时候做的、说了什么
pub fn whole(t: &Value) -> String {
    let text = |key: &str| t[key].as_str().unwrap_or("").trim();
    let mut out = text("content").to_string();
    if !text("lastRun").is_empty() {
        out += &format!("\n上次 {}", when::clock(parse_iso(text("lastRun")), when::today()));
        if !text("lastResult").is_empty() {
            out += &format!("：{}", text("lastResult"));
        }
    }
    out + "\n在设置 › 智能体 › 定时任务里能立即跑、看记录、删掉"
}

/// 第二行：现在怎么样、跑过几次、在哪段会话、上次说了什么
fn detail(t: &Value) -> String {
    let text = |key: &str| t[key].as_str().unwrap_or("");
    let mut parts = Vec::new();
    if !text("runStartedAt").is_empty() {
        parts.push("正在做".to_string());
    } else if failed(t) {
        parts.push("没做成".into());
    } else if t["paused"] == true {
        parts.push("暂停了".into());
    } else if !text("nextRun").is_empty() {
        parts.push(format!("下次 {}", when::clock(parse_iso(text("nextRun")), when::today())));
    }
    if let Some(n) = t["runCount"].as_i64().filter(|n| *n > 0) {
        parts.push(format!("跑过 {n} 次"));
    }
    if !text("targetLabel").is_empty() {
        parts.push(text("targetLabel").into());
    }
    if !text("lastResult").is_empty() {
        parts.push(format!("上次：{}", text("lastResult").lines().map(crate::roster::plain).collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ")));
    }
    parts.join(" · ")
}

/// 开机后自己起来的开关叫什么；设置里「自动继续」下面也有一个，是同一个
pub const BOOT: &str = "电脑重启后也照常";

impl State {
    /// 打了「/loop …」：交给助手那头，等连上再送
    pub fn send_loop(&mut self, text: String) {
        self.composer.take();
        self.done_with(&self.draft_key());
        self.retry_aide();
        self.brain.time(text);
        self.chat.at_bottom = true;
    }

    pub fn press_loop(&mut self, hit: Hit) -> bool {
        if let Hit::Startup = hit {
            let on = self.aide.startup != Some(true);
            self.aide.act("loops.setStartup", json!({ "on": on }), Ask::Loops);
            return true;
        }
        let (Hit::LoopPause(i) | Hit::LoopRun(i) | Hit::LoopRemove(i)) = hit else { return false };
        let Some(task) = self.aide.loops.as_ref().and_then(|l| l.get(i)) else { return true };
        let (id, paused) = (task["id"].clone(), task["paused"] == true);
        let (method, params) = match hit {
            Hit::LoopPause(_) => ("loops.setPaused", json!({ "id": id, "paused": !paused })),
            Hit::LoopRun(_) => ("loops.runNow", json!({ "id": id })),
            _ => ("loops.remove", json!({ "id": id })),
        };
        self.aide.act(method, params, Ask::Loops);
        true
    }

    /// 给打开着的这段会话定的是第几个
    pub fn loops_here(&self) -> Vec<usize> {
        let here = self.brain.current().unwrap_or_default();
        let mine = |t: &Value| t["conversationID"].as_str().is_some_and(|c| c.eq_ignore_ascii_case(here));
        self.aide.loops.iter().flatten().enumerate().filter(|(_, t)| mine(t)).map(|(i, _)| i).collect()
    }

    /// 没有东西可列时说什么
    pub fn loop_note(&self) -> String {
        match &self.aide.loops {
            Some(_) => "还没有。在对话里、跟助手说话时打「/loop 每天9:00 看看邮件」就建一个".into(),
            None => self.aide_note(),
        }
    }

    /// 助手那头的东西还没拿到：在问，还是问不到
    pub fn aide_note(&self) -> String {
        match () {
            _ if self.aide.installing.is_some() || self.aide.status.starts_with("没装成") => self.aide.status.clone(),
            _ if self.aide.absent() => "这些归后台程序管，那台还没装（四十多 MB）".into(),
            _ if !self.awaiting("").is_empty() => self.awaiting("").into(),
            _ if self.aide.status.is_empty() || self.aide.status.starts_with("正在") => "正在问…".into(),
            _ => self.aide.status.clone(),
        }
    }

    /// 设置 › 智能体 › 定时任务
    pub fn draw_loops(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, clip) = self.draw_top(area, "", "到点它自己做，做的在建它的那段对话里", &[], quads);
        if let Some(on) = self.aide.startup {
            self.text_right(BOOT, x + w - 46.0, area[1] + 16.0, NO_CLIP, look::FAINT);
            self.switch(x + w, area[1] + 14.0, on, Hit::Startup, NO_CLIP, quads);
        }
        let loops = self.aide.loops.clone().unwrap_or_default();
        if loops.is_empty() {
            let note = self.loop_note();
            self.draw_lack(&note, [x, clip[1], w], clip, quads);
        }
        let tall = loops.len() as f32 * ROW;
        let mut y = clip[1] - self.scrolled(clip[1], clip[3], tall + 20.0);
        self.card([x, y, w, tall], ROW, clip, quads);
        for (i, t) in loops.iter().enumerate() {
            if y + ROW > clip[1] && y < clip[3] {
                let (paused, running) = (t["paused"] == true, t["runStartedAt"].is_string());
                let mut all = vec![(if paused { "恢复" } else { "暂停" }, look::FILL3, Hit::LoopPause(i)), ("删掉", look::FILL3, Hit::LoopRemove(i))];
                // 没做成的一次：要么马上跑、要么删
                if failed(t) {
                    all.remove(0);
                }
                if !running {
                    all.insert(0, ("马上跑", look::FILL3, Hit::LoopRun(i)));
                }
                let name = t["content"].as_str().unwrap_or("").lines().next().unwrap_or("").to_string();
                self.draw_row(x, y, w, &name, (&schedule(&t["trigger"]), look::DIM), (&detail(t), look::FAINT), paused, false, &all, clip, quads);
            }
            y += ROW;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_when_and_how() {
        assert!(is_loop("/loop") && is_loop(" /loop 10m 看 CI") && !is_loop("/loopback") && !is_loop("说说 /loop"));
        let said = [
            json!({ "kind": "self" }),
            json!({ "kind": "interval", "minutes": 10 }),
            json!({ "kind": "interval", "minutes": 120 }),
            json!({ "kind": "interval", "minutes": 1440 }),
            json!({ "kind": "interval", "minutes": 4320 }),
            json!({ "kind": "weekly", "days": 127, "minuteOfDay": 540 }),
            json!({ "kind": "weekly", "days": 31, "minuteOfDay": 570 }),
            json!({ "kind": "weekly", "days": 5, "minuteOfDay": 605 }),
        ]
        .map(|t| schedule(&t));
        assert_eq!(said, ["自己定节奏", "每 10 分钟", "每 2 小时", "每天一次", "每 3 天", "每天 9:00", "工作日 9:30", "每周一、三 10:05"]);
        assert_eq!(detail(&json!({ "paused": true, "nextRun": "2026-12-23T01:00:00Z", "runCount": 2, "targetLabel": "会话：甲", "lastResult": "**都**\n过了" })), "暂停了 · 跑过 2 次 · 会话：甲 · 上次：都 过了");
        let once = json!({ "paused": true, "trigger": { "kind": "once" }, "history": [{ "status": "missed" }], "lastResult": "错过了" });
        assert_eq!(detail(&once), "没做成 · 上次：错过了");
        assert!(detail(&json!({ "nextRun": "2026-12-23T01:00:00Z" })).starts_with("下次 "));
        assert_eq!(detail(&json!({ "nextRun": "2026-12-23T01:00:00Z", "runStartedAt": "2026-12-23T01:00:00Z" })), "正在做");
    }
}
