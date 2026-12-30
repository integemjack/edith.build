//! 左边的会话列表，照 Friday 的侧边栏：按目录或按日子分组，一段一行——前面是它在干什么，右边是多久前。
//! 这台机器上各个目录的、别的机器上的（fleet.rs）都列着。不在这个目录的归那里的大脑管：要改名、置顶、删，连上去说一句。

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use crate::ask::Exit;
use crate::board::Row;
use crate::brain::{Brain, Summary};
use crate::chores::{Chore, Then};
use crate::composer::Composer;
use crate::fleet::{Lists, There, raw};
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::icon::Icon;
use crate::kin::{self, Kin};
use crate::pages::{RENAME, SEARCH};
use crate::places::Place;
use crate::proto::{Answer, Conn};
use crate::rail::Of;
use crate::ring::{self, Zone};
use crate::shapes::Shape;
use crate::term::{Afoot, halted};
use crate::text::Src;
use crate::{Duration, HEADER_H, Hit, Instant, Opts, State, UserEvent, look, machines, when, windows::Want};

const ROW_H: f32 = 28.0;
/// 按内容搜到的：下面带着那一句
const FOUND_H: f32 = 48.0;
const HEAD_H: f32 = 32.0;
/// 名字从哪开始（前面那格放它在干什么）
const TEXT: f32 = 36.0;
/// 一组先列几段、点一次「更多」多列几段
const FEW: usize = 5;
const MORE: usize = 10;
/// 让终端里的命令停下，过这么久还在跑就是没理会
const STUBBORN: Duration = Duration::from_secs(5);
/// 在忙的一家算这时候动过的：排最前面
const NOW: i64 = i64::MAX;
/// 不是目录的两组（目录里不会有 @）
const PINNED: &str = "@pinned";
const RUNNING: &str = "@running";

pub struct Side {
    pub search: Composer,
    pub searching: bool,
    /// 智能体要的密钥、正在往里打（卡片在输入框上面）
    pub key: Composer,
    pub keying: bool,
    /// 正在改哪段会话的名字
    pub rename: Option<(String, Composer)>,
    /// 点「更多」多列了几段的组
    more: HashMap<String, usize>,
    /// 画着的几组
    heads: Vec<Head>,
    /// 画着的几件远程终端里的事
    afoot: Vec<Afoot>,
    /// 要换到哪、打开那里的哪段
    pub going: Option<(Place, Option<String>)>,
    /// 要走、正问着的；答应了的（ask.rs）
    pub asked: Option<Exit>,
    pub agreed: Option<Exit>,
    /// 还在做的几件，各从什么时候起看到的；点了一件，到了那里再做的（chores.rs）
    pub chores: Vec<(Instant, Chore)>,
    pub then: Option<Then>,
    /// 都列出来
    pub spread: bool,
    /// 要去别处说的：哪里、说什么；别的机器上的
    errands: Vec<(Place, &'static str, Value, bool)>,
}

impl Side {
    pub fn new(fs: &mut glyphon::FontSystem) -> Side {
        let mut key = Composer::new(fs, 14.0);
        key.secret = true;
        Side { search: Composer::new(fs, 13.0), key, keying: false, searching: false, rename: None, more: HashMap::new(), heads: Vec::new(), afoot: Vec::new(), going: None, asked: None, agreed: None, chores: Vec::new(), then: None, spread: false, errands: Vec::new() }
    }

    /// 不在这边打字了
    pub fn leave(&mut self) {
        (self.searching, self.rename) = (false, None);
    }
}

struct Group {
    key: String,
    title: String,
    /// 「+」在哪新建
    place: Option<Place>,
    families: Vec<Vec<Kin>>,
    /// 那里的终端里在跑的、跑完了还没看的：排在前面
    afoot: Vec<Afoot>,
}

/// 画出来的一组的标题
struct Head {
    key: String,
    title: String,
    place: Option<Place>,
    shut: bool,
    /// 收着的里头有在等人的：回答（真）、确认
    asks: Option<bool>,
}

enum Line {
    Head(usize),
    Row(Kin),
    Afoot(Afoot),
    /// 第几组的「更多」；都列出来了是「收起」
    More(usize, bool),
}

impl Line {
    fn high(&self) -> f32 {
        match self {
            Line::Head(_) => HEAD_H,
            Line::Row(k) if k.text.is_some() => FOUND_H,
            _ => ROW_H,
        }
    }
}

/// 一段会话前面、右边标什么
#[derive(Default)]
struct Mark {
    /// 在干什么、在等
    shape: Option<Shape>,
    /// 做完了还没看
    done: bool,
    /// 等人：回答（真）、确认
    asks: Option<bool>,
}

/// 在等人的画什么：等回答、等确认
fn asked(answer: bool) -> (Icon, u32, &'static str) {
    if answer { (Icon::Ask, look::ACCENT, "在问你，等你回答") } else { (Icon::Hand, look::AMBER, "有一步等你确认") }
}

/// 列表里的第几段：这个目录的在前，接着是这台别的目录的、别的机器的
impl Brain {
    pub fn listed(&self, i: usize) -> Option<&Summary> {
        self.far(i).map_or_else(|| self.summaries.get(i), |f| Some(f.2))
    }

    /// 不在这个目录的：哪台机器（空的是这台）、哪个目录、有哪几段
    pub fn beyond(&self) -> impl Iterator<Item = (Option<&There>, &str, &[Summary])> {
        let near = self.others.iter().flatten().map(|o| (None, o.0.as_str(), &o.1[..]));
        near.chain(self.afar.1.iter().flat_map(|t| t.dirs.iter().map(move |o| (Some(t), o.0.as_str(), &o.1[..]))))
    }

    /// 第几段不在这个目录里：哪台机器、哪个目录、那一段
    pub fn far(&self, i: usize) -> Option<(Option<&There>, &str, &Summary)> {
        let mut i = i.checked_sub(self.summaries.len())?;
        for (there, dir, all) in self.beyond() {
            match all.get(i) {
                Some(s) => return Some((there, dir, s)),
                None => i -= all.len(),
            }
        }
        None
    }

    /// 第几段在别的机器上：那台
    pub fn there(&self, i: usize) -> Option<&There> {
        self.far(i)?.0
    }

    /// 那台没连着
    pub fn lost(&self, host: Option<&str>) -> Option<&There> {
        self.afar.1.iter().find(|t| host.is_some() && t.host.as_deref() == host && !t.lost().is_empty())
    }

    /// 按第几段的先后，全部
    pub fn all_listed(&self) -> impl Iterator<Item = &Summary> {
        self.summaries.iter().chain(self.beyond().flat_map(|o| o.2))
    }

    pub fn find_listed(&self, id: &str) -> Option<usize> {
        self.all_listed().position(|s| s.id == id)
    }

    /// 下面有几段子会话、连它在内有没有在干活的
    pub fn family(&self, i: usize, busy: impl Fn(&str) -> bool) -> (usize, bool) {
        let (mut all, mut i) = (&self.summaries[..], i);
        for (_, _, next) in self.beyond() {
            if i < all.len() {
                break;
            }
            (i, all) = (i - all.len(), next);
        }
        let tree = kin::tree(all, &Default::default(), None);
        let Some(at) = tree.iter().position(|k| k.at == i) else { return (0, false) };
        let kids = tree[at].kids;
        (kids, tree[at..=at + kids].iter().any(|k| busy(&all[k.at].id)))
    }

    /// 要从 here 换到别处了：这台有哪些
    pub fn hand_lists(&mut self, here: String) -> Lists {
        let own = (here, std::mem::take(&mut self.summaries));
        std::iter::once(own).filter(|o| !o.1.is_empty()).chain(self.others.take().into_iter().flatten()).collect()
    }

    /// 刚换到 dir：那台有哪些已经知道了
    pub fn take_lists(&mut self, mut all: Lists, dir: &str) {
        if let Some(i) = all.iter().position(|o| o.0 == dir) {
            self.summaries = all.remove(i).1;
        }
        self.others = Some(all).filter(|all| !all.is_empty());
    }
}

impl State {
    /// 离开窗口、要关了：这台有哪些会话交给 fleet 记着
    pub fn leave_lists(&self) {
        if self.brain.listed && self.alone.is_none() && self.cards.only.is_none()
            && let Some(host) = self.place.as_ref().and_then(|p| p.host.clone())
        {
            let own = (self.here(), self.brain.summaries.clone());
            let lists = std::iter::once(own).filter(|o| !o.1.is_empty()).chain(self.brain.others.clone().into_iter().flatten()).collect();
            self.fleet.borrow_mut().know(Some(&host), lists);
        }
        self.fleet.borrow().remember(&self.places.dir());
    }

    /// 列表里的第几段在哪
    pub fn place_of(&self, i: usize) -> Place {
        let here = || self.place.as_ref().and_then(|p| p.host.clone());
        match self.brain.far(i) {
            Some((there, dir, _)) => Place { host: there.map_or_else(here, |t| t.host.clone()), dir: dir.into() },
            None => Place { host: here(), dir: self.here() },
        }
    }

    /// 状态板上的这一段：在别的机器上的看那台的
    pub fn said_of(&self, id: &str) -> Option<&Row> {
        match id.split_once('@') {
            Some((id, host)) => self.brain.afar.1.iter().find(|t| t.host.as_deref().unwrap_or("") == host)?.board.of(id),
            None => self.aide.board.of(id),
        }
    }

    /// 这会儿连得上第几段在的那里
    pub fn reaches(&self, i: usize) -> bool {
        self.brain.connected() || self.brain.there(i).is_some()
    }

    /// 这个窗口在哪个目录
    pub fn here(&self) -> String {
        if self.brain.workspace.is_empty() { self.place.as_ref().map(|p| p.dir.clone()).unwrap_or_default() } else { self.brain.workspace.clone() }
    }

    /// 打开着的、正要打开的那段
    pub fn opened(&self) -> Option<&str> {
        self.brain.current().or(self.wanted.as_deref())
    }

    fn query(&self) -> String {
        self.side.search.text.trim().to_lowercase()
    }

    /// 在问你、在等确认的
    pub fn asked_by(&self, s: &Summary) -> Option<bool> {
        if self.brain.questions.iter().any(|q| q.session == s.id) {
            return Some(true);
        }
        let said = || self.said_of(&s.id).map_or(s.asks, Row::asks);
        self.brain.approvals.iter().any(|a| a.session == s.id).then_some(false).or_else(said)
    }

    /// 列表里的这一段（别的目录的也算）：名字；在忙的在干什么、是不是在等你（同 asked_by）
    pub fn standing(&self, id: &str) -> Option<(String, Option<Shape>, Option<bool>)> {
        let (i, s) = (0..).map_while(|i| Some((i, self.brain.listed(i)?))).find(|(_, s)| raw(&s.id).eq_ignore_ascii_case(id))?;
        let shape = self.busy_row(i).then(|| self.mark(&Kin::alone(i, s)).shape.unwrap_or(Shape::Think));
        Some((s.title.clone(), shape, self.asked_by(s)))
    }

    /// 在忙：在干、在等人、派出去的还在干
    pub fn busy_row(&self, i: usize) -> bool {
        let Some(s) = self.brain.listed(i) else { return false };
        if i >= self.brain.summaries.len() {
            return self.said_of(&s.id).map_or(s.rests, |r| r.busy());
        }
        self.brain.at_work(s) || s.team || self.asked_by(s).is_some() || self.brain.current() == Some(s.id.as_str()) && self.brain.moving()
    }

    fn busy_family(&self, f: &[Kin]) -> bool {
        f.iter().any(|k| self.busy_row(k.at) || k.hidden.iter().any(|i| self.busy_row(*i)))
    }

    fn mark(&self, k: &Kin) -> Mark {
        let Some(s) = self.brain.listed(k.at) else { return Mark::default() };
        let told = self.said_of(&s.id).map_or(s.rests.then_some(Shape::Clock), |r| r.shape().filter(|_| r.busy()));
        // 收着的几段有事，写在主会话上
        let below = |of: &dyn Fn(&Summary) -> bool| k.hidden.iter().filter_map(|i| self.brain.listed(*i)).any(of);
        let asks = self.asked_by(s).or_else(|| k.hidden.iter().filter_map(|i| self.asked_by(self.brain.listed(*i)?)).next());
        let mark = |shape| Mark { shape: Some(shape), done: false, asks };
        if asks.is_some() {
            return mark(Shape::Wait);
        }
        if k.at >= self.brain.summaries.len() {
            // 不在这个目录的只有状态板知道
            let finished = &self.brain.there(k.at).map_or(&self.aide.board, |t| &t.board).finished;
            let done = |s: &Summary| finished.contains(&raw(&s.id).to_lowercase()) && !self.elsewhere.contains(&s.id);
            // 那台没连着：在跑是断之前的事，位置先不挪，前面画「没连上」
            let lost = self.brain.there(k.at).is_some_and(|t| !t.lost().is_empty());
            return match told {
                Some(shape) if !lost || shape == Shape::Clock => mark(shape),
                None if !lost && k.hidden.iter().any(|i| self.busy_row(*i)) => mark(Shape::Team),
                _ => Mark { done: done(s) || below(&done), ..Mark::default() },
            };
        }
        if self.brain.at_work(s) {
            // 等额度的状态板知道；别的自己看得更准（在写还是在想）
            return mark(told.filter(|t| *t == Shape::Clock).or(self.brain.shape(&s.id)).or(told).unwrap_or(Shape::Think));
        }
        // 它自己说完了，派出去的还在干；都在等额度的状态板知道
        let kids = below(&|s| self.brain.at_work(s));
        if s.team || self.brain.current() == Some(s.id.as_str()) && self.brain.moving() || kids {
            return mark(told.filter(|t| *t == Shape::Clock && !kids).unwrap_or(Shape::Team));
        }
        Mark { done: self.brain.unseen.contains(&s.id) || below(&|s| self.brain.unseen.contains(&s.id)), ..Mark::default() }
    }

    /// 名字、在哪（目录、机器名）里有要找的那几个字；这个目录的还找内容里有的，带着那一段
    fn hits_in(&self, dir: &str, all: &[Summary], q: &str, own: bool) -> Vec<Vec<Kin>> {
        let hit = |s: &Summary| q.split_whitespace().all(|w| s.title.to_lowercase().contains(w) || dir.to_lowercase().contains(w));
        let mut out: Vec<Vec<Kin>> = all.iter().enumerate().filter(|(_, s)| hit(s)).map(|(i, s)| vec![Kin::alone(i, s)]).collect();
        for (id, text) in self.brain.inside.iter().filter(|_| own) {
            if let Some(i) = all.iter().position(|s| s.id == *id && !hit(s)) {
                out.push(vec![Kin { text: Some(text.clone()), ..Kin::alone(i, &all[i]) }]);
            }
        }
        out
    }

    /// 分好的组，各台机器的混在一起：置顶的在最上面。按目录：最近动过的目录在前；按日子：在跑的、今天、昨天……。
    /// 组里在忙的在前，其余新的在前。在搜的时候按目录列搜到的
    fn groups(&self) -> Vec<Group> {
        // 先问好终端：它也要借 kept
        let q = self.query();
        let mut afoot = if q.is_empty() { self.afoot() } else { Vec::new() };
        let (kept, here) = (self.kept.borrow(), self.here());
        let by_time = kept.by_time() && q.is_empty();
        let of_place = |place: Place, families, afoot| {
            // 远程的目录名后面写上是哪台。收起的组分机器记
            let machine = place.host.as_ref().map_or(String::new(), |h| format!(" · {}", machines::title(h)));
            let key = place.host.as_ref().map_or(place.dir.clone(), |h| format!("{h}:{}", place.dir));
            Group { key, title: format!("{}{machine}", place.name()), place: Some(place), families, afoot }
        };
        let (mut out, mut pins, mut loose) = (Vec::new(), Vec::new(), Vec::new());
        let mut base = 0;
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        let own = std::iter::once((true, None, here.as_str(), &self.brain.summaries[..]));
        for (own, there, dir, all) in own.chain(self.brain.beyond().map(|(there, dir, all)| (false, there, dir, all))) {
            let place = Place { host: there.map_or(host.clone(), |t| t.host.clone()), dir: dir.into() };
            let machine = place.host.as_ref().map_or(String::new(), |h| format!(" · {}", machines::title(h)));
            let mut families = if q.is_empty() { kin::families(all, kept.shut(), self.opened()) } else { self.hits_in(&format!("{dir}{machine}"), all, &q, own) };
            for k in families.iter_mut().flatten() {
                k.at += base;
                k.hidden.iter_mut().for_each(|i| *i += base);
            }
            for f in families.iter_mut().filter(|_| q.is_empty()) {
                if self.busy_family(f) {
                    f[0].latest = NOW;
                }
            }
            base += all.len();
            let (pinned, rest): (Vec<_>, Vec<_>) = families.into_iter().partition(|f| f[0].pinned && q.is_empty());
            pins.extend(pinned);
            if by_time {
                loose.extend(rest);
            } else {
                let here: Vec<Afoot> = afoot.extract_if(.., |a| a.place == place).collect();
                if !rest.is_empty() || !here.is_empty() {
                    out.push(of_place(place, rest, here));
                }
            }
        }
        // 还没有会话的目录
        for a in afoot.extract_if(.., |_| !by_time) {
            match out.iter_mut().find(|g| g.place.as_ref() == Some(&a.place)) {
                Some(g) => g.afoot.push(a),
                None => out.push(of_place(a.place.clone(), Vec::new(), vec![a])),
            }
        }
        let latest = |f: &Vec<Kin>| std::cmp::Reverse(f[0].latest);
        // 终端里的事不挪动有会话的组：开关一下卡片，整个列表不跳
        let since = |g: &Group| g.afoot.iter().map(|a| std::cmp::Reverse(a.since)).min();
        out.sort_by_key(|g| g.families.iter().map(latest).min().or_else(|| since(g)));
        let named = |key: &str, title: String, (families, afoot)| Group { key: key.into(), title, place: None, families, afoot };
        if by_time {
            let today = when::today();
            let mut days: BTreeMap<_, (Vec<Vec<Kin>>, Vec<Afoot>)> = BTreeMap::new();
            let (running, rest): (Vec<_>, Vec<_>) = loose.into_iter().partition(|f| f[0].latest == NOW);
            // 那台的钟快一点的：算今天
            let day = |at: i64| when::date(at).min(today);
            for f in rest {
                days.entry(day(f[0].latest)).or_default().0.push(f);
            }
            let (on, done): (Vec<_>, Vec<_>) = afoot.into_iter().partition(|a| a.running);
            for a in done {
                days.entry(day(a.since)).or_default().1.push(a);
            }
            out.extend(Some((running, on)).filter(|f| !f.0.is_empty() || !f.1.is_empty()).map(|f| named(RUNNING, "运行中".into(), f)));
            out.extend(days.into_iter().rev().map(|(day, f)| named(&format!("@{day}"), when::named(day, today), f)));
        }
        if !pins.is_empty() {
            out.insert(0, named(PINNED, "置顶".into(), (pins, Vec::new())));
        }
        if q.is_empty() {
            for g in &mut out {
                g.families.sort_by_key(latest);
            }
        }
        out
    }

    /// 从上到下有哪些行
    fn side_lines(&self) -> (Vec<Head>, Vec<Line>) {
        let (mut heads, mut lines) = (Vec::new(), Vec::new());
        let (searching, now) = (!self.query().is_empty(), self.opened());
        let is_now = |k: &Kin| now.is_some() && self.brain.listed(k.at).map(|s| s.id.as_str()) == now;
        for Group { key, title, place, families, afoot } in self.groups() {
            let n = heads.len();
            let shut = !searching && self.kept.borrow().shut_groups().contains(&key);
            let asks = families.iter().flatten().filter(|_| shut).find_map(|k| self.mark(k).asks);
            lines.push(Line::Head(n));
            if !shut {
                lines.extend(afoot.into_iter().map(Line::Afoot));
                let whole = searching || key == PINNED || key == RUNNING;
                let more = self.side.more.get(&key).copied().unwrap_or(0);
                let (total, mut hidden) = (families.len(), 0);
                for (i, f) in families.into_iter().enumerate() {
                    if whole || i < FEW + more || f[0].latest == NOW || f.iter().any(is_now) {
                        lines.extend(f.into_iter().map(Line::Row));
                    } else {
                        hidden += 1;
                    }
                }
                if hidden > 0 || more > 0 && total > FEW {
                    lines.push(Line::More(n, hidden == 0));
                }
            }
            heads.push(Head { key, title, place, shut, asks });
        }
        (heads, lines)
    }

    /// 从上往下列着的几段
    fn rows(&self) -> impl Iterator<Item = Kin> {
        self.side_lines().1.into_iter().filter_map(|l| if let Line::Row(k) = l { Some(k) } else { None })
    }

    /// ⌘ 按着有一会儿了
    pub fn numbered(&self) -> bool {
        self.held.is_some_and(|at| at.elapsed() >= crate::HOLD)
    }

    /// ⌘1–9：从上往下第几段
    pub fn open_nth(&mut self, n: usize) {
        let nth = self.rows().nth(n);
        if let Some(k) = nth {
            self.open_row(k.at);
        }
    }

    /// 在搜的框里按了回车：打开列着的第一段
    pub fn open_first(&mut self) {
        let first = self.rows().next();
        self.side.leave();
        if let Some(k) = first {
            self.open_row(k.at);
        }
    }

    /// 打开列表里的第几段；是按内容搜到的就直接翻到那几个字
    pub fn open_row(&mut self, i: usize) {
        let Some(id) = self.brain.listed(i).map(|s| s.id.clone()) else { return };
        if self.elsewhere.contains(&id) {
            self.want = Some(Want::Front(id));
            return;
        }
        if self.brain.far(i).is_some() {
            self.side.going = Some((self.place_of(i), Some(raw(&id).into())));
            return;
        }
        let within = !self.query().is_empty() && self.rows().any(|k| k.at == i && k.text.is_some());
        let word = self.side.search.text.split_whitespace().next().filter(|_| within).map(str::to_string);
        (self.page, self.back) = (None, None);
        if self.brain.current() != Some(id.as_str()) {
            self.open(&id);
        }
        if let Some(word) = word {
            self.open_find(Some(&word));
        }
    }

    /// 打开着的是子会话：它的主会话在列表里第几个
    pub fn above(&self) -> Option<usize> {
        let id = self.brain.parent()?;
        self.brain.summaries.iter().position(|s| s.id == id)
    }

    /// 点了别处的：换过去；要在那里改的，连上去说
    pub fn follow_side(&mut self, o: &Opts) {
        for (place, method, params, afar) in std::mem::take(&mut self.side.errands) {
            let post = self.proxy.clone();
            if afar {
                self.fleet.borrow_mut().tell(place, method, params, o, &post);
                continue;
            }
            let (program, args, envs) = crate::command_of(o, &place);
            std::thread::spawn(move || {
                let done = Conn::spawn(&program, &args, &envs, String::new(), || {}).map_err(|e| (0, e.to_string())).and_then(|c| c.once(crate::brain::introduce(false), method, params));
                let _ = post.send_event(UserEvent::Managed(done));
            });
        }
        if let Some((place, id)) = self.side.going.take() {
            self.go_there(place, id, o);
        }
        self.follow_way(o);
    }

    /// 换到这台机器的另一个目录，打开那段会话
    pub fn go_dir(&mut self, dir: String, id: Option<String>, o: &Opts) {
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        self.go_there(Place { host, dir }, id, o);
    }

    /// 换到列着的一个地方，打开那段会话；列表停在原来滚到的地方。要丢东西的先问
    pub fn go_there(&mut self, place: Place, id: Option<String>, o: &Opts) {
        if self.parts(Exit::To(place.clone(), id.clone())) {
            return;
        }
        let (proxy, at) = (self.proxy.clone(), self.side_scroll);
        self.go_to(place, o, &proxy);
        // 键盘走到的那一行已经不是原来那行了
        (self.side_scroll, self.ring) = (at, None);
        self.open_there(id);
    }

    pub fn press_side(&mut self, hit: Hit, o: &Opts) -> bool {
        match hit {
            Hit::Fold => self.fold(!self.folded),
            Hit::Group(n) => {
                if let Some(key) = self.side.heads.get(n).map(|h| h.key.clone()) {
                    self.kept.borrow_mut().shut_group(&key);
                }
            }
            Hit::MoreIn(n, shut) => {
                if let Some(key) = self.side.heads.get(n).map(|h| h.key.clone()) {
                    if shut {
                        self.side.more.remove(&key);
                    } else {
                        *self.side.more.entry(key).or_default() += MORE;
                    }
                }
            }
            Hit::Afoot(n) => {
                if let Some(a) = self.side.afoot.get(n).cloned() {
                    self.see_afoot(a);
                }
            }
            Hit::Sorts => self.pop_sorts(),
            Hit::ByTime(on) => {
                self.kept.borrow_mut().sort_by_time(on);
                self.side_scroll = 0.0;
            }
            Hit::NewIn(n) => {
                if let Some(place) = self.side.heads.get(n).and_then(|h| h.place.clone()) {
                    self.new_in(place, o);
                }
            }
            Hit::Again(n) => {
                if let Some(place) = self.side.heads.get(n).and_then(|h| h.place.clone())
                    && !self.fleet.borrow_mut().again(place.host.as_deref())
                {
                    self.go_there(place, None, o);
                }
            }
            Hit::NewBeside(i) => {
                self.new_in(self.place_of(i), o);
            }
            Hit::RowMenu(i) => self.pop_row(i),
            Hit::AfootMenu(n) => self.pop_afoot(n),
            Hit::Chore(i) => self.see_chore(i),
            Hit::Chores => self.side.spread ^= true,
            Hit::Under(i) => {
                if let Some(id) = self.brain.summaries.get(i).map(|s| s.id.clone()) {
                    self.new_conversation();
                    self.brain.new_under(&id);
                }
            }
            Hit::Kin(i) => {
                if let Some(id) = self.brain.listed(i).map(|s| s.id.clone()) {
                    self.kept.borrow_mut().shut_kids(raw(&id));
                }
            }
            Hit::Pin(i) => {
                if let Some((id, on)) = self.brain.listed(i).map(|s| (s.id.clone(), !s.pinned)) {
                    self.manage(&id, "sessions.pin", json!({ "id": id, "pinned": on }));
                }
            }
            Hit::Rename(i) => {
                if let Some((id, title)) = self.brain.listed(i).map(|s| (s.id.clone(), s.title.clone())) {
                    let mut name = Composer::new(&mut self.text.fs, 13.0);
                    name.insert(&title);
                    name.select(0, title.len());
                    self.side.rename = Some((id, name));
                }
            }
            Hit::Adopt(i) => self.brain.adopt(i),
            _ => return false,
        }
        true
    }

    fn new_in(&mut self, place: Place, o: &Opts) {
        if place.dir == self.here() && place.host.as_deref().unwrap_or("") == self.host() { self.new_conversation() } else { self.go_there(place, None, o) }
    }

    /// 改列表里的一段：归这个窗口连着的大脑管的直接说，别处的连上那里的说一句
    pub fn manage(&mut self, id: &str, method: &'static str, mut params: Value) {
        match self.brain.find_listed(id).filter(|i| self.brain.far(*i).is_some()) {
            Some(i) => {
                params["id"] = json!(raw(id));
                self.side.errands.push((self.place_of(i), method, params, self.brain.there(i).is_some()));
            }
            None => self.brain.manage(id, method, params),
        }
    }

    /// 别处的那件办完了
    pub fn managed(&mut self, done: Answer) {
        if let Err((_, why)) = done {
            self.say(format!("没改成：{why}"));
        }
        self.brain.list_others();
    }

    // ---------------- 画 ----------------

    pub fn draw_conversations(&mut self, bottom: f32, quads: &mut Vec<Quad>) {
        // 右边的小字、按钮到哪
        let wide = self.side();
        let right = wide - 19.0;
        if self.place.is_none() {
            return;
        }
        let mut y = HEADER_H;
        self.draw_field(SEARCH, [10.0, y, wide - 21.0, 30.0], "搜索对话", NO_CLIP, quads);
        y += 36.0;
        // 会话要大脑管得了设置（全权的连接）才谈得上助手；还不知道的先占着，不然一连上整个列表往下跳
        if self.brain.manage || !self.brain.modern() {
            self.draw_aide_row(y, quads);
            y += 44.0;
        }
        // 这个目录还没有会话，旁边有个找不到了的：多半是改了名、挪过来的
        if self.brain.summaries.is_empty() && self.side.search.text.is_empty() {
            for (i, (dir, count)) in self.brain.strays.clone().into_iter().enumerate() {
                let r = [8.0, y + 2.0, wide - 17.0, 50.0];
                if self.over(r) {
                    quads.push(self.tint(r, look::FILL1, 6.0, NO_CLIP));
                }
                let name = Place { host: None, dir }.name();
                self.words(&format!("把「{name}」的 {count} 段会话接到这里"), 13.5, false, 18.0, y + 9.0, wide - 36.0, NO_CLIP, look::ACCENT);
                self.words("原来的目录找不到了，是挪到这里了吗", 11.5, false, 18.0, y + 30.0, wide - 36.0, NO_CLIP, look::FAINT);
                self.hits.push((r, Hit::Adopt(i)));
                y += 54.0;
            }
        }
        let top = y;
        let list = [0.0, top, wide, bottom];
        self.brain.look_inside(&self.query());
        let (heads, lines) = self.side_lines();
        (self.side.heads, self.side.afoot) = (heads, Vec::new());
        if lines.is_empty() && !self.query().is_empty() {
            let says = match () {
                _ if self.brain.searched(&self.query()) => "没有搜到",
                _ if self.awaiting("").is_empty() => "正在找…",
                _ => "标题里没有，连上了再找里面的",
            };
            self.words(says, 12.5, false, 18.0, top + 10.0, wide - 36.0, list, look::FAINT);
        } else if lines.is_empty() && !self.brain.listed && self.brain.has_conn() {
            // 列表还没到
            self.bones(crate::bones::Kind::List, [18.0, top, right - 18.0, bottom - top], list);
        }
        let total: f32 = lines.iter().map(Line::high).sum::<f32>() + 8.0;
        let most = (total - (bottom - top)).max(0.0);
        self.side_scroll = self.side_scroll.clamp(0.0, most);
        let from = self.hits.len();
        self.zones.push(Zone { hits: from..from, top, bottom, up: self.side_scroll > 0.5, down: self.side_scroll < most - 0.5, place: ring::Place::Side });
        self.rail(Of::Side, [top, bottom, wide - 1.0], bottom - top, total, self.side_scroll);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let (mut below, mut nth, numbered) = (top - self.side_scroll, 0, self.numbered());
        for line in lines {
            let y = below;
            below += line.high();
            nth += matches!(line, Line::Row(_)) as usize;
            if below < top || y > bottom {
                continue;
            }
            match line {
                Line::Head(n) => self.draw_group(n, y, list, quads),
                Line::More(n, shut) => {
                    let r = [8.0, y + 1.0, wide - 17.0, ROW_H - 2.0];
                    let over = self.over_in(r, list);
                    if over {
                        quads.push(self.tint(r, look::FILL1, 6.0, list));
                    }
                    self.words(if shut { "收起" } else { "更多" }, 12.5, false, TEXT, y + 5.0, 80.0, list, if over { look::DIM } else { look::FAINT });
                    self.hint(&if shut { format!("只列最近的 {FEW} 段") } else { format!("再列 {MORE} 段") }, r, list);
                    self.hit_in(r, list, Hit::MoreIn(n, shut));
                }
                Line::Afoot(a) => self.draw_afoot(a, y, now, list, quads),
                Line::Row(k) => self.draw_session(&k, y, (numbered && nth < 10).then_some(nth), now, list, quads),
            }
        }
    }

    /// 侧边栏里的一块：底是微透的就也透一点
    fn tint(&self, r: [f32; 4], fill: u32, round: f32, clip: [f32; 4]) -> Quad {
        Quad::new(r[0], r[1], r[2], r[3], self.wash()(fill), round, clip)
    }

    /// 在能滚的一块里、没被边上切掉的那部分
    fn over_in(&self, r: [f32; 4], list: [f32; 4]) -> bool {
        self.over(r) && self.mouse.1 > list[1] && self.mouse.1 < list[3]
    }

    /// 助手：头像、在干什么
    fn draw_aide_row(&mut self, y: f32, quads: &mut Vec<Quad>) {
        // 右边的小字、按钮到哪
        let wide = self.side();
        let right = wide - 19.0;
        let (r, on) = ([8.0, y, wide - 17.0, 40.0], self.at_aide());
        if on || self.over(r) {
            quads.push(self.tint(r, if on { look::FILL2 } else { look::FILL1 }, 10.0, NO_CLIP));
        }
        let (busy, waits) = self.aide.board.working();
        let (shape, says) = match () {
            _ if self.aide.on_call() => (Shape::Hear, "在说话".into()),
            _ if self.aide.begs() => (Shape::Wait, "在等你确认".into()),
            _ if waits > 0 => (Shape::Wait, format!("{waits} 段在等你")),
            _ if busy > 0 => (Shape::Text, format!("{busy} 段在跑")),
            _ if self.aide.linked() => match (self.aide.resting(), self.aide.helpers()) {
                (Some(rest), _) => (Shape::Wait, rest.words()),
                // 它自己在干
                _ if self.aide.reacting() => self.aide.at_it(),
                (_, Some((all, rests, _))) => crate::doing::team(all, rests),
                _ => (Shape::Text, "没有在跑的".into()),
            },
            _ if self.aide.absent() => (Shape::Text, "还没装".into()),
            _ if self.brain.has_conn() && !self.brain.connected() => (Shape::Text, "正在连…".into()),
            _ => (Shape::Text, "没连着".into()),
        };
        self.shapes.keep("side:aide", shape, [13.0, y + 9.0, 22.0, 22.0], NO_CLIP);
        self.words("助手", 13.5, false, TEXT + 4.0, y + 3.0, 100.0, NO_CLIP, if on { look::INK } else { look::SOFT });
        self.words(&says, 11.0, false, TEXT + 4.0, y + 21.0, 160.0, NO_CLIP, look::FAINT);
        if self.aide.fresh {
            quads.push(Quad::new(right - 9.0, y + 16.5, 7.0, 7.0, rgba(look::ACCENT, 1.0), 3.5, NO_CLIP));
        }
        self.hits.push((r, Hit::Aide));
    }

    /// 一组的标题：点哪都收起、展开；鼠标在上面才有「排序」「新建」
    fn draw_group(&mut self, n: usize, y: f32, list: [f32; 4], quads: &mut Vec<Quad>) {
        // 右边的小字、按钮到哪
        let wide = self.side();
        let right = wide - 19.0;
        let Head { title, place, shut, asks, .. } = &self.side.heads[n];
        let (title, place, shut, asks) = (title.clone(), place.clone(), *shut, *asks);
        let r = [8.0, y + 6.0, wide - 17.0, HEAD_H - 6.0];
        let over = self.over_in(r, list);
        let lost = self.brain.lost(place.as_ref().and_then(|p| p.host.as_deref())).map(|t| (t.lost().to_string(), t.trouble.clone(), t.stuck, t.trying));
        let lw = self.words(&title, 12.0, false, 16.0, y + 10.0, wide - if lost.is_none() { 104.0 } else { 152.0 }, list, look::DIM);
        self.text.push(Src::Icon(if shut { Icon::Right } else { Icon::Expand }, 12), 20.0 + lw, y + 13.0, list, look::DIM);
        self.name(&title, crate::bones::clip_rect(r, list), Some(!shut));
        self.hit_in(r, list, Hit::Group(n));
        // 断了的写一声，下面几段是上次看到的。点了马上再连
        if let Some((lost, why, stuck, trying)) = lost {
            let x = 40.0 + lw;
            let w = self.text.label(&lost, 11.0, false, None).1.min(wide - 66.0 - x);
            let r = [x - 5.0, y + 9.0, w + 10.0, 20.0];
            let on = !trying && self.over_in(r, list);
            if on {
                quads.push(self.tint(r, look::FILL3, 6.0, list));
            }
            self.words(&lost, 11.0, false, x, y + 11.0, wide - 66.0 - x, list, if on { look::SOFT } else { look::FAINT });
            let what = match () {
                _ if trying => "",
                _ if stuck => "，点一下过去看看",
                _ => "，点一下马上再连",
            };
            let why = if why == lost { String::new() } else { format!("\n{why}") };
            self.explain(&format!("{title}：{lost}{what}{why}"), r, list);
            self.hit_in(r, list, Hit::Again(n));
        }
        if let Some(place) = &place {
            self.hint(&place.detail(), [16.0, y + 8.0, lw, 20.0], list);
        }
        // 键盘在走的时候鼠标跟着；读屏软件那边没画也能按
        let mut x = right + 2.0;
        let mut sign = |st: &mut State, icon, label: &str, hit| {
            x -= 20.0;
            let r = [x, y + 9.0, 20.0, 20.0];
            if over {
                if st.over(r) {
                    quads.push(st.tint(r, look::FILL3, 6.0, list));
                }
                st.small_sign(icon, label, r, list, look::DIM);
            } else if st.heard() {
                st.name(label, r, None);
            }
            if over || st.heard() {
                st.hit_in(r, list, hit);
            }
            x -= 2.0;
        };
        if place.is_some() {
            let label = format!("在「{title}」新建对话");
            sign(self, Icon::Plus, &label, Hit::NewIn(n));
        }
        sign(self, Icon::Sort, "排序方式", Hit::Sorts);
        if let Some(answer) = asks.filter(|_| !over) {
            let (icon, color, _) = asked(answer);
            self.text.push(Src::Icon(icon, 15), right - 15.0, y + 11.5, list, color);
        }
    }

    pub fn afoot_at(&self, n: usize) -> Option<&Afoot> {
        self.side.afoot.get(n)
    }

    /// 终端里在跑的、跑完了还没看的一件
    fn draw_afoot(&mut self, a: Afoot, y: f32, now: i64, list: [f32; 4], quads: &mut Vec<Quad>) {
        let wide = self.side();
        let (right, r) = (wide - 19.0, [8.0, y + 1.0, wide - 17.0, ROW_H - 2.0]);
        let over = self.over_in(r, list) || self.popped_shell().is_some_and(|p| p.is(&a));
        if over {
            quads.push(self.tint(r, look::FILL1, 6.0, list));
        }
        self.text.push(Src::Icon(Icon::Terminal, 14), 16.0, y + 7.0, list, if a.running { look::ACCENT } else if a.failed().is_some() { look::RED } else { look::GREEN });
        // 让它停了的：过一阵还在跑，就是没理会
        let halted = halted(&a).filter(|_| a.running);
        let stopping = halted.and_then(|t| STUBBORN.checked_sub(t));
        let ended = format!("终端里{}{}，还没看", if a.group > 0 { "放到后台的" } else { "" }, crate::news::how(a.code));
        let (says, short) = match halted {
            Some(_) if stopping.is_some() => ("正在停", Some("正在停")),
            Some(_) => ("没停下来，还在跑", Some("没停下")),
            None if a.running => (if a.group > 0 { "终端里放到后台在跑" } else { "终端里在跑" }, None),
            None => (&*ended, a.failed().map(|_| "出错了")),
        };
        if let Some(left) = stopping {
            self.wake_by(Instant::now() + left);
        }
        let failed = a.failed().is_some();
        let says = format!("{says}：{}\n{}", a.name, a.place.detail());
        self.name(&says, crate::bones::clip_rect(r, list), None);
        self.hint(&says, [14.0, y + 5.0, 18.0, 18.0], list);
        let n = self.side.afoot.len();
        self.hit_in(r, list, Hit::Afoot(n));
        let menu = [right - 18.0, y + 4.0, 20.0, 20.0];
        let left = if over && stopping.is_none() {
            if self.over(menu) {
                quads.push(self.tint(menu, look::FILL3, 6.0, list));
            }
            self.small_sign(Icon::Dots, "更多操作", menu, list, look::DIM);
            self.hit_in(menu, list, Hit::AfootMenu(n));
            menu[0]
        } else {
            let since = when::since(a.since, now);
            let (key, lw, lh) = self.text.label(short.unwrap_or(&since), 11.0, false, None);
            self.text.push(Src::Label(key), right - lw, y + (ROW_H - lh) / 2.0, list, if failed { look::RED } else { look::FAINT });
            right - lw
        };
        self.words(&a.name, 13.5, false, TEXT, y + 4.0, left - 8.0 - TEXT, list, look::SOFT);
        self.side.afoot.push(a);
    }

    fn draw_session(&mut self, k: &Kin, y: f32, digit: Option<usize>, now: i64, list: [f32; 4], quads: &mut Vec<Quad>) {
        // 右边的小字、按钮到哪
        let wide = self.side();
        let right = wide - 19.0;
        let Some(s) = self.brain.listed(k.at).cloned() else { return };
        let (inset, high) = (k.inset(), if k.text.is_some() { FOUND_H } else { ROW_H });
        let (x, r) = (TEXT + inset, [8.0 + inset, y + 1.0, wide - 17.0 - inset, high - 2.0]);
        let sel = !self.at_aide() && self.opened() == Some(s.id.as_str());
        // 菜单开着的那段：鼠标在菜单上也算
        let over = self.over_in(r, list) || self.popped_row() == Some(s.id.as_str());
        // 子会话左边的竖线：一层一条
        for n in 0..k.deep.min(3) {
            quads.push(Quad::new(23.5 + kin::STEP * n as f32, y, 1.0, high, self.wash()(look::FILL3), 0.0, list));
        }
        if sel || over {
            quads.push(self.tint(r, if sel { look::FILL2 } else { look::FILL1 }, 6.0, list));
        }
        self.hit_in(r, list, Hit::Row(k.at));
        if self.side.rename.as_ref().is_some_and(|x| x.0 == s.id) {
            self.draw_field(RENAME, [x - 10.0, y + 1.0, right + 10.0 - x, ROW_H - 2.0], "", list, quads);
            return;
        }
        let (mark, cell) = (self.mark(k), [14.0 + inset, y + 5.0, 18.0, 18.0]);
        let dot = [cell[0] + 5.5, cell[1] + 5.5, 7.0, 7.0];
        if let Some(n) = digit {
            let b = cell;
            quads.push(self.tint(b, look::FILL3, 6.0, list));
            let (key, lw, lh) = self.text.label(&n.to_string(), 11.5, true, None);
            self.text.push(Src::Label(key), b[0] + (b[2] - lw) / 2.0, b[1] + (b[3] - lh) / 2.0, list, look::SOFT);
        } else if let Some(shape) = mark.shape {
            // 在跑的是闪着的点；等你的、等额度的没在动，不闪
            let (color, blink, says) = match (mark.asks, shape) {
                (Some(answer), _) => (asked(answer).1, false, asked(answer).2),
                (_, Shape::Wait | Shape::Clock) => (look::ACCENT, false, "额度用完了，在等，到点接着做"),
                _ => (look::ACCENT, true, "在跑"),
            };
            self.shapes.dot(dot, list, color, blink);
            self.hint(says, cell, list);
        } else if let Some(host) = self.place_of(k.at).host {
            // 远程的前面是朵云；做完了还没看的是绿的
            let lost = self.brain.lost(Some(&host)).is_some();
            let icon = if lost { Icon::CloudOff } else { Icon::Cloud };
            let more = match () {
                _ if lost => "，没连上，不知道现在怎样了",
                _ if mark.done => "，做完了，还没看",
                _ => "",
            };
            self.text.push(Src::Icon(icon, 14), cell[0] + 2.0, cell[1] + 2.0, list, if mark.done { look::GREEN } else { look::FAINT });
            self.hint(&format!("{} 上的会话{more}", machines::title(&host)), cell, list);
        } else if mark.done {
            quads.push(Quad::fill(dot, look::GREEN, 3.5, list));
            self.hint("做完了，还没看", cell, list);
        }
        // 右边：等人的 > 鼠标在上面时的菜单 > 多久前
        let menu = [right - 18.0, y + 4.0, 20.0, 20.0];
        let left = if let Some(answer) = mark.asks {
            let (icon, color, says) = asked(answer);
            self.text.push(Src::Icon(icon, 15), right - 15.0, y + 6.5, list, color);
            self.explain(says, [right - 17.0, y + 4.0, 20.0, 20.0], list);
            right - 18.0
        } else if over && self.reaches(k.at) {
            if self.over(menu) {
                quads.push(self.tint(menu, look::FILL3, 6.0, list));
            }
            self.small_sign(Icon::Dots, "更多操作", menu, list, look::DIM);
            self.hit_in(menu, list, Hit::RowMenu(k.at));
            menu[0]
        } else {
            let (key, lw, lh) = self.text.label(&when::since(if mark.shape.is_some() { now } else { s.updated }, now), 11.0, false, None);
            self.text.push(Src::Label(key), right - lw, y + (ROW_H - lh) / 2.0, list, look::FAINT);
            right - lw
        };
        // 下面有子会话的：名字后面一个箭头，收着时写有几段
        let fold = match k.kids {
            0 => 0.0,
            n if k.shut => 24.0 + 7.0 * n.to_string().len() as f32,
            _ => 20.0,
        };
        let lw = self.words(&s.title, 13.5, false, x, y + 4.0, left - 8.0 - fold - x, list, if sel { look::INK } else { look::SOFT });
        if k.kids > 0 {
            let r = [x + lw + 2.0, y + 5.0, fold - 2.0, 18.0];
            if self.over(r) {
                quads.push(self.tint(r, look::FILL3, 6.0, list));
            }
            self.text.push(Src::Icon(if k.shut { Icon::Right } else { Icon::Expand }, 12), r[0] + 3.0, y + 8.0, list, look::DIM);
            if k.shut {
                self.words(&k.kids.to_string(), 11.0, false, r[0] + 16.0, y + 6.5, 30.0, list, look::FAINT);
            }
            let label = format!("{} {} 段子会话", if k.shut { "展开" } else { "收起" }, k.kids);
            self.explain(&label, r, list);
            self.hit_in(r, list, Hit::Kin(k.at));
        }
        if let Some(text) = &k.text {
            self.words(text, 11.5, false, x, y + 25.0, right - x, list, look::FAINT);
        }
    }
}
