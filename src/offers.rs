//! 设置里从菜单里挑一个的那几样（助手几样活的模型、整理记忆的模型、看图画图用哪个……）：能挑哪些、挑了告诉谁、那个「现在是什么 ▾」的按钮。
//! 菜单本身是 menus.rs 的，和输入框下面选模型的是同一个：接了几家的先列各家。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::brain::{Job, Pref};
use crate::gfx::Quad;
use crate::proto::text;
use crate::text::Src;
use crate::{Choice, Hit, State, look};

/// 替你开的会话怎么做
const TEAMS: [(&str, &str, &str); 2] = [("delegatesHeavy", "需要时派", "自己做，活多时派子智能体"), ("ultra", "工作流", "先定流程交给子智能体，回来验收")];
/// 子智能体用哪个模型，除了固定一个
const STAFF: [(&str, &str, &str); 2] = [("", "和对话一样", ""), ("auto", "按活挑", "查看的用快的，动手的用均衡的，难的用强的")];
const LEVELS: [&str; 6] = ["off", "low", "medium", "high", "xhigh", "max"];

/// 助手的这一项没挑时用什么
fn unset(key: &str) -> &'static str {
    match key {
        "textEngineID" => "跟它自己的一样",
        "writerEngineID" => "跟别的会话一样",
        _ => "跟新对话一样",
    }
}

impl State {
    /// 能挑的模型：编号、叫什么。大脑说这台跑不了的（没有那项能力）不列
    pub fn aide_models(&self) -> Vec<(String, String)> {
        self.named(&self.aide.state["engines"]).into_iter().filter(|(_, _, known)| *known || self.brain.models.is_empty()).map(|(id, name, _)| (id, name)).collect()
    }

    /// 那头列的模型：编号、按这边的叫法写的名字、这边认不认得
    fn named(&self, all: &Value) -> Vec<(String, String, bool)> {
        let one = |e: &Value| {
            let known = self.brain.models.iter().find(|m| e["id"] == m.id.as_str());
            (text(e, "id").to_string(), known.map_or_else(|| text(e, "title").to_string(), |m| self.brain.model_name(m)), known.is_some())
        };
        all.as_array().into_iter().flatten().map(one).collect()
    }

    /// 这一项能挑哪些、现在挑着的
    pub fn offers(&self, job: Job) -> (Vec<Choice>, String) {
        let left = |id: &str| self.brain.models.iter().find(|m| m.id == id).map_or(String::new(), |m| self.aide.usage.of(m));
        // 那头列好的，头一个是「自动（怎么挑）」：怎么挑写在下面
        let listed = |all: &Value| {
            let one = |(id, name, _): (String, String, bool)| match name.strip_suffix('）').and_then(|n| n.split_once('（')).filter(|_| name.starts_with("自动")) {
                Some((auto, how)) => (id, auto.into(), how.into()),
                None => (id.clone(), name, left(&id)),
            };
            self.named(all).into_iter().map(one).collect::<Vec<Choice>>()
        };
        match job {
            Job::Aide(key) => {
                let config = &self.aide.state["config"];
                let now = text(config, key).to_string();
                let mut all = vec![(String::new(), unset(key).to_string(), String::new())];
                match key {
                    "sessionTeamMode" => all.extend(TEAMS.map(|(v, label, about)| (v.into(), label.into(), about.into()))),
                    "sessionThinking" => {
                        let have = self.brain.model_of(text(config, "sessionEngineID")).map_or(&[][..], |m| &m.levels);
                        all.extend(LEVELS.iter().filter(|l| have.iter().any(|h| h == *l)).map(|l| (l.to_string(), crate::brain::level_name(l, have.len()).to_string(), String::new())));
                    }
                    _ => {
                        let models = self.aide_models();
                        // 没挑时是哪个，写在下面
                        if key != "writerEngineID" && key != "textEngineID" {
                            all[0].2 = models.iter().find(|m| m.0 == self.brain.default_model).map_or(String::new(), |m| m.1.clone());
                        }
                        // 挑的不在了：留一项，免得看着像没挑
                        if !now.is_empty() && models.iter().all(|m| m.0 != now) {
                            all.push((now.clone(), "选的不在了".into(), unset(key).into()));
                        }
                        all.extend(models.into_iter().map(|(id, name)| (id.clone(), name, left(&id))));
                    }
                }
                (all, now)
            }
            Job::Organize => {
                let hook = self.aide.hooks["builtin"].as_array().and_then(|all| all.iter().find(|h| h["usesModel"] == true));
                (listed(&self.aide.hooks["builtinModels"]), hook.map_or(String::new(), |h| text(h, "model").to_string()))
            }
            Job::Staff => {
                let now = self.brain.staff.clone().unwrap_or_default();
                let mut all: Vec<Choice> = STAFF.map(|(v, label, about)| (v.into(), label.into(), about.into())).into();
                // Claude Code 的活是它自己的智能体干的，派不了
                let models: Vec<_> = self.brain.models.iter().filter(|m| m.url != crate::usage::CLAUDE_CODE).collect();
                if all.iter().all(|c| c.0 != now) && models.iter().all(|m| m.id != now) {
                    all.push((now.clone(), "选的不在了".into(), "照和对话一样的算".into()));
                }
                all.extend(models.into_iter().map(|m| (m.id.clone(), self.brain.model_name(m), left(&m.id))));
                (all, now)
            }
            Job::Improve => (listed(&self.aide.improve["models"]), text(&self.aide.improve, "engine").to_string()),
            Job::Tool(i) => self.able_offers(i),
            Job::Hunt(sort) => self.hunt_offers(sort),
            Job::Platform => self.platform_offers(),
            Job::Fresh => {
                let all = self.brain.models.iter().map(|m| (m.id.clone(), self.brain.model_name(m), left(&m.id))).collect();
                (all, self.fresh.clone().unwrap_or_else(|| self.brain.default_model.clone()))
            }
        }
    }

    /// 挑了这个：告诉管它的那头
    pub fn assign(&mut self, job: Job, value: &str) {
        match job {
            Job::Aide(key) => self.aide.tell("改设置", "assistant.settings.update", json!({ key: value })),
            Job::Organize => {
                let params = self.hooks_at(json!({ "key": "organize", "model": value }));
                self.aide.act("hooks.setBuiltin", params, Ask::Hooks);
            }
            Job::Improve => {
                self.brain.page_error.clear();
                self.aide.act("improve.setEngine", json!({ "id": value }), Ask::Improve);
            }
            Job::Staff => self.brain.set_staff(value),
            Job::Tool(i) => self.able_assign(i, value),
            Job::Hunt(sort) => self.hunt_assign(sort, value),
            Job::Platform => self.platform_assign(value),
            Job::Fresh => self.fresh = Some(value.to_string()),
        }
    }

    /// 「现在是什么 ▾」，靠右；点了出菜单。返回它的左边
    pub fn draw_offer(&mut self, [right, y]: [f32; 2], pref: Pref, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let (list, now) = self.choices(pref);
        let name = list.get(now).map_or("", |c| c.1.as_str());
        let whole = self.text.label(name, 13.0, false, None).1;
        let (k, lw, lh) = self.text.label(name, 13.0, false, Some(230.0));
        let r = [right - lw - 38.0, y, lw + 38.0, 28.0];
        let open = self.menu.as_ref().is_some_and(|m| m.pref == pref);
        let over = open || self.menu.is_none() && self.over(r) && (clip[1]..clip[3]).contains(&self.mouse.1);
        quads.push(Quad::fill(r, if over { look::TINT } else { look::FILL3 }, 6.0, clip));
        self.text.push(Src::Label(k), r[0] + 11.0, y + (28.0 - lh) / 2.0, clip, look::INK);
        let (k, _, h) = self.text.label("▾", 12.5, false, None);
        self.text.push(Src::Label(k), r[0] + r[2] - 20.0, y + (28.0 - h) / 2.0, clip, look::DIM);
        if lw + 1.0 < whole {
            self.explain(name, r, clip);
        }
        self.hit_in(r, clip, Hit::Menu(pref));
        r[0]
    }

    /// 一行：叫什么、一句说明、右边挑
    pub fn draw_offer_row(&mut self, [x, y, w]: [f32; 3], name: &str, about: &str, pref: Pref, clip: [f32; 4], quads: &mut Vec<Quad>) {
        if y + 50.0 <= clip[1] || y >= clip[3] {
            return;
        }
        let left = self.draw_offer([x + w - 14.0, y + 11.0], pref, clip, quads);
        self.words(name, 14.0, false, x + 14.0, y + 6.0, left - x - 26.0, clip, look::INK);
        self.words(about, 11.5, false, x + 14.0, y + 27.0, left - x - 26.0, clip, look::FAINT);
    }
}
