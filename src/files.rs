//! 「文件」页下半边：会话的工作目录，点目录展开、点文件看。都是大脑那台上的，一层一层现要；
//! 智能体做完一步、一轮做完就重新看一遍，新建、删掉的跟着变。上半边（这段会话改了什么）在 pages.rs。

use std::collections::BTreeSet;

use serde_json::Value;

use crate::gfx::{Quad, rgba};
use crate::pages::{Kind, Page};
use crate::{Hit, State, brain, look};

pub const PART: f32 = 40.0;
const ROW: f32 = 28.0;
const INDENT: f32 = 18.0;

/// 目录里的一项
#[derive(Clone)]
pub struct Item {
    name: String,
    dir: bool,
    size: u64,
}

/// 一层：里面有什么、没列完的还有几个；打不开的是原因
pub type Level = Result<(Vec<Item>, u64), String>;

pub fn level(r: &Value) -> Level {
    let item = |v: &Value| Item { name: v["name"].as_str().unwrap_or("").into(), dir: v["dir"] == true, size: v["size"].as_u64().unwrap_or(0) };
    Ok((r["items"].as_array().into_iter().flatten().map(item).collect(), r["more"].as_u64().unwrap_or(0)))
}

#[derive(Default)]
pub struct Tree {
    /// 展开着的目录（全路径）
    open: BTreeSet<String>,
    /// 点开头的也列
    hidden: bool,
    /// 画着的每一行
    rows: Vec<Row>,
}

#[derive(Clone)]
struct Row {
    depth: usize,
    path: String,
    /// 没有的是一句说明（path 是空的）
    item: Item,
}

pub fn bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.0} KB", n as f64 / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        _ => format!("{:.1} GB", n as f64 / 1_073_741_824.0),
    }
}

/// 目录下面的一项：照那台机器的写法接
fn join(dir: &str, name: &str) -> String {
    let slash = if dir.contains('\\') { '\\' } else { '/' };
    format!("{}{slash}{name}", dir.trim_end_matches(['/', '\\']))
}

impl Tree {
    /// 从 dir 往下排，展开着的接着排；还没有的那几层记进 want
    fn lay(&mut self, dir: &str, depth: usize, brain: &brain::Brain, want: &mut Vec<String>) {
        want.push(dir.to_string());
        let mut note = |text: String| self.rows.push(Row { depth, path: String::new(), item: Item { name: text, dir: false, size: 0 } });
        match brain.levels.get(dir) {
            None => note("正在读…".into()),
            Some(Err(why)) => note(why.clone()),
            Some(Ok((items, more))) => {
                let (mut any, hidden) = (false, self.hidden);
                for item in items.iter().filter(|i| hidden || !i.name.starts_with('.')) {
                    any = true;
                    let path = join(dir, &item.name);
                    let open = item.dir && self.open.contains(&path);
                    self.rows.push(Row { depth, path: path.clone(), item: item.clone() });
                    if open {
                        self.lay(&path, depth + 1, brain, want);
                    }
                }
                let text = match () {
                    _ if *more > 0 => format!("还有 {more} 个没列"),
                    _ if any => return,
                    _ if items.is_empty() => "空的".into(),
                    _ => "只有藏着的".into(),
                };
                self.rows.push(Row { depth, path: String::new(), item: Item { name: text, dir: false, size: 0 } });
            }
        }
    }
}

impl State {
    fn tree(&mut self) -> Option<&mut Tree> {
        match self.page.as_mut().map(|p| &mut p.kind) {
            Some(Kind::Changes { tree, .. }) => Some(tree),
            _ => None,
        }
    }

    pub fn open_files(&mut self) {
        self.brain.stale = true;
        self.page = Some(Page::new(Kind::Changes { open: None, rows: Vec::new(), texts: Default::default(), copy: false, note: String::new(), laid: Default::default(), tree: Tree::default() }));
    }

    /// 排好每一行（顺手去要还没有的），返回一共多高
    pub fn lay_files(&mut self) -> f32 {
        let root = self.brain.root();
        let mut tree = std::mem::take(match self.tree() {
            Some(tree) => tree,
            None => return 0.0,
        });
        let mut want = Vec::new();
        tree.rows.clear();
        tree.lay(&root, 0, &self.brain, &mut want);
        let height = PART + tree.rows.len() as f32 * ROW;
        *self.tree().unwrap() = tree;
        self.brain.look_levels(want);
        height
    }

    pub fn press_files(&mut self, hit: Hit) -> bool {
        let row = |tree: &Tree, i: usize| tree.rows.get(i).filter(|row| !row.path.is_empty()).cloned();
        let Some(tree) = self.tree() else { return false };
        match hit {
            Hit::Hidden => tree.hidden = !tree.hidden,
            Hit::Leaf(i) => match row(tree, i) {
                Some(r) if r.item.dir => {
                    if !tree.open.remove(&r.path) {
                        tree.open.insert(r.path.clone());
                        // 上次看过的先画着，再看一遍
                        self.brain.look_levels(vec![r.path]);
                    }
                }
                Some(r) => self.view_file(&r.path),
                None => {}
            },
            Hit::Quote(i) => {
                if let Some(r) = row(tree, i) {
                    self.quote_path(&r.path);
                }
            }
            _ => return false,
        }
        true
    }

    /// 把这个路径写进输入框
    pub fn quote_path(&mut self, path: &str) {
        let path = self.brain.short(path).to_string();
        self.page = None;
        self.composer.insert(&if path.contains(char::is_whitespace) { format!("\"{path}\" ") } else { format!("{path} ") });
        self.relayout_composer();
    }

    /// 目录里第几行是哪个、是不是目录
    pub fn leaf_path(&mut self, i: usize) -> Option<(String, bool)> {
        self.tree()?.rows.get(i).map(|r| (r.path.clone(), r.item.dir)).filter(|r| !r.0.is_empty())
    }

    pub fn draw_files(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(tree) = self.tree() else { return };
        let (rows, hidden) = (std::mem::take(&mut tree.rows), tree.hidden);
        let open: Vec<bool> = rows.iter().map(|r| tree.open.contains(&r.path)).collect();
        let changes = self.brain.changes.clone();
        self.words("目录", 13.0, true, x, y + 12.0, w, clip, look::SOFT);
        let label = if hidden { "不列藏着的" } else { "藏着的也列" };
        self.buttons(x + w, y + 5.0, &[(label, look::FILL2, Hit::Hidden)], clip, quads);
        y += PART;
        for (i, row) in rows.iter().enumerate() {
            let ry = y + i as f32 * ROW;
            if ry + ROW <= clip[1] || ry >= clip[3] {
                continue;
            }
            let left = x + row.depth as f32 * INDENT;
            if row.path.is_empty() {
                self.words(&row.item.name, 12.5, false, left + 18.0, ry + 5.0, x + w - left - 18.0, clip, look::FAINT);
                continue;
            }
            let r = [x - 10.0, ry, w + 20.0, ROW - 1.0];
            let over = self.over(r) && self.mouse.1 > clip[1];
            if over {
                quads.push(Quad::fill(r, look::FILL1, 6.0, clip));
            }
            self.hit_in(r, clip, Hit::Leaf(i));
            let mut right = x + w;
            if over {
                right = self.buttons(right, ry, &[("写进话里", look::FILL3, Hit::Quote(i))], clip, quads);
            } else if !row.item.dir {
                self.text_right(&bytes(row.item.size), right, ry + 5.0, clip, look::FAINT);
                right -= 80.0;
            }
            if row.item.dir {
                self.words(if open[i] { "▾" } else { "▸" }, 15.0, false, left, ry + 3.0, 16.0, clip, look::DIM);
            }
            let faint = row.item.name.starts_with('.');
            let mut lx = left + 18.0;
            lx += self.words(&row.item.name, 13.5, false, lx, ry + 4.5, right - lx - 90.0, clip, if faint { look::DIM } else { look::INK }) + 10.0;
            // 这段会话动过的：文件写增删几行，目录点一个点
            if let Some(c) = changes.iter().find(|c| c.path == row.path) {
                for (text, color) in [(format!("+{}", c.added), look::GREEN), (format!("−{}", c.removed), look::RED)] {
                    lx += self.words(&text, 12.0, false, lx, ry + 6.0, 60.0, clip, color) + 6.0;
                }
            } else if row.item.dir && changes.iter().any(|c| c.path.strip_prefix(&row.path).is_some_and(|rest| rest.starts_with(['/', '\\']))) {
                quads.push(Quad::new(lx, ry + 11.0, 6.0, 6.0, rgba(look::AMBER, 1.0), 3.0, clip));
            }
        }
        self.tree().unwrap().rows = rows;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_open_levels_and_asks_for_the_rest() {
        let mut b = brain::Brain::new();
        let got = serde_json::json!({ "items": [{ "name": ".git", "dir": true }, { "name": "src", "dir": true }, { "name": "a.txt", "size": 2048 }], "more": 3 });
        b.levels.insert("/w".into(), level(&got));
        b.levels.insert("/w/src".into(), Err("打不开".into()));
        let mut tree = Tree { open: ["/w/src".to_string(), "/w/别处".into()].into(), ..Tree::default() };
        let mut want = Vec::new();
        tree.lay("/w", 0, &b, &mut want);
        let rows: Vec<String> = tree.rows.iter().map(|r| format!("{}{}", " ".repeat(r.depth), r.item.name)).collect();
        assert_eq!((rows, want), (vec!["src".to_string(), " 打不开".into(), "a.txt".into(), "还有 3 个没列".into()], vec!["/w".to_string(), "/w/src".into()]));
        assert_eq!((join("C:\\w", "a"), join("/", "a"), bytes(2048), bytes(5 << 20)), ("C:\\w\\a".into(), "/a".into(), "2 KB".into(), "5.0 MB".into()));
    }
}
