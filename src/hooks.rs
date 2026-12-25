//! 设置 › 扩展 › 钩子：到了某个时候自己跑一条命令。自带的（整理记忆那个能挑模型）、你配的（全局的和插件带的）、这个项目带的（信任了才跑）、
//! 最近跑过的；点一行看整段。都存在大脑那台、由 edith-friday 管（和 Friday 是同一份），走助手那条连接。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::brain::{Job, Pref, parse_iso};
use crate::composer::Composer;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::proto::text;
use crate::settings::{PART, ROW};
use crate::{Hit, State, look, when, wrap};

/// 没写时最多跑几秒
const USUAL: u64 = 60;

/// 这页的几块：自带的、配的、跑过的
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Of {
    Own,
    Made,
    Ran,
}

impl Of {
    fn key(self) -> &'static str {
        match self {
            Of::Own => "builtin",
            Of::Made => "hooks",
            Of::Ran => "recent",
        }
    }
}

/// 认哪一行展开着：跑过的会往下挪，按什么时候跑的认
fn mark(of: Of, h: &Value) -> String {
    let id = match of {
        Of::Own => text(h, "key").to_string(),
        Of::Made => format!("{} {} {}", text(h, "event"), text(h, "matcher"), text(h, "command")),
        Of::Ran => format!("{} {}", text(h, "at"), text(h, "command")),
    };
    format!("{} {id}", of.key())
}

fn flat(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 配的一个：什么时候、小标记（插件带的、另定了时间的）
fn made(h: &Value) -> (String, String) {
    let when = if text(h, "matcher").is_empty() { text(h, "eventTitle").to_string() } else { format!("{}：{}", text(h, "eventTitle"), text(h, "matcher")) };
    let from = text(h, "source").strip_prefix("plugin:").map(|name| format!("插件 {name}"));
    let long = h["timeout"].as_u64().filter(|s| *s != USUAL).map(|s| format!("最多 {s} 秒"));
    (when, from.into_iter().chain(long).collect::<Vec<_>>().join(" · "))
}

/// 跑过的一次：什么时候跑的哪个、第二行、是不是没跑好
fn ran(r: &Value) -> (String, String, bool) {
    let name = [text(r, "eventTitle"), text(r, "toolName")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("：");
    let took = r["milliseconds"].as_u64().unwrap_or(0);
    let took = if took < 1000 { format!("{took} 毫秒") } else { format!("{:.1} 秒", took as f64 / 1000.0) };
    let detail = format!("{} · {took} · {}", when::hour(parse_iso(text(r, "at"))), flat(text(r, "command")));
    (name, detail, matches!(text(r, "result"), "出错" | "超时"))
}

/// 展开后写的：命令原样，跑过的后面带它写了什么
fn whole(of: Of, h: &Value) -> String {
    match of {
        Of::Own => text(h, "detail").into(),
        Of::Made => text(h, "command").trim().into(),
        Of::Ran if text(h, "output").is_empty() => format!("{}\n（什么都没写）", text(h, "command").trim()),
        Of::Ran => format!("{}\n{}", text(h, "command").trim(), text(h, "output").trim()),
    }
}

impl State {
    /// 这页要看的目录（项目的钩子跟着它）
    pub fn hooks_at(&self, mut params: Value) -> Value {
        params["directory"] = json!(self.brain.workspace);
        params
    }

    pub fn press_hooks(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::EditHooks => {
                self.brain.page_error.clear();
                let mut p = Page::new(Kind::Hooks);
                let mut field = Composer::new(&mut self.text.fs, 13.0);
                field.wide = Some(560.0);
                field.set(self.aide.hooks["globalText"].as_str().unwrap_or(""));
                field.go(crate::composer::Go::Start, false);
                p.fields = vec![field];
                self.sheet(p);
            }
            Hit::HookExample => {
                let example = self.aide.hooks["example"].as_str().unwrap_or("").to_string();
                self.field().set(&example);
            }
            Hit::HookFile => {
                if let Some(path) = self.aide.hooks["projectPath"].as_str().map(str::to_string) {
                    self.view_file(&path);
                }
            }
            Hit::TrustHooks => {
                let trusted = self.aide.hooks["projectTrust"] == "trusted";
                let params = self.hooks_at(json!({ "trusted": !trusted }));
                self.aide.ask("hooks.trust", params, Ask::Hooks);
            }
            Hit::SwitchHook(i) => {
                let h = &self.aide.hooks["builtin"][i];
                let params = self.hooks_at(json!({ "key": h["key"], "enabled": h["enabled"] == false }));
                self.aide.ask("hooks.setBuiltin", params, Ask::Hooks);
            }
            Hit::HooksAgain => {
                let params = self.hooks_at(json!({}));
                self.aide.ask("hooks.state", params, Ask::Hooks);
            }
            Hit::OpenHook(of, i) => {
                let key = mark(of, &self.aide.hooks[of.key()][i]);
                self.unfolded = if self.unfolded == key { String::new() } else { key };
            }
            _ => return false,
        }
        true
    }

    /// 一块的标题，后面一句淡的、右边的按钮；返回下面从哪开始
    fn draw_part(&mut self, title: &str, note: &str, all: &[(&str, u32, Hit)], [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let left = if all.is_empty() { x + w } else { self.buttons(x + w, y + 9.0, all, clip, quads) };
        let lw = self.words(title, 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        self.words(note, 12.0, false, x + lw + 10.0, y + 15.0, left - x - lw - 20.0, clip, look::FAINT);
        y + PART
    }

    /// 橙色的几句（写错了的地方）
    fn draw_wrong(&mut self, all: &Value, [x, mut y, w]: [f32; 3], clip: [f32; 4]) -> f32 {
        for line in all.as_array().into_iter().flatten().filter_map(Value::as_str).flat_map(|l| wrap(l, 12.5, w)) {
            self.words(&line, 12.5, false, x, y - 4.0, w, clip, look::AMBER);
            y += 20.0;
        }
        y
    }

    /// 一行：点开看整段。返回画到哪
    #[allow(clippy::too_many_arguments)]
    fn draw_hook(&mut self, of: Of, i: usize, h: &Value, name: &str, tag: (&str, u32), short: &str, off: bool, turn: &[(&str, u32, Hit)], [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let open = self.unfolded == mark(of, h);
        self.draw_told(Hit::OpenHook(of, i), open.then(|| whole(of, h)), name, tag, short, off, turn, [x, y, w], clip, quads)
    }

    pub fn draw_hooks(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let state = self.aide.hooks.clone();
        let (x, w, clip) = self.draw_top(area, "", "到了某个时候自己跑一条命令，如改完文件跑一遍检查；写法和 Claude Code 一样", &[], quads);
        if !state.is_object() {
            let note = self.aide_note();
            self.words(&note, 12.5, false, x, clip[1], w, clip, look::FAINT);
            return;
        }
        let from = clip[1] - 14.0 - self.scrolled(clip[1], clip[3], self.page.as_ref().map_or(0.0, |p| p.high));
        let list = |key: &str| state[key].as_array().cloned().unwrap_or_default();
        // 一块的底要先画：多高看上一帧的
        let line = |y: f32| Quad::new(x + 14.0, y, w - 28.0, 1.0, rgba(look::FILL2, 1.0), 0.0, clip);

        let mut y = self.draw_part("自带的", "", &[], [x, from, w], clip, quads);
        let base = (y, quads.len());
        for (i, h) in list("builtin").iter().enumerate() {
            if i > 0 {
                quads.push(line(y));
            }
            let off = h["enabled"] == false;
            let turn = [(if off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchHook(i))];
            y = self.draw_hook(Of::Own, i, h, text(h, "title"), ("", look::DIM), text(h, "detail"), off, &turn, [x, y, w], clip, quads);
            if h["usesModel"] == true && !off {
                self.draw_offer_row([x, y, w], "整理用的模型", "在后台做，便宜、快的就行", Pref::For(Job::Organize), clip, quads);
                y += ROW;
            }
        }
        self.card_under(base, [x, y, w], clip, quads);

        let edit = [("改全局的", look::FILL3, Hit::EditHooks)];
        y = self.draw_part("你配的", text(&state, "globalPath"), &edit, [x, y, w], clip, quads);
        y = self.draw_wrong(&state["globalProblems"], [x, y, w], clip);
        let all = list("hooks");
        let (mine, project): (Vec<_>, Vec<_>) = all.iter().enumerate().partition(|(_, h)| h["source"] != "project");
        if mine.is_empty() {
            self.words("还没有。点右边的笔，里面能先放个例子看看写法", 12.5, false, x, y, w, clip, look::FAINT);
            y += 26.0;
        }
        y = self.draw_made(&mine, &line, [x, y, w], clip, quads);

        if state["projectExists"] == true {
            let trusted = state["projectTrust"] == "trusted";
            y = self.draw_part("这个项目带的", text(&state, "projectPath"), &[("看文件", look::FILL3, Hit::HookFile)], [x, y, w], clip, quads);
            y = self.draw_wrong(&state["projectProblems"], [x, y, w], clip);
            self.card([x, y, w, ROW], ROW, clip, quads);
            let (name, note, color) = match trusted {
                true => ("信任了，会跑", "文件改了要再信任一次", look::FAINT),
                false => ("没信任，不会跑", "信任了就会在那台机器上跑下面这些命令，看清楚再点", look::AMBER),
            };
            let turn = if trusted { ("不信任了", look::FILL3, Hit::TrustHooks) } else { ("信任", look::TINT, Hit::TrustHooks) };
            self.draw_row(x, y, w, name, ("", look::DIM), (note, color), false, true, &[turn], clip, quads);
            y = self.draw_made(&project, &line, [x, y + ROW + 8.0, w], clip, quads);
        }

        let recent = list("recent");
        y = self.draw_part("最近跑过的", "20 次，助手重启就从头记", &[("重新载入", look::FILL3, Hit::HooksAgain)], [x, y, w], clip, quads);
        if recent.is_empty() {
            self.words("还没跑过", 12.5, false, x, y, w, clip, look::FAINT);
            y += 26.0;
        }
        let base = (y, quads.len());
        for (i, r) in recent.iter().enumerate() {
            if i > 0 {
                quads.push(line(y));
            }
            let (name, detail, bad) = ran(r);
            let tag = (text(r, "result"), if bad { look::AMBER } else { look::DIM });
            y = self.draw_hook(Of::Ran, i, r, &name, tag, &detail, false, &[], [x, y, w], clip, quads);
        }
        self.card_under(base, [x, y, w], clip, quads);
        if let Some(p) = self.page.as_mut() {
            p.high = y - from + 6.0;
        }
    }

    fn draw_made(&mut self, all: &[(usize, &Value)], line: &impl Fn(f32) -> Quad, [x, mut y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let base = (y, quads.len());
        for (n, (i, h)) in all.iter().enumerate() {
            if n > 0 {
                quads.push(line(y));
            }
            let (name, tag) = made(h);
            y = self.draw_hook(Of::Made, *i, h, &name, (&tag, look::DIM), &flat(text(h, "command")), h["active"] == false, &[], [x, y, w], clip, quads);
        }
        self.card_under(base, [x, y, w], clip, quads);
        y
    }

    /// 几行画完才知道多高的那块的底：插到它们前面
    fn card_under(&mut self, (top, at): (f32, usize), [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) {
        if y > top {
            quads.insert(at, Quad::fill([x, top, w, y - top], look::FILL1, 10.0, clip));
        }
    }

    pub fn draw_hooks_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let note = "和 Claude Code 的写法一样。退出码 2 是拦下，写到标准错误的话会告诉模型";
        let (x, w, y) = self.draw_head(area, 640.0, "全局的钩子", note, quads);
        let empty = self.page.as_ref().is_some_and(|p| p.fields[0].text.is_empty());
        let h = (area[1] + area[3] - y - 92.0).max(72.0);
        let hint = if cfg!(target_os = "macos") { "一段 JSON；⌘Enter 保存" } else { "一段 JSON；Ctrl+Enter 保存" };
        self.draw_wide(0, x, y, w, h, hint, quads);
        self.draw_save(x, y + h + 10.0, w, quads);
        if empty {
            self.buttons(x + w, y + h + 10.0, &[("放个例子", look::FILL2, Hit::HookExample)], NO_CLIP, quads);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_when_a_hook_runs() {
        let h = json!({ "event": "PreToolUse", "eventTitle": "调用工具前", "matcher": "run_shell", "command": " a\n  b", "source": "plugin:x", "timeout": 300 });
        assert_eq!(made(&h), ("调用工具前：run_shell".into(), "插件 x · 最多 300 秒".into()));
        assert_eq!(made(&json!({ "eventTitle": "一轮结束", "source": "global", "timeout": 60 })), ("一轮结束".into(), "".into()));
        assert_eq!(whole(Of::Made, &h), "a\n  b");
    }

    #[test]
    fn says_how_it_went() {
        let r = |result: &str, took: u64| json!({ "at": "2026-12-25T01:02:03.000Z", "eventTitle": "一轮结束", "toolName": "", "command": "npm\n test", "result": result, "milliseconds": took, "output": "没过" });
        let (name, detail, bad) = ran(&r("超时", 60_020));
        assert!(name == "一轮结束" && detail.ends_with(" · 60.0 秒 · npm test") && bad, "{detail}");
        assert!(!ran(&r("拦下", 35)).2 && ran(&r("通过", 35)).1.contains("35 毫秒"));
        assert_eq!(whole(Of::Ran, &r("拦下", 1)), "npm\n test\n没过");
        // 同一条命令再跑一次，展开着的还是原来那次
        assert_ne!(mark(Of::Ran, &r("通过", 1)), mark(Of::Ran, &json!({ "at": "2026-12-25T01:02:04.000Z", "command": "npm\n test" })));
    }
}
