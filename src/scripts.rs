//! 设置 › 扩展 里的脚本工具：一段 Python / Bash / Node，模型当工具用。多半是智能体自己写的，这里能看、改、关、删，也能自己写一个。
//! 存在大脑那台、由 edith-friday 管（和 Friday 是同一份），走助手那条连接。每次保存都在那台上跑一遍，跑通了才开着。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::composer::{Composer, Go};
use crate::gfx::{NO_CLIP, Quad};
use crate::pages::{Kind, Page};
use crate::{Hit, State, look, wrap};

const ROW: f32 = crate::settings::ROW;
const PART: f32 = 46.0;
/// 填的那几项。名字放最后：改的时候没有它
const ABOUT: usize = 0;
const CODE: usize = 1;
const TAKES: usize = 2;
const TRY: usize = 3;
const NAME: usize = 4;

const LANGUAGES: [(&str, &str, &str); 3] = [
    ("python", "Python", "参数是一段 JSON，从标准输入读；结果写到标准输出\n如：args = json.load(sys.stdin)；print(args[\"text\"])"),
    ("bash", "Bash", "参数是一段 JSON，从标准输入读；结果写到标准输出\n如：input=$(cat)"),
    ("node", "Node", "参数是一段 JSON，从标准输入读；结果写到标准输出\n如：const args = JSON.parse(require(\"fs\").readFileSync(0))"),
];

/// 让它干什么；Mac 上、装了 bwrap 的 Linux 上没许的真的做不成
const ALLOWED: [(&str, &str); 4] = [("readOnly", "只看"), ("network", "上网"), ("writeFiles", "写文件"), ("execute", "什么都行")];

/// 写着、改着的那个
#[derive(Default)]
pub struct Script {
    /// 叫什么；空的是新写的
    pub name: String,
    language: &'static str,
    allowed: &'static str,
    /// 以前的几版，新的在前
    before: Vec<Value>,
    /// 跑了一遍：通了没有、输出了什么
    ran: Option<(bool, String)>,
}

/// 那头回来的
pub enum News {
    Saved(Result<Value, String>),
    Before(String, Vec<Value>),
}

fn known<const N: usize>(all: [&'static str; N], v: &Value) -> &'static str {
    all.into_iter().find(|k| v == k).unwrap_or(all[0])
}

/// 一个现在怎么样：小标记、说明、要不要标红
fn about(t: &Value) -> (String, String, bool) {
    let s = |key: &str| t[key].as_str().unwrap_or("");
    let plugin = if s("plugin").is_empty() { String::new() } else { format!("插件 {}", s("plugin")) };
    let failed = t["hasLastTest"] == true && t["lastTest"]["passed"] == false;
    let tag = match (t["enabled"] == false, failed) {
        (true, true) => "没跑通，关着".into(),
        (true, false) => "关着".into(),
        _ if plugin.is_empty() => t["languageTitle"].as_str().unwrap_or("").to_string(),
        _ => plugin,
    };
    let title = Some(s("title")).filter(|title| !title.is_empty() && *title != s("name")).map(|title| format!("{title} · ")).unwrap_or_default();
    (tag, format!("{title}{}", s("description").split_whitespace().collect::<Vec<_>>().join(" ")), failed)
}

impl State {
    /// 有这一节：edith-friday 说了有哪些
    pub fn scripts_height(&self) -> f32 {
        self.aide.scripts.as_ref().map_or(0.0, |all| PART + if all.is_empty() { 34.0 } else { all.len() as f32 * ROW })
    }

    /// 它是不是这一节里列过的（大脑列工具时也有它，不列两遍）
    pub fn is_script(&self, tool: &str) -> bool {
        tool.strip_prefix("friday__").is_some_and(|name| self.aide.scripts.iter().flatten().any(|t| t["name"] == name))
    }

    pub fn draw_scripts(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(all) = self.aide.scripts.clone() else { return };
        self.words("脚本工具", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        self.buttons(x + w, y + 8.0, &[("写一个", look::TINT, Hit::NewScript)], clip, quads);
        y += PART;
        if all.is_empty() {
            self.words("还没有。一段小程序当工具用；智能体缺哪样会自己写一个，也能让它写", 12.5, false, x, y, w, clip, look::FAINT);
        }
        self.card([x, y, w, all.len() as f32 * ROW], ROW, clip, quads);
        for (i, t) in all.iter().enumerate() {
            let ry = y + i as f32 * ROW;
            if ry + ROW <= clip[1] || ry >= clip[3] {
                continue;
            }
            let (tag, note, failed) = about(t);
            let off = t["enabled"] == false;
            let turn = if off { "打开" } else { "关掉" };
            let buttons = if t["plugin"].as_str().is_some_and(|p| !p.is_empty()) {
                Vec::new()
            } else {
                vec![("删掉", look::FILL3, Hit::RemoveScript(i)), (turn, look::FILL3, Hit::SwitchScript(i))]
            };
            let open = if buttons.is_empty() { Hit::ScriptFile(i) } else { Hit::EditScript(i) };
            self.hit_in([x + 4.0, ry + 3.0, w - 8.0, ROW - 6.0], clip, open);
            self.draw_row(x, ry, w, t["name"].as_str().unwrap_or(""), (&tag, if failed { look::AMBER } else { look::DIM }), (&note, look::FAINT), off, false, &buttons, clip, quads);
        }
    }

    fn open_script(&mut self, old: Option<Value>) {
        self.brain.page_error.clear();
        let t = old.unwrap_or(Value::Null);
        let new = t.is_null();
        let name = t["name"].as_str().unwrap_or("").to_string();
        let ran = (t["hasLastTest"] == true).then(|| (t["lastTest"]["passed"] == true, t["lastTest"]["output"].as_str().unwrap_or("").to_string()));
        let mut p = Page::new(Kind::Script(Box::new(Script { name: name.clone(), ran, ..Script::default() })));
        p.fields = (0..if new { 5 } else { 4 }).map(|i| Composer::new(&mut self.text.fs, if i == CODE || i == TAKES { 13.0 } else { 14.0 })).collect();
        for i in [CODE, TAKES] {
            p.fields[i].wide = Some(560.0);
        }
        p.focus = if new { NAME } else { CODE };
        self.sheet(p);
        self.fill_script(&t);
        if new {
            let page = self.page.as_mut().unwrap();
            page.fields[TAKES].set("{ \"type\": \"object\", \"properties\": { \"text\": { \"type\": \"string\", \"description\": \"要处理的字\" } } }");
            page.fields[TRY].set("{ \"text\": \"hello\" }");
        }
        self.aide.opened = None;
    }

    /// 把这一版填进去
    fn fill_script(&mut self, t: &Value) {
        let Some(Page { kind: Kind::Script(script), fields, .. }) = self.page.as_mut() else { return };
        script.language = known(LANGUAGES.map(|l| l.0), &t["language"]);
        script.allowed = known(ALLOWED.map(|a| a.0), &t["permission"]);
        for (i, key) in [(ABOUT, "description"), (CODE, "code"), (TAKES, "parametersText"), (TRY, "testArgumentsText")] {
            let text = t[key].as_str().unwrap_or("");
            // 框小，放不下排好版的
            let line = serde_json::from_str::<Value>(text).ok().filter(|_| i == TRY || i == TAKES).map(|v| v.to_string());
            fields[i].set(line.as_deref().unwrap_or(text));
            fields[i].go(Go::Start, false);
        }
    }

    pub fn save_script(&mut self) {
        let Some(Page { kind: Kind::Script(script), fields, .. }) = self.page.as_ref().filter(|_| !self.aide.busy) else { return };
        let at = |i: usize| fields.get(i).map_or("", |f| f.text.trim()).to_string();
        let new = script.name.is_empty();
        let name = if new { at(NAME) } else { script.name.clone() };
        let taken = new && self.aide.scripts.iter().flatten().any(|t| t["name"] == name.as_str());
        let short = !name.starts_with(|c: char| c.is_ascii_lowercase()) || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') || !(3..=41).contains(&name.len());
        self.brain.page_error = match () {
            _ if new && short => "名字用小写字母开头，只有小写字母、数字、下划线，3 到 41 个字".into(),
            _ if taken => format!("已经有 {name} 了"),
            _ if at(ABOUT).is_empty() => "写一句它做什么：模型照着这句决定用不用".into(),
            _ if at(CODE).is_empty() => "还没写代码".into(),
            _ => String::new(),
        };
        if !self.brain.page_error.is_empty() {
            return;
        }
        let mut manifest = json!({
            "name": name, "description": at(ABOUT), "language": script.language, "permission": script.allowed,
            "parametersText": if at(TAKES).is_empty() { "{}".into() } else { at(TAKES) }, "testArgumentsText": at(TRY),
        });
        if new {
            manifest["title"] = json!(name);
        }
        // 代码的头尾照写的留着
        let params = json!({ "manifest": manifest, "code": fields[CODE].text });
        self.aide.busy = self.aide.act("tools.saveScript", params, Ask::ScriptSave(name));
    }

    pub fn follow_script(&mut self) {
        self.hear_script();
        // 以前的几版：打开了、又存了一版、断过，都要一遍
        let name = match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Script(script)) if self.aide.connected() => Some(script.name.clone()).filter(|name| !name.is_empty() && self.aide.opened.as_ref() != Some(name)),
            _ => None,
        };
        if let Some(name) = name {
            self.aide.opened = Some(name.clone());
            self.aide.ask("tools.scriptVersions", json!({ "name": name }), Ask::ScriptBefore(name));
        }
    }

    fn hear_script(&mut self) {
        let Some(news) = self.aide.ran.take() else { return };
        let Some(Kind::Script(script)) = self.page.as_mut().map(|p| &mut p.kind) else {
            self.aide.busy &= !matches!(news, (_, News::Saved(_)));
            return;
        };
        match news {
            (name, News::Before(of, all)) if of == script.name && name == of => script.before = all,
            (_, News::Before(..)) => {}
            (name, News::Saved(r)) => {
                self.aide.busy = false;
                match r {
                    Err(e) => self.brain.page_error = e,
                    Ok(v) => {
                        script.ran = Some((v["passed"] == true, v["summary"].as_str().unwrap_or("").into()));
                        script.name = name;
                        let p = self.page.as_mut().unwrap();
                        p.fields.truncate(NAME);
                        p.focus = p.focus.min(NAME - 1);
                        self.aide.opened = None;
                    }
                }
            }
        }
    }

    pub fn press_script(&mut self, hit: Hit) -> bool {
        let nth = |st: &State, i: usize| st.aide.scripts.as_ref().and_then(|all| all.get(i)).cloned();
        match hit {
            Hit::NewScript => self.open_script(None),
            Hit::EditScript(i) => {
                if let Some(t) = nth(self, i) {
                    self.open_script(Some(t));
                }
            }
            Hit::ScriptFile(i) => {
                if let Some(path) = nth(self, i).and_then(|t| t["entry"].as_str().map(str::to_string)) {
                    self.view_file(&path);
                }
            }
            Hit::SwitchScript(i) => {
                if let Some(t) = nth(self, i) {
                    self.aide.tell("改开关", "tools.setEnabled", json!({ "name": t["name"], "enabled": t["enabled"] == false }));
                }
            }
            Hit::RemoveScript(i) => {
                if let Some(t) = nth(self, i) {
                    self.aide.tell("删", "tools.deleteScript", json!({ "name": t["name"] }));
                }
            }
            Hit::ScriptIn(to) | Hit::ScriptMay(to) => {
                if let Some(Kind::Script(script)) = self.page.as_mut().map(|p| &mut p.kind) {
                    *(if matches!(hit, Hit::ScriptIn(_)) { &mut script.language } else { &mut script.allowed }) = to;
                }
            }
            Hit::ScriptBefore(i) => {
                let old = match self.page.as_ref().map(|p| &p.kind) {
                    Some(Kind::Script(script)) => script.before.get(i).cloned(),
                    _ => None,
                };
                if let Some(old) = old {
                    self.fill_script(&old);
                }
            }
            _ => return false,
        }
        true
    }

    pub fn draw_script_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Script(script)) = self.page.as_ref().map(|p| &p.kind) else { return };
        let (name, language, allowed, ran) = (script.name.clone(), script.language, script.allowed, script.ran.clone());
        let before: Vec<String> = script.before.iter().take(4).map(|v| format!("第 {} 版", v["version"])).collect();
        let title = if name.is_empty() { "写一个脚本工具" } else { &name };
        let (x, w, mut y) = self.draw_head(area, 640.0, title, "模型照说明决定用不用。每次保存都在那台机器上跑一遍，跑通了才开着", quads);
        let left = 78.0;
        let (bx, bw) = (x + left, w - left);
        if name.is_empty() {
            self.words("名字", 13.0, false, x, y + 9.0, left, NO_CLIP, look::SOFT);
            self.draw_field(NAME, [bx, y, bw, 36.0], "如 count_words", NO_CLIP, quads);
            y += 44.0;
        }
        self.words("做什么", 13.0, false, x, y + 9.0, left, NO_CLIP, look::SOFT);
        self.draw_field(ABOUT, [bx, y, bw, 36.0], "如：数一段字里有几个词", NO_CLIP, quads);
        y += 44.0;
        self.words("用什么写", 13.0, false, x, y + 5.0, left, NO_CLIP, look::SOFT);
        let all = LANGUAGES.map(|(key, label, _)| (label, key == language, Hit::ScriptIn(key)));
        self.picks(&all, [bx, y, bw], NO_CLIP, quads);
        let all = ALLOWED.map(|(key, label)| (label, key == allowed, Hit::ScriptMay(key)));
        let half = bx + 240.0;
        self.words("许它", 13.0, false, half, y + 5.0, 40.0, NO_CLIP, look::SOFT);
        y = self.picks(&all, [half + 40.0, y, x + w - half - 40.0], NO_CLIP, quads);

        // 下面留给参数、试跑、按钮和跑的结果
        let h = (area[1] + area[3] - y - 240.0).max(72.0);
        self.words("代码", 13.0, false, x, y + 9.0, left, NO_CLIP, look::SOFT);
        let hint = LANGUAGES.iter().find(|l| l.0 == language).map_or("", |l| l.2);
        self.draw_wide(CODE, bx, y, bw, h, hint, quads);
        y += h + 8.0;
        self.words("要哪些参数", 13.0, false, x, y + 9.0, left, NO_CLIP, look::SOFT);
        self.draw_wide(TAKES, bx, y, bw, 58.0, "JSON Schema；空着就是不用参数", quads);
        y += 66.0;
        self.words("拿什么试", 13.0, false, x, y + 9.0, left, NO_CLIP, look::SOFT);
        self.draw_field(TRY, [bx, y, bw, 36.0], "保存时用这段 JSON 当参数跑一遍", NO_CLIP, quads);
        y += 46.0;
        let label = if self.aide.busy { "正在跑…" } else { "保存并跑一遍" };
        let r = self.button(bx, y, label, look::TINT, look::INK, Hit::SavePage, quads);
        self.button(bx + r[2] + 8.0, y, "返回", look::FILL2, look::SOFT, Hit::BackToList, quads);
        if !before.is_empty() {
            let all: Vec<_> = before.iter().enumerate().map(|(i, label)| (label.as_str(), look::FILL1, Hit::ScriptBefore(i))).collect();
            let from = self.buttons(x + w, y, &all, NO_CLIP, quads);
            self.text_right("换回", from - 2.0, y + 6.0, NO_CLIP, look::FAINT);
        }
        y += 38.0;
        if !self.brain.page_error.is_empty() {
            self.draw_page_error(bx, y, bw);
        } else if let Some((passed, out)) = ran {
            let (head, color) = if passed { ("跑通了：", look::SOFT) } else { ("没跑通，先关着：", look::RED) };
            let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
            let lines = wrap(&format!("{head}{out}"), 12.5, bw);
            // 出错的话最要紧的在最后
            let from = if passed { 0 } else { lines.len().saturating_sub(3) };
            for (i, line) in lines[from..].iter().take(3).enumerate() {
                self.words(line, 12.5, false, bx, y + i as f32 * 18.0, bw, NO_CLIP, color);
            }
        }
    }

    /// 光标在写代码、写参数的框里（回车是换行）
    pub fn in_script(&self, focus: usize) -> bool {
        matches!(focus, CODE | TAKES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_a_script_is_doing() {
        let t = |more: Value| {
            let mut t = json!({ "name": "count_words", "title": "数词", "description": "数一段字\n里有几个词", "languageTitle": "Python", "plugin": "", "enabled": true });
            t.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            about(&t)
        };
        assert_eq!(t(json!({})), ("Python".into(), "数词 · 数一段字 里有几个词".into(), false));
        assert_eq!(t(json!({ "enabled": false, "title": "count_words" })), ("关着".into(), "数一段字 里有几个词".into(), false));
        assert_eq!(t(json!({ "enabled": false, "hasLastTest": true, "lastTest": { "passed": false } })).0, "没跑通，关着");
        assert_eq!(t(json!({ "plugin": "words" })).0, "插件 words");
        assert_eq!((known(ALLOWED.map(|a| a.0), &json!("network")), known(ALLOWED.map(|a| a.0), &Value::Null)), ("network", "readOnly"));
    }
}
