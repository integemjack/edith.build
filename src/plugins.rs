//! 设置 › 扩展 › 插件：存在大脑那台、由 edith-friday 管（和 Friday 是同一份），走助手那条连接。
//! 从 GitHub、这台电脑上的文件夹或打好的包装，先列出里面有什么、会跑哪些命令，点了才装。

use base64::Engine;
use serde_json::{Value, json};

use crate::aide::Ask;
use crate::bundle;
use crate::composer::Composer;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::proto::text;
use crate::{Hit, Opts, State, look, wrap};

const ROW: f32 = crate::settings::ROW;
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

/// 带来的几样：叫什么（几个）、名字或者命令、是不是会在那台机器上跑的；没有的不列
fn parts(contents: &Value) -> Vec<(String, Vec<String>, bool)> {
    let names = |key: &str| {
        let one = |v: &Value| v.as_str().or(v["name"].as_str()).unwrap_or("").to_string();
        contents[key].as_array().into_iter().flatten().map(one).collect::<Vec<_>>()
    };
    let pair = |key: &str, name: &str, what: &str| {
        contents[key].as_array().into_iter().flatten().map(|v| format!("{}：{}", v[name].as_str().unwrap_or(""), v[what].as_str().unwrap_or(""))).collect::<Vec<_>>()
    };
    let known = |line: &String| EVENTS.iter().any(|e| line.starts_with(e));
    let (runs, idle) = pair("hooks", "event", "command").into_iter().partition(known);
    // 名字排成一行；会跑的一条一行
    let all = [
        ("技能", names("skills"), true, false),
        ("脚本工具", names("tools"), true, false),
        ("命令", names("commands"), true, false),
        ("子智能体", names("agents"), true, false),
        ("MCP 服务，用到时会启动", pair("mcp", "name", "summary"), false, true),
        ("钩子，到时候会自己跑", runs, false, true),
        ("钩子，EDITH 没有这个时机，不会跑", idle, false, false),
        ("用不上的，不装", names("skipped"), true, false),
        ("有问题的", names("problems"), false, false),
    ];
    let shown = all.into_iter().filter(|(_, lines, ..)| !lines.is_empty());
    shown.map(|(name, lines, row, runs)| (format!("{name}（{}）", lines.len()), if row { vec![lines.join("、")] } else { lines }, runs)).collect()
}

/// 列表里下面两行：是干什么的（没写就没有）；各有几个、从哪来
fn about(plugin: &Value) -> (String, String) {
    let c = &plugin["contents"];
    let mut all: Vec<String> = Vec::new();
    for (key, what) in [("skills", "技能"), ("tools", "工具"), ("commands", "命令"), ("agents", "子智能体"), ("mcp", " MCP 服务"), ("hooks", "钩子")] {
        if let Some(n) = c[key].as_array().map(Vec::len).filter(|n| *n > 0) {
            all.push(format!("{n} 个{what}"));
        }
    }
    all.extend(Some(text(plugin, "sourceLabel")).filter(|s| !s.is_empty()).map(str::to_string));
    (text(c, "description").split_whitespace().collect::<Vec<_>>().join(" "), all.join(" · "))
}

impl State {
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
                    self.open_tab(self.tab);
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
            Hit::PickPlugin(false) => self.browse(&self.proxy),
            Hit::PickPlugin(true) => self.pick_package(&self.proxy),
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
            _ => return false,
        }
        true
    }

    /// 设置 › 扩展 › 插件
    pub fn draw_plugins(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let asked = self.aide.plugins.is_some();
        let all: &[_] = if asked { &[("加一个", look::TINT, Hit::AddPlugin)] } else { &[] };
        let (x, w, clip) = self.draw_top(area, "", "一次带来几样技能、命令、MCP 服务、钩子；Claude Code 的插件也认", all, quads);
        let plugins = self.aide.plugins.clone().unwrap_or_default();
        if plugins.is_empty() {
            let note = if asked { "还没有。给一个 GitHub 地址，或者挑这台电脑上的文件夹".into() } else { self.aide_note() };
            self.words(&note, 12.5, false, x, clip[1], w, clip, look::FAINT);
        }
        // 写了是干什么的多一行
        let tall = |p: &Value| if about(p).0.is_empty() { ROW } else { ROW + 18.0 };
        let all: f32 = plugins.iter().map(tall).sum();
        let mut y = clip[1] - self.scrolled(clip[1], clip[3], all + 20.0);
        self.card([x, y, w, all], f32::INFINITY, clip, quads);
        for (i, p) in plugins.iter().enumerate() {
            if i > 0 {
                quads.push(Quad::new(x + 14.0, y, w - 28.0, 1.0, rgba(look::FILL2, 1.0), 0.0, clip));
            }
            if y + tall(p) > clip[1] && y < clip[3] {
                let off = p["enabled"] == false;
                let mut all = vec![(if off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchPlugin(i)), ("删掉…", look::FILL3, Hit::RemovePlugin(i))];
                // 从文件夹装的：再读一遍那个文件夹
                if p["source"]["type"] == "github" || p["sourceLabel"].as_str().and_then(bundle::local).is_some() {
                    all.insert(0, ("更新", look::FILL3, Hit::UpdatePlugin(i)));
                }
                let name = p["contents"]["title"].as_str().filter(|t| !t.is_empty()).or(p["name"].as_str()).unwrap_or("").to_string();
                let kind = if p["contents"]["format"] == "claude" { "Claude Code" } else { "" };
                let tag = [text(p, "version"), kind].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
                let (what, has) = about(p);
                let (tag, color) = if p["missing"] == true { ("文件夹不见了：删掉重装", look::AMBER) } else { (tag.as_str(), look::DIM) };
                let first = if what.is_empty() { &has } else { &what };
                self.draw_row(x, y, w, &name, (tag, color), (first, if what.is_empty() { look::FAINT } else { look::SOFT }), off, false, &all, clip, quads);
                if !what.is_empty() {
                    self.words(&has, 11.5, false, x + 14.0, y + 44.0, w - 28.0, clip, look::FAINT);
                }
            }
            y += tall(p);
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
            self.draw_field(0, [x, y, w, 36.0], "GitHub 地址，或者这台电脑上的文件夹、.zip", NO_CLIP, quads);
            let label = if busy { "正在看…" } else { "看看有什么" };
            let mut at = x;
            for (label, bg, fg, hit) in [(label, look::TINT, look::INK, Hit::SavePage),  ("选文件夹…", look::FILL2, look::INK, Hit::PickPlugin(false)), ("选打好的包…", look::FILL2, look::INK, Hit::PickPlugin(true)), ("取消", look::FILL2, look::SOFT, Hit::BackToList)] {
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
            _ => [s("author"), if c["format"] == "claude" { "Claude Code 插件".into() } else { String::new() }, text(&v, "sourceLabel").into()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "),
        };
        let (x, w, y) = self.draw_head(area, 640.0, title.trim(), &note, quads);
        let bottom = area[1] + area[3] - 84.0;
        let clip = [area[0], y, area[0] + area[2], bottom];
        let mut all: Vec<(String, bool, u32)> = wrap(&s("description"), 13.0, w).into_iter().map(|l| (l, false, look::INK)).collect();
        let list = parts(c);
        for (name, lines, runs) in &list {
            all.push((name.clone(), true, look::SOFT));
            all.extend(lines.iter().flat_map(|l| wrap(l, 13.0, w)).map(|l| (l, false, if *runs { look::AMBER } else { look::INK })));
        }
        let tall = |head: bool| if head { 34.0 } else { 20.0 };
        let mut ly = y - self.scrolled(y, bottom, all.iter().map(|l| tall(l.1)).sum());
        for (line, head, color) in &all {
            ly += tall(*head);
            if ly > y && ly - 20.0 < bottom {
                self.words(line, 13.0, *head, x, ly - 19.0, w, clip, *color);
            }
        }
        quads.push(Quad::new(x, bottom + 6.0, w, 1.0, rgba(look::FILL3, 1.0), 0.0, NO_CLIP));
        let label = if busy { "正在装…" } else if v["replaces"] == true { "换成这份" } else { "装上" };
        if v["unchanged"] == true {
            self.button(x, bottom + 18.0, "好", look::TINT, look::INK, Hit::BackToList, quads);
        } else {
            let r = self.button(x, bottom + 18.0, label, look::TINT, look::INK, Hit::SavePage, quads);
            let q = self.button(x + r[2] + 8.0, bottom + 18.0, "不要了", look::FILL2, look::SOFT, Hit::BackToList, quads);
            // 橙色的那些命令是真的会跑的
            if list.iter().any(|p| p.2) {
                let left = q[0] + q[2] + 14.0;
                self.words("橙色的会在那台机器上跑，看清楚再装；装上后它的钩子不用再单独信任", 12.0, false, left, bottom + 24.0, x + w - left, NO_CLIP, look::DIM);
            }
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
            ("技能（2）".to_string(), vec!["commit、pr".to_string()], false),
            ("命令（1）".into(), vec!["发版".into()], false),
            ("MCP 服务，用到时会启动（1）".into(), vec!["x-db：npx db".into()], true),
            ("钩子，到时候会自己跑（1）".into(), vec!["Stop：sh 〈插件文件夹〉/a.sh".into()], true),
            ("钩子，EDITH 没有这个时机，不会跑（1）".into(), vec!["SessionStart：b".into()], false),
        ];
        assert_eq!(parts(&c), want);
        let has = "2 个技能 · 1 个命令 · 1 个 MCP 服务 · 2 个钩子 · github.com/a/b".to_string();
        assert_eq!(about(&json!({ "contents": c, "sourceLabel": "github.com/a/b" })), ("写提交说明".into(), has));
    }
}
