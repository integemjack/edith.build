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
use crate::{chat, Hit, MODES, State};

/// 补一句的输入框（和 find.rs 的接着编号）
pub const TELL: usize = 103;
pub const ROW: f32 = 50.0;
/// 一段的标题那行
pub const PART: f32 = 46.0;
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
pub const HEAD: f32 = 52.0;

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

    /// 断着时写在标题那行右边的、点了做什么：各页照样画着上回读来的，得说一声。
    /// 只是后台程序那条断了，看的是它管的几页才写
    fn adrift(&self) -> Option<(&'static str, Hit)> {
        if !self.linked() {
            return self.brain.manage.then(|| (self.cut_says(), Hit::Connect));
        }
        let its = matches!(self.tab, Tab::Powers | Tab::Loops | Tab::Improve | Tab::Hooks | Tab::Plugins | Tab::Aide);
        self.aide.strayed().filter(|_| its).map(|says| (says, Hit::AideRetry))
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
                self.retry_aide();
                self.aide.plugged = false;
                self.list_tools();
            }
            Tab::Memory => self.list_memos(String::new()),
            Tab::Aide => self.list_aide(),
        }
    }

    /// 扩展那几页
    fn list_tools(&mut self) {
        self.brain.page_error.clear();
        self.brain.def = None;
        self.sheet(Page::new(Kind::Tools { form: None }));
        self.look_page();
    }

    /// 开着的这页要问大脑的：打开时问；断着打开的、问到一半断了的，连上了再问
    pub fn look_page(&mut self) {
        let b = &mut self.brain;
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Agents | Kind::Improve(_) | Kind::Stops) => {
                b.look_usual();
                b.look_own();
                b.look_stops();
            }
            Some(Kind::Tools { .. } | Kind::Server(_)) => {
                b.look_tools();
                b.look_defs();
            }
            Some(Kind::Models) => b.look_secrets(),
            Some(Kind::General) if b.manage && b.space.is_none() => b.look_space(),
            Some(Kind::Sweep(None)) => b.look_sweep(),
            Some(Kind::Bring { carry: false, found: None }) => b.look_bring(),
            _ => {}
        }
    }

    /// 智能体那几页
    fn list_agents(&mut self) {
        self.brain.page_error.clear();
        self.retry_aide();
        self.sheet(Page::new(if self.tab == Tab::Improve { Kind::Improve(Default::default()) } else { Kind::Agents }));
        self.look_page();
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

    /// 存好了、不填了、关掉了：收起最上面这张，露出底下那张，接着看它原来的地方
    pub fn back_to_list(&mut self) {
        self.drop_plugin();
        self.brain.page_error.clear();
        let Some(page) = self.page.as_mut() else { return };
        let Some(under) = page.under.take() else { return };
        match self.page.replace(*under).map(|p| p.kind) {
            Some(Kind::File(_)) => self.close_find(),
            Some(Kind::Timbre(_)) => self.aide.adding = None, // 在加的不要了
            _ => {}
        }
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Memory { .. }) => self.brain.forget_memos(),
            Some(Kind::AideSettings) => (self.aide.code, self.aide.powered) = (None, false),
            _ => {}
        }
        self.look_page();
    }

    /// 填一个密钥；old 是换掉哪个的，空的是新加
    pub fn edit_secret(&mut self, old: String) {
        self.brain.page_error.clear();
        let mut p = Page::new(Kind::Secret(old.clone()));
        p.fields = (0..if old.is_empty() { 2 } else { 1 }).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        p.fields.last_mut().unwrap().secret = true;
        self.sheet(p);
    }

    /// 填好了（回车、点保存）
    pub fn save_page(&mut self) {
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Channel(_) | Kind::Room(_))) {
            return self.save_channel();
        }
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::AideMore)) {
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

    /// 这几页上点了什么；归这里管的回 true
    pub fn press_settings(&mut self, hit: Hit) -> bool {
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
            Hit::SavePage => self.save_page(),
            Hit::BackToList => self.back_to_list(),
            Hit::AdminPage => crate::open_url("https://platform.claude.com/keys/admin-keys"),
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
            _ => return false,
        }
        true
    }

    // ---------------- 画 ----------------

    /// 开着的几张，从最下面的画起：设置、从里面点开的，一张盖一张。各张的底板分开交回去，字也各在各的那层
    pub fn draw_sheets(&mut self, w: f32, h: f32) -> Vec<Vec<Quad>> {
        let mouse = self.mouse;
        let all = self.page.take().map_or(Vec::new(), Page::apart);
        let (count, mut out, mut under) = (all.len(), Vec::new(), None);
        for (i, page) in all.into_iter().enumerate() {
            self.page = Some(page);
            self.text.sheet = i + 1;
            // 滚动条只有最上面那张的能拖
            self.rails.retain(|r| r.of != crate::rail::Of::Page);
            let covered = i + 1 < count;
            // 被盖着的：鼠标不在上面、不在打字，出的错是上面那张的
            let why = covered.then(|| std::mem::take(&mut self.brain.page_error));
            (self.behind, self.deep) = (covered, crate::pages::BACK + (count - 1 - i) * 100);
            self.mouse = if covered { (-1.0, -1.0) } else { mouse };
            let mut quads = Vec::new();
            match &self.page {
                Some(p) if p.is_small() => self.draw_small(w, h, &mut quads),
                Some(p) if p.is_top() => self.draw_sheet(w, h, &mut quads),
                _ => self.draw_inner(i.max(1), w, h, &mut quads),
            }
            if let Some(why) = why {
                self.brain.page_error = why;
            }
            out.push(quads);
            let mut page = self.page.take().unwrap();
            page.under = under.take().map(Box::new);
            under = Some(page);
        }
        self.page = under;
        out
    }

    /// 设置有多大、在哪
    fn sheet_rect(w: f32, h: f32) -> [f32; 4] {
        let (sw, sh) = ((w - 80.0).min(1040.0), (h - 80.0).min(740.0));
        [((w - sw) / 2.0).round(), ((h - sh) / 2.0).round(), sw, sh]
    }

    /// 从里面点开的第几张：挂在设置的标题行下面，一张比一张低一行、窄一点；装得下就只有里面的那么高
    fn draw_inner(&mut self, nth: usize, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let file = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::File(_)));
        let [x, y, wide, most] = inner_rect(Self::sheet_rect(w, h), nth, file);
        self.wall(w, h);
        let (texts, hits, rails, mut inside) = (self.text.items.len(), self.hits.len(), self.rail_count(), Vec::new());
        self.corner(x + wide - 14.0, y + 12.0, "关闭", Hit::BackToList, look::SOFT, &mut inside);
        self.draw_page([x, y + HEAD + 1.0, wide, most - HEAD - 2.0], &mut inside);
        self.draw_rails(rails, &mut inside);
        let low = |top: f32, high: f32, clip: [f32; 4]| if top < clip[3] { (top + high).min(clip[3]) } else { 0.0 };
        let ends = inside.iter().map(|q| low(q.rect[1], q.rect[3], q.clip));
        let ends = ends.chain(self.text.items[texts..].iter().map(|t| low(t.y, 18.0, t.clip)));
        let end = ends.chain(self.hits[hits..].iter().map(|h| h.0[1] + h.0[3])).fold(0.0, f32::max);
        let r = [x, y, wide, (end + 20.0 - y).clamp(160.0f32.min(most), most).round()];
        self.shadow(w, h, r, quads);
        quads.push(Quad::fill(r, look::BG, 16.0, NO_CLIP));
        quads.push(Quad::new(x, y + HEAD, wide, 1.0, rgba(look::FILL2, 1.0), 0.0, NO_CLIP));
        quads.append(&mut inside);
    }

    /// 设置自己：后面的压暗，左栏几组，右边标题行、当前那页
    fn draw_sheet(&mut self, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let [x, y, sw, sh] = Self::sheet_rect(w, h);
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
        let mut at = tx + self.words(title, 16.0, true, tx, y + (HEAD - 22.0) / 2.0, 200.0, NO_CLIP, look::INK) + 20.0;
        if pages.len() > 1 {
            let pages: Vec<(Hit, &str)> = pages.iter().map(|p| (Hit::Settings(p.0), p.1)).collect();
            at = self.segments(at, y + 12.0, &pages, Hit::Settings(self.tab), quads) + 12.0;
        }
        self.draw_adrift(at, x + sw - 52.0, y + 12.0, quads);
        self.corner(x + sw - 14.0, y + 12.0, "关闭", Hit::ClosePicker, look::SOFT, quads);

        let area = [split + 1.0, y + HEAD + 1.0, sw - LEFT - 1.0, sh - HEAD - 2.0];
        if self.tab != Tab::General && !self.brain.manage {
            let why = if self.place.is_none() { "先打开一个目录，连上那里的 EDITH 才看得到" } else if self.brain.connected() { "那台机器上的 EDITH 旧了，还不会这个：等它更新" } else { "还没连上那里的 EDITH，连上了才看得到" };
            self.words(why, 13.0, false, area[0] + 24.0, area[1] + 20.0, area[2] - 48.0, NO_CLIP, look::DIM);
            return;
        }
        let rails = self.rail_count();
        self.draw_page(area, quads);
        self.draw_rails(rails, quads);
    }

    /// 断着：写在 left、right 之间，靠右，点了再连
    pub fn draw_adrift(&mut self, left: f32, right: f32, y: f32, quads: &mut Vec<Quad>) {
        let Some((says, hit)) = self.adrift() else { return };
        let (k, lw, lh) = self.text.label(says, 12.5, false, Some((right - left - 24.0).max(20.0)));
        let r = [right - lw - 24.0, y, lw + 24.0, 28.0];
        if self.over(r) {
            quads.push(Quad::fill(r, look::FILL1, 6.0, NO_CLIP));
        }
        quads.push(crate::gfx::ring(r, self.scale(), 6.0, NO_CLIP));
        self.text.push(Src::Label(k), r[0] + 12.0, y + (28.0 - lh) / 2.0, NO_CLIP, look::INK);
        let why = if hit == Hit::Connect { self.state_line().0 } else { self.aide.status.clone() };
        self.hint(&why, r, NO_CLIP);
        self.hits.push((r, hit));
    }

    /// 小弹窗：各画各的，滚动条、键盘走的那块一起算
    fn draw_small(&mut self, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let rails = self.rail_count();
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Machine(_)) => self.draw_adding(w, h, quads),
            Some(Kind::Folders(_)) => self.draw_folders(w, h, quads),
            _ => self.draw_login(w, h, quads),
        }
        self.draw_rails(rails, quads);
    }

    /// 几个里挑一个的分段按钮；返回右边到哪
    pub fn segments(&mut self, x: f32, y: f32, pages: &[(Hit, &str)], now: Hit, quads: &mut Vec<Quad>) -> f32 {
        let wide: Vec<f32> = pages.iter().map(|p| self.text.label(p.1, 13.0, false, None).1 + 24.0).collect();
        quads.push(Quad::fill([x, y, wide.iter().sum::<f32>() + 4.0, 28.0], look::FILL1, 14.0, NO_CLIP));
        let mut at = x + 2.0;
        for (&(hit, name), w) in pages.iter().zip(wide) {
            let r = [at, y + 2.0, w, 24.0];
            let on = hit == now;
            if on || self.over(r) {
                quads.push(Quad::fill(r, if on { look::FILL3 } else { look::FILL2 }, 12.0, NO_CLIP));
            }
            self.words(name, 13.0, false, at + 12.0, y + 5.0, w, NO_CLIP, if on { look::INK } else { look::SOFT });
            self.picked(r, on);
            self.hits.push((r, hit));
            at += w;
        }
        at + 2.0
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
        self.name("", crate::bones::clip_rect(area, clip), Some(on));
        self.hit_in(area, clip, hit);
    }

    pub fn draw_general(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, top, bottom) = (area[0] + 24.0, area[2] - 48.0, area[1], area[1] + area[3]);
        let clip = [area[0], top, area[0] + area[2], bottom];
        let (part, row) = (40.0, 52.0);
        let far = self.place.as_ref().is_some_and(|p| p.host.is_some());
        let mut y = top - self.scrolled(top, bottom, part * 7.0 + Self::keys_height() + row * (10.0 + (far as u8 + crate::update::TAG.is_some() as u8) as f32) + 30.0 + self.space_height());

        self.words("关于", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        y += part;
        let mine = crate::update::TAG.is_some();
        self.card([x, y, w, row * if mine { 3.0 } else { 2.0 }], row, clip, quads);
        self.draw_version([x, y, w], clip, quads);
        y += row;
        if mine {
            self.words("自动更新", 14.0, false, x + 14.0, y + 7.0, w - 90.0, clip, look::INK);
            self.words("每小时看一次，下好了等没人用、没在跑的时候换上；关着就只提一句，点了才下", 11.5, false, x + 14.0, y + 28.0, w - 90.0, clip, look::FAINT);
            let on = self.kept.borrow().updates();
            self.switch(x + w - 14.0, y + 16.0, on, Hit::AutoUpdate, clip, quads);
            y += row;
        }
        let brain = if self.linked() { self.brain.server.clone() } else { "没连着".into() };
        self.words("连着的大脑", 14.0, false, x + 14.0, y + 7.0, w - 28.0, clip, look::INK);
        self.words(&brain, 11.5, false, x + 14.0, y + 28.0, w - 28.0, clip, look::FAINT);
        y += row;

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
        let (now, detail) = if full { ("完整", "显示思考过程；连着的几步都做完了收成一行") } else { ("精简", "不显示思考过程；连着的几步收成一行") };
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
            self.picked(crate::bones::clip_rect(r, clip), now);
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
            self.words(&format!("把这台电脑的带到 {}", crate::machines::title(&host)), 14.0, false, x + 14.0, y + 7.0, left - x - 28.0, clip, look::INK);
            self.words("模型、在线服务和密钥（换过的能更新）、记忆、MCP 服务、插件、技能、命令、子智能体；别的已经有的不动", 11.5, false, x + 14.0, y + 28.0, left - x - 28.0, clip, look::FAINT);
            y += row;
        }
        let mut left = x + w - 14.0;
        if self.linked() || self.brain.manage {
            left = self.buttons(left, y + 12.0, &[("看看有什么", look::FILL3, Hit::Bring)], clip, quads);
        }
        self.words("从 Friday、Claude Code、Codex 这些导入", 14.0, false, x + 14.0, y + 7.0, left - x - 28.0, clip, look::INK);
        self.words("对话、模型、记忆、设置、MCP 服务、技能；找的是大脑那台机器上的", 11.5, false, x + 14.0, y + 28.0, left - x - 28.0, clip, look::FAINT);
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
        let shown = self.brain.space.as_ref().filter(|_| self.brain.manage);
        shown.map_or(0.0, |s| 40.0 + (1 + s.items.iter().filter(|item| item.1 > 0).count()) as f32 * 52.0) + if self.brain.page_error.is_empty() { 0.0 } else { 24.0 }
    }

    /// 大脑那台的数据目录里各样东西占多少，没用的能清
    fn draw_space(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(space) = self.brain.space.clone().filter(|_| self.brain.manage) else { return };
        let row = 52.0;
        let rows: Vec<_> = space.items.iter().enumerate().filter(|(_, item)| item.1 > 0).collect();
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        let title = format!("存储 · {}", bytes(space.total()));
        self.words(&title, 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        if let Some(free) = space.free {
            self.text_right(&format!("{}所在的盘还剩 {}", host.map_or(String::new(), |h| format!("{} 上", crate::machines::title(&h))), bytes(free)), x + w, y + 15.0, clip, look::FAINT);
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
                right = self.buttons(right, ry + 12.0, &[(&format!("{clears} {}", bytes(*spare)), look::FILL3, Hit::Clear(*i))], clip, quads);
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

    /// 一页的开头：标题、一行说明、右边的按钮、出错的那行；返回左边、宽、下面能滚的那块。
    /// 一组的头一页没有标题（设置自己那行写着）；另弹的一张有，和按钮一起写在它的标题行
    pub fn draw_top(&mut self, area: [f32; 4], title: &str, note: &str, all: Buttons, quads: &mut Vec<Quad>) -> (f32, f32, [f32; 4]) {
        let (x, w, y) = self.draw_head(area, 640.0, "", note, quads);
        if title.is_empty() {
            self.buttons(x + w, area[1] + 8.0, all, NO_CLIP, quads);
        } else {
            self.draw_name(area, title, all, quads);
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
        let (x, w, clip) = self.draw_top(area, "", "存在大脑那台机器上，和 Friday 用的是同一份；下一句话起生效", &[], quads);
        let (top, bottom) = (clip[1], clip[3]);
        // 一样自带的都没有：还没读来，不能说「还没有」
        if self.brain.tools.is_empty() && self.brain.page_error.is_empty() {
            self.words(self.awaiting("正在读…"), 12.5, false, x, top, w, clip, look::FAINT);
            return;
        }
        let (skills, defs) = (self.brain.skills.clone(), self.brain.defs.clone());
        let agents = defs.iter().filter(|d| d.agent).count();
        let none = |n: usize| if n == 0 { 34.0 } else { n as f32 * ROW };
        let total = self.toolbox_height(w) + self.scripts_height() + PART * 3.0 + none(skills.len()) + none(agents) + none(defs.len() - agents) + self.servers_height() + 20.0;
        let mut ry = top - self.scrolled(top, bottom, total);
        let shown = |y: f32| y + ROW > top && y < bottom;

        self.draw_toolbox(x, ry, w, clip, quads);
        ry += self.toolbox_height(w);
        self.draw_scripts(x, ry, w, clip, quads);
        ry += self.scripts_height();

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
            let all: &[(&str, u32, Hit)] = if s.source == "EDITH" { &[("改", look::FILL3, Hit::EditSkill(i)), ("删掉", look::FILL3, Hit::RemoveSkill(i))] } else { &[] };
            self.hit_in([x + 4.0, ry + i as f32 * ROW + 3.0, w - 8.0, ROW - 6.0], clip, Hit::Skill(i));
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
                let all: &[(&str, u32, Hit)] = if d.fixed { &[] } else { &[("改", look::FILL3, Hit::EditDef(i)), ("删掉", look::FILL3, Hit::RemoveDef(i))] };
                self.hit_in([x + 4.0, ry + (i - from) as f32 * ROW + 3.0, w - 8.0, ROW - 6.0], clip, Hit::DefFile(i));
                let name = if made == Made::Agent { d.name.clone() } else { format!("/{}", d.name) };
                self.draw_row(x, ry + (i - from) as f32 * ROW, w, &name, (&d.source, look::DIM), (&d.about, look::FAINT), false, false, all, clip, quads);
            }
            ry += none(n);
        }

        self.draw_servers(x, ry, w, clip, quads);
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
                    _ if name.contains("_ADMIN_KEY") => "只用来查花费和用量，不给智能体用".to_string(),
                _ if users.is_empty() => "没看到模型、服务在用；命令、脚本里可能写着它".to_string(),
                    _ => format!("用在 {users}"),
                };
                let mut all = vec![("换掉", look::FILL3, Hit::SwapSecret(i)), ("删掉", look::FILL3, Hit::RemoveSecret(i))];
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
        let (x, w, clip) = self.draw_top(area, "", "都存在大脑那台机器上，下一句话起生效", &[], quads);
        let usual = MODES.iter().position(|m| m.0 == self.brain.usual);
        let own = self.brain.own.clone();
        let parts = usize::from(usual.is_some()) + usize::from(self.brain.auto.is_some()) + usize::from(own.is_some()) + usize::from(!self.brain.stops.is_empty());
        let boot = self.aide.startup.filter(|_| self.brain.auto.is_some());
        let mut ry = clip[1] - self.scrolled(clip[1], clip[3], parts as f32 * (PART + ROW) + boot.map_or(20.0, |_| ROW + 20.0));
        if let Some(now) = usual {
            self.words("新对话", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
            self.text_right("以前没选过权限的会话也跟着变", x + w, ry + 15.0, clip, look::FAINT);
            ry += PART;
            self.card([x, ry, w, ROW], ROW, clip, quads);
            let all: Vec<(&str, u32, Hit)> = MODES.iter().enumerate().map(|(i, m)| (m.1, if i == now { look::TINT } else { look::FILL3 }, Hit::Usual(i))).collect();
            self.draw_row(x, ry, w, "默认权限", ("", look::DIM), (MODES[now].2, look::FAINT), false, true, &all, clip, quads);
            ry += ROW;
        }
        if let Some(on) = self.brain.auto {
            self.words("接着做", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
            self.text_right("关着时弹一张卡片，你点了才做", x + w, ry + 15.0, clip, look::FAINT);
            ry += PART;
            let auto = (on, "自动继续", "做完一块直接做下一块，断在半路的自己接上；连着做五轮停下来问一次", Hit::AutoNext(!on));
            let boot = boot.map(|on| (on, crate::loops::BOOT, "登录后它在后台自己起来，没有窗口；等额度的、要自动继续的接着做，定时任务照常到点", Hit::Startup));
            ry = self.switches(&[auto].into_iter().chain(boot).collect::<Vec<_>>(), [x, ry, w], clip, quads);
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
        // 断着时头一回打开：下面几节还没读过
        if self.brain.own.is_none() {
            self.words(self.awaiting(""), 12.5, false, x, ry + 14.0, w, clip, look::FAINT);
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
        let (x, w, clip) = self.draw_top(area, "停下来交给你", "开着的遇到就停下，告诉你缺什么；关着的它自己想办法办成。下一句话起生效", &[], quads);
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
        let ry = clip[1] - self.scrolled(clip[1], clip[3], high);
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

    pub fn draw_secret_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Secret(old)) = self.page.as_ref().map(|p| &p.kind) else { return };
        let (have, new) = (self.brain.secrets.iter().flatten().any(|s| s.name == *old), old.is_empty());
        let title = if new { "加一个密钥".to_string() } else { format!("{} {old}", if have { "换掉" } else { "填上" }) };
        let admin = old.contains("_ADMIN_KEY");
        let note = if admin { "只用来查花费和用量，不给智能体用。这把密钥管得了整个组织，不查了就删掉" } else { "存在大脑那台机器上，智能体只知道名字、看不到值；存好就不再显示" };
        let (x, w, mut y) = self.draw_head(area, 640.0, &title, note, quads);
        if new {
            self.words("名字", 13.0, false, x, y + 9.0, 60.0, NO_CLIP, look::SOFT);
            self.draw_field(0, [x + 50.0, y, w - 50.0, 36.0], "如 GITHUB_TOKEN；写成 ${secret:GITHUB_TOKEN} 就能用在 MCP 服务里", NO_CLIP, quads);
            y += 44.0;
        }
        self.words("密钥", 13.0, false, x, y + 9.0, 60.0, NO_CLIP, look::SOFT);
        self.draw_field(new as usize, [x + 50.0, y, w - 50.0, 36.0], if admin { "sk-ant-admin 开头的" } else { "贴在这里" }, NO_CLIP, quads);
        self.draw_save(x + 50.0, y + 50.0, w - 50.0, quads);
        if admin {
            self.buttons(x + w, y + 50.0, &[("去创建", look::FILL2, Hit::AdminPage)], NO_CLIP, quads);
            self.words("个人账号要先在 Claude 控制台的设置里建一个组织，才有管理员密钥", 12.0, false, x + 50.0, y + 112.0, w - 50.0, NO_CLIP, look::FAINT);
        }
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

    // ---------------- 子智能体 ----------------

    pub fn tell_agent(&mut self) {
        let Some(id) = self.running_agent().map(|r| r.id.clone()) else { return };
        let text = self.tell.text.trim().to_string();
        if !text.is_empty() {
            self.tell_helper(&id, &text);
            self.tell.take();
            self.follow_told();
        }
    }

    pub fn draw_tell(&mut self, r: [f32; 4], quads: &mut Vec<Quad>) {
        self.draw_field(TELL, r, "补一句，它做完这一步就看到", NO_CLIP, quads);
    }

    /// 大脑回的：交到了没有
    pub fn follow_told(&mut self) {
        match self.brain.told.take().or_else(|| self.aide.crew.told.take()) {
            Some(Ok(name)) => self.say(format!("交给「{name}」了")),
            Some(Err((text, why))) => {
                // 又打了字的接在后面
                let more = self.tell.text.trim();
                let all = if more.is_empty() { text } else { format!("{text} {more}") };
                self.tell.set(&all);
                self.say(why);
            }
            None => {}
        }
    }
}

/// 一列东西下面那排按钮从哪开始：列得少就跟着上来，多了最低到这里（按钮要留多高）
pub fn foot(area: [f32; 4], y: f32, total: f32, keys: f32) -> f32 {
    (y + total.max(24.0) + 6.0).min(area[1] + area[3] - keys)
}

/// 弹在设置上面的第几张（从 1 数）放在哪、最高多高：底下每张的标题行都整行露着；看文件的宽一些
fn inner_rect([x, y, w, h]: [f32; 4], nth: usize, file: bool) -> [f32; 4] {
    let step = nth as f32 - 1.0;
    let wide = (w - 64.0).min(if file { 960.0 } else { 760.0 }) - step * 32.0;
    let down = HEAD + step * HEAD;
    // 窗口矮就多往下占一点
    let over = if h < 560.0 { 32.0 } else { -16.0 };
    [(x + (w - wide) / 2.0).round(), y + down, wide, h - down + over]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inner_pages_hang_in_the_sheet() {
        for (w, h) in [(1100.0, 800.0), (1600.0, 1100.0), (820.0, 560.0)] {
            let sheet = State::sheet_rect(w, h);
            let all: Vec<_> = (1..4).map(|n| inner_rect(sheet, n, false)).collect();
            for r in &all {
                // 设置的标题行露着；不超出窗口，两边都看得到底下那张
                assert!(r[1] >= sheet[1] + HEAD && r[1] + r[3] < h && r[2] > 400.0, "{w}x{h} {r:?}");
                assert!(r[0] > sheet[0] + 8.0 && r[0] + r[2] < sheet[0] + sheet[2] - 8.0, "{w}x{h} {r:?}");
            }
            assert!(all.windows(2).all(|p| p[1][1] >= p[0][1] + HEAD && p[1][0] > p[0][0] && p[1][2] < p[0][2]));
            assert!(inner_rect(sheet, 1, true)[2] >= all[0][2]);
        }
        // 列得少按钮跟上来，多了停在底下
        let area = [0.0, 100.0, 600.0, 500.0];
        assert_eq!((foot(area, 200.0, 80.0, 60.0), foot(area, 200.0, 5000.0, 60.0), foot(area, 200.0, 0.0, 60.0)), (286.0, 540.0, 230.0));
    }

    #[test]
    fn every_page_is_in_one_group() {
        let all: Vec<Tab> = GROUPS.iter().flat_map(|g| g.2).map(|p| p.0).collect();
        assert_eq!(all.len(), Tab::Aide as usize + 1);
        assert!(all.iter().enumerate().all(|(i, t)| !all[..i].contains(t)));
        assert_eq!((Tab::Hooks.group(), Tab::Improve.group()), (4, 2));
    }
}
