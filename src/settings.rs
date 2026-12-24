//! 设置：盖在窗口上的弹窗，分组、分页、样子同 Friday 的（左栏六组，右边标题行和「×」，组里有几页的标题后面一排分段按钮，下面是那一页）。
//! 这里画弹窗自己和通用、智能体、工具、记忆几页；模型那页在 pages.rs，能力在 local.rs，插件、钩子在 plugins.rs，助手在 aide.rs。
//! 还有给正在跑的子智能体补一句。
//! 都存在大脑那台机器上，和 Friday 的设置是同一份文件。

use serde_json::Value;

use crate::composer::Composer;
use crate::gfx::{rgba, Quad, NO_CLIP};
use crate::brain::{Made, Secret};
use crate::files::bytes;
use crate::look;
use crate::when;
use crate::icon::Icon;
use crate::pages::{Kind, Page};
use crate::text::Src;
use crate::{chat, wrap, Hit, MODES, State};

/// 补一句的输入框（和 find.rs 的接着编号）
pub const TELL: usize = 103;
pub const ROW: f32 = 50.0;
/// 一段的标题那行
pub const PART: f32 = 46.0;
/// 大脑说这个服务要登录（mcp.rs 的 NEEDS_SIGN_IN）
const SIGN_IN: &str = "要登录";

/// 一页
#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Tab {
    General,
    Models,
    Powers,
    Agents,
    Loops,
    Improve,
    Memory,
    Tools,
    Hooks,
    Plugins,
    Aide,
}

/// 左栏的一组：叫什么、图标、里面的几页（头一页是没看过时开的）
type Group = (&'static str, Icon, &'static [(Tab, &'static str)]);

/// 名字、图标、怎么分都同 Friday 的
const GROUPS: [Group; 6] = [
    ("通用", Icon::Gear, &[(Tab::General, "")]),
    ("模型", Icon::Chip, &[(Tab::Models, "服务与密钥"), (Tab::Powers, "能力")]),
    ("智能体", Icon::Robot, &[(Tab::Agents, "常规"), (Tab::Loops, "定时任务"), (Tab::Improve, "自我改进")]),
    ("记忆", Icon::Brain, &[(Tab::Memory, "")]),
    ("扩展", Icon::Puzzle, &[(Tab::Tools, "工具"), (Tab::Hooks, "钩子"), (Tab::Plugins, "插件")]),
    ("助手", Icon::Sparkles, &[(Tab::Aide, "")]),
];

impl Tab {
    /// 在第几组
    fn group(self) -> usize {
        GROUPS.iter().position(|g| g.2.iter().any(|p| p.0 == self)).unwrap_or(0)
    }
}

/// 每一组上次看的是哪一页
#[derive(Clone, Copy)]
pub struct Last([Tab; GROUPS.len()]);

impl Default for Last {
    fn default() -> Last {
        Last(GROUPS.map(|g| g.2[0].0))
    }
}

/// 左栏多宽、标题行多高（同 Friday 的）
const LEFT: f32 = 200.0;
const HEAD: f32 = 52.0;

/// 一行右边的按钮
pub type Buttons<'a> = &'a [(&'a str, u32, Hit)];

impl State {
    /// 打开设置，停在上次那页
    pub fn open_settings(&mut self) {
        if !self.in_sheet() {
            self.open_tab(self.tab);
        }
    }

    /// 除了「通用」都存在大脑那台：连着、是全权的才看得了、改得了
    pub fn reachable(&self) -> bool {
        self.brain.manage && self.brain.connected()
    }

    pub fn open_tab(&mut self, tab: Tab) {
        self.drop_plugin();
        self.tab = tab;
        self.tabs.0[tab.group()] = tab;
        match tab {
            Tab::General => {
                self.brain.page_error.clear();
                if self.reachable() {
                    self.brain.look_space();
                }
                self.sheet(Page::new(Kind::General));
            }
            Tab::Models => self.open_models(),
            Tab::Powers => {
                self.brain.look_models();
                self.list_models();
            }
            Tab::Agents | Tab::Loops | Tab::Improve => self.list_agents(),
            Tab::Tools | Tab::Hooks | Tab::Plugins => {
                self.brain.look_tools();
                self.retry_aide();
                self.aide.plugged = false;
                self.list_tools();
            }
            Tab::Memory => self.list_memos(String::new()),
            Tab::Aide => self.list_aide(),
        }
    }

    fn list_memos(&mut self, query: String) {
        self.brain.page_error.clear();
        self.brain.forget_memos();
        let mut p = Page::new(Kind::Memory { open: None, editing: None, query: query.clone(), away: false });
        let mut search = Composer::new(&mut self.text.fs, 14.0);
        search.set(&query);
        p.fields = vec![search];
        self.sheet(p);
    }

    /// 扩展那几页
    fn list_tools(&mut self) {
        self.brain.page_error.clear();
        self.brain.def = None;
        self.brain.look_defs();
        self.sheet(Page::new(Kind::Tools { form: None }));
    }

    /// 智能体那几页
    fn list_agents(&mut self) {
        self.brain.page_error.clear();
        self.brain.look_usual();
        self.brain.look_own();
        self.brain.look_stops();
        self.retry_aide();
        self.sheet(Page::new(if self.tab == Tab::Improve { Kind::Improve(Default::default()) } else { Kind::Agents }));
    }

    /// 填一个子智能体、命令、技能；old 是原来的样子，没有是新加。最后一个框是内容
    fn edit_def(&mut self, made: Made, old: Option<&Value>) {
        self.brain.page_error.clear();
        let text = |key: &str| old.map_or("", |old| old[key].as_str().unwrap_or(""));
        let mut p = Page::new(Kind::Def { made, old: text("name").into() });
        let keys: &[&str] = match made {
            Made::Agent => &["name", "description", "tools", "body"],
            Made::Command => &["name", "description", "hint", "body"],
            Made::Skill => &["name", "description", "body"],
        };
        p.fields = keys.iter().map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        let body = p.fields.len() - 1;
        p.fields[body].wide = Some(560.0);
        for (field, key) in p.fields.iter_mut().zip(keys) {
            field.set(text(key));
        }
        // 从头看起
        p.fields[body].go(crate::composer::Go::Start, false);
        self.sheet(p);
    }

    fn edit_own(&mut self) {
        self.brain.page_error.clear();
        let mut p = Page::new(Kind::Own);
        let mut body = Composer::new(&mut self.text.fs, 14.0);
        body.wide = Some(600.0);
        body.set(self.brain.own.as_deref().unwrap_or(""));
        body.go(crate::composer::Go::Start, false);
        p.fields = vec![body];
        self.sheet(p);
    }

    /// 要改的那个读回来了：还在这页就打开
    pub fn follow_def(&mut self) {
        let Some(def) = self.brain.def.take() else { return };
        if !matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Tools { form: None })) {
            return;
        }
        // 点的是哪种，看它的文件在哪一段
        let made = match self.brain.defs.iter().find(|d| def["file"] == d.file.as_str()) {
            Some(d) if d.agent => Made::Agent,
            Some(_) => Made::Command,
            None => Made::Skill,
        };
        self.edit_def(made, Some(&def));
    }

    /// 光标在一大段字的框里（回车是换行）
    pub fn in_body(&self) -> bool {
        self.page.as_ref().is_some_and(|p| match p.kind {
            Kind::Def { .. } => p.focus == p.fields.len() - 1 && self.focus_id() == Some(p.focus),
            Kind::Hooks | Kind::Own => self.focus_id() == Some(0),
            // 改的是排好版的一段；新加的多半一行，回车就加
            Kind::Tools { form: Some(ref old) } => !old.is_empty() && self.focus_id() == Some(0),
            Kind::Script(_) => self.focus_id() == Some(p.focus) && self.in_script(p.focus),
            _ => false,
        })
    }

    /// 存好了、不填了：回到列表
    pub fn back_to_list(&mut self) {
        self.drop_plugin();
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Tools { .. } | Kind::Script(_) | Kind::Def { .. } | Kind::Plugin { .. } | Kind::Hooks) => self.list_tools(),
            Some(Kind::Memory { query, .. }) => {
                let query = query.clone();
                self.list_memos(query);
            }
            Some(Kind::Own | Kind::Stops | Kind::Improve(_) | Kind::Prompts(_)) => self.list_agents(),
            Some(Kind::Channel(_) | Kind::Room(_) | Kind::AideMore(_) | Kind::Print) => self.list_aide(),
            Some(Kind::Fetch(_) | Kind::Tune(..) | Kind::Abilities { .. } | Kind::Secret(_) | Kind::Sweep(_) | Kind::Service(_)) => self.list_models(),
            Some(Kind::Fine { .. }) => self.leave_fine(),
            Some(Kind::Timbre(_)) => self.leave_timbre(),
            Some(Kind::Bring { .. } | Kind::Store) => self.sheet(Page::new(Kind::General)),
            _ => {}
        }
        self.brain.page_error.clear();
    }

    /// 加一个、改一个 MCP 服务
    fn edit_server(&mut self, old: Option<(String, String)>) {
        self.brain.page_error.clear();
        let mut p = Page::new(Kind::Tools { form: Some(old.as_ref().map_or(String::new(), |o| o.0.clone())) });
        p.fields = (0..2).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        p.fields[0].wide = Some(560.0);
        if let Some((name, config)) = old {
            p.fields[0].set(&config);
            p.fields[0].go(crate::composer::Go::Start, false);
            p.fields[1].set(&name);
        }
        self.sheet(p);
    }

    /// 填一个密钥；old 是换掉哪个的，空的是新加
    fn edit_secret(&mut self, old: String) {
        self.brain.page_error.clear();
        let mut p = Page::new(Kind::Secret(old.clone()));
        p.fields = (0..if old.is_empty() { 2 } else { 1 }).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        p.fields.last_mut().unwrap().secret = true;
        self.sheet(p);
    }

    fn edit_memo(&mut self, id: Option<String>) {
        self.brain.page_error.clear();
        let query = match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Memory { query, .. }) => query.clone(),
            _ => String::new(),
        };
        let mut field = Composer::new(&mut self.text.fs, 14.0);
        field.wide = Some(560.0);
        if let Some(memo) = id.as_ref().and_then(|id| self.brain.memos.iter().find(|m| m.id == *id)) {
            field.set(&memo.text);
        }
        let mut p = Page::new(Kind::Memory { open: None, editing: Some(id.unwrap_or_default()), query, away: false });
        p.fields = vec![field];
        self.sheet(p);
    }

    /// 填好了（回车、点保存）
    pub fn save_page(&mut self) {
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Channel(_) | Kind::Room(_))) {
            return self.save_channel();
        }
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::AideMore(_))) {
            return self.save_name();
        }
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Plugin { .. } | Kind::Hooks)) {
            return self.save_plugin();
        }
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Script(_))) {
            return self.save_script();
        }
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Fetch(_))) {
            return self.hunt();
        }
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Abilities { .. })) {
            return self.save_ability();
        }
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Improve(_))) {
            return self.save_improve();
        }
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Store)) {
            self.press_store(Hit::Store(crate::store::Do::All));
            return;
        }
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Timbre(_))) {
            return self.save_timbre();
        }
        let Some(p) = self.page.as_ref().filter(|_| !self.brain.waiting) else { return };
        let at = |i: usize| p.fields.get(i).map_or("", |f| f.text.trim());
        match &p.kind {
            Kind::Tools { form: Some(old) } if !at(0).is_empty() => self.brain.add_server(old, at(1), at(0)),
            Kind::Secret(old) if old.is_empty() => {
                let name = at(0).to_uppercase();
                match self.brain.secrets.as_ref().is_some_and(|all| all.iter().any(|s| s.name == name)) {
                    true => self.brain.page_error = format!("已经有 {name} 了：要换新的，点它那行的「换掉」"),
                    false => self.brain.save_secret(&name, at(1)),
                }
            }
            Kind::Secret(old) => self.brain.save_secret(old, at(0)),
            // 空着存就是不要了
            Kind::Own => self.brain.set_own(at(0)),
            Kind::Def { made, old } => self.brain.save_def(*made, old, [at(0), at(1), at(2), at(p.fields.len() - 1)]),
            // 列表里一条占一段，换行没有用
            Kind::Memory { editing: Some(id), .. } if !at(0).is_empty() => {
                let text = at(0).split_whitespace().collect::<Vec<_>>().join(" ");
                self.brain.save_memo(id, &text);
            }
            _ => {}
        }
    }

    /// 点开的那条记忆
    pub fn open_memo(&self) -> Option<String> {
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Memory { open, .. }) => open.clone(),
            _ => None,
        }
    }

    /// 这几页上点了什么；归这里管的回 true
    pub fn press_settings(&mut self, hit: Hit) -> bool {
        let server = |st: &State, i: usize| st.brain.servers.get(i).map(|s| (s.name.clone(), s.off));
        let opened = self.open_memo();
        match hit {
            Hit::Sheet => {}
            Hit::OpenSettings => self.open_settings(),
            Hit::Settings(tab) => self.open_tab(tab),
            Hit::Scheme(i) => {
                self.scheme = look::SCHEMES[i].0.to_string();
                self.places.keep_scheme(&self.scheme);
                self.dress();
            }
            Hit::Usual(i) => self.brain.set_usual(MODES[i].0),
            Hit::AddServer => self.edit_server(None),
            Hit::EditServer(i) => {
                let old = self.brain.servers.get(i).map(|s| (s.name.clone(), s.config.clone()));
                let failed = old.as_ref().and_then(|(name, _)| self.brain.checked.get(name)?.as_ref()?.as_ref().err().cloned());
                self.edit_server(old);
                // 列表里只放得下一行：连不上的完整原因在这看
                if let Some(e) = failed.filter(|e| e != SIGN_IN) {
                    self.brain.page_error = format!("连不上：{}", ends(&e, 3).join("\n"));
                }
            }
            Hit::SavePage => self.save_page(),
            Hit::BackToList => self.back_to_list(),
            Hit::CheckServer(i) => {
                if let Some((name, _)) = server(self, i) {
                    self.brain.check_server(&name);
                }
            }
            Hit::SignIn(i) => {
                if let Some((name, _)) = server(self, i) {
                    self.brain.sign_in(&name);
                }
            }
            Hit::SwitchServer(i) => {
                if let Some((name, off)) = server(self, i) {
                    self.brain.switch_server(&name, off);
                }
            }
            Hit::RemoveServer(i) => {
                if let Some((name, _)) = server(self, i) {
                    self.brain.remove_server(&name);
                }
            }
            Hit::Clear(i) => {
                if let Some(id) = self.brain.space.as_ref().and_then(|s| s.items.get(i)).map(|item| item.0.clone()) {
                    self.brain.clear_space(&id);
                }
            }
            Hit::NewSecret => self.edit_secret(String::new()),
            Hit::SwapSecret(i) | Hit::RemoveSecret(i) | Hit::ReleaseSecret(i) => {
                if let Some(name) = self.brain.secrets.as_ref().and_then(|all| all.get(i)).map(|s| s.name.clone()) {
                    match hit {
                        Hit::ReleaseSecret(_) => self.brain.release_secret(&name),
                        Hit::SwapSecret(_) => self.edit_secret(name),
                        _ => {
                            self.brain.remove_secret(&name);
                        }
                    }
                }
            }
            Hit::Skill(i) => {
                if let Some(file) = self.brain.skills.get(i).map(|s| s.file.clone()) {
                    self.view_file(&file);
                }
            }
            Hit::EditSkill(i) | Hit::RemoveSkill(i) => {
                if let Some(name) = self.brain.skills.get(i).map(|s| s.name.clone()) {
                    if matches!(hit, Hit::RemoveSkill(_)) {
                        self.brain.remove_def(Made::Skill, &name);
                    } else if !self.brain.waiting {
                        self.brain.read_def(Made::Skill, &name);
                    }
                }
            }
            Hit::NewDef(made) => self.edit_def(made, None),
            Hit::EditOwn => self.edit_own(),
            Hit::Stops => {
                self.brain.page_error.clear();
                self.sheet(Page::new(Kind::Stops));
            }
            Hit::Halt(i) => {
                if let Some((key, _, on)) = self.brain.stops.get(i).cloned() {
                    self.brain.set_stop(&key, !on);
                }
            }
            Hit::EditDef(i) | Hit::RemoveDef(i) | Hit::DefFile(i) => {
                if let Some(d) = self.brain.defs.get(i).cloned() {
                    let made = if d.agent { Made::Agent } else { Made::Command };
                    match hit {
                        Hit::EditDef(_) if self.brain.waiting => {}
                        Hit::EditDef(_) => self.brain.read_def(made, &d.name),
                        Hit::DefFile(_) => self.view_file(&d.file),
                        _ => {
                            self.brain.remove_def(made, &d.name);
                        }
                    }
                }
            }
            Hit::Memo(i) => {
                let id = self.brain.memos.get(i).map(|m| m.id.clone());
                if let Some(Page { kind: Kind::Memory { open, .. }, .. }) = self.page.as_mut() {
                    *open = id.filter(|id| open.as_ref() != Some(id));
                }
            }
            Hit::NewMemo => self.edit_memo(None),
            Hit::EditMemo => self.edit_memo(opened),
            Hit::PinMemo => {
                if let Some((id, pinned)) = opened.and_then(|id| self.brain.memos.iter().find(|m| m.id == id)).map(|m| (m.id.clone(), m.pinned)) {
                    self.brain.pin_memo(&id, !pinned);
                }
            }
            Hit::AwayMemos => {
                if let Some(Page { kind: Kind::Memory { open, away, .. }, scroll, .. }) = self.page.as_mut() {
                    (*open, *away, *scroll) = (None, !*away, 0.0);
                }
            }
            Hit::PutMemo => {
                if let (Some(id), Some(Page { kind: Kind::Memory { open, away, .. }, .. })) = (opened, self.page.as_mut()) {
                    *open = None;
                    self.brain.put_memo(&id, !*away);
                }
            }
            Hit::RemoveMemo => {
                if let Some(id) = opened {
                    self.brain.remove_memo(&id);
                }
            }
            _ => return false,
        }
        true
    }

    // ---------------- 画 ----------------

    /// 弹窗：后面的压暗，左栏几组，右边标题行、当前那页
    pub fn draw_sheet(&mut self, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let (sw, sh) = ((w - 80.0).min(1040.0), (h - 80.0).min(740.0));
        let (x, y) = (((w - sw) / 2.0).round(), ((h - sh) / 2.0).round());
        let split = x + LEFT;
        self.cover(w, h, [x, y, sw, sh], quads);
        quads.push(Quad::new(x, y, sw, sh, rgba(look::SIDE, 1.0), 16.0, [x, y, split, y + sh]));
        quads.push(Quad::new(x, y, sw, sh, rgba(look::BG, 1.0), 16.0, [split, y, x + sw, y + sh]));
        quads.push(Quad::new(split, y, 1.0, sh, rgba(look::FILL2, 1.0), 0.0, NO_CLIP));
        quads.push(Quad::new(split, y + HEAD, sw - LEFT, 1.0, rgba(look::FILL2, 1.0), 0.0, NO_CLIP));

        let mut ry = y + 12.0;
        let now = self.tab.group();
        for (i, (name, icon, _)) in GROUPS.into_iter().enumerate() {
            let r = [x + 10.0, ry, LEFT - 20.0, 32.0];
            let (tab, on) = (self.tabs.0[i], i == now);
            if on || self.over(r) {
                quads.push(Quad::fill(r, if on { look::FILL3 } else { look::FILL1 }, 6.0, NO_CLIP));
            }
            self.text.push(Src::Icon(icon, 18), r[0] + 9.0, r[1] + 7.0, NO_CLIP, look::ACCENT);
            self.words(name, 13.5, false, r[0] + 36.0, r[1] + 6.5, r[2] - 40.0, NO_CLIP, look::INK);
            self.hits.push((r, Hit::Settings(tab)));
            ry += 34.0;
        }

        let (title, _, pages) = GROUPS[now];
        let tx = split + 24.0;
        let at = tx + self.words(title, 16.0, true, tx, y + (HEAD - 22.0) / 2.0, 200.0, NO_CLIP, look::INK) + 20.0;
        if pages.len() > 1 {
            self.segments(at, y + 12.0, pages, quads);
        }
        self.corner(x + sw - 14.0, y + 12.0, "关闭", Hit::ClosePicker, look::SOFT, quads);

        let area = [split + 1.0, y + HEAD + 1.0, sw - LEFT - 1.0, sh - HEAD - 2.0];
        if self.tab != Tab::General && !self.reachable() {
            let why = if self.place.is_none() { "先打开一个目录，连上那里的 EDITH 才看得到" } else if self.brain.connected() { "那台机器上的 EDITH 旧了，还不会这个：等它更新" } else { "还没连上那里的 EDITH，连上了才看得到" };
            self.words(why, 13.0, false, area[0] + 24.0, area[1] + 20.0, area[2] - 48.0, NO_CLIP, look::DIM);
            return;
        }
        let rails = self.rail_count();
        self.draw_page(area, quads);
        self.draw_rails(rails, quads);
    }

    /// 标题后面的分段按钮
    fn segments(&mut self, x: f32, y: f32, pages: &[(Tab, &str)], quads: &mut Vec<Quad>) {
        let wide: Vec<f32> = pages.iter().map(|p| self.text.label(p.1, 13.0, false, None).1 + 24.0).collect();
        quads.push(Quad::fill([x, y, wide.iter().sum::<f32>() + 4.0, 28.0], look::FILL1, 14.0, NO_CLIP));
        let mut at = x + 2.0;
        for (&(tab, name), w) in pages.iter().zip(wide) {
            let r = [at, y + 2.0, w, 24.0];
            let on = tab == self.tab;
            if on || self.over(r) {
                quads.push(Quad::fill(r, if on { look::FILL3 } else { look::FILL2 }, 12.0, NO_CLIP));
            }
            self.words(name, 13.0, false, at + 12.0, y + 5.0, w, NO_CLIP, if on { look::INK } else { look::SOFT });
            self.hits.push((r, Hit::Settings(tab)));
            at += w;
        }
    }

    /// 几行一块的底：圆角，行和行之间一道线
    pub fn card(&mut self, r: [f32; 4], row: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        if r[3] < 1.0 {
            return;
        }
        quads.push(Quad::fill(r, look::FILL1, 10.0, clip));
        for i in 1..(r[3] / row).round() as usize {
            quads.push(Quad::new(r[0] + 14.0, r[1] + i as f32 * row, r[2] - 28.0, 1.0, rgba(look::FILL2, 1.0), 0.0, clip));
        }
    }

    /// 开关
    pub fn switch(&mut self, right: f32, y: f32, on: bool, hit: Hit, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let r = [right - 36.0, y, 36.0, 20.0];
        quads.push(Quad::fill(r, if on { look::ACCENT } else { look::FILL3 }, 10.0, clip));
        let knob = if on { r[0] + 18.0 } else { r[0] + 2.0 };
        quads.push(Quad::new(knob, y + 2.0, 16.0, 16.0, rgba(0xFFFFFF, 1.0), 8.0, clip));
        let area = [r[0] - 6.0, y - 8.0, 48.0, 36.0];
        self.name("", area, Some(on));
        self.hit_in(area, clip, hit);
    }

    pub fn draw_general(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, top, bottom) = (area[0] + 24.0, area[2] - 48.0, area[1], area[1] + area[3]);
        let clip = [area[0], top, area[0] + area[2], bottom];
        let (part, row) = (40.0, 52.0);
        let far = self.place.as_ref().is_some_and(|p| p.host.is_some());
        let mut y = top - self.scrolled(top, bottom, part * 7.0 + Self::keys_height() + row * if far { 11.0 } else { 10.0 } + 30.0 + self.space_height());

        self.words("关于", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        y += part;
        self.card([x, y, w, row * 2.0], row, clip, quads);
        let version = crate::update::TAG.unwrap_or("开发版");
        let update = self.update.as_ref().map(|u| format!("重启更新到 {}", u.tag));
        let about = match (&update, &self.update_failed) {
            (Some(_), _) => "新版本下好了".into(),
            (_, Some(why)) => format!("上次看新版本没成功，过一小时再试：{why}"),
            _ if crate::update::TAG.is_some() => "有新版本会自己下好".into(),
            _ => "自己编的，不会自动更新".to_string(),
        };
        let left = match &update {
            Some(label) => self.buttons(x + w - 14.0, y + 12.0, &[(label, look::TINT, Hit::Update)], clip, quads),
            None => x + w - 14.0,
        };
        let brain = if self.brain.connected() { self.brain.server.clone() } else { "没连着".into() };
        for (i, (name, detail)) in [(format!("EDITH 桌面版 {version}"), about), ("连着的大脑".into(), brain)].into_iter().enumerate() {
            let (ry, room) = (y + i as f32 * row, if i == 0 { left - x - 28.0 } else { w - 28.0 });
            self.words(&name, 14.0, false, x + 14.0, ry + 7.0, room, clip, look::INK);
            self.words(&detail, 11.5, false, x + 14.0, ry + 28.0, room, clip, look::FAINT);
        }
        y += row * 2.0;

        self.words("大小", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        y += part;
        self.card([x, y, w, row], row, clip, quads);
        let keys = if cfg!(target_os = "macos") { "⌘+ 放大，⌘- 缩小，⌘0 原样" } else { "Ctrl+加号 放大，Ctrl+减号 缩小，Ctrl+0 原样" };
        self.words(&format!("界面大小 {}%", (self.zoom * 100.0).round()), 14.0, false, x + 14.0, y + 7.0, w * 0.6, clip, look::INK);
        self.words(keys, 11.5, false, x + 14.0, y + 28.0, w * 0.6, clip, look::FAINT);
        self.buttons(x + w - 14.0, y + 12.0, &[("原样", look::FILL3, Hit::Zoom(0)), ("小一点", look::FILL3, Hit::Zoom(-1)), ("大一点", look::FILL3, Hit::Zoom(1))], clip, quads);
        y += row;

        self.words("对话内容", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        y += part;
        self.card([x, y, w, row], row, clip, quads);
        let full = self.kept.borrow().full();
        let (now, detail) = if full { ("完整", "显示思考过程；连着的几步都做完了收成一行") } else { ("精简", "不显示思考过程；连着的几步收成一行，还在做时是最后一步") };
        let on = |on: bool| if on { look::TINT } else { look::FILL3 };
        let left = self.buttons(x + w - 14.0, y + 12.0, &[("完整", on(full), Hit::Full(true)), ("精简", on(!full), Hit::Full(false))], clip, quads);
        self.words(now, 14.0, false, x + 14.0, y + 7.0, left - x - 28.0, clip, look::INK);
        self.words(detail, 11.5, false, x + 14.0, y + 28.0, left - x - 28.0, clip, look::FAINT);
        y += row;

        self.words("快捷键", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        self.text_right("点一下再按新的，Esc 不改", x + w, y + 15.0, clip, look::FAINT);
        y += part;
        self.draw_keys(x, y, w, clip, quads);
        y += Self::keys_height();

        let bar = if cfg!(target_os = "macos") { "菜单栏" } else { "托盘" };
        self.words(bar, 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        y += part;
        self.card([x, y, w, row], row, clip, quads);
        self.words(&format!("在{bar}放一个图标"), 14.0, false, x + 14.0, y + 7.0, w - 90.0, clip, look::INK);
        self.words("谁在等你、谁在跑看得到；关掉窗口只是藏起来，退出在它的菜单里", 11.5, false, x + 14.0, y + 28.0, w - 90.0, clip, look::FAINT);
        let on = self.kept.borrow().tray();
        self.switch(x + w - 14.0, y + 16.0, on, Hit::Tray, clip, quads);
        y += row;

        self.words("配色", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        self.text_right("深浅跟着系统", x + w, y + 15.0, clip, look::FAINT);
        y += part;
        self.card([x, y, w, row * 3.0], row, clip, quads);
        for (i, scheme) in look::SCHEMES.iter().enumerate() {
            let ry = y + i as f32 * row;
            let r = [x + 4.0, ry + 3.0, w - 8.0, row - 6.0];
            if self.over(r) {
                quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
            }
            self.hit_in(r, clip, Hit::Scheme(i));
            // 样子：侧边栏、底、强调
            let [bg, side, _, accent] = if self.dark { scheme.4 } else { scheme.3 };
            let (sx, sy) = (x + 14.0, ry + 13.0);
            quads.push(Quad::new(sx - 1.0, sy - 1.0, 38.0, 28.0, rgba(look::FILL3, 1.0), 7.0, clip));
            quads.push(Quad::new(sx, sy, 36.0, 26.0, rgba(side, 1.0), 6.0, [sx, sy.max(clip[1]), (sx + 13.0).min(clip[2]), clip[3]]));
            quads.push(Quad::new(sx, sy, 36.0, 26.0, rgba(bg, 1.0), 6.0, [sx + 13.0, sy.max(clip[1]), clip[2], clip[3]]));
            quads.push(Quad::new(sx + 19.0, sy + 9.0, 11.0, 8.0, rgba(accent, 1.0), 4.0, clip));
            self.words(scheme.1, 14.0, false, x + 64.0, ry + 7.0, w - 110.0, clip, look::INK);
            self.words(scheme.2, 11.5, false, x + 64.0, ry + 28.0, w - 110.0, clip, look::FAINT);
            let now = scheme.0 == self.scheme || (i == 0 && self.scheme.is_empty());
            self.picked(r, now);
            if now {
                self.words("✓", 15.0, true, x + w - 32.0, ry + 15.0, 20.0, clip, look::ACCENT);
            }
        }
        y += row * 3.0;

        self.words("配置", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        y += part;
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        self.card([x, y, w, if host.is_some() { row * 3.0 } else { row * 2.0 }], row, clip, quads);
        if let Some(host) = host {
            let left = self.buttons(x + w - 14.0, y + 12.0, &[("看看缺什么", look::FILL3, Hit::Carry)], clip, quads);
            self.words(&format!("把这台电脑的带到 {host}"), 14.0, false, x + 14.0, y + 7.0, left - x - 28.0, clip, look::INK);
            self.words("模型、在线服务和密钥（换过的能更新）、记忆、MCP 服务、插件、技能、命令、子智能体；别的已经有的不动", 11.5, false, x + 14.0, y + 28.0, left - x - 28.0, clip, look::FAINT);
            y += row;
        }
        let left = match self.brain.connected() {
            true => self.buttons(x + w - 14.0, y + 12.0, &[("看看有什么", look::FILL3, Hit::Bring)], clip, quads),
            false => x + w - 14.0,
        };
        self.words("从 Claude Code、Codex、Xcode、Hermes 导入", 14.0, false, x + 14.0, y + 7.0, left - x - 28.0, clip, look::INK);
        self.words("记忆、MCP 服务、技能；找的是大脑那台机器上的", 11.5, false, x + 14.0, y + 28.0, left - x - 28.0, clip, look::FAINT);
        y += row;
        let mode = self.kept.borrow().news().to_string();
        let on = |it: &str| if it == mode { look::TINT } else { look::FILL3 };
        let all = [("提一句", on(""), Hit::News("")), ("直接导入", on("auto"), Hit::News("auto")), ("不管", on("off"), Hit::News("off"))];
        let left = self.buttons(x + w - 14.0, y + 12.0, &all, clip, quads);
        let detail = match mode.as_str() {
            "auto" => "每次打开看一遍，新的直接导入",
            "off" => "要的时候自己点上面那行",
            _ => "每次打开看一遍，有新的写在会话列表下面",
        };
        self.words("它们里头有新的时", 14.0, false, x + 14.0, y + 7.0, left - x - 28.0, clip, look::INK);
        self.words(detail, 11.5, false, x + 14.0, y + 28.0, left - x - 28.0, clip, look::FAINT);
        self.draw_space(x, y + row, w, clip, quads);
    }

    fn space_height(&self) -> f32 {
        let shown = self.brain.space.as_ref().filter(|_| self.reachable());
        shown.map_or(0.0, |s| 40.0 + (1 + s.items.iter().filter(|item| item.1 > 0).count()) as f32 * 52.0) + if self.brain.page_error.is_empty() { 0.0 } else { 24.0 }
    }

    /// 大脑那台的数据目录里各样东西占多少，没用的能清
    fn draw_space(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(space) = self.brain.space.clone().filter(|_| self.reachable()) else { return };
        let row = 52.0;
        let rows: Vec<_> = space.items.iter().enumerate().filter(|(_, item)| item.1 > 0).collect();
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        let title = format!("存储 · {}", bytes(space.total()));
        self.words(&title, 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        if let Some(free) = space.free {
            self.text_right(&format!("{}所在的盘还剩 {}", host.map_or(String::new(), |h| format!("{h} 上")), bytes(free)), x + w, y + 15.0, clip, look::FAINT);
        }
        y += 40.0;
        self.card([x, y, w, (rows.len() + 1) as f32 * row], row, clip, quads);
        for (n, (i, (id, size, spare))) in rows.iter().enumerate() {
            let ry = y + n as f32 * row;
            let (name, about, clears) = match id.as_str() {
                "talks" => ("对话", "包括子智能体的和改动记录；删对话在左边的列表里", ""),
                "uploads" => ("发过的图和附件", "哪段对话都没在用、放了 7 天的可以清掉", "清掉没在用的"),
                "logs" => ("日志", "7 天没再写的可以清掉", "清掉旧的"),
                "trash" => ("删掉的技能、子智能体，带会话时换掉的旧文件", "清掉就找不回来了", "都清掉"),
                "powers" => ("本地能力和工具", "本地能力在「模型」页删", ""),
                _ => ("别的", "记忆、配置、助手的记录", ""),
            };
            let mut right = x + w - 14.0;
            self.text_right(&bytes(*size), right, ry + 18.0, clip, look::SOFT);
            right -= 78.0;
            if *spare > 0 && !clears.is_empty() {
                right = self.buttons(right, ry + 12.0, &[(&format!("{clears} {}…", bytes(*spare)), look::FILL3, Hit::Clear(*i))], clip, quads);
            }
            self.words(name, 14.0, false, x + 14.0, ry + 7.0, right - x - 28.0, clip, look::INK);
            self.words(about, 11.5, false, x + 14.0, ry + 28.0, right - x - 28.0, clip, look::FAINT);
        }
        y += rows.len() as f32 * row;
        self.draw_row(x, y, w, "放在哪", ("", look::DIM), (&space.path, look::FAINT), false, true, &[("换个地方", look::FILL3, Hit::Store(crate::store::Do::Open))], clip, quads);
        self.words(&self.brain.page_error.clone(), 11.5, false, x, y + row + 8.0, w, clip, look::RED);
    }

    /// 列表里的一行：名字、小标记、说明，开关一直在最右，别的按钮移上去才有（keep：一直有）；返回名字和标记到哪为止
    #[allow(clippy::too_many_arguments)]
    pub fn draw_row(&mut self, x: f32, y: f32, w: f32, name: &str, tag: (&str, u32), detail: (&str, u32), faint: bool, keep: bool, buttons: Buttons, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let (x, w) = (x + 14.0, w - 28.0);
        let r = [x - 10.0, y + 3.0, w + 20.0, ROW - 6.0];
        let over = self.over(r) && self.mouse.1 > clip[1];
        if over {
            quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
        }
        // 开、关：一直看得到的开关，在最右边；写着「关着」的就不用了
        let turn = buttons.iter().position(|b| matches!(b.0, "打开" | "关掉"));
        let (mut right, mut rest, mut tag) = (x + w, buttons.to_vec(), tag);
        if let Some(i) = turn {
            let (label, _, hit) = rest.remove(i);
            self.switch(right, y + 15.0, label == "关掉", hit, clip, quads);
            right -= 48.0;
            tag.0 = if tag.0 == "关着" { "" } else { tag.0 };
        }
        // 别的鼠标放上去才有：键盘在走就都摆出来，读屏软件那边没画也能按
        let left = if over || keep || self.ring.is_some() {
            self.buttons(right, y + 10.0, &rest, clip, quads)
        } else {
            if self.heard() {
                self.unseen(right, y + 10.0, &rest, clip);
            }
            right
        };
        let room = left - x - 12.0;
        let tag_w = if tag.0.is_empty() { 0.0 } else { self.text.label(tag.0, 11.5, false, None).1 + 12.0 };
        let lw = self.words(name, 14.0, false, x, y + 5.0, room - tag_w, clip, if faint { look::DIM } else { look::INK });
        self.words(tag.0, 11.5, false, x + lw + 10.0, y + 7.5, tag_w, clip, tag.1);
        self.words(detail.0, 11.5, false, x, y + 26.0, room, clip, detail.1);
        x + lw + if tag_w > 0.0 { tag_w - 2.0 } else { 0.0 }
    }

    /// 一页的开头：一行说明、右边的按钮、出错的那行；返回左边、宽、下面能滚的那块
    pub fn draw_top(&mut self, area: [f32; 4], note: &str, all: Buttons, quads: &mut Vec<Quad>) -> (f32, f32, [f32; 4]) {
        let (x, w, y) = self.draw_head(area, 640.0, "", note, quads);
        if !all.is_empty() {
            self.buttons(x + w, y - 38.0, all, NO_CLIP, quads);
        }
        let top = self.draw_page_error(x, y, w);
        (x, w, [area[0], top, area[0] + area[2], area[1] + area[3]])
    }

    pub fn draw_tools(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        match self.tab {
            Tab::Hooks => return self.draw_hooks(area, quads),
            Tab::Plugins => return self.draw_plugins(area, quads),
            _ => {}
        }
        let (x, w, clip) = self.draw_top(area, "存在大脑那台机器上，和 Friday 用的是同一份；下一句话起生效", &[], quads);
        let (top, bottom) = (clip[1], clip[3]);
        let (servers, skills, defs) = (self.brain.servers.clone(), self.brain.skills.clone(), self.brain.defs.clone());
        let agents = defs.iter().filter(|d| d.agent).count();
        let none = |n: usize| if n == 0 { 34.0 } else { n as f32 * ROW };
        let total = PART * 4.0 + none(servers.len()) + none(skills.len()) + none(agents) + none(defs.len() - agents) + self.scripts_height() + self.toolbox_height() + 20.0;
        let mut ry = top - self.scrolled(top, bottom, total);
        let shown = |y: f32| y + ROW > top && y < bottom;

        self.words("MCP 服务", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        self.buttons(x + w, ry + 8.0, &[("加一个", look::TINT, Hit::AddServer)], clip, quads);
        ry += PART;
        if servers.is_empty() {
            self.words("还没有。加上的工具用到时才连", 12.5, false, x, ry, w, clip, look::FAINT);
        }
        self.card([x, ry, w, servers.len() as f32 * ROW], ROW, clip, quads);
        for (i, s) in servers.iter().enumerate().filter(|(i, _)| shown(ry + *i as f32 * ROW)) {
            let state = match &self.brain.checked.get(&s.name) {
                _ if s.off => String::new(),
                Some(None) if self.brain.signing.as_ref().is_some_and(|(name, _)| *name == s.name) => "在浏览器里登录…".into(),
                Some(None) => "正在连…".into(),
                Some(Some(Err(e))) if e == SIGN_IN => "要登录".into(),
                Some(Some(Err(e))) => format!("连不上：{}", ends(e, 1).join("　")),
                _ => s.tools.map_or("还没连过".into(), |n| format!("{n} 个工具")),
            };
            let failed = state.starts_with("连不上");
            let sign = matches!(self.brain.checked.get(&s.name), Some(Some(Err(e))) if e == SIGN_IN || e.starts_with("没登录成") || e.starts_with("等了五分钟"));
            let detail = if failed || state.is_empty() { state.clone() } else { format!("{state} · {}", s.what) };
            let detail = if detail.is_empty() { s.what.clone() } else { detail };
            let turn = if s.off { "打开" } else { "关掉" };
            let mut all: Vec<(&str, u32, Hit)> = Vec::new();
            if sign && !s.off {
                all.push(("登录", look::TINT, Hit::SignIn(i)));
            } else if !s.off {
                all.push(("连一下", look::FILL3, Hit::CheckServer(i)));
            }
            // 插件带的跟着插件：改了、删了，下回又照插件里写的来
            let own = s.plugin.is_empty();
            if own && !s.config.is_empty() {
                all.push(("改", look::FILL3, Hit::EditServer(i)));
            }
            all.push((turn, look::FILL3, Hit::SwitchServer(i)));
            if own {
                all.push(("删掉…", look::FILL3, Hit::RemoveServer(i)));
            }
            let tag = if s.off { "关着".into() } else if s.project { "这个项目的".into() } else if own { String::new() } else { format!("插件 {}", s.plugin) };
            self.draw_row(x, ry + i as f32 * ROW, w, &s.name, (&tag, look::DIM), (&detail, if failed { look::RED } else { look::FAINT }), s.off, sign, &all, clip, quads);
        }
        ry += none(servers.len());

        self.words("技能", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        let mut ways = vec![("写一个", look::TINT, Hit::NewDef(Made::Skill))];
        if self.aide.plugins.is_some() {
            ways.push(("从别处装", look::FILL2, Hit::AddPlugin));
        }
        self.buttons(x + w, ry + 8.0, &ways, clip, quads);
        ry += PART;
        if skills.is_empty() {
            self.words("还没有。一类事该怎么做写成一份，用到时模型自己翻出来照着做", 12.5, false, x, ry, w, clip, look::FAINT);
        }
        self.card([x, ry, w, skills.len() as f32 * ROW], ROW, clip, quads);
        for (i, s) in skills.iter().enumerate().filter(|(i, _)| shown(ry + *i as f32 * ROW)) {
            let all: &[(&str, u32, Hit)] = if s.source == "EDITH" {
                &[("改", look::FILL3, Hit::EditSkill(i)), ("看文件", look::FILL3, Hit::Skill(i)), ("删掉…", look::FILL3, Hit::RemoveSkill(i))]
            } else {
                &[("看文件", look::FILL3, Hit::Skill(i))]
            };
            self.draw_row(x, ry + i as f32 * ROW, w, &s.name, (&s.source, look::DIM), (&s.about, look::FAINT), false, false, all, clip, quads);
        }
        ry += none(skills.len());

        for (made, title, empty, from, n) in [
            (Made::Command, "命令", "还没有。加上以后在输入框里打「/名字」就能用", agents, defs.len() - agents),
            (Made::Agent, "子智能体", "还没有。主智能体派活时按各自的说明挑人", 0, agents),
        ] {
            self.words(title, 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
            self.buttons(x + w, ry + 8.0, &[("加一个", look::TINT, Hit::NewDef(made))], clip, quads);
            ry += PART;
            if n == 0 {
                self.words(empty, 12.5, false, x, ry, w, clip, look::FAINT);
            }
            self.card([x, ry, w, n as f32 * ROW], ROW, clip, quads);
            for i in (from..from + n).filter(|i| ry + (*i - from + 1) as f32 * ROW > top && ry + ((*i - from) as f32) * ROW < bottom) {
                let d = &defs[i];
                let all: &[(&str, u32, Hit)] = if d.fixed {
                    &[("看文件", look::FILL3, Hit::DefFile(i))]
                } else {
                    &[("改", look::FILL3, Hit::EditDef(i)), ("看文件", look::FILL3, Hit::DefFile(i)), ("删掉…", look::FILL3, Hit::RemoveDef(i))]
                };
                let name = if made == Made::Agent { d.name.clone() } else { format!("/{}", d.name) };
                self.draw_row(x, ry + (i - from) as f32 * ROW, w, &name, (&d.source, look::DIM), (&d.about, look::FAINT), false, false, all, clip, quads);
            }
            ry += none(n);
        }

        self.draw_scripts(x, ry, w, clip, quads);
        ry += self.scripts_height();

        self.draw_toolbox(x, ry, w, clip, quads);
    }

    pub fn secrets_height(&self) -> f32 {
        self.brain.secrets.as_ref().map_or(0.0, |_| match self.other_secrets().len() {
            0 => PART + 34.0,
            n => PART + n as f32 * ROW,
        })
    }

    /// 上面几家服务用的不再列一遍（在那家里换）：剩下的是第几个
    fn other_secrets(&self) -> Vec<usize> {
        let shops = crate::services::shops(&self.brain);
        let all = self.brain.secrets.iter().flatten().enumerate();
        all.filter(|(_, s)| !shops.iter().any(|shop| shop.secret == s.name)).map(|(i, _)| i).collect()
    }

    /// 模型下面的密钥
    pub fn draw_secrets(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(secrets) = self.brain.secrets.clone() else { return };
        let others = self.other_secrets();
        self.words(if others.len() < secrets.len() { "其他密钥" } else { "密钥" }, 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        self.buttons(x + w, y + 8.0, &[("加一个", look::TINT, Hit::NewSecret), ("查旧对话", look::FILL2, Hit::Sweep(crate::sweep::Do::Open))], clip, quads);
        y += PART;
        if others.is_empty() {
            self.words("还没有。智能体缺哪个会来问你要；你贴在话里的、命令输出里的会自动收进来", 12.5, false, x, y, w, clip, look::FAINT);
        }
        self.card([x, y, w, others.len() as f32 * ROW], ROW, clip, quads);
        for i in others {
            let Secret { name, users, from } = &secrets[i];
            if y + ROW > clip[1] && y < clip[3] {
                let detail = match from {
                    Some((from, at)) if users.is_empty() => format!("自动收进来的 · {from} · {}", when::clock(*at / 1000, when::today())),
                    _ if users.is_empty() => "没看到模型、服务在用；命令、脚本里可能写着它".to_string(),
                    _ => format!("用在 {users}"),
                };
                let mut all = vec![("换掉", look::FILL3, Hit::SwapSecret(i)), ("删掉…", look::FILL3, Hit::RemoveSecret(i))];
                if from.is_some() {
                    all.insert(0, ("不是密钥", look::FILL3, Hit::ReleaseSecret(i)));
                }
                self.draw_row(x, y, w, name, ("", look::DIM), (&detail, look::FAINT), false, false, &all, clip, quads);
            }
            y += ROW;
        }
    }

    pub fn draw_agents(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        if self.tab == Tab::Loops {
            return self.draw_loops(area, quads);
        }
        let (x, w, clip) = self.draw_top(area, "都存在大脑那台机器上，下一句话起生效", &[], quads);
        let usual = MODES.iter().position(|m| m.0 == self.brain.usual);
        let own = self.brain.own.clone();
        let parts = usize::from(usual.is_some()) + usize::from(own.is_some()) + usize::from(!self.brain.stops.is_empty());
        let mut ry = clip[1] - self.scrolled(clip[1], clip[3], parts as f32 * (PART + ROW) + 20.0);
        if let Some(now) = usual {
            self.words("新对话", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
            self.text_right("以前没选过权限的会话也跟着变", x + w, ry + 15.0, clip, look::FAINT);
            ry += PART;
            self.card([x, ry, w, ROW], ROW, clip, quads);
            let all: Vec<(&str, u32, Hit)> = MODES.iter().enumerate().map(|(i, m)| (m.1, if i == now { look::TINT } else { look::FILL3 }, Hit::Usual(i))).collect();
            self.draw_row(x, ry, w, "默认权限", ("", look::DIM), (MODES[now].2, look::FAINT), false, true, &all, clip, quads);
            ry += ROW;
        }
        if let Some(own) = own {
            self.words("系统提示", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
            self.text_right("每段对话都带上", x + w, ry + 15.0, clip, look::FAINT);
            ry += PART;
            self.card([x, ry, w, ROW], ROW, clip, quads);
            let line = own.split_whitespace().take(80).collect::<Vec<_>>().join(" ");
            let (say, go) = if own.is_empty() { ("还没写。要它一直记着的规矩写在这里", "写") } else { (line.as_str(), "改") };
            self.draw_row(x, ry, w, "你写的", ("", look::DIM), (say, look::FAINT), false, true, &[(go, look::FILL3, Hit::EditOwn)], clip, quads);
            ry += ROW;
        }
        if !self.brain.stops.is_empty() {
            let on: Vec<&str> = self.brain.stops.iter().filter(|s| s.2).map(|s| s.1.as_str()).collect();
            let say = if on.is_empty() { "都不停，自己想办法办成".to_string() } else { on.join("、") };
            self.words("停下来交给你", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
            self.text_right("别的它自己想办法", x + w, ry + 15.0, clip, look::FAINT);
            ry += PART;
            self.card([x, ry, w, ROW], ROW, clip, quads);
            self.draw_row(x, ry, w, "遇到这些", ("", look::DIM), (&say, look::FAINT), false, true, &[("改", look::FILL3, Hit::Stops)], clip, quads);
        }
    }

    pub fn draw_def_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Def { made, old }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let (made, new) = (*made, old.is_empty());
        let (what, note) = match made {
            Made::Agent => ("子智能体", "主智能体派活时照「什么时候派」挑它；它看不到你们的对话，只看得到派给它的那段话"),
            Made::Command => ("命令", "在输入框里打「/名字」，就把下面这段交给模型；$1、$2 换成后面打的字，$ARGUMENTS 是全部"),
            Made::Skill => ("技能", "模型平时只看得到名字和「什么时候用」，用到了才读下面的内容；同一个文件夹里还能放脚本、模板"),
        };
        let title = format!("{}{what}", if new { "加一个" } else { "改这个" });
        let (x, w, mut y) = self.draw_head(area, 640.0, &title, note, quads);
        let hints: &[(&str, &str)] = match made {
            Made::Agent => &[("名字", "如 reviewer"), ("什么时候派", "如：改完代码后，检查有没有问题"), ("能用的工具", "空着就和主智能体一样；如 Read, Grep, Bash")],
            Made::Command => &[("名字", "如 发版；git:发版 会放进 git 文件夹"), ("说明", "打「/」时显示的，可以空着"), ("参数提示", "如 <版本号>，可以空着")],
            Made::Skill => &[("名字", "如 写周报"), ("什么时候用", "如：要写、要改周报的时候")],
        };
        let left = 88.0;
        for (i, &(label, hint)) in hints.iter().enumerate() {
            self.words(label, 13.0, false, x, y + 9.0, left, NO_CLIP, look::SOFT);
            self.draw_field(i, [x + left, y, w - left, 36.0], hint, NO_CLIP, quads);
            y += 44.0;
        }
        self.words("内容", 13.0, false, x, y + 9.0, left, NO_CLIP, look::SOFT);
        // 出错的那行也要有地方
        let h = (area[1] + area[3] - y - 92.0).max(72.0);
        let hint = match made {
            Made::Agent => "你是谁、按什么步骤做、最后交回什么\n回车换行，⌘Enter 保存",
            Made::Command => "打了这个命令要它做什么\n回车换行，⌘Enter 保存",
            Made::Skill => "按什么步骤做、要注意什么、用哪些命令\n回车换行，⌘Enter 保存",
        };
        let hint = if cfg!(target_os = "macos") { hint.to_string() } else { hint.replace('⌘', "Ctrl+") };
        self.draw_wide(hints.len(), x + left, y, w - left, h, &hint, quads);
        self.draw_save(x + left, y + h + 10.0, w - left, quads);
    }

    /// 哪些事停下来交给用户
    pub fn draw_stops(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "停下来交给你", "开着的遇到就停下，告诉你缺什么；关着的它自己想办法办成。下一句话起生效", quads);
        let top = self.draw_page_error(x, y, w);
        let clip = [area[0], top, area[0] + area[2], area[1] + area[3]];
        let stops = self.brain.stops.clone();
        let about = |key: &str| match key {
            "money" => "网页里点付款、下单也停",
            "account" => "网页里点登录、注册、填密码也停",
            "secret" => "关掉就让它自己去申请",
            "authorization" => "你没说过可以的事",
            "decision" => "选哪个会明显不一样的",
            "handsOn" => "真实键盘和输入法、拖动窗口、肉眼看效果",
            "system" => "自动权限下，这类命令也先问你",
            _ => "自动权限下也先问你一声",
        };
        let all: Vec<_> = stops.iter().enumerate().map(|(i, (key, title, on))| (*on, title.as_str(), about(key), Hit::Halt(i))).collect();
        let high = all.len() as f32 * 50.0 + 20.0;
        let ry = top - self.scrolled(top, clip[3], high);
        self.switches(&all, [x, ry, w], clip, quads);
    }

    pub fn draw_own_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "你写的系统提示", "每段对话都带上，接在 EDITH 自己的后面；下一句话起生效，空着存就是不要了", quads);
        let h = (area[1] + area[3] - y - 92.0).max(72.0);
        let hint = "如：回答用中文，先说结论。改代码前先看有没有现成的\n回车换行，⌘Enter 保存";
        let hint = if cfg!(target_os = "macos") { hint.to_string() } else { hint.replace('⌘', "Ctrl+") };
        self.draw_wide(0, x, y, w, h, &hint, quads);
        self.draw_save(x, y + h + 10.0, w, quads);
    }

    pub fn draw_server_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Tools { form: Some(old) }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let project = self.brain.servers.iter().any(|s| s.name == *old && s.project);
        let (title, note, h) = match (old.is_empty(), project) {
            (true, _) => ("加一个 MCP 服务", "记在大脑那台机器上，哪个目录都能用；存好就连一下看看", 132.0),
            (_, true) => ("改这个 MCP 服务", "改的是这个项目目录里的那份，用这个项目的人都会跟着变；存好就连一下看看", 260.0),
            _ => ("改这个 MCP 服务", "密钥写成 ${secret:名字} 就不用明着放在这里；存好就连一下看看", 260.0),
        };
        let (x, w, y) = self.draw_head(area, 640.0, title, note, quads);
        self.draw_wide(0, x, y, w, h, "启动它的命令、网址，或者把说明里的 JSON 整段贴进来\n例：npx -y @modelcontextprotocol/server-filesystem ~/文稿", quads);
        self.words("名字", 13.0, false, x, y + h + 21.0, 60.0, NO_CLIP, look::SOFT);
        self.draw_field(1, [x + 50.0, y + h + 12.0, 240.0, 36.0], "可以空着，字母、数字", NO_CLIP, quads);
        self.draw_save(x, y + h + 62.0, w, quads);
    }

    pub fn draw_secret_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Secret(old)) = self.page.as_ref().map(|p| &p.kind) else { return };
        let (title, new) = (if old.is_empty() { "加一个密钥".to_string() } else { format!("换掉 {old}") }, old.is_empty());
        let (x, w, mut y) = self.draw_head(area, 640.0, &title, "存在大脑那台机器上，智能体只知道名字、看不到值；存好就不再显示", quads);
        if new {
            self.words("名字", 13.0, false, x, y + 9.0, 60.0, NO_CLIP, look::SOFT);
            self.draw_field(0, [x + 50.0, y, w - 50.0, 36.0], "如 GITHUB_TOKEN；写成 ${secret:GITHUB_TOKEN} 就能用在 MCP 服务里", NO_CLIP, quads);
            y += 44.0;
        }
        self.words("密钥", 13.0, false, x, y + 9.0, 60.0, NO_CLIP, look::SOFT);
        self.draw_field(new as usize, [x + 50.0, y, w - 50.0, 36.0], "贴在这里", NO_CLIP, quads);
        self.draw_save(x + 50.0, y + 50.0, w - 50.0, quads);
    }

    /// 填一大段字的框（第 n 个）
    #[allow(clippy::too_many_arguments)]
    pub fn draw_wide(&mut self, n: usize, x: f32, y: f32, w: f32, h: f32, hint: &str, quads: &mut Vec<Quad>) {
        let empty = self.page.as_mut().is_some_and(|p| {
            p.fields[n].wide = Some(w - 24.0);
            p.fields[n].text.is_empty() && p.fields[n].preedit.is_none()
        });
        self.draw_field(n, [x, y, w, h], "", NO_CLIP, quads);
        for (i, line) in hint.split('\n').enumerate().filter(|_| empty) {
            self.words(line, 13.0, false, x + 12.0, y + 11.0 + i as f32 * chat::LINE, w - 24.0, NO_CLIP, look::FAINT);
        }
    }

    pub fn draw_save(&mut self, x: f32, y: f32, w: f32, quads: &mut Vec<Quad>) {
        let r = self.button(x, y, "保存", look::TINT, look::INK, Hit::SavePage, quads);
        self.button(x + r[2] + 8.0, y, "取消", look::FILL2, look::SOFT, Hit::BackToList, quads);
        self.draw_page_error(x, y + 38.0, w);
    }

    pub fn draw_memos(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "", "你让它记住的事，存在大脑那台机器上，和 Friday 是同一份。常驻的每次都带着，别的用到时才查", quads);
        let add_w = 28.0;
        self.draw_field(0, [x, y, w - add_w - 8.0, 36.0], "搜记忆", NO_CLIP, quads);
        self.button(x + w - add_w, y + 4.0, "记一条", look::TINT, look::INK, Hit::NewMemo, quads);
        let typed = self.page.as_ref().map_or(String::new(), |p| p.fields[0].text.trim().to_string());
        let (mut opened, mut away) = (None, false);
        if let Some(Page { kind: Kind::Memory { open, query, away: a, .. }, .. }) = self.page.as_mut() {
            (opened, away) = (open.clone(), *a);
            if *query != typed {
                *query = typed.clone();
            }
        }
        self.brain.look_memos(&typed, away);
        // 成绩、归档了几条：都是后到的，一直留着这一行，免得列表往下跳
        let (marks, put, top) = (crate::marks::line(&self.aide.marks), self.brain.memo_away.unwrap_or(0), y + 46.0);
        let mut right = x + w;
        if put > 0 || away {
            let turn = if away { "看在用的".to_string() } else { format!("归档的 {put} 条") };
            right = self.buttons(right, top, &[(&turn, look::FILL2, Hit::AwayMemos)], NO_CLIP, quads);
        }
        let said = if away { "归档了的不再带给它，也查不到；恢复了从现在重新数" } else { &marks };
        self.words(said, 12.0, false, x, top + 6.0, right - x - 12.0, NO_CLIP, look::DIM);
        let top = self.draw_page_error(x, top + 38.0, w);
        let bottom = area[1] + area[3];
        let clip = [area[0], top, area[0] + area[2], bottom];
        let memos = self.brain.memos.clone();
        let lines = opened.as_ref().and_then(|id| memos.iter().find(|m| m.id == *id)).map(|m| wrap(&m.text, 14.0, w - 4.0)).unwrap_or_default();
        let tall = (lines.len().max(1) - 1) as f32 * 22.0 + 36.0;
        let total = memos.len() as f32 * ROW + if lines.is_empty() { 0.0 } else { tall } + 50.0;
        let mut ry = top - self.scrolled(top, bottom, total);
        if memos.is_empty() && self.brain.page_error.is_empty() {
            let none = if self.brain.asking_memos() { "正在读…" } else if self.page.as_ref().is_some_and(|p| !p.fields[0].text.trim().is_empty()) { "没有搜到" } else if away { "没有归档的" } else { "还没有。对它说「记住……」，或者自己记一条" };
            self.words(none, 12.5, false, x, ry + 8.0, w, clip, look::FAINT);
        }
        let all = memos.len() as f32 * ROW + if lines.is_empty() { 0.0 } else { tall };
        self.card([x, ry, w, all], f32::INFINITY, clip, quads);
        let (x, w) = (x + 14.0, w - 28.0);
        for (i, m) in memos.iter().enumerate() {
            if i > 0 {
                quads.push(Quad::new(x, ry, w, 1.0, rgba(look::FILL2, 1.0), 0.0, clip));
            }
            let on = opened.as_ref() == Some(&m.id);
            let h = if on { ROW + tall } else { ROW };
            if ry + h > top && ry < bottom {
                let r = [x - 10.0, ry + 3.0, w + 20.0, h - 6.0];
                if on || (self.over(r) && self.mouse.1 > top) {
                    quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
                }
                self.hit_in(r, clip, Hit::Memo(i));
                let mut ty = ry + 5.0;
                if on {
                    for line in &lines {
                        self.words(line, 14.0, false, x, ty, w + 6.0, clip, look::INK);
                        ty += 22.0;
                    }
                } else {
                    let flat = m.text.split_whitespace().collect::<Vec<_>>().join(" ");
                    self.words(&flat, 14.0, false, x, ty, w, clip, look::INK);
                    ty += 22.0;
                }
                let pinned = m.pinned && !away;
                let mut note = if pinned { format!("常驻 · {}", m.note) } else { m.note.clone() };
                note = note.trim_end_matches(" · ").to_string();
                self.words(&note, 11.5, false, x, ty - 1.0, w, clip, if pinned { look::ACCENT } else { look::FAINT });
                if on {
                    let pin = if m.pinned { "不常驻" } else { "设为常驻" };
                    let all: &[(&str, u32, Hit)] = if away {
                        &[("恢复", look::FILL3, Hit::PutMemo), ("删掉…", look::FILL3, Hit::RemoveMemo)]
                    } else if self.brain.memo_away.is_some() {
                        &[("改", look::FILL3, Hit::EditMemo), (pin, look::FILL3, Hit::PinMemo), ("归档", look::FILL3, Hit::PutMemo), ("删掉…", look::FILL3, Hit::RemoveMemo)]
                    } else {
                        &[("改", look::FILL3, Hit::EditMemo), (pin, look::FILL3, Hit::PinMemo), ("删掉…", look::FILL3, Hit::RemoveMemo)]
                    };
                    self.buttons(x + w, ty + 16.0, all, clip, quads);
                }
            }
            ry += h;
        }
        let more = self.brain.memo_total.saturating_sub(memos.len());
        if more > 0 {
            self.words(&format!("还有 {more} 条，搜一下就能找到"), 12.0, false, x, ry + 8.0, w, clip, look::DIM);
        }
    }

    pub fn draw_memo_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let new = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Memory { editing: Some(id), .. }) if id.is_empty());
        let (x, w, y) = self.draw_head(area, 640.0, if new { "记一条" } else { "改这一条" }, "一条写一件事，写清楚什么时候用得上", quads);
        self.draw_wide(0, x, y, w, 132.0, "例：提交说明用中文，一行说清改了什么", quads);
        self.draw_save(x, y + 146.0, w, quads);
    }

    // ---------------- 子智能体 ----------------

    pub fn tell_agent(&mut self) {
        let Some(id) = self.running_agent().map(|r| r.id.clone()) else { return };
        let text = self.tell.text.trim().to_string();
        if !text.is_empty() {
            self.brain.tell_agent(&id, &text);
            self.tell.take();
        }
    }

    pub fn draw_tell(&mut self, r: [f32; 4], quads: &mut Vec<Quad>) {
        self.draw_field(TELL, r, "补一句，它做完这一步就看到", NO_CLIP, quads);
    }

    /// 大脑回的：交到了没有
    pub fn follow_told(&mut self) {
        match self.brain.told.take() {
            Some(Ok(name)) => self.say(format!("交给「{name}」了")),
            Some(Err((text, why))) => {
                if self.tell.text.is_empty() {
                    self.tell.set(&text);
                }
                self.say(why);
            }
            None => {}
        }
    }
}
/// 头一行和末尾几行：程序报错一大段，要紧的那句在最后
fn ends(text: &str, last: usize) -> Vec<&str> {
    let mut lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.len() > last + 1 {
        lines.drain(1..lines.len() - last);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_is_in_one_group() {
        let all: Vec<Tab> = GROUPS.iter().flat_map(|g| g.2).map(|p| p.0).collect();
        assert_eq!(all.len(), Tab::Aide as usize + 1);
        assert!(all.iter().enumerate().all(|(i, t)| !all[..i].contains(t)));
        assert_eq!((Tab::Hooks.group(), Tab::Improve.group()), (4, 2));
    }

    #[test]
    fn a_long_failure_keeps_both_ends() {
        assert_eq!(super::ends("退出了\n它说：一\n  二\n\n三\n", 1), ["退出了", "三"]);
        assert_eq!(super::ends("退出了\n它说：一", 3), ["退出了", "它说：一"]);
        assert_eq!(super::ends("", 1), [""; 0]);
    }
}
