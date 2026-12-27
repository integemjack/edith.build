//! 从按钮往上弹的菜单：加号、选模型、思考，还有上下文用了多少。
//! 侧边栏左下角也有一个：换机器（machines.rs）。
//! 接了几家服务时，选模型的先列各家（还剩多少、正用着的打勾），停上去在旁边展开它的模型（同 Friday）；只有一家就直接列模型。

use std::time::{Duration, Instant};

use crate::brain::{self, Model, Pref};
use crate::gfx::{NO_CLIP, Quad, rgba, rim};
use crate::icon::Icon;
use crate::machines::{self, After, Do};
use crate::places::{Place, titles};
use crate::text::Src;
use crate::{Choice, HEAD, HEADER_H, Hit, State, UserEvent, inside, look, usage};

/// 往旁边那块移的时候擦过别家，先不换；停下这么久才算要看这家
const AIM: Duration = Duration::from_millis(250);
/// 有额度进度条的至少这么宽
const SIDE_W: f32 = 268.0;
/// 上下文那张多宽
const CONTEXT_W: f32 = 300.0;

pub struct Menu {
    pub pref: Pref,
    /// 从哪个按钮弹出来的
    from: [f32; 4],
    /// 菜单自己，和往旁边一块一块展开的（一家服务的模型、它的更多版本）
    panes: Vec<Pane>,
    /// 滚过：画完看鼠标底下是哪项
    rolled: bool,
    /// 鼠标上次在哪；擦过别的行时，哪块的哪行、从什么时候起
    last: (f32, f32),
    aim: Option<(usize, usize, Instant)>,
}

impl Menu {
    /// 是不是从这个按钮弹出来的
    pub fn is_from(&self, pref: Pref, r: [f32; 4]) -> bool {
        self.pref == pref && self.from[..2] == r[..2]
    }

    /// 不挨着输入框的：画在最上面，窗口里哪都放得下
    pub fn roams(&self) -> bool {
        matches!(self.pref, Pref::Machine | Pref::Dir | Pref::Here)
    }

    /// 走在哪一块里：最靠外的、走到了某一行的
    fn at(&self) -> usize {
        self.panes.iter().rposition(|p| p.sel.is_some()).unwrap_or(0)
    }
}

/// 一块
#[derive(Default)]
struct Pane {
    /// 键盘、鼠标走到第几行了；刚展开还没走进去的没有
    sel: Option<usize>,
    scroll: f32,
    /// 上一帧露着多高
    shown: f32,
    rect: [f32; 4],
    /// 上面额度那块多高
    top: f32,
}

/// 菜单里的一行：choices 里的第几项；一家服务（叫什么、有哪几项）；它的其他版本；登录它的控制台（照第几项的问）；更新以后还能选的；
/// 这段会话里不再问的、其中第几条
#[derive(Debug, PartialEq, Clone)]
enum Row {
    One(usize),
    Shop(String, Vec<usize>),
    More(Vec<usize>),
    Login(usize),
    Later(String),
    Allowed,
    Unsay(usize),
}

impl Row {
    fn has(&self, i: usize) -> bool {
        match self {
            Row::One(one) => *one == i,
            Row::Shop(_, has) | Row::More(has) => has.contains(&i),
            _ => false,
        }
    }
}

/// 画出来的一行
#[derive(Default)]
struct Line {
    label: String,
    detail: String,
    warn: bool,
    icon: Option<(Icon, u32)>,
    /// 选着的（读屏软件念）
    on: bool,
    fresh: bool,
    head: bool,
    /// 走到了
    lit: bool,
    /// 没有的是一句话，点不了
    hit: Option<Hit>,
    /// 走到时后面的 ×：从列表里去掉
    drop: Option<Hit>,
}

/// 小标题多高；没有字的是一道线
fn head_h(label: &str) -> f32 {
    if label.is_empty() { 9.0 } else { 26.0 }
}

impl Line {
    fn tall(&self) -> f32 {
        if self.head { head_h(&self.label) } else if self.detail.is_empty() { 30.0 } else { 46.0 }
    }

    /// 还能往旁边展开
    fn more(&self) -> bool {
        matches!(self.hit, Some(Hit::Shop(..)))
    }

    /// 点了就从这儿没了
    fn leaves(&self) -> bool {
        matches!(self.hit, Some(Hit::Unsay(_)))
    }
}

/// 一个模型的说明：装多长、看不看得了图、能不能想；Claude Code 的写它自己的那句（同 Friday）
pub fn about(m: &Model) -> String {
    if !m.about.is_empty() {
        return m.about.clone();
    }
    if m.url == usage::CLAUDE_CODE {
        return if m.name == "default" { "Claude Code 里设的模型".into() } else { m.name.clone() };
    }
    let long = m.tune["contextTokens"].as_u64().filter(|n| *n > 0).or(m.tune["context"].as_u64());
    let mut all: Vec<String> = long.map(|n| format!("{} 上下文", brain::tokens(n))).into_iter().collect();
    // 没试过的先当能看用，这里不说
    all.extend((m.vision && m.tune["known"] == true).then(|| "能看图".into()));
    all.extend((m.levels.len() > 1).then(|| "能思考".into()));
    all.join(" · ")
}

/// 按服务分开：头一次出现的排前面；同名的（两把密钥）后面写第几个
pub fn shops(models: &[(usize, &Model)]) -> Vec<(String, Vec<usize>)> {
    let mut all: Vec<(&Model, Vec<usize>)> = Vec::new();
    for (i, m) in models {
        match all.iter_mut().find(|(first, _)| usage::same_shop(first, m)) {
            Some((_, has)) => has.push(*i),
            None => all.push((m, vec![*i])),
        }
    }
    let names = numbered(all.iter().map(|(m, _)| usage::shop(&m.url)).collect());
    names.into_iter().zip(all).map(|(name, (_, has))| (name, has)).collect()
}

/// 一家的模型怎么排：「默认」在最前面，其他版本收进「更多版本」，最下面是更新以后还能选的
fn sorted(has: &[(usize, &Model)]) -> Vec<Row> {
    let (more, mut main): (Vec<_>, Vec<_>) = has.iter().partition(|(_, m)| m.older);
    if main.is_empty() {
        return more.iter().map(|(i, _)| Row::One(*i)).collect();
    }
    main.sort_by_key(|(_, m)| m.name != "default");
    let mut rows: Vec<Row> = main.iter().map(|(i, _)| Row::One(*i)).collect();
    if !more.is_empty() {
        rows.push(Row::More(more.iter().map(|(i, _)| *i).collect()));
    }
    let later: Vec<&str> = has.iter().flat_map(|(_, m)| &m.later).map(String::as_str).collect();
    if !later.is_empty() {
        rows.push(Row::Later(later.join("、")));
    }
    rows
}

/// 同名的后面写第几个
pub fn numbered(names: Vec<String>) -> Vec<String> {
    let count = |i: usize| names[..=i].iter().filter(|n| **n == names[i]).count();
    (0..names.len()).map(|i| if count(i) > 1 { format!("{} {}", names[i], count(i)) } else { names[i].clone() }).collect()
}

fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

/// 从 a 移到 b，是不是正往 r 那边去（在 a 和 r 靠近的那条边围成的三角里）
fn heading(a: (f32, f32), b: (f32, f32), r: [f32; 4]) -> bool {
    let edge = if r[0] >= a.0 { r[0] } else { r[0] + r[2] };
    let (went, whole) = (b.0 - a.0, edge - a.0);
    if went * whole <= 0.0 {
        return false;
    }
    let part = went / whole;
    let (top, bottom) = (a.1 + (r[1] - a.1) * part, a.1 + (r[1] + r[3] - a.1) * part);
    (top - 2.0..=bottom + 2.0).contains(&b.1)
}

impl State {
    fn model_at<'a>(&'a self, list: &[Choice], i: usize) -> Option<&'a Model> {
        self.brain.models.iter().find(|m| list.get(i).is_some_and(|c| c.0 == m.id))
    }

    /// 这一家的头一个模型（问额度拿它问）
    fn shop_lead(&self, list: &[Choice], has: &[usize]) -> &Model {
        has.iter().find_map(|i| self.model_at(list, *i)).unwrap()
    }

    /// 接的模型都是一家的
    pub fn one_shop(&self) -> bool {
        shops(&self.brain.models.iter().enumerate().collect::<Vec<_>>()).len() < 2
    }

    /// 菜单自己那一块有哪些行
    fn menu_rows(&self, pref: Pref, list: &[Choice]) -> Vec<Row> {
        let of = |i: usize| self.model_at(list, i).filter(|_| matches!(pref, Pref::Engine | Pref::For(_)));
        let models: Vec<(usize, &Model)> = (0..list.len()).filter_map(|i| Some((i, of(i)?))).collect();
        let mut all = shops(&models);
        let alone = all.len() < 2;
        let mut rows = Vec::new();
        for i in 0..list.len() {
            if of(i).is_none() {
                rows.push(Row::One(i));
                // 权限那几项下面
                if pref == Pref::Plus && i == crate::MODES.len() + 1 && self.brain.allowed().next().is_some() {
                    rows.push(Row::Allowed);
                }
            } else if let Some(at) = all.iter().position(|s| s.1[0] == i) {
                let (name, has) = all.remove(at);
                // 自己架的，就一个模型：写模型名比写地址明白
                let own = has.len() == 1 && of(i).is_some_and(|m| usage::shop(&m.url).contains(['.', ':']));
                match alone {
                    true => rows.extend(self.kin_of(list, &has)),
                    false => rows.push(if own { Row::One(i) } else { Row::Shop(name, has) }),
                }
            }
        }
        rows
    }

    fn kin_of(&self, list: &[Choice], has: &[usize]) -> Vec<Row> {
        sorted(&has.iter().filter_map(|i| Some((*i, self.model_at(list, *i)?))).collect::<Vec<_>>())
    }

    /// 往旁边展开的那块有哪些行；展不开的是空的
    fn kids(&self, list: &[Choice], row: &Row) -> Vec<Row> {
        match row {
            Row::Shop(_, has) => {
                let mut rows = self.kin_of(list, has);
                // 要登录控制台才查得到额度的
                let lead = self.shop_lead(list, has);
                if self.aide.usage.sign_in(lead).is_some() && !self.aide.usage.signing(lead) {
                    rows.push(Row::Login(has[0]));
                }
                rows
            }
            Row::More(has) => has.iter().map(|i| Row::One(*i)).collect(),
            Row::Allowed => (0..self.brain.allowed().count()).map(Row::Unsay).collect(),
            _ => Vec::new(),
        }
    }

    /// 现在展开着的每一块各有哪些行：开着时模型表变了，展不开的那块就没了
    fn menu_panes(&self, list: &[Choice]) -> Vec<Vec<Row>> {
        let Some(m) = &self.menu else { return Vec::new() };
        let mut all = vec![self.menu_rows(m.pref, list)];
        for p in &m.panes[..m.panes.len() - 1] {
            let kids = p.sel.and_then(|n| all.last().unwrap().get(n)).map_or(Vec::new(), |row| self.kids(list, row));
            if kids.is_empty() {
                break;
            }
            all.push(kids);
        }
        all
    }

    /// 第 deep 块的第 n 行画成什么样；lit：走到了
    fn row_line(&self, pref: Pref, list: &[Choice], now: usize, (deep, n): (usize, usize), row: &Row, lit: bool) -> Line {
        let on = row.has(now);
        let icon = on.then_some((Icon::Check, look::ACCENT));
        let fresh = |has: &[usize]| has.iter().any(|i| self.model_at(list, *i).is_some_and(|m| m.fresh));
        match row {
            Row::One(i) => {
                let mut line = self.menu_line(pref, list, now, *i, lit);
                // 在它那块里，不用每行再写一遍是哪家的
                if deep > 0 && let Some((shop, name)) = line.label.split_once(" · ")
                    && self.model_at(list, *i).is_some_and(|m| m.url == usage::CLAUDE_CODE && usage::shop(&m.url) == shop)
                {
                    line.label = name.to_string();
                }
                line
            }
            Row::Shop(name, has) => {
                let (detail, warn) = self.aide.usage.says(self.shop_lead(list, has));
                Line { label: name.clone(), detail, warn, icon, on, fresh: fresh(has), lit, hit: Some(Hit::Shop(deep, n)), ..Line::default() }
            }
            Row::More(has) => Line { label: "更多版本".into(), icon, on, fresh: fresh(has), lit, hit: Some(Hit::Shop(deep, n)), ..Line::default() },
            Row::Login(i) => {
                let label = self.model_at(list, *i).and_then(|m| self.aide.usage.sign_in(m)).unwrap_or_default();
                Line { label: label.into(), lit, hit: Some(Hit::ShopLogin(*i)), ..Line::default() }
            }
            Row::Allowed => Line { label: format!("不再问的 {} 项", self.brain.allowed().count()), lit, hit: Some(Hit::Shop(deep, n)), ..Line::default() },
            Row::Unsay(i) => Line { label: self.brain.allowed().nth(*i).unwrap_or("").replace('\n', " "), icon: Some((Icon::Check, look::ACCENT)), lit, hit: Some(Hit::Unsay(*i)), ..Line::default() },
            Row::Later(names) => Line { label: "更新 Claude Code 后还能选".into(), detail: names.clone(), ..Line::default() },
        }
    }

    /// 一项画成什么样
    fn menu_line(&self, pref: Pref, list: &[Choice], now: usize, i: usize, lit: bool) -> Line {
        let (value, label, detail) = &list[i];
        if value == HEAD {
            return Line { label: label.clone(), head: true, ..Line::default() };
        }
        let on = self.ticked(pref, i, now);
        let icon = match pref {
            Pref::Plus if i == 0 => Some((Icon::Clip, look::SOFT)),
            _ if on => Some((Icon::Check, look::ACCENT)),
            Pref::Machine => Some((State::machine_icon(value), look::SOFT)),
            Pref::Here => Some((crate::here::sign(value), look::SOFT)),
            Pref::Dir => Some((if value == machines::ADD { Icon::Plus } else { Icon::Folder }, look::SOFT)),
            _ => None,
        };
        let drop = self.dropping(pref, value, on);
        let warn = pref == Pref::Dir && self.gone.contains(value);
        let model = self.model_at(list, i).filter(|_| matches!(pref, Pref::Engine | Pref::For(_)));
        let detail = model.map_or(detail.clone(), about);
        let label = if warn { format!("{label}（已不在）") } else { label.clone() };
        Line { label, detail, warn, icon, on, fresh: model.is_some_and(|m| m.fresh), lit, hit: Some(Hit::Pick(i)), drop, ..Line::default() }
    }

    /// 这项能去掉的：按它右边的「×」是哪个
    fn dropping(&self, pref: Pref, value: &str, on: bool) -> Option<Hit> {
        match pref {
            Pref::Machine => machines::all().iter().position(|m| m.host == value).map(|n| Hit::Machine(Do::Drop(n))),
            Pref::Dir if !on => self.places.recent.iter().position(|p| p.dir == value && p.host.as_deref().unwrap_or("") == self.host()).map(Hit::Forget),
            Pref::Here => self.brain.dirs().and_then(|all| all.iter().position(|dir| dir == value)).map(Hit::DropDir),
            _ => None,
        }
    }

    /// 键盘按删除：去掉走到的那项
    pub fn menu_drop(&mut self) -> After {
        let Some((pref, Some(Hit::Pick(i)))) = self.menu.as_ref().map(|m| (m.pref, self.menu_at())) else { return After::Nothing };
        let (list, now) = self.choices(pref);
        match self.dropping(pref, &list[i].0, self.ticked(pref, i, now)) {
            Some(hit) => self.press_menu(Some(hit)),
            None => After::Nothing,
        }
    }

    pub fn open_menu(&mut self, pref: Pref, from: [f32; 4]) {
        let (list, now) = self.choices(pref);
        let sel = self.menu_rows(pref, &list).iter().position(|r| r.has(now));
        let pane = Pane { sel: Some(sel.unwrap_or(0)), ..Pane::default() };
        self.menu = Some(Menu { pref, from, panes: vec![pane], rolled: false, last: self.mouse, aim: None });
        if pref == Pref::Dir && self.host().is_empty() {
            self.look_gone();
        }
        if matches!(pref, Pref::Engine | Pref::For(_)) {
            self.look_for_new();
        }
        self.menu_go(0);
    }

    /// 哪几个目录不在了：盘可能慢，另开一个线程看
    fn look_gone(&self) {
        let dirs: Vec<String> = self.places.recent.iter().filter(|p| p.host.is_none()).map(|p| p.dir.clone()).collect();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let gone = dirs.into_iter().filter(|d| !std::path::Path::new(d).is_dir()).collect();
            let _ = proxy.send_event(UserEvent::Gone(gone));
        });
    }

    /// 最近的目录：这台机器上的
    pub fn dir_choices(&self) -> (Vec<Choice>, usize) {
        let mut list = vec![(machines::ADD.to_string(), "选择目录".to_string(), String::new())];
        let here: Vec<Place> = self.places.recent.iter().filter(|p| p.host.as_deref().unwrap_or("") == self.host()).cloned().collect();
        if !here.is_empty() {
            list.push((HEAD.into(), "最近".into(), String::new()));
        }
        list.extend(here.iter().zip(titles(&here)).map(|(p, title)| (p.dir.clone(), title, p.brief(46))));
        let now = list.iter().skip(2).position(|c| self.place.as_ref().is_some_and(|p| p.dir == c.0));
        (list, now.map_or(usize::MAX, |n| n + 2))
    }

    /// 弹出换目录的菜单：从输入框下面的目录上弹；没有画它的时候从左上角弹
    pub fn open_dirs(&mut self) {
        let from = self.hits.iter().find(|h| matches!(h.1, Hit::Menu(Pref::Dir | Pref::Here))).map_or([12.0, 0.0, 0.0, HEADER_H], |h| h.0);
        self.open_menu(Pref::Dir, from);
    }

    /// 弹着的菜单（画在上面那层）
    pub fn draw_menu(&mut self, quads: &mut Vec<Quad>) {
        let Some((pref, from)) = self.menu.as_ref().map(|m| (m.pref, m.from)) else { return };
        if pref == Pref::Context {
            return self.draw_context(from, quads);
        }
        let (list, now) = self.choices(pref);
        // 开着时会话没了、换成没有这几档的模型了
        if list.is_empty() {
            return self.menu = None;
        }
        self.settle_menu(&list);
        let all = self.menu_panes(&list);
        let Some(mut m) = self.menu.take() else { return };
        m.panes.truncate(all.len());
        let at = m.at();
        let first = self.text.mark();
        for (deep, rows) in all.iter().enumerate() {
            let sel = m.panes[deep].sel;
            let lines: Vec<Line> = rows.iter().enumerate().map(|(n, row)| self.row_line(pref, &list, now, (deep, n), row, sel == Some(n))).collect();
            // 是哪家的：额度写在最上面
            let model = match deep {
                // 只有一家
                0 => rows.iter().find_map(|r| if let Row::One(i) = r { self.model_at(&list, *i) } else { None }).filter(|_| pref == Pref::Engine && self.one_shop()),
                _ => match &all[deep - 1][m.panes[deep - 1].sel.unwrap()] {
                    Row::Shop(_, has) => Some(self.shop_lead(&list, has)),
                    _ => None,
                },
            };
            let model = model.cloned();
            let top = model.as_ref().map_or(0.0, |m| self.shop_usage_h(m, SIDE_W - 28.0));
            let w = self.menu_w(&lines).max(if top > 0.0 { SIDE_W } else { 0.0 });
            let full = lines.iter().map(Line::tall).sum::<f32>() + top + 12.0;
            let r = if deep == 0 {
                // 左下角的不比那个按钮窄
                self.seat_menu(m.roams(), from, [if pref == Pref::Machine { w.max(from[2]) } else { w }, full])
            } else {
                let (over, back) = (&m.panes[deep - 1], deep > 1 && m.panes[deep - 1].rect[0] < m.panes[deep - 2].rect[0]);
                let row = over.sel.unwrap();
                let before = all[deep - 1][..row].iter().enumerate().map(|(n, r)| self.row_line(pref, &list, now, (deep - 1, n), r, false).tall()).sum::<f32>();
                self.seat_side(over.rect, over.rect[1] + over.top - over.scroll + before, [w, full], back)
            };
            // 窄的时候会盖到更前面那块上
            if m.panes[..deep].iter().any(|p| overlaps(p.rect, r)) {
                self.text.cover(first, r);
            }
            let scroll = self.draw_block(&lines, r, top, model.as_ref(), m.panes[deep].scroll, at > deep, quads);
            m.panes[deep] = Pane { sel, scroll, shown: r[3] - top - 12.0, rect: r, top };
        }
        let rolled = std::mem::take(&mut m.rolled);
        self.menu = Some(m);
        if rolled {
            self.over_menu(self.mouse.0, self.mouse.1);
            self.window.request_redraw();
        }
    }

    /// 展开的那块放哪：over 是从哪块展开的，row 是那行的上沿。右边放不下就放左边（上一块已经往左放的接着往左）；底下放不下往上挪
    fn seat_side(&self, over: [f32; 4], row: f32, [w, h]: [f32; 2], back: bool) -> [f32; 4] {
        let (whole_w, whole_h) = self.logical();
        let h = h.min(whole_h - HEADER_H - 16.0);
        let (right, left) = (over[0] + over[2] + 2.0, over[0] - w - 2.0);
        let x = if right + w + 4.0 < whole_w && !(back && left >= 6.0) { right } else { left.max(6.0) };
        [x, row.min(whole_h - h - 8.0).max(HEADER_H + 4.0), w, h]
    }

    /// 菜单放哪：输入框那排的往上弹；设置里的和按钮右边齐着、侧边栏的和左边齐着，底下放得下就往下
    fn seat_menu(&self, roams: bool, from: [f32; 4], [w, h]: [f32; 2]) -> [f32; 4] {
        let above = (from[1] - HEADER_H - 18.0).max(58.0);
        if !self.in_sheet() && !roams {
            let [left, _, wide, _] = self.chat_rect;
            let h = h.min(above);
            return [from[0].min(left + wide - w - 8.0).max(left + 8.0), from[1] - h - 6.0, w, h];
        }
        let (whole_w, whole_h) = self.logical();
        let x = if roams { from[0] } else { from[0] + from[2] - w }.min(whole_w - w - 8.0).max(8.0);
        let below = whole_h - from[1] - from[3] - 12.0;
        if h <= below || below >= above {
            return [x, from[1] + from[3] + 4.0, w, h.min(below)];
        }
        let h = h.min(above);
        [x, from[1] - h - 4.0, w, h]
    }

    /// 第一级里第 n 行多高
    fn menu_w(&mut self, lines: &[Line]) -> f32 {
        let wide = lines.iter().fold(120.0f32, |w, l| w.max(self.text.label(&l.label, 13.5, false, None).1).max(self.text.label(&l.detail, 11.5, false, None).1));
        let side = |is: fn(&Line) -> bool, w: f32| if lines.iter().any(is) { w } else { 0.0 };
        wide.min(360.0) + 52.0 + side(|l| l.fresh, 30.0) + side(Line::more, 14.0) + side(|l| l.drop.is_some() || l.leaves(), 26.0)
    }

    /// 画一块菜单：上面 top 高是额度（model 是哪家的），下面一行一项。dim：走到的那行淡一点（正走在旁边那块里）。返回滚到哪了
    #[allow(clippy::too_many_arguments)]
    fn draw_block(&mut self, lines: &[Line], r: [f32; 4], top: f32, model: Option<&Model>, scroll: f32, dim: bool, quads: &mut Vec<Quad>) -> f32 {
        let [x, y, w, h] = r;
        quads.push(rim(r, self.scale(), 10.0, NO_CLIP));
        quads.push(Quad::fill(r, look::FILL1, 10.0, NO_CLIP));
        // 盖着的下面那些点不着
        self.hits.push((r, Hit::Sheet));
        if let Some(m) = model.filter(|_| top > 0.0) {
            self.draw_shop_usage(m, [x + 14.0, y + 10.0, w - 28.0], quads);
        }
        let clip = [x, y + 6.0 + top, x + w, y + h - 6.0];
        let full: f32 = lines.iter().map(Line::tall).sum();
        let scroll = scroll.clamp(0.0, (full - (clip[3] - clip[1])).max(0.0));
        let mut next = clip[1] - scroll;
        for l in lines {
            let (ry, row) = (next, l.tall());
            next += row;
            if ry + row <= clip[1] || ry >= clip[3] {
                continue;
            }
            if l.head && l.label.is_empty() {
                quads.push(Quad::fill([x + 12.0, ry + 4.0, w - 24.0, 1.0], look::FILL3, 0.0, clip));
                continue;
            }
            if l.head {
                let (k, _, lh) = self.text.label(&l.label, 11.5, true, None);
                self.text.push(Src::Label(k), x + 14.0, ry + row - lh - 3.0, clip, look::DIM);
                continue;
            }
            let r = [x + 6.0, ry, w - 12.0, row];
            // 走到的那行：强调色的底，字反过来
            let lit = l.lit && !dim;
            if l.lit {
                quads.push(Quad::fill(r, if dim { look::FILL3 } else { look::ACCENT }, 6.0, clip));
            }
            let ink = |color| if lit { look::BG } else { color };
            // 没有说明的写在中间
            let tall = if l.detail.is_empty() { row } else { 30.0 };
            if let Some((icon, color)) = l.icon {
                self.text.push(Src::Icon(icon, 14), x + 14.0, ry + (tall - 14.0) / 2.0, clip, ink(color));
            }
            let end = if l.more() { 14.0 } else if l.drop.is_some() || l.leaves() { 26.0 } else { 0.0 };
            let (k, lw, lh) = self.text.label(&l.label, 13.5, false, Some(w - 48.0 - end - if l.fresh { 30.0 } else { 0.0 }));
            self.text.push(Src::Label(k), x + 34.0, ry + (tall - lh) / 2.0, clip, ink(if l.hit.is_some() { look::INK } else { look::DIM }));
            if l.fresh {
                self.draw_new([x + 40.0 + lw, ry + tall / 2.0], clip, quads);
            }
            if !l.detail.is_empty() {
                let (k, _, _) = self.text.label(&l.detail, 11.5, false, Some(w - 48.0 - end));
                self.text.push(Src::Label(k), x + 34.0, ry + 25.0, clip, ink(if l.warn { look::AMBER } else { look::DIM }));
            }
            if l.more() {
                self.text.push(Src::Icon(Icon::Right, 12), x + w - 22.0, ry + (row - 12.0) / 2.0, clip, ink(look::DIM));
            }
            if let Some(hit) = l.hit {
                self.picked(r, l.on);
                self.hit_in(r, clip, hit);
                if l.leaves() {
                    let what = format!("收回，以后再问你：{}", l.label);
                    self.explain(&what, r, clip);
                    if l.lit {
                        self.text.push(Src::Icon(Icon::Close, 12), x + w - 27.0, ry + (row - 12.0) / 2.0, clip, ink(look::DIM));
                    }
                }
            }
            // 走到了才露出来；读屏的一直够得着
            if let Some(hit) = l.drop.filter(|_| l.lit || self.heard()) {
                let r = [x + w - 32.0, ry + (row - 22.0) / 2.0, 22.0, 22.0];
                if l.lit {
                    self.text.push(Src::Icon(Icon::Close, 12), r[0] + 5.0, r[1] + 5.0, clip, look::BG);
                }
                let what = match hit {
                    Hit::Forget(_) => "从最近里去掉",
                    Hit::DropDir(_) => "这段会话不再用它，里面的东西不动",
                    _ => "从列表移除；那台上的 EDITH 和会话都还在",
                };
                self.name(&format!("去掉 {}", l.label), r, None);
                self.hint(what, r, clip);
                self.hit_in(r, clip, hit);
            }
        }
        scroll
    }

    /// 这块地方在打开着的菜单里
    pub fn in_menu(&self, r: [f32; 4]) -> bool {
        self.menu.as_ref().is_some_and(|m| m.panes.iter().any(|p| inside(p.rect, r[0] + r[2] / 2.0, r[1] + r[3] / 2.0)))
    }

    /// 鼠标移到（移出）菜单里的哪项上了
    pub fn over_menu(&mut self, x: f32, y: f32) {
        let hit = self.hits.iter().rev().find(|h| inside(h.0, x, y)).map(|h| h.1);
        let Some(pref) = self.menu.as_ref().map(|m| m.pref) else { return };
        let list = self.choices(pref).0;
        let all = self.menu_panes(&list);
        let m = self.menu.as_mut().unwrap();
        let before = std::mem::replace(&mut m.last, (x, y));
        let Some(deep) = m.panes.iter().take(all.len()).rposition(|p| inside(p.rect, x, y)) else { return };
        let row = match hit {
            Some(Hit::Shop(d, n)) if d == deep => Some(n),
            Some(Hit::Pick(i)) => all[deep].iter().position(|r| *r == Row::One(i)),
            Some(Hit::ShopLogin(i)) => all[deep].iter().position(|r| *r == Row::Login(i)),
            Some(Hit::Unsay(i)) => all[deep].iter().position(|r| *r == Row::Unsay(i)),
            _ => None,
        };
        let Some(row) = row else {
            // 在展开的那块的空白处：到了就算，不再惦记路过的那行
            if deep > 0 {
                m.aim = None;
            }
            return;
        };
        // 正往旁边那块去，路过别的行：先不换，停住了再说
        if m.panes[deep].sel != Some(row) && m.panes.get(deep + 1).is_some_and(|p| heading(before, (x, y), p.rect)) {
            m.aim = Some((deep, row, Instant::now()));
            return self.wake_by(Instant::now() + AIM);
        }
        self.walk_menu(deep, row, &list);
    }

    /// 停在路过的那行上了：就是它
    fn settle_menu(&mut self, list: &[Choice]) {
        if let Some((deep, row, since)) = self.menu.as_ref().and_then(|m| m.aim)
            && since.elapsed() >= AIM
        {
            self.walk_menu(deep, row, list);
        }
    }

    /// 走到第 deep 块的第几行：能展开的就在旁边展开
    fn walk_menu(&mut self, deep: usize, row: usize, list: &[Choice]) {
        let opens = self.menu_panes(list).get(deep).and_then(|rows| rows.get(row)).is_some_and(|r| !self.kids(list, r).is_empty());
        let Some(m) = self.menu.as_mut().filter(|m| deep < m.panes.len()) else { return };
        m.aim = None;
        let same = m.panes[deep].sel == Some(row);
        m.panes[deep].sel = Some(row);
        if opens && same && let Some(p) = m.panes.get_mut(deep + 1) {
            // 从那块里退出来了：还展开着
            p.sel = None;
            m.panes.truncate(deep + 2);
        } else {
            m.panes.truncate(deep + 1);
            m.panes.extend(opens.then(Pane::default));
        }
    }

    /// 点着了菜单里的；点能展开的是展开它，点别处收起来
    pub fn press_menu(&mut self, hit: Option<Hit>) -> After {
        match hit {
            Some(Hit::Pick(i)) => return self.pick(i),
            Some(Hit::Shop(deep, row)) => {
                let Some(pref) = self.menu.as_ref().map(|m| m.pref) else { return After::Nothing };
                let list = self.choices(pref).0;
                self.walk_menu(deep, row, &list);
            }
            // 去掉一个：菜单还开着
            Some(Hit::Forget(i)) => {
                self.places.forget(i);
                self.menu_go(0);
            }
            Some(Hit::DropDir(i)) => {
                self.brain.drop_dir(i);
                self.menu_go(0);
            }
            Some(Hit::Unsay(i)) => {
                self.brain.unsay(i);
                // 都收回了：那行也没了，退回上一块
                if let Some(m) = self.menu.as_mut().filter(|_| self.brain.allowed().next().is_none()) {
                    m.panes.truncate(1);
                }
                self.menu_go(0);
            }
            Some(Hit::Machine(Do::Drop(i))) => {
                let after = self.drop_machine(i);
                self.menu_go(0);
                return after;
            }
            Some(Hit::ShopLogin(i)) => {
                let Some(pref) = self.menu.take().map(|m| m.pref) else { return After::Nothing };
                let list = self.choices(pref).0;
                if let Some(m) = self.model_at(&list, i).cloned() {
                    self.sign_in_console(&m);
                }
            }
            // 点在菜单的空白处（额度那块）
            Some(Hit::Sheet) => {}
            _ => self.menu = None,
        }
        After::Nothing
    }

    pub fn wheel_menu(&mut self, dy: f32) {
        let (x, y) = self.mouse;
        let Some(m) = self.menu.as_mut() else { return };
        m.rolled = true;
        let at = m.panes.iter().rposition(|p| inside(p.rect, x, y)).unwrap_or(0);
        m.panes[at].scroll -= dy;
    }

    /// 键盘：往右、回车走进展开的那块，往左出来。走得了的回 true
    pub fn menu_into(&mut self, into: bool) -> bool {
        let Some((pref, at)) = self.menu.as_ref().map(|m| (m.pref, m.at())) else { return false };
        let (list, now) = self.choices(pref);
        if !into {
            let m = self.menu.as_mut().unwrap();
            m.panes.truncate(at + 1);
            m.panes[at].sel = m.panes[at].sel.filter(|_| at == 0);
            return at > 0;
        }
        let all = self.menu_panes(&list);
        let m = self.menu.as_ref().unwrap();
        let kids = m.panes[at].sel.and_then(|n| all.get(at)?.get(n)).map_or(Vec::new(), |row| self.kids(&list, row));
        if kids.is_empty() {
            return false;
        }
        let m = self.menu.as_mut().unwrap();
        m.panes.truncate(at + 1);
        m.panes.push(Pane { sel: Some(kids.iter().position(|r| r.has(now)).unwrap_or(0)), ..Pane::default() });
        self.menu_go(0);
        true
    }

    /// 回车：走到的那项
    pub fn menu_enter(&mut self) -> After {
        match self.menu_at().filter(|_| !self.menu_into(true)) {
            Some(hit) => self.press_menu(Some(hit)),
            None => After::Nothing,
        }
    }

    /// 走到哪项上了
    pub fn menu_at(&self) -> Option<Hit> {
        let m = self.menu.as_ref()?;
        let (list, at) = (self.choices(m.pref).0, m.at());
        let n = m.panes[at].sel?;
        match self.menu_panes(&list).get(at)?.get(n)? {
            Row::One(i) => Some(Hit::Pick(*i)),
            Row::Login(i) => Some(Hit::ShopLogin(*i)),
            Row::Shop(..) | Row::More(_) | Row::Allowed => Some(Hit::Shop(at, n)),
            Row::Unsay(i) => Some(Hit::Unsay(*i)),
            Row::Later(_) => None,
        }
    }

    /// 键盘上下走；走到的那项露出来
    pub fn menu_go(&mut self, step: isize) {
        let Some((pref, at)) = self.menu.as_ref().map(|m| (m.pref, m.at())) else { return };
        let (list, now) = self.choices(pref);
        let all = self.menu_panes(&list);
        let Some(rows) = all.get(at).filter(|rows| !rows.is_empty()) else { return };
        let tall: Vec<f32> = rows.iter().enumerate().map(|(n, row)| self.row_line(pref, &list, now, (at, n), row, false).tall()).collect();
        // 走不到的：小标题（前后总有能选的）、最下面那句话
        let past = |n: usize| match &rows[n] {
            Row::One(i) => list[*i].0 == HEAD,
            Row::Later(_) => true,
            _ => false,
        };
        let m = self.menu.as_mut().unwrap();
        m.panes.truncate(at + 1);
        let p = &mut m.panes[at];
        let was = p.sel.unwrap_or(0).min(rows.len() - 1);
        let mut n = was.saturating_add_signed(step).min(rows.len() - 1);
        while past(n) {
            let next = n.saturating_add_signed(step.signum()).min(rows.len() - 1);
            if next == n {
                n = was;
                break;
            }
            n = next;
        }
        p.sel = Some(n);
        let top: f32 = tall[..n].iter().sum();
        // 刚展开还没画过：放到它，画的时候再收到边上
        p.scroll = if p.shown > 0.0 { p.scroll.clamp((top + tall[n] - p.shown).min(top), top) } else { top };
    }

    // ---------------- 上下文用了多少 ----------------

    /// 一条分段的（系统提示、工具、你说的、回答、工具的结果、空着的），每样多少、占几成（同 Friday）
    fn draw_context(&mut self, from: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(u) = self.brain.conv.as_ref().and_then(|c| c.usage.clone()) else { return self.menu = None };
        let share = |n: u64| match n as f64 * 100.0 / u.limit as f64 {
            p if n > 0 && p < 1.0 => "<1%".to_string(),
            p => format!("{p:.0}%"),
        };
        const COLORS: [u32; 5] = [look::DIM, look::CYAN, look::BLUE, look::VIOLET, look::GREEN];
        let left = u.limit.saturating_sub(u.used());
        let rows: Vec<(&str, u64, Option<u32>)> = u.parts.iter().zip(COLORS).map(|(p, c)| (p.0, p.1, Some(c))).chain([("空着", left, None)]).collect();
        let mut notes: Vec<String> = u.compact.map(|n| format!("到 {} 时自动把前面的压短", brain::tokens(n))).into_iter().collect();
        notes.push(if u.guessed { "服务没报最多装多长，这是约数；在 设置 › 模型 里能填".into() } else { "各部分按字数估，合计是最近一次请求的".into() });
        let room = CONTEXT_W - 28.0;
        let notes: Vec<String> = notes.iter().flat_map(|n| crate::wrap(n, 11.5, room)).collect();
        let h = 64.0 + rows.len() as f32 * 22.0 + notes.len() as f32 * 17.0 + 16.0;
        let (x, y) = (from[0].min(self.logical().0 - CONTEXT_W - 8.0).max(8.0), (from[1] - h - 6.0).max(HEADER_H + 4.0));
        let r = [x, y, CONTEXT_W, h];
        quads.push(rim(r, self.scale(), 10.0, NO_CLIP));
        quads.push(Quad::fill(r, look::FILL1, 10.0, NO_CLIP));
        self.hits.push((r, Hit::Sheet));
        let (x, right) = (x + 14.0, x + CONTEXT_W - 14.0);
        self.words("上下文", 13.5, true, x, y + 11.0, 100.0, NO_CLIP, look::INK);
        let whole = format!("{} / {}{} · {}", brain::tokens(u.used()), if u.guessed { "约 " } else { "" }, brain::tokens(u.limit), u.percent());
        // 快到自动压短的地方了变橙（同输入框下面那条）
        let near = u.used() as f64 > u.compact.unwrap_or(u.limit) as f64 * 0.85;
        self.words_end(&whole, 12.5, right, y + 12.0, if near { look::AMBER } else { look::DIM });
        // 分段的条：两头圆，中间一段挨着一段
        let bar = [x, y + 39.0, room, 8.0];
        quads.push(Quad::fill(bar, look::FILL3, 4.0, NO_CLIP));
        let mut at = x;
        for (_, n, color) in &rows {
            let (Some(color), true) = (color, *n > 0) else { continue };
            // 再少也看得见一点
            let w = (room * *n as f32 / u.limit as f32).max(1.5).min(x + room - at);
            quads.push(Quad::fill(bar, *color, 4.0, [at, bar[1], at + w, bar[1] + bar[3]]));
            at += w;
        }
        let mut y = y + 57.0;
        for (name, n, color) in &rows {
            match color {
                Some(color) => quads.push(Quad::fill([x, y + 6.0, 8.0, 8.0], *color, 4.0, NO_CLIP)),
                None => quads.push(Quad { line: 1.0, ..Quad::new(x, y + 6.0, 8.0, 8.0, rgba(look::DIM, 1.0), 4.0, NO_CLIP) }),
            }
            self.words(name, 12.5, false, x + 16.0, y + 1.5, 120.0, NO_CLIP, look::INK);
            self.words_end(&brain::tokens(*n), 12.5, right - 44.0, y + 1.5, look::INK);
            self.words_end(&share(*n), 12.5, right, y + 1.5, look::DIM);
            y += 22.0;
        }
        y += 7.0;
        for n in &notes {
            self.words(n, 11.5, false, x, y, room, NO_CLIP, look::DIM);
            y += 17.0;
        }
    }

    /// 靠右写
    fn words_end(&mut self, t: &str, size: f32, right: f32, y: f32, color: u32) {
        let (k, w, _) = self.text.label(t, size, false, None);
        self.text.push(Src::Label(k), right - w, y, NO_CLIP, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_go_by_shop() {
        let m = |id: &str, url: &str, secret: &str| Model { id: id.into(), url: url.into(), secret: secret.into(), ..Model::default() };
        let all = [
            m("a", "https://open.bigmodel.cn/api/paas/v4", "Z"),
            m("b", "power://claudecode", ""),
            m("c", "https://open.bigmodel.cn/api/paas/v4/", "Z"),
            m("d", "https://open.bigmodel.cn/api/coding/paas/v4", "Z"),
            m("e", "https://open.bigmodel.cn/api/paas/v4", "Z2"),
            m("f", "power://llm", ""),
            m("g", "http://127.0.0.1:11434/v1", ""),
            m("h", "https://relay.example.com/v1", "R"),
        ];
        let listed: Vec<(usize, &Model)> = all.iter().enumerate().collect();
        let got: Vec<(String, Vec<usize>)> = shops(&listed);
        let want = [("智谱", vec![0, 2]), ("Claude Code", vec![1]), ("智谱 Coding Plan", vec![3]), ("智谱 2", vec![4]), ("本地", vec![5]), ("Ollama", vec![6]), ("relay.example.com", vec![7])];
        assert_eq!(got, want.map(|(n, has)| (n.to_string(), has)));
    }

    #[test]
    fn older_ones_are_put_away() {
        let m = |name: &str, older: bool, later: &[&str]| Model { name: name.into(), older, later: later.iter().map(|l| l.to_string()).collect(), ..Model::default() };
        let all = [m("opus", false, &["Opus 5.6", "Sonnet 5.6"]), m("opus-4-7", true, &[]), m("default", false, &[]), m("sonnet-4-6", true, &[])];
        let listed: Vec<(usize, &Model)> = all.iter().enumerate().map(|(i, m)| (i + 3, m)).collect();
        assert_eq!(sorted(&listed), [Row::One(5), Row::One(3), Row::More(vec![4, 6]), Row::Later("Opus 5.6、Sonnet 5.6".into())]);
        // 别家的照原样；全是旧的就不收
        assert_eq!(sorted(&listed[..1]).len(), 2);
        assert_eq!(sorted(&[listed[1], listed[3]]), [Row::One(4), Row::One(6)]);
        // 说明：它自己的那句，没有的写模型名
        let says = |name: &str, about: &str| super::about(&Model { url: usage::CLAUDE_CODE.into(), name: name.into(), about: about.into(), ..Model::default() });
        assert_eq!([says("opus", "Opus 5.6 · 最能干"), says("default", ""), says("opus-4-7", "")], ["Opus 5.6 · 最能干", "Claude Code 里设的模型", "opus-4-7"]);
    }

    #[test]
    fn passing_by_on_the_way_does_not_switch() {
        let side = [300.0, 100.0, 200.0, 300.0];
        assert!(heading((200.0, 200.0), (220.0, 215.0), side)); // 斜着往下去
        assert!(!heading((200.0, 200.0), (200.0, 215.0), side) && !heading((200.0, 200.0), (190.0, 205.0), side)); // 直着走、往回走
        assert!(!heading((200.0, 200.0), (205.0, 240.0), side)); // 太陡，到不了那块
        assert!(heading((600.0, 200.0), (580.0, 190.0), side)); // 在左边的也一样
    }
}
