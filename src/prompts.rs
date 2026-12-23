//! 设置 › 智能体 › 提示词：改过的每一版（人改的、智能体改的、采用了建议的），看那一版改了什么、退回去、恢复成自带的；
//! 拿评测集比现在的和上一版。文件和历史都在 edith-friday 那头（`prompts.*`，和 Friday 是同一份），走助手那条连接。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::gfx::{Quad, rgba};
use crate::improve::{LINE, Line, changed};
use crate::proto::text;
use crate::pages::{Kind, Page};
use crate::{Hit, State, look};

const ROW: f32 = crate::settings::ROW;
const PART: f32 = 46.0;
const NOTE: f32 = 26.0;
/// 先列几版
const FEW: usize = 6;

#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Do {
    Open,
    Auto,
    Bundled,
    /// 装好 git 了，再看一遍
    Recheck,
    Evaluate,
    All,
    Show(usize),
    Back(usize),
}

#[derive(Default)]
pub struct Shown {
    all: bool,
    /// 看着哪一版改了什么、折成多宽的行（还没回来是 None）
    open: Option<String>,
    laid: Option<(f32, Vec<Line>)>,
}

fn history(state: &Value) -> Vec<Value> {
    state["history"].as_array().cloned().unwrap_or_default()
}

fn list(state: &Value, key: &str) -> Vec<String> {
    state[key].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect()
}

/// 「智能体」那页的一行写什么、要不要标黄
fn brief(state: &Value) -> (String, bool) {
    let (all, bad) = (history(state), list(state, "problems").len());
    match () {
        _ if text(state, "directory").is_empty() => ("和它说过一句话以后才有".into(), false),
        _ if bad > 0 => (format!("有 {bad} 处改坏了，先用着自带的"), true),
        _ if state["gitAvailable"] == false => ("那台没有 git，改过的记不下来、退不回去".into(), true),
        _ if all.len() < 2 => ("没改过，用的是自带的".into(), false),
        _ => (format!("有 {} 版，现在是：{}", all.len(), text(&all[0], "message")), false),
    }
}

/// 评测那行的第二行
fn scores(eval: &Value) -> (String, bool) {
    let n = eval["caseCount"].as_u64().unwrap_or(0);
    let runs = eval["runs"].as_array().cloned().unwrap_or_default();
    match () {
        _ if eval["running"] == true => (if text(eval, "progress").is_empty() { "正在评测…" } else { text(eval, "progress") }.into(), false),
        _ if n == 0 => ("还没有题：被追问过的事，过半天会自己收进来".into(), false),
        _ if !text(eval, "lastError").is_empty() => (text(eval, "lastError").into(), true),
        _ if runs.is_empty() => (format!("{n} 道题，现在的和上一版各答一遍，要花些额度"), false),
        // 新的在前；一次评两版，先评的是现在的
        _ => (runs.iter().take(2).rev().map(|r| format!("{} {}", text(r, "version"), text(r, "text"))).collect::<Vec<_>>().join("；"), false),
    }
}

impl State {
    fn prompted(&mut self) -> Option<&mut Shown> {
        match self.page.as_mut().map(|p| &mut p.kind) {
            Some(Kind::Prompts(shown)) => Some(shown),
            _ => None,
        }
    }

    /// 问着「退回」的是哪一版（0 是恢复自带的）
    pub fn prompt_version(&self, i: usize) -> Option<String> {
        match i {
            0 => Some("自带的".into()),
            i => self.aide.prompts["history"].get(i - 1).map(|v| text(v, "id").to_string()),
        }
    }

    pub fn press_prompts(&mut self, hit: Hit) -> bool {
        let Hit::Prompts(what) = hit else { return false };
        let id = |st: &State, i: usize| text(&st.aide.prompts["history"][i], "id").to_string();
        let (method, params) = match what {
            Do::Open => {
                self.brain.page_error.clear();
                self.sheet(Page::new(Kind::Prompts(Shown::default())));
                return true;
            }
            Do::All => {
                if let Some(shown) = self.prompted() {
                    shown.all = !shown.all;
                }
                return true;
            }
            Do::Show(i) => {
                let id = id(self, i);
                let Some(shown) = self.prompted() else { return true };
                shown.laid = None;
                shown.open = Some(id.clone()).filter(|id| shown.open.as_ref() != Some(id));
                if shown.open.is_some() {
                    self.aide.ask("prompts.changes", json!({ "id": id }), Ask::PromptChanges(id));
                }
                return true;
            }
            Do::Auto => ("prompts.setAutoRollback", json!({ "value": self.aide.prompts["autoRollback"] != true })),
            Do::Bundled => ("prompts.restoreBundled", json!({})),
            Do::Recheck => ("prompts.recheck", json!({})),
            Do::Evaluate => ("prompts.evaluate", json!({})),
            Do::Back(i) => ("prompts.rollback", json!({ "id": id(self, i) })),
        };
        self.brain.page_error.clear();
        self.aide.ask(method, params, Ask::Prompts);
        self.unconfirm();
        true
    }

    /// 「智能体」那页底下的一行
    pub fn draw_prompts_row(&mut self, x: f32, y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let known = self.aide.prompts.is_object();
        let (about, warn) = match known {
            true => brief(&self.aide.prompts),
            false => (self.improve_note(), false),
        };
        let all: &[(&str, u32, Hit)] = if known { &[("看看", look::FILL3, Hit::Prompts(Do::Open))] } else { &[] };
        self.draw_row(x, y, w, "提示词", ("", look::DIM), (&about, if warn { look::AMBER } else { look::FAINT }), false, true, all, clip, quads);
    }

    pub fn draw_prompts(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "提示词", "怎么做事、每样工具怎么用都写在这里，你和智能体都能直接改，下一句话起生效；每改一次记一版", quads);
        let top = self.draw_page_error(x, y, w);
        let bottom = area[1] + area[3] - 12.0;
        let clip = [area[0], top, area[0] + area[2], bottom];
        let state = self.aide.prompts.clone();
        let versions = history(&state);
        let (git, busy) = (state["gitAvailable"] != false, state["busy"] == true);
        let confirm = self.page.as_ref().and_then(|p| p.confirm);
        let got = self.aide.prompt_changes.take();
        let Some(shown) = self.prompted() else { return };
        if let Some((id, changes)) = got
            && shown.open.as_ref() == Some(&id)
        {
            let mut laid = changed(&changes, w - 56.0);
            if laid.is_empty() {
                laid.push((' ', "这一版没改到字".into(), false));
            }
            shown.laid = Some((w, laid));
        }
        // 窗口宽度变了：再要一份重新折
        let again = shown.open.clone().filter(|_| shown.laid.as_ref().is_some_and(|l| l.0 != w));
        let (all, open) = (shown.all, shown.open.clone());
        let laid = shown.laid.take().map_or_else(|| vec![(' ', "正在看…".to_string(), false)], |l| l.1);
        if let Some(id) = again {
            self.aide.ask("prompts.changes", json!({ "id": id }), Ask::PromptChanges(id));
        }

        // 要人知道的：改坏的、新版本没盖掉的、没成的
        let mut notes: Vec<(String, u32)> = list(&state, "problems").into_iter().map(|t| (t, look::AMBER)).collect();
        let kept = list(&state, "keptLocal");
        if !kept.is_empty() {
            notes.push((format!("新版本也改了这几段，留着你改过的：{}", kept.join("、")), look::DIM));
        }
        notes.extend(Some(text(&state, "lastError").to_string()).filter(|t| !t.is_empty()).map(|t| (t, look::RED)));

        let count = if all { versions.len() } else { versions.len().min(FEW) };
        let body = |v: &Value| if open.is_some() && open.as_deref() == v["id"].as_str() { laid.len() as f32 * LINE + 16.0 } else { 0.0 };
        let tall: f32 = versions[..count].iter().map(|v| ROW + body(v)).sum();
        let total = ROW * 3.0 + notes.len() as f32 * NOTE + PART + if git { tall } else { ROW } + 16.0;
        let mut y = top - self.scrolled(top, bottom, total);

        self.card([x, y, w, ROW * 3.0], ROW, clip, quads);
        let (asked, all_buttons): (bool, Vec<(&str, u32, Hit)>) = match confirm {
            Some(0) => (true, vec![("都换成自带的", look::RED_BG, Hit::Prompts(Do::Bundled)), ("不了", look::FILL3, Hit::Unconfirm)]),
            _ if busy || versions.len() < 2 && git => (false, vec![]),
            _ => (false, vec![("恢复成自带的…", look::FILL3, Hit::Confirm(0))]),
        };
        // 没有 git 就没留底
        let about = match (asked, git) {
            (true, true) => ("现在的会留着一版，还退得回来", look::SOFT),
            (true, false) => ("没有 git，改过的都没了，找不回来", look::AMBER),
            _ => (text(&state, "directory"), look::FAINT),
        };
        self.draw_row(x, y, w, "放在哪", (if busy { "正在换" } else { "" }, look::DIM), about, false, asked || !busy, &all_buttons, clip, quads);
        y += ROW;
        let auto = state["autoRollback"] == true;
        let note = text(&state, "autoRollbackNote");
        let (about, color) = if note.is_empty() { ("一次做成的明显少了、追问明显多了，就自己退回去", look::FAINT) } else { (note, look::AMBER) };
        self.draw_row(x, y, w, "变差了自动退回上一版", (if auto { "" } else { "关着" }, look::DIM), (about, color), !auto, true, &[if auto { ("关掉", look::FILL3, Hit::Prompts(Do::Auto)) } else { ("打开", look::TINT, Hit::Prompts(Do::Auto)) }], clip, quads);
        y += ROW;
        let eval = &state["eval"];
        let (about, warn) = scores(eval);
        let can = eval["running"] != true && eval["caseCount"].as_u64().unwrap_or(0) > 0;
        let run: &[(&str, u32, Hit)] = if can { &[("比一比", look::FILL3, Hit::Prompts(Do::Evaluate))] } else { &[] };
        self.draw_row(x, y, w, "现在的和上一版哪个好", ("", look::DIM), (&about, if warn { look::AMBER } else { look::FAINT }), false, true, run, clip, quads);
        y += ROW;
        for (note, color) in &notes {
            self.words(note, 12.0, false, x + 2.0, y + 8.0, w - 4.0, clip, *color);
            y += NOTE;
        }

        self.words(&if git { format!("改过的 {} 版", versions.len()) } else { "改过的".into() }, 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        if git && versions.len() > FEW {
            self.buttons(x + w, y + 8.0, &[(if all { "收起" } else { "都列出来" }, look::FILL3, Hit::Prompts(Do::All))], clip, quads);
        }
        y += PART;
        if !git {
            self.card([x, y, w, ROW], ROW, clip, quads);
            self.draw_row(x, y, w, "那台没有 git", ("", look::DIM), ("装上以后每改一次都记得住、退得回去。可以在对话里让它装", look::AMBER), false, true, &[("装好了", look::FILL3, Hit::Prompts(Do::Recheck))], clip, quads);
        } else {
            self.card([x, y, w, tall], f32::INFINITY, clip, quads);
        }
        for (i, v) in versions[..count].iter().enumerate().filter(|_| git) {
            if i > 0 {
                quads.push(Quad::new(x + 14.0, y, w - 28.0, 1.0, rgba(look::FILL2, 1.0), 0.0, clip));
            }
            let more = body(v);
            if y + ROW > top && y < bottom {
                // 最早的那版没有上一版可比
                let first = i + 1 == versions.len();
                let asked = confirm == Some(i + 1);
                let mut act = Vec::new();
                if asked {
                    act.extend([("退回去", look::TINT, Hit::Prompts(Do::Back(i))), ("不了", look::FILL3, Hit::Unconfirm)]);
                } else {
                    if !first {
                        act.push((if more > 0.0 { "收起" } else { "看改动" }, look::FILL3, Hit::Prompts(Do::Show(i))));
                    }
                    if i > 0 && !busy {
                        act.push(("退回这版…", look::FILL3, Hit::Confirm(i + 1)));
                    }
                }
                let mut about = format!("{} · {}", text(v, "time"), text(v, "shortID"));
                if let Some(score) = crate::marks::of(&self.aide.marks, text(v, "shortID")) {
                    about += &format!(" · 30 天 {score}");
                }
                self.draw_row(x, y, w, text(v, "message"), (if i == 0 { "现在用的" } else { "" }, look::DIM), (&about, look::FAINT), false, asked || more > 0.0, &act, clip, quads);
            }
            y += ROW;
            if more > 0.0 {
                self.draw_lines(&laid, x + 14.0, y + 2.0, w - 28.0, clip, quads);
                y += more;
            }
        }
        if let Some(shown) = self.prompted()
            && laid.first().is_some_and(|l| l.1 != "正在看…")
        {
            shown.laid = Some((w, laid));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_where_the_prompts_are() {
        let v = |m: &str| json!({ "id": m, "message": m });
        let state = |history: Value, git: bool, problems: Value| json!({ "directory": "/p", "gitAvailable": git, "history": history, "problems": problems });
        assert_eq!(brief(&json!({ "directory": "" })), ("和它说过一句话以后才有".into(), false));
        assert_eq!(brief(&state(json!([v("自带")]), true, json!([]))).0, "没改过，用的是自带的");
        assert_eq!(brief(&state(json!([v("改了 1 段"), v("自带")]), true, json!([]))).0, "有 2 版，现在是：改了 1 段");
        assert!(brief(&state(json!([]), false, json!([]))).1);
        assert_eq!(brief(&state(json!([v("a"), v("b")]), true, json!(["x"]))), ("有 1 处改坏了，先用着自带的".into(), true));

        let run = |v: &str| json!({ "version": v, "text": "过 1/2 · 平均 6.0 分" });
        assert!(scores(&json!({ "caseCount": 0 })).0.starts_with("还没有题"));
        assert_eq!(scores(&json!({ "caseCount": 2, "running": true, "progress": "评测 a：1/2" })).0, "评测 a：1/2");
        assert_eq!(scores(&json!({ "caseCount": 2, "runs": [run("旧"), run("新"), run("更早")] })).0, "新 过 1/2 · 平均 6.0 分；旧 过 1/2 · 平均 6.0 分");
        assert!(scores(&json!({ "caseCount": 2, "lastError": "没有可用的模型，评测不了" })).1);
    }
}
