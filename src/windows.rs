//! 一个程序开着几个窗口：完整的（⇧⌘N），和只有一段会话的（从列表里拖出去、按住 ⌘ 点）。
//! 每个窗口各连各的大脑、各画各的，互不相干；共用的只有配色、草稿（kept.rs）。

use std::collections::HashSet;

use winit::dpi::PhysicalPosition;
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};

use crate::brain::Brain;
use crate::cards::Card;
use crate::fleet::{self, raw};
use crate::haul::Haul;
use crate::places::Place;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::text::Src;
use crate::{App, Hit, Hold, Opts, State, UserEvent, frame, look, proto};

/// 往某个窗口送事件（后台线程用）
#[derive(Clone)]
pub struct Post {
    pub proxy: EventLoopProxy<(u32, UserEvent)>,
    /// 第几个开的；0 是都送
    pub win: u32,
}

impl Post {
    pub fn send_event(&self, ev: UserEvent) -> Result<(), ()> {
        self.proxy.send_event((self.win, ev)).map_err(drop)
    }
}

/// 同一台机器上的（目录可以不同）
fn same_host(a: &Option<Place>, b: &Option<Place>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a.host == b.host)
}

/// 窗口自己办不了、要外面办的
pub enum Want {
    /// 这段会话单独开一个窗口：在别的目录、别的机器的话是哪里、放在哪（松手的地方，屏幕上的像素）
    Alone(String, Option<Place>, Option<PhysicalPosition<f64>>),
    /// 已经单独开着的：叫到前面来
    Front(String),
    /// 单独一段的窗口里点了别的会话：在完整的窗口里打开，没有就也单独开
    Visit(String),
    /// 这张卡片在新窗口中打开；开着的叫到前面来
    Card(Card),
    /// 单独开着的这张卡片放回主窗口
    Dock(Card),
    /// 再开一个完整的
    Another,
}

/// 侧边栏平时多宽、拖到最窄最宽
pub const USUAL: f32 = 256.0;
const LEAST: f32 = 200.0;
const MOST: f32 = 480.0;

impl State {
    /// 侧边栏多宽：收着的、单独一段会话的窗口没有
    pub fn side(&self) -> f32 {
        if self.alone.is_some() || self.folded {
            return 0.0;
        }
        let most = (self.logical().0 - 400.0).clamp(LEAST, MOST);
        self.kept.borrow().side().unwrap_or(USUAL).clamp(LEAST, most).round()
    }

    /// 鼠标在它右边那条线上：能拖宽窄
    pub fn side_edge(&self, x: f32, y: f32) -> bool {
        let at = self.side();
        at > 0.0 && x >= at - 3.0 && x < at + 4.0 && y < self.logical().1 && !self.in_sheet() && self.menu.is_none() && self.popup.is_none() && self.viewing.is_none()
    }

    pub fn press_side_edge(&mut self, x: f32, y: f32) -> bool {
        if !self.side_edge(x, y) {
            return false;
        }
        if self.clicked(x, y) == 2 {
            self.kept.borrow_mut().widen_side(None); // 双击：回到平时那么宽
        } else {
            self.hold = Hold::SideEdge;
        }
        true
    }

    /// 收起、展开会话列表
    pub fn fold(&mut self, on: bool) {
        if self.folded != on && self.alone.is_none() {
            self.folded = on;
            self.side.leave();
            self.kept.borrow_mut().fold(on);
        }
    }

    /// 列表收着时按钮上的点：有会话在等人，或者有做完没看的
    pub fn nudge(&self) -> Option<u32> {
        let here = self.brain.current();
        let asks = |s: &String| Some(s.as_str()) != here;
        if self.brain.approvals.iter().any(|a| asks(&a.session)) || self.brain.questions.iter().any(|q| asks(&q.session)) {
            return Some(look::AMBER);
        }
        // 别的目录、别的机器的
        let (mut waits, mut done) = (false, self.brain.unseen.iter().any(asks));
        for (_, _, row) in self.stirring() {
            waits |= row.is_some_and(|r| r.asks().is_some());
            done |= row.is_none();
        }
        if waits || done {
            return Some(if waits { look::AMBER } else { look::GREEN });
        }
        (self.aide.fresh || self.update.news().is_some()).then_some(look::ACCENT)
    }

    /// 列表里的第几段单独开一个窗口
    pub fn stand_alone(&mut self, i: usize, at: Option<PhysicalPosition<f64>>) {
        if let Some(id) = self.brain.listed(i).map(|s| s.id.clone()) {
            let place = self.brain.far(i).is_some().then(|| self.place_of(i));
            self.want = Some(Want::Alone(id, place, at));
        }
    }

    /// 在列表的一段上按下：按住 ⌘ 直接单独开；不然等松手，看是点还是拖
    pub fn press_row(&mut self, i: usize) {
        if if cfg!(target_os = "macos") { self.mods.super_key() } else { self.mods.control_key() } {
            self.stand_alone(i, None);
        } else if let Some(s) = self.brain.listed(i) {
            self.hold = Hold::Row(s.id.clone(), self.mouse);
        }
    }

    /// 拖着列表里的一段：挪开了没有、拖出侧边栏了没有
    pub fn dragging_row(&self) -> Option<(&str, bool)> {
        let Hold::Row(id, from) = &self.hold else { return None };
        let (x, y) = self.mouse;
        ((from.0 - x).abs() + (from.1 - y).abs() > 6.0).then_some((id, x > self.side() || x < 0.0 || y < 0.0 || y > self.logical().1))
    }

    pub fn release_row(&mut self) {
        let Hold::Row(id, _) = self.hold.clone() else { return };
        match self.dragging_row().map(|d| d.1) {
            None => {
                self.hold = Hold::None;
                if let Some(i) = self.brain.find_listed(&id) {
                    self.open_row(i);
                }
            }
            Some(true) => {
                // 标题行大概在手底下
                let s = self.scale() as f64;
                let at = self.window.inner_position().ok().map(|p| PhysicalPosition::new(p.x as f64 + self.mouse.0 as f64 * s - 160.0 * s, p.y as f64 + self.mouse.1 as f64 * s - 20.0 * s));
                if let Some(i) = self.brain.find_listed(&id) {
                    self.stand_alone(i, at);
                }
            }
            Some(false) => {}
        }
    }

    /// 跟着鼠标的那一小条
    pub fn draw_dragged(&mut self, over: &mut Vec<Quad>) {
        let Some((id, out)) = self.dragging_row() else { return };
        let title = self.brain.all_listed().find(|s| s.id == id).map_or(String::new(), |s| s.title.clone());
        let hint = if out { "松开：单独开一个窗口" } else { "拖出去：单独开一个窗口" };
        self.text.top = true;
        let (a, aw, _) = self.text.label(&title, 13.0, true, Some(220.0));
        let (b, bw, _) = self.text.label(hint, 11.5, false, None);
        let (w, (x, y)) = (aw.max(bw) + 24.0, (self.mouse.0 + 10.0, self.mouse.1 + 8.0));
        over.push(crate::gfx::rim([x, y, w, 48.0], self.scale(), 10.0, NO_CLIP));
        over.push(Quad::new(x, y, w, 48.0, rgba(look::BG, 1.0), 10.0, NO_CLIP));
        self.text.push(Src::Label(a), x + 12.0, y + 6.0, NO_CLIP, look::INK);
        self.text.push(Src::Label(b), x + 12.0, y + 26.0, NO_CLIP, if out { look::ACCENT } else { look::DIM });
        self.text.top = false;
    }

    /// 单独一段会话的窗口：从 from 那里的窗口看，那段叫什么（在别的机器上的带着是哪台）
    fn alone_as(&self, from: &Option<Place>) -> Option<String> {
        let id = self.alone.as_ref()?;
        Some(if same_host(&self.place, from) { id.clone() } else { fleet::tagged(id, self.place.as_ref()?.host.as_deref()) })
    }

    /// 单独一段的窗口：那段没了（在别处删了）就该关了
    fn orphaned(&self) -> bool {
        self.alone.as_ref().is_some_and(|id| self.picked && !id.is_empty() && self.brain.current() != Some(id))
    }
}

impl Opts {
    /// 后面开的窗口用的：测试用的点击、打字、退出只管第一个；要截图的在旁边另存一张
    pub fn quiet(&self, win: u32) -> Opts {
        Opts {
            shot: self.shot.as_ref().map(|p| p.replace(".png", &format!(".{win}.png"))),
            shot_after: self.shot_after.max(120),
            quit_after: None,
            bench: None,
            hud: self.hud && self.bench.is_none(),
            click: Vec::new(),
            drag: Vec::new(),
            typing: Vec::new(),
            attach: Vec::new(),
            drop: Vec::new(),
            open: None,
            send: None,
            at: None,
            tree: false,
            ..self.clone()
        }
    }
}

impl App {
    /// 每批事件之后：该关的关、该开的开，几个窗口共同的对上
    pub fn settle(&mut self, el: &ActiveEventLoop) {
        for i in 0..self.windows.len() {
            if std::mem::take(&mut self.windows[i].brain.eased) {
                let place = self.windows[i].place.clone();
                self.windows.iter_mut().enumerate().filter(|(j, s)| *j != i && s.place == place).for_each(|(_, s)| s.brain.reask());
            }
            for id in std::mem::take(&mut self.windows[i].brain.removed) {
                let place = self.windows[i].place.clone();
                for (_, st) in self.windows.iter_mut().enumerate().filter(|(j, s)| *j != i && same_host(&s.place, &place)) {
                    st.brain.gone(&id);
                    st.window.request_redraw();
                }
            }
        }
        for st in &mut self.windows {
            st.closing |= st.orphaned();
        }
        let mut loose = crate::ask::Loose::default();
        for st in &self.windows {
            crate::ask::add(&mut loose, st.at_stake(true));
            loose[2].extend(st.putting());
        }
        crate::ask::add(&mut loose, self.fleet.borrow().at_stake(None));
        if crate::ask::loose(loose) {
            // 正问着的跟着变
            self.windows.iter().filter(|s| s.asking.is_some()).for_each(|s| s.window.request_redraw());
        }
        // 最后一个完整的：有图标在就藏起来
        let sized = self.o.sized;
        if self.windows.iter().filter(|s| s.alone.is_none()).all(|s| s.closing)
            && self.stays()
            && let Some(st) = self.windows.iter_mut().find(|s| s.alone.is_none())
        {
            st.hide(!sized);
        }
        if !self.windows.is_empty() && self.windows.iter().all(|s| s.closing) {
            // 最后一个：留着它，退之前还要存。要问的先不关；那段会话没了的不留
            let Some(st) = self.windows.iter_mut().find(|s| !s.orphaned()) else { return el.exit() };
            (st.closing, st.quits) = (false, st.quits.or(Some((false, false))));
        }
        // 别的还开着，关的这个里有会丢的：先问
        for st in self.windows.iter_mut().filter(|s| s.closing && !s.orphaned() && s.at_stake(false) != crate::ask::Loose::default()) {
            st.closing = false;
            st.ask_first(Hit::Leave);
        }
        if self.quits() {
            return el.exit();
        }
        // 问着要不要退，后来不问了（取消、换成问别的）：不退
        if self.asks_quit && !self.windows.iter().any(|s| matches!(s.asking, Some((Hit::Quit(_), _)))) {
            self.asks_quit = false;
            self.told_asker(crate::tray::NO);
        }
        // 关了的窗口里自己开的终端交给还开着的：同一个地方的先，完整的先
        for i in 0..self.windows.len() {
            if self.windows[i].closing {
                let place = &self.windows[i].place;
                let open = self.windows.iter().enumerate().filter(|(_, s)| !s.closing);
                if let Some(to) = open.min_by_key(|(_, s)| (s.cards.only.is_some(), s.alone.is_some(), s.place != *place)).map(|(j, _)| j) {
                    let all = self.windows[i].leave_terminals();
                    self.windows[to].take_terminals((all, None));
                }
            }
        }
        self.windows.retain_mut(|st| {
            if st.closing {
                st.put_back_said();
                let left = st.brain.undone();
                st.leave_words();
                st.park_aide();
                st.keep(!sized && st.alone.is_none());
                st.leave_lists();
                if st.orphaned() {
                    st.eager.clear(); // 那段没了
                }
                if st.owes() || !left.is_empty() {
                    let old = std::mem::replace(&mut st.brain, Brain::new());
                    st.leave_behind(old, left);
                }
            }
            !st.closing
        });
        self.windows.iter_mut().for_each(|st| frame::swap(st, el));
        let front = self.windows.iter().any(|s| s.focused);
        self.windows.iter_mut().for_each(|s| s.front = front);
        // 换了配色、深浅：别的窗口也重画
        if let Some((scheme, dark)) = self.windows.iter().find(|s| s.dressed).map(|s| (s.scheme.clone(), s.dark)) {
            for st in &mut self.windows {
                (st.scheme, st.dark, st.dressed) = (scheme.clone(), dark, false);
                st.chat.repaint();
                st.window.request_redraw();
            }
        }
        for i in 0..self.windows.len() {
            match self.windows[i].want.take() {
                Some(Want::Alone(id, place, at)) => {
                    // 正看着的那段搬出去：草稿跟着走，这边换成新对话
                    let st = &mut self.windows[i];
                    if st.brain.current() == Some(id.as_str()) && !st.brain.blank() {
                        st.new_conversation();
                        st.window.request_redraw();
                    }
                    if !self.front(i, &id) {
                        self.open_window(el, Some(i), place, Some(raw(&id).into()), None, at);
                        // 附件归那边传、那边发
                        let gone = self.windows[i].eager.extract_if(.., |e| e.of == id).collect();
                        if let Some((st, had)) = self.windows.split_last_mut() {
                            st.eager = gone;
                            had[i].brain.tow.retain(|f| !st.brain.files.iter().any(|now| now.id == f.id));
                        }
                    }
                }
                Some(Want::Front(id)) => drop(self.front(i, &id)),
                Some(Want::Visit(id)) if !self.front(i, &id) => {
                    let place = &self.windows[i].place;
                    match self.windows.iter().position(|s| s.alone.is_none() && !s.closing && s.place == *place) {
                        Some(at) => {
                            let st = &mut self.windows[at];
                            if let Some(row) = st.brain.summaries.iter().position(|s| s.id == id) {
                                st.open_row(row);
                            }
                            st.come_back();
                        }
                        None => self.open_window(el, Some(i), None, Some(id), None, None),
                    }
                }
                Some(Want::Visit(_)) => {}
                Some(Want::Card(c)) => match self.popped(i, c) {
                    Some(at) => {
                        if c == Card::Term {
                            let look = self.windows[i].hand_look();
                            self.windows[at].take_look(look);
                        }
                        self.windows[at].come_back();
                    }
                    None => {
                        let st = &mut self.windows[i];
                        let had = (c == Card::Term).then(|| st.hand_terminals());
                        let files = (c == Card::Files).then(|| st.hand_files());
                        let (seen, roster) = (st.panel.look, (c == Card::Tree).then(|| std::mem::take(&mut st.roster)));
                        let id = st.brain.current().unwrap_or_default().to_string();
                        st.shut_card(c);
                        st.window.request_redraw();
                        self.open_window(el, Some(i), None, Some(id), Some(c), None);
                        if let (Some(had), Some(st)) = (had, self.windows.last_mut()) {
                            st.take_terminals(had);
                        }
                        if let Some(st) = self.windows.last_mut() {
                            st.panel.look = seen;
                            st.roster = roster.unwrap_or_default();
                            st.files = files.unwrap_or_default();
                            st.brain.take_fetch(st.files.fetch.take());
                        }
                    }
                },
                Some(Want::Dock(c)) => self.dock(el, i, c),
                Some(Want::Another) => self.open_window(el, Some(i), None, None, None, None),
                None => {}
            }
        }
        {
            let _s = proto::slow("别的机器");
            self.follow_fleet();
            self.follow_news();
        }
        {
            let _s = proto::slow("托盘");
            self.follow_tray();
        }
        #[cfg(target_os = "macos")]
        self.follow_bar();
        // 哪些会话单独开着：列表里点它是叫到前面；做完了也不算没看过
        for i in 0..self.windows.len() {
            let place = self.windows[i].place.clone();
            let popped: Vec<Card> = crate::cards::ALL.into_iter().filter(|c| self.popped(i, *c).is_some()).collect();
            self.windows[i].cards.out = popped;
            self.windows[i].came_for();
            self.windows[i].follow_then(&self.o);
            let out: HashSet<String> = self.windows.iter().filter(|s| s.cards.only.is_none()).filter_map(|s| s.alone_as(&place)).collect();
            let st = &mut self.windows[i];
            if st.alone.is_none() {
                st.brain.unseen.retain(|id| !out.contains(id));
                if st.elsewhere != out {
                    st.elsewhere = out;
                    st.window.request_redraw();
                }
            }
        }
    }

    /// 别的机器上的会话：各个窗口不在的那几台后台连着，有变化的给它们
    fn follow_fleet(&mut self) {
        for st in &mut self.windows {
            let back: Vec<Haul> = self.fleet.borrow_mut().hauls.extract_if(.., |h| st.takes(h)).collect();
            back.into_iter().for_each(|h| st.take_up(h));
            // 单独的窗口看不到助手那页，没交成的还给它看不见
            let words: Vec<_> = self.fleet.borrow_mut().words.extract_if(.., |w| st.alone.is_none() && st.place.as_ref().is_some_and(|p| p.host == w.place.host)).collect();
            words.into_iter().for_each(|w| st.aide.take_up(w.aide));
        }
        if let Some(st) = self.windows.first() {
            let own = self.windows.iter().flat_map(|s| s.brain.undone());
            let told = self.fleet.borrow_mut().haul_on(&self.o, &mut st.kept.borrow_mut(), own);
            let at = self.windows.iter().position(|s| s.focused).unwrap_or(0);
            if let Some(told) = told {
                self.windows[at].say(told);
                self.windows[at].window.request_redraw();
            }
            let got = std::mem::take(&mut self.fleet.borrow_mut().fetched);
            got.into_iter().for_each(|got| self.windows[at].landed(got));
            // 别的目录的大脑不会来说：发出去的那段自己去取
            let landed = std::mem::take(&mut self.fleet.borrow_mut().landed);
            for st in self.windows.iter_mut().filter(|s| s.place.as_ref().is_some_and(|p| landed.contains(&p.host))) {
                st.brain.look_talks();
            }
        }
        self.windows.iter_mut().filter(|s| s.alone.is_none()).for_each(State::follow_chores);
        let full = || self.windows.iter().filter(|s| s.alone.is_none() && !s.closing && s.place.is_some());
        let mut fleet = self.fleet.borrow_mut();
        // 头一次等窗口自己的连好了再说，不和它抢；跑分的不连
        if self.o.bench.is_some() || fleet.rev == 0 && !full().any(|s| s.brain.listed || !s.brain.has_conn()) {
            return;
        }
        let hosts: Vec<Option<&str>> = full().map(|s| s.place.as_ref().and_then(|p| p.host.as_deref())).collect();
        fleet.follow(&hosts, &self.o);
        let rev = fleet.rev;
        for st in self.windows.iter_mut().filter(|s| s.alone.is_none() && s.brain.afar.0 != rev) {
            st.brain.afar = (rev, fleet.seen(st.place.as_ref().and_then(|p| p.host.as_deref())));
            st.window.request_redraw();
        }
    }

    /// 哪个窗口说了要退：本机终端里还有在跑的，先在眼前的窗口里问一声；不用问、答应了的回真
    fn quits(&mut self) -> bool {
        let Some(asked) = self.windows.iter().position(|s| s.quits.is_some()) else { return false };
        let all = self.windows.iter_mut().filter_map(|s| s.quits.take());
        let (again, sure) = all.fold((false, false), |a, b| (a.0 || b.0, a.1 || b.1));
        if sure || !crate::ask::holds() {
            self.windows[asked].relaunch |= again;
            self.asks_quit = false; // 说了要走，还会再转几圈
            self.told_asker(crate::tray::YES);
            return true;
        }
        let at = self.windows.iter().position(|s| s.focused).unwrap_or(asked);
        self.windows[at].ask_first(Hit::Quit(again));
        self.asks_quit = true;
        self.told_asker(crate::tray::ASKING);
        false
    }

    /// 安装程序请我们退的，它等着：告诉它问到哪了
    fn told_asker(&self, word: &str) {
        crate::tray::answered(&crate::places::Places::load(self.o.config.as_deref()).dir(), word);
    }

    /// 单独开着的卡片放回去：看着那段会话的窗口，没有就在完整的窗口里打开那段；都关了的话开一个完整的
    fn dock(&mut self, el: &ActiveEventLoop, i: usize, c: Card) {
        let st = &mut self.windows[i];
        let (place, id) = (st.place.clone(), st.brain.current().map(str::to_string).or(st.alone.clone()).unwrap_or_default());
        let (had, files) = ((c == Card::Term).then(|| st.hand_terminals()), (c == Card::Files).then(|| st.hand_files()));
        let (seen, roster) = (st.panel.look, std::mem::take(&mut st.roster));
        st.closing = true;
        let fits = |s: &State| !s.closing && s.cards.only.is_none() && s.place == place;
        let same = self.windows.iter().position(|s| fits(s) && s.brain.current() == Some(id.as_str()));
        let to = match same.or_else(|| self.windows.iter().position(|s| fits(s) && s.alone.is_none())) {
            Some(to) => to,
            None => {
                self.open_window(el, Some(i), None, None, None, None);
                let to = self.windows.len() - 1;
                self.windows[to].wanted = Some(id.clone()).filter(|id| !id.is_empty());
                to
            }
        };
        let st = &mut self.windows[to];
        // 终端看目录，不看会话：在哪段都一样
        if c != Card::Term
            && st.brain.current() != Some(id.as_str())
            && let Some(row) = st.brain.summaries.iter().position(|s| s.id == id)
        {
            st.open_row(row);
        }
        if let Some(had) = had {
            st.take_terminals(had);
        }
        if let Some(files) = files {
            st.take_files(files, &id);
        }
        if c == Card::Tree {
            (st.panel.look, st.roster) = (seen, roster);
        }
        st.show_card(c);
        st.come_back();
    }

    /// 从第 i 个窗口看，这张卡片单独开着的窗口是哪个：终端看目录，别的看会话
    fn popped(&self, i: usize, c: Card) -> Option<usize> {
        let me = &self.windows[i];
        let same = |s: &State| c == Card::Term || s.alone.as_deref() == Some(me.brain.current().unwrap_or_default());
        self.windows.iter().position(|s| s.cards.only == Some(c) && !s.closing && s.place == me.place && same(s))
    }

    /// 这段会话单独开着的窗口叫到前面；没有回 false
    fn front(&mut self, from: usize, id: &str) -> bool {
        let place = self.windows[from].place.clone();
        let Some(st) = self.windows.iter_mut().find(|s| s.cards.only.is_none() && s.alone_as(&place).as_deref() == Some(id)) else { return false };
        st.come_back();
        true
    }
}
