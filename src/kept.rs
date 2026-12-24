//! 关了再开还在的：每段会话没发出去的话、窗口多大在哪、界面放大了多少。都在这台的 state.json 里。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, Position};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

use crate::State;
use crate::brain::Attachment;
use crate::roster::Look;

/// 最多记几段会话的草稿（旧的先丢）
const MOST: usize = 100;
/// 能放大、缩小到的几档
const ZOOMS: [f32; 7] = [0.85, 0.9, 1.0, 1.1, 1.2, 1.35, 1.5];
/// 窗口最小多大（没放大时）
pub const LEAST: (f64, f64) = (760.0, 480.0);
/// 只有一段会话的窗口最小多大
const ALONE: (f64, f64) = (480.0, 400.0);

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
    /// 对话里连思考也显示，几步都做完了才收成一行（设置 › 通用 › 对话内容 › 完整）
    full: bool,
    /// 智能体那张卡片上回怎么看的
    agents: Look,
    /// 会话列表按日子分组（平时按目录）、收着的组
    by_time: bool,
    shut_groups: BTreeSet<String>,
    /// 会话列表收着
    folded: bool,
    /// 下面的子会话收着的会话
    shut: BTreeSet<String>,
    /// 右边那列卡片占窗口的几成（拖过才有）
    cards: Option<f32>,
    /// 看文件时左边列着单子、它多宽（拖过才有）
    file_side: bool,
    file_side_wide: Option<f32>,
    /// 改过的快捷键（keys.rs）
    keys: BTreeMap<String, String>,
    /// 别的工具里有新东西时怎么办（bring.rs）：空的是提一句，auto 直接导入，off 不管；提过的不再提
    news: String,
    offered: BTreeSet<String>,
}

/// 收着的展开、展开的收着
fn turn(shut: &mut BTreeSet<String>, key: &str) {
    if !shut.remove(key) {
        shut.insert(key.into());
    }
}

#[derive(Default)]
pub struct Kept {
    file: PathBuf,
    data: Data,
    saved: Data,
    /// 草稿带着的附件，只留到关窗口（传上去的过一阵会清掉）
    files: HashMap<String, Vec<Attachment>>,
    /// 这次开着看过别的工具的那几台（几个窗口看一次就够）
    pub looked: BTreeSet<String>,
}

impl Kept {
    pub fn load(dir: &Path) -> Kept {
        let file = dir.join("state.json");
        let data: Data = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Kept { file, saved: data.clone(), data, ..Kept::default() }
    }

    fn put(&mut self, key: &str, text: &str) {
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

    /// 还给这段的话接在草稿前面
    pub fn add(&mut self, key: &str, text: &str) {
        let had = self.draft(key);
        let all = if had.is_empty() { text.to_string() } else { format!("{text}\n\n{had}") };
        self.put(key, &all);
        self.save();
    }

    fn draft(&self, key: &str) -> &str {
        self.data.drafts.iter().find(|d| d.0 == key).map_or("", |d| &d.1)
    }

    pub fn tray(&self) -> bool {
        !self.data.no_tray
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

    /// 上次多大
    pub fn size(&self) -> Option<(f64, f64)> {
        self.data.window.map(|w| (w[2], w[3])).filter(|s| s.0 >= LEAST.0 && s.1 >= LEAST.1)
    }

    /// 放回上次的地方；那块屏幕不在了就由系统放
    pub fn place(&self, attrs: WindowAttributes, el: &ActiveEventLoop) -> WindowAttributes {
        let attrs = attrs.with_maximized(self.data.maximized);
        let Some([x, y, ..]) = self.data.window else { return attrs };
        let on = el.available_monitors().any(|m| {
            // macOS 的坐标按点算，别的按像素
            let s = if cfg!(target_os = "macos") { m.scale_factor() } else { 1.0 };
            let (mx, my) = (m.position().x as f64 / s, m.position().y as f64 / s);
            let (mw, mh) = (m.size().width as f64 / s, m.size().height as f64 / s);
            (mx..mx + mw - 100.0).contains(&(x + 60.0)) && (my..my + mh - 60.0).contains(&(y + 20.0))
        });
        if on { attrs.with_position(if cfg!(target_os = "macos") { Position::from(LogicalPosition::new(x, y)) } else { PhysicalPosition::new(x, y).into() }) } else { attrs }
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
        let size: LogicalSize<f64> = w.inner_size().to_logical(s);
        // Wayland 不说窗口在哪
        let at = w.outer_position().map(|p| if cfg!(target_os = "macos") { (p.x as f64 / s, p.y as f64 / s) } else { (p.x as f64, p.y as f64) });
        let (x, y) = at.unwrap_or(self.data.window.map_or((-1e6, -1e6), |w| (w[0], w[1])));
        self.data.window = Some([x, y, size.width, size.height]);
    }

    fn save(&mut self) {
        if self.data == self.saved {
            return;
        }
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(self.file.parent().unwrap())?;
            let part = self.file.with_extension("part");
            std::fs::write(&part, serde_json::to_vec_pretty(&self.data)?)?;
            std::fs::rename(&part, &self.file)
        };
        match write() {
            Ok(()) => self.saved = self.data.clone(),
            Err(e) => eprintln!("记不下草稿和窗口：{e}"),
        }
    }
}

impl State {
    /// 输入框里的字算谁的
    fn draft_key(&self) -> String {
        match (self.brain.current(), &self.place) {
            (Some(id), _) if !self.brain.blank() => id.to_string(),
            (_, Some(p)) => format!("{}:{}", p.host.as_deref().unwrap_or(""), p.dir),
            _ => String::new(),
        }
    }

    /// 要换到别的会话：没发出去的话和附件留在这段
    pub fn park(&mut self) {
        self.cancel_edit();
        let (key, text) = (self.draft_key(), self.composer.take());
        self.kept.borrow_mut().put(&key, &text);
        let mut files = std::mem::take(&mut self.brain.files);
        files.retain(|f| f.path.is_some()); // 没传完的接不上
        self.kept.borrow_mut().files.insert(key, files);
    }

    /// 换过来了：上次写了一半的放回去
    pub fn unpark(&mut self) {
        let key = self.draft_key();
        let text = self.kept.borrow().draft(&key).to_string();
        if !text.is_empty() {
            self.composer.set(&text);
        }
        self.brain.files = self.kept.borrow_mut().files.remove(&key).unwrap_or_default();
    }

    /// 写着的和记着的不一样：过两秒存一次，程序崩了、断电了也只丢最后一点
    pub fn keep_soon(&mut self) {
        let text = self.editing.as_ref().map_or(self.composer.text.as_str(), |e| &e.1);
        let text = if text.trim().is_empty() { "" } else { text };
        if self.kept.borrow().draft(&self.draft_key()) == text {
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
        // 正在改以前的一句：草稿是改之前的那些字
        let text = self.editing.as_ref().map_or(&self.composer.text, |e| &e.1).clone();
        let key = self.draft_key();
        self.kept.borrow_mut().put(&key, &text);
        if whole {
            self.kept.borrow_mut().see(&self.window);
        }
        self.kept.borrow_mut().save();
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
        self.window.set_min_inner_size(Some(LogicalSize::new(least.0 * z, least.1 * z)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        k.save();
        let mut k = Kept::load(&dir);
        assert_eq!((k.draft("a"), k.draft("b"), k.zoom(), k.size()), ("写了一半，又加了点", "", 1.2, Some((900.0, 600.0))));
        for i in 0..MOST {
            k.put(&i.to_string(), "x");
        }
        assert_eq!((k.draft("a"), k.data.drafts.len()), ("", MOST), "旧的先丢");
        // 坏了、过分的不认
        k.data.zoom = Some(9.0);
        assert_eq!(k.zoom(), 1.0);
        std::fs::write(dir.join("state.json"), "{坏").unwrap();
        assert_eq!(Kept::load(&dir).size(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
