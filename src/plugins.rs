//! 设置 › 工具 里的插件和钩子：都存在大脑那台、由 edith-friday 管（和 Friday 是同一份），走助手那条连接。
//! 插件从 GitHub、这台电脑上的文件夹装，先列出里面有什么、会跑哪些命令，点了才装；项目带的钩子信任了才跑。

use base64::Engine;
use serde_json::{Value, json};

use crate::aide::Ask;
use crate::bundle;
use crate::composer::Composer;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::{Hit, Opts, State, look, wrap};

const ROW: f32 = crate::settings::ROW;
const PART: f32 = 46.0;
/// 钩子有哪几个时机
const EVENTS: [&str; 4] = ["UserPromptSubmit：", "PreToolUse：", "PostToolUse：", "Stop："];

/// 那头回来的、这页要接着办的
pub enum News {
    /// 看了一眼要装的
    Found(Result<Value, String>),
    Installed(Result<(), String>),
    /// 钩子存好了；没存成为什么
    Saved(String),
}

/// 一组名字：「技能」「a、b」；没有就没有
fn parts(contents: &Value) -> Vec<(&'static str, Vec<String>)> {
    let names = |key: &str| {
        let one = |v: &Value| v.as_str().or(v["name"].as_str()).unwrap_or("").to_string();
        contents[key].as_array().into_iter().flatten().map(one).collect::<Vec<_>>()
    };
    let pair = |key: &str, name: &str, what: &str| {
        contents[key].as_array().into_iter().flatten().map(|v| format!("{}：{}", v[name].as_str().unwrap_or(""), v[what].as_str().unwrap_or(""))).collect::<Vec<_>>()
    };
    let joined = |key: &str| {
        let all = names(key);
        if all.is_empty() { all } else { vec![all.join("、")] }
    };
    let known = |line: &String| EVENTS.iter().any(|e| line.starts_with(e));
    let (runs, idle) = pair("hooks", "event", "command").into_iter().partition(known);
    let all = [
        ("技能", joined("skills")),
        ("脚本工具", joined("tools")),
        ("命令", joined("commands")),
        ("子智能体", joined("agents")),
        ("MCP 服务，用到时会启动", pair("mcp", "name", "summary")),
        ("钩子，到时候会自己跑", runs),
        ("钩子，EDITH 没有这个时机，不会跑", idle),
        ("用不上的，不装", joined("skipped")),
        ("有问题的", joined("problems")),
    ];
    all.into_iter().filter(|(_, lines)| !lines.is_empty()).collect()
}

/// 列表里第二行：说明、各有几个
fn about(plugin: &Value) -> String {
    if plugin["missing"] == true {
        return "文件夹不见了：删掉重装".into();
    }
    let c = &plugin["contents"];
    let mut all: Vec<String> = Vec::new();
    for (key, what) in [("skills", "技能"), ("tools", "工具"), ("commands", "命令"), ("agents", "子智能体"), ("mcp", " MCP 服务"), ("hooks", "钩子")] {
        if let Some(n) = c[key].as_array().map(Vec::len).filter(|n| *n > 0) {
            all.push(format!("{n} 个{what}"));
        }
    }
    all.extend(c["description"].as_str().filter(|d| !d.is_empty()).map(str::to_string));
    all.join(" · ")
}

/// 一个钩子：什么时候、从哪来、跑什么（跑过的带上次怎么样）
fn hook(h: &Value, recent: &Value) -> (String, String, String) {
    let s = |key: &str| h[key].as_str().unwrap_or("");
    let when = if s("matcher").is_empty() { s("eventTitle").to_string() } else { format!("{}：{}", s("eventTitle"), s("matcher")) };
    let from = match s("source") {
        "global" => "全局".to_string(),
        "project" => "这个项目的".into(),
        other => format!("插件 {}", other.trim_start_matches("plugin:")),
    };
    let last = recent.as_array().into_iter().flatten().find(|r| r["command"] == h["command"] && r["event"] == h["event"]);
    let last = last.and_then(|r| r["result"].as_str()).filter(|r| !r.is_empty()).map(|r| format!("上次{r} · ")).unwrap_or_default();
    (when, from, format!("{last}{}", s("command").split_whitespace().collect::<Vec<_>>().join(" ")))
}

impl State {
    /// 这页要看的目录（项目的钩子跟着它）
    fn hooks_at(&self, mut params: Value) -> Value {
        params["directory"] = json!(self.brain.workspace);
        params
    }

    /// 连上了问一遍；那头变了再问
    pub fn follow_plugins(&mut self, o: &Opts) {
        let looking = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Tools { form: None }));
        if looking && self.aide.sender().is_none() && self.aide.status.is_empty() {
            self.reach_aide(o);
        }
        if looking && self.aide.connected() && !std::mem::replace(&mut self.aide.plugged, true) {
            self.aide.ask("plugins.list", json!({}), Ask::Plugins);
            self.aide.ask("tools.scripts", json!({}), Ask::Scripts);
            let params = self.hooks_at(json!({}));
            self.aide.ask("hooks.state", params, Ask::Hooks);
            // 插件带的技能、MCP 服务归大脑列
            self.brain.look_tools();
        }
        let Some(news) = self.aide.news.take() else { return };
        self.aide.busy = false;
        match (news, self.page.as_mut().map(|p| &mut p.kind)) {
            (News::Found(Ok(v)), Some(Kind::Plugin { found })) => *found = Some(v),
            // 不看了：那头收着的扔掉
            (News::Found(Ok(v)), _) => self.aide.ask("plugins.discard", json!({ "token": v["token"] }), Ask::Do("收拾")),
            (News::Found(Err(e)) | News::Installed(Err(e)), Some(Kind::Plugin { .. })) => self.brain.page_error = e,
            (News::Installed(Ok(())), _) => {
                self.say("装好了，下一句话起生效".into());
                if let Some(Kind::Plugin { found }) = self.page.as_mut().map(|p| &mut p.kind) {
                    *found = None;
                    self.open_tab(crate::settings::Tab::Tools);
                }
            }
            (News::Saved(e), Some(Kind::Hooks)) if !e.is_empty() => self.brain.page_error = e,
            (News::Saved(e), _) if e.is_empty() => {
                self.say("存好了".into());
                self.back_to_list();
            }
            (News::Found(Err(e)) | News::Installed(Err(e)) | News::Saved(e), _) => self.say(e),
        }
    }

    fn plugin_page(&mut self, url: &str) {
        self.brain.page_error.clear();
        let mut p = Page::new(Kind::Plugin { found: None });
        let mut field = Composer::new(&mut self.text.fs, 14.0);
        field.set(url);
        p.fields = vec![field];
        self.sheet(p);
    }

    /// 填的那页点了保存、按了回车
    pub fn save_plugin(&mut self) {
        let Some(p) = self.page.as_ref().filter(|_| !self.aide.busy) else { return };
        let text = p.fields.first().map_or("", |f| f.text.trim()).to_string();
        let (method, params, what) = match &p.kind {
            Kind::Plugin { found: Some(v) } if v["unchanged"] == true => return self.back_to_list(),
            Kind::Plugin { found: Some(v) } => ("plugins.install", json!({ "token": v["token"] }), Ask::PluginInstall),
            Kind::Plugin { found: None } if !text.is_empty() => match bundle::local(&text) {
                None => ("plugins.inspectGithub", json!({ "url": text }), Ask::PluginLook),
                Some(path) => match bundle::read(&path) {
                    Err(e) => return self.brain.page_error = e,
                    Ok((name, bytes)) => {
                        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                        ("plugins.inspectData", json!({ "name": name, "path": path, "data": data }), Ask::PluginLook)
                    }
                },
            },
            Kind::Hooks => ("hooks.saveGlobal", self.hooks_at(json!({ "text": text })), Ask::HooksSave),
            _ => return,
        };
        self.brain.page_error.clear();
        self.aide.busy = true;
        self.aide.ask(method, params, what);
    }

    /// 选好了文件夹：填上，马上看里面有什么
    pub fn picked_plugin(&mut self, dir: &str) -> bool {
        let ours = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Plugin { found: None }));
        if ours {
            self.field().set(dir);
            self.save_plugin();
        }
        ours
    }

    /// 装到一半不装了
    pub fn drop_plugin(&mut self) {
        if let Some(Kind::Plugin { found: Some(v) }) = self.page.as_ref().map(|p| &p.kind) {
            self.aide.ask("plugins.discard", json!({ "token": v["token"] }), Ask::Do("收拾"));
        }
    }

    pub fn press_plugin(&mut self, hit: Hit) -> bool {
        let nth = |st: &State, i: usize| st.aide.plugins.as_ref().and_then(|l| l.get(i)).map(|p| (p["name"].clone(), p["enabled"] != false, p["sourceLabel"].as_str().unwrap_or("").to_string()));
        match hit {
            Hit::AddPlugin => self.plugin_page(""),
            Hit::PickPlugin => self.browse(&self.proxy),
            Hit::UpdatePlugin(i) => {
                if let Some((name, _, from)) = nth(self, i) {
                    self.plugin_page(&from);
                    if bundle::local(&from).is_some() {
                        self.save_plugin();
                        return true;
                    }
                    self.aide.busy = true;
                    self.aide.ask("plugins.update", json!({ "name": name }), Ask::PluginLook);
                }
            }
            Hit::SwitchPlugin(i) => {
                if let Some((name, on, _)) = nth(self, i) {
                    self.aide.ask("plugins.setEnabled", json!({ "name": name, "enabled": !on }), Ask::Plugins);
                }
            }
            Hit::RemovePlugin(i) => {
                if let Some((name, ..)) = nth(self, i) {
                    self.aide.ask("plugins.uninstall", json!({ "name": name }), Ask::Plugins);
                }
            }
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
            _ => return false,
        }
        true
    }

    fn hook_rows(&self) -> usize {
        let h = &self.aide.hooks;
        let n = |key: &str| h[key].as_array().map_or(0, Vec::len);
        n("builtin") + n("hooks") + usize::from(h["projectExists"] == true)
    }

    /// 插件、钩子两段一共多高
    pub fn plugins_height(&self) -> f32 {
        let plugins = self.aide.plugins.as_ref().map_or(0, Vec::len);
        let tall = |n: usize| if n == 0 { 34.0 } else { n as f32 * ROW };
        PART * 2.0 + tall(plugins) + tall(self.hook_rows()) + if self.hook_problems().is_empty() { 0.0 } else { 24.0 }
    }

    fn hook_problems(&self) -> String {
        let h = &self.aide.hooks;
        let all = ["globalProblems", "projectProblems"].into_iter().flat_map(|key| h[key].as_array().into_iter().flatten()).filter_map(Value::as_str);
        all.collect::<Vec<_>>().join("；")
    }

    pub fn draw_plugins(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let shown = |y: f32| y + ROW > clip[1] && y < clip[3];
        let asked = self.aide.plugins.is_some();
        let plugins = self.aide.plugins.clone().unwrap_or_default();
        self.words("插件", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        if asked {
            self.buttons(x + w, y + 8.0, &[("加一个", look::TINT, Hit::AddPlugin)], clip, quads);
        }
        y += PART;
        if plugins.is_empty() {
            let note = if asked { "还没有。一次带来几样技能、命令、MCP 服务、钩子；Claude Code 的插件也认".into() } else { self.aide_note() };
            self.words(&note, 12.5, false, x, y, w, clip, look::FAINT);
            y += 34.0;
        }
        self.card([x, y, w, plugins.len() as f32 * ROW], ROW, clip, quads);
        for (i, p) in plugins.iter().enumerate() {
            if shown(y) {
                let off = p["enabled"] == false;
                let mut all = vec![(if off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchPlugin(i)), ("删掉…", look::FILL3, Hit::RemovePlugin(i))];
                // 从文件夹装的：再读一遍那个文件夹
                if p["source"]["type"] == "github" || p["sourceLabel"].as_str().and_then(bundle::local).is_some() {
                    all.insert(0, ("更新", look::FILL3, Hit::UpdatePlugin(i)));
                }
                let name = p["contents"]["title"].as_str().filter(|t| !t.is_empty()).or(p["name"].as_str()).unwrap_or("").to_string();
                let tag = if off { "关着" } else { p["version"].as_str().unwrap_or("") };
                let color = if p["missing"] == true { look::RED } else { look::FAINT };
                self.draw_row(x, y, w, &name, (tag, look::DIM), (&about(p), color), off, false, &all, clip, quads);
            }
            y += ROW;
        }

        self.words("钩子", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        let state = self.aide.hooks.clone();
        if state.is_object() {
            self.buttons(x + w, y + 8.0, &[("改全局的", look::FILL3, Hit::EditHooks)], clip, quads);
        }
        y += PART;
        let problems = self.hook_problems();
        if !problems.is_empty() {
            self.words(&problems, 12.5, false, x, y - 4.0, w, clip, look::RED);
            y += 24.0;
        }
        let rows = self.hook_rows();
        if rows == 0 {
            self.words("到了某个时候自己跑一条命令，如改完文件跑一遍检查", 12.5, false, x, y, w, clip, look::FAINT);
        }
        self.card([x, y, w, rows as f32 * ROW], ROW, clip, quads);
        for (i, h) in state["builtin"].as_array().into_iter().flatten().enumerate() {
            if shown(y) {
                let off = h["enabled"] == false;
                let s = |key: &str| h[key].as_str().unwrap_or("").to_string();
                let all = [(if off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchHook(i))];
                self.draw_row(x, y, w, &s("title"), (if off { "关着" } else { "自带的" }, look::DIM), (&s("detail"), look::FAINT), off, false, &all, clip, quads);
            }
            y += ROW;
        }
        if state["projectExists"] == true {
            let trusted = state["projectTrust"] == "trusted";
            let (tag, color) = if trusted { ("信任了", look::DIM) } else { ("没信任，不会跑", look::AMBER) };
            let turn = if trusted { ("不信任了", look::FILL3, Hit::TrustHooks) } else { ("信任", look::TINT, Hit::TrustHooks) };
            let note = if trusted { "文件改了要再信任一次" } else { "会在那台机器上跑下面标着「这个项目的」这些命令，看过再信任" };
            self.draw_row(x, y, w, "这个项目带的钩子", (tag, color), (note, look::FAINT), false, !trusted, &[("看文件", look::FILL3, Hit::HookFile), turn], clip, quads);
            y += ROW;
        }
        for h in state["hooks"].as_array().into_iter().flatten() {
            if shown(y) {
                let (when, from, what) = hook(h, &state["recent"]);
                self.draw_row(x, y, w, &when, (&from, look::DIM), (&what, look::FAINT), h["active"] == false, false, &[], clip, quads);
            }
            y += ROW;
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

    pub fn draw_plugin_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let found = match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Plugin { found }) => found.clone(),
            _ => return,
        };
        let busy = self.aide.busy;
        let Some(v) = found else {
            let (x, w, y) = self.draw_head(area, 640.0, "加插件或技能", "Claude Code 的插件、带 SKILL.md 的技能文件夹都行；先看看里面有什么，点了才装", quads);
            self.draw_field(0, [x, y, w, 36.0], "GitHub 地址，或者这台电脑上的文件夹", NO_CLIP, quads);
            let label = if busy { "正在看…" } else { "看看有什么" };
            let mut at = x;
            for (label, bg, fg, hit) in [(label, look::TINT, look::INK, Hit::SavePage), ("选文件夹…", look::FILL2, look::INK, Hit::PickPlugin), ("取消", look::FILL2, look::SOFT, Hit::BackToList)] {
                at += self.button(at, y + 50.0, label, bg, fg, hit, quads)[2] + 8.0;
            }
            self.draw_page_error(x, y + 88.0, w);
            return;
        };
        let c = &v["contents"];
        let s = |key: &str| c[key].as_str().unwrap_or("").to_string();
        let title = format!("{} {}", s("title"), s("version"));
        let note = match (v["unchanged"] == true, v["replaces"] == true) {
            (true, _) => "和装着的一样，不用更新".to_string(),
            (_, true) => "已经装着：装上就换成这一份".into(),
            _ => [s("author"), v["sourceLabel"].as_str().unwrap_or("").into()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "),
        };
        let (x, w, y) = self.draw_head(area, 640.0, title.trim(), &note, quads);
        let bottom = area[1] + area[3] - 84.0;
        let clip = [area[0], y, area[0] + area[2], bottom];
        let mut all: Vec<(String, bool)> = wrap(&s("description"), 13.0, w).into_iter().map(|l| (l, false)).collect();
        for (name, lines) in parts(c) {
            all.push((name.into(), true));
            all.extend(lines.iter().flat_map(|l| wrap(l, 13.0, w)).map(|l| (l, false)));
        }
        let tall = |head: bool| if head { 34.0 } else { 20.0 };
        let mut ly = y - self.scrolled(y, bottom, all.iter().map(|l| tall(l.1)).sum());
        for (line, head) in &all {
            ly += tall(*head);
            if ly > y && ly - 20.0 < bottom {
                self.words(line, 13.0, *head, x, ly - 19.0, w, clip, if *head { look::SOFT } else { look::INK });
            }
        }
        quads.push(Quad::new(x, bottom + 6.0, w, 1.0, rgba(look::FILL3, 1.0), 0.0, NO_CLIP));
        let label = if busy { "正在装…" } else if v["replaces"] == true { "换成这份" } else { "装上" };
        if v["unchanged"] == true {
            self.button(x, bottom + 18.0, "好", look::TINT, look::INK, Hit::BackToList, quads);
        } else {
            let r = self.button(x, bottom + 18.0, label, look::TINT, look::INK, Hit::SavePage, quads);
            self.button(x + r[2] + 8.0, bottom + 18.0, "不要了", look::FILL2, look::SOFT, Hit::BackToList, quads);
        }
        self.draw_page_error(x, bottom + 56.0, w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_at_words() {
        assert_eq!(wrap("creating pull requests", 10.0, 124.0), ["creating pull ", "requests"]);
        assert_eq!(wrap("看看 https://github.com/x", 10.0, 80.0), ["看看 https://", "github.com/x"]);
        assert_eq!(wrap("用 ant apply", 10.0, 35.0), ["用 ant ", "apply"]);
        assert_eq!(wrap("一二三四五", 10.0, 30.0), ["一二三", "四五"]);
        assert_eq!(wrap("一二三四）。五", 10.0, 40.0), ["一二三", "四）。五"]);
    }

    #[test]
    fn lists_what_a_plugin_brings() {
        let c = json!({ "description": "写提交说明", "skills": ["commit", "pr"], "tools": [], "commands": ["发版"], "agents": [], "mcp": [{ "name": "x-db", "summary": "npx db" }],
            "hooks": [{ "event": "Stop", "command": "sh 〈插件文件夹〉/a.sh" }, { "event": "SessionStart", "command": "b" }], "skipped": [], "problems": [] });
        let want = vec![
            ("技能", vec!["commit、pr".to_string()]),
            ("命令", vec!["发版".into()]),
            ("MCP 服务，用到时会启动", vec!["x-db：npx db".into()]),
            ("钩子，到时候会自己跑", vec!["Stop：sh 〈插件文件夹〉/a.sh".into()]),
            ("钩子，EDITH 没有这个时机，不会跑", vec!["SessionStart：b".into()]),
        ];
        assert_eq!(parts(&c), want);
        assert_eq!(about(&json!({ "contents": c })), "2 个技能 · 1 个命令 · 1 个 MCP 服务 · 2 个钩子 · 写提交说明");
        assert!(about(&json!({ "missing": true, "contents": c })).contains("不见了"));
    }

    #[test]
    fn says_when_a_hook_runs() {
        let h = json!({ "event": "PreToolUse", "eventTitle": "调用工具前", "matcher": "run_shell", "command": "a\n  b", "source": "plugin:x" });
        assert_eq!(hook(&h, &json!([{ "event": "Stop", "command": "a\n  b", "result": "没拦" }])), ("调用工具前：run_shell".into(), "插件 x".into(), "a b".into()));
        assert_eq!(hook(&h, &json!([{ "event": "PreToolUse", "command": "a\n  b", "result": "拦下" }])).2, "上次拦下 · a b");
    }
}
