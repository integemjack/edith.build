//! 从哪里开始：还没打开目录时、带会话走时选地方的那页，和空着的对话上那几个最近的目录（同 Friday 的）。

use std::time::{Duration, Instant};

use crate::gfx::{NO_CLIP, Quad};
use crate::icon::Icon;
use crate::machines;
use crate::pages::{Kind, Page};
use crate::places::{Place, titles};
use crate::shapes::{Shape, Sign};
use crate::text::Src;
use crate::{Hit, State, look};

/// 空着的对话上最多列几个
const FEW: usize = 4;
const CHIP: f32 = 46.0;
/// 没人碰窗口，中间的环再动多久就歇着
const AWAKE: Duration = Duration::from_secs(120);

impl State {
    /// 有人动了鼠标、键盘
    pub fn stir(&mut self) {
        if self.stirred.elapsed() >= AWAKE {
            self.window.request_redraw();
        }
        self.stirred = Instant::now();
    }

    pub fn pick_place(&mut self) {
        self.page = Some(Page::new(Kind::Place { give: None }));
    }

    /// 在第几台机器上选目录
    pub fn look_on(&mut self, i: usize) {
        if let Some(m) = machines::all().get(i) {
            self.open_folders(&m.host, &self.last_on(&m.host).map_or("~".into(), |p| p.dir));
        }
    }

    pub fn draw_places(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        if self.give_found() {
            return self.draw_give(area, quads);
        }
        let clip = [area[0], area[1], area[0] + area[2], area[1] + area[3]];
        let give = self.give_note();
        let (title, note) = match give {
            Some(_) => ("带到哪里", "选那边的目录，没有的会建一个；带之前先看要带什么"),
            None => ("打开一个目录", "EDITH 在这个目录里读写文件、跑命令；会话也存在那台机器上"),
        };
        let (x, w, y) = self.draw_head(area, 600.0, title, note, quads);
        let mut y = self.draw_page_error(x, y, w) + if self.brain.page_error.is_empty() { 0.0 } else { 14.0 };
        if let Some(note) = give.filter(|note| !note.is_empty()) {
            self.words(note, 13.0, false, x, y, w, clip, look::DIM);
            return;
        }
        // 这台电脑、记着的几台、加一台
        let names: Vec<String> = machines::all().iter().map(|m| format!("{} 上的", m.title())).collect();
        let mut all = vec![("这台电脑上的", look::TINT, Hit::Browse)];
        all.extend(names.iter().enumerate().map(|(i, n)| (n.as_str(), look::FILL2, Hit::Host(i))));
        all.push(("添加远程机器", look::FILL2, Hit::Machine(machines::Do::Add)));
        let mut bx = x;
        for (label, fill, hit) in all {
            if bx > x && bx + self.button_w(label, hit, fill) > x + w {
                (bx, y) = (x, y + 34.0);
            }
            bx += self.button(bx, y, label, fill, look::INK, hit, quads)[2] + 6.0;
        }
        y += 50.0;
        if self.places.recent.is_empty() {
            return;
        }
        self.words("最近", 13.0, true, x, y, w, clip, look::SOFT);
        y += 26.0;
        let top = y;
        let clip = [clip[0], top, clip[2], clip[3] - 12.0];
        let all: Vec<(usize, Place)> = self.places.recent.iter().cloned().enumerate().filter(|(_, p)| give.is_none() || self.place.as_ref() != Some(p)).collect();
        y -= self.scrolled(top, clip[3], all.len() as f32 * CHIP);
        for (i, p) in all {
            let r = [x - 10.0, y, w + 20.0, CHIP - 2.0];
            y += CHIP;
            if r[1] + r[3] <= top || r[1] >= clip[3] {
                continue;
            }
            let over = self.over(r) && self.mouse.1 >= top && self.mouse.1 < clip[3];
            if over {
                quads.push(Quad::fill(r, look::FILL2, 10.0, clip));
            }
            self.words(&p.name(), 14.0, false, x, r[1] + 4.0, w - 40.0, clip, look::INK);
            self.words(&p.detail(), 11.5, false, x, r[1] + 25.0, w - 40.0, clip, look::FAINT);
            self.hit_in(r, clip, Hit::Recent(i));
            if over {
                self.text.push(Src::Icon(Icon::Close, 16), x + w - 18.0, r[1] + 14.0, clip, look::DIM);
                self.hit_in([x + w - 26.0, r[1] + 6.0, 32.0, 32.0], clip, Hit::Forget(i));
            }
        }
    }

    /// 还没说话：问一句，下面几个最近的目录，点一个换过去（现在这个打着勾）
    pub fn draw_empty(&mut self, [x, y, w, h]: [f32; 4], quads: &mut Vec<Quad>) {
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        let mut dirs: Vec<(usize, Place)> = self.places.recent.iter().cloned().enumerate().filter(|(_, p)| p.host == host).take(FEW).collect();
        // 只有现在这一个：没什么可换的；子会话跟着主会话
        if dirs.len() < 2 || w < 280.0 || self.brain.parent().is_some() {
            dirs.clear();
        }
        let two = w >= 560.0;
        let wide = if two { (w - 64.0).min(560.0) } else { (w - 48.0).min(320.0) };
        let rows = if two { dirs.len().div_ceil(2) } else { dirs.len() };
        // 中间的图标：我们自己的环，立体的，一直在动。地方小就小一点
        let ring = if h >= 260.0 { 84.0 } else { 40.0 };
        let head = ring + 50.0;
        let tall = head + if rows > 0 { 22.0 + rows as f32 * (CHIP + 8.0) } else { 0.0 };
        if h < 90.0 {
            return;
        }
        // 放不下的只留那句
        if tall > h {
            dirs.clear();
        }
        let tall = if dirs.is_empty() { head } else { tall };
        let (mid, mut y) = (x + w / 2.0, y + ((h - tall) * 0.45).max(0.0));
        let awake = self.stirred.elapsed() < AWAKE;
        if awake {
            self.wake_by(self.stirred + AWAKE);
        }
        self.shapes.put("home", Sign { shape: Shape::Home, run: awake, bad: false }, [mid - ring / 2.0, y, ring, ring], NO_CLIP, 1.0);
        y += ring + 12.0;
        let (k, lw, _) = self.text.label("有什么可以帮你？", 20.0, true, None);
        self.text.push(Src::Label(k), mid - lw / 2.0, y, NO_CLIP, look::INK);
        y += 54.0;
        let (left, one) = (mid - wide / 2.0, if two { (wide - 8.0) / 2.0 } else { wide });
        let named = titles(&dirs.iter().map(|d| d.1.clone()).collect::<Vec<_>>());
        for (n, ((i, p), title)) in dirs.into_iter().zip(named).enumerate() {
            let (col, row) = if two { (n % 2, n / 2) } else { (0, n) };
            let r = [left + col as f32 * (one + 8.0), y + row as f32 * (CHIP + 8.0), one, CHIP];
            let on = self.place.as_ref() == Some(&p);
            quads.push(Quad::fill(r, if self.over(r) && !on { look::FILL2 } else { look::FILL1 }, 10.0, NO_CLIP));
            let (icon, color) = if on { (Icon::Check, look::ACCENT) } else { (Icon::Folder, look::SOFT) };
            self.text.push(Src::Icon(icon, 16), r[0] + 13.0, r[1] + 15.0, NO_CLIP, color);
            self.words(&title, 13.5, false, r[0] + 40.0, r[1] + 5.0, one - 52.0, NO_CLIP, look::INK);
            self.words(&p.brief(34), 11.5, false, r[0] + 40.0, r[1] + 25.0, one - 52.0, NO_CLIP, look::FAINT);
            self.picked(r, on);
            self.hits.push((r, Hit::Recent(i)));
        }
    }
}
