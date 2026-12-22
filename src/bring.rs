//! 设置 › 通用 › 从别的工具导入：Claude Code、Codex、Xcode、Hermes 里的记忆、MCP 服务、技能，按哪来的、哪一类、哪个项目分成几组，
//! 默认全选，能展开一条条挑。找和拷都在大脑那台（`import.list` / `import.take`）。

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::{Hit, State, inside, look};

const GROUP: f32 = 44.0;
const ONE: f32 = 42.0;

/// 找到的：各组、不要的那几条、展开着的那几组
#[derive(Default)]
pub struct Bring {
    groups: Vec<Group>,
    off: HashSet<String>,
    open: HashSet<usize>,
}

struct Group {
    title: String,
    count: String,
    /// id、第一行、第二行
    items: Vec<(String, String, String)>,
}

/// 按先后分组
fn groups(found: &Value) -> Vec<Group> {
    let mut all: Vec<((String, String, String), Group)> = Vec::new();
    for v in found["items"].as_array().into_iter().flatten() {
        let s = |key: &str| v[key].as_str().unwrap_or("").to_string();
        let (from, kind, project) = (s("from"), s("kind"), s("project"));
        let flat = s("text").split_whitespace().collect::<Vec<_>>().join(" ");
        let end = |path: &str| path.rsplit(['/', '\\']).next().unwrap_or("").to_string();
        let one = if kind == "memory" { (s("id"), flat, end(&s("file"))) } else { (s("id"), s("name"), flat) };
        let key = (from, kind, project);
        let at = all.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
            let what = match key.1.as_str() {
                "memory" => "记忆",
                "mcp" => " MCP 服务",
                _ => "技能",
            };
            let of = if key.2.is_empty() { String::new() } else { format!(" · 只在 {}", end(&key.2)) };
            let title = format!("{} 的{what}{of}", key.0);
            all.push((key, Group { title, count: String::new(), items: Vec::new() }));
            all.len() - 1
        });
        all[at].1.items.push(one);
    }
    all.into_iter().map(|((_, kind, _), g)| Group { count: format!("{} {}", g.items.len(), if kind == "memory" { "条" } else { "个" }), ..g }).collect()
}

/// 拷完说一句；没成的另外写
fn done(v: &Value) -> (String, String) {
    let n = |key: &str| v[key].as_u64().unwrap_or(0);
    let all = [("memory", "条记忆"), ("mcp", "个 MCP 服务"), ("skill", "个技能")];
    let all: Vec<String> = all.iter().filter(|(key, _)| n(key) > 0).map(|(key, what)| format!("{} {what}", n(key))).collect();
    let failed = v["failed"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("；");
    (if all.is_empty() { "没有导入新的".into() } else { format!("导入了 {}", all.join("、")) }, failed)
}

impl Bring {
    fn ids(&self) -> Vec<&str> {
        self.groups.iter().flat_map(|g| &g.items).map(|i| i.0.as_str()).filter(|id| !self.off.contains(*id)).collect()
    }

    /// 勾上几条
    fn on(&self, g: &Group) -> usize {
        g.items.iter().filter(|i| !self.off.contains(&i.0)).count()
    }

    fn turn(&mut self, ids: Vec<String>, on: bool) {
        for id in ids {
            if on { self.off.remove(&id) } else { self.off.insert(id) };
        }
    }
}

impl State {
    pub fn follow_bring(&mut self) {
        let news = (self.brain.bring.take(), self.brain.brought.take());
        let looking = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Bring(_)));
        if let (Some(v), true) = (news.0, looking) {
            self.page.as_mut().unwrap().kind = Kind::Bring(Some(Bring { groups: groups(&v), ..Bring::default() }));
        }
        if let Some(v) = news.1 {
            let (said, failed) = done(&v);
            self.say(said);
            if looking && failed.is_empty() {
                self.back_to_list();
            } else if looking {
                // 没成的还在单子里
                self.look_bring();
                self.brain.page_error = failed;
            }
        }
    }

    fn look_bring(&mut self) {
        self.sheet(Page::new(Kind::Bring(None)));
        self.brain.look_bring();
    }

    pub fn press_bring(&mut self, hit: Hit) -> bool {
        if hit == Hit::Bring {
            self.look_bring();
            return true;
        }
        let Some(Kind::Bring(Some(b))) = self.page.as_mut().map(|p| &mut p.kind) else { return false };
        match hit {
            Hit::BringGroup(i) => {
                if let Some(g) = b.groups.get(i) {
                    let on = b.on(g) == 0;
                    b.turn(g.items.iter().map(|i| i.0.clone()).collect(), on);
                }
            }
            Hit::BringOpen(i) => {
                if !b.open.remove(&i) {
                    b.open.insert(i);
                }
            }
            Hit::BringOne(i, k) => {
                if let Some(id) = b.groups.get(i).and_then(|g| g.items.get(k)).map(|i| i.0.clone()) {
                    let on = b.off.contains(&id);
                    b.turn(vec![id], on);
                }
            }
            Hit::BringTake if !self.brain.waiting => {
                let ids = json!(b.ids());
                self.brain.take_bring(ids);
            }
            Hit::BringTake => {}
            _ => return false,
        }
        true
    }

    /// 打勾的框：全勾、勾了几条、没勾
    fn tick(&mut self, x: f32, y: f32, all: bool, some: bool, clip: [f32; 4], quads: &mut Vec<Quad>) {
        quads.push(Quad::new(x, y, 18.0, 18.0, rgba(if some { look::TINT } else { look::FILL3 }, 1.0), 5.0, clip));
        if some {
            self.words(if all { "✓" } else { "–" }, 13.0, true, x + if all { 3.5 } else { 5.0 }, y + 1.0, 18.0, clip, look::INK);
        }
    }

    pub fn draw_bring(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "从别的工具导入", "拷一份过来，原来的不动；这里已经有的不列。Claude Code 的技能和命令本来就能用，不用导入", quads);
        let bottom = area[1] + area[3] - 84.0;
        // 借出来画，画完放回去
        let Some(p) = self.page.as_mut() else { return };
        let Kind::Bring(found) = &mut p.kind else { return };
        let Some(b) = found.take() else {
            if self.brain.page_error.is_empty() {
                self.words("正在找…", 13.0, false, x, y, w, NO_CLIP, look::FAINT);
            }
            self.draw_page_error(x, y, w);
            return;
        };
        if b.groups.is_empty() {
            self.words("没有新的：Claude Code、Codex、Xcode、Hermes 里有的这里都有了，或者那台没装它们", 13.0, false, x, y, w, NO_CLIP, look::FAINT);
        }
        let clip = [area[0], y, area[0] + area[2], bottom];
        let total: f32 = b.groups.iter().enumerate().map(|(i, g)| GROUP + 6.0 + if b.open.contains(&i) { g.items.len() as f32 * ONE } else { 0.0 }).sum();
        let mut ly = y - self.scrolled(y, bottom, total);
        for (i, g) in b.groups.iter().enumerate() {
            let (on, open) = (b.on(g), b.open.contains(&i));
            if ly + GROUP > y && ly < bottom {
                let r = [x, ly, w, GROUP];
                quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(if inside(r, self.mouse.0, self.mouse.1) { look::FILL2 } else { look::FILL1 }, 1.0), 10.0, clip));
                self.hit_in(r, clip, Hit::BringGroup(i));
                self.tick(x + 14.0, ly + 13.0, on == g.items.len(), on > 0, clip, quads);
                let left = self.buttons(x + w - 10.0, ly + 8.0, &[(if open { "收起" } else { "展开" }, look::FILL3, Hit::BringOpen(i))], clip, quads);
                let count = if on == 0 || on == g.items.len() { g.count.clone() } else { format!("{on} / {}", g.count) };
                self.text_right(&count, left - 12.0, ly + 14.0, clip, look::DIM);
                self.words(&g.title, 14.0, false, x + 44.0, ly + 12.0, left - x - 130.0, clip, look::INK);
            }
            ly += GROUP;
            if open {
                for (k, (id, name, note)) in g.items.iter().enumerate() {
                    if ly + ONE > y && ly < bottom {
                        let r = [x + 4.0, ly + 1.0, w - 8.0, ONE - 2.0];
                        if inside(r, self.mouse.0, self.mouse.1) {
                            quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL2, 1.0), 6.0, clip));
                        }
                        self.hit_in(r, clip, Hit::BringOne(i, k));
                        let on = !b.off.contains(id);
                        self.tick(x + 44.0, ly + 12.0, true, on, clip, quads);
                        self.words(name, 13.0, false, x + 74.0, ly + 3.0, w - 90.0, clip, if on { look::INK } else { look::DIM });
                        self.words(note, 11.5, false, x + 74.0, ly + 22.0, w - 90.0, clip, look::FAINT);
                    }
                    ly += ONE;
                }
            }
            ly += 6.0;
        }
        let n = b.ids().len();
        if let Some(Kind::Bring(found)) = self.page.as_mut().map(|p| &mut p.kind) {
            *found = Some(b);
        }
        quads.push(Quad::new(x, bottom + 6.0, w, 1.0, rgba(look::FILL3, 1.0), 0.0, NO_CLIP));
        if n == 0 {
            self.button(x, bottom + 18.0, "好", look::TINT, look::INK, Hit::BackToList, quads);
        } else {
            let label = if self.brain.waiting { "正在导入…".into() } else { format!("导入 {n} 项") };
            let r = self.button(x, bottom + 18.0, &label, look::TINT, look::INK, Hit::BringTake, quads);
            self.button(x + r[2] + 8.0, bottom + 18.0, "取消", look::FILL2, look::SOFT, Hit::BackToList, quads);
        }
        self.draw_page_error(x, bottom + 56.0, w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_and_picks() {
        let one = |id: &str, from: &str, kind: &str, name: &str, project: &str| json!({ "id": id, "from": from, "kind": kind, "name": name, "text": "一\n二", "project": project, "file": "/a/b.md" });
        let found = json!({ "items": [one("1", "Claude Code", "memory", "", ""), one("2", "Claude Code", "memory", "", "/w/站点"), one("3", "Claude Code", "memory", "", ""),
            one("4", "Codex", "mcp", "docs", "")] });
        let mut b = Bring { groups: groups(&found), ..Bring::default() };
        let titles: Vec<_> = b.groups.iter().map(|g| (g.title.as_str(), g.count.as_str())).collect();
        assert_eq!(titles, [("Claude Code 的记忆", "2 条"), ("Claude Code 的记忆 · 只在 站点", "1 条"), ("Codex 的 MCP 服务", "1 个")]);
        assert_eq!((b.groups[0].items[0].1.as_str(), b.groups[0].items[0].2.as_str(), b.groups[2].items[0].1.as_str()), ("一 二", "b.md", "docs"));
        b.turn(vec!["3".into(), "4".into()], false);
        assert_eq!((b.ids(), b.on(&b.groups[0])), (vec!["1", "2"], 1));
        b.turn(vec!["3".into()], true);
        assert_eq!(b.ids().len(), 3);
        assert_eq!(done(&json!({ "memory": 12, "mcp": 0, "skill": 1, "failed": ["x：太大"] })), ("导入了 12 条记忆、1 个技能".into(), "x：太大".into()));
    }
}
