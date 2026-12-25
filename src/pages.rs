//! 盖在对话上的几页（选目录、模型、文件改动）、会话列表的搜索 / 改名 / 删除、放大看图。
//! 都是 State 的一部分：画的和点的放在一处，main.rs 只管分派。

use serde_json::json;

use crate::ask::asks;
use crate::rail::Of;
use crate::ring::{self, Zone};
use crate::look;
use crate::brain;
use crate::chat;
use crate::composer::Composer;
use crate::find::{Find, FIND};
use crate::gfx::{rgba, Quad, NO_CLIP};
use crate::pictures::Look;
use crate::places::{self, Place};
use crate::settings::TELL;
use crate::side::Side;
use crate::icon::Icon;
use crate::text::Src;
use crate::web::{Keys, Web};
use crate::{local, reveal, wrap, Hit, Hold, State, HEAD_Y};

/// 侧边栏的两个输入框（页上的从 0 数）
pub const SEARCH: usize = 100;
pub const RENAME: usize = 101;
/// 网页那张卡片上的：地址栏、回网页问的话
pub const URL: usize = 105;
pub const REPLY: usize = 106;
/// 填智能体要的密钥（quiz.rs）
pub const KEY: usize = 104;
/// 被设置盖着的那页上的输入框，从这里数
const BACK: usize = 200;

pub enum Kind {
    /// 设置：通用
    General,
    /// 下面列着谁的目录（folders.rs）
    /// 要带走一段会话时 give 里是它（give.rs）
    Place { hosts: Vec<String>, folders: Option<crate::folders::Folders>, give: Option<Box<crate::give::Give>> },
    /// 子智能体和命令（settings.rs）
    Agents,
    /// 在填的那个子智能体、命令、技能：哪一样、原来叫什么（空的是新加）
    Def { made: brain::Made, old: String },
    /// 在写自己的那段系统提示
    Own,
    /// 哪些事停下来交给用户
    Stops,
    /// 用密码登录一次（login.rs）：哪台、从哪页来的、正在登录
    Login { host: String, from: Option<Box<Page>>, busy: bool },
    /// 接着的几家服务（services.rs）；点开的一家、在接的一家
    Models,
    Service(Box<crate::services::Form>),
    /// 改哪个模型的选项：能不能看图、思考怎么开；从哪页来的
    Fine { id: String, vision: &'static str, thinking: &'static str, from: Option<Box<Page>> },
    /// 找一个本地模型来下（local.rs）
    Fetch(crate::hunt::Hunt),
    /// 改哪项本地能力的选项、里面一共多高（local.rs）
    Tune(String),
    /// 看图、画图、语音用哪个：展开着第几项、在填什么（abilities.rs）
    Abilities { open: Option<usize>, fill: crate::abilities::Fill },
    /// 自我改进（improve.rs）
    Improve(crate::improve::Shown),
    /// 数据放在哪（store.rs）
    Store,
    /// 提示词的历史（prompts.rs）
    Prompts(crate::prompts::Shown),
    /// form：在填 MCP 服务那张表，改的是哪个（空的是新加；settings.rs）
    Tools { form: Option<String> },
    /// 点开的那个 MCP 服务（servers.rs）
    Server(String),
    /// 写、改一个脚本工具（scripts.rs）
    Script(Box<crate::scripts::Script>),
    /// 填一个密钥：换哪个的（空的是新加）
    Secret(String),
    /// 要装的插件里有什么（还没看的是 None）；改全局的钩子（plugins.rs）
    Plugin { found: Option<serde_json::Value> },
    Hooks,
    /// 从别的工具导入：找到的（还没回来的是 None）
    Bring { carry: bool, found: Option<crate::bring::Bring> },
    /// 旧对话里明文写着的密钥（sweep.rs）：找到的（还没回来的是 None）
    Sweep(Option<crate::sweep::Sweep>),
    /// 点开的那条、在改哪条（空的是新记）、搜的什么；看的是归档了的
    Memory { open: Option<String>, editing: Option<String>, query: String, away: bool },
    /// 助手、设置里它的那页、给它加一个聊天工具（aide.rs）
    Aide,
    AideSettings,
    Channel(&'static str),
    /// 点开的那个聊天工具（channels.rs）
    Room(String),
    /// 设置里它的那页的「更多」：展开着第几样活（aidemore.rs）
    AideMore,
    /// 给它加一个声音：哪个文件（timbre.rs）
    Timbre(std::path::PathBuf),
    /// 登记声纹（print.rs）
    Print,
    /// 设置里点的「看文件」（viewer.rs）
    File(Box<crate::viewer::Viewer>),
}

pub struct Page {
    pub kind: Kind,
    pub fields: Vec<Composer>,
    pub focus: usize,
    pub scroll: f32,
    /// 从里面一页回来的：原来滚到哪、现在先放在哪
    pub resume: Option<(f32, f32)>,
    /// 上回画了多高（只有助手那几页记）
    pub high: f32,
}

impl Page {
    pub fn new(kind: Kind) -> Page {
        Page { kind, fields: Vec::new(), focus: 0, scroll: 0.0, resume: None, high: 0.0 }
    }

    /// 设置里的（弹窗），不是占着对话那块的
    pub fn in_sheet(&self) -> bool {
        match &self.kind {
            kind => !matches!(kind, Kind::Place { .. } | Kind::Login { .. } | Kind::Aide),
        }
    }

    /// 左边一组的头一页，不是从里面点开的
    fn is_top(&self) -> bool {
        matches!(self.kind, Kind::General | Kind::Models | Kind::Agents | Kind::Improve(_) | Kind::Tools { form: None } | Kind::Memory { editing: None, .. } | Kind::AideSettings)
    }

    /// 从里面一页回来：单子还没列全时先到能到的地方，列全了再到原来那里；自己滚过就算了
    fn settle(&mut self, most: f32) {
        if let Some((want, _)) = self.resume.take().filter(|r| r.1 == self.scroll) {
            self.scroll = want.min(most);
            self.resume = (most < want).then_some((want, self.scroll));
        }
        self.scroll = self.scroll.clamp(0.0, most);
    }
}

/// 思考怎么开：存的写法、叫什么
const THINKING: [(&str, &str); 4] = [("effort", "分低中高"), ("toggle", "只能开关（enable_thinking）"), ("thinkingType", "只能开关（thinking.type）"), ("none", "不会思考")];

/// 细项里挑一个的那两样现在是什么
fn fine(tune: &serde_json::Value) -> (&'static str, &'static str) {
    let vision = ["yes", "no"].into_iter().find(|v| tune["vision"] == **v).unwrap_or("auto");
    (vision, THINKING.iter().map(|t| t.0).find(|t| tune["thinking"] == **t).unwrap_or("auto"))
}

/// 填在格子里的长度，读回去不差：256000 → 256k，131072 → 131072，0 → 空着
fn length(n: u64) -> String {
    match n {
        0 => String::new(),
        n if n % 1_000_000 == 0 => format!("{}M", n / 1_000_000),
        n if n % 1_000 == 0 => format!("{}k", n / 1_000),
        n => n.to_string(),
    }
}

pub fn field_of<'a>(page: &'a Option<Page>, back: &'a Option<Page>, side: &'a Side, find: &'a Find, tell: &'a Composer, web: &'a Web, i: usize) -> Option<&'a Composer> {
    match i {
        SEARCH => Some(&side.search),
        FIND => Some(&find.field),
        TELL => Some(tell),
        KEY => Some(&side.key),
        RENAME => side.rename.as_ref().map(|r| &r.1),
        URL | REPLY => web.fields.get(i - URL),
        i if i >= BACK => back.as_ref()?.fields.get(i - BACK),
        _ => page.as_ref()?.fields.get(i),
    }
}

/// 图在框里最大能画多大：不放大，靠左上
fn fit(w: f32, h: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    let k = (max_w / w).min(max_h / h).min(1.0);
    ((w * k).max(1.0), (h * k).max(1.0))
}

impl State {
    // ---------------- 打字打到哪 ----------------

    /// 在哪个小输入框里（没有就是下面的大输入框，或者页上没有能打字的）
    pub fn focus_id(&self) -> Option<usize> {
        if self.behind || self.asking.is_some() {
            return Some(usize::MAX); // 被盖着的都不在打字
        }
        if self.side.rename.is_some() {
            return Some(RENAME);
        }
        if self.side.searching {
            return Some(SEARCH);
        }
        if self.telling && self.running_agent().is_some() {
            return Some(TELL);
        }
        if self.find.typing && self.findable() {
            return Some(FIND);
        }
        if self.side.keying && self.page.is_none() && self.wants_secret().is_some() {
            return Some(KEY);
        }
        match self.web.keys.filter(|_| self.at_web()) {
            Some(Keys::Field(i)) => return Some(i),
            Some(Keys::Page) => return None,
            None => {}
        }
        self.page.as_ref().filter(|p| p.focus < p.fields.len()).map(|p| p.focus)
    }

    pub fn field_at(&self, i: usize) -> Option<&Composer> {
        field_of(&self.page, &self.back, &self.side, &self.find, &self.tell, &self.web, i)
    }

    pub fn field(&mut self) -> &mut Composer {
        if self.asking.is_some() {
            return &mut self.sink;
        }
        let (full, file) = (self.card_full(), self.on_file());
        match (self.focus_id(), &mut self.page) {
            (Some(RENAME), _) => &mut self.side.rename.as_mut().unwrap().1,
            (Some(SEARCH), _) => &mut self.side.search,
            (Some(FIND), _) => &mut self.find.field,
            (Some(TELL), _) => &mut self.tell,
            (Some(KEY), _) => &mut self.side.key,
            (Some(i @ (URL | REPLY)), _) => &mut self.web.fields[i - URL],
            (Some(i), Some(p)) => &mut p.fields[i],
            (None, Some(_)) => &mut self.sink,
            _ if full || file => &mut self.sink,
            _ => &mut self.composer,
        }
    }

    pub fn picking_place(&self) -> bool {
        self.page.as_ref().is_some_and(|p| matches!(p.kind, Kind::Place { .. }))
    }

    /// 设置开着
    pub fn in_sheet(&self) -> bool {
        self.page.as_ref().is_some_and(Page::in_sheet)
    }

    /// 在设置里打开一页；原来开着的那页（助手）留在后面
    pub fn sheet(&mut self, mut p: Page) {
        if !self.in_sheet() {
            self.side.leave();
            (self.telling, self.find.typing, self.menu) = (false, false, None);
            self.back = self.page.take();
        }
        match self.page.as_ref().map(|old| (old.is_top(), p.is_top(), old.resume.map_or(old.scroll, |r| r.0))) {
            Some((true, false, at)) => self.top_at = (self.tab, at),
            Some((false, true, _)) if self.top_at.0 == self.tab => p.resume = Some((self.top_at.1, 0.0)),
            _ => {}
        }
        self.page = Some(p);
    }

    /// 关掉开着的那页。还没选目录时，选目录那页关不掉
    pub fn close_page(&mut self) {
        self.drop_plugin();
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Login { .. })) {
            return self.leave_login();
        }
        if let Some(Page { kind: Kind::File(v), .. }) = self.page.as_mut() {
            self.page = v.from.take().map(|p| *p);
            self.close_find();
            return;
        }
        if self.in_sheet() || self.place.is_some() {
            self.page = self.back.take();
        }
    }

    /// 输入框的字登记成哪一个
    pub fn source(&self, i: usize) -> usize {
        if self.behind && i < SEARCH { BACK + i } else { i }
    }

    pub fn search(&mut self) {
        self.fold(false);
        self.side.leave();
        self.side.searching = true;
        let end = self.side.search.text.len();
        self.side.search.select(0, end);
    }

    /// 在小输入框、页上按回车；要去哪个目录就回它
    pub fn enter(&mut self) -> Option<Place> {
        if self.focus_id() == Some(TELL) {
            self.tell_agent();
            return None;
        }
        if self.focus_id() == Some(KEY) {
            self.press_quiz(Hit::Chosen);
            return None;
        }
        if matches!(self.focus_id(), Some(URL | REPLY)) {
            self.go_web();
            return None;
        }
        if let Some((id, name)) = self.side.rename.take() {
            let name = name.text.trim();
            if !name.is_empty() {
                self.manage(&id, "sessions.rename", json!({ "id": id, "title": name }));
            }
            return None;
        }
        if self.side.searching {
            self.open_first();
            return None;
        }
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Place { .. }) => return self.typed_place(),
            Some(Kind::Login { .. }) => self.login(),
            Some(Kind::Service(_)) => self.typed_service(),
            Some(Kind::Fine { .. }) => self.save_fine(),
            _ if self.in_body() => self.field().insert("\n"),
            Some(Kind::Tools { .. } | Kind::Script(_) | Kind::Secret(_) | Kind::Memory { .. } | Kind::Channel(_) | Kind::Room(_) | Kind::AideMore | Kind::Def { .. } | Kind::Own | Kind::Plugin { .. } | Kind::Fetch(_) | Kind::Abilities { .. } | Kind::Improve(_) | Kind::Store | Kind::Timbre(_)) => self.save_page(),
            Some(Kind::Aide) => self.say_to_aide(),
            _ => {}
        }
        None
    }

    /// Esc：从最上面的一层退；退了回 true
    pub fn leave(&mut self) -> bool {
        if self.asking.take().is_some() {
        } else if self.viewing.take().is_some() {
            self.pictures.drop_full();
        } else if matches!(self.focus_id(), Some(SEARCH | RENAME)) {
            if self.side.searching {
                self.side.search.take();
            }
            self.side.leave();
        } else if self.focus_id() == Some(TELL) {
            self.telling = false;
        } else if self.focus_id() == Some(KEY) {
            self.side.keying = false;
        } else if matches!(self.focus_id(), Some(URL | REPLY)) {
            self.enter_web();
        } else if self.find.open && self.findable() {
            self.close_find();
        } else if self.on_file() {
            self.give_keys(false);
        } else if let Some(p) = self.page.as_mut() {
            match &mut p.kind {
                Kind::Service(_) if self.brain.unset => self.close_page(),
                Kind::Login { .. } => self.leave_login(),
                Kind::Place { folders, .. } if folders.is_some() => *folders = None,
                Kind::Place { give: Some(g), .. } if g.looked() => g.back(),
                Kind::Memory { open, .. } if open.is_some() => *open = None,
                Kind::Improve(shown) if shown.filling() => {
                    *shown = Default::default();
                    p.fields.clear();
                }
                Kind::Tools { form: Some(_) } | Kind::Server(_) | Kind::Script(_) | Kind::Secret(_) | Kind::Memory { editing: Some(_), .. } | Kind::Channel(_) | Kind::Room(_) | Kind::AideMore | Kind::Def { .. } | Kind::Own | Kind::Stops | Kind::Plugin { .. } | Kind::Hooks | Kind::Bring { .. } | Kind::Sweep(_) | Kind::Fetch(_) | Kind::Tune(_) | Kind::Abilities { .. } | Kind::Prompts(_) | Kind::Store | Kind::Timbre(_) | Kind::Print | Kind::Service(_) | Kind::Fine { .. } => self.back_to_list(),
                _ => self.close_page(),
            }
        } else {
            return false;
        }
        true
    }

    // ---------------- 点了什么 ----------------

    /// 这几页、会话列表、放大的图上点了一下；归这里管的回 true
    pub fn press_page(&mut self, hit: Option<Hit>) -> bool {
        if self.viewing.is_some() {
            if hit == Some(Hit::CopyView) {
                self.copy_picture();
                return true;
            }
            if hit == Some(Hit::RevealView) {
                let path = self.brain.full(self.viewing.as_deref().unwrap());
                self.show_file(path);
            }
            self.viewing = None;
            self.pictures.drop_full();
            return true;
        }
        // 点了别处：不搜了、名字不改了
        if !matches!(hit, Some(Hit::Field(SEARCH | RENAME))) {
            self.side.leave();
        }
        // 点在文件卡片外面：键盘不归看着的文件了
        if !self.in_sheet() && !self.files.holds(self.mouse.0, self.mouse.1) {
            self.give_keys(false);
        }
        self.find.typing &= matches!(hit, Some(Hit::Field(FIND) | Hit::Seek(_) | Hit::Keep));
        self.telling &= hit == Some(Hit::Field(TELL));
        self.side.keying &= hit == Some(Hit::Field(KEY));
        let Some(hit) = hit else { return false };
        if asks(hit) {
            self.ask(hit);
            return true;
        }
        self.press_hit(hit)
    }

    /// 真去做（要问的已经答应了）
    pub fn press_hit(&mut self, hit: Hit) -> bool {
        let model = |st: &State, i: usize| st.brain.models.get(i).map(|m| m.id.clone());
        match hit {
            Hit::Field(i) => {
                if i == SEARCH {
                    self.side.searching = true;
                } else if i == FIND {
                    self.find.typing = true;
                } else if i == TELL {
                    self.telling = true;
                } else if i == KEY {
                    self.side.keying = true;
                } else if i == URL || i == REPLY {
                    self.web.keys = Some(Keys::Field(i));
                } else if i != RENAME
                    && let Some(p) = self.page.as_mut()
                {
                    p.focus = i;
                }
                let (x, y) = self.mouse;
                self.press_text(Hold::Field(i), x, y);
            }
            Hit::Folder(i) => self.step_folder((i < usize::MAX).then_some(i)),
            Hit::Host(i) => {
                if let Some(Page { kind: Kind::Place { hosts, folders, .. }, fields, focus, .. }) = self.page.as_mut() {
                    fields[0].set(&hosts[i].clone());
                    fields[1].take();
                    *folders = None;
                    *focus = 1;
                }
            }
            Hit::Keep => {}
            Hit::Models => self.open_tab(crate::settings::Tab::Models),
            Hit::NewModel => self.open_shop(None),
            Hit::Serve(what) => self.press_service(what),
            Hit::EditModel(i) => self.edit_fine(i),
            Hit::Preset(i) => self.preset(i),
            Hit::OpenLogin => self.open_login(),
            Hit::Login => self.login(),
            Hit::LeaveLogin => self.leave_login(),
            Hit::KeyPage(i) => self.key_page(i),
            Hit::SaveModel => self.save_fine(),
            Hit::Fine(part, to) => {
                if let Some(Page { kind: Kind::Fine { vision, thinking, .. }, .. }) = self.page.as_mut() {
                    *(if part == "vision" { vision } else { thinking }) = to;
                }
            }
            Hit::DefaultModel(i) => {
                if let Some(id) = model(self, i) {
                    self.brain.default_model(&id);
                }
            }
            Hit::Console(i) => {
                if let Some(m) = self.brain.models.get(i).cloned() {
                    self.sign_in_console(&m);
                }
            }
            Hit::LeaveConsole => self.leave_console(),
            Hit::Fallback(switch) => self.brain.set_fallback(if switch { "switch" } else { "wait" }),
            Hit::Auto(i) => {
                if let Some(m) = self.brain.models.get(i).cloned() {
                    self.brain.let_auto(&m.id, !m.auto);
                }
            }
            Hit::Web(what) => self.press_web(what),
            hit if self.press_files(hit) => {}
            hit => return self.press_settings(hit) || self.press_memo(hit),
        }
        true
    }

    /// 文件在这台上就在访达里指出来，在别的机器上就复制路径
    pub fn show_file(&mut self, path: String) {
        match self.place.as_ref().and_then(|p| p.host.clone()) {
            None => reveal(&path),
            Some(host) => {
                self.copy(path);
                self.say(format!("文件在 {host} 上，路径已复制"));
            }
        }
    }

    /// 大脑回了话：页跟着变，该叫人看的叫一声
    pub fn follow_brain(&mut self) {
        if std::mem::take(&mut self.brain.saved) {
            let models = self.page.as_ref().is_some_and(|p| matches!(p.kind, Kind::Models | Kind::Service(_)));
            if !models {
                // 加好、改好一个服务：到它的详情，看连不连得上
                match std::mem::take(&mut self.brain.added).as_slice() {
                    [one] => self.open_server(one),
                    _ => self.back_to_list(),
                }
            } else if self.brain.unset {
                self.close_page();
                self.say("配好了，可以开始了".into());
            } else {
                self.list_models();
            }
        }
        self.follow_told();
        if let Some(names) = self.brain.kept.take() {
            self.say(format!("话里的密钥收进了密钥库，叫 {names}，它只看得到名字"));
        }
        self.follow_def();
        self.follow_server();
        self.follow_service();
        self.follow_viewer();
        self.follow_fetch();
        if let Some(url) = self.brain.to_open.take() {
            crate::open_url(&url);
        }
        if self.brain.signing.is_some() {
            let soon = crate::Instant::now() + crate::Duration::from_millis(250);
            self.wake_by(soon);
        }
        if self.brain.unset && !self.asked_model && self.page.is_none() {
            self.asked_model = true;
            self.open_tab(crate::settings::Tab::Models);
        }
        self.follow_diff();
        for (path, got) in std::mem::take(&mut self.brain.read) {
            let Some(got) = self.viewer_takes(&path, got) else { continue };
            if let Err(e) = &got {
                eprintln!("读不了图 {path}：{e}");
            }
            self.pictures.loaded(&path, got.ok());
        }
        if std::mem::take(&mut self.brain.alert) && !self.front {
            eprintln!("提醒：做完了或者等批准");
            self.window.request_user_attention(Some(winit::window::UserAttentionType::Informational));
        }
    }

    // ---------------- 画的零件 ----------------

    /// 单行的输入框：长了往左挪，光标总看得见
    pub fn draw_field(&mut self, i: usize, r: [f32; 4], hint: &str, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let on = self.focus_id() == Some(i);
        // 搜会话的是胶囊，前面一个放大镜
        let (round, pad) = if i == SEARCH { (r[3] / 2.0, 30.0) } else { (6.0, 10.0) };
        quads.push(Quad::fill(r, if on { look::ACCENT } else { look::FILL3 }, round, clip));
        let e = crate::gfx::hair(self.scale());
        quads.push(Quad::new(r[0] + e, r[1] + e, r[2] - e * 2.0, r[3] - e * 2.0, rgba(look::FILL1, 1.0), round - e, clip));
        if i == SEARCH {
            self.text.push(Src::Icon(Icon::Search, 14), r[0] + 10.0, r[1] + (r[3] - 14.0) / 2.0, clip, look::DIM);
        }
        self.hit_in(r, clip, Hit::Field(i));
        let source = self.source(i);
        let inner = [r[0] + pad, r[1].max(clip[1]), r[0] + r[2] - 10.0, (r[1] + r[3]).min(clip[3])];
        let State { page, side, find, tell, web, text, .. } = self;
        let field = match i {
            SEARCH => &mut side.search,
            FIND => &mut find.field,
            TELL => tell,
            KEY => &mut side.key,
            RENAME => &mut side.rename.as_mut().unwrap().1,
            URL | REPLY => &mut web.fields[i - URL],
            _ => &mut page.as_mut().unwrap().fields[i],
        };
        if field.hint != hint {
            field.hint = hint.into();
        }
        if field.wide.is_some() {
            field.draw(Src::Field(source), r[0] + pad, r[1] + 8.0, r[3] - 16.0, inner, text, quads, hint, on);
            return;
        }
        let off = (field.caret.0 - (r[2] - pad - 14.0)).max(0.0);
        field.draw(Src::Field(source), r[0] + pad - off, r[1] + (r[3] - chat::LINE) / 2.0, chat::LINE, inner, text, quads, hint, on);
    }

    /// 从 right 往左排几个按钮，返回最左边
    pub fn buttons(&mut self, right: f32, y: f32, all: &[(&str, u32, Hit)], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let mut x = right;
        for (label, bg, hit) in all.iter().rev() {
            x -= self.button_w(label, *hit, *bg);
            self.button_in(x, y, label, *bg, look::INK, *hit, clip, quads);
            x -= 6.0;
        }
        x
    }

    /// 同一排按钮，只占地方不画
    pub fn unseen(&mut self, right: f32, y: f32, all: &[(&str, u32, Hit)], clip: [f32; 4]) {
        let mut x = right;
        for (label, bg, hit) in all.iter().rev() {
            let w = self.button_w(label, *hit, *bg);
            x -= w;
            self.name(label, [x, y, w, 28.0], None);
            self.hit_in([x, y, w, 28.0], clip, *hit);
            x -= 6.0;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn words(&mut self, t: &str, size: f32, bold: bool, x: f32, y: f32, w: f32, clip: [f32; 4], color: u32) -> f32 {
        let (k, lw, _) = self.text.label(t, size, bold, Some(w));
        self.text.push(Src::Label(k), x, y, clip, color);
        lw
    }

    /// 标题、说明、「关闭」；返回（左边、宽、下面从哪开始）
    pub fn draw_head(&mut self, area: [f32; 4], wide: f32, title: &str, note: &str, quads: &mut Vec<Quad>) -> (f32, f32, f32) {
        // 设置里：标题、关闭在弹窗自己那行，这里只有要填的那张表叫什么、一行说明
        if self.in_sheet() {
            let (x, mut y, w) = (area[0] + 24.0, area[1] + 16.0, area[2] - 48.0);
            if !title.is_empty() {
                self.words(title, 15.0, true, x, y, w, NO_CLIP, look::INK);
                y += 28.0;
            }
            self.words(note, 12.0, false, x, y, w, NO_CLIP, look::DIM);
            return (x, w, y + 30.0);
        }
        let w = (area[2] - 64.0).min(wide);
        let (x, y) = (area[0] + (area[2] - w) / 2.0, area[1] + 40.0);
        self.words(title, 21.0, true, x, y, w - 60.0, NO_CLIP, look::INK);
        if self.place.is_some() {
            self.corner(x + w, y, "关闭", Hit::ClosePicker, look::SOFT, quads);
        }
        self.words(note, 12.5, false, x, y + 34.0, w, NO_CLIP, look::DIM);
        (x, w, y + 72.0)
    }

    /// 能滚的一块：total 是里面一共多高，返回滚了多少
    pub fn scrolled(&mut self, top: f32, bottom: f32, total: f32) -> f32 {
        let Some(p) = self.page.as_mut() else { return 0.0 };
        let most = (total - (bottom - top)).max(0.0);
        p.settle(most);
        let from = self.hits.len();
        self.zones.push(Zone { hits: from..from, top, bottom, up: p.scroll > 0.5, down: p.scroll < most - 0.5, place: ring::Place::Page });
        let at = p.scroll;
        self.rail(Of::Page, [top, bottom, 0.0], bottom - top, total, at);
        at
    }

    pub fn draw_page(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        self.draw_kind(area, quads);
        self.seat_rails(area[0] + area[2]);
        let n = self.hits.len();
        self.zones.iter_mut().filter(|z| z.place == ring::Place::Page).for_each(|z| z.hits.end = n);
    }

    fn draw_kind(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::General) => self.draw_general(area, quads),
            Some(Kind::Place { .. }) => self.draw_places(area, quads),
            Some(Kind::Login { .. }) => self.draw_login(area, quads),
            Some(Kind::Models) => self.draw_models(area, quads),
            Some(Kind::Service(_)) => self.draw_service(area, quads),
            Some(Kind::Fine { .. }) => self.draw_fine(area, quads),
            Some(Kind::File(_)) => self.draw_viewer(area, quads),
            Some(Kind::Agents) => self.draw_agents(area, quads),
            Some(Kind::Def { .. }) => self.draw_def_form(area, quads),
            Some(Kind::Own) => self.draw_own_form(area, quads),
            Some(Kind::Stops) => self.draw_stops(area, quads),
            Some(Kind::Plugin { .. }) => self.draw_plugin_form(area, quads),
            Some(Kind::Hooks) => self.draw_hooks_form(area, quads),
            Some(Kind::Fetch(_)) => self.draw_fetch(area, quads),
            Some(Kind::Tune(_)) => self.draw_tune(area, quads),
            Some(Kind::Abilities { .. }) => self.draw_abilities(area, quads),
            Some(Kind::Improve(_)) => self.draw_improve(area, quads),
            Some(Kind::Prompts(_)) => self.draw_prompts(area, quads),
            Some(Kind::Store) => self.draw_store(area, quads),
            Some(Kind::Timbre(_)) => self.draw_timbre(area, quads),
            Some(Kind::Print) => self.draw_enroll(area, quads),
            Some(Kind::Bring { .. }) => self.draw_bring(area, quads),
            Some(Kind::Sweep(_)) => self.draw_sweep(area, quads),
            Some(Kind::Tools { form: Some(_) }) => self.draw_server_form(area, quads),
            Some(Kind::Server(_)) => self.draw_server(area, quads),
            Some(Kind::Script(_)) => self.draw_script_form(area, quads),
            Some(Kind::Secret(_)) => self.draw_secret_form(area, quads),
            Some(Kind::Tools { .. }) => self.draw_tools(area, quads),
            Some(Kind::Memory { editing: Some(_), .. }) => self.draw_memo_form(area, quads),
            Some(Kind::Memory { .. }) => self.draw_memos(area, quads),
            Some(Kind::Aide) => self.draw_aide(area, quads),
            Some(Kind::AideSettings) => self.draw_aide_settings(area, quads),
            Some(Kind::Channel(_)) => self.draw_channel_form(area, quads),
            Some(Kind::Room(_)) => self.draw_room(area, quads),
            Some(Kind::AideMore) => self.draw_more(area, quads),
            None => {}
        }
    }

    // ---------------- 选目录 ----------------

    pub fn pick_place(&mut self) {
        let mut p = Page::new(Kind::Place { hosts: places::ssh_hosts(), folders: None, give: None });
        p.fields = (0..2).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        self.page = Some(p);
    }

    /// 填好了：有主机就是远程，没有就是本机的
    pub fn typed_place(&self) -> Option<Place> {
        let p = self.page.as_ref().filter(|p| matches!(p.kind, Kind::Place { .. }))?;
        let (host, dir) = (p.fields[0].text.trim(), p.fields[1].text.trim());
        match (host, dir) {
            ("", "") => None,
            ("", dir) => Some(local(dir)),
            (host, dir) => Some(Place { host: Some(host.into()), dir: if dir.is_empty() { "~".into() } else { dir.into() } }),
        }
    }

    fn draw_places(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        if self.give_found() {
            return self.draw_give(area, quads);
        }
        let clip = [area[0], area[1], area[0] + area[2], area[1] + area[3]];
        let give = self.give_note();
        let (title, note, go) = match give {
            Some(_) => ("带到哪里", "选那边的目录，没有的会建一个；带之前先看要带什么", "看看"),
            None => ("打开一个目录", "EDITH 在这个目录里读写文件、跑命令；会话存在那台机器上，和 Friday 看到的是同一批", "连接"),
        };
        let (x, w, y) = self.draw_head(area, 600.0, title, note, quads);
        let mut y = self.draw_page_error(x, y, w) + if self.brain.page_error.is_empty() { 0.0 } else { 14.0 };
        if let Some(note) = give.filter(|note| !note.is_empty()) {
            self.words(note, 13.0, false, x, y, w, clip, look::DIM);
            return;
        }
        self.words("这台电脑", 13.0, true, x, y, w, clip, look::SOFT);
        y += 26.0;
        self.button(x, y, "选文件夹…", look::TINT, look::INK, Hit::Browse, quads);
        y += 52.0;
        self.words("别的机器（经 SSH）", 13.0, true, x, y, w, clip, look::SOFT);
        y += 26.0;
        let (go_w, look_w) = (48.0, 28.0);
        let first = w * 0.32;
        self.draw_field(0, [x, y, first, 36.0], "主机，如 user@1.2.3.4", clip, quads);
        self.draw_field(1, [x + first + 8.0, y, w - first - look_w - go_w - 20.0, 36.0], "那台上的目录，如 ~/项目", clip, quads);
        self.button(x + w - go_w - look_w - 4.0, y + 4.0, "浏览", look::FILL2, look::SOFT, Hit::Look, quads);
        self.button(x + w - go_w, y + 4.0, go, look::TINT, look::INK, Hit::Go, quads);
        y += 46.0;
        let hosts = match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Place { hosts, .. }) => hosts.clone(),
            _ => Vec::new(),
        };
        let mut hx = x;
        for (i, host) in hosts.iter().enumerate() {
            let (_, lw, _) = self.text.label(host, 13.0, false, None);
            if hx + lw + 22.0 > x + w {
                break;
            }
            hx += self.button(hx, y, host, look::FILL1, look::DIM, Hit::Host(i), quads)[2] + 6.0;
        }
        y += if hosts.is_empty() { 14.0 } else { 48.0 };
        if matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Place { folders: Some(_), .. })) {
            return self.draw_folders(x, y, w, area[1] + area[3], quads);
        }
        if self.places.recent.is_empty() {
            return;
        }
        self.words("最近", 13.0, true, x, y, w, clip, look::SOFT);
        y += 26.0;
        for (i, p) in self.places.recent.clone().iter().enumerate() {
            if give.is_some() && self.place.as_ref() == Some(p) {
                continue;
            }
            if y + 46.0 > clip[3] - 12.0 {
                break;
            }
            let r = [x - 10.0, y, w + 20.0, 44.0];
            let over = self.over(r);
            if over || self.place.as_ref() == Some(p) {
                quads.push(Quad::fill(r, if over { look::FILL2 } else { look::FILL1 }, 10.0, NO_CLIP));
            }
            self.words(&p.name(), 14.0, false, x, y + 4.0, w, clip, look::INK);
            self.words(&p.detail(), 11.5, false, x, y + 25.0, w - 40.0, clip, look::FAINT);
            self.hits.push((r, Hit::Recent(i)));
            if over {
                self.text.push(Src::Icon(Icon::Close, 16), x + w - 18.0, y + 14.0, clip, look::DIM);
                self.hits.push(([x + w - 26.0, y + 6.0, 32.0, 32.0], Hit::Forget(i)));
            }
            y += 46.0;
        }
    }

    // ---------------- 模型 ----------------

    /// 一个模型的选项：叫什么、看不看得了图、怎么想、装多长
    fn edit_fine(&mut self, i: usize) {
        let Some(m) = self.brain.models.get(i).cloned() else { return };
        self.brain.page_error.clear();
        let (vision, thinking) = fine(&m.tune);
        let from = self.page.take().map(Box::new);
        let mut p = Page::new(Kind::Fine { id: m.id, vision, thinking, from });
        p.fields = (0..3).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        p.fields[0].set(&m.title);
        p.fields[1].set(&length(m.tune["contextTokens"].as_u64().unwrap_or(0)));
        p.fields[2].set(m.tune["extraBody"].as_str().unwrap_or(""));
        self.page = Some(p);
    }

    pub fn leave_fine(&mut self) {
        if let Some(Page { kind: Kind::Fine { from, .. }, .. }) = self.page.take() {
            self.page = from.map(|p| *p);
        }
    }

    fn save_fine(&mut self) {
        let Some(Page { kind: Kind::Fine { id, vision, thinking, .. }, fields, .. }) = &self.page else { return };
        let Some(m) = self.brain.models.iter().find(|m| m.id == *id).filter(|_| !self.brain.waiting).cloned() else { return };
        let at = |i: usize| fields[i].text.trim().to_string();
        let tune = if m.tune.is_object() { json!({ "vision": vision, "thinking": thinking, "contextTokens": at(1), "extraBody": at(2) }) } else { json!({}) };
        self.brain.save_model(Some(&m.id), &m.url, "", &m.name, &at(0), "", tune);
    }

    pub fn draw_page_error(&mut self, x: f32, mut y: f32, w: f32) -> f32 {
        for line in wrap(&self.brain.page_error.clone(), 13.0, w).iter().take(4) {
            self.words(line, 13.0, false, x, y, w, NO_CLIP, look::RED);
            y += 20.0;
        }
        y
    }

    fn draw_fine(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Fine { id, vision, thinking, .. }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let (vision, thinking) = (*vision, *thinking);
        let Some(m) = self.brain.models.iter().find(|m| m.id == *id).cloned() else { return };
        let (x, w, mut y) = self.draw_head(area, 640.0, &format!("{} 的选项", m.name), "下一句话起生效", quads);
        let label_w = 76.0;
        let (bx, fw) = (x + label_w, w - label_w);
        self.words("名字", 13.0, false, x, y + 9.0, label_w, NO_CLIP, look::SOFT);
        self.draw_field(0, [bx, y, fw, 36.0], "显示用的，空着就用模型名", NO_CLIP, quads);
        y += 48.0;
        // 旧的 edith 没有细项
        if m.tune.is_object() {
            let auto = if m.tune["known"] == true && m.tune["vision"] == "auto" { format!("自动：试过，{}", if m.vision { "能看" } else { "看不了" }) } else { "自动".into() };
            self.words("看图", 13.0, false, x, y + 5.0, label_w, NO_CLIP, look::SOFT);
            let all = [("auto", auto.as_str()), ("yes", "能看"), ("no", "看不了")].map(|(v, label)| (label, v == vision, Hit::Fine("vision", v)));
            y = self.picks(&all, [bx, y, fw], NO_CLIP, quads) + 4.0;
            let usual = m.tune["usual"].as_str().unwrap_or("");
            let auto = THINKING.iter().find(|t| t.0 == usual).map_or("自动".into(), |t| format!("自动：{}", t.1));
            self.words("思考", 13.0, false, x, y + 5.0, label_w, NO_CLIP, look::SOFT);
            let all: Vec<_> = std::iter::once(("auto", auto.as_str())).chain(THINKING).map(|(v, label)| (label, v == thinking, Hit::Fine("thinking", v))).collect();
            y = self.picks(&all, [bx, y, fw], NO_CLIP, quads) + 4.0;
            let hint = match m.tune["context"].as_u64() {
                Some(n) => format!("最多装多长，如 {}；空着就按服务报的 {}", if n > 400_000 { "256k" } else { "64k" }, brain::tokens(n)),
                None => "最多装多长，如 256k、1M；空着就按服务报的".into(),
            };
            for (i, label, hint) in [(1, "上下文", hint.as_str()), (2, "额外参数", "每次都带上的 JSON，如 {\"top_p\": 0.9}；可以空着")] {
                self.words(label, 13.0, false, x, y + 9.0, label_w, NO_CLIP, look::SOFT);
                self.draw_field(i, [bx, y, fw, 36.0], hint, NO_CLIP, quads);
                y += 46.0;
            }
        }
        let r = self.button(bx, y + 4.0, "保存", look::TINT, look::INK, Hit::SaveModel, quads);
        self.button(bx + r[2] + 8.0, y + 4.0, "取消", look::FILL2, look::SOFT, Hit::BackToList, quads);
        self.draw_page_error(bx, y + 42.0, fw);
    }

    pub fn text_right(&mut self, t: &str, right: f32, y: f32, clip: [f32; 4], color: u32) -> f32 {
        let (k, lw, _) = self.text.label(t, 12.5, false, None);
        self.text.push(Src::Label(k), right - lw, y, clip, color);
        right - lw
    }

    // ---------------- 图 ----------------

    /// 对话里的图：框里靠左上，没读到的先占着
    pub fn draw_pictures(&mut self, list: [f32; 4], quads: &mut Vec<Quad>) {
        let clip = [list[0], list[1], list[0] + list[2], list[1] + list[3]];
        for (path, r) in std::mem::take(&mut self.chat.pictures) {
            match self.pictures.look(&path, false) {
                Look::Ready(w, h) => {
                    let scale = self.scale();
                    let (w, h) = fit(w / scale.max(1.0), h / scale.max(1.0), r[2], r[3]);
                    self.pictures.push(&path, false, [r[0], r[1] + r[3] - h, w, h], clip, 6.0);
                }
                look => {
                    quads.push(Quad::fill(r, look::FILL1, 6.0, clip));
                    let text = if matches!(look, Look::Failed) { "图看不了" } else { "正在读图…" };
                    self.words(text, 12.0, false, r[0] + 14.0, r[1] + r[3] / 2.0 - 8.0, r[2] - 28.0, clip, look::FAINT);
                }
            }
        }
    }

    /// 放大看：盖住整个窗口，点哪都关
    pub fn draw_viewing(&mut self, w: f32, h: f32, over: &mut Vec<Quad>) {
        look::at_night(|| self.draw_picture(w, h, over));
    }

    fn draw_picture(&mut self, w: f32, h: f32, over: &mut Vec<Quad>) {
        let Some(path) = self.viewing.clone() else { return };
        self.hits.push(([0.0, 0.0, w, h], Hit::CloseView));
        over.push(Quad::new(0.0, 0.0, w, h, rgba(look::BG, 1.0), 0.0, NO_CLIP));
        let (top, side) = (56.0, 40.0);
        (self.text.top, self.pictures.top) = (true, true);
        match self.pictures.look(&path, true) {
            Look::Ready(iw, ih) => {
                let scale = self.scale();
                if crate::pictures::tall(iw, ih) && ih / scale > h - top {
                    // 长截图：按宽度铺开，往下滚着看
                    let ww = (iw / scale).max(360.0).min(w - side * 2.0);
                    let (ih, room) = (ih * ww / iw, h - top);
                    if self.viewed.0 != path {
                        self.viewed = (path.clone(), 0.0);
                    }
                    self.viewed.1 = self.viewed.1.clamp(0.0, (ih - room + 24.0).max(0.0));
                    let x = (w - ww) / 2.0;
                    self.pictures.push(&path, true, [x, top - self.viewed.1, ww, ih], [0.0, top, w, h], 0.0);
                    let bar = (room * room / ih).max(30.0);
                    let at = top + (room - bar) * self.viewed.1 / (ih - room + 24.0);
                    over.push(Quad::new(x + ww + 10.0, at, 5.0, bar, rgba(look::FILL3, 1.0), 2.5, NO_CLIP));
                } else {
                    let (iw, ih) = fit(iw / scale, ih / scale, w - side * 2.0, h - top - 40.0);
                    self.pictures.push(&path, true, [(w - iw) / 2.0, top + (h - top - 40.0 - ih) / 2.0, iw, ih], NO_CLIP, 0.0);
                }
            }
            Look::Wait => {
                self.words("正在读图…", 14.0, false, w / 2.0 - 34.0, h / 2.0, 200.0, NO_CLIP, look::DIM);
            }
            Look::Failed => {
                self.words("图看不了", 14.0, false, w / 2.0 - 30.0, h / 2.0, 200.0, NO_CLIP, look::DIM);
            }
        }
        let name = crate::places::leaf(&path).to_string();
        self.words(&name, 13.5, false, side.max(crate::frame::left() / self.zoom + 4.0), HEAD_Y + 5.0, w * 0.6, NO_CLIP, look::SOFT);
        let here = self.place.as_ref().is_some_and(|p| p.host.is_none());
        let label = if !here {
            "复制路径"
        } else if cfg!(target_os = "macos") {
            "在访达里看"
        } else {
            "看它在哪"
        };
        let mut x = w - 16.0 - crate::frame::right();
        for (label, hit) in [("关闭", Hit::CloseView), (label, Hit::RevealView), ("复制图片", Hit::CopyView)] {
            x = self.corner(x, HEAD_Y, label, hit, look::SOFT, over);
        }
        (self.text.top, self.pictures.top) = (false, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back_to_where_it_was() {
        let back = || Page { resume: Some((300.0, 0.0)), ..Page::new(Kind::General) };
        let mut p = back();
        // 单子还没列全：先到底；列全了到原来那里，之后不再管
        p.settle(0.0);
        p.settle(120.0);
        assert_eq!((p.scroll, p.resume), (120.0, Some((300.0, 120.0))));
        p.settle(900.0);
        assert_eq!((p.scroll, p.resume), (300.0, None));
        // 等的时候自己滚了：听他的
        let mut p = back();
        p.settle(120.0);
        p.scroll -= 50.0;
        p.settle(900.0);
        assert_eq!((p.scroll, p.resume), (70.0, None));
        assert!(!Page::new(Kind::Store).is_top());
    }

    #[test]
    fn pictures_fit_without_growing() {
        assert_eq!(fit(1000.0, 500.0, 200.0, 200.0), (200.0, 100.0));
        assert_eq!(fit(10.0, 5.0, 200.0, 200.0), (10.0, 5.0));
    }
}
