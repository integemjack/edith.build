//! 对话最后面的卡片：另开出去的、等批准的、问你的、要密钥的、可以接着做的。跟着对话一起滚，不占输入框上面的地方。
//! 助手页的也一样（aide.rs）。
//!
//! 多高要先知道（对话排版时给它留地方），所以每张卡片的函数都走两遍：没说摆在哪的只回多高，说了的才画。

use crate::look;
use super::*;

/// 离上面多远
const GAP: f32 = 4.0;

/// 摆在哪：左上角、看得见的范围（左、上、右、下）。None 是在量高
pub type Seat = Option<([f32; 2], [f32; 4])>;

/// 卡片的底；在量高的回 None
pub fn plate(seat: Seat, w: f32, h: f32, bg: u32, quads: &mut Vec<Quad>) -> Option<(f32, f32, [f32; 4])> {
    let ([x, y], clip) = seat?;
    quads.push(Quad::fill([x, y, w, h], bg, 16.0, clip));
    Some((x, y, clip))
}

impl State {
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
        self.draw_approval(w, seat, quads).or_else(|| self.draw_quiz(w, seat, quads)).or_else(|| self.draw_next(w, seat, quads)).unwrap_or(0.0)
    }

    /// 排版前：给它留多高
    pub fn seat_inset(&mut self, list: [f32; 4], shown: bool) {
        let high = if shown { self.inset(chat::column(list)[1], None, &mut Vec::new()) } else { 0.0 };
        self.chat.low = if high > 0.0 { GAP + high + 10.0 } else { 0.0 };
    }

    /// 画在最后一条（和它下面那排按钮、在干什么）下面
    pub fn draw_inset(&mut self, list: [f32; 4], quads: &mut Vec<Quad>) {
        let clip = [list[0], list[1], list[0] + list[2], list[1] + list[3]];
        if let Some([x, y]) = self.chat.end.map(|[x, y]| [x, y + self.chat.foot + GAP]).filter(|e| self.chat.low > 0.0 && e[1] < clip[3]) {
            self.inset(chat::column(list)[1], Some(([x, y], clip)), quads);
        }
    }

    /// 卡片右上角的关闭；返回它的左边
    pub fn close_sign(&mut self, right: f32, y: f32, hit: Hit, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        self.corner_in(right - 8.0, y + 6.0, "关闭", hit, look::DIM, clip, quads)
    }
}
