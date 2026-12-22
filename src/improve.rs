//! 设置 › 智能体 › 自我改进：每天看一次最近哪里没做好、改几段提示词（填了源码目录也提改代码的），等人点头才用。
//! 开着没有、用哪个模型、提了什么都在 edith-friday 那头（`improve.*`，和 Friday 是同一份），走助手那条连接；变了它自己推过来。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::composer::Composer;
use crate::diff::{self, Row};
use crate::gfx::{Quad, rgba};
use crate::pages::{Kind, Page};
use crate::{Hit, State, look, wrap};

const ROW: f32 = crate::settings::ROW;
const PICK: f32 = 36.0;
const PART: f32 = 46.0;
pub const LINE: f32 = 20.0;
const SIZE: f32 = 12.5;
/// 问「推送」「丢掉」时从这里数第几条
const PUSH: usize = 1 << 20;
const DROP: usize = 1 << 21;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Open,
    Turn,
    Run,
    /// 改改它自己
    Itself,
    Models,
    Model(usize),
    Repo,
    Show(usize),
    Old,
    Accept(usize),
    Dismiss(usize),
    Push(usize),
    Discard(usize),
}

/// 页上展开着什么
#[derive(Default)]
pub struct Shown {
    models: bool,
    repo: bool,
    old: bool,
    /// 看着哪条的改动、按这个样子折好的行
    open: Option<String>,
    laid: (String, Vec<Line>),
}

/// 改动里的一行：加的 +、删的 −、小标题 #、说明（空格）；是不是折下来的
pub type Line = (char, String, bool);

pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn flat(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 还要人看的、还在做的
fn active(p: &Value) -> bool {
    ["pending", "working", "branch", "blocked"].contains(&text(p, "status"))
}

fn proposals(state: &Value) -> Vec<Value> {
    state["proposals"].as_array().cloned().unwrap_or_default()
}

/// 小标记：改的是什么、到哪一步了
fn tag(p: &Value) -> String {
    // 改代码的，标题里已经写了
    let what = if text(p, "kind") == "self" { "改它自己 · " } else { "" };
    format!("{what}{}", text(p, "statusLabel"))
}

/// 第二行：等人看的说为什么改，别的说结果
fn detail(p: &Value) -> String {
    let said = if text(p, "status") == "pending" && !text(p, "diagnosis").is_empty() { text(p, "diagnosis") } else if text(p, "note").is_empty() { text(p, "evalText") } else { text(p, "note") };
    [text(p, "time"), &flat(said)].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn put(out: &mut Vec<Line>, w: f32, mark: char, t: &str) {
    out.extend(wrap(t, SIZE, w).into_iter().enumerate().map(|(n, l)| (mark, l, n > 0)));
}

/// 改了哪几段、每段加了删了什么（{key, reason, before, after}），折成这么宽
pub fn changed(changes: &Value, w: f32) -> Vec<Line> {
    let mut out = Vec::new();
    for c in changes.as_array().into_iter().flatten() {
        put(&mut out, w, '#', &[text(c, "key"), text(c, "reason")].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("："));
        // 都补上最后的换行：不然后面加了几行，原来的末行也算改过
        for row in diff::rows(&format!("{}\n", text(c, "before")), &format!("{}\n", text(c, "after"))) {
            match row {
                Row::Gap(n) => put(&mut out, w, '…', &format!("… {n} 行没变")),
                Row::Same(_, t) => put(&mut out, w, ' ', &t),
                Row::Add(_, t) => put(&mut out, w, '+', &t),
                Row::Del(_, t) => put(&mut out, w, '−', &t),
            }
        }
    }
    out
}

/// 点开后的内容，折成这么宽
fn lines(p: &Value, w: f32) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut put = |mark: char, t: &str| put(&mut out, w, mark, t);
    put(' ', text(p, "diagnosis"));
    if text(p, "kind") == "code" {
        let files: Vec<&str> = p["files"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let place = if text(p, "branch").is_empty() { String::new() } else { format!("{}\n{}", text(p, "branch"), text(p, "worktree")) };
        for (title, body) in [("要做的", text(p, "task")), ("分支", &place), ("改了", &files.join("\n")), ("它最后说", text(p, "reply")), ("现在", text(p, "note"))] {
            if !body.is_empty() {
                put('#', title);
                put(' ', body);
            }
        }
        return out;
    }
    put(' ', text(p, "evalText"));
    out.extend(changed(&p["changes"], w));
    out
}

impl State {
    fn unfolded(&mut self) -> Option<&mut Shown> {
        match self.page.as_mut().map(|p| &mut p.kind) {
            Some(Kind::Improve(shown)) => Some(shown),
            _ => None,
        }
    }

    /// 第几条建议是谁（问着「推送」的时候列表变了就不算）
    pub fn proposal(&self, i: usize) -> Option<String> {
        let i = if i >= DROP { i - DROP } else { i.checked_sub(PUSH)? };
        self.aide.improve["proposals"].get(i).map(|p| text(p, "id").to_string())
    }

    pub fn press_improve(&mut self, hit: Hit) -> bool {
        let Hit::Improve(what) = hit else { return false };
        let id = |st: &State, i: usize| json!({ "id": st.aide.improve["proposals"][i]["id"] });
        let (method, params) = match what {
            Do::Open => {
                self.brain.page_error.clear();
                self.sheet(Page::new(Kind::Improve(Shown::default())));
                return true;
            }
            Do::Models | Do::Old | Do::Show(_) => {
                let key = if let Do::Show(i) = what { text(&self.aide.improve["proposals"][i], "id").to_string() } else { String::new() };
                if let Some(shown) = self.unfolded() {
                    match what {
                        Do::Models => shown.models = !shown.models,
                        Do::Old => shown.old = !shown.old,
                        _ => shown.open = Some(key).filter(|k| shown.open.as_ref() != Some(k)),
                    }
                }
                return true;
            }
            Do::Repo => {
                let mut field = Composer::new(&mut self.text.fs, 14.0);
                field.set(text(&self.aide.improve, "repository"));
                if let Some(p) = self.page.as_mut()
                    && let Kind::Improve(shown) = &mut p.kind
                {
                    shown.repo = !shown.repo;
                    p.fields = if shown.repo { vec![field] } else { Vec::new() };
                    p.focus = 0;
                }
                return true;
            }
            Do::Turn => ("improve.setEnabled", json!({ "value": self.aide.improve["enabled"] != true })),
            Do::Run => ("improve.run", json!({})),
            Do::Itself => ("improve.runSelf", json!({})),
            Do::Model(n) => ("improve.setEngine", json!({ "id": self.aide.improve["models"][n]["id"] })),
            Do::Accept(i) => ("improve.accept", id(self, i)),
            Do::Dismiss(i) => ("improve.dismiss", id(self, i)),
            Do::Push(i) => ("improve.push", id(self, i)),
            Do::Discard(i) => ("improve.discard", id(self, i)),
        };
        self.brain.page_error.clear();
        self.aide.ask(method, params, Ask::Improve);
        self.unconfirm();
        true
    }

    /// 源码目录填好了（空的就是不提改代码的）
    pub fn save_improve(&mut self) {
        let Some(p) = self.page.as_mut() else { return };
        let Some(path) = p.fields.first().map(|f| f.text.trim().to_string()) else { return };
        p.fields.clear();
        if let Kind::Improve(shown) = &mut p.kind {
            shown.repo = false;
        }
        self.brain.page_error.clear();
        self.aide.ask("improve.setRepository", json!({ "path": path }), Ask::Improve);
    }

    /// 还没拿到时说什么
    pub fn improve_note(&self) -> String {
        if self.aide.improve_old { "那台的助手程序太旧，等它自己升级".into() } else { self.aide_note() }
    }

    /// 「智能体」那页底下的一行
    pub fn draw_improve_row(&mut self, x: f32, y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let state = &self.aide.improve;
        let known = state.is_object();
        let on = state["enabled"] == true;
        let waiting = state["pendingCount"].as_u64().unwrap_or(0);
        let (tag, about) = match () {
            _ if !known => ("", self.improve_note()),
            _ if waiting > 0 => (if on { "开着" } else { "关着" }, format!("有 {waiting} 条建议等你看")),
            _ => (if on { "开着" } else { "关着" }, "改几段提示词，你点头了才用".into()),
        };
        let all: &[(&str, u32, Hit)] = if known { &[("看看", look::FILL3, Hit::Improve(Do::Open))] } else { &[] };
        self.draw_row(x, y, w, "每天看一次哪里没做好", (tag, look::DIM), (&about, if waiting > 0 { look::AMBER } else { look::FAINT }), !on, true, all, clip, quads);
    }

    pub fn draw_improve(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "自我改进", "每天看一次最近哪里没做好、改几段提示词，等你点头才用；用了效果变差会自动退回", quads);
        let top = self.draw_page_error(x, y, w);
        let bottom = area[1] + area[3] - 12.0;
        let clip = [area[0], top, area[0] + area[2], bottom];
        let state = self.aide.improve.clone();
        if !state.is_object() {
            let note = self.aide_note();
            self.words(&note, 13.0, false, x, top, w, clip, look::FAINT);
            return;
        }
        let confirm = self.page.as_ref().and_then(|p| p.confirm);
        let all = proposals(&state);
        let models = state["models"].as_array().cloned().unwrap_or_default();
        let now = models.iter().position(|m| m["id"] == state["engine"]).unwrap_or(0);
        let Some(shown) = self.unfolded() else { return };
        // 点开的那条：变了才重新折
        let opened = shown.open.as_ref().and_then(|id| all.iter().find(|p| p["id"] == id.as_str()));
        let key = opened.map_or(String::new(), |p| format!("{w} {} {} {}", text(p, "id"), text(p, "status"), text(p, "note")));
        if shown.laid.0 != key {
            shown.laid = (key, opened.map(|p| lines(p, w - 56.0)).unwrap_or_default());
        }
        let (picking, filling, old, open, laid) = (shown.models, shown.repo, shown.old, shown.open.clone(), std::mem::take(&mut shown.laid.1));
        let (fresh, past): (Vec<_>, Vec<_>) = all.iter().enumerate().partition(|(_, p)| active(p));
        let body = |p: &Value| if open.as_deref() == p["id"].as_str() && open.is_some() { laid.len() as f32 * LINE + 16.0 } else { 0.0 };
        let tall = |list: &[(usize, &Value)]| list.iter().map(|(_, p)| ROW + body(p)).sum::<f32>();
        let first = ROW * 4.0 + if picking { models.len() as f32 * PICK } else { 0.0 } + if filling { 52.0 } else { 0.0 };
        let total = first
            + PART
            + if fresh.is_empty() { 30.0 } else { tall(&fresh) }
            + if past.is_empty() { 0.0 } else { PART + if old { tall(&past) } else { 0.0 } }
            + 16.0;
        let mut y = top - self.scrolled(top, bottom, total);
        self.card([x, y, w, first], f32::INFINITY, clip, quads);
        let on = state["enabled"] == true;
        let busy = state["running"] == true || state["evalRunning"] == true;

        let status = if text(&state, "status").is_empty() { "还没看过" } else { text(&state, "status") };
        let mut turns = vec![if on { ("关掉", look::FILL3, Hit::Improve(Do::Turn)) } else { ("打开", look::TINT, Hit::Improve(Do::Turn)) }];
        if on && !busy {
            turns.insert(0, ("现在看一次", look::FILL3, Hit::Improve(Do::Run)));
        }
        self.draw_row(x, y, w, "每天看一次", (if !on { "关着" } else if busy { "正在看" } else { "" }, look::DIM), (status, look::FAINT), !on, true, &turns, clip, quads);
        y += ROW;

        let which = models.get(now).map_or("自动", |m| text(m, "title"));
        self.draw_row(x, y, w, "用哪个模型", ("", look::DIM), (which, look::FAINT), false, true, &[(if picking { "收起" } else { "换" }, look::FILL3, Hit::Improve(Do::Models))], clip, quads);
        y += ROW;
        for (n, m) in models.iter().enumerate().filter(|_| picking) {
            if y + PICK > top && y < bottom {
                self.button_in(x + 14.0, y, if n == now { "用着" } else { "用它" }, if n == now { look::TINT } else { look::FILL2 }, look::INK, Hit::Improve(Do::Model(n)), clip, quads);
                self.words(text(m, "title"), 13.0, false, x + 76.0, y + 6.0, w - 76.0, clip, if n == now { look::INK } else { look::SOFT });
            }
            y += PICK;
        }

        let bad = state["metaUnhealthy"] == true;
        let itself: &[(&str, u32, Hit)] = if state["canImproveSelf"] == true { &[("改改它自己", look::FILL3, Hit::Improve(Do::Itself))] } else { &[] };
        self.draw_row(x, y, w, "提得怎么样", ("", look::DIM), (text(&state, "metaText"), if bad { look::AMBER } else { look::FAINT }), false, true, itself, clip, quads);
        y += ROW;

        let repo = text(&state, "repository");
        let (about, color) = match () {
            _ if repo.is_empty() => ("没填：只改提示词。填了 git 仓库的目录，也会提改代码的", look::FAINT),
            _ if state["canCode"] == false => ("这里不是 git 仓库（或者那台没有 git），提不了改代码的", look::AMBER),
            _ => (repo, look::FAINT),
        };
        self.draw_row(x, y, w, "源码目录", ("", look::DIM), (about, color), false, true, &[(if filling { "不改了" } else if repo.is_empty() { "填" } else { "改" }, look::FILL3, Hit::Improve(Do::Repo))], clip, quads);
        y += ROW;
        if filling {
            self.draw_field(0, [x + 14.0, y + 6.0, w - 88.0, 36.0], "那台机器上的目录，留空就是不提改代码的", clip, quads);
            self.buttons(x + w - 14.0, y + 10.0, &[("存", look::TINT, Hit::SavePage)], clip, quads);
            y += 52.0;
        }

        self.words("等你看的", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        y += PART;
        if fresh.is_empty() {
            self.words("没有", 12.5, false, x, y, w, clip, look::FAINT);
            y += 30.0;
        }
        let mut parts = vec![(fresh, false)];
        if !past.is_empty() {
            parts.push((past, true));
        }
        for (list, before) in parts {
            if before {
                self.words(&format!("以前的 {} 条", list.len()), 13.0, true, x, y + 14.0, w, clip, look::SOFT);
                self.buttons(x + w, y + 8.0, &[(if old { "收起" } else { "看看" }, look::FILL3, Hit::Improve(Do::Old))], clip, quads);
                y += PART;
                if !old {
                    break;
                }
            }
            let h = tall(&list);
            self.card([x, y, w, h], f32::INFINITY, clip, quads);
            for (n, (i, p)) in list.iter().enumerate() {
                if n > 0 {
                    quads.push(Quad::new(x + 14.0, y, w - 28.0, 1.0, rgba(look::FILL2, 1.0), 0.0, clip));
                }
                let more = body(p);
                if y + ROW > top && y < bottom {
                    self.draw_proposal(*i, p, more > 0.0, [x, y, w], confirm, clip, quads);
                }
                y += ROW;
                if more > 0.0 {
                    self.draw_lines(&laid, x + 14.0, y + 2.0, w - 28.0, clip, quads);
                    y += more;
                }
            }
        }
        if let Some(shown) = self.unfolded() {
            shown.laid.1 = laid;
        }
    }

    fn draw_proposal(&mut self, i: usize, p: &Value, open: bool, [x, y, w]: [f32; 3], confirm: Option<usize>, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let hit = |what: Do| Hit::Improve(what);
        let (asked, all) = match confirm {
            Some(n) if n == PUSH + i => (true, vec![("推送", look::TINT, hit(Do::Push(i))), ("先不", look::FILL3, Hit::Unconfirm)]),
            Some(n) if n == DROP + i => (true, vec![("丢掉", look::RED_BG, hit(Do::Discard(i))), ("留着", look::FILL3, Hit::Unconfirm)]),
            _ => {
                let mut all = vec![(if open { "收起" } else { "看改动" }, look::FILL3, hit(Do::Show(i)))];
                match text(p, "status") {
                    "pending" => all.extend([(if text(p, "kind") == "code" { "让它改" } else { "采用" }, look::TINT, hit(Do::Accept(i))), ("不用", look::FILL3, hit(Do::Dismiss(i)))]),
                    "branch" => all.extend([("推送…", look::TINT, Hit::Confirm(PUSH + i)), ("丢掉…", look::FILL3, Hit::Confirm(DROP + i))]),
                    "blocked" => all.push(("丢掉…", look::FILL3, Hit::Confirm(DROP + i))),
                    _ => {}
                }
                (false, all)
            }
        };
        let warn = ["blocked", "failed", "reverted"].contains(&text(p, "status"));
        self.draw_row(x, y, w, text(p, "summary"), (&tag(p), if warn { look::AMBER } else { look::DIM }), (&detail(p), look::FAINT), !active(p), asked || open || active(p), &all, clip, quads);
    }

    pub fn draw_lines(&mut self, laid: &[Line], x: f32, y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let from = ((clip[1] - y) / LINE).floor().max(0.0) as usize;
        for (n, (mark, line, folded)) in laid.iter().enumerate().skip(from).take_while(|(n, _)| y + *n as f32 * LINE < clip[3]) {
            let ly = y + n as f32 * LINE;
            let (bg, color) = match mark {
                '+' => (Some(look::GREEN_LINE), look::GREEN),
                '−' => (Some(look::RED_LINE), look::RED),
                '#' => (None, look::INK),
                '…' => (None, look::FAINT),
                _ => (None, look::SOFT),
            };
            if let Some(bg) = bg {
                quads.push(Quad::new(x, ly, w, LINE, rgba(bg, 1.0), 0.0, clip));
                if !folded {
                    self.words(&mark.to_string(), SIZE, false, x + 4.0, ly + 2.0, 14.0, clip, color);
                }
            }
            self.words(line, SIZE, *mark == '#', x + 20.0, ly + 2.0, w, clip, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_each_is_and_shows_changes() {
        let p = json!({ "id": "a", "kind": "prompt", "status": "pending", "statusLabel": "等你看", "time": "12-23 09:00", "summary": "先看再改", "diagnosis": "改文件前\n没看过", "evalText": "没评测", "note": "",
            "changes": [{ "key": "main.workflow", "reason": "说清楚", "before": "甲\n乙\n丙", "after": "甲\n丁\n丙\n戊" }] });
        assert!(active(&p));
        assert_eq!((tag(&p), detail(&p)), ("等你看".into(), "12-23 09:00 · 改文件前 没看过".into()));
        let got: Vec<String> = lines(&p, 500.0).iter().map(|(m, t, _)| format!("{m}{t}")).collect();
        assert_eq!(got, [" 改文件前", " 没看过", " 没评测", "#main.workflow：说清楚", " 甲", "−乙", "+丁", " 丙", "+戊"]);

        let code = json!({ "kind": "code", "status": "branch", "statusLabel": "分支好了，等你看", "task": "修它", "branch": "improve/a", "worktree": "/w", "files": ["a.rs"], "evalText": "分支 improve/a，改了 1 个文件" });
        assert_eq!((tag(&code), detail(&code)), ("分支好了，等你看".into(), "分支 improve/a，改了 1 个文件".into()));
        assert_eq!(lines(&code, 500.0).iter().filter(|l| l.0 == '#').map(|l| l.1.as_str()).collect::<Vec<_>>(), ["要做的", "分支", "改了"]);
        assert!(!active(&json!({ "status": "accepted" })));
    }
}
