//! 盖在对话上的几页（选目录、模型、文件改动）、会话列表的搜索 / 改名 / 删除、放大看图。
//! 都是 State 的一部分：画的和点的放在一处，main.rs 只管分派。

use crate::ask::asks;
use crate::rail::Of;
use crate::ring::{self, Zone};
use crate::look;
use crate::brain::{self, Change};
use crate::chat;
use crate::composer::Composer;
use crate::diff::{self, Row};
use crate::files::PART;
use crate::find::{Find, FIND};
use crate::gfx::{rgba, Quad, NO_CLIP};
use crate::pictures::Look;
use crate::places::{self, Place};
use crate::settings::{ROW, TELL};
use crate::shapes::Shape;
use crate::icon::Icon;
use crate::kin::{self, Kin};
use crate::text::Src;
use crate::web::{Keys, Web};
use crate::when;
use crate::{local, reveal, wrap, Hit, Hold, Opts, State, HEADER_H, HEAD_Y, ROW_H, SIDEBAR_W};

/// 侧边栏的两个输入框（页上的从 0 数）
const SEARCH: usize = 100;
const RENAME: usize = 101;
/// 网页那张卡片上的：地址栏、回网页问的话
pub const URL: usize = 105;
pub const REPLY: usize = 106;
/// 填智能体要的密钥（quiz.rs）
pub const KEY: usize = 104;
/// 被设置盖着的那页上的输入框，从这里数
const BACK: usize = 200;
/// 会话列表里一段的标题多高
const PART_H: f32 = 28.0;
/// 按目录分的时候，一个目录先列几段
const FEW: usize = 5;

/// 会话列表里的一行
enum Line {
    /// 置顶、今天……
    Head(&'static str),
    /// 一个目录（None 是这个目录，别的是 others 里第几个）
    Dir(Option<usize>),
    /// found 里第几段
    Here(usize),
    /// 别的目录里的：第几个目录、哪一段
    There(usize, Kin),
    More(Option<usize>, usize),
}

/// 一段会话右边的图标放哪
fn side_sign(y: f32) -> [f32; 4] {
    [SIDEBAR_W - 33.0, y + 8.0, 20.0, 20.0]
}

impl Line {
    fn high(&self) -> f32 {
        match self {
            Line::Head(_) | Line::Dir(_) | Line::More(..) => PART_H,
            Line::Here(_) | Line::There(..) => ROW_H,
        }
    }
}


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
    /// editing：在填那张表；id：改的哪个（没有是加）；secret：密钥存成什么名字；fine：展开着的细项（能不能看图、思考怎么开）
    /// 用密码登录一次（login.rs）：哪台、从哪页来的、正在登录
    Login { host: String, from: Option<Box<Page>>, busy: bool },
    Models { editing: bool, id: Option<String>, secret: &'static str, fine: Option<(&'static str, &'static str)> },
    /// 找一个本地模型来下（local.rs）
    Fetch(crate::local::Hunt),
    /// 改哪项本地能力的选项、里面一共多高（local.rs）
    Tune(String, f32),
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
    AideMore(Option<usize>),
    /// 给它加一个声音：哪个文件（timbre.rs）
    Timbre(std::path::PathBuf),
    /// 登记声纹（print.rs）
    Print,
    /// 点开的文件、它的差异、看不成的原因、按这个宽度折好的行；下面的目录（files.rs）
    /// texts：点开那个的旧的、新的；copy：读到了就把改动复制走
    Changes { open: Option<String>, rows: Vec<Row>, texts: (String, String), copy: bool, note: String, laid: (f32, Vec<Laid>), tree: crate::files::Tree },
    /// 看一个文件（viewer.rs）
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
            Kind::File(v) => v.from.as_ref().is_some_and(|p| p.in_sheet()),
            kind => !matches!(kind, Kind::Place { .. } | Kind::Login { .. } | Kind::Aide | Kind::Changes { .. }),
        }
    }

    /// 左边一组的头一页，不是从里面点开的
    fn is_top(&self) -> bool {
        matches!(self.kind, Kind::General | Kind::Models { editing: false, .. } | Kind::Agents | Kind::Tools { form: None } | Kind::Memory { editing: None, .. } | Kind::AideSettings)
    }

    /// 从里面一页回来：单子还没列全时先到能到的地方，列全了再到原来那里；自己滚过就算了
    fn settle(&mut self, most: f32) {
        if let Some((want, _)) = self.resume.take().filter(|r| r.1 == self.scroll) {
            self.scroll = want.min(most);
            self.resume = (most < want).then_some((want, self.scroll));
        }
        self.scroll = self.scroll.clamp(0.0, most);
    }

    pub fn is_changes(&self) -> bool {
        matches!(self.kind, Kind::Changes { .. })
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

/// 差异里折好的一行：+ / − / 空格 / …、行号（折下来的是 0）、字
type Laid = (char, usize, String);

/// 会话列表上的
pub struct Side {
    pub search: Composer,
    searching: bool,
    /// 智能体要的密钥、正在往里打（卡片在输入框上面）
    pub key: Composer,
    pub keying: bool,
    /// 正在改哪段会话的名字
    pub rename: Option<(String, Composer)>,
    /// 按目录分时，全列出来的目录
    wide: std::collections::HashSet<String>,
}

impl Side {
    pub fn new(fs: &mut glyphon::FontSystem) -> Side {
        let mut key = Composer::new(fs, 14.0);
        key.secret = true;
        Side { search: Composer::new(fs, 13.0), key, keying: false, searching: false, rename: None, wide: Default::default() }
    }

    /// 不在这边打字了
    pub fn leave(&mut self) {
        (self.searching, self.rename) = (false, None);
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

/// 常用的服务：名字、接口地址、密钥的名字（和 Friday 一样，两边共用一把）
const SERVICES: [(&str, &str, &str, &str); 10] = [
    ("DeepSeek", "https://api.deepseek.com/v1", "DEEPSEEK_API_KEY", "https://platform.deepseek.com/api_keys"),
    ("智谱", "https://open.bigmodel.cn/api/paas/v4", "ZHIPU_API_KEY", "https://open.bigmodel.cn/usercenter/proj-mgmt/apikeys"),
    ("通义千问", "https://dashscope.aliyuncs.com/compatible-mode/v1", "DASHSCOPE_API_KEY", "https://bailian.console.aliyun.com/?apiKey=1#/api-key"),
    ("Kimi", "https://api.moonshot.cn/v1", "MOONSHOT_API_KEY", "https://platform.moonshot.cn/console/api-keys"),
    ("豆包", "https://ark.cn-beijing.volces.com/api/v3", "ARK_API_KEY", "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey"),
    ("硅基流动", "https://api.siliconflow.cn/v1", "SILICONFLOW_API_KEY", "https://cloud.siliconflow.cn/account/ak"),
    ("OpenRouter", "https://openrouter.ai/api/v1", "OPENROUTER_API_KEY", "https://openrouter.ai/settings/keys"),
    ("OpenAI", "https://api.openai.com/v1", "OPENAI_API_KEY", "https://platform.openai.com/api-keys"),
    ("Claude", "https://api.anthropic.com/v1", "ANTHROPIC_API_KEY", "https://console.anthropic.com/settings/keys"),
    ("Gemini", "https://generativelanguage.googleapis.com/v1beta/openai", "GEMINI_API_KEY", "https://aistudio.google.com/apikey"),
];

fn host(url: &str) -> &str {
    url.split('/').nth(2).unwrap_or(url)
}

/// 差异按宽度折行：等宽字，汉字算两个
fn lay(rows: &[Row], columns: usize) -> Vec<Laid> {
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let (mark, at, text) = match row {
            // 点了摆出来：记着是第几个
            Row::Gap(_, n) => {
                out.push(('…', i, format!("展开 {n} 行没变的")));
                continue;
            }
            Row::Same(at, t) => (' ', *at, t),
            Row::Add(at, t) => ('+', *at, t),
            Row::Del(at, t) => ('−', *at, t),
        };
        let (mut line, mut used, mut at) = (String::new(), 0, at);
        for c in text.chars() {
            let wide = if c.is_ascii() { 1 } else { 2 };
            if used + wide > columns {
                out.push((mark, at, std::mem::take(&mut line)));
                (used, at) = (0, 0);
            }
            line.push(c);
            used += wide;
        }
        out.push((mark, at, line));
    }
    out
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
        let full = self.card_full();
        match (self.focus_id(), &mut self.page) {
            (Some(RENAME), _) => &mut self.side.rename.as_mut().unwrap().1,
            (Some(SEARCH), _) => &mut self.side.search,
            (Some(FIND), _) => &mut self.find.field,
            (Some(TELL), _) => &mut self.tell,
            (Some(KEY), _) => &mut self.side.key,
            (Some(i @ (URL | REPLY)), _) => &mut self.web.fields[i - URL],
            (Some(i), Some(p)) => &mut p.fields[i],
            (None, Some(_)) => &mut self.sink,
            _ if full => &mut self.sink,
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

    /// 在设置里打开一页；原来开着的那页（助手、文件改动）留在后面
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
                self.brain.rename(&id, name);
            }
            return None;
        }
        if self.side.searching {
            // 打开列着的第一段；是别的目录里的就换过去
            let found = self.found();
            let first = self.side_lines(&found, self.every_dir()).into_iter().find_map(|line| match line {
                Line::Here(n) => Some(Hit::Row(found[n].at)),
                Line::There(d, k) => Some(Hit::There(d, k.at)),
                _ => None,
            });
            self.side.leave();
            match first {
                Some(Hit::Row(i)) => self.open_row(i),
                Some(Hit::There(d, n)) => {
                    let (dir, all) = self.brain.others.as_ref()?.get(d)?;
                    self.wanted = Some(all.get(n)?.id.clone());
                    return Some(Place { host: self.place.as_ref()?.host.clone(), dir: dir.clone() });
                }
                _ => {}
            }
            return None;
        }
        match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Place { .. }) => return self.typed_place(),
            Some(Kind::Login { .. }) => self.login(),
            Some(Kind::Models { editing: true, .. }) => self.save_model(),
            _ if self.in_body() => self.field().insert("\n"),
            Some(Kind::Tools { .. } | Kind::Script(_) | Kind::Secret(_) | Kind::Memory { .. } | Kind::Channel(_) | Kind::Room(_) | Kind::AideMore(_) | Kind::Def { .. } | Kind::Own | Kind::Plugin { .. } | Kind::Fetch(_) | Kind::Abilities { .. } | Kind::Improve(_) | Kind::Store | Kind::Timbre(_)) => self.save_page(),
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
        } else if let Some(p) = self.page.as_mut() {
            match &mut p.kind {
                Kind::Models { editing, .. } if *editing && !self.brain.models.is_empty() => self.list_models(),
                Kind::Login { .. } => self.leave_login(),
                Kind::Place { folders, .. } if folders.is_some() => *folders = None,
                Kind::Place { give: Some(g), .. } if g.looked() => g.back(),
                Kind::Changes { open, .. } | Kind::Memory { open, .. } if open.is_some() => *open = None,
                Kind::Tools { form: Some(_) } | Kind::Script(_) | Kind::Secret(_) | Kind::Memory { editing: Some(_), .. } | Kind::Channel(_) | Kind::Room(_) | Kind::AideMore(_) | Kind::Def { .. } | Kind::Own | Kind::Stops | Kind::Plugin { .. } | Kind::Hooks | Kind::Bring { .. } | Kind::Sweep(_) | Kind::Fetch(_) | Kind::Tune(..) | Kind::Abilities { .. } | Kind::Improve(_) | Kind::Prompts(_) | Kind::Store | Kind::Timbre(_) | Kind::Print => self.back_to_list(),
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
        let session = |st: &State, i: usize| st.brain.summaries.get(i).map(|s| (s.id.clone(), s.title.clone()));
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
            Hit::Pin(i) => {
                if let Some((id, pinned)) = self.brain.summaries.get(i).map(|s| (s.id.clone(), s.pinned)) {
                    self.brain.pin(&id, !pinned);
                }
            }
            Hit::WholeFile(i) => {
                if let Some(path) = self.brain.changes.get(i).map(|c| c.path.clone()) {
                    self.view_file(&path);
                }
            }
            Hit::Rename(i) => {
                if let Some((id, title)) = session(self, i) {
                    let mut name = Composer::new(&mut self.text.fs, 13.0);
                    name.insert(&title);
                    name.select(0, title.len());
                    self.side.rename = Some((id, name));
                }
            }
            Hit::Keep => {}
            Hit::Models => self.open_models(),
            Hit::NewModel => self.edit_model(None),
            Hit::EditModel(i) => {
                // 对话里出错那行点进来的：下面垫上模型那页
                if self.page.is_none() {
                    self.open_models();
                }
                self.edit_model(model(self, i));
            }
            Hit::BackToModels => self.list_models(),
            Hit::Preset(i) => {
                let (_, url, key, _) = SERVICES[i];
                self.brain.offered.clear();
                self.brain.page_error.clear();
                if let Some(Page { kind: Kind::Models { secret, .. }, fields, focus, .. }) = self.page.as_mut() {
                    *secret = key;
                    fields[0].set(url);
                    fields[2].set("");
                    *focus = 1;
                }
            }
            Hit::OpenLogin => self.open_login(),
            Hit::Login => self.login(),
            Hit::LeaveLogin => self.leave_login(),
            Hit::KeyPage(i) => crate::open_url(SERVICES[i].3),
            Hit::Offered => self.ask_offered(),
            Hit::Offer(i) => {
                if let (Some(p), Some(name)) = (self.page.as_mut(), self.brain.offered.get(i)) {
                    p.fields[2].set(name);
                    p.focus = 2;
                    self.brain.offered.clear(); // 挑好了收起，下面的细项露出来
                }
            }
            Hit::SaveModel => self.save_model(),
            Hit::Fine(part, to) => {
                let more = [0; 2].map(|_| Composer::new(&mut self.text.fs, 14.0));
                if let Some(Page { kind: Kind::Models { fine, .. }, fields, .. }) = self.page.as_mut() {
                    if fields.len() == 4 {
                        fields.extend(more);
                    }
                    let (vision, thinking) = fine.unwrap_or(("auto", "auto"));
                    *fine = Some(match part {
                        "vision" => (to, thinking),
                        "thinking" => (vision, to),
                        _ => (vision, thinking),
                    });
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
            Hit::RemoveModel(i) => {
                if let Some(id) = model(self, i) {
                    self.brain.remove_model(&id);
                }
            }
            Hit::Web(what) => self.press_web(what),
            Hit::Changes => {
                if self.page.as_ref().is_some_and(Page::is_changes) {
                    self.page = None;
                } else {
                    self.open_files();
                }
            }
            Hit::File(i) => {
                let Some(path) = self.brain.changes.get(i).map(|c| c.path.clone()) else { return true };
                if let Some(Page { kind: Kind::Changes { open, .. }, .. }) = self.page.as_mut() {
                    if open.as_ref() == Some(&path) {
                        *open = None;
                    } else {
                        self.open_diff(path, false);
                    }
                }
            }
            Hit::CopyDiff(i) => {
                let Some(path) = self.brain.changes.get(i).map(|c| c.path.clone()) else { return true };
                match self.page.as_ref().map(|p| &p.kind) {
                    Some(Kind::Changes { open, rows, .. }) if open.as_ref() == Some(&path) && !rows.is_empty() => self.copy_diff(),
                    Some(Kind::Changes { .. }) => self.open_diff(path, true),
                    _ => {}
                }
            }
            Hit::Unfold(i) => {
                if let Some(Page { kind: Kind::Changes { rows, texts, laid, .. }, .. }) = self.page.as_mut() {
                    diff::unfold(rows, i, &texts.1);
                    *laid = Default::default();
                }
            }
            Hit::Revert(_) | Hit::RevertAll if self.brain.generating() => {}
            Hit::Revert(_) | Hit::RevertAll => {
                let path = if let Hit::Revert(i) = hit { self.brain.changes.get(i).map(|c| c.path.clone()) } else { None };
                if path.is_some() || hit == Hit::RevertAll {
                    self.brain.revert(path.as_deref());
                }
                if let Some(Page { kind: Kind::Changes { open, .. }, .. }) = self.page.as_mut() {
                    *open = None;
                }
            }
            hit if self.press_files(hit) => {}
            hit => return self.press_settings(hit),
        }
        true
    }

    /// 点开一个改过的文件；copy：读到了就把改动复制走
    fn open_diff(&mut self, path: String, then: bool) {
        self.brain.look_diff(&path);
        if let Some(Page { kind: Kind::Changes { open, rows, note, laid, copy, .. }, .. }) = self.page.as_mut() {
            (*rows, *note, *laid, *copy) = (Vec::new(), "正在读…".into(), Default::default(), then);
            *open = Some(path);
        }
    }

    /// 点开着的那个的改动
    fn copy_diff(&mut self) {
        let Some(Kind::Changes { open: Some(path), texts, .. }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let status = self.brain.changes.iter().find(|c| c.path == *path).map_or("", |c| &c.status);
        self.copy(diff::patch(self.brain.short(path), status, &texts.0, &texts.1));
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
            let models = self.page.as_ref().is_some_and(|p| matches!(p.kind, Kind::Models { .. }));
            if !models {
                self.back_to_list();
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
        self.follow_model_form();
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
            self.open_models();
        }
        if let Some((path, got)) = self.brain.diff.take()
            && let Some(Page { kind: Kind::Changes { open, rows, texts, copy, note, laid, .. }, .. }) = self.page.as_mut()
            && open.as_ref() == Some(&path)
        {
            let copy = std::mem::take(copy);
            *laid = Default::default();
            note.clear();
            match got {
                Err(e) => *note = format!("看不了：{e}"),
                Ok(d) if d["binary"] == true => *note = "不是文字文件".into(),
                Ok(d) if d["tooLarge"] == true => *note = "太大了，不显示差异".into(),
                Ok(d) if d["known"] == false => *note = "不知道原来是什么样，看不了差异".into(),
                Ok(d) => {
                    let text = |key: &str| d[key].as_str().unwrap_or("").to_string();
                    *texts = (text("old"), text("new"));
                    *rows = diff::rows(&texts.0, &texts.1);
                    if rows.is_empty() {
                        *note = "和原来一样".into();
                    }
                }
            }
            let nothing = note.clone();
            if copy && nothing.is_empty() {
                self.copy_diff();
            } else if copy {
                self.say(format!("没有能复制的：{nothing}"));
            }
        }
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
        quads.push(Quad::fill(r, if on { look::ACCENT } else { look::FILL3 }, 8.0, clip));
        let e = crate::gfx::hair(self.scale());
        quads.push(Quad::new(r[0] + e, r[1] + e, r[2] - e * 2.0, r[3] - e * 2.0, rgba(look::FILL1, 1.0), 8.0 - e, clip));
        self.hit_in(r, clip, Hit::Field(i));
        let source = self.source(i);
        let inner = [r[0] + 10.0, r[1].max(clip[1]), r[0] + r[2] - 10.0, (r[1] + r[3]).min(clip[3])];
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
        if field.wide.is_some() {
            field.draw(Src::Field(source), r[0] + 10.0, r[1] + 8.0, r[3] - 16.0, inner, text, quads, hint, on);
            return;
        }
        let off = (field.caret.0 - (r[2] - 24.0)).max(0.0);
        field.draw(Src::Field(source), r[0] + 10.0 - off, r[1] + (r[3] - chat::LINE) / 2.0, chat::LINE, inner, text, quads, hint, on);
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
            self.button(x + w - 28.0, y, "关闭", look::FILL2, look::SOFT, Hit::ClosePicker, quads);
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
            Some(Kind::Models { editing: true, .. }) => self.draw_model_form(area, quads),
            Some(Kind::Models { .. }) => self.draw_models(area, quads),
            Some(Kind::Changes { .. }) => self.draw_changes(area, quads),
            Some(Kind::File(_)) => self.draw_viewer(area, quads),
            Some(Kind::Agents) => self.draw_agents(area, quads),
            Some(Kind::Def { .. }) => self.draw_def_form(area, quads),
            Some(Kind::Own) => self.draw_own_form(area, quads),
            Some(Kind::Stops) => self.draw_stops(area, quads),
            Some(Kind::Plugin { .. }) => self.draw_plugin_form(area, quads),
            Some(Kind::Hooks) => self.draw_hooks_form(area, quads),
            Some(Kind::Fetch(_)) => self.draw_fetch(area, quads),
            Some(Kind::Tune(..)) => self.draw_tune(area, quads),
            Some(Kind::Abilities { .. }) => self.draw_abilities(area, quads),
            Some(Kind::Improve(_)) => self.draw_improve(area, quads),
            Some(Kind::Prompts(_)) => self.draw_prompts(area, quads),
            Some(Kind::Store) => self.draw_store(area, quads),
            Some(Kind::Timbre(_)) => self.draw_timbre(area, quads),
            Some(Kind::Print) => self.draw_enroll(area, quads),
            Some(Kind::Bring { .. }) => self.draw_bring(area, quads),
            Some(Kind::Sweep(_)) => self.draw_sweep(area, quads),
            Some(Kind::Tools { form: Some(_) }) => self.draw_server_form(area, quads),
            Some(Kind::Script(_)) => self.draw_script_form(area, quads),
            Some(Kind::Secret(_)) => self.draw_secret_form(area, quads),
            Some(Kind::Tools { .. }) => self.draw_tools(area, quads),
            Some(Kind::Memory { editing: Some(_), .. }) => self.draw_memo_form(area, quads),
            Some(Kind::Memory { .. }) => self.draw_memos(area, quads),
            Some(Kind::Aide) => self.draw_aide(area, quads),
            Some(Kind::AideSettings) => self.draw_aide_settings(area, quads),
            Some(Kind::Channel(_)) => self.draw_channel_form(area, quads),
            Some(Kind::Room(_)) => self.draw_room(area, quads),
            Some(Kind::AideMore(_)) => self.draw_more(area, quads),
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

    pub fn open_models(&mut self) {
        self.tab = crate::settings::Tab::Models;
        self.brain.look_models();
        self.aide.usage.refresh();
        self.list_models();
        if self.brain.models.is_empty() && self.reachable() {
            self.edit_model(None);
        }
    }

    pub fn list_models(&mut self) {
        self.brain.page_error.clear();
        self.sheet(Page::new(Kind::Models { editing: false, id: None, secret: "", fine: None }));
    }

    fn edit_model(&mut self, id: Option<String>) {
        self.brain.offered.clear();
        self.brain.asked = Default::default();
        self.brain.page_error.clear();
        let old = id.as_ref().and_then(|id| self.brain.models.iter().find(|m| m.id == *id)).cloned();
        // 细项动过的直接展开
        let typed = |m: &crate::brain::Model| m.tune["extraBody"] != "" || m.tune["contextTokens"].as_u64().is_some_and(|n| n > 0);
        let fine = old.as_ref().map(|m| fine(&m.tune)).filter(|f| *f != ("auto", "auto") || old.as_ref().is_some_and(typed));
        let fine = fine.filter(|_| old.as_ref().is_some_and(|m| m.tune.is_object()));
        let mut p = Page::new(Kind::Models { editing: true, id, secret: "", fine });
        p.fields = (0..if fine.is_some() { 6 } else { 4 }).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        p.fields[1].secret = true;
        if let Some(m) = old {
            for (i, text) in [(0, &m.url), (2, &m.name), (3, &m.title)] {
                p.fields[i].set(text);
            }
            if let [_, _, _, _, context, extra] = &mut p.fields[..] {
                context.set(&length(m.tune["contextTokens"].as_u64().unwrap_or(0)));
                extra.set(m.tune["extraBody"].as_str().unwrap_or(""));
            }
            p.focus = 2;
        }
        self.sheet(p);
    }

    fn ask_offered(&mut self) {
        if let Some([url, key, ..]) = self.page.as_ref().map(|p| &p.fields[..]) {
            self.brain.offered_models(url.text.trim(), key.text.trim());
        }
    }

    /// 填完密钥走到「模型」那格还空着：替它问一次有哪些，不用认得那个小图标
    pub fn follow_model_form(&mut self) {
        // 没填密钥问不到：光标放回那格
        if std::mem::take(&mut self.brain.no_key)
            && let Some(Page { kind: Kind::Models { editing: true, .. }, focus, .. }) = &mut self.page
        {
            *focus = 1;
        }
        let Some(Page { kind: Kind::Models { editing: true, .. }, fields, focus: 2, .. }) = &self.page else { return };
        let (url, key) = (fields[0].text.trim(), fields[1].text.trim());
        let ready = url.starts_with("http") && !key.is_empty() && fields[2].text.trim().is_empty();
        if ready && !self.brain.waiting && self.brain.asked != (url.to_string(), key.to_string()) {
            self.ask_offered();
        }
    }

    fn save_model(&mut self) {
        if self.brain.waiting {
            return;
        }
        // 不知道叫什么就存：列出来让它挑
        if let Some(p) = self.page.as_mut().filter(|p| p.fields[0].text.trim().starts_with("http") && p.fields[2].text.trim().is_empty()) {
            p.focus = 2;
            return self.ask_offered();
        }
        if let Some(Page { kind: Kind::Models { id, secret, fine, .. }, fields, .. }) = &self.page {
            let at = |i: usize| fields[i].text.trim();
            // 地址改成别家的了：密钥的名字按地址起
            let secret = SERVICES.iter().find(|s| s.2 == *secret && host(s.1) == host(at(0))).map_or("", |s| s.2);
            let tune = fine.map_or_else(|| serde_json::json!({}), |(vision, thinking)| serde_json::json!({ "vision": vision, "thinking": thinking, "contextTokens": at(4), "extraBody": at(5) }));
            self.brain.save_model(id.as_deref(), at(0), at(1), at(2), at(3), secret, tune);
        }
    }

    pub fn draw_page_error(&mut self, x: f32, mut y: f32, w: f32) -> f32 {
        for line in wrap(&self.brain.page_error.clone(), 13.0, w).iter().take(4) {
            self.words(line, 13.0, false, x, y, w, NO_CLIP, look::RED);
            y += 20.0;
        }
        y
    }

    fn draw_models(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "", "存在大脑那台机器上，和 Friday 用的是同一批；下一句话起生效", quads);
        self.buttons(x + w, y - 38.0, &[("加一个", look::TINT, Hit::NewModel)], NO_CLIP, quads);
        let top = self.draw_page_error(x, y, w);
        let bottom = area[1] + area[3];
        let clip = [area[0], top, area[0] + area[2], bottom];
        let models = self.brain.models.clone();
        let row = 52.0;
        // 旧的 edith 只会等；就一个模型没得换
        let (switch, high) = (self.brain.fallback == "switch", models.len() as f32 * row);
        let rest = if self.brain.fallback.is_empty() || models.len() < 2 { 0.0 } else { 14.0 + ROW };
        let scroll = self.scrolled(top, bottom, high + rest + self.local_height());
        self.card([x, top - scroll, w, high], row, clip, quads);
        if rest > 0.0 {
            let ry = top - scroll + high + 14.0;
            let say = if switch { "先换同一档的，包月的先、按量的后；恢复了用回来" } else { "停下等着，恢复了自己接着做" };
            let pick = |on: bool| if on { look::TINT } else { look::FILL3 };
            let all = [("换一个接着做", pick(switch), Hit::Fallback(true)), ("等恢复", pick(!switch), Hit::Fallback(false))];
            self.card([x, ry, w, ROW], ROW, clip, quads);
            self.draw_row(x, ry, w, "额度用完时", ("", look::DIM), (say, look::FAINT), false, true, &all, clip, quads);
        }
        self.draw_local(x, top - scroll + high + rest, w, clip, quads);
        let (x, w) = (x + 14.0, w - 28.0);
        for (i, m) in models.iter().enumerate() {
            let ry = top + i as f32 * row - scroll;
            if ry + row < top || ry > bottom {
                continue;
            }
            let r = [x - 10.0, ry + 3.0, w + 20.0, row - 6.0];
            let over = self.over(r) && self.mouse.1 > top;
            if over {
                quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
            }
            if !m.fixed {
                self.hit_in(r, clip, Hit::EditModel(i));
            }
            let default = m.id == self.brain.default_model;
            let (right, by) = (x + w, ry + 10.0);
            let mut all = Vec::new();
            // 鼠标放上去才有的：键盘在走就都摆出来，读屏软件那边没画也能按
            let near = over || self.ring.is_some();
            if !m.fixed || m.url.starts_with("power://") {
                if !default {
                    all.push(("设为默认", look::FILL3, Hit::DefaultModel(i)));
                }
                // 本地能力带来的在下面删
                if !m.fixed {
                    all.push(("删掉…", look::FILL3, Hit::RemoveModel(i)));
                }
            }
            // Claude Code 的活是它自己的智能体干的，不会换到它
            let swaps = switch && rest > 0.0 && m.url != "power://claudecode";
            if swaps {
                all.push((if m.auto { "别换到它" } else { "可以换到它" }, look::FILL3, Hit::Auto(i)));
            }
            if !near {
                if self.heard() {
                    self.unseen(right, by, &all, clip);
                }
                all.clear();
            }
            // 要登录才看得到还剩多少的：同一家的摆在头一个上
            if over || !models[..i].iter().any(|o| crate::usage::same(o, m)) {
                if self.aide.usage.signing(m) {
                    all.push(("不等了", look::FILL3, Hit::LeaveConsole));
                } else if let Some(label) = self.aide.usage.sign_in(m) {
                    all.push((label, look::FILL3, Hit::Console(i)));
                }
            }
            let left = if all.is_empty() { right } else { self.buttons(right, by, &all, clip, quads) };
            let room = left - x - 12.0;
            let lw = self.words(&m.title, 14.0, false, x, ry + 6.0, room - 40.0, clip, look::INK);
            if default {
                self.words("默认", 11.5, false, x + lw + 10.0, ry + 8.0, 40.0, clip, look::ACCENT);
            }
            let mut detail = if m.url.is_empty() { m.name.clone() } else { format!("{} · {}", m.name, host(&m.url)) };
            if m.url.starts_with("power://") {
                detail = format!("{} · 在那台机器上跑", m.name);
            } else if m.fixed {
                detail.push_str(" · 不在这里改");
            } else if !m.key {
                detail.push_str(" · 没有密钥");
            }
            if swaps && !m.auto {
                detail.push_str(" · 不自动换上");
            }
            let (said, warn) = self.aide.usage.says(m);
            if !said.is_empty() {
                detail.push_str(" · ");
            }
            let dw = self.words(&detail, 11.5, false, x, ry + 27.0, room, clip, look::FAINT);
            if room - dw > 24.0 {
                self.words(&said, 11.5, false, x + dw, ry + 27.0, room - dw, clip, if warn { look::AMBER } else { look::SOFT });
            }
        }
    }

    fn draw_model_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Models { id, .. }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let old = id.as_ref().and_then(|id| self.brain.models.iter().find(|m| m.id == *id)).cloned();
        let title = if id.is_some() { "改模型" } else { "加一个模型" };
        let (x, w, mut y) = self.draw_head(area, 640.0, title, "兼容 OpenAI 接口的都行；密钥只存在大脑那台机器上", quads);
        if old.is_none() {
            let mut hx = x;
            for (i, s) in SERVICES.iter().enumerate() {
                let bw = self.text.label(s.0, 13.0, false, None).1 + 22.0;
                if hx + bw > x + w {
                    (hx, y) = (x, y + 34.0);
                }
                self.button(hx, y, s.0, look::FILL1, look::SOFT, Hit::Preset(i), quads);
                hx += bw + 6.0;
            }
            y += 44.0;
        }
        let key = if old.as_ref().is_some_and(|m| m.key) { "存着一把，不换就空着" } else { "那台机器上存过的、本机的服务可以空着" };
        let label_w = 76.0;
        let ask_w = 28.0;
        // 认得是哪家：给去它那边拿密钥的地址
        let get = self.page.as_ref().and_then(|p| SERVICES.iter().position(|s| host(s.1) == host(p.fields[0].text.trim())));
        let hints = ["https://…/v1", key, "服务商那边的名字，如 deepseek-chat", "显示用的，空着就用模型名"];
        for (i, (label, hint)) in ["接口地址", "密钥", "模型", "名字"].into_iter().zip(hints).enumerate() {
            self.words(label, 13.0, false, x, y + 9.0, label_w, NO_CLIP, look::SOFT);
            let page = get.filter(|_| i == 1);
            let get_w = page.map_or(0.0, |_| self.text.label("去拿密钥", 13.0, false, None).1 + 30.0);
            let fw = w - label_w - if i == 2 { ask_w + 8.0 } else { get_w };
            if let Some(n) = page {
                self.button(x + w - get_w + 8.0, y + 4.0, "去拿密钥", look::FILL2, look::SOFT, Hit::KeyPage(n), quads);
            }
            self.draw_field(i, [x + label_w, y, fw, 36.0], hint, NO_CLIP, quads);
            if i == 2 {
                self.button(x + w - ask_w, y + 4.0, "有哪些", look::FILL2, look::SOFT, Hit::Offered, quads);
            }
            y += 44.0;
        }
        let bx = x + label_w;
        let fine = match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Models { fine, .. }) => *fine,
            _ => None,
        };
        // 旧的 edith 没有细项；接口报的那一长串出来时先让开
        let known = old.as_ref().map_or_else(|| self.brain.models.iter().all(|m| m.tune.is_object()), |m| m.tune.is_object());
        match fine.filter(|_| self.brain.offered.is_empty()) {
            Some((vision, thinking)) => {
                let seen = old.as_ref().filter(|m| m.tune["known"] == true && m.tune["vision"] == "auto");
                let auto = seen.map_or("自动".into(), |m| format!("自动：试过，{}", if m.vision { "能看" } else { "看不了" }));
                self.words("看图", 13.0, false, x, y + 5.0, label_w, NO_CLIP, look::SOFT);
                let all = [("auto", auto.as_str()), ("yes", "能看"), ("no", "看不了")].map(|(v, label)| (label, v == vision, Hit::Fine("vision", v)));
                y = self.picks(&all, [bx, y, w - label_w], NO_CLIP, quads);
                let usual = old.as_ref().map_or("", |m| m.tune["usual"].as_str().unwrap_or(""));
                let auto = THINKING.iter().find(|t| t.0 == usual).map_or("自动".into(), |t| format!("自动：{}", t.1));
                self.words("思考", 13.0, false, x, y + 5.0, label_w, NO_CLIP, look::SOFT);
                let all: Vec<_> = std::iter::once(("auto", auto.as_str())).chain(THINKING).map(|(v, label)| (label, v == thinking, Hit::Fine("thinking", v))).collect();
                y = self.picks(&all, [bx, y, w - label_w], NO_CLIP, quads);
                // 旧的 edith 不认得
                if self.brain.models.iter().all(|m| !m.tune["contextTokens"].is_null()) {
                    let hint = match old.as_ref().and_then(|m| m.tune["context"].as_u64()) {
                        Some(n) => format!("最多装多长，如 {}；空着就按服务报的 {}", if n > 400_000 { "256k" } else { "64k" }, brain::tokens(n)),
                        None => "最多装多长，如 256k、1M；空着就按服务报的".into(),
                    };
                    self.words("上下文", 13.0, false, x, y + 9.0, label_w, NO_CLIP, look::SOFT);
                    self.draw_field(4, [bx, y, w - label_w, 36.0], &hint, NO_CLIP, quads);
                    y += 44.0;
                }
                self.words("额外参数", 13.0, false, x, y + 9.0, label_w, NO_CLIP, look::SOFT);
                self.draw_field(5, [bx, y, w - label_w, 36.0], "每次都带上的 JSON，如 {\"top_p\": 0.9}；可以空着", NO_CLIP, quads);
                y += 48.0;
            }
            None if known && fine.is_none() && self.brain.offered.is_empty() => {
                self.button(bx, y, "看图、思考、上下文、额外参数…", look::FILL1, look::SOFT, Hit::Fine("", ""), quads);
                y += 40.0;
            }
            None => y += 4.0,
        }
        let r = self.button(bx, y, "保存", look::TINT, look::INK, Hit::SaveModel, quads);
        // 一个都没有时一打开就是这张表：本地模型在列表那页
        let back = if self.brain.models.is_empty() { "用本地模型" } else { "取消" };
        let b = self.button(bx + r[2] + 8.0, y, back, look::FILL2, look::SOFT, Hit::BackToModels, quads);
        if self.brain.waiting {
            self.words("正在问…", 12.5, false, b[0] + b[2] + 12.0, y + 6.0, 200.0, NO_CLIP, look::DIM);
        }
        y = self.draw_page_error(bx, y + 38.0, w - label_w);
        // 接口报的：按填了的字筛，填的正好是其中一个就全列着
        let typed = self.page.as_ref().map_or(String::new(), |p| p.fields[2].text.trim().to_lowercase());
        let whole = self.brain.offered.iter().any(|m| m.to_lowercase() == typed);
        let offered: Vec<(usize, String)> =
            self.brain.offered.iter().enumerate().filter(|(_, m)| whole || m.to_lowercase().contains(&typed)).map(|(i, m)| (i, m.clone())).collect();
        if offered.is_empty() {
            return;
        }
        let (top, bottom) = (y + 4.0, area[1] + area[3]);
        let clip = [area[0], top, area[0] + area[2], bottom];
        let scroll = self.scrolled(top, bottom, offered.len() as f32 * 28.0 + 16.0);
        for (n, (i, name)) in offered.iter().enumerate() {
            let ry = top + n as f32 * 28.0 - scroll;
            if ry + 28.0 < top || ry > bottom {
                continue;
            }
            let r = [bx, ry, w - label_w, 28.0];
            if name.to_lowercase() == typed || (self.over(r) && self.mouse.1 > top) {
                quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
            }
            self.words(name, 13.0, false, bx + 10.0, ry + 5.0, r[2] - 20.0, clip, look::SOFT);
            self.hit_in(r, clip, Hit::Offer(*i));
        }
    }

    // ---------------- 文件改动 ----------------

    fn draw_changes(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let changes = self.brain.changes.clone();
        let sum = |f: fn(&Change) -> u64| changes.iter().map(f).sum::<u64>();
        let root = self.brain.root();
        let (x, w, y) = self.draw_head(area, 980.0, "文件", &root, quads);
        let can = !self.brain.generating();
        let tall = self.lay_files();
        let part = if changes.is_empty() { 0.0 } else { PART };
        const FILE_H: f32 = 36.0;
        const LINE_H: f32 = 18.0;
        const SIZE: f32 = 12.0;
        const NUMBER_W: f32 = 58.0;
        let text_w = w - NUMBER_W - 26.0;
        // 点开的那个：按现在的宽度折好
        let (mut open, mut note, mut lines) = (None, String::new(), Vec::new());
        if let Some(Page { kind: Kind::Changes { open: at, rows, note: why, laid, .. }, .. }) = self.page.as_mut() {
            if laid.0 != text_w {
                *laid = (text_w, lay(rows, (text_w / (SIZE * 0.602)).floor().max(10.0) as usize));
            }
            open = at.as_ref().and_then(|path| changes.iter().position(|c| c.path == *path));
            note = why.clone();
            lines = std::mem::take(&mut laid.1);
        }
        let body = if open.is_none() { 0.0 } else { (lines.len().max(1)) as f32 * LINE_H + 16.0 };
        let (top, bottom) = (y, area[1] + area[3]);
        let clip = [area[0], top, area[0] + area[2], bottom];
        let scroll = self.scrolled(top, bottom, part + changes.len() as f32 * FILE_H + body + part / 4.0 + tall + 20.0);
        let mut ry = top - scroll;
        if part > 0.0 {
            let title = format!("这段会话改了 {} 个，+{} −{}", changes.len(), sum(|c| c.added), sum(|c| c.removed));
            self.words(&title, 13.0, true, x, ry + 12.0, w, clip, look::SOFT);
            if can && changes.iter().filter(|c| c.known).count() > 1 {
                self.buttons(x + w, ry + 5.0, &[("全部撤回…", look::FILL2, Hit::RevertAll)], clip, quads);
            }
            ry += part;
        }
        for (i, c) in changes.iter().enumerate() {
            if ry + FILE_H > top && ry < bottom {
                let r = [x - 10.0, ry, w + 20.0, FILE_H - 2.0];
                let over = self.over(r) && self.mouse.1 > top;
                if over || open == Some(i) {
                    quads.push(Quad::fill(r, look::FILL1, 6.0, clip));
                }
                self.hit_in(r, clip, Hit::File(i));
                let all = [(c.known, "复制改动", Hit::CopyDiff(i)), (c.status != "D", "看全文", Hit::WholeFile(i)), (can && c.known, "撤回…", Hit::Revert(i))];
                let all: Vec<_> = all.into_iter().filter(|b| b.0).map(|b| (b.1, look::FILL3, b.2)).collect();
                let left = if over || open == Some(i) || self.ring.is_some() {
                    self.buttons(x + w, ry + 3.0, &all, clip, quads)
                } else {
                    if self.heard() {
                        self.unseen(x + w, ry + 3.0, &all, clip);
                    }
                    x + w
                };
                let what = match c.status.as_str() {
                    "A" => "新建",
                    "D" => "删了",
                    _ => "改了",
                };
                self.words(what, 12.0, false, x, ry + 9.0, 40.0, clip, look::DIM);
                let counts = [(format!("+{}", c.added), look::GREEN), (format!("−{}", c.removed), look::RED)];
                let room = left - x - 160.0;
                let lw = self.words(self.brain.short(&c.path).to_string().as_str(), 13.5, false, x + 38.0, ry + 7.0, room, clip, look::INK);
                let mut cx = x + 38.0 + lw + 12.0;
                for (text, color) in counts.iter().filter(|_| c.known) {
                    cx += self.words(text, 12.0, false, cx, ry + 9.0, 60.0, clip, *color) + 6.0;
                }
            }
            ry += FILE_H;
            if open != Some(i) {
                continue;
            }
            if lines.is_empty() {
                self.words(&note, 12.5, false, x + 38.0, ry + 8.0, w - 40.0, clip, look::DIM);
            } else {
                quads.push(Quad::new(x, ry + 2.0, w, body - 8.0, rgba(look::FILL1, 1.0), 6.0, clip));
            }
            let from = ((top - ry - 8.0) / LINE_H).floor().max(0.0) as usize;
            let count = ((bottom - top) / LINE_H).ceil() as usize + 1;
            for (n, (mark, at, text)) in lines.iter().enumerate().skip(from).take(count) {
                let ly = ry + 6.0 + n as f32 * LINE_H;
                let (bg, color) = match mark {
                    '+' => (Some(look::GREEN_LINE), look::GREEN),
                    '−' => (Some(look::RED_LINE), look::RED),
                    '…' => (None, look::FAINT),
                    _ => (None, look::SOFT),
                };
                if let Some(bg) = bg {
                    quads.push(Quad::new(x, ly, w, LINE_H, rgba(bg, 1.0), 0.0, clip));
                }
                if *mark == '…' {
                    let r = [x, ly, w, LINE_H];
                    let over = self.over(r) && self.mouse.1 > top;
                    if over {
                        quads.push(Quad::new(x, ly, w, LINE_H, rgba(look::FILL2, 1.0), 0.0, clip));
                    }
                    self.hit_in(r, clip, Hit::Unfold(*at));
                    self.words(&format!("… {text}"), 11.5, false, x + NUMBER_W, ly + 1.0, 200.0, clip, if over { look::INK } else { color });
                    continue;
                }
                if *at > 0 {
                    let (k, lw, lh) = self.text.mono(&at.to_string(), 11.0);
                    self.text.push(Src::Label(k), x + NUMBER_W - 18.0 - lw, ly + (LINE_H - lh) / 2.0, clip, look::FAINT);
                    let (k, _, lh) = self.text.mono(&mark.to_string(), SIZE);
                    self.text.push(Src::Label(k), x + NUMBER_W - 10.0, ly + (LINE_H - lh) / 2.0, clip, color);
                }
                let (k, _, lh) = self.text.mono(text, SIZE);
                self.text.push(Src::Label(k), x + NUMBER_W + 8.0, ly + (LINE_H - lh) / 2.0, clip, color);
            }
            ry += body;
        }
        self.draw_files(x, ry + part / 4.0, w, clip, quads);
        if let Some(Page { kind: Kind::Changes { laid, .. }, .. }) = self.page.as_mut() {
            laid.1 = lines;
        }
    }

    pub fn text_right(&mut self, t: &str, right: f32, y: f32, clip: [f32; 4], color: u32) -> f32 {
        let (k, lw, _) = self.text.label(t, 12.5, false, None);
        self.text.push(Src::Label(k), right - lw, y, clip, color);
        right - lw
    }

    // ---------------- 会话列表 ----------------

    /// 列着的，从上到下：没在搜就是全部，子会话在主会话下面；搜到的不分层，名字对不上、内容里有的排在后面，带着那一段
    fn found(&mut self) -> Vec<Kin> {
        let q = self.side.search.text.trim().to_lowercase();
        self.brain.look_inside(&q);
        if q.is_empty() {
            return kin::tree(&self.brain.summaries, self.kept.borrow().shut(), self.brain.current());
        }
        let hit = |s: &brain::Summary| q.split_whitespace().all(|w| s.title.to_lowercase().contains(w) || s.dir.to_lowercase().contains(w));
        let all = &self.brain.summaries;
        let mut out: Vec<Kin> = all.iter().enumerate().filter(|(_, s)| hit(s)).map(|(i, s)| Kin::alone(i, s)).collect();
        out.sort_by_key(|k| !k.pinned); // 置顶的在前，其余先后不变
        for (id, text) in &self.brain.inside {
            if let Some(i) = all.iter().position(|s| s.id == *id && !hit(s)) {
                out.push(Kin { text: Some(text.clone()), ..Kin::alone(i, &all[i]) });
            }
        }
        out
    }

    /// ⌘ 按着有一会儿了
    pub fn numbered(&self) -> bool {
        self.held.is_some_and(|at| at.elapsed() >= crate::HOLD)
    }

    /// ⌘1–9：从上往下第几段
    pub fn open_nth(&mut self, n: usize) {
        if let Some(i) = self.found().get(n).map(|k| k.at) {
            self.open_row(i);
        }
    }

    /// 打开列表里的第几段；是按内容搜到的就直接翻到那几个字
    pub fn open_row(&mut self, i: usize) {
        (self.page, self.back) = (None, None);
        let within = self.found().into_iter().find(|k| k.at == i).is_some_and(|k| k.text.is_some());
        let word = self.side.search.text.split_whitespace().next().filter(|_| within).map(str::to_string);
        let Some(id) = self.brain.summaries.get(i).map(|s| s.id.clone()) else { return };
        if self.elsewhere.contains(&id) {
            self.want = Some(crate::windows::Want::Front(id));
            return;
        }
        if self.brain.current() != Some(id.as_str()) {
            self.open(&id);
        }
        if let Some(word) = word {
            self.open_find(Some(&word));
        }
    }

    pub fn every_dir(&self) -> bool {
        self.kept.borrow().every_dir() && self.brain.others.as_ref().is_some_and(|o| !o.is_empty())
    }

    /// 会话列表从上到下有哪些行
    fn side_lines(&self, found: &[Kin], every: bool) -> Vec<Line> {
        let q = self.side.search.text.trim().to_lowercase();
        let mut out = Vec::new();
        if !every {
            // 没在搜的时候分段：置顶、今天、昨天……（只有一段今天的就不写）
            let today = when::today();
            let heads: Vec<&'static str> = found.iter().map(|k| if k.pinned { "置顶" } else { when::section(k.latest, today) }).collect();
            let plain = !q.is_empty() || heads.last().is_none_or(|last| *last == "今天") && heads.first() == heads.last();
            for n in 0..found.len() {
                if !plain && (n == 0 || heads[n - 1] != heads[n]) {
                    out.push(Line::Head(heads[n]));
                }
                out.push(Line::Here(n));
            }
            return out;
        }
        // 按目录分：这个目录的在最前；一个目录先列几段（主会话连着它下面的）
        let mut group = |d: Option<usize>, dir: &str, rows: Vec<(usize, Line)>| {
            if rows.is_empty() {
                return;
            }
            let mut families: Vec<Vec<Line>> = Vec::new();
            for (deep, line) in rows {
                match families.last_mut().filter(|_| deep > 0) {
                    Some(family) => family.push(line),
                    None => families.push(vec![line]),
                }
            }
            let most = if !q.is_empty() || self.side.wide.contains(dir) { families.len() } else { FEW };
            out.push(Line::Dir(d));
            // 只多一段的不折
            let most = if families.len() <= most + 1 { families.len() } else { most };
            let mut more = 0;
            for (n, family) in families.into_iter().enumerate() {
                // 在忙的不折进去
                if n < most || family.iter().any(|line| self.busy_line(line, found)) {
                    out.extend(family);
                } else {
                    more += family.len();
                }
            }
            if more > 0 {
                out.push(Line::More(d, more));
            }
        };
        let here = self.place.as_ref().map(|p| p.dir.as_str()).unwrap_or_default();
        group(None, here, found.iter().enumerate().map(|(n, k)| (k.deep, Line::Here(n))).collect());
        for (d, (dir, all)) in self.brain.others.iter().flatten().enumerate() {
            let hit = |s: &brain::Summary| q.split_whitespace().all(|w| s.title.to_lowercase().contains(w) || dir.to_lowercase().contains(w));
            let rows = if q.is_empty() {
                kin::tree(all, self.kept.borrow().shut(), None)
            } else {
                all.iter().enumerate().filter(|(_, s)| hit(s)).map(|(i, s)| Kin::alone(i, s)).collect()
            };
            group(Some(d), dir, rows.into_iter().map(|k| (k.deep, Line::There(d, k))).collect());
        }
        out
    }

    fn busy_line(&self, line: &Line, found: &[Kin]) -> bool {
        match line {
            Line::Here(n) => self.brain.busy(&self.brain.summaries[found[*n].at].id),
            Line::There(d, k) => {
                let id = self.brain.others.as_ref().and_then(|o| o.get(*d)?.1.get(k.at)).map(|s| s.id.as_str());
                id.and_then(|id| self.aide.board.of(id)).is_some_and(|r| r.busy())
            }
            _ => false,
        }
    }

    /// 段名、目录名、别的目录里的会话、「还有几段」
    fn side_line(&mut self, line: Line, y: f32, now: i64, list: [f32; 4], quads: &mut Vec<Quad>) {
        let wash = self.wash();
        let r = [8.0, y + 2.0, SIDEBAR_W - 17.0, line.high() - 4.0];
        let over = self.over(r) && self.mouse.1 > list[1] && self.mouse.1 < list[3];
        let dir_of = |st: &State, d: Option<usize>| match d {
            Some(d) => st.brain.others.as_ref().and_then(|o| o.get(d)).map(|o| o.0.clone()).unwrap_or_default(),
            None => st.place.as_ref().map(|p| p.dir.clone()).unwrap_or_default(),
        };
        match line {
            Line::Head(name) => drop(self.words(name, 11.5, true, 18.0, y + 8.0, 120.0, list, look::FAINT)),
            Line::Dir(d) => {
                let name = Place { host: None, dir: dir_of(self, d) }.name();
                self.words(&name, 11.5, true, 18.0, y + 8.0, SIDEBAR_W - 90.0, list, if over && d.is_some() { look::INK } else { look::DIM });
                if let Some(d) = d {
                    if over {
                        self.words("换过去", 11.5, false, SIDEBAR_W - 60.0, y + 8.0, 44.0, list, look::DIM);
                    }
                    self.hit_in(r, list, Hit::GoDir(d));
                }
            }
            Line::There(d, k) => {
                let Some(s) = self.brain.others.as_ref().and_then(|o| o.get(d)?.1.get(k.at)).cloned() else { return };
                let (x, tw) = (18.0 + k.inset(), SIDEBAR_W - 36.0 - k.inset());
                self.kin_lines(&k, y, list, quads);
                if over {
                    quads.push(Quad::new(r[0] + k.inset(), r[1], r[2] - k.inset(), r[3], wash(look::FILL1), 10.0, list));
                }
                // 忙着的写在干什么；忙完了还没看的，和这个目录的一样是绿点
                let busy = self.aide.board.of(&s.id).filter(|r| r.busy()).map(|r| (r.shape(), r.line.clone()));
                let done = self.aide.board.finished.iter().any(|id| id.eq_ignore_ascii_case(&s.id)) && !self.elsewhere.contains(&s.id);
                let (dot, line) = match busy {
                    Some((shape, line)) => (shape, line),
                    None => (done.then_some(Shape::Done), brain::ago(s.updated, now)),
                };
                self.words(&s.title, 13.5, false, x, y + 9.0, tw - if dot.is_some() { 20.0 } else { 0.0 }, list, look::SOFT);
                if let Some(shape) = dot {
                    self.shapes.keep(&format!("side:{}", s.id), shape, side_sign(y), list);
                }
                self.hit_in([8.0, y, SIDEBAR_W - 16.0, ROW_H], list, Hit::There(d, k.at));
                let used = self.kin_count(&k, Some(d), [x, y], true, list, look::FAINT);
                self.words(&line, 11.5, false, x + used, y + 30.0, tw - used, list, look::FAINT);
            }
            Line::More(d, n) => {
                self.words(&format!("还有 {n} 段"), 12.0, false, 18.0, y + 6.0, 120.0, list, if over { look::INK } else { look::DIM });
                self.hit_in(r, list, Hit::MoreIn(d));
            }
            Line::Here(_) => {}
        }
    }

    /// 子会话左边的竖线：一层一条
    fn kin_lines(&mut self, k: &Kin, y: f32, list: [f32; 4], quads: &mut Vec<Quad>) {
        let color = self.wash()(look::FILL3);
        for n in 0..k.deep.min(3) {
            quads.push(Quad::new(18.0 + kin::STEP * n as f32, y, 1.0, ROW_H, color, 0.0, list));
        }
    }

    /// 第二行开头：下面有几段子会话，点一下收起、展开。返回占了多宽
    /// more：后面还要写别的
    fn kin_count(&mut self, k: &Kin, dir: Option<usize>, [x, y]: [f32; 2], more: bool, list: [f32; 4], color: u32) -> f32 {
        if k.kids == 0 {
            return 0.0;
        }
        let (label, lw, _) = self.text.label(&format!("{} 段子会话", k.kids), 11.5, false, None);
        let r = [x - 3.0, y + 27.0, lw + 20.0, 21.0];
        let color = if self.over(r) { look::INK } else { color };
        self.text.push(Src::Icon(if k.shut { Icon::Right } else { Icon::Expand }, 12), x - 1.0, y + 31.5, list, color);
        self.text.push(Src::Label(label), x + 13.0, y + 30.0, list, color);
        self.explain(if k.shut { "展开" } else { "收起" }, r, list);
        self.hit_in(r, list, Hit::Kin(dir, k.at));
        if !more {
            return 13.0 + lw;
        }
        let (dot, dw, _) = self.text.label(" · ", 11.5, false, None);
        self.text.push(Src::Label(dot), x + 13.0 + lw, y + 30.0, list, look::FAINT);
        13.0 + lw + dw
    }

    /// 打开着的是子会话：它的主会话在列表里第几个
    pub fn above(&self) -> Option<usize> {
        let id = self.brain.parent()?;
        self.brain.summaries.iter().position(|s| s.id == id)
    }

    pub fn press_dirs(&mut self, hit: Hit, o: &Opts) -> bool {
        let at = |st: &State, d: usize| st.brain.others.as_ref().and_then(|o| o.get(d)).map(|o| o.0.clone());
        match hit {
            Hit::Fold => self.fold(!self.folded),
            Hit::EveryDir(on) => {
                self.kept.borrow_mut().show_dirs(on);
                self.side_scroll = 0.0;
                if on {
                    self.brain.list_others();
                }
            }
            Hit::MoreIn(d) => {
                let dir = d.map_or_else(|| self.place.as_ref().map(|p| p.dir.clone()), |d| at(self, d));
                self.side.wide.extend(dir);
            }
            Hit::Under(i) => {
                if let Some(id) = self.brain.summaries.get(i).map(|s| s.id.clone()) {
                    self.new_conversation();
                    self.brain.new_under(&id);
                }
            }
            Hit::Kin(d, n) => {
                let id = match d {
                    None => self.brain.summaries.get(n),
                    Some(d) => self.brain.others.as_ref().and_then(|o| o.get(d)?.1.get(n)),
                };
                if let Some(id) = id.map(|s| s.id.clone()) {
                    self.kept.borrow_mut().shut_kids(&id);
                }
            }
            Hit::Adopt(i) => self.brain.adopt(i),
            Hit::GoDir(d) => {
                if let Some(dir) = at(self, d) {
                    self.go_dir(dir, None, o);
                }
            }
            Hit::There(d, n) => {
                let id = self.brain.others.as_ref().and_then(|o| o.get(d)?.1.get(n)).map(|s| s.id.clone());
                match (at(self, d), id) {
                    (_, Some(id)) if self.elsewhere.contains(&id) => self.want = Some(crate::windows::Want::Front(id)),
                    (Some(dir), Some(id)) => self.go_dir(dir, Some(id), o),
                    _ => {}
                }
            }
            _ => return false,
        }
        true
    }

    /// 换到这台机器的另一个目录，打开那段会话
    pub fn go_dir(&mut self, dir: String, id: Option<String>, o: &Opts) {
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        let proxy = self.proxy.clone();
        self.go_to(Place { host, dir }, o, &proxy);
        self.wanted = id;
    }

    pub fn draw_conversations(&mut self, bottom: f32, quads: &mut Vec<Quad>) {
        if self.place.is_none() {
            return;
        }
        let wash = self.wash();
        // 会话要大脑管得了设置（全权的连接）才谈得上助手
        let mut y = HEADER_H;
        if self.brain.manage {
            let r = [8.0, y, SIDEBAR_W - 17.0, 32.0];
            if self.at_aide() || self.over(r) {
                quads.push(Quad::new(r[0], r[1], r[2], r[3], wash(if self.at_aide() { look::FILL2 } else { look::FILL1 }), 10.0, NO_CLIP));
            }
            let lw = self.words(if self.aide.on_call() { "助手 · 在说话" } else { "助手" }, 13.5, true, 18.0, y + 6.0, 100.0, NO_CLIP, look::INK);
            if self.aide.fresh {
                quads.push(Quad::new(24.0 + lw, y + 13.0, 7.0, 7.0, rgba(look::ACCENT, 1.0), 3.5, NO_CLIP));
            }
            self.hits.push((r, Hit::Aide));
            y += 38.0;
        }
        self.draw_field(SEARCH, [8.0, y, SIDEBAR_W - 17.0, 30.0], "搜会话", NO_CLIP, quads);
        y += 36.0;
        // 别的目录里也有会话：能一起列，按目录分
        let every = self.every_dir();
        if self.brain.others.as_ref().is_some_and(|o| !o.is_empty()) {
            let mut x = 8.0;
            for (label, on) in [("这个目录", false), ("全部", true)] {
                let (k, lw, lh) = self.text.label(label, 12.0, false, None);
                let r = [x, y, lw + 20.0, 24.0];
                if on == every || self.over(r) {
                    quads.push(Quad::new(r[0], r[1], r[2], r[3], wash(if on == every { look::FILL2 } else { look::FILL1 }), 6.0, NO_CLIP));
                }
                self.text.push(Src::Label(k), x + 10.0, y + (24.0 - lh) / 2.0, NO_CLIP, if on == every { look::INK } else { look::DIM });
                self.hits.push((r, Hit::EveryDir(on)));
                self.picked(r, on == every);
                x += r[2] + 2.0;
            }
            y += 30.0;
        }
        // 这个目录还没有会话，旁边有个找不到了的：多半是改了名、挪过来的
        if self.brain.summaries.is_empty() && self.side.search.text.is_empty() {
            for (i, (dir, count)) in self.brain.strays.clone().into_iter().enumerate() {
                let r = [8.0, y + 2.0, SIDEBAR_W - 17.0, ROW_H - 4.0];
                if self.over(r) {
                    quads.push(Quad::new(r[0], r[1], r[2], r[3], wash(look::FILL1), 10.0, NO_CLIP));
                }
                let name = Place { host: None, dir: dir.clone() }.name();
                self.words(&format!("把「{name}」的 {count} 段会话接到这里"), 13.5, false, 18.0, y + 9.0, SIDEBAR_W - 36.0, NO_CLIP, look::ACCENT);
                self.words("原来的目录找不到了，是挪到这里了吗", 11.5, false, 18.0, y + 30.0, SIDEBAR_W - 36.0, NO_CLIP, look::FAINT);
                self.hits.push((r, Hit::Adopt(i)));
                y += ROW_H;
            }
        }
        let top = y;
        let list = [0.0, top, SIDEBAR_W, bottom];
        let found = self.found();
        let lines = self.side_lines(&found, every);
        if lines.is_empty() && !self.side.search.text.trim().is_empty() {
            self.words(if self.brain.looking() { "正在找…" } else { "没有搜到" }, 12.5, false, 18.0, top + 10.0, SIDEBAR_W - 36.0, list, look::FAINT);
        }
        let total: f32 = lines.iter().map(Line::high).sum();
        let most = (total - (bottom - top)).max(0.0);
        self.side_scroll = self.side_scroll.clamp(0.0, most);
        let from = self.hits.len();
        self.zones.push(Zone { hits: from..from, top, bottom, up: self.side_scroll > 0.5, down: self.side_scroll < most - 0.5, place: ring::Place::Side });
        self.rail(Of::Side, [top, bottom, SIDEBAR_W - 1.0], bottom - top, total, self.side_scroll);
        let numbered = self.numbered();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let mut below = top - self.side_scroll;
        for line in lines {
            let y = below;
            below += line.high();
            if below < top || y > bottom {
                continue;
            }
            let Line::Here(n) = line else {
                self.side_line(line, y, now, list, quads);
                continue;
            };
            let k = &found[n];
            let (i, x) = (k.at, 18.0 + k.inset());
            let s = self.brain.summaries[i].clone();
            let sel = self.brain.current() == Some(s.id.as_str());
            let r = [x - 10.0, y + 2.0, SIDEBAR_W + 1.0 - x, ROW_H - 4.0];
            self.kin_lines(k, y, list, quads);
            let over = self.over(r) && self.mouse.1 > top && self.mouse.1 < bottom;
            let renaming = self.side.rename.as_ref().is_some_and(|x| x.0 == s.id);
            if sel || over {
                quads.push(Quad::new(r[0], r[1], r[2], r[3], wash(if sel { look::FILL2 } else { look::FILL1 }), 10.0, list));
            }
            self.hit_in([8.0, y, SIDEBAR_W - 16.0, ROW_H], list, Hit::Row(i));
            let asking = |id: &str| self.brain.approvals.iter().any(|a| a.session == id) || self.brain.questions.iter().any(|q| q.session == id);
            // 收着的几段有事，写在主会话上
            let below = |of: &dyn Fn(&str) -> bool| k.hidden.iter().any(|n| of(&self.brain.summaries[*n].id));
            let asks = asking(&s.id);
            let busy = asks || self.brain.busy(&s.id);
            let dot = match () {
                _ if asks => Some(Shape::Wait),
                // 等额度的状态板知道；别的自己看得更准（在写还是在想）
                _ if busy => {
                    let told = self.aide.board.of(&s.id).filter(|r| r.busy()).and_then(|r| r.shape());
                    told.filter(|t| *t == Shape::Clock).or(self.brain.shape(&s.id)).or(told).or(Some(Shape::Think))
                }
                // 它自己说完了，派出去的还在干
                _ if below(&asking) => Some(Shape::Wait),
                _ if s.team || sel && self.brain.moving() || below(&|id| self.brain.busy(id)) => Some(Shape::Team),
                _ if self.brain.unseen.contains(&s.id) || below(&|id| self.brain.unseen.contains(id)) => Some(Shape::Done),
                _ => None,
            };
            let digit = numbered && n < 9;
            let tw = SIDEBAR_W - 18.0 - x - if dot.is_some() || digit { 20.0 } else { 0.0 };
            if renaming {
                self.draw_field(RENAME, [x - 6.0, y + 6.0, SIDEBAR_W - 7.0 - x, 28.0], "", list, quads);
                self.words("回车改好，Esc 不改", 11.5, false, x + 4.0, y + 35.0, tw, list, look::FAINT);
                continue;
            }
            self.words(&s.title, 13.5, sel, x, y + 9.0, tw, list, if sel { look::INK } else { look::SOFT });
            if digit {
                let b = [SIDEBAR_W - 35.0, y + 9.0, 18.0, 18.0];
                quads.push(Quad::new(b[0], b[1], b[2], b[3], wash(look::FILL3), 6.0, list));
                let (k, lw, lh) = self.text.label(&(n + 1).to_string(), 11.5, true, None);
                self.text.push(Src::Label(k), b[0] + (b[2] - lw) / 2.0, b[1] + (b[3] - lh) / 2.0, list, look::SOFT);
            } else if let Some(shape) = dot {
                self.shapes.keep(&format!("side:{}", s.id), shape, side_sign(y), list);
            }
            // 第二行右边：移上去才有的
            let mut links = Vec::new();
            if over && self.brain.connected() {
                let (can, free, whole) = (self.brain.manage, !busy, self.alone.is_none());
                let all = [
                    (can && whole, Icon::Plus, "新建子会话", Hit::Under(i)),
                    (can, if s.pinned { Icon::Unpin } else { Icon::Pin }, if s.pinned { "不置顶" } else { "置顶" }, Hit::Pin(i)),
                    (can && free, Icon::Pencil, "改名", Hit::Rename(i)),
                    (can && free && whole, Icon::Leave, "带走", Hit::Give(crate::give::Do::Open(i))),
                    (true, Icon::Trash, "删除", Hit::Remove(i)),
                ];
                links.extend(all.into_iter().filter(|l| l.0).map(|l| (l.1, l.2, l.3)));
            }
            let mut right = SIDEBAR_W - 16.0;
            for (icon, label, hit) in links.into_iter().rev() {
                let b = [right - 24.0, y + 26.0, 24.0, 22.0];
                self.small_sign(icon, label, b, list, look::DIM);
                self.hit_in(b, list, hit);
                right = b[0];
            }
            let sub = match () {
                _ if k.text.is_some() => k.text.clone().unwrap_or_default(),
                _ if self.elsewhere.contains(&s.id) => format!("{} · 单独开着", brain::ago(s.updated, now)),
                _ if every || k.deep + k.kids > 0 || s.dir.is_empty() => brain::ago(s.updated, now),
                _ => format!("{} · {}", s.dir, brain::ago(s.updated, now)),
            };
            let color = if sel { look::DIM } else { look::FAINT };
            // 主会话：右边有按钮时只写有几段子会话，时间不写
            let room = k.kids == 0 || right > SIDEBAR_W - 20.0;
            let used = self.kin_count(k, None, [x, y], room, list, color);
            if room {
                self.words(&sub, 11.5, false, x + used, y + 30.0, right - 6.0 - x - used, list, color);
            }
        }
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
        self.text.top = true;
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
        self.buttons(w - side.max(crate::frame::right() + 12.0), HEAD_Y, &[("复制图片", look::FILL3, Hit::CopyView), (label, look::FILL3, Hit::RevealView), ("关闭", look::FILL3, Hit::CloseView)], NO_CLIP, over);
        self.text.top = false;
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
    fn long_lines_fold_and_keep_one_number() {
        let rows = [Row::Gap(7, 4), Row::Add(12, "abcdef汉字".into()), Row::Same(13, String::new())];
        assert_eq!(
            lay(&rows, 7),
            [('…', 0, "展开 4 行没变的".into()), ('+', 12, "abcdef".into()), ('+', 0, "汉字".into()), (' ', 13, String::new())]
        );
        assert_eq!(fit(1000.0, 500.0, 200.0, 200.0), (200.0, 100.0));
        assert_eq!(fit(10.0, 5.0, 200.0, 200.0), (10.0, 5.0));
    }
}
