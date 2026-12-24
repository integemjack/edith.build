//! 配色：三套护眼的，浅色 / 深色跟着系统（五个底色同 Friday 的 ColorTheme.swift、Theme.qml），别的颜色都从这五个和几个信号色混出来。
//! 界面里写的是角色（下面的常量），画的时候才换成颜色；换配色时已经排好的字要重排（颜色记在字上）。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// 角色的编号从这里起（真颜色只有低 24 位）
const ROLE: u32 = 1 << 24;

macro_rules! roles {
    ($($name:ident),*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        enum Index { $($name),*, Count }
        $(pub const $name: u32 = ROLE | Index::$name as u32;)*
    };
}

roles!(
    BG, SIDE, INK, ACCENT, // 底、侧边栏、正文、强调
    SOFT, DIM, FAINT, // 次一等的字，越来越淡
    FILL1, FILL2, FILL3, // 块、按钮、按钮选着 / 边框
    TINT1, TINT2, TINT, SELECT, HEAD, // 掺了强调色的：卡片、卡片里的行、主要按钮、选中的字、工具行的字
    GREEN, RED, AMBER, BLUE, VIOLET, YELLOW, CYAN, MAIN, // 信号色、代码着色、时间线
    GREEN_LINE, RED_LINE, AMBER_BG, GREEN_BG, RED_BG // 改动的行、提醒的卡片、按钮
);
const COUNT: usize = Index::Count as usize;

/// (记下的名字, 显示的名字, 说明, 浅色, 深色)；颜色依次是 底、侧边栏、正文、强调
type Scheme = (&'static str, &'static str, &'static str, [u32; 4], [u32; 4]);
pub const SCHEMES: [Scheme; 3] = [
    ("paper", "纸张暖灰", "米黄纸色的侧边栏，深色是暖炭灰", [0xFFFFFF, 0xF9F7F3, 0x171613, 0xA85C33], [0x100F0E, 0x1F1E1B, 0xEDEAE5, 0xD08A5E]),
    ("neutral", "中性灰", "不偏色，蓝色强调", [0xFFFFFF, 0xF6F6F5, 0x161616, 0x2F6FC6], [0x0F1011, 0x1E1F21, 0xE7E7E9, 0x5C95E0]),
    ("sage", "灰绿护眼", "淡灰绿的侧边栏，最安静", [0xFFFFFF, 0xF3F5F1, 0x141814, 0x2F7A5B], [0x0D1010, 0x1B201E, 0xE5EAE7, 0x5DB08C]),
];

static DAY: [AtomicU32; COUNT] = [const { AtomicU32::new(0) }; COUNT];
/// 同一套的深色：3D 总览、看大图的底一直是黑的
static NIGHT: [AtomicU32; COUNT] = [const { AtomicU32::new(0) }; COUNT];
static DARK: AtomicBool = AtomicBool::new(false);

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let one = |s: u32| {
        let (a, b) = ((a >> s & 255) as f32, (b >> s & 255) as f32);
        ((a + (b - a) * t).round() as u32) << s
    };
    one(16) | one(8) | one(0)
}

fn table(scheme: &Scheme, dark: bool) -> [u32; COUNT] {
    let [bg, side, ink, accent] = if dark { scheme.4 } else { scheme.3 };
    let [green, red, amber, blue, violet, yellow, cyan, main] = match dark {
        true => [0x8CCB9B, 0xE58A7E, 0xE0A050, 0x5AA9FF, 0xB9A2F5, 0xFFD166, 0x86C5C9, 0xF1D9A6],
        false => [0x2B7A4B, 0xB43A2E, 0x96600A, 0x2A6BC4, 0x7650C0, 0x7F6500, 0x17737F, 0x8A5A2B],
    };
    let ink_on = |t| mix(bg, ink, t);
    let on = |c, t| mix(bg, c, t);
    // 白底上灰块显得重，淡一点
    let fill = |t: f32| ink_on(if dark { t } else { t * 0.75 });
    [
        bg, side, ink, accent,
        ink_on(0.82), ink_on(0.64), ink_on(0.5),
        fill(0.07), fill(0.11), fill(0.18),
        on(accent, 0.1), on(accent, 0.18), on(accent, 0.32), on(accent, 0.45), mix(ink_on(0.64), accent, 0.4),
        green, red, amber, blue, violet, yellow, cyan, main,
        on(green, 0.16), on(red, 0.16), on(amber, 0.12), on(green, 0.35), on(red, 0.35),
    ]
}

/// 换上一套（认不出的名字用第一套）
pub fn put_on(name: &str, dark: bool) {
    let scheme = SCHEMES.iter().find(|s| s.0 == name).unwrap_or(&SCHEMES[0]);
    for (to, dark) in [(&DAY, dark), (&NIGHT, true)] {
        to.iter().zip(table(scheme, dark)).for_each(|(slot, c)| slot.store(c, Relaxed));
    }
}

/// 这一段里都用深色的（底一直是黑的那几处）
pub fn at_night<T>(draw: impl FnOnce() -> T) -> T {
    let before = DARK.swap(true, Relaxed);
    let out = draw();
    DARK.store(before, Relaxed);
    out
}

/// 现在穿的是深色的
pub fn dark() -> bool {
    hex(BG) >> 8 & 255 < 128
}

/// 侧边栏的底盖住后面多少：微微透一点，字照样清楚
pub fn sheer() -> f32 {
    if dark() { 0.72 } else { 0.55 }
}

/// 铺在微透的底上的块、线：和 FILL1 / FILL2 / FILL3 差不多深，也透（正文色盖一层，盖多少）
pub fn veil(fill: u32) -> f32 {
    let all = if dark() { [0.01, 0.018, 0.04] } else { [0.06, 0.09, 0.16] };
    all[(fill - FILL1) as usize]
}

/// 正文色在底上盖 a 那么多是什么颜色：按编码后的颜色算，和系统控件一样深浅
pub fn faded(a: f32) -> u32 {
    let (bg, ink) = (hex(BG), hex(INK));
    [16, 8, 0].iter().fold(0, |all, s| {
        let part = |c: u32| ((c >> s) & 255) as f32;
        all | ((part(bg) + (part(ink) - part(bg)) * a).round() as u32) << s
    })
}

/// 角色换成颜色；本来就是颜色的不动
pub fn hex(c: u32) -> u32 {
    if c < ROLE {
        return c;
    }
    let table = if DARK.load(Relaxed) { &NIGHT } else { &DAY };
    table[(c - ROLE) as usize].load(Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG 对比度
    fn contrast(a: u32, b: u32) -> f32 {
        let light = |c: u32| {
            let [r, g, b, _] = crate::gfx::rgba(c, 1.0);
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn words_are_readable_in_every_scheme() {
        let at = |t: &[u32; COUNT], role: u32| t[(role - ROLE) as usize];
        for scheme in &SCHEMES {
            for dark in [false, true] {
                let t = table(scheme, dark);
                let check = |fg: u32, bg: u32, least: f32| {
                    let c = contrast(at(&t, fg), at(&t, bg));
                    assert!(c >= least, "{} 深色={dark} 角色 {} 在 {} 上只有 {c:.2}", scheme.0, fg - ROLE, bg - ROLE);
                };
                for bg in [BG, SIDE, FILL1, FILL2, TINT1, AMBER_BG] {
                    check(INK, bg, 7.0);
                    check(SOFT, bg, 6.0);
                }
                for bg in [TINT, GREEN_BG, RED_BG, FILL3, SELECT] {
                    check(INK, bg, 4.5);
                }
                for role in [DIM, ACCENT, HEAD, GREEN, RED, AMBER, BLUE, VIOLET, YELLOW, CYAN, MAIN] {
                    check(role, BG, 4.5);
                    check(role, SIDE, 4.2);
                }
                check(FAINT, BG, 3.0);
            }
        }
    }
}
