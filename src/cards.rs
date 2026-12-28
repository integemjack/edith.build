//! 右边那一列卡片：智能体、文件、网页、终端。开着几张就上下排几张，左边线、两张之间能拖；
//! 一张能放大到盖住对话，也能在新窗口里打开：那个窗口整个是它，标题栏并进窗口的标题行，点一下又放回来。
//! 窗口窄得并排放不下时，看着的那张排到对话上面，输入框一直露着。

use winit::window::CursorIcon;

use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::icon::Icon;
use crate::windows::Want;
use crate::{HEADER_H, Hit, Hold, State, inside, look};

/// 从上往下就按这个顺序排
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Card {
    Tree,
    Files,
    Web,
    Term,
}

pub const ALL: [Card; 4] = [Card::Tree, Card::Files, Card::Web, Card::Term];

#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Do {
    /// 放大、放回去
    Max(Card),
    /// 在新窗口中打开；从那个窗口放回主窗口
    Out(Card),
    Back(Card),
    Shut(Card),
}

/// 卡片和窗口边、和别的卡片离多远
const GAP: f32 = 8.0;
/// 一张最窄；对话最少留多宽
const LEAST: f32 = 320.0;
const CHAT: f32 = 380.0;
/// 排在对话上面时：卡片最矮、对话（连输入框）最少留多高
const LOW: f32 = 150.0;
const TALK: f32 = 230.0;
/// 卡片的标题栏多高（单独的窗口里和标题行一样高）
const BAR: f32 = 38.0;

#[derive(Default)]
pub struct Cards {
    /// 放大了的，和放大时看着什么：换了会话、开了别的页就放回去
    full: Option<(Card, String)>,
    /// 这个窗口里只有它
    pub only: Option<Card>,
    /// 在别的窗口里开着的
    pub out: Vec<Card>,
    /// 几张之间怎么分高矮
    share: Option<[f32; 4]>,
    /// 这一帧画在哪
    rects: Vec<(Card, [f32; 4])>,
    /// 这一列的左边线
    left: f32,
    /// 最后打开的：排到对话上面时只放得下它
    last: Option<Card>,
    /// 排在对话上面时占多高（几分之几）；这一帧它的下边在哪，没排在上面是 0
    tall: Option<f32>,
    under: f32,
    room: f32,
}

impl Cards {
    pub fn new(only: Option<Card>) -> Cards {
        Cards { only, ..Default::default() }
    }
}

/// 一列里几张各多高：按份数分，加上中间的空
fn stack(all: &[Card], share: [f32; 4], r: [f32; 4]) -> Vec<(Card, [f32; 4])> {
    let sum: f32 = all.iter().map(|c| share[*c as usize]).sum();
    let room = r[3] - GAP * (all.len().max(1) - 1) as f32;
    let mut y = r[1];
    all.iter()
        .map(|c| {
            let h = (room * share[*c as usize] / sum).round();
            let at = (*c, [r[0], y, r[2], h]);
            y += h + GAP;
            at
        })
        .collect()
}

impl State {
    /// 开着没有（放不下、被放大的盖住了也算开着）
    fn card_open(&self, c: Card) -> bool {
        match c {
            _ if self.cards.only.is_some() => self.cards.only == Some(c),
            Card::Tree => self.panel.shown,
            Card::Files => self.files.shown && self.brain.manage,
            Card::Web => self.web.shown && !self.web_tabs().is_empty(),
            Card::Term => self.terms.shown,
        }
    }

    /// 画在屏上没有
    pub fn card_on(&self, c: Card) -> bool {
        self.card_rect(c).is_some()
    }

    pub fn card_rect(&self, c: Card) -> Option<[f32; 4]> {
        self.cards.rects.iter().find(|r| r.0 == c).map(|r| r.1)
    }

    /// 卡片的标题栏多高
    pub fn bar(&self) -> f32 {
        if self.cards.only.is_some() { HEADER_H } else { BAR }
    }

    /// 标题栏从哪写起：单独的窗口里让开系统的三个按钮
    pub fn bar_left(&self, r: [f32; 4]) -> f32 {
        if self.cards.only.is_some() { r[0] + crate::frame::left() / self.zoom } else { r[0] }
    }

    /// 对话那块整个被一张卡片盖着
    pub fn card_full(&self) -> bool {
        self.cards.only.is_some() || self.cards.full.is_some()
    }

    /// 对话的输入框露着
    pub fn writing(&self) -> bool {
        self.page.is_none() && !self.card_full()
    }

    /// Esc：放大的放回去
    pub fn leave_full(&mut self) -> bool {
        self.cards.full.take().is_some()
    }

    /// 正看着什么
    fn seeing(&self) -> String {
        let page = if self.in_sheet() { &self.back } else { &self.page };
        format!("{:?} {}", self.brain.current(), page.is_some())
    }

    /// 窗口窄得并排放不下
    fn tight(&self) -> bool {
        self.logical().0 - self.side() < LEAST + CHAT
    }

    /// 排在对话上面时最高能多高；太矮放不下是 None
    fn headroom(&self, h: f32) -> Option<f32> {
        Some(h - HEADER_H - GAP - TALK).filter(|most| *most >= LOW)
    }

    /// 排这一列；返回右边占多宽、上面占到哪（放大的那张盖在对话上面，不算）
    pub fn lay_cards(&mut self, w: f32, h: f32) -> [f32; 2] {
        let cx = self.side();
        let open: Vec<Card> = ALL.into_iter().filter(|c| self.card_open(*c)).collect();
        if self.cards.full.as_ref().is_some_and(|f| f.1 != self.seeing() || !open.contains(&f.0)) {
            self.cards.full = None;
        }
        self.cards.rects.clear();
        let area = [cx, HEADER_H + GAP, w - cx - GAP, h - HEADER_H - GAP * 2.0];
        let (mut wide, mut tall) = (0.0, 0.0);
        if self.tight() {
            if let Some(most) = self.headroom(h).filter(|_| self.cards.last.is_some_and(|c| open.contains(&c))) {
                tall = ((h - HEADER_H) * self.cards.tall.unwrap_or(0.5)).round().clamp(LOW, most);
            }
        } else if open.is_empty() {
            self.cards.last = None;
        } else {
            self.cards.last = self.cards.last.filter(|c| open.contains(c)).or(open.last().copied());
            let usual = if open == [Card::Tree] { 0.34 } else { 0.46 };
            let part = self.kept.borrow().cards().unwrap_or(usual);
            wide = (w * part).round().clamp(LEAST, w - cx - CHAT);
        }
        self.cards.room = w;
        self.cards.left = w - wide;
        self.cards.under = 0.0;
        if let Some(c) = self.cards.only {
            self.cards.rects.push((c, [0.0, 0.0, w, h]));
        } else if let Some(c) = self.cards.full.as_ref().map(|f| f.0) {
            self.cards.rects.push((c, [cx + GAP, area[1], area[2] - GAP, area[3]]));
        } else if wide > 0.0 {
            self.cards.rects = stack(&open, self.cards.share.unwrap_or([1.0, 1.3, 1.3, 1.0]), [w - wide, area[1], wide - GAP, area[3]]);
        } else if let Some(c) = self.cards.last.filter(|_| tall > 0.0) {
            self.cards.rects.push((c, [cx + GAP, area[1], area[2] - GAP, tall]));
            self.cards.under = area[1] + tall;
        }
        let top = if self.cards.under > 0.0 { self.cards.under + GAP } else { 0.0 };
        if self.cards.only.is_some() { [0.0; 2] } else { [wide, top] }
    }

    /// 标题行的按钮、快捷键：开着就收起，没开就开
    pub fn toggle_card(&mut self, c: Card) {
        if self.cards.only.is_some() {
        } else if self.cards.out.contains(&c) && !(c == Card::Tree && self.crewed()) {
            self.want = Some(Want::Card(c));
        } else if self.card_on(c) {
            self.shut_card(c);
        } else {
            self.show_card(c);
        }
    }

    pub fn show_card(&mut self, c: Card) {
        match c {
            Card::Tree => (self.panel.shown, self.panel.version) = (true, u64::MAX),
            Card::Files => {
                // 可能变过了
                (self.files.shown, self.brain.stale) = (true, true);
            }
            Card::Web => self.open_web(),
            Card::Term => self.enter_terminal(),
        }
        self.cards.last = Some(c);
        self.cards.full = (self.tight() && self.headroom(self.logical().1).is_none()).then(|| (c, self.seeing()));
    }

    pub fn shut_card(&mut self, c: Card) {
        match c {
            Card::Tree => self.panel.shown = false,
            Card::Files => {
                self.give_keys(false);
                self.files.shown = false;
            }
            Card::Web => (self.web.shown, self.web.keys) = (false, None),
            Card::Term => (self.terms.shown, self.terms.focused) = (false, false),
        }
        (self.cards.full, self.cards.last) = (None, None);
    }

    pub fn press_card(&mut self, what: Do) {
        match what {
            Do::Max(c) => self.cards.full = if self.card_full() { None } else { Some((c, self.seeing())) },
            Do::Out(c) => self.want = Some(Want::Card(c)),
            Do::Back(c) => self.want = Some(Want::Dock(c)),
            Do::Shut(c) => self.shut_card(c),
        }
    }

    /// 卡片的底；右上角几个按钮，返回它们左边到哪
    pub fn draw_card(&mut self, c: Card, quads: &mut Vec<Quad>) -> f32 {
        let Some(r) = self.card_rect(c) else { return 0.0 };
        if self.cards.only.is_some() {
            let b = [r[0] + r[2] - 44.0 - self.right(), r[1] + self.bar() / 2.0 - 14.0, 28.0, 28.0];
            self.bar_sign(Icon::Dock, "放回主窗口", b, look::SOFT, quads);
            self.hits.push((b, Hit::Card(Do::Back(c))));
            return b[0];
        }
        quads.push(Quad::fill(r, look::FILL3, 16.0, NO_CLIP));
        let e = crate::gfx::hair(self.scale());
        quads.push(Quad::new(r[0] + e, r[1] + e, r[2] - e * 2.0, r[3] - e * 2.0, rgba(look::BG, 1.0), 16.0 - e, NO_CLIP));
        let mut x = r[0] + r[2] - 8.0;
        let max = if self.card_full() { (Icon::Restore, "放回去") } else { (Icon::Maximize, "最大化") };
        for (icon, label, what) in [(Icon::Close, "收起", Do::Shut(c)), (max.0, max.1, Do::Max(c)), (Icon::Out, "在新窗口中打开", Do::Out(c))] {
            // 智能体的图、文件、网页说的是一段会话：还没有会话就没什么可单独看的。助手派出去的只在助手页上看
            if what == Do::Out(c) && (c != Card::Term && self.brain.current().is_none() || c == Card::Tree && self.crewed()) {
                continue;
            }
            x -= 28.0;
            let b = [x, r[1] + 5.0, 28.0, 28.0];
            self.bar_sign(icon, label, b, look::SOFT, quads);
            self.hits.push((b, Hit::Card(what)));
        }
        x
    }

    /// 鼠标在能拖的边上：左边线（排在对话上面时是下边线）是 0，第几张的下边是几
    fn card_edge(&self, x: f32, y: f32) -> Option<usize> {
        if self.card_full() || self.in_sheet() {
            return None;
        }
        let first = self.cards.rects.first()?.1;
        if self.cards.under > 0.0 {
            return inside([first[0], self.cards.under, first[2], GAP], x, y).then_some(0);
        }
        if (x - (first[0] - GAP / 2.0)).abs() <= GAP / 2.0 && y > first[1] {
            return Some(0);
        }
        let below = |r: &[f32; 4]| inside([r[0], r[1] + r[3], r[2], GAP], x, y);
        self.cards.rects.iter().rev().skip(1).position(|r| below(&r.1)).map(|i| self.cards.rects.len() - 1 - i)
    }

    pub fn card_cursor(&self, x: f32, y: f32) -> Option<CursorIcon> {
        self.card_edge(x, y).map(|i| if i == 0 && self.cards.under == 0.0 { CursorIcon::ColResize } else { CursorIcon::RowResize })
    }

    pub fn press_card_edge(&mut self, x: f32, y: f32) -> bool {
        let edge = self.card_edge(x, y);
        if let Some(i) = edge {
            self.hold = Hold::CardEdge(i);
        }
        edge.is_some()
    }

    pub fn drag_card_edge(&mut self, i: usize, x: f32, y: f32) {
        if self.cards.under > 0.0 {
            return self.cards.tall = Some((y - GAP * 1.5 - HEADER_H) / (self.logical().1 - HEADER_H));
        }
        if i == 0 {
            return self.kept.borrow_mut().widen_cards(((self.cards.room - x - GAP / 2.0) / self.cards.room).clamp(0.1, 0.9));
        }
        let [Some((a, ra)), Some((b, rb))] = [i - 1, i].map(|i| self.cards.rects.get(i).copied()) else { return };
        let mut share = [1.0; 4];
        self.cards.rects.iter().for_each(|(c, r)| share[*c as usize] = r[3].max(1.0));
        let both = ra[3] + rb[3];
        let least = 120.0f32.min(both / 2.0);
        share[a as usize] = (y - GAP / 2.0 - ra[1]).clamp(least, both - least);
        share[b as usize] = both - share[a as usize];
        self.cards.share = Some(share);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_share_the_column() {
        let r = [100.0, 60.0, 400.0, 708.0];
        assert_eq!(stack(&[Card::Term], [1.0, 1.0, 1.3, 1.0], r), [(Card::Term, r)]);
        let two = stack(&[Card::Web, Card::Term], [9.0, 9.0, 3.0, 1.0], r);
        assert_eq!(two, [(Card::Web, [100.0, 60.0, 400.0, 525.0]), (Card::Term, [100.0, 593.0, 400.0, 175.0])]);
        assert!(stack(&[], [1.0; 4], r).is_empty());
    }
}
