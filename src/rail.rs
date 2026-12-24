//! 滚动条：对话、会话列表、各页、助手的会话、终端、文件卡片都是这一根。能拖，点空的地方跳过去。

use winit::event::MouseButton;

use crate::gfx::{Quad, rgba};
use crate::{Hold, State, look};

/// 哪一块的
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Of {
    Side,
    Page,
    Chat,
    Board,
    Term,
    /// 文件卡片的单子、看着的文件
    Files,
    File,
    /// 智能体卡片的列表
    Agents,
}

/// 从右边往左多宽算在它上面
const NEAR: f32 = 14.0;

#[derive(Clone, Copy, Debug)]
pub struct Rail {
    pub of: Of,
    top: f32,
    bottom: f32,
    right: f32,
    /// 看得见的多高、一共多高、滚到哪了
    view: f32,
    total: f32,
    at: f32,
}

impl Rail {
    /// 滑块多长、上沿在哪；一屏放得下就没有
    fn thumb(&self) -> Option<(f32, f32)> {
        let (track, most) = (self.bottom - self.top - 4.0, self.total - self.view);
        if most < 1.0 || track < 40.0 {
            return None;
        }
        let long = (track * self.view / self.total).max(28.0);
        Some((long, self.top + 2.0 + (track - long) * (self.at / most).clamp(0.0, 1.0)))
    }

    /// 滑块上沿挪到 y：滚到几分之几
    fn part(&self, long: f32, y: f32) -> f32 {
        ((y - self.top - 2.0) / (self.bottom - self.top - 4.0 - long).max(1.0)).clamp(0.0, 1.0)
    }
}

impl State {
    /// 记下一根，等 draw_rails 画。range：上、下、右边
    pub fn rail(&mut self, of: Of, [top, bottom, right]: [f32; 3], view: f32, total: f32, at: f32) {
        self.rails.push(Rail { of, top, bottom, right, view, total, at });
    }

    pub fn rail_count(&self) -> usize {
        self.rails.len()
    }

    /// 各页的：滚的时候还不知道这页右边到哪
    pub fn seat_rails(&mut self, right: f32) {
        self.rails.iter_mut().filter(|r| r.of == Of::Page && r.right == 0.0).for_each(|r| r.right = right);
    }

    /// 从第 from 根起画上
    pub fn draw_rails(&mut self, from: usize, quads: &mut Vec<Quad>) {
        for r in &self.rails[from..] {
            let Some((long, mut y)) = r.thumb() else { continue };
            let held = match self.hold {
                Hold::Rail(of, grab) if of == r.of => {
                    // 拖着的跟着手走：没排过的段高是估的，边拖边变
                    y = r.top + 2.0 + (r.bottom - r.top - 4.0 - long) * r.part(long, self.mouse.1 - grab);
                    true
                }
                _ => false,
            };
            let hot = held || self.hold == Hold::None && !self.behind && self.rail_at(self.mouse.0, self.mouse.1).is_some_and(|o| o.of == r.of);
            let (wide, color) = if hot { (8.0, rgba(look::INK, if held { 0.42 } else { 0.3 })) } else { (4.0, rgba(look::INK, 0.14)) };
            quads.push(Quad::new(r.right - 3.0 - wide, y, wide, long, color, wide / 2.0, crate::NO_CLIP));
        }
    }

    /// 鼠标在哪根上；设置开着时下面的不算
    pub fn rail_at(&self, x: f32, y: f32) -> Option<Rail> {
        let on = |r: &&Rail| {
            // 会话列表的行贴着右边，让它几点
            let near = if r.of == Of::Side { NEAR - 4.0 } else { NEAR };
            x >= r.right - near && x < r.right && y >= r.top && y < r.bottom && r.thumb().is_some()
        };
        self.rails.iter().rev().filter(|r| !self.in_sheet() || r.of == Of::Page).find(on).copied()
    }

    /// 按在上面了：按着滑块就拖，空的地方先跳过去
    pub fn press_rail(&mut self, button: MouseButton, x: f32, y: f32) -> bool {
        let Some(r) = self.rail_at(x, y).filter(|_| button == MouseButton::Left && self.viewing.is_none()) else { return false };
        let (long, from) = r.thumb().unwrap();
        let grab = if y >= from && y < from + long { y - from } else { long / 2.0 };
        self.hold = Hold::Rail(r.of, grab);
        self.drag_rail(y);
        true
    }

    pub fn drag_rail(&mut self, y: f32) {
        let Hold::Rail(of, grab) = self.hold else { return };
        let Some(r) = self.rails.iter().rev().find(|r| r.of == of).copied() else { return };
        let Some((long, from)) = r.thumb() else { return };
        // 只按下没挪：不动
        if (y - grab - from).abs() < 0.5 {
            return;
        }
        let part = r.part(long, y - grab);
        let to = part * (r.total - r.view);
        match of {
            Of::Side => self.side_scroll = to,
            Of::Page => self.page.iter_mut().for_each(|p| p.scroll = to),
            Of::Chat => self.chat.scroll_to_fraction(part),
            Of::Board => self.aide.board.scroll = to,
            Of::Term => self.scroll_terminal(part),
            Of::Files | Of::File => self.roll_files(of == Of::Files, |_| to),
            Of::Agents => self.roll_roster(|_| to),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_and_drag_agree() {
        let mut r = Rail { of: Of::Page, top: 100.0, bottom: 504.0, right: 300.0, view: 400.0, total: 1600.0, at: 0.0 };
        assert_eq!(r.thumb(), Some((100.0, 102.0)));
        r.at = 1200.0; // 滚到底：滑块贴着底
        assert_eq!(r.thumb(), Some((100.0, 402.0)));
        assert_eq!((r.part(100.0, 402.0), r.part(100.0, 252.0), r.part(100.0, -9.0)), (1.0, 0.5, 0.0));
        r.total = 400.0; // 放得下就没有
        assert_eq!(r.thumb(), None);
        r.total = 1e6; // 很长的也抓得住
        assert_eq!(r.thumb().unwrap().0, 28.0);
    }
}
