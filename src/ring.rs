//! 不用鼠标：Tab、⇧Tab 在能点的地方之间走，回车、空格就是在那里点一下。
//! 走到哪，就当鼠标停在哪——停上去才出来的按钮、图标的说明都照样有；真的鼠标一动就还给它。

use std::ops::Range;

use winit::application::ApplicationHandler;
use winit::event::{DeviceId, ElementState, MouseButton, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey};
use winit::window::WindowId;

use crate::gfx::{rgba, Quad, NO_CLIP};
use crate::roster::Look;
use crate::{inside, look, App, Hit, State};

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
#[derive(Clone)]
pub struct Zone {
    pub hits: Range<usize>,
    pub top: f32,
    pub bottom: f32,
    pub up: bool,
    pub down: bool,
    pub place: Place,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    /// 会话列表
    Side,
    /// 开着的那页
    Page,
    /// 对话正文
    Chat,
    /// 文件卡片的单子、看着的文件
    Files,
    File,
    /// 智能体卡片的列表
    Agents,
}

/// 到了这块的头，滚一段再接着走
pub struct Next {
    back: bool,
    place: Place,
    /// 刚走进来的：从头一个开始
    fresh: bool,
    /// 才按第一下：等每句话下面的按钮摆出来再走
    first: bool,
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
            let wall = matches!(hit, Hit::Sheet | Hit::Code | Hit::Web(crate::web::Do::Page) | Hit::Minimize | Hit::Maximize | Hit::CloseWindow) || matches!(hit, Hit::Keep | Hit::CloseView) && r[2] > 200.0;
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

impl App {
    /// 在键盘走到的地方点一下
    pub fn press_there(&mut self, el: &ActiveEventLoop, id: WindowId) {
        for st in &mut self.windows {
            (st.clicks.2, st.files.tapped) = (0, None); // 连按两下回车不是双击
        }
        for state in [ElementState::Pressed, ElementState::Released] {
            self.window_event(el, id, WindowEvent::MouseInput { device_id: DeviceId::dummy(), state, button: MouseButton::Left });
        }
    }
}

impl State {
    /// 对话正文画完了：从第几个起是它的
    pub fn chat_zone(&mut self, from: usize) {
        let [_, y, _, h] = self.list_rect;
        let up = !self.chat.near_top(1.0) || self.brain.has_older();
        self.zones.push(Zone { hits: from..self.hits.len(), top: y, bottom: y + h, up, down: !self.chat.at_bottom, place: Place::Chat });
    }

    /// 能走到的：鼠标那张表，加上正文里的、面板图里的（鼠标点它们另有算法，不在表里）
    fn reach(&self) -> (Vec<([f32; 4], Hit)>, Vec<Zone>) {
        let (mut hits, mut zones) = (self.hits.clone(), self.zones.clone());
        if let Some(at) = self.lanes_at {
            let pn = &self.panel;
            let lanes: Vec<_> = if pn.look == Look::Solid { pn.ov.balls().collect() } else { pn.tl.rows().collect() };
            let seen = lanes.into_iter().filter(|l| inside(pn.view_rect, l.0[0] + 1.0, l.0[1] + l.0[3] / 2.0));
            hits.splice(at..at, seen.map(|(r, id)| (r, Hit::Lane(id))));
        }
        if let Some(c) = zones.iter().position(|z| z.place == Place::Chat) {
            let at = zones[c].hits.end;
            let said: Vec<_> = self.chat.areas().into_iter().map(|(r, t)| (r, Hit::Said(self.chat.mark(&t)))).collect();
            let n = said.len();
            hits.splice(at..at, said);
            for z in zones.iter_mut().filter(|z| z.hits.start >= at && z.place != Place::Chat) {
                z.hits = z.hits.start + n..z.hits.end + n;
            }
            zones[c].hits.end += n;
            // 一句里的和它下面的按钮按从上往下走
            hits[zones[c].hits.clone()].sort_by(|a, b| (a.0[1], a.0[0]).partial_cmp(&(b.0[1], b.0[0])).unwrap());
        }
        (hits, zones)
    }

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
            Key::Named(NamedKey::Enter | NamedKey::Space) if self.ring.as_ref().is_some_and(|r| !r.live) && (self.asking.is_some() || self.focus_id().is_none()) => true,
            Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Super | NamedKey::CapsLock) => false,
            _ => {
                self.drop_ring();
                false
            }
        }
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

    /// 现在能走到的，按走的顺序
    pub fn stops_now(&self) -> Vec<([f32; 4], Hit)> {
        let (hits, zones) = self.reach();
        stops(&hits, &zones).into_iter().map(|i| hits[i]).collect()
    }

    /// 直接走到第几个（读屏软件挑的）
    pub fn go_to_stop(&mut self, n: usize) {
        let (hits, zones) = self.reach();
        if let Some(i) = stops(&hits, &zones).get(n) {
            self.stepping = None;
            self.land(&hits, &zones, *i);
        }
    }

    /// 走到哪了
    pub fn ring_at(&self) -> Option<(Hit, (f32, f32))> {
        self.ring.as_ref().filter(|r| r.live).map(|r| (r.hit, r.at))
    }

    fn step(&mut self, back: bool) {
        self.set_off();
        if self.ring.is_none() && self.zones.iter().any(|z| z.place == Place::Chat) {
            self.ring = Some(Ring { hit: Hit::Sheet, at: self.mouse, from: self.mouse, live: false });
            self.stepping = Some(Next { back, place: Place::Chat, fresh: false, first: true });
            return self.window.request_redraw();
        }
        self.go(back);
    }

    /// 等着的第一下
    fn set_off(&mut self) -> bool {
        let Some(n) = self.stepping.take_if(|n| n.first) else { return false };
        self.drop_ring();
        self.go(n.back);
        self.window.request_redraw();
        true
    }

    fn go(&mut self, back: bool) {
        let (hits, zones) = self.reach();
        let stops = stops(&hits, &zones);
        if stops.is_empty() {
            return;
        }
        let field = self.focus_id().map(Hit::Field).or(self.writing().then_some(Hit::Composer));
        let find = |hit| nearest(&hits, &stops, self.mouse, Some(hit));
        // 弹窗刚出来：从它的第一个按钮（取消）走起
        let at = match self.ring.as_ref().filter(|r| r.live || self.asking.is_none()) {
            Some(r) if r.live => find(r.hit),
            // 点完那个按钮没了、换了一页：从填字的地方开始
            Some(r) => match field.and_then(find) {
                Some(k) => Some(k),
                None => return self.land(&hits, &zones, stops[nearest(&hits, &stops, r.at, None).unwrap()]),
            },
            None => field.and_then(find),
        };
        let zone = |k: usize| zones.iter().position(|z| z.hits.contains(&stops[k]));
        let next = match at {
            Some(k) if back => k.checked_sub(1),
            Some(k) => Some(k + 1).filter(|k| *k < stops.len()),
            None => None,
        };
        // 这块里还有没露出来的
        if let Some(z) = at.and_then(zone)
            && next.and_then(zone) != Some(z)
            && (if back { zones[z].up } else { zones[z].down })
        {
            let place = zones[z].place;
            self.stepping = Some(Next { back, place, fresh: false, first: false });
            return self.roll(place, back, ROLL);
        }
        // 正文里露着的一大段没有能点的：滚着找，不整个跳过去
        if let (Some(k), Some(z)) = (at, zones.iter().find(|z| z.place == Place::Chat))
            && !stops.iter().any(|i| z.hits.contains(i))
            && (if back { z.up } else { z.down })
            && (if back { stops[k] >= z.hits.end && next.is_none_or(|n| stops[n] < z.hits.start) } else { stops[k] < z.hits.start && next.is_none_or(|n| stops[n] >= z.hits.end) })
        {
            self.stepping = Some(Next { back, place: Place::Chat, fresh: false, first: false });
            return self.roll(Place::Chat, back, ROLL);
        }
        // 刚开的一页（不是设置）：从页里开始，不从会话列表开始
        let page = || (0..stops.len()).find(|k| !back && at.is_none() && !self.in_sheet() && zone(*k).is_some_and(|z| zones[z].place == Place::Page));
        let next = next.or_else(page).unwrap_or(if back { stops.len() - 1 } else { 0 });
        // 从外面走进一块：从头上（往回走是从底下）开始，不从正好露着的那里
        if let Some(z) = zone(next)
            && at.and_then(zone) != Some(z)
            && zones[z].place != Place::Chat // 正文翻到哪就从哪开始
            && (if back { zones[z].down } else { zones[z].up })
        {
            let place = zones[z].place;
            let (at, hit) = (self.mouse, hits[stops[at.unwrap_or(next)]].1);
            self.ring.get_or_insert(Ring { hit, at, from: at, live: false });
            self.stepping = Some(Next { back, place, fresh: true, first: false });
            return self.roll(place, !back, 1e6);
        }
        self.land(&hits, &zones, stops[next]);
    }

    pub fn roll(&mut self, place: Place, back: bool, by: f32) {
        let by = if back { -by } else { by };
        match place {
            Place::Side => self.side_scroll += by,
            Place::Chat => self.chat.scroll_by(by),
            Place::Page => self.page.iter_mut().for_each(|p| p.scroll += by),
            Place::Files | Place::File => self.roll_files(place == Place::Files, |at| at + by),
            Place::Agents => self.roll_roster(|at| at + by),
        }
        if let Some(r) = &mut self.ring {
            r.at.1 -= by;
        }
        self.window.request_redraw();
    }

    fn land(&mut self, hits: &[([f32; 4], Hit)], zones: &[Zone], i: usize) {
        let (r, hit) = hits[i];
        let at = spot(hits, i).unwrap();
        let from = self.ring.as_ref().map_or(self.mouse, |r| r.from);
        self.ring = Some(Ring { hit, at, from, live: true });
        self.mouse = at;
        // 填字的停上去就能打字
        self.poke = is_field(hit);
        // 贴着边的露出来一点
        if let Some(z) = zones.iter().find(|z| z.hits.contains(&i)) {
            let (up, down) = (z.up && r[1] < z.top + 8.0, z.down && r[1] + r[3] > z.bottom - 8.0);
            if up || down {
                self.roll(z.place, up, 60.0);
            }
        }
    }

    /// 画完一帧：滚过的接着走，按钮挪了跟着挪，圈画上
    pub fn draw_ring(&mut self, quads: &mut Vec<Quad>) {
        if self.ring.is_none() || self.menu.is_some() {
            return;
        }
        if self.set_off() {
            return;
        }
        let (hits, zones) = self.reach();
        if let Some(Next { back, place, fresh, .. }) = self.stepping.take() {
            let all = stops(&hits, &zones);
            let ring = self.ring.as_ref().unwrap();
            let zone = zones.iter().find(|z| z.place == place);
            let seen: Vec<usize> = all.iter().copied().filter(|i| zone.is_some_and(|z| z.hits.contains(i))).collect();
            let more = zone.is_some_and(|z| if back { z.up } else { z.down });
            let next = match seen.iter().position(|i| !fresh && hits[*i].1 == ring.hit && (spot(&hits, *i).unwrap().1 - ring.at.1).abs() < ROLL / 2.0) {
                Some(k) if back => k.checked_sub(1).map(|k| seen[k]),
                Some(k) => seen.get(k + 1).copied(),
                None if back => seen.last().copied(),
                None => seen.first().copied(),
            };
            match next {
                Some(i) => self.land(&hits, &zones, i),
                None if more => {
                    self.stepping = Some(Next { back, place, fresh, first: false });
                    return self.roll(place, back, ROLL);
                }
                // 这块到头了：接着是它外面的下一个
                None => {
                    let r = zone.map_or(0..0, |z| z.hits.clone());
                    let out = if back { all.iter().rfind(|i| **i < r.start).or(all.last()) } else { all.iter().find(|i| **i >= r.end).or(all.first()) };
                    if let Some(i) = out {
                        self.land(&hits, &zones, *i);
                    }
                }
            }
        }
        let all = stops(&hits, &zones);
        let ring = self.ring.as_mut().unwrap();
        let Some(k) = nearest(&hits, &all, ring.at, Some(ring.hit)) else {
            if std::mem::take(&mut ring.live) {
                self.mouse = ring.from;
                self.window.request_redraw();
            }
            return;
        };
        let (r, hit) = hits[all[k]];
        let at = spot(&hits, all[k]).unwrap();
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
        let zone = |down| Zone { hits: 1..3, top: 0.0, bottom: 58.0, up: false, down, place: Place::Side };
        let hits = [hits[0], hits[1], ([10.0, 50.0, 200.0, 8.0], Hit::Row(1))];
        assert_eq!(stops(&hits, &[zone(true)]), [1]);
        assert_eq!(stops(&hits, &[zone(false)]), [1, 2]);
        let row = [([80.0, 5.0, 28.0, 28.0], Hit::Tree), ([40.0, 5.0, 28.0, 28.0], Hit::New), ([0.0, 50.0, 28.0, 28.0], Hit::Send)];
        assert_eq!(stops(&row, &[]), [1, 0, 2]);
    }
}
