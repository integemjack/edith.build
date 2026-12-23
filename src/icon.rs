//! 小图标：24×24 的线条，描成蒙版，和文字画在同一层（颜色、裁剪跟着字走）。

use swash::zeno::{Cap, Join, Mask, PathData, Stroke, Transform};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Gear,
    Robot,
    Chip,
    Brain,
    Puzzle,
    Sparkles,
    Close,
    Compose,
    Minimize,
    Maximize,
    Restore,
    Up,
}

pub const ALL: [Icon; 12] =
    [Icon::Gear, Icon::Robot, Icon::Chip, Icon::Brain, Icon::Puzzle, Icon::Sparkles, Icon::Close, Icon::Compose, Icon::Minimize, Icon::Maximize, Icon::Restore, Icon::Up];

impl Icon {
    /// 在字形图集里的编号：公式从 0 往上排，这里从最大的往下
    pub fn id(self) -> u16 {
        u16::MAX - self as u16
    }

    fn path(self) -> &'static str {
        match self {
            Icon::Gear => {
                "M18.5 12A6.5 6.5 0 1 1 5.5 12A6.5 6.5 0 1 1 18.5 12Z M14.6 12A2.6 2.6 0 1 1 9.4 12A2.6 2.6 0 1 1 14.6 12Z \
                 M12 2.6V5.5 M12 18.5V21.4 M2.6 12H5.5 M18.5 12H21.4 M5.4 5.4L7.4 7.4 M16.6 16.6L18.6 18.6 M5.4 18.6L7.4 16.6 M16.6 7.4L18.6 5.4"
            }
            Icon::Robot => "M7 8H17A2.5 2.5 0 0 1 19.5 10.5V16.5A2.5 2.5 0 0 1 17 19H7A2.5 2.5 0 0 1 4.5 16.5V10.5A2.5 2.5 0 0 1 7 8Z M12 4.4V8 M9.3 12V14 M14.7 12V14 M2.4 12.4V15 M21.6 12.4V15",
            Icon::Chip => {
                "M8 6H16A2 2 0 0 1 18 8V16A2 2 0 0 1 16 18H8A2 2 0 0 1 6 16V8A2 2 0 0 1 8 6Z M10 10H14V14H10Z \
                 M9.5 3V6 M14.5 3V6 M9.5 18V21 M14.5 18V21 M3 9.5H6 M3 14.5H6 M18 9.5H21 M18 14.5H21"
            }
            Icon::Brain => {
                "M12 6A3 3 0 0 0 6.3 6.6A3.4 3.4 0 0 0 4 11.6A3.5 3.5 0 0 0 5.6 17.2A3.3 3.3 0 0 0 12 18Z \
                 M12 6A3 3 0 0 1 17.7 6.6A3.4 3.4 0 0 1 20 11.6A3.5 3.5 0 0 1 18.4 17.2A3.3 3.3 0 0 1 12 18Z \
                 M12 10.2A2.6 2.6 0 0 1 8.8 9 M12 14.8A3 3 0 0 0 8 13.6 M12 10.2A2.6 2.6 0 0 0 15.2 9 M12 14.8A3 3 0 0 1 16 13.6"
            }
            Icon::Puzzle => {
                "M5 8.5H9.2A2.3 2.3 0 1 1 13.4 8.5H17.5V12.4A2.3 2.3 0 1 1 17.5 16.6V20.5H5V16.4A2.2 2.2 0 1 0 5 12.4Z"
            }
            Icon::Sparkles => {
                "M10.5 4.5C11.3 9.6 13.4 11.7 18.5 12.5C13.4 13.3 11.3 15.4 10.5 20.5C9.7 15.4 7.6 13.3 2.5 12.5C7.6 11.7 9.7 9.6 10.5 4.5Z M19 2.5V7.5 M16.5 5H21.5"
            }
            Icon::Close => "M6 6L18 18 M18 6L6 18",
            Icon::Compose => "M12.5 5H7A2 2 0 0 0 5 7V17A2 2 0 0 0 7 19H17A2 2 0 0 0 19 17V11.5 M10 14L10.7 11.2L18 3.9L20.1 6L12.8 13.3Z",
            Icon::Up => "M12 19V5.5 M6 11.5L12 5.5L18 11.5",
            Icon::Minimize => "M5 12H19",
            Icon::Maximize => "M6 6H18V18H6Z",
            Icon::Restore => "M5 8.5H15.5V19H5Z M8.5 8.5V5H19V15.5H15.5",
        }
    }

    /// 描成 w×h 个像素
    pub fn mask(self, w: usize, h: usize) -> Vec<u8> {
        let k = w as f32 / 24.0;
        let at = Transform::scale(k, k);
        let path: Vec<_> = self.path().commands().map(|c| c.transform(&at)).collect();
        let mut out = vec![0u8; w * h];
        let mut line = Stroke::new(1.7 * k);
        line.cap(Cap::Round).join(Join::Round);
        Mask::new(&path[..]).size(w as u32, h as u32).style(line).render_into(&mut out, None);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_draws_inside_its_box() {
        for icon in ALL {
            let (n, m) = (48, icon.mask(48, 48));
            let ink = m.iter().filter(|v| **v > 128).count();
            assert!((60..1400).contains(&ink), "{icon:?} 只有 {ink} 个点");
            let rim = (0..n).flat_map(|i| [m[i], m[(n - 1) * n + i], m[i * n], m[i * n + n - 1]]).max();
            assert_eq!(rim, Some(0), "{icon:?} 画到框外面去了");
        }
    }
}
