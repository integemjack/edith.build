//! 小图标：24×24 的线条，描成蒙版，和文字画在同一层（颜色、裁剪跟着字走）。

use swash::zeno::{Cap, Join, Mask, PathData, Stroke, Transform};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Icon {
    Gear,
    Robot,
    Chip,
    Brain,
    #[default]
    Puzzle,
    Sparkles,
    Close,
    Compose,
    Minimize,
    Maximize,
    Restore,
    Up,
    Back,
    Expand,
    Fold,
    Left,
    Right,
    Down,
    Mic,
    List,
    Chat,
    Terminal,
    Folder,
    Clip,
    Plus,
    Pencil,
    Trash,
    File,
    Eye,
    Refresh,
    Download,
    Stop,
    Pause,
    Play,
    Out,
    Leave,
    Power,
    Copy,
    Link,
    Speaker,
    Branch,
    Undo,
    Pin,
    Star,
    Archive,
    Search,
    Check,
    EyeOff,
    Unpin,
    Bolt,
    Side,
    Globe,
    Key,
    Image,
    Clock,
    More,
    Dock,
    Hand,
    Ask,
    Sort,
    Dots,
    Cut,
    Paste,
    Select,
    Info,
    Warn,
    Computer,
    Server,
    Updown,
    Cloud,
    CloudOff,
}

pub const ALL: [Icon; 71] = [
    Icon::Gear, Icon::Robot, Icon::Chip, Icon::Brain, Icon::Puzzle, Icon::Sparkles, Icon::Close, Icon::Compose, Icon::Minimize, Icon::Maximize,
    Icon::Restore, Icon::Up, Icon::Back, Icon::Expand, Icon::Fold, Icon::Left, Icon::Right, Icon::Down, Icon::Mic, Icon::List, Icon::Chat,
    Icon::Terminal, Icon::Folder, Icon::Clip, Icon::Plus, Icon::Pencil, Icon::Trash, Icon::File, Icon::Eye, Icon::Refresh, Icon::Download, Icon::Stop,
    Icon::Pause, Icon::Play, Icon::Out, Icon::Leave, Icon::Power, Icon::Copy, Icon::Link, Icon::Speaker, Icon::Branch, Icon::Undo, Icon::Pin,
    Icon::Star, Icon::Archive, Icon::Search, Icon::Check, Icon::EyeOff, Icon::Unpin,
    Icon::Bolt,
    Icon::Side, Icon::Globe, Icon::Key, Icon::Image, Icon::Clock, Icon::More, Icon::Dock, Icon::Hand, Icon::Ask, Icon::Sort, Icon::Dots, Icon::Cut, Icon::Paste, Icon::Select, Icon::Info, Icon::Warn,
    Icon::Computer, Icon::Server, Icon::Updown, Icon::Cloud, Icon::CloudOff,
];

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
            Icon::Back => "M19 12H5.5 M11.5 6L5.5 12L11.5 18",
            Icon::Expand => "M6 9.5L12 15.5L18 9.5",
            Icon::Fold => "M6 14.5L12 8.5L18 14.5",
            Icon::Left => "M14.5 6L8.5 12L14.5 18",
            Icon::Right => "M9.5 6L15.5 12L9.5 18",
            Icon::Down => "M12 5V18.5 M6 12.5L12 18.5L18 12.5",
            Icon::Mic => "M12 3.5A3 3 0 0 1 15 6.5V11A3 3 0 0 1 9 11V6.5A3 3 0 0 1 12 3.5Z M5.5 11A6.5 6.5 0 0 0 18.5 11 M12 17.5V20.5",
            Icon::List => "M9 6H20 M9 12H20 M9 18H20 M4.5 6H5 M4.5 12H5 M4.5 18H5",
            Icon::Chat => "M6 5H18A2.5 2.5 0 0 1 20.5 7.5V14A2.5 2.5 0 0 1 18 16.5H11L6.5 20V16.5H6A2.5 2.5 0 0 1 3.5 14V7.5A2.5 2.5 0 0 1 6 5Z",
            Icon::Terminal => "M5.5 4.5H18.5A2 2 0 0 1 20.5 6.5V17.5A2 2 0 0 1 18.5 19.5H5.5A2 2 0 0 1 3.5 17.5V6.5A2 2 0 0 1 5.5 4.5Z M7.5 9L10.5 12L7.5 15 M12.5 15H16.5",
            Icon::Folder => "M3.5 7A2 2 0 0 1 5.5 5H9.5L11.5 7.5H18.5A2 2 0 0 1 20.5 9.5V17A2 2 0 0 1 18.5 19H5.5A2 2 0 0 1 3.5 17Z",
            Icon::Clip => "M18.5 11L11.5 18A4.3 4.3 0 0 1 5.5 12L12.8 4.7A2.85 2.85 0 0 1 16.8 8.7L9.6 15.9A1.45 1.45 0 0 1 7.6 13.9L14 7.5",
            Icon::Plus => "M12 5V19 M5 12H19",
            Icon::Pencil => "M5 19L6 15L15.8 5.2A2.15 2.15 0 0 1 18.8 8.2L9 18Z M13.8 7.2L16.8 10.2",
            Icon::Trash => "M4.5 6.5H19.5 M9 6.5V4.5H15V6.5 M6.5 6.5L7.3 19.5H16.7L17.5 6.5 M10.2 10.5V15.5 M13.8 10.5V15.5",
            Icon::File => "M7 3.5H13.5L18.5 8.5V19A1.5 1.5 0 0 1 17 20.5H7A1.5 1.5 0 0 1 5.5 19V5A1.5 1.5 0 0 1 7 3.5Z M13.5 3.5V8.5H18.5",
            Icon::Globe => "M20 12A8 8 0 1 1 4 12A8 8 0 1 1 20 12Z M4 12H20 M12 4C14.5 6.3 15.8 9 15.8 12C15.8 15 14.5 17.7 12 20C9.5 17.7 8.2 15 8.2 12C8.2 9 9.5 6.3 12 4Z",
            Icon::Eye => "M2.8 12C5 7.8 8.2 5.8 12 5.8C15.8 5.8 19 7.8 21.2 12C19 16.2 15.8 18.2 12 18.2C8.2 18.2 5 16.2 2.8 12Z M14.8 12A2.8 2.8 0 1 1 9.2 12A2.8 2.8 0 1 1 14.8 12Z",
            Icon::Refresh => "M19 12A7 7 0 1 1 16.9 7 M17.5 3.5V7.5H13.5",
            Icon::Download => "M12 4V14.5 M7 10L12 15L17 10 M5 19.5H19",
            Icon::Stop => "M7.5 6H16.5A1.5 1.5 0 0 1 18 7.5V16.5A1.5 1.5 0 0 1 16.5 18H7.5A1.5 1.5 0 0 1 6 16.5V7.5A1.5 1.5 0 0 1 7.5 6Z",
            Icon::Pause => "M8.5 5.5V18.5 M15.5 5.5V18.5",
            Icon::Play => "M8 5.5L18.5 12L8 18.5Z",
            Icon::Out => "M10 6H6.5A1.5 1.5 0 0 0 5 7.5V17.5A1.5 1.5 0 0 0 6.5 19H16.5A1.5 1.5 0 0 0 18 17.5V14 M13.5 4.5H19.5V10.5 M19.5 4.5L11 13",
            Icon::Leave => "M10 5H6.5A1.5 1.5 0 0 0 5 6.5V17.5A1.5 1.5 0 0 0 6.5 19H10 M10 12H20 M15.5 7.5L20 12L15.5 16.5",
            Icon::Power => "M12 3.5V11.5 M7 6.6A7.5 7.5 0 1 0 17 6.6",
            Icon::Copy => "M9 8.5H17.5A1.5 1.5 0 0 1 19 10V18.5A1.5 1.5 0 0 1 17.5 20H9A1.5 1.5 0 0 1 7.5 18.5V10A1.5 1.5 0 0 1 9 8.5Z M4.5 15.5V5.5A1.5 1.5 0 0 1 6 4H15.5",
            Icon::Link => "M10 14A4 4 0 0 0 15.7 14L18.5 11.2A4 4 0 0 0 12.8 5.5L11.5 6.8 M14 10A4 4 0 0 0 8.3 10L5.5 12.8A4 4 0 0 0 11.2 18.5L12.5 17.2",
            Icon::Speaker => "M4 9.5V14.5H7.5L12 18.5V5.5L7.5 9.5Z M15.3 9A4.2 4.2 0 0 1 15.3 15 M17.8 6.3A8 8 0 0 1 17.8 17.7",
            Icon::Branch => "M9.2 5.5A2.2 2.2 0 1 1 4.8 5.5A2.2 2.2 0 1 1 9.2 5.5Z M9.2 18.5A2.2 2.2 0 1 1 4.8 18.5A2.2 2.2 0 1 1 9.2 18.5Z M19.2 7.5A2.2 2.2 0 1 1 14.8 7.5A2.2 2.2 0 1 1 19.2 7.5Z M7 7.7V16.3 M17 9.7C17 13.5 11 11.5 7 14.5",
            Icon::Undo => "M8.5 4.5L4.5 8.5L8.5 12.5 M4.5 8.5H14A5.3 5.3 0 0 1 14 19.1H9",
            Icon::Pin => "M9 4H15 M10 4V10L6.5 14H17.5L14 10V4 M12 14V20.5",
            Icon::Star => "M12 4L14.4 9.2L20 9.9L15.9 13.8L17 19.4L12 16.6L7 19.4L8.1 13.8L4 9.9L9.6 9.2Z",
            Icon::Archive => "M4 5H20V9H4Z M5.5 9V19H18.5V9 M10 12.5H14",
            Icon::Search => "M16 10.5A5.5 5.5 0 1 1 5 10.5A5.5 5.5 0 1 1 16 10.5Z M14.5 14.5L19.5 19.5",
            Icon::Check => "M5 12.5L10 17.5L19 7",
            Icon::EyeOff => "M2.8 12C5 7.8 8.2 5.8 12 5.8C15.8 5.8 19 7.8 21.2 12C19 16.2 15.8 18.2 12 18.2C8.2 18.2 5 16.2 2.8 12Z M14.8 12A2.8 2.8 0 1 1 9.2 12A2.8 2.8 0 1 1 14.8 12Z M4.5 19.5L19.5 4.5",
            Icon::Unpin => "M9 4H15 M10 4V10L6.5 14H17.5L14 10V4 M12 14V20.5 M4.5 4.5L19.5 19.5",
            Icon::Bolt => "M13.5 3.5L6 13.5H11.5L10.5 20.5L18 10.5H12.5Z",
            Icon::Key => "M13 15A4 4 0 1 1 5 15A4 4 0 1 1 13 15Z M11.8 12.2L19.5 4.5 M16 8L18.8 10.8",
            Icon::Image => "M5.5 4.5H18.5A2 2 0 0 1 20.5 6.5V17.5A2 2 0 0 1 18.5 19.5H5.5A2 2 0 0 1 3.5 17.5V6.5A2 2 0 0 1 5.5 4.5Z M10 9.3A1.4 1.4 0 1 1 7.2 9.3A1.4 1.4 0 1 1 10 9.3Z M4.5 17.5L9.5 13L12.5 15.8L16 12L20 16",
            Icon::Clock => "M20 12A8 8 0 1 1 4 12A8 8 0 1 1 20 12Z M12 7.5V12L15 14",
            Icon::More => "M5.6 12A0.6 0.6 0 1 1 4.4 12A0.6 0.6 0 1 1 5.6 12Z M12.6 12A0.6 0.6 0 1 1 11.4 12A0.6 0.6 0 1 1 12.6 12Z M19.6 12A0.6 0.6 0 1 1 18.4 12A0.6 0.6 0 1 1 19.6 12Z",
            Icon::Hand => "M8 12.5V6.4A1.3 1.3 0 0 1 10.6 6.4V11 M10.6 10.5V4.8A1.3 1.3 0 0 1 13.2 4.8V10.5 M13.2 10.8V5.8A1.3 1.3 0 0 1 15.8 5.8V11.5 M15.8 11.5V8.2A1.3 1.3 0 0 1 18.4 8.2V14.5A6 6 0 0 1 12.4 20.5C9.6 20.5 8.4 19.4 7.2 17.4L4.7 13.4A1.3 1.3 0 0 1 6.9 12L8 13.6",
            Icon::Info => "M20.5 12A8.5 8.5 0 1 1 3.5 12A8.5 8.5 0 1 1 20.5 12Z M12 11.2V16.4 M12 7.9V8",
            Icon::Warn => "M10.6 5.2A1.6 1.6 0 0 1 13.4 5.2L20.3 17.1A1.6 1.6 0 0 1 18.9 19.5H5.1A1.6 1.6 0 0 1 3.7 17.1Z M12 10V13.8 M12 16.5V16.6",
            Icon::Computer => "M5.5 4.5H18.5A2 2 0 0 1 20.5 6.5V14A2 2 0 0 1 18.5 16H5.5A2 2 0 0 1 3.5 14V6.5A2 2 0 0 1 5.5 4.5Z M12 16V20 M8 20H16",
            Icon::Cloud => "M7.6 18.5A4.4 4.4 0 0 1 6.9 9.8A5.7 5.7 0 0 1 17.7 10.6A4 4 0 0 1 17.2 18.5Z",
            Icon::CloudOff => "M7.6 18.5A4.4 4.4 0 0 1 6.9 9.8A5.7 5.7 0 0 1 17.7 10.6A4 4 0 0 1 17.2 18.5Z M4.5 4L19.5 20.5",
            Icon::Server => "M6 4H18A2 2 0 0 1 20 6V9.5A2 2 0 0 1 18 11.5H6A2 2 0 0 1 4 9.5V6A2 2 0 0 1 6 4Z M6 12.5H18A2 2 0 0 1 20 14.5V18A2 2 0 0 1 18 20H6A2 2 0 0 1 4 18V14.5A2 2 0 0 1 6 12.5Z M7.5 7.75H7.6 M7.5 16.25H7.6 M12 7.75H16.5 M12 16.25H16.5",
            Icon::Updown => "M7.5 9.5L12 5L16.5 9.5 M7.5 14.5L12 19L16.5 14.5",
            Icon::Ask => "M20.5 12A8.5 8.5 0 1 1 3.5 12A8.5 8.5 0 1 1 20.5 12Z M9.4 9.6A2.7 2.7 0 1 1 13.3 11.9C12.4 12.4 12 12.9 12 13.8 M12 16.9V17",
            Icon::Sort => "M4 7H20 M7 12H17 M10 17H14",
            Icon::Cut => "M8.5 6A2.5 2.5 0 1 1 3.5 6A2.5 2.5 0 1 1 8.5 6Z M8.5 18A2.5 2.5 0 1 1 3.5 18A2.5 2.5 0 1 1 8.5 18Z M20 4L8.1 15.9 M14.5 14.5L20 20 M8.1 8.1L12 12",
            Icon::Paste => "M9 4.5H7A2 2 0 0 0 5 6.5V19A2 2 0 0 0 7 21H17A2 2 0 0 0 19 19V6.5A2 2 0 0 0 17 4.5H15 M9 3H15V6.5H9Z",
            Icon::Select => "M4 7V6A2 2 0 0 1 6 4H7 M10.5 4H13.5 M17 4H18A2 2 0 0 1 20 6V7 M20 10.5V13.5 M20 17V18A2 2 0 0 1 18 20H17 M13.5 20H10.5 M7 20H6A2 2 0 0 1 4 18V17 M4 13.5V10.5 M8.5 12L11 14.5L15.5 9.5",
            Icon::Dots => "M12.6 5A0.6 0.6 0 1 1 11.4 5A0.6 0.6 0 1 1 12.6 5Z M12.6 12A0.6 0.6 0 1 1 11.4 12A0.6 0.6 0 1 1 12.6 12Z M12.6 19A0.6 0.6 0 1 1 11.4 19A0.6 0.6 0 1 1 12.6 19Z",
            Icon::Dock => "M5.5 5H18.5A2 2 0 0 1 20.5 7V17A2 2 0 0 1 18.5 19H5.5A2 2 0 0 1 3.5 17V7A2 2 0 0 1 5.5 5Z M14.5 5V19",
            Icon::Side => "M5.5 5H18.5A2 2 0 0 1 20.5 7V17A2 2 0 0 1 18.5 19H5.5A2 2 0 0 1 3.5 17V7A2 2 0 0 1 5.5 5Z M9.5 5V19",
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
