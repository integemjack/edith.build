//! 设置 › 模型 › 能力 › 看图、画图、语音用哪个：六项能力各用哪家的哪个模型（不挑就自动），接上的在线服务开着没有，豆包语音的密钥。
//! 都是 edith-friday 管的（`capabilities.*`、`services.install`，和 Friday 是同一份），走助手那条连接。
//! 加了模型的那几家它自己接上，这里不用再加一遍。

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::brain::{Job, Pref};
use crate::proto::text;
use crate::composer::Composer;
use crate::gfx::{Quad, rgba};
use crate::pages::{Kind, Page};
use crate::settings::Tab;
use crate::{Choice, Hit, State, look};

const ROW: f32 = crate::settings::ROW;
const PART: f32 = 46.0;

/// 页上那个输入框在填什么
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Fill {
    #[default]
    No,
    /// 豆包语音的密钥
    Key,
    /// 列表里没有的音色
    Voice,
}

/// 那头回的：六项能力和接上的服务
#[derive(Default)]
pub struct Able {
    kinds: Vec<Value>,
    services: Vec<Value>,
    /// 什么时候再问一遍（有的服务还在拉模型列表）
    due: Option<Instant>,
    /// 从什么时候起在等
    since: Option<Instant>,
    pub asked: bool,
    pub error: Option<String>,
}

/// 等模型列表等这么久还没有：多半连不上，照实说（还接着问，问得慢些）
const LONG: Duration = Duration::from_secs(12);
const SILENT: &str = "没回话";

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
        let more = self.kinds.iter().any(waiting);
        self.since = if more { self.since.or(Some(Instant::now())) } else { None };
        let long = self.since.is_some_and(|t| t.elapsed() > LONG);
        if long {
            self.kinds.iter_mut().filter(|k| waiting(k)).for_each(|k| k["note"] = json!(SILENT));
        }
        self.due = more.then(|| Instant::now() + if long { LONG } else { Duration::from_secs(2) });
    }

    /// 重连上了：在问的不会回了，再问
    pub fn again(&mut self) {
        (self.asked, self.due) = (false, Some(Instant::now()));
    }

    pub fn failed(&mut self, why: String) {
        (self.asked, self.error, self.due) = (false, Some(why), None);
    }

    fn speech(&self) -> bool {
        self.services.iter().any(|e| e["type"] == "volcengineSpeech")
    }
}

/// 念话能选的音色：值、写的字，和现在用的是第几个。填的不在列表里的排头一个
fn timbres(kind: &Value) -> (Vec<(String, String)>, Option<usize>) {
    let v = &kind["voice"];
    // 「Cherry 芊悦（阳光女声）」前面的代号不用给人看
    let short = |c: &Value| {
        let (value, title) = (text(c, "value"), text(c, "title"));
        let name = title.strip_prefix(value.rsplit(':').next().unwrap_or(value)).unwrap_or(title).trim();
        (value.to_string(), if name.is_empty() { title } else { name }.to_string())
    };
    let mut all: Vec<_> = v["choices"].as_array().into_iter().flatten().map(short).collect();
    let now = text(v, "value");
    if !now.is_empty() && !all.iter().any(|a| a.0 == now) {
        all.insert(0, (now.into(), now.into()));
    }
    let at = all.iter().position(|a| a.0 == now);
    (all, at)
}

/// 一项能力的第二行（自动挑的写挑了哪个，自己挑的右边写着了）、要不要标黄
fn about(kind: &Value) -> (String, bool) {
    let (now, note) = (&kind["current"], text(kind, "note"));
    match () {
        _ if now.is_null() && waiting(kind) => ("正在看那几家有哪些模型…".into(), false),
        _ if now.is_null() && note == SILENT => ("接上的那几家一直没回话，看看网络和密钥".into(), true),
        _ if now.is_null() && kind["kind"] == "speech" && crate::mouth::OWN => ("还没有能用的，念回答先用系统自带的声音；接一家服务、装本地能力会更自然".into(), false),
        // 那头写的是 Friday 里的页名，这里说自己的
        _ if now.is_null() && kind["connections"].as_array().is_some_and(|c| !c.is_empty()) => ("接上的那几家没有能做这个的".into(), false),
        _ if now.is_null() => ("还没有能用的：接一家服务，或者装本地能力".into(), false),
        _ if !note.is_empty() => (note.into(), true),
        _ if text(kind, "choice").is_empty() => (format!("用着 {}", text(now, "label")), false),
        _ => (String::new(), false),
    }
}

/// 能挑的，头一个是自动
fn offers(kind: &Value) -> Vec<Choice> {
    let mut all = vec![(String::new(), "自动".to_string(), "先用本机的，再挑最新的".to_string())];
    let choice = text(kind, "choice");
    let list = kind["candidates"].as_array().into_iter().flatten().map(|c| (text(c, "id").to_string(), text(c, "label").to_string(), String::new()));
    all.extend(list);
    // 挑的不在了：留一项，免得看着像自动
    if !choice.is_empty() && all.iter().all(|c| c.0 != choice) {
        all.insert(1, (choice.into(), "选的不在了".into(), String::new()));
    }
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
            self.wake_by(due);
        }
    }

    fn list_abilities(&mut self, open: Option<usize>, fill: Fill) {
        self.brain.page_error.clear();
        let scroll = self.page.as_ref().filter(|p| matches!(p.kind, Kind::Abilities { .. })).map_or(0.0, |p| p.scroll);
        let mut p = Page::new(Kind::Abilities { open, fill });
        if fill != Fill::No {
            p.fields = vec![Composer::new(&mut self.text.fs, 14.0)];
            p.fields[0].secret = fill == Fill::Key;
        }
        self.sheet(p);
        if let Some(p) = self.page.as_mut() {
            p.scroll = scroll;
        }
    }

    pub fn press_abilities(&mut self, hit: Hit) -> bool {
        let (open, fill) = match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Abilities { open, fill }) => (*open, *fill),
            _ => (None, Fill::No),
        };
        let voice = |st: &State, n: usize| {
            let kind = st.aide.able.kinds.get(open?)?;
            Some((timbres(kind).0.get(n)?.0.clone(), kind["voice"]["entry"].clone()))
        };
        match hit {
            Hit::Abilities => {
                self.aide.able.due = Some(Instant::now());
                self.list_abilities(None, Fill::No);
            }
            Hit::AbilityOpen(i) => self.list_abilities(Some(i).filter(|i| open != Some(*i)), if fill == Fill::Key { fill } else { Fill::No }),
            Hit::AbilityVoice(n) => {
                if let Some((value, entry)) = voice(self, n) {
                    self.aide.act("capabilities.setOption", json!({ "id": entry, "key": "speechVoice", "value": value }), Ask::Able);
                }
            }
            Hit::AbilityHear(n) => {
                if let Some((value, _)) = voice(self, n) {
                    self.try_voice("capabilities.tryVoice", "voice", value);
                }
            }
            Hit::AbilityVoiceId => self.list_abilities(open, if fill == Fill::Voice { Fill::No } else { Fill::Voice }),
            Hit::AbilityService(i) => {
                if let Some(e) = self.aide.able.services.get(i) {
                    self.aide.act("capabilities.setEnabled", json!({ "id": e["id"], "enabled": e["enabled"] == false }), Ask::Able);
                }
            }
            Hit::AbilityKey => self.list_abilities(open, if fill == Fill::Key { Fill::No } else { Fill::Key }),
            _ => return false,
        }
        true
    }

    /// 第几样能挑哪些、现在挑着的
    pub fn able_offers(&self, i: usize) -> (Vec<Choice>, String) {
        self.aide.able.kinds.get(i).map_or_else(Default::default, |k| (offers(k), text(k, "choice").to_string()))
    }

    pub fn able_assign(&mut self, i: usize, id: &str) {
        if let Some(kind) = self.aide.able.kinds.get(i) {
            self.aide.act("capabilities.setModel", json!({ "kind": kind["kind"], "id": id }), Ask::Able);
        }
    }

    /// 豆包语音的密钥、别的音色填好了
    pub fn save_ability(&mut self) {
        let Some(Page { kind: Kind::Abilities { open, fill }, fields, .. }) = &self.page else { return };
        let (open, fill, typed) = (*open, *fill, fields.first().map_or("", |f| f.text.trim()).to_string());
        if typed.is_empty() {
            return;
        }
        let (method, params) = match open.and_then(|i| self.aide.able.kinds.get(i)) {
            _ if fill == Fill::Key => ("services.install", json!({ "id": "volcspeech", "secret": typed })),
            Some(kind) => ("capabilities.setOption", json!({ "id": kind["voice"]["entry"], "key": "speechVoice", "value": typed })),
            None => return,
        };
        if self.aide.act(method, params, Ask::Able) {
            self.list_abilities(open, Fill::No);
        }
    }

    /// 念话那项展开后，模型下面的一段：选音色。回画到哪了
    fn draw_sounds(&mut self, kind: &Value, fill: bool, [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        if kind["voice"].is_null() {
            let left = self.buttons(x + w, y, &[("去选", look::FILL2, Hit::Settings(Tab::Aide))], clip, quads);
            self.words("本地语音的声音和助手说话用的是同一个", 12.5, false, x, y + 6.0, left - x - 12.0, clip, look::DIM);
            return y + 34.0;
        }
        let (all, at) = timbres(kind);
        let left = self.buttons(x + w, y, &[("填别的", look::FILL2, Hit::AbilityVoiceId)], clip, quads);
        self.words("用哪个声音念，点小三角先听听（要花一句话的钱）", 12.5, false, x, y + 6.0, left - x - 12.0, clip, look::DIM);
        let list: Vec<(&str, &str)> = all.iter().map(|a| (a.0.as_str(), a.1.as_str())).collect();
        let mut y = self.draw_chips(&list, at, [x, y + 36.0, w], Hit::AbilityVoice, Hit::AbilityHear, clip, quads);
        if fill {
            self.draw_field(0, [x, y + 4.0, w - 36.0, 36.0], "那家控制台里写的音色代号", clip, quads);
            self.buttons(x + w, y + 8.0, &[("用它", look::TINT, Hit::SavePage)], clip, quads);
            y += 46.0;
        }
        y + 8.0
    }

    fn sounds_height(&mut self, kind: &Value, fill: bool, w: f32) -> f32 {
        if kind["voice"].is_null() {
            return 34.0;
        }
        let all = timbres(kind).0;
        let names: Vec<&str> = all.iter().map(|a| a.1.as_str()).collect();
        36.0 + self.chips_height(&names, w) + if fill { 46.0 } else { 0.0 } + 8.0
    }

    pub fn draw_abilities(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Abilities { open, fill }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let (open, fill) = (*open, *fill);
        let key = fill == Fill::Key;
        let (x, w, clip) = self.draw_top(area, "看图、画图、语音用哪个", "画图、生视频要花钱；「模型」里加过的那几家自动接上，和 Friday 用的是同一份", &[], quads);
        let (top, bottom) = (clip[1], clip[3]);
        let (kinds, services) = (self.aide.able.kinds.clone(), self.aide.able.services.clone());
        if kinds.is_empty() {
            let note = if self.aide.connected() { "正在问那台…".into() } else { self.aide_note() };
            self.draw_lack(&note, [x, top, w], clip, quads);
            return;
        }
        let speech = self.aide.able.speech();
        let speaks = |k: &Value| k["kind"] == "speech" && !k["current"].is_null();
        let opened = open.and_then(|i| kinds.get(i));
        let sounds = opened.filter(|k| speaks(k)).map_or(0.0, |k| self.sounds_height(k, fill == Fill::Voice, w - 28.0));
        let rows = services.len() + !speech as usize;
        let total = (kinds.len() + rows) as f32 * ROW + sounds + PART + if key { 52.0 } else { 0.0 } + 12.0;
        let shown = |y: f32, h: f32| y + h > top && y < bottom;
        let mut y = top - self.scrolled(top, bottom, total);
        self.card([x, y, w, kinds.len() as f32 * ROW + sounds], f32::INFINITY, clip, quads);
        for (i, k) in kinds.iter().enumerate() {
            let on = open == Some(i) && speaks(k);
            if i > 0 {
                quads.push(Quad::new(x + 14.0, y, w - 28.0, 1.0, rgba(look::FILL2, 1.0), 0.0, clip));
            }
            if shown(y, ROW) {
                let (line, warn) = about(k);
                // 只有自动一项、什么都没接上的，没得挑
                let mut left = x + w - 14.0;
                if offers(k).len() > 1 {
                    left = self.draw_offer([left, y + 11.0], Pref::For(Job::Tool(i)), clip, quads) - 6.0;
                }
                if k["current"].is_null() && !waiting(k) {
                    left = self.buttons(left, y + 11.0, &[("接一家服务", look::FILL3, Hit::NewModel)], clip, quads);
                }
                if speaks(k) {
                    left = self.buttons(left, y + 11.0, &[(if on { "收起" } else { "换声音" }, look::FILL3, Hit::AbilityOpen(i))], clip, quads);
                }
                self.words(text(k, "title"), 14.0, false, x + 14.0, y + 5.0, left - x - 26.0, clip, look::INK);
                self.words(&line, 11.5, false, x + 14.0, y + 26.0, left - x - 26.0, clip, if warn { look::AMBER } else { look::FAINT });
            }
            y += ROW;
            if on {
                y = self.draw_sounds(k, fill == Fill::Voice, [x + 14.0, y, w - 28.0], clip, quads);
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
            self.draw_field(0, [x, y + 10.0, w - 36.0, 36.0], "豆包语音的 API Key，存在那台机器上", clip, quads);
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
        let kind = |choice: &str, current: &Value, note: &str, connected: usize| json!({ "kind": "image", "choice": choice, "current": current, "note": note,
            "connections": vec![json!({}); connected], "candidates": [now] });
        assert_eq!(about(&kind("", &now, "", 1)), ("用着 甲 · m".into(), false));
        assert_eq!(about(&kind("a|m", &now, "", 1)), (String::new(), false));
        assert_eq!(about(&kind("b|x", &now, "选的不在了", 1)), ("选的不在了".into(), true));
        assert_eq!(about(&kind("", &Value::Null, "到 设置 › 服务与密钥 添加", 0)).0, "还没有能用的：接一家服务，或者装本地能力");
        assert_eq!(about(&kind("", &Value::Null, "没认出", 2)).0, "接上的那几家没有能做这个的");
        let mut speech = kind("", &Value::Null, "没认出", 2);
        speech["kind"] = json!("speech");
        assert_eq!(about(&speech).0.contains("系统自带"), crate::mouth::OWN);
        let ids = |choice| offers(&kind(choice, &now, "", 1)).into_iter().map(|c| c.0).collect::<Vec<_>>();
        assert_eq!((ids("a|m"), ids("b|x")), (vec!["".to_string(), "a|m".into()], vec!["".to_string(), "b|x".into(), "a|m".into()]));

        // 音色：代号去掉，填的不在列表里的排前面
        let mut k = kind("", &now, "", 1);
        k["voice"] = json!({ "entry": "a", "value": "m:bella", "choices": [{ "value": "m:anna", "title": "anna 沉稳女声" }, { "value": "m:bella", "title": "bella 激情女声" }, { "value": "alloy", "title": "alloy" }] });
        let (all, at) = timbres(&k);
        assert_eq!((all.iter().map(|a| a.1.as_str()).collect::<Vec<_>>(), at), (vec!["沉稳女声", "激情女声", "alloy"], Some(1)));
        k["voice"]["value"] = json!("S_mine");
        assert_eq!((timbres(&k).0[0].clone(), timbres(&k).1), (("S_mine".into(), "S_mine".into()), Some(0)));
        assert_eq!(timbres(&kind("", &now, "", 1)), (vec![], None));

        let mut a = Able::default();
        a.told(&json!({ "toolModels": [kind("", &Value::Null, "还在拉已添加服务的模型列表", 1)], "entries": [{ "type": "power" }, { "type": "volcengineSpeech" }] }));
        assert!(a.due.is_some() && a.speech() && a.services.len() == 1);
        a.told(&json!({ "toolModels": [kind("", &now, "", 1)], "entries": [] }));
        assert!(a.due.is_none() && !a.speech());
        // 存密钥回的是空的：再要一份，原来的留着
        a.told(&json!({}));
        assert!(a.due.is_some() && a.kinds.len() == 1);
        // 等久了：不再写「正在看」，还接着问
        let slow = json!({ "toolModels": [{ "current": null, "note": "还在拉已添加服务的模型列表", "connections": [{}] }], "entries": [] });
        a.since = None;
        a.told(&slow);
        assert!(about(&a.kinds[0]).0.starts_with("正在看"));
        a.since = Instant::now().checked_sub(LONG * 2);
        a.told(&slow);
        assert!(about(&a.kinds[0]).0.contains("没回话") && a.due.is_some());
    }
}
