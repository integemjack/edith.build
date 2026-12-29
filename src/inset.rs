//! 对话最后面的卡片：另开出去的、等批准的、问你的、要密钥的、停在半路的、可以接着做的。跟着对话一起滚，不占输入框上面的地方。
//! 都不填底色，只有一圈边。
//! 助手页的也一样（aide.rs）。
//!
//! 多高要先知道（对话排版时给它留地方），所以每张卡片的函数都走两遍：没说摆在哪的只回多高，说了的才画。

use crate::look;
use super::*;

/// 离上面多远、离下面「正在处理」多远
const GAP: f32 = 8.0;
const LOW: f32 = 6.0;

/// 摆在哪：左上角、看得见的范围（左、上、右、下）。None 是在量高
pub type Seat = Option<([f32; 2], [f32; 4])>;

/// 关掉的「停在半路」记成什么：第几条；改了重发、再试的是另一次
fn stopped(at: usize, tries: usize) -> String {
    format!("停在 {at}.{tries}")
}

/// 最后一条下面留多高：离卡片（没有卡片就是「正在处理」）多远，它们一共多高
fn room(lead: f32, cards: f32, doing: f32, over: bool) -> (f32, f32) {
    let carded = cards > 0.0;
    // 卡片贴着说它的那条
    let foot = if over { chat::MSG_GAP } else if carded { 0.0 } else { lead };
    let rest = match () {
        // 卡片在最下面的，离输入框再远一点
        _ if doing == 0.0 && carded => 4.0,
        // 刚说完：下面一共还留那么多，不然整页往下一沉
        _ if doing == 0.0 && over => (lead + doing::HIGH - foot).max(0.0),
        _ => doing,
    };
    (foot, cards + rest)
}

impl State {
    /// 卡片的边；在量高的回 None
    pub fn plate(&self, seat: Seat, w: f32, h: f32, quads: &mut Vec<Quad>) -> Option<(f32, f32, [f32; 4])> {
        let ([x, y], clip) = seat?;
        quads.push(gfx::ring([x, y, w, h], self.scale(), 16.0, clip));
        Some((x, y, clip))
    }

    fn inset(&mut self, w: f32, seat: Seat, quads: &mut Vec<Quad>) -> f32 {
        // 从卡片另开出去的在上面，这会儿要你看的在下面
        let kids = self.draw_kids(w, seat, quads);
        let below = kids + if kids > 0.0 { 8.0 } else { 0.0 };
        let card = self.last_card(w, seat.map(|([x, y], clip)| ([x, y + below], clip)), quads);
        if card > 0.0 { below + card } else { kids }
    }

    fn last_card(&mut self, w: f32, seat: Seat, quads: &mut Vec<Quad>) -> f32 {
        if self.at_aide() {
            return self.draw_aide_card(w, seat, quads);
        }
        let card = self.draw_approval(w, seat, quads).or_else(|| self.draw_quiz(w, seat, quads));
        card.or_else(|| self.draw_stopped(w, seat, quads)).or_else(|| self.draw_next(w, seat, quads)).unwrap_or(0.0)
    }

    /// 上一轮停在半路、没做成：第几句、记成什么、做了一些没有、该先去改的模型。正在改前面一句的、关掉了的没有
    fn halted(&self) -> Option<(usize, String, bool, Option<usize>)> {
        let (at, begun, model) = self.brain.failed().filter(|_| self.editing.is_none())?;
        let key = stopped(at, self.brain.tries(at));
        (!self.kept.borrow().closed(self.brain.current()?, &key)).then_some((at, key, begun, model))
    }

    /// 接着做、再试一次；密钥、地址不对的先去改模型
    fn draw_stopped(&mut self, w: f32, seat: Seat, quads: &mut Vec<Quad>) -> Option<f32> {
        let (at, _, begun, model) = self.halted()?;
        let h = 109.0;
        let Some((x, y, clip)) = self.plate(seat, w, h, quads) else { return Some(h) };
        let left = self.close_sign(x + w, y, Hit::StoppedDrop, clip, quads);
        if begun && self.brain.broke_off() {
            self.gear(left, y, clip, quads);
        }
        let (title, says) = if begun { ("停在半路了", "做过的都留着，从停下的地方接着做") } else { ("没做成", "这句还没开始做，再发一次") };
        let says = if model.is_some() { "先改好模型的设置，再试才有用" } else { says };
        self.words(title, 12.0, false, x + 14.0, y + 13.0, w - 90.0, clip, look::DIM);
        self.words(says, 14.0, false, x + 14.0, y + 40.0, w - 28.0, clip, look::INK);
        let again = if begun { ("接着做", Hit::GoOn) } else { ("再试一次", Hit::Retry(at)) };
        let mut right = x + w - 14.0;
        let first = model.map(|i| ("改模型", Hit::Serve(services::Do::Of(i))));
        for (i, (label, hit)) in first.into_iter().chain([again]).enumerate() {
            let (bg, fg) = if i == 0 { (look::ACCENT, look::BG) } else { (look::FILL2, look::INK) };
            right -= self.button_w(label, hit, bg);
            self.button_in(right, y + h - 38.0, label, bg, fg, hit, clip, quads);
            right -= 8.0;
        }
        Some(h)
    }

    /// 从停下的地方接着做
    pub fn pick_up(&mut self) {
        self.chat.at_bottom = true;
        self.brain.send("接着做".into(), false);
    }

    /// 停在半路的那张还开着、是 EDITH 没了断的
    pub fn torn(&self) -> bool {
        self.brain.broke_off() && self.halted().is_some_and(|(_, _, begun, _)| begun)
    }

    /// 先不接着做：记着，关了再开也不再弹
    pub fn drop_stopped(&mut self) {
        if let (Some((_, key, ..)), Some(id)) = (self.halted(), self.brain.current().map(str::to_string)) {
            self.kept.borrow_mut().close(&id, &key);
        }
    }

    /// 排版前：给卡片、「正在处理」留多高
    pub fn seat_inset(&mut self, list: [f32; 4], shown: bool) {
        let w = chat::column(list)[1];
        let high = if shown { self.inset(w, None, &mut Vec::new()) } else { 0.0 };
        self.chat.cards = if high > 0.0 { GAP + high + LOW } else { 0.0 };
        let doing = if shown { self.seat_doing(w) } else { 0.0 };
        // 会话说完了，最后一条下面有一排按钮
        let over = !self.at_aide() && !self.brain.generating();
        // 「正在处理」摆在它跑完了会落进对话的地方：到时候原地不动
        let lead = self.chat.lead(if self.at_aide() { self.aide.apart() } else { !over && self.brain.not_yet() });
        (self.chat.foot, self.chat.low) = room(lead, self.chat.cards, doing, over);
    }

    /// 画在最后一条（和它下面那排按钮）下面，「正在处理」在它下面
    pub fn draw_inset(&mut self, list: [f32; 4], quads: &mut Vec<Quad>) {
        let clip = [list[0], list[1], list[0] + list[2], list[1] + list[3]];
        if let Some([x, y]) = self.chat.end.map(|[x, y]| [x, y + self.chat.foot + GAP]).filter(|e| self.chat.cards > 0.0 && e[1] < clip[3]) {
            self.inset(chat::column(list)[1], Some(([x, y], clip)), quads);
        }
    }

    /// 卡片右上角的关闭；返回它的左边
    pub fn close_sign(&mut self, right: f32, y: f32, hit: Hit, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        self.corner_in(right - 8.0, y + 6.0, "关闭", hit, look::DIM, clip, quads)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_moves_when_a_turn_ends() {
        let high = doing::HIGH;
        // 最后是话的、是一行操作的、什么都没说的：说完前后，下面一共留得一样多
        for lead in [12.0, 2.0, 0.0] {
            let (going, over) = (room(lead, 0.0, high, false), room(lead, 0.0, 0.0, true));
            assert_eq!((going.0, going.0 + going.1), (lead, over.0 + over.1));
            // 说完了派出去的还在干：摆在按钮下面，就是下一段开始的地方
            assert_eq!(room(lead, 0.0, high, true), (chat::MSG_GAP, high));
        }
        // 有卡片：在干的时候贴着上面那条，说完了让开那排按钮；在最下面的离输入框远一点
        assert_eq!([room(12.0, 90.0, high, false), room(12.0, 90.0, 0.0, true)], [(0.0, 90.0 + high), (chat::MSG_GAP, 94.0)]);
    }
}
