//! 设置的另外几页：工具（MCP 服务、技能、自带的工具）、记忆；和给正在跑的子智能体补一句。模型那页在 pages.rs。
//! 都存在大脑那台机器上，和 Friday 的设置是同一份文件。

use crate::composer::Composer;
use crate::gfx::{rgba, Quad, NO_CLIP};
use crate::look;
use crate::pages::{Kind, Page};
use crate::{chat, inside, wrap, Hit, State};

/// 补一句的输入框（和 find.rs 的接着编号）
pub const TELL: usize = 103;
const ROW: f32 = 50.0;
/// 大脑说这个服务要登录（mcp.rs 的 NEEDS_SIGN_IN）
const SIGN_IN: &str = "要登录";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Models,
    Tools,
    Memory,
    Aide,
}

/// 一行右边的按钮
type Buttons<'a> = &'a [(&'a str, u32, Hit)];

impl State {
    pub fn open_tab(&mut self, tab: Tab) {
        match tab {
            Tab::Models => self.open_models(),
            Tab::Tools => {
                self.brain.page_error.clear();
                self.brain.look_tools();
                self.page = Some(Page::new(Kind::Tools { adding: false }));
            }
            Tab::Memory => self.list_memos(String::new()),
            Tab::Aide => self.list_aide(),
        }
    }

    fn list_memos(&mut self, query: String) {
        self.brain.page_error.clear();
        self.brain.forget_memos();
        let mut p = Page::new(Kind::Memory { open: None, editing: None, query: query.clone() });
        let mut search = Composer::new(&mut self.text.fs, 14.0);
        search.set(&query);
        p.fields = vec![search];
        self.page = Some(p);
    }

    /// 存好了、不填了：回到列表
    pub fn back_to_list(&mut self) {
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Tools { .. }) => self.page = Some(Page::new(Kind::Tools { adding: false })),
            Some(Kind::Memory { query, .. }) => {
                let query = query.clone();
                self.list_memos(query);
            }
            Some(Kind::Channel(_)) => self.list_aide(),
            _ => {}
        }
        self.brain.page_error.clear();
    }

    fn add_server(&mut self) {
        self.brain.page_error.clear();
        let mut p = Page::new(Kind::Tools { adding: true });
        p.fields = (0..2).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        p.fields[0].wide = Some(560.0);
        self.page = Some(p);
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
        let mut p = Page::new(Kind::Memory { open: None, editing: Some(id.unwrap_or_default()), query });
        p.fields = vec![field];
        self.page = Some(p);
    }

    /// 填好了（回车、点保存）
    pub fn save_page(&mut self) {
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Channel(_))) {
            return self.save_channel();
        }
        let Some(p) = self.page.as_ref().filter(|_| !self.brain.waiting) else { return };
        let at = |i: usize| p.fields.get(i).map_or("", |f| f.text.trim());
        match &p.kind {
            Kind::Tools { adding: true } if !at(0).is_empty() => self.brain.add_server(at(1), at(0)),
            // 列表里一条占一段，换行没有用
            Kind::Memory { editing: Some(id), .. } if !at(0).is_empty() => {
                let text = at(0).split_whitespace().collect::<Vec<_>>().join(" ");
                self.brain.save_memo(id, &text);
            }
            _ => {}
        }
    }

    /// 这两页上点了什么；归这里管的回 true
    pub fn press_settings(&mut self, hit: Hit) -> bool {
        let server = |st: &State, i: usize| st.brain.servers.get(i).map(|s| (s.name.clone(), s.off));
        let opened = match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Memory { open, .. }) => open.clone(),
            _ => None,
        };
        match hit {
            Hit::Settings(tab) => self.open_tab(tab),
            Hit::AddServer => self.add_server(),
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
                self.unconfirm();
            }
            Hit::Skill(i) => {
                if let Some(file) = self.brain.skills.get(i).map(|s| s.file.clone()) {
                    self.show_file(file);
                }
            }
            Hit::SwitchTool(i) => {
                if let Some((name, off)) = self.brain.tools.get(i).map(|t| (t.name.clone(), t.off)) {
                    self.brain.switch_tool(&name, off);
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
            Hit::RemoveMemo => {
                if let Some(id) = opened {
                    self.brain.remove_memo(&id);
                }
                self.unconfirm();
            }
            _ => return false,
        }
        true
    }

    // ---------------- 画 ----------------

    /// 几页的标题并排着，点哪个去哪个；返回（左边、宽、下面从哪开始）
    pub fn draw_tabs(&mut self, area: [f32; 4], now: Tab, note: &str, quads: &mut Vec<Quad>) -> (f32, f32, f32) {
        let (x, w, y) = self.draw_head(area, 640.0, "", note, quads);
        let mut tx = x;
        for (tab, label) in [(Tab::Models, "模型"), (Tab::Tools, "工具"), (Tab::Memory, "记忆"), (Tab::Aide, "助手")] {
            let ty = area[1] + 40.0;
            let hot = inside([tx - 4.0, ty, 50.0, 30.0], self.mouse.0, self.mouse.1);
            let lw = self.words(label, 21.0, true, tx, ty, 100.0, NO_CLIP, if tab == now { look::INK } else if hot { look::SOFT } else { look::FAINT });
            self.hits.push(([tx - 4.0, ty, lw + 8.0, 30.0], Hit::Settings(tab)));
            tx += lw + 22.0;
        }
        (x, w, y)
    }

    /// 列表里的一行：名字、小标记、说明，按钮移上去才有（keep：一直有）
    #[allow(clippy::too_many_arguments)]
    fn draw_row(&mut self, x: f32, y: f32, w: f32, name: &str, tag: (&str, u32), detail: (&str, u32), faint: bool, keep: bool, buttons: Buttons, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let r = [x - 10.0, y, w + 20.0, ROW - 2.0];
        let over = inside(r, self.mouse.0, self.mouse.1) && self.mouse.1 > clip[1];
        if over {
            quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL1, 1.0), 10.0, clip));
        }
        let left = if over || keep { self.buttons(x + w, y + 10.0, buttons, clip, quads) } else { x + w };
        let room = left - x - 12.0;
        let tag_w = if tag.0.is_empty() { 0.0 } else { self.text.label(tag.0, 11.5, false, None).1 + 12.0 };
        let lw = self.words(name, 14.0, false, x, y + 5.0, room - tag_w, clip, if faint { look::DIM } else { look::INK });
        self.words(tag.0, 11.5, false, x + lw + 10.0, y + 7.5, tag_w, clip, tag.1);
        self.words(detail.0, 11.5, false, x, y + 26.0, room, clip, detail.1);
    }

    pub fn draw_tools(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_tabs(area, Tab::Tools, "存在大脑那台机器上，和 Friday 用的是同一份；下一句话起生效", quads);
        let top = self.draw_page_error(x, y, w);
        let bottom = area[1] + area[3];
        let clip = [area[0], top, area[0] + area[2], bottom];
        let (servers, skills, tools) = (self.brain.servers.clone(), self.brain.skills.clone(), self.brain.tools.clone());
        let part = 46.0;
        let none = |n: usize| if n == 0 { 34.0 } else { n as f32 * ROW };
        let total = part * 3.0 + none(servers.len()) + none(skills.len()) + none(tools.len()) + 20.0;
        let mut ry = top - self.scrolled(top, bottom, total);
        let confirm = self.page.as_ref().and_then(|p| p.confirm);
        let shown = |y: f32| y + ROW > top && y < bottom;

        self.words("MCP 服务", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        self.buttons(x + w, ry + 8.0, &[("加一个", look::TINT, Hit::AddServer)], clip, quads);
        ry += part;
        if servers.is_empty() {
            self.words("还没有。加上的工具用到时才连", 12.5, false, x, ry, w, clip, look::FAINT);
        }
        for (i, s) in servers.iter().enumerate().filter(|(i, _)| shown(ry + *i as f32 * ROW)) {
            let state = match &self.brain.checked.get(&s.name) {
                _ if s.off => String::new(),
                Some(None) if self.brain.signing.as_ref().is_some_and(|(name, _)| *name == s.name) => "在浏览器里登录…".into(),
                Some(None) => "正在连…".into(),
                Some(Some(Err(e))) if e == SIGN_IN => "要登录".into(),
                Some(Some(Err(e))) => format!("连不上：{e}"),
                _ => s.tools.map_or("还没连过".into(), |n| format!("{n} 个工具")),
            };
            let failed = state.starts_with("连不上");
            let sign = matches!(self.brain.checked.get(&s.name), Some(Some(Err(e))) if e == SIGN_IN || e.starts_with("没登录成") || e.starts_with("等了五分钟"));
            let detail = if failed || state.is_empty() { state.clone() } else { format!("{state} · {}", s.what) };
            let detail = if detail.is_empty() { s.what.clone() } else { detail };
            let turn = if s.off { "打开" } else { "关掉" };
            let asked = confirm == Some(i);
            let mut all: Vec<(&str, u32, Hit)> = Vec::new();
            if asked {
                all.extend([("删掉", look::RED_BG, Hit::RemoveServer(i)), ("留着", look::FILL3, Hit::Unconfirm)]);
            } else {
                if sign && !s.off {
                    all.push(("登录", look::TINT, Hit::SignIn(i)));
                } else if !s.off {
                    all.push(("连一下", look::FILL3, Hit::CheckServer(i)));
                }
                all.extend([(turn, look::FILL3, Hit::SwitchServer(i)), ("删掉…", look::FILL3, Hit::Confirm(i))]);
            }
            let tag = if s.off { "关着" } else if s.project { "这个项目的" } else { "" };
            self.draw_row(x, ry + i as f32 * ROW, w, &s.name, (tag, look::DIM), (&detail, if failed { look::RED } else { look::FAINT }), s.off, asked || sign, &all, clip, quads);
        }
        ry += none(servers.len());

        self.words("技能", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        ry += part;
        if skills.is_empty() {
            self.words("还没有。放在那台的 ~/.edith/skills 里，一个文件夹一个", 12.5, false, x, ry, w, clip, look::FAINT);
        }
        for (i, s) in skills.iter().enumerate().filter(|(i, _)| shown(ry + *i as f32 * ROW)) {
            self.draw_row(x, ry + i as f32 * ROW, w, &s.name, (&s.source, look::DIM), (&s.about, look::FAINT), false, false, &[("看文件", look::FILL3, Hit::Skill(i))], clip, quads);
        }
        ry += none(skills.len());

        self.words("别的工具", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
        ry += part;
        for (i, t) in tools.iter().enumerate().filter(|(i, _)| shown(ry + *i as f32 * ROW)) {
            let (turn, tag) = if t.off { ("打开", "关着") } else { ("关掉", "") };
            self.draw_row(x, ry + i as f32 * ROW, w, &t.name, (tag, look::DIM), (&t.about, look::FAINT), t.off, false, &[(turn, look::FILL3, Hit::SwitchTool(i))], clip, quads);
        }
    }

    pub fn draw_server_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "加一个 MCP 服务", "记在大脑那台机器上，哪个目录都能用；存好就连一下看看", quads);
        self.draw_wide(x, y, w, 132.0, "启动它的命令、网址，或者把说明里的 JSON 整段贴进来\n例：npx -y @modelcontextprotocol/server-filesystem ~/文稿", quads);
        self.words("名字", 13.0, false, x, y + 153.0, 60.0, NO_CLIP, look::SOFT);
        self.draw_field(1, [x + 50.0, y + 144.0, 240.0, 36.0], "可以空着，字母、数字", NO_CLIP, quads);
        self.draw_save(x, y + 194.0, w, quads);
    }

    /// 填一大段字的框（第 0 个）
    fn draw_wide(&mut self, x: f32, y: f32, w: f32, h: f32, hint: &str, quads: &mut Vec<Quad>) {
        let empty = self.page.as_mut().is_some_and(|p| {
            p.fields[0].wide = Some(w - 24.0);
            p.fields[0].text.is_empty() && p.fields[0].preedit.is_none()
        });
        self.draw_field(0, [x, y, w, h], "", NO_CLIP, quads);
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
        let (x, w, y) = self.draw_tabs(area, Tab::Memory, "你让它记住的事，存在大脑那台机器上，和 Friday 是同一份。常驻的每次都带着，别的用到时才查", quads);
        let add_w = self.text.label("记一条", 13.0, false, None).1 + 22.0;
        self.draw_field(0, [x, y, w - add_w - 8.0, 36.0], "搜记忆", NO_CLIP, quads);
        self.button(x + w - add_w, y + 4.0, "记一条", look::TINT, look::INK, Hit::NewMemo, quads);
        let typed = self.page.as_ref().map_or(String::new(), |p| p.fields[0].text.trim().to_string());
        self.brain.look_memos(&typed);
        let mut opened = None;
        if let Some(Page { kind: Kind::Memory { open, query, .. }, .. }) = self.page.as_mut() {
            opened = open.clone();
            if *query != typed {
                *query = typed;
            }
        }
        let top = self.draw_page_error(x, y + 46.0, w);
        let bottom = area[1] + area[3];
        let clip = [area[0], top, area[0] + area[2], bottom];
        let memos = self.brain.memos.clone();
        let lines = opened.as_ref().and_then(|id| memos.iter().find(|m| m.id == *id)).map(|m| wrap(&m.text, 14.0, w - 4.0)).unwrap_or_default();
        let tall = (lines.len().max(1) - 1) as f32 * 22.0 + 36.0;
        let total = memos.len() as f32 * ROW + if lines.is_empty() { 0.0 } else { tall } + 50.0;
        let mut ry = top - self.scrolled(top, bottom, total);
        if memos.is_empty() && self.brain.page_error.is_empty() {
            let none = if self.brain.asking_memos() { "正在读…" } else if self.page.as_ref().is_some_and(|p| p.fields[0].text.trim().is_empty()) { "还没有。对它说「记住……」，或者自己记一条" } else { "没有搜到" };
            self.words(none, 12.5, false, x, ry + 8.0, w, clip, look::FAINT);
        }
        let confirm = self.page.as_ref().is_some_and(|p| p.confirm.is_some());
        for (i, m) in memos.iter().enumerate() {
            let on = opened.as_ref() == Some(&m.id);
            let h = if on { ROW + tall } else { ROW };
            if ry + h > top && ry < bottom {
                let r = [x - 10.0, ry, w + 20.0, h - 2.0];
                if on || (inside(r, self.mouse.0, self.mouse.1) && self.mouse.1 > top) {
                    quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL1, 1.0), 10.0, clip));
                }
                self.hit_in(r, clip, Hit::Memo(i));
                let mut ty = ry + 5.0;
                if on {
                    for line in &lines {
                        self.words(line, 14.0, false, x, ty, w + 6.0, clip, look::INK);
                        ty += 22.0;
                    }
                } else {
                    self.words(&m.text, 14.0, false, x, ty, w, clip, look::INK);
                    ty += 22.0;
                }
                let mut note = if m.pinned { format!("常驻 · {}", m.note) } else { m.note.clone() };
                note = note.trim_end_matches(" · ").to_string();
                self.words(&note, 11.5, false, x, ty - 1.0, w, clip, if m.pinned { look::ACCENT } else { look::FAINT });
                if on {
                    let pin = if m.pinned { "不常驻" } else { "设为常驻" };
                    let all: &[(&str, u32, Hit)] = if confirm {
                        &[("删掉", look::RED_BG, Hit::RemoveMemo), ("留着", look::FILL3, Hit::Unconfirm)]
                    } else {
                        &[("改", look::FILL3, Hit::EditMemo), (pin, look::FILL3, Hit::PinMemo), ("删掉…", look::FILL3, Hit::Confirm(0))]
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
        self.draw_wide(x, y, w, 132.0, "例：提交说明用中文，一行说清改了什么", quads);
        self.draw_save(x, y + 146.0, w, quads);
    }

    // ---------------- 子智能体 ----------------

    /// Agent 树下面选着的那个还在跑：能停、能补一句
    pub fn running_agent(&self) -> Option<&crate::agents::Agent> {
        let r = &self.panel.replay;
        r.s().agents.get(r.sel).filter(|a| self.panel.shown && self.panel.real && a.live && !a.main)
    }

    pub fn tell_agent(&mut self) {
        let Some(id) = self.running_agent().map(|a| a.key.clone()) else { return };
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
