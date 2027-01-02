//! 关了再开还在的：每段会话没发出去的话、窗口多大在哪、界面放大了多少。都在这台的 state.json 里。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, Position};
use winit::event_loop::ActiveEventLoop;
use winit::monitor::MonitorHandle;
use winit::window::{Window, WindowAttributes};

use crate::State;
use crate::brain::{Attachment, Blank, Brain};
use crate::haul::{Haul, Words};
use crate::places::Place;
use crate::update::Back;
use crate::roster::Look;

/// 最多记几段会话的（旧的先丢）
const MOST: usize = 100;
/// 能放大、缩小到的几档
const ZOOMS: [f32; 7] = [0.85, 0.9, 1.0, 1.1, 1.2, 1.35, 1.5];
/// 窗口最小多大（没放大时）
pub const LEAST: (f64, f64) = (760.0, 480.0);
/// 只有一段会话的窗口最小多大
const ALONE: (f64, f64) = (480.0, 400.0);

/// 任务栏多高：winit 不说，按 Windows 的算
const BAR: f64 = 48.0;

/// 开多大：自己拉的能占满屏幕，头一次的四周留点边
fn fit(last: Option<(f64, f64)>, first: (f64, f64), screen: Option<(f64, f64)>) -> (f64, f64) {
    let (w, h) = last.unwrap_or(first);
    let Some((sw, sh)) = screen else { return (w, h) };
    let (mw, mh) = if last.is_some() { (sw, sh) } else { (sw - 40.0, sh - BAR - 40.0) };
    (w.min(mw.max(LEAST.0)), h.min(mh.max(LEAST.1)))
}

/// 窗口（在哪、多大；大小按点算，一点 s 个坐标）的标题行有多宽露在这块屏幕上：够宽才抓得住、拖得动
fn grip([x, y, w, _]: [f64; 4], s: f64, [mx, my, mw, mh]: [f64; 4]) -> f64 {
    let row = (my..my + mh - 60.0).contains(&(y + 20.0));
    if row { (x + w * s).min(mx + mw) - x.max(mx) } else { 0.0 }
}

/// 窗口（左、上、右、下）放进 room 里：放不下的缩到放得下，伸出去的挪回来
#[cfg(any(windows, test))]
pub fn inside(at: [i32; 4], room: [i32; 4]) -> [i32; 4] {
    let fit = |from: i32, to: i32, low: i32, high: i32| {
        let size = (to - from).min(high - low);
        let from = from.clamp(low, high - size);
        (from, from + size)
    };
    let ((l, r), (t, b)) = (fit(at[0], at[2], room[0], room[2]), fit(at[1], at[3], room[1], room[3]));
    [l, t, r, b]
}

/// 从哪个窗口开的就错开一点放，不伸出那块屏幕
pub fn beside(w: &Window, (width, height): (f64, f64)) -> Option<PhysicalPosition<i32>> {
    let p = w.outer_position().ok()?;
    let Some(m) = w.current_monitor() else { return Some(PhysicalPosition::new(p.x + 60, p.y + 60)) };
    let (s, at, all) = (m.scale_factor(), m.position(), m.size());
    let shift = |p: i32, from: i32, all: u32, size: f64| (p + 60).min(from + all as i32 - (size * s) as i32).max(from);
    Some(PhysicalPosition::new(shift(p.x, at.x, all.width, width), shift(p.y, at.y, all.height, height + BAR)))
}

#[derive(Serialize, Deserialize, Default, PartialEq, Clone)]
#[serde(default)]
struct Data {
    /// 哪段会话的（新对话的记哪个目录的）、写了什么；新写的在后
    drafts: Vec<(String, String)>,
    zoom: Option<f32>,
    /// 左、上、宽、高
    window: Option<[f64; 4]>,
    maximized: bool,
    /// 不要菜单栏的图标
    no_tray: bool,
    /// 有新版本只提一句，不自己下
    no_updates: bool,
    /// 对话里连思考也显示，几步都做完了才收成一行（设置 › 通用 › 对话内容 › 完整）
    full: bool,
    /// 智能体那张卡片上回怎么看的
    agents: Look,
    /// 会话列表按日子分组（平时按目录）、收着的组
    by_time: bool,
    shut_groups: BTreeSet<String>,
    /// 会话列表收着；拖过的宽度
    folded: bool,
    side: Option<f32>,
    /// 下面的子会话收着的会话
    shut: BTreeSet<String>,
    /// 右边那列卡片占窗口的几成（拖过才有）
    cards: Option<f32>,
    /// 看文件时左边列着单子、它多宽（拖过才有）
    file_side: bool,
    file_side_wide: Option<f32>,
    /// 看文件时长的一行不折，左右滚着看
    no_wrap: bool,
    /// 改过的快捷键（keys.rs）
    keys: BTreeMap<String, String>,
    /// 别的工具里有新东西时怎么办（bring.rs）：空的是提一句，auto 直接导入，off 不管；提过的不再提
    news: String,
    offered: BTreeSet<String>,
    /// 助手念的时候不听你（设置 › 助手 › 语音）
    deaf: bool,
    /// 答应过把录音发给哪几家在线服务（fitting.rs）
    ears: BTreeSet<String>,
    /// 关掉了的「可以接着做」（next.rs）：哪段会话的、哪一块
    closed: Vec<(String, String)>,
    /// 从「新建会话」的卡片开出去的；做完了、关掉了卡片的那几段
    started: Vec<Started>,
    done: Vec<String>,
    /// 点开着的几行（opened.rs）：哪段会话的、哪几行；刚点过的在后
    open: Vec<(String, Vec<String>)>,
    /// 各段草稿带着的附件（没传完的也在，回去接着传）
    files: Vec<(String, Vec<Attachment>)>,
    /// 换新版重开前在哪（update.rs）
    back: Option<Back>,
    /// 这台电脑：留在别的机器上的终端编号都是它开头，下回认得出是自己的
    me: String,
}

/// 点了「新建会话」卡片上的「开始」
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Started {
    /// 在哪段会话里点的、卡片上写的
    pub from: String,
    pub text: String,
    /// 开出来的是哪段、什么时候（毫秒，那台机器的钟）
    pub id: String,
    pub at: i64,
}

/// 收着的展开、展开的收着
fn turn(shut: &mut BTreeSet<String>, key: &str) {
    if !shut.remove(key) {
        shut.insert(key.into());
    }
}

/// 按了发送、还发不了的一句：在哪段（还没说过话的那段认编号）、什么样子
pub struct Eager {
    pub of: String,
    pub blank: Option<Blank>,
    pub text: String,
    pub files: usize,
    pub later: bool,
}

impl Eager {
    /// 问要不要丢时怎么叫它
    pub fn said(&self) -> String {
        if self.text.trim().is_empty() { "看看附件".into() } else { self.text.clone() }
    }
}

/// 跟那台的助手写了一半的记在哪
pub fn aside(host: Option<&str>) -> String {
    format!("@{}", host.unwrap_or(""))
}

/// 新对话那页写着的记在哪
pub fn page(p: &Place) -> String {
    format!("{}:{}", p.host.as_deref().unwrap_or(""), p.dir)
}

/// 写了一半的：字、附件
type Draft<'a> = (&'a str, &'a [Attachment]);

#[derive(Default)]
pub struct Kept {
    file: PathBuf,
    data: Data,
    saved: Data,
    /// 这次开着看过别的工具的那几台（几个窗口看一次就够）
    pub looked: BTreeSet<String>,
}

impl Kept {
    pub fn load(dir: &Path) -> Kept {
        let file = dir.join("state.json");
        let data: Data = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Kept { file, saved: data.clone(), data, ..Kept::default() }
    }

    pub fn me(&mut self) -> String {
        if self.data.me.is_empty() {
            self.data.me = format!("{}-", &crate::proto::new_id()[..8]);
            self.save();
        }
        self.data.me.clone()
    }

    pub fn put(&mut self, key: &str, text: &str) {
        if self.data.drafts.iter().any(|d| d.0 == key && d.1 == text) {
            return;
        }
        self.data.drafts.retain(|d| d.0 != key);
        if !text.trim().is_empty() {
            self.data.drafts.push((key.into(), text.into()));
        }
        let extra = self.data.drafts.len().saturating_sub(MOST);
        self.data.drafts.drain(..extra);
    }

    /// 还给这段的话接在草稿前面，附件（已经在那台上的）也是
    pub fn add(&mut self, key: &str, text: &str, files: Vec<String>) {
        let had = self.draft(key);
        let all = if had.is_empty() { text.to_string() } else { format!("{text}\n\n{had}") };
        self.put(key, &all);
        let files: Vec<Attachment> = files.into_iter().map(Attachment::there).chain(self.files(key).iter().cloned()).collect();
        self.hold(key, &files);
        self.save();
    }

    /// 前面那句又交出去了
    pub fn sub(&mut self, key: &str, text: &str) {
        if let Some(rest) = self.draft(key).strip_prefix(text).map(|r| r.trim_start().to_string()) {
            self.put(key, &rest);
            self.save();
        }
    }

    pub fn draft(&self, key: &str) -> &str {
        self.data.drafts.iter().find(|d| d.0 == key).map_or("", |d| &d.1)
    }

    pub fn files(&self, key: &str) -> &[Attachment] {
        self.data.files.iter().find(|f| f.0 == key).map_or(&[], |f| &f.1)
    }

    /// 挂着附件的各段草稿
    pub fn hung(&self) -> impl Iterator<Item = &(String, Vec<Attachment>)> {
        self.data.files.iter()
    }

    pub fn hold(&mut self, key: &str, files: &[Attachment]) {
        self.data.files.retain(|f| f.0 != key);
        if !files.is_empty() {
            self.data.files.push((key.into(), files.to_vec()));
        }
        let extra = self.data.files.len().saturating_sub(MOST);
        self.data.files.drain(..extra);
    }

    /// 附件又传了一些、传完了（传完了的存下）。哪段草稿都没有它了的回 false
    pub fn sent(&mut self, now: &Attachment) -> bool {
        let mut had = false;
        for f in self.data.files.iter_mut().flat_map(|f| &mut f.1).filter(|f| f.id == now.id) {
            (*f, had) = (now.clone(), true);
        }
        if had && now.path.is_some() {
            self.save();
        }
        had
    }

    /// 走开了的那段收着的一句，能发了就发，还要等的还回来。又改了、有附件没传成的不替人发，回 false
    pub fn press(&mut self, e: Eager, brain: &mut Brain) -> Result<bool, Eager> {
        let (text, files) = (self.draft(&e.of).to_string(), self.files(&e.of).to_vec());
        if text.trim() != e.text.trim() || files.len() != e.files || files.iter().any(|f| f.path.is_none() && !brain.carries(&f.id)) {
            return Ok(false);
        }
        if !brain.connected() || crate::loops::is_loop(&text) || files.iter().any(|f| f.path.is_none()) {
            return Err(e);
        }
        brain.send_there(&e.of, e.blank, text, &files, e.later);
        self.put(&e.of, "");
        self.hold(&e.of, &[]);
        self.save();
        Ok(true)
    }

    /// 不等了：没开成的几段，卡片放回去；没说成的几句留着当草稿。有放回去的回 true
    pub fn put_back(&mut self, place: &Place, brain: &mut Brain) -> bool {
        let (kids, said, rest) = brain.drop_held();
        let had = !(kids.is_empty() && said.is_empty() && rest.is_empty());
        kids.iter().for_each(|id| self.unstart(id));
        rest.into_iter().for_each(|(id, (text, files))| self.add(&id, &text, files));
        if !said.is_empty() {
            let (texts, files): (Vec<_>, Vec<_>) = said.into_iter().unzip();
            self.add(&page(place), &texts.join("\n\n"), files.concat());
        }
        had
    }

    /// 走开以后没做成、还回来的，都进草稿。有的话回 true
    pub fn take_back(&mut self, place: &Place, brain: &mut Brain) -> bool {
        let said = brain.returned.take().map(|text| (page(place), (text, std::mem::take(&mut brain.files).into_iter().filter_map(|f| f.path).collect())));
        let all: Vec<_> = std::mem::take(&mut brain.unsaid).into_iter().chain(said).collect();
        let lost = std::mem::take(&mut brain.lost);
        lost.iter().for_each(|id| self.unstart(id));
        let had = !(all.is_empty() && lost.is_empty());
        all.into_iter().for_each(|(key, (text, files))| self.add(&key, &text, files));
        had
    }

    pub fn tray(&self) -> bool {
        !self.data.no_tray
    }

    pub fn listens(&self) -> bool {
        !self.data.deaf
    }

    pub fn switch_deaf(&mut self) {
        self.data.deaf ^= true;
        self.save();
    }

    pub fn updates(&self) -> bool {
        !self.data.no_updates
    }

    /// 要重新打开了；跟着退出时那次一起存
    pub fn set_back(&mut self, back: Back) {
        self.data.back = Some(back);
    }

    pub fn back(&self) -> Option<Back> {
        self.data.back.clone()
    }

    /// 只用一次
    pub fn returns(&mut self) -> Option<Back> {
        self.data.back.take().inspect(|_| self.save())
    }

    pub fn set_updates(&mut self, on: bool) {
        self.data.no_updates = !on;
        self.save();
    }

    pub fn switch_tray(&mut self) {
        self.data.no_tray ^= true;
        self.save();
    }

    pub fn full(&self) -> bool {
        self.data.full
    }

    pub fn show_full(&mut self, on: bool) {
        self.data.full = on;
        self.save();
    }

    pub fn agents(&self) -> Look {
        self.data.agents
    }

    pub fn see_agents(&mut self, look: Look) {
        self.data.agents = look;
        self.save();
    }

    pub fn by_time(&self) -> bool {
        self.data.by_time
    }

    pub fn sort_by_time(&mut self, on: bool) {
        self.data.by_time = on;
        self.save();
    }

    pub fn ears(&self) -> &BTreeSet<String> {
        &self.data.ears
    }

    pub fn trust_ear(&mut self, by: String) {
        self.data.ears.insert(by);
        self.save();
    }

    pub fn closed(&self, session: &str, text: &str) -> bool {
        self.data.closed.iter().any(|c| c.0 == session && c.1 == text) || self.data.started.iter().any(|s| s.from == session && s.text == text)
    }

    pub fn started(&self, session: &str) -> impl Iterator<Item = &Started> {
        self.data.started.iter().filter(move |s| s.from == session)
    }

    pub fn has_started(&self, id: &str) -> bool {
        self.data.started.iter().any(|s| s.id.eq_ignore_ascii_case(id))
    }

    pub fn start(&mut self, one: Started) {
        self.data.started.push(one);
        let extra = self.data.started.len().saturating_sub(MOST);
        self.data.started.drain(..extra);
        self.save();
    }

    /// 没开成：卡片放回去
    pub fn unstart(&mut self, id: &str) {
        self.data.started.retain(|s| s.id != id);
        self.save();
    }

    /// 开出去的这段做完了，卡片关掉
    pub fn put_away(&mut self, id: &str) {
        self.data.done.push(id.into());
        let extra = self.data.done.len().saturating_sub(MOST);
        self.data.done.drain(..extra);
        self.save();
    }

    pub fn is_away(&self, id: &str) -> bool {
        self.data.done.iter().any(|d| d == id)
    }

    /// 一段会话只记最近关掉的那块
    pub fn close(&mut self, session: &str, text: &str) {
        self.data.closed.retain(|c| c.0 != session);
        self.data.closed.push((session.into(), text.into()));
        let extra = self.data.closed.len().saturating_sub(MOST);
        self.data.closed.drain(..extra);
        self.save();
    }

    pub fn opened(&self, session: &str) -> &[String] {
        self.data.open.iter().find(|o| o.0 == session).map_or(&[], |o| &o.1)
    }

    pub fn open_row(&mut self, session: &str, mark: String, on: bool) {
        let mut marks = self.opened(session).to_vec();
        marks.retain(|m| *m != mark);
        marks.extend(on.then_some(mark));
        marks.drain(..marks.len().saturating_sub(MOST));
        self.data.open.retain(|o| o.0 != session);
        if !marks.is_empty() {
            self.data.open.push((session.into(), marks));
        }
        let extra = self.data.open.len().saturating_sub(MOST);
        self.data.open.drain(..extra);
        self.save();
    }

    pub fn shut_groups(&self) -> &BTreeSet<String> {
        &self.data.shut_groups
    }

    pub fn shut_group(&mut self, key: &str) {
        turn(&mut self.data.shut_groups, key);
        self.save();
    }

    pub fn folded(&self) -> bool {
        self.data.folded
    }

    pub fn fold(&mut self, on: bool) {
        self.data.folded = on;
        self.save();
    }

    pub fn side(&self) -> Option<f32> {
        self.data.side
    }

    pub fn widen_side(&mut self, wide: Option<f32>) {
        self.data.side = wide;
    }

    pub fn shut(&self) -> &BTreeSet<String> {
        &self.data.shut
    }

    pub fn shut_kids(&mut self, id: &str) {
        turn(&mut self.data.shut, id);
        self.save();
    }

    pub fn cards(&self) -> Option<f32> {
        self.data.cards
    }

    /// 拖着的时候不存，关窗口时一起存
    pub fn widen_cards(&mut self, part: f32) {
        self.data.cards = Some(part);
    }

    pub fn file_side(&self) -> bool {
        self.data.file_side
    }

    pub fn show_file_side(&mut self, on: bool) {
        self.data.file_side = on;
        self.save();
    }

    pub fn file_side_wide(&self) -> Option<f32> {
        self.data.file_side_wide
    }

    pub fn widen_file_side(&mut self, wide: Option<f32>) {
        self.data.file_side_wide = wide;
    }

    pub fn wraps(&self) -> bool {
        !self.data.no_wrap
    }

    pub fn switch_wrap(&mut self) {
        self.data.no_wrap ^= true;
        self.save();
    }

    pub fn key(&self, id: &str) -> Option<&str> {
        self.data.keys.get(id).map(String::as_str)
    }

    pub fn set_key(&mut self, id: &str, combo: Option<String>) {
        match combo {
            Some(combo) => self.data.keys.insert(id.into(), combo),
            None => self.data.keys.remove(id),
        };
        self.save();
    }

    pub fn news(&self) -> &str {
        &self.data.news
    }

    pub fn set_news(&mut self, mode: &str) {
        self.data.news = mode.into();
        self.save();
    }

    pub fn offered(&self, id: &str) -> bool {
        self.data.offered.contains(id)
    }

    pub fn offer(&mut self, ids: Vec<String>) {
        self.data.offered.extend(ids);
        self.save();
    }

    pub fn zoom(&self) -> f32 {
        self.data.zoom.filter(|z| (ZOOMS[0]..=ZOOMS[6]).contains(z)).unwrap_or(1.0)
    }

    /// 窗口多大：上次的（main），没有就照 first；屏幕放不下的收小（1080p 放大 150% 只有 1280×720）
    pub fn size(&self, first: (f64, f64), main: bool, el: &ActiveEventLoop) -> (f64, f64) {
        let screen = self.screen(el).or_else(|| el.primary_monitor()).map(|m| m.size().to_logical::<f64>(m.scale_factor()).into());
        fit(self.last().filter(|_| main), first, screen)
    }

    fn last(&self) -> Option<(f64, f64)> {
        self.data.window.map(|w| (w[2], w[3])).filter(|s| s.0 >= LEAST.0 && s.1 >= LEAST.1)
    }

    /// 上次在哪块屏幕上（跨着两块的算露出来多的那块）；那块不在了就没有
    fn screen(&self, el: &ActiveEventLoop) -> Option<MonitorHandle> {
        let window = self.data.window?;
        let most = |m: &MonitorHandle| {
            // macOS 的坐标按点算，别的按像素
            let s = m.scale_factor();
            let (to, wide) = if cfg!(target_os = "macos") { (s, 1.0) } else { (1.0, s) };
            let (at, size) = (m.position(), m.size());
            grip(window, wide, [at.x as f64, at.y as f64, size.width as f64, size.height as f64].map(|v| v / to))
        };
        el.available_monitors().filter(|m| most(m) >= 160.0).max_by(|a, b| most(a).total_cmp(&most(b)))
    }

    /// 放回上次的地方；那块屏幕不在了就由系统放。Windows 每次往右下错开一点，大窗口会伸出屏幕：自己放中间
    pub fn place(&self, attrs: WindowAttributes, (w, h): (f64, f64), el: &ActiveEventLoop) -> WindowAttributes {
        let attrs = attrs.with_maximized(self.data.maximized);
        if let (Some([x, y, ..]), Some(_)) = (self.data.window, self.screen(el)) {
            return attrs.with_position(if cfg!(target_os = "macos") { Position::from(LogicalPosition::new(x, y)) } else { PhysicalPosition::new(x, y).into() });
        }
        match el.primary_monitor() {
            Some(m) if cfg!(windows) => {
                let (s, at, all) = (m.scale_factor(), m.position(), m.size());
                let mid = |from: i32, all: u32, size: f64| from as f64 + ((all as f64 - size * s) / 2.0).max(0.0);
                attrs.with_position(PhysicalPosition::new(mid(at.x, all.width, w), mid(at.y, all.height, h + BAR)))
            }
            _ => attrs,
        }
    }

    #[cfg(target_os = "linux")]
    pub fn maximized(&self) -> bool {
        self.data.maximized
    }

    fn see(&mut self, w: &Window) {
        if w.is_minimized() == Some(true) || w.fullscreen().is_some() {
            return;
        }
        self.data.maximized = w.is_maximized();
        if self.data.maximized {
            return; // 不放大时多大还是记着的那样
        }
        let s = w.scale_factor();
        // 边是系统的时，开窗口说的大小是连边一起的（caption.rs）
        let size: LogicalSize<f64> = if crate::frame::merged() { w.outer_size() } else { w.inner_size() }.to_logical(s);
        // Wayland 不说窗口在哪
        let at = w.outer_position().map(|p| if cfg!(target_os = "macos") { (p.x as f64 / s, p.y as f64 / s) } else { (p.x as f64, p.y as f64) });
        let (x, y) = at.unwrap_or(self.data.window.map_or((-1e6, -1e6), |w| (w[0], w[1])));
        self.data.window = Some([x, y, size.width, size.height]);
    }

    fn save(&mut self) {
        if self.data == self.saved {
            return;
        }
        if crate::places::write(&self.file, &self.data) {
            self.saved = self.data.clone();
        }
    }
}

/// 这个窗口最近一次存的、拿来的草稿：没变就不写。不然两个窗口开着同一段，空着的那个会把另一个写着的抹掉
#[derive(Default)]
pub struct Mine(HashMap<String, Seen>);

/// 草稿看着什么样：字、哪几个附件、传完了没有
#[derive(PartialEq, Default)]
struct Seen(String, Vec<(String, bool)>);

fn seen((text, files): Draft) -> Seen {
    let text = if text.trim().is_empty() { "" } else { text };
    Seen(text.into(), files.iter().map(|f| (f.id.clone(), f.path.is_some())).collect())
}

impl Mine {
    fn wrote(&self, kept: &Kept, key: &str, now: Draft) -> bool {
        match self.0.get(key) {
            Some(was) => *was != seen(now),
            None => seen((kept.draft(key), kept.files(key))) != seen(now),
        }
    }

    fn put(&mut self, kept: &mut Kept, key: &str, now: Draft) {
        if self.wrote(kept, key, now) {
            kept.put(key, now.0);
            kept.hold(key, now.1);
            self.0.insert(key.into(), seen(now));
        }
    }

    fn take(&mut self, kept: &Kept, key: &str) -> (String, Vec<Attachment>) {
        let now = (kept.draft(key), kept.files(key));
        self.0.insert(key.into(), seen(now));
        (now.0.into(), now.1.to_vec())
    }
}

impl State {
    /// 输入框里的字算谁的
    pub fn draft_key(&self) -> String {
        match (self.brain.current(), &self.place) {
            // 等着打开的那段：这会儿打的字就是给它的
            _ if self.to_open().is_some() => self.to_open().unwrap_or_default(),
            (Some(id), _) if !self.brain.blank() => id.to_string(),
            (_, Some(p)) => page(p),
            _ => String::new(),
        }
    }

    /// 连上就打开的那段（单独的窗口、点了别的机器上的）
    pub fn to_open(&self) -> Option<String> {
        self.alone.clone().filter(|id| !id.is_empty()).or(self.wanted.clone()).filter(|_| !self.picked && self.place.is_some())
    }

    /// 刚换到别处：连上就打开这段。这会儿起打的字都是给它的
    pub fn open_there(&mut self, id: Option<String>) {
        self.park();
        self.wanted = id;
        self.unpark();
    }

    /// 这会儿还发不了的先收着（`eager`）：为什么、等什么
    fn not_yet(&self, text: &str) -> Option<&'static str> {
        match () {
            _ if self.to_open().is_some() || !self.brain.connected() && crate::loops::is_loop(text) => Some("还没连上，连上就发出去"),
            _ if self.brain.files.iter().any(|f| f.path.is_none()) => Some("附件还没传完，传完就发出去"),
            _ => None,
        }
    }

    /// 按了发送。还发不了的：话留在输入框里，能发了自己发
    pub fn hold_on(&mut self, text: &str, later: bool) -> bool {
        let Some(why) = self.not_yet(text) else { return false };
        if !text.trim().is_empty() || !self.brain.files.is_empty() {
            // 命令行给的话还不在输入框里
            if self.composer.text != text {
                self.composer.set(text);
            }
            // 等着打开的那段不是新对话
            let (of, new) = (self.draft_key(), self.to_open().is_none());
            let blank = new.then(|| self.brain.blank_here()).flatten();
            self.eager.retain(|e| e.of != of);
            self.eager.push(Eager { of, blank, text: text.into(), files: self.brain.files.len(), later });
            self.say(why.into());
        }
        true
    }

    /// 打开着的这段按过发送了，等着
    pub fn hasty(&self) -> bool {
        !self.eager.is_empty() && self.eager.iter().any(|e| e.of == self.draft_key())
    }

    /// 收着的能发了就发，走开了的也发；又改了、有附件没传成的不替人发
    pub fn follow_eager(&mut self) {
        for e in std::mem::take(&mut self.eager) {
            if e.of != self.draft_key() {
                self.eager.extend(self.kept.borrow_mut().press(e, &mut self.brain).err());
                continue;
            }
            // 新对话那页换过一段：选的可能不一样了
            let moved = e.blank.as_ref().is_some_and(|b| self.brain.current() != Some(b.id.as_str()));
            if moved || e.text != self.composer.text || e.files != self.brain.files.len() {
                self.say("和按发送的时候不一样了，要发再按一次".into());
            } else if self.composer.preedit.is_some() || self.not_yet(&e.text).is_some() {
                self.eager.push(e);
            } else {
                self.send_as(e.text, e.later);
            }
        }
    }

    /// 别的会话的草稿里，附件又传完了几个：记下
    pub fn follow_tow(&mut self) {
        for f in self.brain.tow.extract_if(.., |f| f.path.is_some()) {
            self.kept.borrow_mut().sent(&f);
        }
    }

    /// 发出去了：存着的那份也去掉（新对话一发就有了自己的编号，不去掉就留给了下一段新对话）
    pub fn done_with(&mut self, key: &str) {
        self.mine.0.insert(key.into(), Seen::default());
        let mut kept = self.kept.borrow_mut();
        kept.put(key, "");
        kept.hold(key, &[]);
        kept.save();
    }

    /// 跟这台的助手写了一半的记在哪
    pub fn aide_key(&self) -> String {
        aside(self.place.as_ref().and_then(|p| p.host.as_deref()))
    }

    /// 要去别的机器、要退了：跟助手写了一半的、没交成的留着
    pub fn park_aide(&mut self) {
        if !std::mem::take(&mut self.aide.drafted) {
            return;
        }
        let key = self.aide_key();
        let (text, mut files) = self.aide.leave();
        files.append(&mut self.brain.aside);
        self.mine.put(&mut self.kept.borrow_mut(), &key, (&text, &files));
    }

    /// 头一回打开它那页：上次写了一半的放回去
    pub fn unpark_aide(&mut self) {
        if std::mem::replace(&mut self.aide.drafted, true) {
            return;
        }
        (self.aide.draft, self.brain.aside) = self.mine.take(&self.kept.borrow(), &self.aide_key());
        self.brain.put_on();
    }

    /// 要换到别的会话：没发出去的话和附件留在这段，没传完的在后面接着传
    pub fn park(&mut self) {
        self.cancel_edit();
        let (key, text, files) = (self.draft_key(), self.composer.take(), self.brain.stow());
        self.mine.put(&mut self.kept.borrow_mut(), &key, (&text, &files));
        self.note_sent();
    }

    /// 没传完的几个传到哪了：下次从那里接着传
    fn note_sent(&self) {
        let mut kept = self.kept.borrow_mut();
        for f in self.brain.files.iter().chain(&self.brain.aside).chain(&self.brain.tow) {
            kept.sent(f);
        }
    }

    /// 换过来了：上次写了一半的放回去
    pub fn unpark(&mut self) {
        let key = self.draft_key();
        let (text, files) = self.mine.take(&self.kept.borrow(), &key);
        if !text.is_empty() {
            self.composer.set(&text);
        }
        self.brain.unstow(files);
    }

    /// 人走开了它也发得出去：正在改的以前的一句、要定时的不行
    pub fn goes_on(&self, e: &Eager) -> bool {
        !crate::loops::is_loop(&e.text) && !(self.editing.is_some() && e.of == self.draft_key())
    }

    /// 人走开了也要做完的，除了只是没传完的附件
    pub fn owes(&self) -> bool {
        self.brain.owes() || !self.eager.is_empty()
    }

    /// 不在这里了：old 手上没做完的、收着的几句、没传完的附件，连着它那条线在后面接着做
    pub fn leave_behind(&mut self, old: Brain, files: Vec<Attachment>) {
        let eager = std::mem::take(&mut self.eager);
        if let Some(place) = self.place.clone() {
            self.fleet.borrow_mut().hauls.push(Haul::new(place, old, files, eager));
        }
    }

    /// 不在这台了：跟助手说了、没交到的，连着它那条线在后面接着交
    pub fn leave_words(&mut self) {
        let place = self.place.clone().map(|p| Place { dir: String::new(), ..p });
        let words = place.and_then(|place| Some(Words::new(place, self.aide.carry()?)));
        self.fleet.borrow_mut().words.extend(words);
    }

    /// 后面做着的交得过来：是这个地方，它要发的那段这里没在写别的，它没取完的这里没在取别的
    pub fn takes(&self, h: &Haul) -> bool {
        let clear = |e: &Eager| match (self.composer.text.as_str(), self.brain.files.len()) {
            ("", 0) => true,
            now => now == (&e.text, e.files),
        };
        self.place.as_ref() == Some(&h.place) && (h.brain.fetch.is_none() || self.brain.fetch.is_none()) && h.eager.iter().all(|e| e.of != self.draft_key() || clear(e))
    }

    /// 人又在这里了：后面做着的拿过来，在这里接着
    pub fn take_up(&mut self, mut h: Haul) {
        if let Some(got) = h.brain.fetched.take() {
            self.landed(got);
        }
        self.brain.take_up(h.brain);
        for e in h.eager {
            if e.of == self.draft_key() {
                if let Some(b) = &e.blank {
                    self.brain.blank_again(b);
                }
                if self.composer.text.is_empty() && self.brain.files.is_empty() {
                    self.unpark();
                }
            }
            self.eager.push(e);
        }
        self.follow_eager();
    }

    /// 打开着的这段写着的。正在改以前的一句：是改之前的那些
    fn writing_now(&self) -> Draft<'_> {
        self.editing.as_ref().map_or((&self.composer.text, &self.brain.files), |e| (&e.1, &e.2))
    }

    /// 写着的和记着的不一样：过两秒存一次，程序崩了、断电了也只丢最后一点
    pub fn keep_soon(&mut self) {
        let wrote = |key: &str, now: Draft| self.mine.wrote(&self.kept.borrow(), key, now);
        if !wrote(&self.draft_key(), self.writing_now()) && !(self.aide.drafted && wrote(&self.aide_key(), (&self.aide.draft, &self.brain.aside))) {
            self.keep_at = None;
            return;
        }
        match self.keep_at {
            Some(at) if at <= Instant::now() => {
                self.keep_at = None;
                self.keep(false);
            }
            Some(at) => self.wake_by(at),
            None => {
                let at = Instant::now() + Duration::from_secs(2);
                self.keep_at = Some(at);
                self.wake_by(at);
            }
        }
    }

    /// 离开窗口、要退了：存一次（whole：窗口的样子也记）
    pub fn keep(&mut self, whole: bool) {
        let (key, aide) = (self.draft_key(), self.aide_key());
        let mut mine = std::mem::take(&mut self.mine);
        mine.put(&mut self.kept.borrow_mut(), &key, self.writing_now());
        if self.aide.drafted {
            mine.put(&mut self.kept.borrow_mut(), &aide, (&self.aide.draft, &self.brain.aside));
        }
        self.mine = mine;
        self.note_sent();
        let mut kept = self.kept.borrow_mut();
        if whole {
            kept.see(&self.window);
        }
        kept.save();
    }

    /// 放大（1）、缩小（-1）、原样（0）
    pub fn zoom_by(&mut self, step: isize) {
        let at = ZOOMS.iter().position(|z| *z >= self.zoom - 0.01).unwrap_or(2) as isize;
        self.zoom = if step == 0 { 1.0 } else { ZOOMS[(at + step).clamp(0, 6) as usize] };
        self.kept.borrow_mut().data.zoom = Some(self.zoom);
        self.kept.borrow_mut().save();
        self.fit_least();
        self.say(format!("界面大小 {}%", (self.zoom * 100.0).round()));
    }

    pub fn fit_least(&self) {
        let z = self.zoom.max(1.0) as f64;
        let least = if self.alone.is_some() { ALONE } else { LEAST };
        // winit 说一次就照画布重排一次大小，不算系统的边框：窗口一回比一回小。自己来
        #[cfg(windows)]
        if crate::frame::merged() {
            return crate::caption::least(&self.window, least.0 * z, least.1 * z);
        }
        self.window.set_min_inner_size(Some(LogicalSize::new(least.0 * z, least.1 * z)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_back_only_once() {
        let dir = std::env::temp_dir().join(format!("edith-back-{}", crate::proto::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let back: Back = serde_json::from_value(serde_json::json!({ "open": "3f2a", "seat": "Hidden", "unseen": ["a"], "finished": [["me@x", ["b"]]] })).unwrap();
        let mut old = Kept::load(&dir);
        old.set_back(back.clone());
        old.save();
        // 先看一眼（要不要到前面来），再用；用过就没了，下回自己打开的不照着来
        let mut new = Kept::load(&dir);
        assert!(new.back().as_ref() == Some(&back) && back.seat == crate::update::Seat::Hidden);
        assert_eq!((new.returns(), new.returns()), (Some(back), None));
        assert!(Kept::load(&dir).back().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fits_small_screens() {
        let first = (1440.0, 900.0);
        assert_eq!(fit(None, first, Some((1920.0, 1080.0))), first);
        assert_eq!(fit(None, first, Some((1280.0, 720.0))), (1240.0, 632.0));
        // 自己拉满的不收；换了块小屏幕才收
        assert_eq!(fit(Some((1512.0, 950.0)), first, Some((1512.0, 982.0))), (1512.0, 950.0));
        assert_eq!(fit(Some((2560.0, 1300.0)), first, Some((1280.0, 720.0))), (1280.0, 720.0));
        assert_eq!((fit(None, first, None), fit(None, first, Some((640.0, 400.0)))), (first, LEAST));
    }

    #[test]
    fn remembers_what_was_opened() {
        let dir = std::env::temp_dir().join(format!("edith-opened-{}", crate::proto::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut k = Kept::load(&dir);
        for (session, row, on) in [("a", "1", true), ("b", "1", true), ("a", "2", true), ("a", "1", false), ("b", "1", false)] {
            k.open_row(session, row.into(), on);
        }
        // 重开程序还在；都收起来了的不留
        let mut k = Kept::load(&dir);
        assert_eq!((k.opened("a"), k.opened("b"), k.data.open.len()), (&["2".to_string()][..], &[][..], 1));
        // 太多了丢旧的
        (0..=MOST).for_each(|n| k.open_row("a", format!("行{n}"), true));
        assert_eq!((k.opened("a").len(), k.opened("a")[0].as_str()), (MOST, "行1"));
        (0..MOST).for_each(|n| k.open_row(&format!("会话{n}"), "1".into(), true));
        assert_eq!((k.data.open.len(), k.opened("a").len()), (MOST, 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn two_windows_on_one_conversation_keep_the_draft() {
        let mut k = Kept::default();
        let (mut full, mut empty) = (Mine::default(), Mine::default());
        assert!(full.take(&k, "a").0.is_empty() && empty.take(&k, "a").0.is_empty());
        let files = [Attachment::there("/那台/甲.png".into())];
        full.put(&mut k, "a", ("写着的", &files));
        assert!(!empty.wrote(&k, "a", ("", &[])) && !full.wrote(&k, "a", ("写着的", &files)) && full.wrote(&k, "a", ("写着的", &[])));
        assert!(full.wrote(&k, "a", ("写着的", &[Attachment { path: None, ..files[0].clone() }])), "传完了、没传完不一样");
        empty.put(&mut k, "a", ("", &[]));
        assert_eq!((k.draft("a"), k.files("a")), ("写着的", &files[..]));
        // 自己清空的算数；后打开的拿得到
        assert_eq!(empty.take(&k, "a"), ("写着的".into(), files.to_vec()));
        empty.put(&mut k, "a", (" ", &files));
        assert_eq!((k.draft("a"), k.files("a").len()), ("", 1));
        empty.put(&mut k, "a", ("", &[]));
        assert_eq!(k.files("a").len(), 0);
    }

    #[test]
    fn drafts_stay_with_their_conversation() {
        let dir = std::env::temp_dir().join(format!("edith-kept-{}", std::process::id()));
        let mut k = Kept::load(&dir);
        k.put("a", "写了一半");
        k.put("b", "另一段");
        k.put("a", "写了一半，又加了点");
        k.put("b", "  ");
        k.data.window = Some([10.0, 20.0, 900.0, 600.0]);
        k.data.zoom = Some(1.2);
        // 附件跟着草稿：没传完的也留着，传完了改过来；还回来的接在前面
        let half = Attachment { name: "录像.mp4".into(), path: None, ..Attachment::there(String::new()) };
        k.hold("a", std::slice::from_ref(&half));
        k.save();
        let mut k = Kept::load(&dir);
        assert_eq!((k.draft("a"), k.draft("b"), k.zoom(), k.last()), ("写了一半，又加了点", "", 1.2, Some((900.0, 600.0))));
        assert_eq!(k.files("a"), [half.clone()]);
        // 传着的不用每块都存；草稿里没有的说一声
        assert!(k.sent(&Attachment { sent: 5, ..half.clone() }) && !k.sent(&Attachment::there("/不相干".into())));
        assert_eq!((k.files("a")[0].sent, Kept::load(&dir).files("a")[0].sent), (5, 0));
        assert!(k.sent(&Attachment { path: Some("/那台/录像.mp4".into()), ..half }) && Kept::load(&dir).files("a") == k.files("a"));
        k.add("a", "没发成的", vec!["/那台/图.png".into()]);
        assert_eq!(k.draft("a"), "没发成的\n\n写了一半，又加了点");
        assert_eq!(k.files("a").iter().map(|f| f.path.as_deref()).collect::<Vec<_>>(), [Some("/那台/图.png"), Some("/那台/录像.mp4")]);
        for i in 0..MOST {
            k.put(&i.to_string(), "x");
            k.hold(&i.to_string(), &[Attachment::there("x".into())]);
        }
        assert_eq!((k.draft("a"), k.data.drafts.len()), ("", MOST), "旧的先丢");
        assert_eq!((k.files("a").len(), k.data.files.len()), (0, MOST));
        // 跨着两块的：头一块上露一点，第二块（放大一倍半）上多
        let (one, two) = ([0.0, 0.0, 1920.0, 1080.0], [1920.0, 0.0, 2560.0, 1440.0]);
        assert_eq!((grip([1796.0, 72.0, 1440.0, 900.0], 1.0, one), grip([1796.0, 72.0, 1440.0, 900.0], 1.5, two)), (124.0, 2036.0));
        assert_eq!(grip([240.0, 1050.0, 1440.0, 900.0], 1.0, one), 0.0, "标题行在屏幕底下，抓不住");
        assert!(grip([-1400.0, 40.0, 1440.0, 900.0], 1.0, one) < 160.0);
        // 比例改大了：1180×760 的窗口在 1080p 放大一倍半的屏幕上放不下；放得下的只挪
        assert_eq!(inside([700, 250, 2470, 1390], [0, 0, 1920, 1032]), [150, 0, 1920, 1032]);
        assert_eq!(inside([-300, 100, 500, 700], [0, 0, 1920, 1032]), [0, 100, 800, 700]);
        assert_eq!(inside([2000, 100, 2800, 700], [1920, 0, 4480, 1392]), [2000, 100, 2800, 700], "在里面的不动");
        // 坏了、过分的不认
        k.data.zoom = Some(9.0);
        assert_eq!(k.zoom(), 1.0);
        std::fs::write(dir.join("state.json"), "{坏").unwrap();
        assert_eq!(Kept::load(&dir).last(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
