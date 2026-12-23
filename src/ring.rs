//! 不用鼠标：Tab、⇧Tab 在能点的地方之间走，回车、空格就是在那里点一下。
//! 走到哪，就当鼠标停在哪——停上去才出来的按钮、图标的说明都照样有；真的鼠标一动就还给它。

use std::ops::Range;

use winit::keyboard::{Key, NamedKey};

use crate::gfx::{rgba, Quad, NO_CLIP};
use crate::{inside, look, Hit, State};

pub struct Ring {
    hit: Hit,
    /// 当鼠标停在这
    at: (f32, f32),
    /// 真的鼠标在哪
    from: (f32, f32),
    /// 那个按钮还在；没了的话下次从离它最近的接着走
    live: bool,
}

/// 能滚的一块：里面是哪几个，上下还有没有
pub struct Zone {
    pub hits: Range<usize>,
    pub top: f32,
    pub bottom: f32,
    pub up: bool,
    pub down: bool,
    /// 会话列表；不是就是开着的那页
    pub side: bool,
}

/// 到了这块的头，滚一段再接着走
pub struct Next {
    back: bool,
    side: bool,
    /// 刚走进来的：从头一个开始
    fresh: bool,
}

const ROLL: f32 = 120.0;

fn is_field(hit: Hit) -> bool {
    matches!(hit, Hit::Field(_) | Hit::Composer)
}

/// 点在哪能点着第 i 个：压在上面的（行里的小按钮）要让开。输入框点在右头，光标落在末尾
fn spot(hits: &[([f32; 4], Hit)], i: usize) -> Option<(f32, f32)> {
    let ([x, y, w, h], hit) = hits[i];
    let mid = y + h / 2.0;
    let tries = if is_field(hit) { [x + w - 12.0, x + w / 2.0, x + 8.0] } else { [x + w / 2.0, x + 8.0, x + w - 8.0] };
    tries.into_iter().map(|tx| (tx, mid)).find(|p| hits.iter().rposition(|h| inside(h.0, p.0, p.1)).is_some_and(|top| hits[top].1 == hit))
}

/// 能停的：只管挡住后面的、整片的不算；窗口按钮归系统的快捷键
fn stops(hits: &[([f32; 4], Hit)], zones: &[Zone]) -> Vec<usize> {
    let mut all: Vec<usize> = (0..hits.len())
        .filter(|i| {
            let (r, hit) = hits[*i];
            let sliver = r[3] < 12.0 && zones.iter().any(|z| z.hits.contains(i) && (z.up || z.down));
            let wall = matches!(hit, Hit::Sheet | Hit::Code | Hit::CloseView | Hit::Minimize | Hit::Maximize | Hit::CloseWindow) || hit == Hit::Keep && r[2] > 200.0;
            !sliver && !wall && spot(hits, *i).is_some()
        })
        .collect();
    // 靠右的一排是从右往左画的：走还是从左往右
    for row in all.chunk_by_mut(|a, b| (hits[*a].0[1], hits[*a].0[3]) == (hits[*b].0[1], hits[*b].0[3])) {
        row.sort_by(|a, b| hits[*a].0[0].total_cmp(&hits[*b].0[0]));
    }
    all
}

/// 离这一点最近的；都在这一点上就要小的那个（行里的按钮，不是整行）
fn nearest(hits: &[([f32; 4], Hit)], stops: &[usize], (x, y): (f32, f32), hit: Option<Hit>) -> Option<usize> {
    let far = |r: [f32; 4]| (r[0] - x).max(x - r[0] - r[2]).max(0.0) + (r[1] - y).max(y - r[1] - r[3]).max(0.0) * 4.0;
    (0..stops.len()).filter(|k| hit.is_none_or(|h| hits[stops[*k]].1 == h)).min_by(|a, b| {
        let (a, b) = (hits[stops[*a]].0, hits[stops[*b]].0);
        far(a).total_cmp(&far(b)).then((a[2] * a[3]).total_cmp(&(b[2] * b[3])))
    })
}

impl State {
    /// 归它管的键；别的键一按就还给鼠标
    pub fn ring_key(&mut self, key: &Key, repeat: bool) -> bool {
        if self.mods.super_key() || self.mods.control_key() || self.mods.alt_key() {
            return false;
        }
        match key {
            Key::Named(NamedKey::Tab) => {
                self.step(self.mods.shift_key());
                true
            }
            Key::Named(NamedKey::Enter | NamedKey::Space) if self.ring.as_ref().is_some_and(|r| r.live && !is_field(r.hit)) => {
                self.poke = !repeat;
                true
            }
            // 刚按的那个没了（换成了「真的删」）：再按一下不能落到输入框里，把写着的发出去
            Key::Named(NamedKey::Enter | NamedKey::Space) if self.ring.as_ref().is_some_and(|r| !r.live) && (self.asked() || self.focus_id().is_none()) => true,
            Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Super | NamedKey::CapsLock) => false,
            _ => {
                self.drop_ring();
                false
            }
        }
    }

    /// 正问着要不要删
    fn asked(&self) -> bool {
        self.side.confirm.is_some() || self.page.as_ref().is_some_and(|p| p.confirm.is_some())
    }

    /// 鼠标还是它自己的
    pub fn drop_ring(&mut self) {
        self.stepping = None;
        if let Some(r) = self.ring.take() {
            self.mouse = r.from;
        }
    }

    /// 系统说鼠标在这：真动了才算
    pub fn ring_stays(&self, at: (f32, f32)) -> bool {
        self.ring.as_ref().is_some_and(|r| (r.from.0 - at.0).abs() + (r.from.1 - at.1).abs() < 0.5)
    }

    fn step(&mut self, back: bool) {
        let stops = stops(&self.hits, &self.zones);
        if stops.is_empty() {
            return;
        }
        let field = self.focus_id().map(Hit::Field).or(self.page.is_none().then_some(Hit::Composer));
        let find = |hit| nearest(&self.hits, &stops, self.mouse, Some(hit));
        let at = match &self.ring {
            Some(r) if r.live => find(r.hit),
            // 点完那个按钮没了：要不要删换成了确认，就停在确认上；换了一页就从填字的地方开始
            Some(r) => match field.and_then(find).filter(|_| !self.asked()) {
                Some(k) => Some(k),
                None => return self.land(stops[nearest(&self.hits, &stops, r.at, None).unwrap()]),
            },
            None => field.and_then(find),
        };
        let zone = |k: usize| self.zones.iter().position(|z| z.hits.contains(&stops[k]));
        let next = match at {
            Some(k) if back => k.checked_sub(1),
            Some(k) => Some(k + 1).filter(|k| *k < stops.len()),
            None => None,
        };
        // 这块里还有没露出来的
        if let Some(z) = at.and_then(zone)
            && next.and_then(zone) != Some(z)
            && (if back { self.zones[z].up } else { self.zones[z].down })
        {
            let side = self.zones[z].side;
            self.stepping = Some(Next { back, side, fresh: false });
            return self.roll(side, back, ROLL);
        }
        // 刚开的一页（不是设置）：从页里开始，不从会话列表开始
        let page = || (0..stops.len()).find(|k| !back && at.is_none() && !self.in_sheet() && zone(*k).is_some_and(|z| !self.zones[z].side));
        let next = next.or_else(page).unwrap_or(if back { stops.len() - 1 } else { 0 });
        // 从外面走进一块：从头上（往回走是从底下）开始，不从正好露着的那里
        if let Some(z) = zone(next)
            && at.and_then(zone) != Some(z)
            && (if back { self.zones[z].down } else { self.zones[z].up })
        {
            let side = self.zones[z].side;
            let (at, hit) = (self.mouse, self.hits[stops[at.unwrap_or(next)]].1);
            self.ring.get_or_insert(Ring { hit, at, from: at, live: false });
            self.stepping = Some(Next { back, side, fresh: true });
            return self.roll(side, !back, 1e6);
        }
        self.land(stops[next]);
    }

    fn roll(&mut self, side: bool, back: bool, by: f32) {
        let by = if back { -by } else { by };
        if side {
            self.side_scroll += by;
        } else if let Some(p) = &mut self.page {
            p.scroll += by;
        }
        self.window.request_redraw();
    }

    fn land(&mut self, i: usize) {
        let (r, hit) = self.hits[i];
        let at = spot(&self.hits, i).unwrap();
        let from = self.ring.as_ref().map_or(self.mouse, |r| r.from);
        self.ring = Some(Ring { hit, at, from, live: true });
        self.mouse = at;
        // 填字的停上去就能打字
        self.poke = is_field(hit);
        // 贴着边的露出来一点
        if let Some(z) = self.zones.iter().find(|z| z.hits.contains(&i)) {
            let (up, down) = (z.up && r[1] < z.top + 8.0, z.down && r[1] + r[3] > z.bottom - 8.0);
            if up || down {
                self.roll(z.side, up, 60.0);
            }
        }
    }

    /// 画完一帧：滚过的接着走，按钮挪了跟着挪，圈画上
    pub fn draw_ring(&mut self, quads: &mut Vec<Quad>) {
        if self.ring.is_none() || self.menu.is_some() {
            return;
        }
        if let Some(Next { back, side, fresh }) = self.stepping.take() {
            let all = stops(&self.hits, &self.zones);
            let ring = self.ring.as_ref().unwrap();
            let zone = self.zones.iter().find(|z| z.side == side);
            let seen: Vec<usize> = all.into_iter().filter(|i| zone.is_some_and(|z| z.hits.contains(i))).collect();
            let more = zone.is_some_and(|z| if back { z.up } else { z.down });
            let next = match seen.iter().position(|i| !fresh && self.hits[*i].1 == ring.hit) {
                Some(k) if back => k.checked_sub(1).map(|k| seen[k]),
                Some(k) => seen.get(k + 1).copied(),
                None if back => seen.last().copied(),
                None => seen.first().copied(),
            };
            match next {
                Some(i) => self.land(i),
                None if more => {
                    self.stepping = Some(Next { back, side, fresh });
                    return self.roll(side, back, ROLL);
                }
                None => self.step(back),
            }
        }
        let all = stops(&self.hits, &self.zones);
        let ring = self.ring.as_mut().unwrap();
        let Some(k) = nearest(&self.hits, &all, ring.at, Some(ring.hit)) else {
            if std::mem::take(&mut ring.live) {
                self.mouse = ring.from;
                self.window.request_redraw();
            }
            return;
        };
        let (r, hit) = self.hits[all[k]];
        let at = spot(&self.hits, all[k]).unwrap();
        if at != self.mouse {
            (ring.at, ring.live, self.mouse) = (at, true, at);
            self.window.request_redraw();
        }
        if !is_field(hit) {
            let mut q = Quad::new(r[0] - 3.0, r[1] - 3.0, r[2] + 6.0, r[3] + 6.0, rgba(look::ACCENT, 1.0), 9.0, NO_CLIP);
            q.line = 2.0;
            quads.push(q);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_to_stop() {
        // 一行、行里压着的小按钮、整片的底、被盖住的
        let hits = [
            ([0.0, 0.0, 900.0, 900.0], Hit::Sheet),
            ([10.0, 10.0, 200.0, 40.0], Hit::Row(0)),
            ([100.0, 15.0, 30.0, 30.0], Hit::Rename(0)),
            ([10.0, 60.0, 50.0, 30.0], Hit::New),
            ([0.0, 55.0, 90.0, 50.0], Hit::Fold),
            ([10.0, 120.0, 200.0, 30.0], Hit::Field(3)),
        ];
        assert_eq!(stops(&hits, &[]), [1, 2, 4, 5]);
        assert_eq!(spot(&hits, 1), Some((18.0, 30.0)));
        assert_eq!(spot(&hits, 5), Some((198.0, 135.0)));
        assert_eq!(nearest(&hits, &[1, 2, 4, 5], (110.0, 20.0), None), Some(1));
        assert_eq!(nearest(&hits, &[1, 2, 4, 5], (110.0, 20.0), Some(Hit::Fold)), Some(2));
        // 滚的边上只露一条的等滚出来再停
        let zone = |down| Zone { hits: 1..3, top: 0.0, bottom: 58.0, up: false, down, side: true };
        let hits = [hits[0], hits[1], ([10.0, 50.0, 200.0, 8.0], Hit::Row(1))];
        assert_eq!(stops(&hits, &[zone(true)]), [1]);
        assert_eq!(stops(&hits, &[zone(false)]), [1, 2]);
        let row = [([80.0, 5.0, 28.0, 28.0], Hit::Tree), ([40.0, 5.0, 28.0, 28.0], Hit::New), ([0.0, 50.0, 28.0, 28.0], Hit::Send)];
        assert_eq!(stops(&row, &[]), [1, 0, 2]);
    }
}
