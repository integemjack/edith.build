//! 设置 › 助手 › 更多：它叫什么、几样活另用哪个模型、放宽的权限、多久发一次回执、清空说过的话。
//! 都在 edith-friday 那头（`assistant.settings.update`、`assistant.clear`，和 Friday 是同一份），走助手那条连接。

use crate::composer::Composer;
use crate::gfx::{Quad, NO_CLIP};
use crate::pages::{Kind, Page};
use crate::{look, Hit, State};
use serde_json::{json, Value};

/// 清空那一项在问要不要时的序号
pub const CLEAR: usize = 0;

/// 能另挑模型的几样活：存成什么、叫什么、一句说明、没挑时用什么
const JOBS: [(&str, &str, &str, &str); 3] = [
    ("textEngineID", "打字和回执", "你打字跟它说的、会话做完了的回执；说话、打电话还用它自己的", "跟它自己的一样"),
    ("writerEngineID", "记事", "从你跟它说的话里挑出要记住的，在后台做，便宜的就行", "跟别的会话一样"),
    ("sessionEngineID", "替你开的会话", "它派活时新开的会话用哪个", "跟新对话一样"),
];

/// 几档数字：存成什么、叫什么、一句说明、常用的几档
type Steps = (&'static str, &'static str, &'static str, &'static [(i64, &'static str)]);
const STEPS: [Steps; 3] = [
    ("digestSeconds", "回执攒多久发一次", "这段时间里的合成一条", &[(0, "不攒"), (30, "30 秒"), (120, "2 分钟"), (600, "10 分钟")]),
    ("autoWakesPerHour", "每小时最多自己动几次", "看会话做得对不对、让它接着做也算；到了就只发回执", &[(0, "不动"), (10, "10 次"), (30, "30 次"), (100, "100 次")]),
    ("toolRounds", "一句话里最多查、派几轮", "派活复杂、它老是没派完就多给几轮", &[(2, "2 轮"), (4, "4 轮"), (8, "8 轮")]),
];

/// 这几档，加上在 Friday 里填的别的数
fn steps(all: &[(i64, &str)], now: i64) -> Vec<(i64, String)> {
    let mut out: Vec<(i64, String)> = all.iter().map(|(n, label)| (*n, label.to_string())).collect();
    if out.iter().all(|s| s.0 != now) {
        out.push((now, now.to_string()));
        out.sort();
    }
    out
}

impl State {
    pub fn press_more(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::AideMore => {
                let mut p = Page::new(Kind::AideMore(None));
                p.fields = vec![Composer::new(&mut self.text.fs, 14.0)];
                p.fields[0].set(self.aide.state["config"]["name"].as_str().unwrap_or(""));
                self.sheet(p);
            }
            Hit::AideJob(i) => {
                if let Some(Kind::AideMore(open)) = self.page.as_mut().map(|p| &mut p.kind) {
                    *open = if *open == Some(i) { None } else { Some(i) };
                }
            }
            Hit::AideNumber(key, n) => self.aide.tell("改设置", "assistant.settings.update", json!({ key: n })),
            Hit::AidePick(key, value) => self.aide.tell("改设置", "assistant.settings.update", json!({ key: value })),
            Hit::AideClear => {
                self.aide.tell("清空", "assistant.clear", json!({}));
                self.unconfirm();
            }
            _ => return false,
        }
        true
    }

    pub fn save_name(&mut self) {
        let name = self.page.as_ref().map_or(String::new(), |p| p.fields[0].text.trim().to_string());
        if !name.is_empty() {
            self.aide.tell("改名字", "assistant.settings.update", json!({ "name": name }));
        }
    }

    /// 能挑的模型：编号、叫什么
    pub fn aide_models(&self) -> Vec<(String, String)> {
        let one = |e: &Value| {
            let id = e["id"].as_str().unwrap_or("").to_string();
            let name = match self.brain.models.iter().find(|m| m.id == id) {
                Some(m) => self.brain.model_name(m),
                None => e["title"].as_str().unwrap_or("").to_string(),
            };
            (id, name)
        };
        self.aide.state["engines"].as_array().into_iter().flatten().map(one).collect()
    }

    /// 一排模型，头一个是没挑
    pub fn pick_model(&mut self, key: &'static str, none: &str, at: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let now = self.aide.state["config"][key].as_str().unwrap_or("").to_string();
        let models = self.aide_models();
        let all: Vec<(&str, bool, Hit)> = std::iter::once((none, now.is_empty(), Hit::AideEngine(key, 0)))
            .chain(models.iter().enumerate().map(|(i, (id, name))| (name.as_str(), *id == now, Hit::AideEngine(key, i + 1))))
            .collect();
        self.picks(&all, at, clip, quads)
    }

    /// 替你开的会话还能挑的两样：派不派子智能体、想多深（按上面挑的模型能调的）
    fn draw_opened(&mut self, config: &Value, [x, mut y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let chosen = |key: &str| config[key].as_str().unwrap_or("").to_string();
        let engine = Some(chosen("sessionEngineID")).filter(|id| !id.is_empty()).unwrap_or(self.brain.default_model.clone());
        let have = self.brain.models.iter().find(|m| m.id == engine).map(|m| m.levels.clone()).unwrap_or_default();
        let levels = ["off", "low", "medium", "high", "xhigh", "max"].into_iter().filter(|l| have.iter().any(|h| h == l));
        let levels: Vec<_> = levels.map(|l| (l, crate::brain::level_name(l, have.len()))).collect();
        for (key, name, all) in [("sessionTeamMode", "做法", vec![("delegatesHeavy", "需要时派子智能体"), ("ultra", "工作流")]), ("sessionThinking", "思考", levels)] {
            if all.is_empty() {
                continue;
            }
            let now = chosen(key);
            self.words(name, 12.0, false, x + 14.0, y + 7.0, 40.0, clip, look::DIM);
            let all: Vec<_> = std::iter::once(("", "跟新对话一样")).chain(all).map(|(v, label)| (label, v == now, Hit::AidePick(key, v))).collect();
            y = self.picks(&all, [x + 48.0, y, w - 48.0], clip, quads) + 4.0;
        }
        y
    }

    pub fn draw_more(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, top) = self.draw_head(area, 640.0, "更多", "不改也能用", quads);
        self.buttons(x + w, area[1] + 14.0, &[("返回", look::FILL2, Hit::BackToList)], NO_CLIP, quads);
        if !self.aide.connected() {
            self.words(&self.aide.status.clone(), 13.0, false, x, top, w, NO_CLIP, look::DIM);
            return;
        }
        let bottom = area[1] + area[3] - 12.0;
        let clip = [area[0], top, area[0] + area[2], bottom];
        let Some(Page { kind: Kind::AideMore(open), high, confirm, fields, .. }) = self.page.as_ref() else { return };
        let (open, high, asked, typed) = (*open, *high, *confirm == Some(CLEAR), fields[0].text.trim().to_string());
        let from = top - self.scrolled(top, bottom, high);
        let config = self.aide.state["config"].clone();

        self.words("它叫什么", 13.0, true, x, from, w, clip, look::SOFT);
        let mut y = from + 26.0;
        let changed = !typed.is_empty() && config["name"] != json!(typed);
        self.draw_field(0, [x, y, w - if changed { 36.0 } else { 0.0 }, 36.0], "它怎么称呼自己", clip, quads);
        if changed {
            self.buttons(x + w, y + 4.0, &[("改好", look::TINT, Hit::SavePage)], clip, quads);
        }
        y += 56.0;

        self.words("这几样活用哪个模型", 13.0, true, x, y, w, clip, look::SOFT);
        y += 28.0;
        let models = self.aide_models();
        for (i, (key, name, about, none)) in JOBS.into_iter().enumerate() {
            let now = config[key].as_str().unwrap_or("");
            let shown = match (now.is_empty(), models.iter().find(|m| m.0 == now)) {
                (true, _) => none.to_string(),
                (_, Some(m)) => m.1.clone(),
                _ => "选的不在了".into(),
            };
            self.card([x, y, w, 50.0], 50.0, clip, quads);
            let left = self.buttons(x + w - 14.0, y + 11.0, &[(&shown, if open == Some(i) { look::TINT } else { look::FILL3 }, Hit::AideJob(i))], clip, quads);
            self.words(name, 14.0, false, x + 14.0, y + 6.0, left - x - 26.0, clip, look::INK);
            self.words(about, 11.5, false, x + 14.0, y + 27.0, left - x - 26.0, clip, look::FAINT);
            y += 58.0;
            if open == Some(i) {
                y = self.pick_model(key, none, [x, y, w], clip, quads) + 4.0;
                if key == "sessionEngineID" {
                    y = self.draw_opened(&config, [x, y, w], clip, quads);
                }
            }
        }

        let on = |key: &str| config[key] == true;
        let mut all = vec![
            (on("brainThinking"), "想清楚再说", "慢一些，派活复杂时更稳", Hit::AideSwitch("brainThinking")),
            (on("brainApproves"), "它能自己批准", "会话等批准的事它看着批，不再问你", Hit::AideSwitch("brainApproves")),
        ];
        if !self.aide.channels.is_empty() {
            all.extend([
                (on("approveFromChannels"), "在手机上也能批准", "绑着的人在聊天工具里点头就算数", Hit::AideSwitch("approveFromChannels")),
                (on("fullFromChannels"), "在手机上能开「完全」权限的会话", "那段会话做什么都不问", Hit::AideSwitch("fullFromChannels")),
            ]);
        }
        self.words("怎么办事", 13.0, true, x, y + 8.0, w, clip, look::SOFT);
        y = self.switches(&all, [x, y + 36.0, w], clip, quads) + 16.0;

        for (key, name, about, all) in STEPS {
            let lw = self.words(name, 13.0, true, x, y, w, clip, look::SOFT);
            self.words(about, 12.0, false, x + lw + 12.0, y + 1.0, w - lw - 12.0, clip, look::FAINT);
            let now = config[key].as_i64().unwrap_or(all[0].0);
            let all = steps(all, now);
            let all: Vec<_> = all.iter().map(|(n, label)| (label.as_str(), *n == now, Hit::AideNumber(key, *n))).collect();
            y = self.picks(&all, [x, y + 26.0, w], clip, quads) + 8.0;
        }

        let buttons: &[(&str, u32, Hit)] = if asked {
            &[("都删掉", look::RED_BG, Hit::AideClear), ("留着", look::FILL3, Hit::Unconfirm)]
        } else {
            &[("清空…", look::FILL2, Hit::Confirm(CLEAR))]
        };
        let left = self.buttons(x + w, y + 8.0, buttons, clip, quads);
        self.words("清空跟它说过的话", 13.0, true, x, y + 2.0, left - x - 12.0, clip, look::SOFT);
        self.words("说过的话、收到的回执都删掉，找不回来；记忆和各段会话不动", 12.0, false, x, y + 22.0, left - x - 12.0, clip, if asked { look::RED } else { look::FAINT });
        y += 56.0;
        if let Some(p) = self.page.as_mut() {
            p.high = y - from;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_numbers_get_their_own_step() {
        let all = STEPS[0].3;
        assert_eq!(steps(all, 30).len(), 4);
        assert_eq!(steps(all, 45).iter().map(|s| s.1.as_str()).collect::<Vec<_>>(), ["不攒", "30 秒", "45", "2 分钟", "10 分钟"]);
    }
}
