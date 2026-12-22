//! 设置 › 扩展 › 密钥 › 查旧对话：以前的对话里明文写着的密钥列出来，挑了的收进密钥库、对话里换成名字。
//! 找和换都是大脑干的（secrets.scan / secrets.sweep），值不过来，只有遮住中间的样子。

use std::collections::HashSet;

use serde_json::Value;

use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::improve::text;
use crate::pages::{Kind, Page};
use crate::{Hit, State, inside, look};

const ONE: f32 = 50.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Open,
    One(usize),
    Go,
}

/// 找到的、打了勾的
#[derive(Default)]
pub struct Sweep {
    found: Vec<Value>,
    on: HashSet<usize>,
}

impl Sweep {
    /// 拿得准的先勾上
    fn new(found: &Value) -> Sweep {
        let found: Vec<Value> = found["found"].as_array().cloned().unwrap_or_default();
        let on = found.iter().enumerate().filter(|(_, one)| one["sure"] == true).map(|(i, _)| i).collect();
        Sweep { found, on }
    }

    fn ids(&self) -> Vec<&str> {
        self.found.iter().enumerate().filter(|(i, _)| self.on.contains(i)).map(|(_, one)| text(one, "id")).collect()
    }
}

/// 名字后面的、第二行
fn told(one: &Value) -> (&'static str, String) {
    let tag = match () {
        _ if one["known"] == true => "密钥库里有",
        _ if one["sure"] == true => "",
        _ => "拿不准",
    };
    let talks = one["talks"].as_u64().unwrap_or(1);
    let place = match (talks, text(one, "title")) {
        (1, "") => "1 段对话里".to_string(),
        (1, title) => format!("「{title}」里"),
        (n, "") => format!("{n} 段对话里"),
        (n, title) => format!("「{title}」等 {n} 段对话里"),
    };
    (tag, format!("{place}：{}", text(one, "around")))
}

/// 做完说什么；没成的
fn done(v: &Value) -> (String, String) {
    let n = |key: &str| v[key].as_u64().unwrap_or(0);
    let mut said = match (n("secrets"), n("talks")) {
        (0, 0) => String::new(),
        (0, talks) => format!("{talks} 段对话里换成了名字"),
        (new, 0) => format!("收了 {new} 个密钥"),
        (new, talks) => format!("收了 {new} 个密钥，{talks} 段对话里换成了名字"),
    };
    let mut left: Vec<String> = Vec::new();
    if n("busy") > 0 {
        left.push(format!("{} 段对话正在用，没动，过会儿再来一次", n("busy")));
    }
    left.extend(v["failed"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string));
    if said.is_empty() && left.is_empty() {
        said = "对话里已经没有了".into();
    }
    (said, left.join("；"))
}

impl State {
    fn look_sweep(&mut self) {
        self.sheet(Page::new(Kind::Sweep(None)));
        self.brain.look_sweep();
    }

    pub fn press_sweep(&mut self, hit: Hit) -> bool {
        let Hit::Sweep(what) = hit else { return false };
        if what == Do::Open {
            self.look_sweep();
            return true;
        }
        let Some(Kind::Sweep(Some(s))) = self.page.as_mut().map(|p| &mut p.kind) else { return true };
        match what {
            Do::One(i) if !s.on.remove(&i) => _ = s.on.insert(i),
            Do::Go if !self.brain.waiting => {
                let ids = serde_json::json!(s.ids());
                self.brain.sweep(ids);
            }
            _ => {}
        }
        true
    }

    pub fn follow_sweep(&mut self) {
        let looking = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Sweep(_)));
        if let (Some(v), true) = (self.brain.found.take(), looking) {
            self.page.as_mut().unwrap().kind = Kind::Sweep(Some(Sweep::new(&v)));
        }
        let Some(v) = self.brain.swept.take() else { return };
        let (said, left) = done(&v);
        if !said.is_empty() {
            self.say(said);
        }
        // 打开着的那段里可能换了
        if v["talks"].as_u64().unwrap_or(0) > 0 {
            if let Some(id) = self.brain.current().map(str::to_string).filter(|id| !self.brain.busy(id)) {
                self.brain.open(&id);
            }
        }
        if looking && left.is_empty() {
            self.back_to_list();
        } else if looking {
            self.look_sweep();
            self.brain.page_error = left;
        }
    }

    pub fn draw_sweep(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let note = "收进密钥库，对话里换成名字；智能体用到时照样换得回去。「拿不准」的可能只是测试用的假密码，看看再勾";
        let (x, w, y) = self.draw_head(area, 640.0, "旧对话里的密钥", note, quads);
        let bottom = area[1] + area[3] - 84.0;
        // 借出来画，画完放回去
        let Some(Kind::Sweep(found)) = self.page.as_mut().map(|p| &mut p.kind) else { return };
        let Some(s) = found.take() else {
            if self.brain.page_error.is_empty() {
                self.words("正在翻所有对话…很多的话要等十几秒", 13.0, false, x, y, w, NO_CLIP, look::FAINT);
            }
            self.draw_page_error(x, y, w);
            return;
        };
        if s.found.is_empty() {
            self.words("没有：所有目录的对话、子智能体的记录里都没看到明文写着的密钥", 13.0, false, x, y, w, NO_CLIP, look::FAINT);
        }
        let clip = [area[0], y, area[0] + area[2], bottom];
        let top = y - self.scrolled(y, bottom, s.found.len() as f32 * ONE);
        for (i, one) in s.found.iter().enumerate() {
            let y = top + i as f32 * ONE;
            if y + ONE < clip[1] || y > bottom {
                continue;
            }
            let r = [x, y + 1.0, w, ONE - 2.0];
            if inside(r, self.mouse.0, self.mouse.1) {
                quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL2, 1.0), 6.0, clip));
            }
            self.hit_in(r, clip, Hit::Sweep(Do::One(i)));
            let on = s.on.contains(&i);
            self.tick(x + 10.0, y + 16.0, true, on, clip, quads);
            let (tag, about) = told(one);
            let name = self.words(text(one, "name"), 13.5, false, x + 42.0, y + 6.0, w - 260.0, clip, if on { look::INK } else { look::DIM });
            let color = if tag == "拿不准" { look::AMBER } else { look::DIM };
            self.words(tag, 11.5, false, x + 52.0 + name, y + 8.0, 100.0, clip, color);
            self.text_right(text(one, "shown"), x + w - 10.0, y + 7.0, clip, look::DIM);
            self.words(&about, 11.5, false, x + 42.0, y + 27.0, w - 54.0, clip, look::FAINT);
        }
        let n = s.on.len();
        if let Some(Kind::Sweep(found)) = self.page.as_mut().map(|p| &mut p.kind) {
            *found = Some(s);
        }
        quads.push(Quad::new(x, bottom + 6.0, w, 1.0, rgba(look::FILL3, 1.0), 0.0, NO_CLIP));
        if n == 0 {
            self.button(x, bottom + 18.0, "好", look::TINT, look::INK, Hit::BackToList, quads);
        } else {
            let label = if self.brain.waiting { "正在换…".to_string() } else { format!("收起来 {n} 个") };
            let r = self.button(x, bottom + 18.0, &label, look::TINT, look::INK, Hit::Sweep(Do::Go), quads);
            self.button(x + r[2] + 8.0, bottom + 18.0, "取消", look::FILL2, look::SOFT, Hit::BackToList, quads);
        }
        self.draw_page_error(x, bottom + 56.0, w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_the_sure_ones() {
        let one = |id: &str, sure: bool, known: bool, talks: u64, title: &str| json!({ "id": id, "name": "K", "around": "用 a••b", "sure": sure, "known": known, "talks": talks, "title": title });
        let s = Sweep::new(&json!({ "found": [one("1", true, false, 1, "改首页"), one("2", true, true, 3, "改首页"), one("3", false, false, 2, "")] }));
        assert_eq!(s.ids(), ["1", "2"]);
        assert_eq!(told(&s.found[0]), ("", "「改首页」里：用 a••b".into()));
        assert_eq!(told(&s.found[1]), ("密钥库里有", "「改首页」等 3 段对话里：用 a••b".into()));
        assert_eq!(told(&s.found[2]), ("拿不准", "2 段对话里：用 a••b".into()));
    }

    #[test]
    fn says_what_happened() {
        let of = |secrets: u64, talks: u64, busy: u64, failed: &[&str]| done(&json!({ "secrets": secrets, "talks": talks, "busy": busy, "failed": failed }));
        assert_eq!(of(2, 3, 0, &[]), ("收了 2 个密钥，3 段对话里换成了名字".into(), "".into()));
        assert_eq!(of(0, 1, 0, &[]), ("1 段对话里换成了名字".into(), "".into()));
        assert_eq!(of(0, 0, 0, &[]), ("对话里已经没有了".into(), "".into()));
        assert_eq!(of(1, 0, 1, &["写不了"]), ("收了 1 个密钥".into(), "1 段对话正在用，没动，过会儿再来一次；写不了".into()));
    }
}
