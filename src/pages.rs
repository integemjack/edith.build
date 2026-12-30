//! 盖在对话上的几页（选目录、模型、文件改动）、会话列表的搜索 / 改名 / 删除、放大看图。
//! 都是 State 的一部分：画的和点的放在一处，main.rs 只管分派。

use serde_json::json;

use crate::ask::asks;
use crate::rail::Of;
use crate::ring::{self, Zone};
use crate::look;
use crate::brain;
use crate::chat;
use crate::fleet::raw;
use crate::notify;
use crate::composer::Composer;
use crate::find::{Find, FIND};
use crate::gfx::{rgba, Quad, NO_CLIP};
use crate::pictures::Look;
use crate::places::Place;
use crate::settings::{Tab, HEAD, TELL};
use crate::side::Side;
use crate::icon::Icon;
use crate::text::Src;
use crate::web::{Keys, Web};
use crate::{reveal, wrap, Hit, Hold, State, HEAD_Y};

/// 侧边栏的两个输入框（页上的从 0 数）
pub const SEARCH: usize = 100;
pub const RENAME: usize = 101;
/// 网页那张卡片上的：地址栏、回网页问的话
pub const URL: usize = 105;
pub const REPLY: usize = 106;
/// 填智能体要的密钥（quiz.rs）
pub const KEY: usize = 104;
/// 被设置盖着的那页上的输入框，从这里数；设置里被又弹的一张盖着的接着数，隔一张多一百
pub const BACK: usize = 200;

pub enum Kind {
    /// 设置：通用
    General,
    /// 从哪里开始（start.rs）；要带走一段会话时 give 里是它（give.rs）
    Place { give: Option<Box<crate::give::Give>> },
    /// 弹窗：添加远程机器（machines.rs）、选那台上的目录（folders.rs）
    Machine(crate::machines::Adding),
    Folders(crate::folders::Folders),
    /// 子智能体和命令（settings.rs）
    Agents,
    /// 在填的那个子智能体、命令、技能：哪一样、原来叫什么（空的是新加）
    Def { made: brain::Made, old: String },
    /// 在写自己的那段系统提示
    Own,
    /// 哪些事停下来交给用户
    Stops,
    /// 用密码登录一次（login.rs）：哪台、正在登录
    Login { host: String, busy: bool },
    /// 接着的几家服务（services.rs）；点开的一家、在接的一家
    Models,
    Service(Box<crate::services::Form>),
    /// 改哪个模型的选项：能不能看图、思考怎么开
    Fine { id: String, vision: &'static str, thinking: &'static str, tier: &'static str },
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
    /// 设置里：被它盖着的那张（从那里点进来的）；是哪一页里的
    pub under: Option<Box<Page>>,
    pub tab: Tab,
}

impl Page {
    pub fn new(kind: Kind) -> Page {
        Page { kind, fields: Vec::new(), focus: 0, scroll: 0.0, resume: None, high: 0.0, under: None, tab: Tab::General }
    }

    /// 从最上面这张往下，一张一张
    fn stack(&self) -> impl Iterator<Item = &Page> {
        std::iter::successors(Some(self), |p| p.under.as_deref())
    }

    /// 拆开，最下面的在前
    pub fn apart(self) -> Vec<Page> {
        let (mut all, mut next) = (Vec::new(), Some(self));
        while let Some(mut p) = next {
            next = p.under.take().map(|p| *p);
            all.push(p);
        }
        all.reverse();
        all
    }

    /// 自己的、盖着的几张的输入框
    pub fn fields(&mut self) -> Vec<&mut Composer> {
        let mut all: Vec<&mut Composer> = self.fields.iter_mut().collect();
        all.extend(self.under.iter_mut().flat_map(|p| p.fields()));
        all
    }

    /// 是同一样的页：一组的头一页，或者里面同一种
    fn alike(&self, other: &Page) -> bool {
        match (self.is_top(), other.is_top()) {
            (false, false) => std::mem::discriminant(&self.kind) == std::mem::discriminant(&other.kind),
            (a, b) => a && b,
        }
    }

    /// 盖在 old 上面。同一样的已经开着，就把它连同盖着它的换成这一张；从上面回来的还滚到原来那里
    fn upon(mut self, old: Option<Page>) -> Page {
        if !old.iter().flat_map(Page::stack).any(|o| self.alike(o)) {
            self.under = old.map(Box::new);
            return self;
        }
        let (mut next, mut back) = (old, false);
        while let Some(o) = next {
            if self.alike(&o) {
                if back && self.tab == o.tab {
                    self.resume = Some((o.resume.map_or(o.scroll, |r| r.0), 0.0));
                }
                self.under = o.under;
                break;
            }
            (next, back) = (o.under.map(|p| *p), true);
        }
        self
    }

    /// 设置里的（弹窗），不是占着对话那块的
    pub fn in_sheet(&self) -> bool {
        !matches!(self.kind, Kind::Place { .. } | Kind::Aide)
    }

    /// 自己一个小弹窗，不在设置里（machines.rs、folders.rs、login.rs）
    pub fn is_small(&self) -> bool {
        matches!(self.kind, Kind::Machine(_) | Kind::Folders(_) | Kind::Login { .. })
    }

    /// 左边一组的头一页，不是从里面点开的
    pub fn is_top(&self) -> bool {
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

/// 算哪一档：存的写法、叫什么
const TIERS: [(&str, &str); 3] = [("fast", "快"), ("balanced", "均衡"), ("strong", "强")];

/// 细项里挑一个的那几样现在是什么
fn fine(tune: &serde_json::Value) -> [&'static str; 3] {
    let vision = ["yes", "no"].into_iter().find(|v| tune["vision"] == **v).unwrap_or("auto");
    let of = |all: &[(&'static str, &str)], key: &str| all.iter().map(|t| t.0).find(|t| tune[key] == **t).unwrap_or("auto");
    [vision, of(&THINKING, "thinking"), of(&TIERS, "tier")]
}

/// 这个模型算哪一档：定过的，没定的照名字猜的；旧的 edith 不说，是空的
pub fn tier(m: &brain::Model) -> &'static str {
    let now = if m.tune["tier"] == "auto" { &m.tune["usualTier"] } else { &m.tune["tier"] };
    TIERS.iter().find(|t| now == t.0).map_or("", |t| t.1)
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
        i if i >= BACK => {
            let page = match (i - BACK) / 100 {
                0 => back.as_ref(),
                n => page.as_ref()?.stack().nth(n),
            };
            page?.fields.get((i - BACK) % 100)
        }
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

    /// 设置开着
    pub fn in_sheet(&self) -> bool {
        self.page.as_ref().is_some_and(Page::in_sheet)
    }

    /// 在设置里打开一页；原来开着的那页（助手）留在后面。
    /// 一组的头一页是设置本身；从里面点开的另弹一张盖在上面，关了就回到底下那张
    pub fn sheet(&mut self, mut p: Page) {
        if !self.in_sheet() {
            self.side.leave();
            (self.telling, self.find.typing, self.menu) = (false, false, None);
            self.back = self.page.take();
            // 从别处直接点进里面一页的：底下垫上设置
            if !p.is_top() && !p.is_small() {
                self.open_tab(self.tab);
            }
        }
        p.tab = self.tab;
        self.page = Some(p.upon(self.page.take()));
    }

    /// 关掉最上面的一张；只有一张就整个关掉
    pub fn close_page(&mut self) {
        if self.page.as_ref().is_some_and(|p| p.under.is_some()) {
            return self.back_to_list();
        }
        self.shut_page();
    }

    /// 几张都关掉。还没选目录时，选目录那页关不掉
    pub fn shut_page(&mut self) {
        self.drop_plugin();
        if self.in_sheet() {
            self.brain.page_error.clear();
        }
        if self.in_sheet() || self.place.is_some() {
            self.page = self.back.take();
        }
    }

    /// 输入框的字登记成哪一个
    pub fn source(&self, i: usize) -> usize {
        if self.behind && i < SEARCH { self.deep + i } else { i }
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
            Some(Kind::Folders(_)) => return self.enter_folders(),
            Some(Kind::Machine(_)) => self.press_machine(crate::machines::Do::Save),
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
        if self.unasked() {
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
                Kind::Folders(f) if f.making => {
                    (f.making, p.focus) = (false, 0);
                }
                Kind::Place { give: Some(g) } if g.looked() => g.back(),
                Kind::Memory { open, .. } if open.is_some() => *open = None,
                Kind::Improve(shown) if shown.filling() => {
                    *shown = Default::default();
                    p.fields.clear();
                }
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
            Hit::Host(i) => {
                if self.in_sheet() { self.fill_host(i) } else { self.look_on(i) }
            }
            Hit::Keep => {}
            Hit::Models => self.open_tab(crate::settings::Tab::Models),
            Hit::NewModel => self.open_shop(None),
            Hit::Serve(what) => self.press_service(what),
            Hit::EditModel(i) => self.edit_fine(i),
            Hit::Preset(i) => self.preset(i),
            Hit::OpenLogin => self.open_login(),
            Hit::Login => self.login(),
            Hit::KeyPage(i) => self.key_page(i),
            Hit::SaveModel => self.save_fine(),
            Hit::Fine(part, to) => {
                if let Some(Page { kind: Kind::Fine { vision, thinking, tier, .. }, .. }) = self.page.as_mut() {
                    *(match part {
                        "vision" => vision,
                        "tier" => tier,
                        _ => thinking,
                    }) = to;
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
            if let Some(Kind::Secret(name)) = self.page.as_ref().map(|p| &p.kind) {
                self.aide.usage.refilled(name);
            }
            let models = self.page.as_ref().is_some_and(|p| matches!(p.kind, Kind::Models | Kind::Service(_)));
            if models && self.brain.unset {
                self.shut_page();
                self.say("配好了，可以开始了".into());
            } else {
                self.back_to_list();
                // 加好、改好一个服务：到它的详情，看连不连得上
                if let ([one], false) = (std::mem::take(&mut self.brain.added).as_slice(), models) {
                    self.open_server(one);
                }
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
        self.follow_player();
        let mut remade = std::mem::take(&mut self.brain.remade);
        remade.append(&mut self.aide.crew.remade);
        if !remade.is_empty() {
            self.pictures.forget(|p| remade.contains(&self.brain.full(p)));
            // 放着的接着放完；停着的下回放新的
            if self.player.as_ref().is_some_and(|p| !p.on() && remade.contains(&p.path)) {
                self.leave_player(true);
            }
        }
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
        for (id, words) in std::mem::take(&mut self.brain.alerts).into_iter().filter(|_| !self.front) {
            let of = self.brain.summaries.iter().find(|s| raw(&s.id).eq_ignore_ascii_case(raw(&id)));
            let title = if id.is_empty() { "助手" } else { of.map_or("新对话", |s| &s.title) };
            if notify::show(title, &words, notify::To { place: self.place.clone(), id: of.map_or(id.clone(), |s| s.id.clone()), shell: false }) {
                self.window.request_user_attention(Some(winit::window::UserAttentionType::Informational));
            }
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
                self.draw_name(area, title, &[], quads);
            }
            for line in wrap(note, 12.0, w).iter().take(3) {
                self.words(line, 12.0, false, x, y, w, NO_CLIP, look::DIM);
                y += 18.0;
            }
            return (x, w, y + 12.0);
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

    /// 弹在设置上面的那张的标题行：叫什么，右边几个按钮（关闭已经画好了）。断着的写在中间
    pub fn draw_name(&mut self, area: [f32; 4], title: &str, all: &[(&str, u32, Hit)], quads: &mut Vec<Quad>) {
        let (x, y) = (area[0] + 24.0, area[1] - 1.0 - HEAD);
        let left = self.buttons(area[0] + area[2] - 52.0, y + 12.0, all, NO_CLIP, quads);
        let wide = self.words(title, 15.0, true, x, y + (HEAD - 20.0) / 2.0, left - x - 12.0, NO_CLIP, look::INK);
        self.draw_adrift(x + wide + 12.0, left - 6.0, y + 12.0, quads);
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
        self.end_page();
    }

    /// 能滚的那块画完了：键盘走到的按它算
    pub fn end_page(&mut self) {
        let n = self.hits.len();
        self.zones.iter_mut().filter(|z| z.place == ring::Place::Page).for_each(|z| z.hits.end = n);
    }

    fn draw_kind(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::General) => self.draw_general(area, quads),
            Some(Kind::Place { .. }) => self.draw_places(area, quads),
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
            // 小弹窗自己画
            Some(Kind::Machine(_) | Kind::Folders(_) | Kind::Login { .. }) | None => {}
        }
    }

    // ---------------- 模型 ----------------

    /// 一个模型的选项：叫什么、看不看得了图、怎么想、装多长
    fn edit_fine(&mut self, i: usize) {
        let Some(m) = self.brain.models.get(i).cloned() else { return };
        self.brain.page_error.clear();
        let [vision, thinking, tier] = fine(&m.tune);
        let mut p = Page::new(Kind::Fine { id: m.id, vision, thinking, tier });
        p.fields = (0..3).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        p.fields[0].set(&m.title);
        p.fields[1].set(&length(m.tune["contextTokens"].as_u64().unwrap_or(0)));
        p.fields[2].set(m.tune["extraBody"].as_str().unwrap_or(""));
        self.sheet(p);
    }

    fn save_fine(&mut self) {
        let Some(Page { kind: Kind::Fine { id, vision, thinking, tier, .. }, fields, .. }) = &self.page else { return };
        let Some(m) = self.brain.models.iter().find(|m| m.id == *id).filter(|_| !self.brain.waiting).cloned() else { return };
        let at = |i: usize| fields[i].text.trim().to_string();
        let tune = if m.tune.is_object() { json!({ "vision": vision, "thinking": thinking, "tier": tier, "contextTokens": at(1), "extraBody": at(2) }) } else { json!({}) };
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
        let Some(Kind::Fine { id, vision, thinking, tier: rank, .. }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let (vision, thinking, rank) = (*vision, *thinking, *rank);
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
            // 按活给子智能体挑、额度用完换一个的时候看它
            let usual = TIERS.iter().find(|t| m.tune["usualTier"] == t.0);
            if let Some((_, usual)) = usual {
                let auto = format!("自动：{usual}");
                self.words("强弱", 13.0, false, x, y + 5.0, label_w, NO_CLIP, look::SOFT);
                let all: Vec<_> = std::iter::once(("auto", auto.as_str())).chain(TIERS).map(|(v, label)| (label, v == rank, Hit::Fine("tier", v))).collect();
                y = self.picks(&all, [bx, y, fw], NO_CLIP, quads) + 4.0;
            }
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

    /// 对话里的图
    pub fn draw_pictures(&mut self, list: [f32; 4], quads: &mut Vec<Quad>) {
        let clip = [list[0], list[1], list[0] + list[2], list[1] + list[3]];
        for (path, r, named) in std::mem::take(&mut self.chat.pictures) {
            self.draw_thumb(&path, r, named, clip, quads);
        }
    }

    /// 一张小的：框里靠左上（low：靠左下，挨着下面的名字），没读到的先占着
    pub fn draw_thumb(&mut self, path: &str, r: [f32; 4], low: bool, clip: [f32; 4], quads: &mut Vec<Quad>) {
        match self.pictures.look(path, false) {
            Look::Ready(w, h) => {
                let scale = self.scale();
                let (w, h) = fit(w / scale.max(1.0), h / scale.max(1.0), r[2], r[3]);
                self.pictures.push(path, false, [r[0], if low { r[1] + r[3] - h } else { r[1] }, w, h], clip, 6.0);
            }
            look => {
                quads.push(Quad::fill(r, look::FILL1, 6.0, clip));
                let text = if matches!(look, Look::Failed) { "图看不了" } else { self.awaiting("正在读图…") };
                self.words(text, 12.0, false, r[0] + 14.0, r[1] + r[3] / 2.0 - 8.0, r[2] - 28.0, clip, look::FAINT);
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
                self.words(self.awaiting("正在读图…"), 14.0, false, w / 2.0 - 34.0, h / 2.0, 200.0, NO_CLIP, look::DIM);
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
        let mut x = w - 16.0 - self.right();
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

    fn names(p: &Page) -> Vec<&'static str> {
        p.stack()
            .map(|p| match &p.kind {
                Kind::Models => "模型",
                Kind::Service(_) => "服务",
                Kind::Tools { form: None } => "工具",
                Kind::Tools { form: Some(_) } => "改服务",
                Kind::Server(_) => "服务的详情",
                Kind::Secret(_) => "密钥",
                Kind::Store => "存储",
                _ => "别的",
            })
            .collect()
    }

    #[test]
    fn pages_pile_up() {
        let mut fs = crate::fonts::load();
        let mut field = || Composer::new(&mut fs, 13.0);
        let tools = || Page { tab: Tab::Tools, scroll: 300.0, ..Page::new(Kind::Tools { form: None }) };
        let inner = |kind| Page { tab: Tab::Tools, ..Page::new(kind) };
        // 一张盖一张，底下的还是原来那张：滚到哪、填了什么都在
        let mut p = inner(Kind::Tools { form: Some(String::new()) }).upon(Some(tools()));
        p.fields.push(field());
        p.fields[0].set("写了一半");
        let p = inner(Kind::Secret(String::new())).upon(Some(p));
        assert_eq!(names(&p), ["密钥", "改服务", "工具"]);
        let under = p.under.as_deref().unwrap();
        assert_eq!((under.fields[0].text.as_str(), under.under.as_ref().unwrap().scroll), ("写了一半", 300.0));

        // 同一样的已经开着：换掉它和盖着它的，底下的留着
        let p = inner(Kind::Tools { form: Some("甲".into()) }).upon(Some(p));
        assert_eq!(names(&p), ["改服务", "工具"]);
        let p = inner(Kind::Server("甲".into())).upon(Some(p.under.map(|p| *p).unwrap()));
        assert_eq!(names(&p), ["服务的详情", "工具"]);
        // 回到头一页：还滚到那里；本来就在头一页的、换了一组的从头看
        let back = tools_at_top().upon(Some(p));
        assert_eq!((names(&back), back.resume), (vec!["工具"], Some((300.0, 0.0))));
        assert_eq!(tools_at_top().upon(Some(tools())).resume, None);
        let p = inner(Kind::Store).upon(Some(tools()));
        let other = Page { tab: Tab::Models, ..Page::new(Kind::Models) }.upon(Some(p));
        assert_eq!((names(&other), other.resume), (vec!["模型"], None));

        // 拆开是从底下数起；自己的、底下的输入框都算
        let mut p = inner(Kind::Store).upon(Some(tools()));
        p.fields.push(field());
        p.under.as_mut().unwrap().fields.extend([field(), field()]);
        assert_eq!(p.fields().len(), 3);
        assert!(p.apart().first().unwrap().is_top());
    }

    fn tools_at_top() -> Page {
        Page { tab: Tab::Tools, ..Page::new(Kind::Tools { form: None }) }
    }

    #[test]
    fn pictures_fit_without_growing() {
        assert_eq!(fit(1000.0, 500.0, 200.0, 200.0), (200.0, 100.0));
        assert_eq!(fit(10.0, 5.0, 200.0, 200.0), (10.0, 5.0));
    }
}
