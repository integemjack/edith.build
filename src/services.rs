//! 设置 › 模型：一家服务一行，额度只写一次，能整家关掉；点进去换密钥、勾选要用的模型。
//! 一家 = 接口地址、密钥都一样的几个模型。

use std::time::{Duration, Instant};

use crate::brain::{Brain, Job, Model, Pref};
use crate::composer::Composer;
use crate::gfx::{rgba, Quad, NO_CLIP};
use crate::icon::Icon;
use crate::pages::{tier, Kind, Page};
use crate::settings::{Tab, ROW};
use crate::text::Src;
use crate::{look, menus, usage, wrap, Hit, State};

/// 常用的服务：名字、接口地址、密钥的名字（和 Friday 一样，两边共用一把）、去哪拿密钥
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
/// 新接的一家报回来这么多以内：替它都勾上
const FEW: usize = 12;
/// 停手多久才替它问有哪些
const PAUSE: Duration = Duration::from_millis(700);
/// 一家的模型最多写几个名字
const MOST: usize = 8;
/// 勾选的一行多高
const LINE: f32 = 34.0;

/// 数的都是 shops() 里的第几家、列出来的第几个
#[derive(Clone, Copy, PartialEq, Hash)]
pub enum Do {
    Open(usize),
    /// 第几个模型那家
    Of(usize),
    Turn(usize),
    /// 不要这家了（问过才做）
    Drop(usize),
    /// 问它有哪些
    Ask,
    Tick(usize),
    /// 把打的字当模型名加上
    Add,
    /// 列着的都勾上、都不勾
    All,
    Save,
}

/// 一家服务
#[derive(Clone, Default, Debug)]
pub struct Shop {
    pub name: String,
    pub url: String,
    pub secret: String,
    pub key: bool,
    /// brain.models 里的第几个；关着的没有
    has: Vec<usize>,
    /// 几个模型叫什么（服务商那边的名字）
    models: Vec<String>,
    /// 整家开着
    on: bool,
}

impl Shop {
    /// 那台机器上带的（Claude Code、本地模型），或者环境变量定的：不在这里改
    fn fixed(&self, brain: &Brain) -> bool {
        !self.url.starts_with("http") || self.has.first().is_some_and(|i| brain.models[*i].fixed)
    }

    /// 能整家关掉：写在配置最外面的那个（edith）关不了，旧的 edith 也不会
    fn turns(&self, brain: &Brain) -> bool {
        brain.off.is_some() && !self.fixed(brain) && self.has.iter().all(|i| brain.models[*i].id != "edith")
    }
}

/// 接着的几家，关着的在它原来的地方
pub fn shops(brain: &Brain) -> Vec<Shop> {
    let models: Vec<(usize, &Model)> = brain.models.iter().enumerate().collect();
    let mut all: Vec<Shop> = menus::shops(&models)
        .into_iter()
        .map(|(_, has)| {
            let first = &brain.models[has[0]];
            let models = has.iter().map(|i| brain.models[*i].name.clone()).collect();
            Shop { url: first.url.clone(), secret: first.secret.clone(), key: first.key, models, on: true, has, ..Default::default() }
        })
        .collect();
    for off in brain.off.iter().flatten() {
        let shop = Shop { url: off.url.clone(), secret: off.secret.clone(), key: off.key, models: off.models.clone(), ..Default::default() };
        all.insert(off.at.min(all.len()), shop);
    }
    let names = menus::numbered(all.iter().map(|s| usage::shop(&s.url)).collect());
    all.iter_mut().zip(names).for_each(|(s, name)| s.name = name);
    all
}

/// 在填的那张表：改的哪一家（空的是新接）、勾着哪些
#[derive(Default)]
pub struct Form {
    from: Option<Shop>,
    fixed: bool,
    /// 新接的：密钥存成什么名字
    secret: &'static str,
    /// 勾着的
    on: Vec<String>,
    /// 列出来的：接着的在前，后面是它报的
    rows: Vec<String>,
    /// 地址、密钥现在填的，什么时候变的
    typed: (String, String, Option<Instant>),
    /// 新接的一家报回来时替它勾过了
    filled: bool,
}

impl Form {
    /// 有这几个字的（不分大小写）：第几个
    fn shown(&self, typed: &str) -> Vec<usize> {
        let typed = typed.trim().to_lowercase();
        self.rows.iter().enumerate().filter(|(_, name)| name.to_lowercase().contains(&typed)).map(|(i, _)| i).collect()
    }

    fn turn(&mut self, name: &str) {
        match self.on.iter().position(|one| one == name) {
            Some(i) => _ = self.on.remove(i),
            None => self.on.push(name.into()),
        }
    }

    /// 接着的、勾着的、它报的，排成一列
    fn line_up(&mut self, offered: &[String]) {
        let new = self.from.is_none();
        if new && !self.filled && !offered.is_empty() {
            self.filled = true;
            if self.on.is_empty() && offered.len() <= FEW {
                self.on = offered.to_vec();
            }
        }
        let have = self.from.iter().flat_map(|s| &s.models);
        // 新接的：勾着的都是它报的，按它报的顺序；它没报的（自己打的）放前面
        let own = self.on.iter().filter(|name| !offered.contains(name));
        let mut rows: Vec<String> = Vec::new();
        for name in have.chain(own).chain(offered) {
            if !rows.contains(name) {
                rows.push(name.clone());
            }
        }
        self.rows = rows;
    }

    /// 在模型那格按了回车：正好是它、或者只剩这几个的头一个，就勾上；没有就当名字加上
    fn enter(&mut self, typed: &str) {
        let shown = self.shown(typed);
        let same = self.rows.iter().position(|name| name.eq_ignore_ascii_case(typed.trim()));
        match same.or(shown.first().copied()) {
            Some(i) if self.on.contains(&self.rows[i]) => {}
            Some(i) => self.on.push(self.rows[i].clone()),
            None => self.on.push(typed.trim().into()),
        }
    }
}

/// 本机的服务不要密钥
fn local(url: &str) -> bool {
    matches!(usage::host(url).split(':').next(), Some("127.0.0.1" | "localhost"))
}

/// 底色上写深字还是浅字
fn on_color(tint: u32) -> u32 {
    let at = |shift: u32| (tint >> shift & 0xFF) as f32;
    if 0.299 * at(16) + 0.587 * at(8) + 0.114 * at(0) > 158.0 { 0x222222 } else { 0xFFFFFF }
}

impl State {
    pub fn open_models(&mut self) {
        self.brain.look_models();
        self.brain.look_secrets();
        self.aide.usage.refresh();
        self.list_models();
        if self.brain.models.is_empty() && self.brain.off.iter().flatten().next().is_none() && self.reachable() {
            self.open_shop(None);
        }
    }

    pub fn list_models(&mut self) {
        self.brain.page_error.clear();
        self.sheet(Page::new(Kind::Models));
    }

    /// 点开一家、新接一家
    pub fn open_shop(&mut self, from: Option<Shop>) {
        self.brain.offered.clear();
        self.brain.asked = Default::default();
        self.brain.page_error.clear();
        let mut form = Form { fixed: from.as_ref().is_some_and(|s| s.fixed(&self.brain)), on: from.as_ref().map_or(Vec::new(), |s| s.models.clone()), ..Default::default() };
        let mut fields: Vec<Composer> = (0..3).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        fields[1].secret = true;
        if let Some(s) = &from {
            fields[0].set(&s.url);
            form.typed.0 = s.url.clone();
        }
        let focus = if from.is_some() { 2 } else { 0 };
        form.from = from;
        form.line_up(&[]);
        let mut p = Page::new(Kind::Service(Box::new(form)));
        (p.fields, p.focus) = (fields, focus);
        self.sheet(p);
    }

    pub fn preset(&mut self, i: usize) {
        let (_, url, key, _) = SERVICES[i];
        if let Some(Page { kind: Kind::Service(form), fields, focus, .. }) = self.page.as_mut() {
            form.secret = key;
            fields[0].set(url);
            *focus = 1;
        }
    }

    pub fn key_page(&self, i: usize) {
        crate::open_url(SERVICES[i].3);
    }

    pub fn press_service(&mut self, what: Do) {
        let shop = |state: &State, i: usize| shops(&state.brain).get(i).cloned();
        match what {
            Do::Open(i) => {
                if let Some(s) = shop(self, i) {
                    self.open_shop(Some(s));
                }
            }
            Do::Of(i) => {
                // 对话里出错那行点进来的：下面垫上模型那页
                if self.page.is_none() {
                    self.open_tab(Tab::Models);
                }
                if let Some(s) = shops(&self.brain).into_iter().find(|s| s.has.contains(&i)) {
                    self.open_shop(Some(s));
                }
            }
            Do::Turn(i) => {
                if let Some(s) = shop(self, i) {
                    self.brain.switch_service(&s.url, &s.secret, !s.on);
                }
            }
            Do::Drop(i) => {
                if let Some(s) = shop(self, i) {
                    self.brain.save_service(Some((&s.url, &s.secret)), &s.url, "", "", &[]);
                }
            }
            Do::Ask => self.ask_offered(),
            Do::Save => self.save_service(),
            Do::Tick(_) | Do::Add | Do::All => {
                let Some(Page { kind: Kind::Service(form), fields, .. }) = self.page.as_mut() else { return };
                let shown = form.shown(&fields[2].text);
                match what {
                    Do::Tick(i) if i < form.rows.len() => {
                        let name = form.rows[i].clone();
                        form.turn(&name);
                    }
                    Do::Add => {
                        let name = fields[2].text.trim().to_string();
                        form.on.push(name);
                        fields[2].take();
                    }
                    Do::All => {
                        let names: Vec<String> = shown.iter().map(|i| form.rows[*i].clone()).collect();
                        let all = names.iter().all(|name| form.on.contains(name));
                        form.on.retain(|name| !names.contains(name));
                        if !all {
                            form.on.extend(names);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// 要问的：删哪一家
    pub fn drop_question(&self, i: usize) -> Option<(String, String, String)> {
        let s = shops(&self.brain).into_iter().nth(i)?;
        let n = s.models.len();
        let what = if n == 1 { "它的模型从列表里去掉".to_string() } else { format!("它的 {n} 个模型都从列表里去掉") };
        let key = if s.key { "，没别处用的话密钥也删掉" } else { "" };
        Some((format!("{} {}", s.url, s.secret), s.name, format!("{what}{key}。")))
    }

    /// 回车：走到下一格；在模型那格是勾上打的那个
    pub fn typed_service(&mut self) {
        let Some(Page { kind: Kind::Service(form), fields, focus, .. }) = self.page.as_mut() else { return };
        match *focus {
            _ if form.fixed => {}
            0 => *focus = 1,
            1 => {
                *focus = 2;
                if form.from.is_none() || !fields[1].text.trim().is_empty() {
                    self.ask_offered();
                }
            }
            _ if fields[2].text.trim().is_empty() => self.save_service(),
            _ => {
                let typed = fields[2].take();
                form.enter(&typed);
            }
        }
    }

    fn ask_offered(&mut self) {
        if let Some(Page { kind: Kind::Service(form), fields, .. }) = &self.page {
            let (url, key) = (fields[0].text.trim(), fields[1].text.trim());
            let secret = form.from.as_ref().map_or("", |s| &s.secret).to_string();
            self.brain.offered_models(url, key, &secret);
        }
    }

    /// 地址、密钥填好停了手：替它问一次有哪些
    pub fn follow_service(&mut self) {
        let no_key = std::mem::take(&mut self.brain.no_key);
        let Some(Page { kind: Kind::Service(form), fields, focus, .. }) = self.page.as_mut() else { return };
        if form.fixed {
            return;
        }
        // 没填密钥问不到：光标放回那格
        if no_key {
            *focus = 1;
        }
        let (url, key) = (fields[0].text.trim().to_string(), fields[1].text.trim().to_string());
        if (&form.typed.0, &form.typed.1) != (&url, &key) {
            // 新接的换了一家：前面勾的不算了
            if form.typed.0 != url && form.from.is_none() {
                (form.on, form.filled) = (Vec::new(), false);
                self.brain.offered.clear();
            }
            form.typed = (url.clone(), key.clone(), Some(Instant::now()));
            self.brain.page_error.clear();
        }
        form.line_up(&self.brain.offered);
        let kept = form.from.as_ref().is_some_and(|s| s.key && s.url == url);
        let ready = url.starts_with("http") && (key.len() >= 8 || key.is_empty() && (kept || local(&url)));
        if !ready || self.brain.waiting || self.brain.asked == (url, key) {
            return;
        }
        match form.typed.2.map(|at| at + PAUSE).filter(|due| *due > Instant::now()) {
            Some(due) => self.wake_by(due),
            None => self.ask_offered(),
        }
    }

    fn save_service(&mut self) {
        let Some(Page { kind: Kind::Service(form), fields, focus, .. }) = self.page.as_mut() else { return };
        if self.brain.waiting || form.fixed {
            return;
        }
        let (url, key) = (fields[0].text.trim().to_string(), fields[1].text.trim().to_string());
        if url.is_empty() {
            *focus = 0;
            self.brain.page_error = "先填接口地址".into();
        } else if form.on.is_empty() {
            *focus = 2;
            if form.from.is_none() && self.brain.asked != (url, key) {
                return self.ask_offered(); // 不知道叫什么就存：列出来让它挑
            }
            self.brain.page_error = if form.from.is_some() { "一个都没勾。不要这家了，在上一页删掉" } else { "还没挑模型：勾几个，或者在「模型」那格打上名字回车" }.into();
        } else {
            // 地址改成别家的了：密钥的名字按地址起
            let secret = SERVICES.iter().find(|s| s.2 == form.secret && usage::host(s.1) == usage::host(&url)).map_or("", |s| s.2);
            let mut on: Vec<String> = form.rows.iter().filter(|name| form.on.contains(name)).cloned().collect();
            on.extend(form.on.iter().filter(|name| !form.rows.contains(name)).cloned());
            let from = form.from.as_ref().map(|s| (s.url.as_str(), s.secret.as_str()));
            self.brain.save_service(from, &url, &key, secret, &on);
        }
    }

    // ---------------- 画 ----------------

    /// 这家的标记：底色加几个字
    fn draw_mark(&mut self, url: &str, on: bool, x: f32, y: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let (word, tint) = usage::mark(url);
        let (fill, ink) = match tint {
            Some(tint) if on => (rgba(tint, 1.0), on_color(tint)),
            _ => (rgba(look::FILL3, 1.0), look::SOFT),
        };
        quads.push(Quad::new(x, y, 34.0, 34.0, fill, 6.0, clip));
        // 字多的小一点，都放得下
        let mut size = 12.5;
        let (mut k, mut lw, mut lh) = self.text.label(&word, size, true, None);
        while lw > 30.0 && size > 7.0 {
            size -= 0.5;
            (k, lw, lh) = self.text.label(&word, size, true, None);
        }
        self.text.push(Src::Label(k), x + (34.0 - lw) / 2.0, y + (34.0 - lh) / 2.0, clip, ink);
    }

    pub fn draw_models(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        if self.tab == Tab::Powers {
            return self.draw_powers(area, quads);
        }
        let (x, w, clip) = self.draw_top(area, "", "存在大脑那台机器上，和 Friday 用的是同一批；下一句话起生效", &[("接一家服务", look::TINT, Hit::NewModel)], quads);
        let (top, bottom) = (clip[1], clip[3]);
        let all = shops(&self.brain);
        let models = self.brain.models.clone();
        let said: Vec<(String, bool)> = all.iter().map(|s| s.has.first().map_or(Default::default(), |i| self.aide.usage.says(&models[*i]))).collect();
        let tall = |i: usize| if said[i].0.is_empty() { 54.0 } else { 70.0 };
        let high: f32 = (0..all.len()).map(tall).sum();
        // 旧的 edith 只会等；就一个模型没得换
        let switch = self.brain.fallback == "switch";
        let several = models.len() > 1;
        let (swap, staff) = (several && !self.brain.fallback.is_empty(), self.brain.staff.clone().filter(|_| several));
        let own = if swap { ROW } else { 0.0 } + if staff.is_some() { 50.0 } else { 0.0 };
        let rest = if own > 0.0 { 14.0 + own } else { 0.0 };
        let mut y = top - self.scrolled(top, bottom, high + rest + self.secrets_height() + 20.0);
        let mut ry = y + high;
        if rest > 0.0 {
            ry += 14.0;
            self.card([x, ry, w, own], own, clip, quads);
        }
        if let Some(now) = &staff {
            let say = match now.as_str() {
                "" => "派出去的活和对话用同一个",
                "auto" => "每个算哪一档写在它的选项里，不对可以改",
                _ => "派出去的活都用它，对话不变",
            };
            self.draw_offer_row([x, ry, w], "子智能体用的模型", say, Pref::For(Job::Staff), clip, quads);
            ry += 50.0;
        }
        if swap {
            if staff.is_some() {
                quads.push(Quad::new(x + 14.0, ry, w - 28.0, 1.0, rgba(look::FILL2, 1.0), 0.0, clip));
            }
            let say = if switch { "先换同一档的，包月的先、按量的后；恢复了用回来" } else { "停下等着，恢复了自己接着做" };
            let pick = |on: bool| if on { look::TINT } else { look::FILL3 };
            let two = [("换一个接着做", pick(switch), Hit::Fallback(true)), ("等恢复", pick(!switch), Hit::Fallback(false))];
            self.draw_row(x, ry, w, "额度用完时", ("", look::DIM), (say, look::FAINT), false, true, &two, clip, quads);
            ry += ROW;
        }
        self.draw_secrets(x, ry, w, clip, quads);
        if high > 0.0 {
            quads.push(Quad::fill([x, y, w, high], look::FILL1, 10.0, clip));
        }
        for (i, s) in all.iter().enumerate() {
            let h = tall(i);
            if i > 0 {
                quads.push(Quad::new(x + 14.0, y, w - 28.0, 1.0, rgba(look::FILL2, 1.0), 0.0, clip));
            }
            if y + h > top && y < bottom {
                self.draw_shop(i, s, &said[i], [x, y, w, h], clip, quads);
            }
            y += h;
        }
    }

    fn draw_shop(&mut self, i: usize, s: &Shop, (said, warn): &(String, bool), [x, y, w, h]: [f32; 4], clip: [f32; 4], quads: &mut Vec<Quad>) {
        let r = [x + 4.0, y + 3.0, w - 8.0, h - 6.0];
        let over = self.over(r) && self.mouse.1 > clip[1];
        if over {
            quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
        }
        self.hit_in(r, clip, Hit::Serve(Do::Open(i)));
        self.draw_mark(&s.url, s.on, x + 14.0, y + (h - 34.0) / 2.0, clip, quads);
        let (fixed, turns) = (s.fixed(&self.brain), s.turns(&self.brain));
        let first = s.has.first().and_then(|i| self.brain.models.get(*i)).cloned();
        let mut right = x + w - 14.0;
        if turns {
            self.switch(right, y + (h - 20.0) / 2.0, s.on, Hit::Serve(Do::Turn(i)), clip, quads);
        }
        right -= 48.0;
        let by = y + (h - 28.0) / 2.0;
        // 鼠标放上去才有的：键盘在走就都摆出来，读屏软件那边没画也能按
        let mut buttons = vec![("设置", look::FILL3, Hit::Serve(Do::Open(i)))];
        if !fixed {
            buttons.push(("删掉", look::FILL3, Hit::Serve(Do::Drop(i))));
        }
        if !over && self.ring.is_none() {
            if self.heard() {
                self.unseen(right, by, &buttons, clip);
            }
            buttons.clear();
        }
        // 要登录才看得到还剩多少的
        if let Some(m) = first {
            if self.aide.usage.signing(&m) {
                buttons.push(("不等了", look::FILL3, Hit::LeaveConsole));
            } else if let Some(label) = self.aide.usage.sign_in(&m) {
                buttons.push((label, look::FILL3, Hit::Console(s.has[0])));
            }
        }
        if !buttons.is_empty() {
            right = self.buttons(right, by, &buttons, clip, quads);
        }
        let x = x + 60.0;
        let room = right - x - 12.0;
        let lw = self.words(&s.name, 14.0, false, x, y + 7.0, room, clip, if s.on { look::INK } else { look::DIM });
        let default = s.has.iter().map(|i| &self.brain.models[*i]).find(|m| m.id == self.brain.default_model).map(|m| format!("默认 {}", m.title));
        if let Some(default) = default.as_ref().filter(|_| room - lw > 60.0) {
            self.words(default, 11.5, false, x + lw + 10.0, y + 9.0, room - lw - 10.0, clip, look::ACCENT);
        }
        let mut dx = x;
        let lacks = !s.key && !fixed && !local(&s.url);
        if lacks {
            dx += self.words("没有密钥 · ", 11.5, false, x, y + 29.0, room, clip, look::AMBER);
        }
        let names: Vec<&str> = if s.on { s.has.iter().map(|i| self.brain.models[*i].title.as_str()).collect() } else { s.models.iter().map(String::as_str).collect() };
        let more = if names.len() > MOST { "…" } else { "" };
        let list = if names.len() == 1 { names[0].to_string() } else { format!("{} 个模型：{}{more}", names.len(), names[..names.len().min(MOST)].join("、")) };
        self.words(&list, 11.5, false, dx, y + 29.0, room - (dx - x), clip, look::FAINT);
        self.words(said, 11.5, false, x, y + 46.0, room, clip, if *warn { look::AMBER } else { look::SOFT });
        // 念的时候不带标记上的字
        let all = [Some(s.name.as_str()), default.as_deref(), lacks.then_some("没有密钥"), Some(&list), Some(said)];
        self.name(&all.into_iter().flatten().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("，"), crate::bones::clip_rect(r, clip), None);
    }

    pub fn draw_service(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        // 借出来画，画完放回去
        let Some(Page { kind: Kind::Service(form), fields, .. }) = self.page.as_mut() else { return };
        let (form, url, typed) = (std::mem::take(&mut **form), fields[0].text.trim().to_string(), fields[2].text.trim().to_string());
        self.draw_form(&form, &url, &typed, area, quads);
        if let Some(Page { kind: Kind::Service(back), .. }) = self.page.as_mut() {
            **back = form;
        }
    }

    fn draw_form(&mut self, form: &Form, url: &str, typed: &str, area: [f32; 4], quads: &mut Vec<Quad>) {
        let title = form.from.as_ref().map_or("接一家服务", |s| s.name.as_str());
        let note = if form.fixed { "在大脑那台机器上跑，装、删在「本地能力」那页" } else { "OpenAI、Claude 这两种接口的都行；密钥只存在大脑那台机器上" };
        let (x, w, mut y) = self.draw_head(area, 640.0, title, note, quads);
        if form.from.is_none() && form.rows.is_empty() {
            if let Some(ready) = self.ready_models() {
                let r = [x, y, w, 44.0];
                quads.push(Quad::fill(r, look::FILL2, 10.0, NO_CLIP));
                let right = self.buttons(x + w - 8.0, y + 8.0, &[("搬过来", look::TINT, Hit::Bring)], NO_CLIP, quads);
                self.words(&ready, 13.0, false, x + 14.0, y + 13.0, right - x - 24.0, NO_CLIP, look::INK);
                y += 58.0;
            }
            let mut hx = x;
            for (i, s) in SERVICES.iter().enumerate() {
                let bw = self.text.label(s.0, 13.0, false, None).1 + 22.0;
                if hx + bw > x + w {
                    (hx, y) = (x, y + 34.0);
                }
                let same = s.1 == url;
                let r = self.button(hx, y, s.0, if same { look::TINT } else { look::FILL1 }, if same { look::INK } else { look::SOFT }, Hit::Preset(i), quads);
                self.picked(r, same);
                hx += bw + 6.0;
            }
            y += 44.0;
        }
        if !form.fixed {
            let label_w = 76.0;
            let key = if form.from.as_ref().is_some_and(|s| s.key) { "存着一把，不换就空着" } else { "那台机器上存过的、本机的服务可以空着" };
            // 认得是哪家：给去它那边拿密钥的地址
            let get = SERVICES.iter().position(|s| usage::host(s.1) == usage::host(url));
            for (i, (label, hint)) in [("接口地址", "https://…/v1"), ("密钥", key), ("模型", "找一个；没列出来的打全名字回车")].into_iter().enumerate() {
                self.words(label, 13.0, false, x, y + 9.0, label_w, NO_CLIP, look::SOFT);
                let mut right = x + w;
                match (i, get) {
                    (1, Some(n)) => right = self.buttons(right, y + 4.0, &[("去拿密钥", look::FILL2, Hit::KeyPage(n))], NO_CLIP, quads) - 2.0,
                    (2, _) => right = self.buttons(right, y + 4.0, &[("有哪些", look::FILL2, Hit::Serve(Do::Ask))], NO_CLIP, quads) - 2.0,
                    _ => {}
                }
                self.draw_field(i, [x + label_w, y, right - x - label_w, 36.0], hint, NO_CLIP, quads);
                y += 44.0;
            }
        }
        let shown = form.shown(if form.fixed { "" } else { typed });
        if !form.fixed {
            // 都勾上、都不勾，勾了几个
            let ticked = shown.iter().filter(|i| form.on.contains(&form.rows[**i])).count();
            if !shown.is_empty() {
                let r = [x + 4.0, y - 2.0, 160.0, 26.0];
                self.tick(x + 10.0, y + 2.0, ticked == shown.len(), ticked > 0, NO_CLIP, quads);
                self.name("都勾上", r, Some(ticked == shown.len()));
                self.hit_in(r, NO_CLIP, Hit::Serve(Do::All));
            }
            let mut say = format!("勾了 {} 个", form.on.len());
            if self.brain.waiting && self.brain.offered.is_empty() {
                say = "正在问有哪些模型…".into();
            } else if form.rows.is_empty() {
                say = "填好地址和密钥，这里列出它有哪些模型".into();
            } else if self.brain.offered.is_empty() && self.brain.page_error.is_empty() {
                say.push_str("，它还没报有哪些");
            }
            self.words(&say, 12.5, false, x + if shown.is_empty() { 10.0 } else { 42.0 }, y + 3.0, w - 60.0, NO_CLIP, look::DIM);
            y += 28.0;
        }
        let add = !form.fixed && !typed.is_empty() && !form.rows.iter().any(|name| name.eq_ignore_ascii_case(typed));
        let total = (shown.len() + usize::from(add)) as f32 * LINE;
        let bottom = crate::settings::foot(area, y, total, 62.0);
        let clip = [area[0], y, area[0] + area[2], bottom.max(y)];
        let mut ry = y - self.scrolled(y, bottom, total);
        for i in shown {
            if ry + LINE > y && ry < bottom {
                self.draw_pick(form, i, [x, ry, w, LINE], clip, quads);
            }
            ry += LINE;
        }
        if add {
            let r = [x, ry + 1.0, w, LINE - 2.0];
            if self.over(r) {
                quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
            }
            self.text.push(Src::Icon(Icon::Plus, 14), x + 12.0, ry + 10.0, clip, look::DIM);
            self.words(&format!("加上「{typed}」"), 13.5, false, x + 42.0, ry + 7.0, w - 60.0, clip, look::SOFT);
            self.hit_in(r, clip, Hit::Serve(Do::Add));
        }
        quads.push(Quad::new(x, bottom + 6.0, w, 1.0, rgba(look::FILL3, 1.0), 0.0, NO_CLIP));
        let by = bottom + 18.0;
        if form.fixed {
            self.button(x, by, "好", look::TINT, look::INK, Hit::BackToList, quads);
            return;
        }
        let r = self.button(x, by, "保存", look::TINT, look::INK, Hit::Serve(Do::Save), quads);
        // 一个都没有时一打开就是这张表：本地模型在「能力」那页
        let (back, hit) = if self.brain.models.is_empty() { ("用本地模型", Hit::Settings(crate::settings::Tab::Powers)) } else { ("取消", Hit::BackToList) };
        let r = self.button(r[0] + r[2] + 8.0, by, back, look::FILL2, look::SOFT, hit, quads);
        // 出的错写在按钮右边，最多两行
        let ex = r[0] + r[2] + 14.0;
        let lines = wrap(&self.brain.page_error.clone(), 12.0, x + w - ex);
        let ey = by + if lines.len() > 1 { -3.0 } else { 6.0 };
        for (i, line) in lines.iter().take(2).enumerate() {
            self.words(line, 12.0, false, ex, ey + i as f32 * 17.0, x + w - ex, NO_CLIP, look::RED);
        }
    }

    /// 能勾的一个模型：接着的写装多长、会什么，鼠标放上去能设成默认、改选项
    fn draw_pick(&mut self, form: &Form, i: usize, [x, y, w, h]: [f32; 4], clip: [f32; 4], quads: &mut Vec<Quad>) {
        let name = &form.rows[i];
        let on = form.on.contains(name);
        let r = [x, y + 1.0, w, h - 2.0];
        let over = self.over(r) && self.mouse.1 > clip[1] && self.mouse.1 < clip[3];
        if over {
            quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
        }
        let mine = form.from.as_ref().and_then(|s| s.has.iter().copied().find(|i| self.brain.models.get(*i).is_some_and(|m| m.name == *name)));
        let known = mine.map(|i| (i, self.brain.models[i].clone()));
        let left = if form.fixed { 14.0 } else { 42.0 };
        if !form.fixed {
            self.tick(x + 10.0, y + 8.0, true, on, clip, quads);
            self.name("", crate::bones::clip_rect(r, clip), Some(on));
            self.hit_in(r, clip, Hit::Serve(Do::Tick(i)));
        }
        let Some((i, m)) = known else {
            self.words(name, 13.5, false, x + left, y + 7.0, w - left - 14.0, clip, if on { look::INK } else { look::SOFT });
            return;
        };
        let default = m.id == self.brain.default_model;
        let mut buttons = Vec::new();
        if !default {
            buttons.push(("设为默认", look::FILL3, Hit::DefaultModel(i)));
        }
        // Claude Code 的活是它自己的智能体干的，不会换到它
        let picked = self.brain.staff.as_deref() == Some("auto");
        let swaps = (self.brain.fallback == "switch" || picked) && self.brain.models.len() > 1 && m.url != crate::usage::CLAUDE_CODE;
        if swaps {
            buttons.push((if m.auto { "别自动用" } else { "可以自动用" }, look::FILL3, Hit::Auto(i)));
        }
        if !m.fixed {
            buttons.push(("选项", look::FILL3, Hit::EditModel(i)));
        }
        let mut right = x + w - 10.0;
        if over || self.ring.is_some() {
            right = self.buttons(right, y + 3.0, &buttons, clip, quads);
        } else {
            if self.heard() {
                self.unseen(right, y + 3.0, &buttons, clip);
            }
            // 按活挑的时候：它算哪一档
            let tier = Some(tier(&m)).filter(|_| picked && swaps).unwrap_or("");
            let shy = if swaps && !m.auto { "不自动用" } else { "" };
            let about = [tier, &menus::about(&m), shy].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            right = self.text_right(&about, right, y + 8.0, clip, look::FAINT);
        }
        let room = right - x - left - 12.0;
        let lw = self.words(&m.title, 13.5, false, x + left, y + 7.0, room, clip, if on || form.fixed { look::INK } else { look::DIM });
        let mut tx = x + left + lw + 10.0;
        if default {
            tx += self.words("默认", 11.5, false, tx, y + 9.0, 40.0, clip, look::ACCENT) + 8.0;
        }
        if m.title != m.name && room - (tx - x - left) > 40.0 {
            self.words(&m.name, 11.5, false, tx, y + 9.0, room - (tx - x - left), clip, look::FAINT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(from: Option<&[&str]>) -> Form {
        let from = from.map(|has| Shop { models: has.iter().map(|m| m.to_string()).collect(), ..Default::default() });
        Form { on: from.as_ref().map_or(Vec::new(), |s: &Shop| s.models.clone()), from, ..Default::default() }
    }

    fn names(all: &[&str]) -> Vec<String> {
        all.iter().map(|m| m.to_string()).collect()
    }

    #[test]
    fn lines_up_what_is_there_and_what_it_offers() {
        // 接着的在前；它报的里已经有的不再列
        let mut f = form(Some(&["glm-5.4", "glm-5.2"]));
        f.line_up(&names(&["glm-5.2", "glm-5.4", "glm-6"]));
        assert_eq!((f.rows.clone(), f.on.clone()), (names(&["glm-5.4", "glm-5.2", "glm-6"]), names(&["glm-5.4", "glm-5.2"])));
        // 新接的：不多就都勾上，只替它勾一回
        let mut f = form(None);
        f.line_up(&names(&["a", "b"]));
        assert_eq!(f.on, names(&["a", "b"]));
        f.turn("a");
        f.line_up(&names(&["a", "b"]));
        assert_eq!((f.on.clone(), f.rows.clone()), (names(&["b"]), names(&["a", "b"])));
        // 多的不替它挑；已经打了名字的也不动
        let many: Vec<String> = (0..FEW + 1).map(|i| format!("m{i}")).collect();
        let mut f = form(None);
        f.line_up(&many);
        assert!(f.on.is_empty() && f.rows.len() == FEW + 1);
        let mut f = form(None);
        f.on = names(&["mine"]);
        f.line_up(&names(&["a", "b"]));
        assert_eq!((f.on.clone(), f.rows.clone()), (names(&["mine"]), names(&["mine", "a", "b"])));
    }

    #[test]
    fn enter_ticks_or_adds() {
        let mut f = form(Some(&["glm-5.4"]));
        f.line_up(&names(&["glm-5.4-air", "glm-5", "qwen4"]));
        assert_eq!(f.shown("GLM"), [0, 1, 2]);
        f.enter("GLM-5"); // 正好是它，不是头一个
        f.enter("qw");
        f.enter("glm-5.4"); // 勾着的还勾着
        f.enter("别的");
        f.line_up(&[]);
        assert_eq!(f.on, names(&["glm-5.4", "glm-5", "qwen4", "别的"]));
    }

    #[test]
    fn marks_are_readable() {
        assert_eq!(usage::mark("https://open.bigmodel.cn/api/paas/v4"), ("GLM".into(), Some(0x2F6BFF)));
        assert_eq!(usage::mark("https://api.example.com/v1"), ("EX".into(), None));
        assert_eq!(usage::mark("http://127.0.0.1:11434/v1").0, "Ollama");
        assert_eq!(usage::mark("http://10.0.0.7:8000/v1"), ("7".into(), None));
        assert_eq!(usage::mark("power://claudecode").0, "Claude");
        assert_eq!((on_color(0xFFD21E), on_color(0x2932E1)), (0x222222, 0xFFFFFF));
        assert!(local("http://localhost:11434/v1") && !local("https://api.x.com/v1"));
    }
}
