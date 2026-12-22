//! 设置 › 模型 › 看图、画图、语音用哪个：六项能力各用哪家的哪个模型（不挑就自动），接上的在线服务开着没有，豆包语音的密钥。
//! 都是 edith-friday 管的（`capabilities.*`、`services.install`，和 Friday 是同一份），走助手那条连接。
//! 加了模型的那几家它自己接上，这里不用再加一遍。

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::composer::Composer;
use crate::gfx::Quad;
use crate::pages::{Kind, Page};
use crate::{Hit, State, look};

const ROW: f32 = crate::settings::ROW;
const PICK: f32 = 36.0;
const PART: f32 = 46.0;

/// 那头回的：六项能力和接上的服务
#[derive(Default)]
pub struct Able {
    kinds: Vec<Value>,
    services: Vec<Value>,
    /// 什么时候再问一遍（有的服务还在拉模型列表）
    due: Option<Instant>,
    asked: bool,
    pub error: Option<String>,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn waiting(kind: &Value) -> bool {
    kind["current"].is_null() && text(kind, "note").starts_with("还在拉")
}

impl Able {
    pub fn told(&mut self, v: &Value) {
        self.asked = false;
        let Some(kinds) = v["toolModels"].as_array() else {
            // 加了密钥回的是空的：再要一份
            self.due = Some(Instant::now());
            return;
        };
        self.error = None;
        self.kinds = kinds.clone();
        let online = |e: &&Value| !["power", "script"].contains(&text(e, "type"));
        self.services = v["entries"].as_array().into_iter().flatten().filter(online).cloned().collect();
        self.due = self.kinds.iter().any(waiting).then(|| Instant::now() + Duration::from_secs(2));
    }

    pub fn failed(&mut self, why: String) {
        (self.asked, self.error, self.due) = (false, Some(why), None);
    }

    fn speech(&self) -> bool {
        self.services.iter().any(|e| e["type"] == "volcengineSpeech")
    }
}

/// 一项能力：小标记、第二行、要不要标黄
fn about(kind: &Value) -> (&'static str, String, bool) {
    let (now, note) = (&kind["current"], text(kind, "note"));
    let tag = if text(kind, "choice").is_empty() && !now.is_null() { "自动挑的" } else { "" };
    match () {
        _ if now.is_null() && waiting(kind) => (tag, "正在看那几家有哪些模型…".into(), false),
        // 那头写的是 Friday 里的页名，这里说自己的
        _ if now.is_null() && kind["connections"].as_array().is_some_and(|c| !c.is_empty()) => (tag, "接上的那几家没有能做这个的".into(), false),
        _ if now.is_null() => (tag, "还没有能用的：在「模型」里加一家，或者装本地能力".into(), false),
        _ if !note.is_empty() => (tag, note.into(), true),
        _ => (tag, text(now, "label").into(), false),
    }
}

/// 能挑的：id、写的字、是不是现在挑着的。头一个是自动
fn picks(kind: &Value) -> Vec<(String, String, bool)> {
    let choice = text(kind, "choice");
    let mut all = vec![(String::new(), "自动：先用本机的，再挑最新的".to_string(), choice.is_empty())];
    all.extend(kind["candidates"].as_array().into_iter().flatten().map(|c| (text(c, "id").to_string(), text(c, "label").to_string(), text(c, "id") == choice)));
    all
}

impl State {
    pub fn follow_abilities(&mut self) {
        let looking = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Abilities { .. }));
        if !looking || !self.aide.connected() {
            return;
        }
        if let Some(why) = self.aide.able.error.take() {
            self.brain.page_error = why;
        }
        let Some(due) = self.aide.able.due.filter(|_| !self.aide.able.asked) else { return };
        if due <= Instant::now() {
            self.aide.able.asked = true;
            self.aide.ask("capabilities.state", json!({}), Ask::Able);
        } else {
            self.wake_at = Some(self.wake_at.map_or(due, |at| at.min(due)));
        }
    }

    fn list_abilities(&mut self, open: Option<usize>, key: bool) {
        self.brain.page_error.clear();
        let mut p = Page::new(Kind::Abilities { open, key });
        if key {
            p.fields = vec![Composer::new(&mut self.text.fs, 14.0)];
            p.fields[0].secret = true;
        }
        self.sheet(p);
    }

    pub fn press_abilities(&mut self, hit: Hit) -> bool {
        let (open, key) = match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Abilities { open, key }) => (*open, *key),
            _ => (None, false),
        };
        match hit {
            Hit::Abilities => {
                self.aide.able.due = Some(Instant::now());
                self.list_abilities(None, false);
            }
            Hit::AbilityOpen(i) => {
                if let Some(Kind::Abilities { open: at, .. }) = self.page.as_mut().map(|p| &mut p.kind) {
                    *at = Some(i).filter(|i| open != Some(*i));
                }
            }
            Hit::AbilityPick(i, k) => {
                let Some(kind) = self.aide.able.kinds.get(i) else { return true };
                if let Some((id, _, false)) = picks(kind).get(k) {
                    self.aide.ask("capabilities.setModel", json!({ "kind": kind["kind"], "id": id }), Ask::Able);
                }
            }
            Hit::AbilityService(i) => {
                if let Some(e) = self.aide.able.services.get(i) {
                    self.aide.ask("capabilities.setEnabled", json!({ "id": e["id"], "enabled": e["enabled"] == false }), Ask::Able);
                }
            }
            Hit::AbilityKey => self.list_abilities(open, !key),
            _ => return false,
        }
        true
    }

    /// 豆包语音的密钥填好了
    pub fn save_ability_key(&mut self) {
        let key = self.page.as_ref().and_then(|p| p.fields.first()).map_or("", |f| f.text.trim()).to_string();
        if !key.is_empty() && self.aide.connected() {
            self.aide.ask("services.install", json!({ "id": "volcspeech", "secret": key }), Ask::Able);
            self.list_abilities(None, false);
        }
    }

    pub fn draw_abilities(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Abilities { open, key }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let (open, key) = (*open, *key);
        let (x, w, y) = self.draw_head(area, 640.0, "看图、画图、语音用哪个", "画图、生视频要花钱；「模型」里加过的那几家自动接上，和 Friday 用的是同一份", quads);
        let top = self.draw_page_error(x, y, w);
        let bottom = area[1] + area[3] - 12.0;
        let clip = [area[0], top, area[0] + area[2], bottom];
        let (kinds, services) = (self.aide.able.kinds.clone(), self.aide.able.services.clone());
        if kinds.is_empty() {
            let note = if self.aide.connected() { "正在问那台…".into() } else { self.aide_note() };
            self.words(&note, 13.0, false, x, top, w, clip, look::FAINT);
            return;
        }
        let speech = self.aide.able.speech();
        let more = open.and_then(|i| kinds.get(i)).map_or(0.0, |k| picks(k).len() as f32 * PICK);
        let rows = services.len() + !speech as usize;
        let total = (kinds.len() + rows) as f32 * ROW + more + PART + if key { 52.0 } else { 0.0 } + 12.0;
        let shown = |y: f32, h: f32| y + h > top && y < bottom;
        let mut y = top - self.scrolled(top, bottom, total);
        for (i, k) in kinds.iter().enumerate() {
            let on = open == Some(i);
            if shown(y, ROW) {
                let (tag, line, warn) = about(k);
                let all: &[(&str, u32, Hit)] = if picks(k).len() > 1 { &[(if on { "收起" } else { "换" }, look::FILL3, Hit::AbilityOpen(i))] } else { &[] };
                self.draw_row(x, y, w, text(k, "title"), (tag, look::DIM), (&line, if warn { look::AMBER } else { look::FAINT }), false, on, all, clip, quads);
            }
            y += ROW;
            for (n, (_, label, now)) in picks(k).iter().enumerate().filter(|_| on) {
                if shown(y, PICK) {
                    let r = [x + 14.0, y, w - 14.0, PICK - 4.0];
                    self.button_in(r[0], r[1], if *now { "用着" } else { "用它" }, if *now { look::TINT } else { look::FILL2 }, look::INK, Hit::AbilityPick(i, n), clip, quads);
                    self.words(label, 13.0, false, x + 76.0, y + 6.0, w - 76.0, clip, if *now { look::INK } else { look::SOFT });
                }
                y += PICK;
            }
        }
        self.words("接上的在线服务", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        y += PART;
        self.card([x, y, w, rows as f32 * ROW], ROW, clip, quads);
        for (i, e) in services.iter().enumerate() {
            if shown(y, ROW) {
                let off = e["enabled"] == false;
                let does: Vec<&str> = e["kindInfos"].as_array().into_iter().flatten().filter_map(|k| k["title"].as_str()).collect();
                let line = if e["type"] == "openAICompatible" { text(&e["options"], "baseURL").to_string() } else { does.join("、") };
                let mut all = vec![(if off { "打开" } else { "关掉" }, look::FILL3, Hit::AbilityService(i))];
                if e["type"] == "volcengineSpeech" {
                    all.insert(0, ("换密钥", look::FILL3, Hit::AbilityKey));
                }
                self.draw_row(x, y, w, text(e, "title"), (if off { "关着" } else { "" }, look::DIM), (&line, look::FAINT), off, false, &all, clip, quads);
            }
            y += ROW;
        }
        if !speech {
            if shown(y, ROW) {
                self.draw_row(x, y, w, "豆包语音", ("", look::DIM), ("只做听写和念话，要另外填火山引擎语音技术的 API Key", look::FAINT), false, true, &[("填密钥", look::TINT, Hit::AbilityKey)], clip, quads);
            }
            y += ROW;
        }
        if key {
            self.draw_field(0, [x, y + 10.0, w - 60.0, 36.0], "豆包语音的 API Key，存在那台机器上", clip, quads);
            self.buttons(x + w, y + 14.0, &[("存", look::TINT, Hit::SavePage)], clip, quads);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_each_uses() {
        let now = json!({ "id": "a|m", "label": "甲 · m" });
        let kind = |choice: &str, current: &Value, note: &str, connected: usize| json!({ "kind": "speech", "choice": choice, "current": current, "note": note,
            "connections": vec![json!({}); connected], "candidates": [now] });
        assert_eq!(about(&kind("", &now, "", 1)), ("自动挑的", "甲 · m".into(), false));
        assert_eq!(about(&kind("a|m", &now, "", 1)), ("", "甲 · m".into(), false));
        assert_eq!(about(&kind("b|x", &now, "选的不在了", 1)), ("", "选的不在了".into(), true));
        assert_eq!(about(&kind("", &Value::Null, "到 设置 › 服务与密钥 添加", 0)).1, "还没有能用的：在「模型」里加一家，或者装本地能力");
        assert_eq!(about(&kind("", &Value::Null, "没认出", 2)).1, "接上的那几家没有能做这个的");
        assert_eq!(picks(&kind("a|m", &now, "", 1)).iter().map(|p| (p.0.as_str(), p.2)).collect::<Vec<_>>(), [("", false), ("a|m", true)]);

        let mut a = Able::default();
        a.told(&json!({ "toolModels": [kind("", &Value::Null, "还在拉已添加服务的模型列表", 1)], "entries": [{ "type": "power" }, { "type": "volcengineSpeech" }] }));
        assert!(a.due.is_some() && a.speech() && a.services.len() == 1);
        a.told(&json!({ "toolModels": [kind("", &now, "", 1)], "entries": [] }));
        assert!(a.due.is_none() && !a.speech());
        // 存密钥回的是空的：再要一份，原来的留着
        a.told(&json!({}));
        assert!(a.due.is_some() && a.kinds.len() == 1);
    }
}
