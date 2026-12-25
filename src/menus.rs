//! 从按钮往上弹的菜单：加号、选模型、思考，还有上下文用了多少。
//! 侧边栏上也有两个：左上角换目录，左下角换机器（machines.rs）。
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
    /// 走到第几行
    sel: usize,
    scroll: f32,
    /// 上一帧露着多高
    shown: f32,
    /// 滚过：画完看鼠标底下是哪项
    rolled: bool,
    /// 旁边展开着的一家
    side: Option<Side>,
    /// 鼠标上次在哪；擦过别的行时，哪行、从什么时候起
    last: (f32, f32),
    aim: Option<(usize, Instant)>,
}

impl Menu {
    /// 是不是从这个按钮弹出来的（同一个菜单有两个地方能弹）
    pub fn is_from(&self, pref: Pref, r: [f32; 4]) -> bool {
        self.pref == pref && self.from[..2] == r[..2]
    }

    /// 不挨着输入框的：画在最上面，窗口里哪都放得下
    pub fn roams(&self) -> bool {
        matches!(self.pref, Pref::Machine | Pref::Dir)
    }
}

struct Side {
    /// 第几行的
    row: usize,
    /// 键盘、鼠标走进去了：第几个
    sel: Option<usize>,
    scroll: f32,
    shown: f32,
    rect: [f32; 4],
}

/// 菜单里的一行：choices 里的第几项，或者一家服务（叫什么、有哪几项）
#[derive(Debug, PartialEq)]
enum Row {
    One(usize),
    Shop(String, Vec<usize>),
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
        matches!(self.hit, Some(Hit::Shop(_)))
    }
}

/// 一个模型的说明：装多长、看不看得了图、能不能想
pub fn about(m: &Model) -> String {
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

/// 同名的后面写第几个
pub fn numbered(names: Vec<String>) -> Vec<String> {
    let count = |i: usize| names[..=i].iter().filter(|n| **n == names[i]).count();
    (0..names.len()).map(|i| if count(i) > 1 { format!("{} {}", names[i], count(i)) } else { names[i].clone() }).collect()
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

    fn menu_rows(&self, pref: Pref, list: &[Choice]) -> Vec<Row> {
        let of = |i: usize| self.model_at(list, i).filter(|_| matches!(pref, Pref::Engine | Pref::For(_)));
        let models: Vec<(usize, &Model)> = (0..list.len()).filter_map(|i| Some((i, of(i)?))).collect();
        let mut all = shops(&models);
        if all.len() < 2 {
            return (0..list.len()).map(Row::One).collect();
        }
        let mut rows = Vec::new();
        for i in 0..list.len() {
            if of(i).is_none() {
                rows.push(Row::One(i));
            } else if let Some(at) = all.iter().position(|s| s.1[0] == i) {
                let (name, has) = all.remove(at);
                // 自己架的，就一个模型：写模型名比写地址明白
                let own = has.len() == 1 && of(i).is_some_and(|m| usage::shop(&m.url).contains(['.', ':']));
                rows.push(if own { Row::One(i) } else { Row::Shop(name, has) });
            }
        }
        rows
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
            Pref::Dir => Some((if value == machines::ADD { Icon::Plus } else { Icon::Folder }, look::SOFT)),
            _ => None,
        };
        let drop = match pref {
            Pref::Machine => machines::all().iter().position(|m| m.host == *value).map(|n| Hit::Machine(Do::Drop(n))),
            Pref::Dir if !on => self.places.recent.iter().position(|p| p.dir == *value && p.host.as_deref().unwrap_or("") == self.host()).map(Hit::Forget),
            _ => None,
        };
        let warn = pref == Pref::Dir && self.gone.contains(value);
        let model = self.model_at(list, i).filter(|_| matches!(pref, Pref::Engine | Pref::For(_)));
        let detail = model.map_or(detail.clone(), about);
        let label = if warn { format!("{label}（已不在）") } else { label.clone() };
        Line { label, detail, warn, icon, on, fresh: model.is_some_and(|m| m.fresh), lit, hit: Some(Hit::Pick(i)), drop, ..Line::default() }
    }

    pub fn open_menu(&mut self, pref: Pref, from: [f32; 4]) {
        let (list, now) = self.choices(pref);
        let sel = self.menu_rows(pref, &list).iter().position(|r| matches!(r, Row::One(i) if *i == now) || matches!(r, Row::Shop(_, has) if has.contains(&now)));
        self.menu = Some(Menu { pref, from, sel: sel.unwrap_or(0), scroll: 0.0, shown: 0.0, rolled: false, side: None, last: self.mouse, aim: None });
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
        let mut list = vec![(machines::ADD.to_string(), "选择目录…".to_string(), String::new())];
        let here: Vec<Place> = self.places.recent.iter().filter(|p| p.host.as_deref().unwrap_or("") == self.host()).cloned().collect();
        if !here.is_empty() {
            list.push((HEAD.into(), "最近".into(), String::new()));
        }
        list.extend(here.iter().zip(titles(&here)).map(|(p, title)| (p.dir.clone(), title, p.brief(46))));
        let now = list.iter().skip(2).position(|c| self.place.as_ref().is_some_and(|p| p.dir == c.0));
        (list, now.map_or(usize::MAX, |n| n + 2))
    }

    /// 弹出换目录的菜单：侧边栏收着时从左上角弹
    pub fn open_dirs(&mut self) {
        let from = self.hits.iter().find(|h| h.1 == Hit::Menu(Pref::Dir)).map_or([12.0, 0.0, 0.0, HEADER_H], |h| h.0);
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
        let rows = self.menu_rows(pref, &list);
        self.settle_menu(&rows);
        let Some(mut m) = self.menu.take() else { return };
        let inner = m.side.as_ref().is_some_and(|s| s.sel.is_some());
        let lines: Vec<Line> = rows
            .iter()
            .enumerate()
            .map(|(n, row)| match row {
                Row::One(i) => self.menu_line(pref, &list, now, *i, n == m.sel),
                Row::Shop(name, has) => {
                    let first = self.shop_lead(&list, has);
                    let (detail, warn) = self.aide.usage.says(first);
                    let on = has.contains(&now);
                    let fresh = has.iter().any(|i| self.model_at(&list, *i).is_some_and(|m| m.fresh));
                    let icon = on.then_some((Icon::Check, look::ACCENT));
                    Line { label: name.clone(), detail, warn, icon, on, fresh, lit: n == m.sel, hit: Some(Hit::Shop(n)), ..Line::default() }
                }
            })
            .collect();
        // 只有一家：它的额度写在最上面
        let flat: Option<Vec<usize>> = rows.iter().map(|r| if let Row::One(i) = r { Some(*i) } else { None }).collect();
        let flat = flat.filter(|_| pref == Pref::Engine && self.one_shop() && !self.brain.models.is_empty());
        let only = flat.map(|has| self.shop_lead(&list, &has).clone());
        let top = only.as_ref().map_or(0.0, |m| self.shop_usage_h(m, SIDE_W - 28.0));
        let w = self.menu_w(&lines).max(if top > 0.0 { SIDE_W } else { 0.0 });
        // 左下角的不比那个按钮窄
        let w = if m.pref == Pref::Machine { w.max(from[2]) } else { w };
        let r = self.seat_menu(m.roams(), from, [w, lines.iter().map(Line::tall).sum::<f32>() + top + 12.0]);
        m.shown = r[3] - top - 12.0;
        m.scroll = self.draw_block(&lines, r, top, only.as_ref(), m.scroll, inner, quads);
        // 旁边展开着的
        if let Some(side) = &mut m.side
            && let Some(Row::Shop(_, has)) = rows.get(side.row)
        {
            let model = self.shop_lead(&list, has).clone();
            let mut lines: Vec<Line> = has.iter().enumerate().map(|(n, i)| self.menu_line(pref, &list, now, *i, side.sel == Some(n))).collect();
            // 要登录控制台才查得到额度的
            if let Some(label) = self.aide.usage.sign_in(&model).filter(|_| !self.aide.usage.signing(&model)) {
                lines.push(Line { label: format!("{label}…"), lit: side.sel == Some(lines.len()), hit: Some(Hit::ShopLogin(side.row)), ..Line::default() });
            }
            let top = self.shop_usage_h(&model, SIDE_W - 28.0);
            let w = self.menu_w(&lines).max(if top > 0.0 { SIDE_W } else { 0.0 });
            let (whole_w, whole_h) = self.logical();
            let h = (lines.iter().map(Line::tall).sum::<f32>() + top + 12.0).min(whole_h - HEADER_H - 16.0);
            // 右边放不下就放左边；和那一行齐着，底下放不下往上挪
            let x = if r[0] + r[2] + w + 6.0 < whole_w { r[0] + r[2] + 2.0 } else { (r[0] - w - 2.0).max(6.0) };
            let from = r[1] + 6.0 - m.scroll + rows[..side.row].iter().enumerate().map(|(n, _)| self.row_h(&rows, &list, n)).sum::<f32>();
            let y = (from - 6.0).min(whole_h - h - 8.0).max(HEADER_H + 4.0);
            side.rect = [x, y, w, h];
            side.shown = h - top - 12.0;
            side.scroll = self.draw_block(&lines, side.rect, top, Some(&model), side.scroll, false, quads);
        }
        let rolled = std::mem::take(&mut m.rolled);
        self.menu = Some(m);
        if rolled {
            self.over_menu(self.mouse.0, self.mouse.1);
            self.window.request_redraw();
        }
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
    fn row_h(&self, rows: &[Row], list: &[Choice], n: usize) -> f32 {
        match &rows[n] {
            Row::One(i) if list[*i].0 == HEAD => head_h(&list[*i].1),
            Row::One(i) => {
                let model = self.model_at(list, *i).map(about);
                if model.unwrap_or(list[*i].2.clone()).is_empty() { 30.0 } else { 46.0 }
            }
            Row::Shop(_, has) => if self.aide.usage.of(self.shop_lead(list, has)).is_empty() { 30.0 } else { 46.0 },
        }
    }

    fn menu_w(&mut self, lines: &[Line]) -> f32 {
        let wide = lines.iter().fold(120.0f32, |w, l| w.max(self.text.label(&l.label, 13.5, false, None).1).max(self.text.label(&l.detail, 11.5, false, None).1));
        let side = |is: fn(&Line) -> bool, w: f32| if lines.iter().any(is) { w } else { 0.0 };
        wide.min(360.0) + 52.0 + side(|l| l.fresh, 30.0) + side(Line::more, 14.0) + side(|l| l.drop.is_some(), 26.0)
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
            let end = if l.more() { 14.0 } else if l.drop.is_some() { 26.0 } else { 0.0 };
            let (k, lw, lh) = self.text.label(&l.label, 13.5, false, Some(w - 48.0 - end - if l.fresh { 30.0 } else { 0.0 }));
            self.text.push(Src::Label(k), x + 34.0, ry + (tall - lh) / 2.0, clip, ink(look::INK));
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
            self.picked(r, l.on);
            if let Some(hit) = l.hit {
                self.hit_in(r, clip, hit);
            }
            if let Some(hit) = l.drop.filter(|_| l.lit) {
                let r = [x + w - 32.0, ry + (row - 22.0) / 2.0, 22.0, 22.0];
                self.text.push(Src::Icon(Icon::Close, 12), r[0] + 5.0, r[1] + 5.0, clip, look::BG);
                self.explain(if matches!(hit, Hit::Forget(_)) { "从最近里去掉" } else { "从列表移除；那台上的 EDITH 和会话都还在" }, r, clip);
                self.hit_in(r, clip, hit);
            }
        }
        scroll
    }

    /// 鼠标移到（移出）菜单里的哪项上了
    pub fn over_menu(&mut self, x: f32, y: f32) {
        let hit = self.hits.iter().rev().find(|h| inside(h.0, x, y)).map(|h| h.1);
        let Some(pref) = self.menu.as_ref().map(|m| m.pref) else { return };
        let list = self.choices(pref).0;
        let rows = self.menu_rows(pref, &list);
        let m = self.menu.as_mut().unwrap();
        let before = std::mem::replace(&mut m.last, (x, y));
        if let Some(side) = &mut m.side
            && inside(side.rect, x, y)
        {
            m.aim = None;
            let Some(Row::Shop(_, has)) = rows.get(side.row) else { return };
            side.sel = match hit {
                Some(Hit::Pick(i)) => has.iter().position(|h| *h == i),
                Some(Hit::ShopLogin(_)) => Some(has.len()),
                _ => side.sel,
            };
            m.sel = side.row;
            return;
        }
        let row = match hit {
            Some(Hit::Shop(n)) => n,
            Some(Hit::Pick(i)) => rows.iter().position(|r| *r == Row::One(i)).unwrap_or(m.sel),
            _ => return,
        };
        // 正往旁边那块去，路过别的行：先不换，停住了再说
        if m.side.as_ref().is_some_and(|s| s.row != row && heading(before, (x, y), s.rect)) {
            m.aim = Some((row, Instant::now()));
            return self.wake_by(Instant::now() + AIM);
        }
        self.walk_menu(row, &rows);
    }

    /// 停在路过的那行上了：就是它
    fn settle_menu(&mut self, rows: &[Row]) {
        if let Some((row, since)) = self.menu.as_ref().and_then(|m| m.aim)
            && since.elapsed() >= AIM
        {
            self.walk_menu(row, rows);
        }
    }

    /// 走到第几行：是一家就在旁边展开
    fn walk_menu(&mut self, row: usize, rows: &[Row]) {
        let Some(m) = self.menu.as_mut() else { return };
        (m.sel, m.aim) = (row, None);
        match rows.get(row) {
            Some(Row::Shop(..)) if m.side.as_ref().is_some_and(|s| s.row == row) => m.side.as_mut().unwrap().sel = None,
            Some(Row::Shop(..)) => m.side = Some(Side { row, sel: None, scroll: 0.0, shown: 0.0, rect: [0.0; 4] }),
            _ => m.side = None,
        }
    }

    /// 点着了菜单里的；点一家是展开它，点别处收起来
    pub fn press_menu(&mut self, hit: Option<Hit>) -> After {
        match hit {
            Some(Hit::Pick(i)) => return self.pick(i),
            Some(Hit::Shop(row)) => {
                let Some(pref) = self.menu.as_ref().map(|m| m.pref) else { return After::Nothing };
                let list = self.choices(pref).0;
                let rows = self.menu_rows(pref, &list);
                self.walk_menu(row, &rows);
            }
            // 去掉一个：菜单还开着
            Some(Hit::Forget(i)) => {
                self.places.forget(i);
                self.menu_go(0);
            }
            Some(Hit::Machine(Do::Drop(i))) => {
                let after = self.drop_machine(i);
                self.menu_go(0);
                return after;
            }
            Some(Hit::ShopLogin(row)) => self.shop_login(row),
            // 点在菜单的空白处（额度那块）
            Some(Hit::Sheet) => {}
            _ => self.menu = None,
        }
        After::Nothing
    }

    fn shop_login(&mut self, row: usize) {
        let Some(pref) = self.menu.take().map(|m| m.pref) else { return };
        let list = self.choices(pref).0;
        if let Some(Row::Shop(_, has)) = self.menu_rows(pref, &list).get(row)
        {
            let m = self.shop_lead(&list, has).clone();
            self.sign_in_console(&m);
        }
    }

    pub fn wheel_menu(&mut self, dy: f32) {
        let (x, y) = self.mouse;
        let Some(m) = self.menu.as_mut() else { return };
        m.rolled = true;
        match m.side.as_mut().filter(|s| inside(s.rect, x, y)) {
            Some(side) => side.scroll -= dy,
            None => m.scroll -= dy,
        }
    }

    /// 键盘：往右、回车走进那一家，往左出来。走得了的回 true
    pub fn menu_into(&mut self, into: bool) -> bool {
        let Some((pref, sel)) = self.menu.as_ref().map(|m| (m.pref, m.sel)) else { return false };
        let (list, now) = self.choices(pref);
        let rows = self.menu_rows(pref, &list);
        let (Some(Row::Shop(_, has)), Some(m)) = (rows.get(sel), self.menu.as_mut()) else { return false };
        let inner = m.side.as_ref().is_some_and(|s| s.sel.is_some());
        if into == inner {
            return false;
        }
        let at = has.iter().position(|i| *i == now).unwrap_or(0);
        m.side = into.then_some(Side { row: sel, sel: Some(at), scroll: 0.0, shown: 0.0, rect: [0.0; 4] });
        if into {
            self.menu_go(0);
        }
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
        let list = self.choices(m.pref).0;
        match (self.menu_rows(m.pref, &list).get(m.sel)?, m.side.as_ref().and_then(|s| s.sel)) {
            (Row::One(i), _) => Some(Hit::Pick(*i)),
            (Row::Shop(_, has), Some(n)) => Some(has.get(n).map_or(Hit::ShopLogin(m.sel), |i| Hit::Pick(*i))),
            (Row::Shop(..), None) => Some(Hit::Shop(m.sel)),
        }
    }

    /// 键盘上下走；走到的那项露出来
    pub fn menu_go(&mut self, step: isize) {
        let Some(pref) = self.menu.as_ref().map(|m| m.pref) else { return };
        let list = self.choices(pref).0;
        let rows = self.menu_rows(pref, &list);
        let tall: Vec<f32> = (0..rows.len()).map(|n| self.row_h(&rows, &list, n)).collect();
        // 旁边那块最后有没有「登录控制台」
        let login = matches!(rows.get(self.menu.as_ref().unwrap().sel), Some(Row::Shop(_, has)) if {
            let model = self.shop_lead(&list, has);
            self.aide.usage.sign_in(model).is_some() && !self.aide.usage.signing(model)
        });
        let m = self.menu.as_mut().unwrap();
        // 走在旁边那块里
        if let Some(side) = m.side.as_mut().filter(|s| s.sel.is_some())
            && let Some(Row::Shop(_, has)) = rows.get(side.row)
        {
            let extra = usize::from(login);
            let at = side.sel.unwrap().saturating_add_signed(step).min(has.len() + extra - 1);
            side.sel = Some(at);
            let row = |i: usize| self.brain.models.iter().find(|m| has.get(i).is_some_and(|h| list[*h].0 == m.id)).map_or(30.0, |m| if about(m).is_empty() { 30.0 } else { 46.0 });
            let top: f32 = (0..at).map(row).sum();
            // 刚展开还没画过：放到它，画的时候再收到边上
            side.scroll = if side.shown > 0.0 { side.scroll.clamp((top + row(at) - side.shown).min(top), top) } else { top };
            return;
        }
        m.side = None;
        m.sel = m.sel.min(rows.len()).saturating_add_signed(step).min(rows.len().saturating_sub(1));
        // 小标题跳过去（它前后总有能选的）
        if matches!(rows.get(m.sel), Some(Row::One(i)) if list[*i].0 == HEAD) {
            m.sel = m.sel.saturating_add_signed(step.signum());
        }
        let top: f32 = tall[..m.sel].iter().sum();
        m.scroll = if m.shown > 0.0 { m.scroll.clamp((top + tall.get(m.sel).unwrap_or(&0.0) - m.shown).min(top), top) } else { top };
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
    fn passing_by_on_the_way_does_not_switch() {
        let side = [300.0, 100.0, 200.0, 300.0];
        assert!(heading((200.0, 200.0), (220.0, 215.0), side)); // 斜着往下去
        assert!(!heading((200.0, 200.0), (200.0, 215.0), side) && !heading((200.0, 200.0), (190.0, 205.0), side)); // 直着走、往回走
        assert!(!heading((200.0, 200.0), (205.0, 240.0), side)); // 太陡，到不了那块
        assert!(heading((600.0, 200.0), (580.0, 190.0), side)); // 在左边的也一样
    }
}
