//! 把一段会话带到别的机器、别的目录接着聊：会话列表上点「带走」，选好地方，先看要带什么，再带过去；带完能直接去那边接着聊。
//! 带是大脑的程序做的：这头的 `edith --give` 接到那头的 `edith --take` 上（和带配置一样，见 bring.rs），东西不经过界面。
//! 选地方就是「打开一个目录」那页（pages.rs），多一段要带的。

use std::sync::mpsc::{Receiver, channel};

use serde_json::{Value, json};

use crate::bring::pipe;
use crate::composer::Composer;
use crate::files::bytes;
use crate::gfx::{NO_CLIP, Quad};
use crate::pages::{Kind, Page};
use crate::places::{Place, ssh_hosts};
use crate::{Hit, Opts, State, UserEvent, edith_command, look};

const ROW: f32 = crate::settings::ROW;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    /// 会话列表里的第几段
    Open(usize),
    Files,
    Newer,
    Back,
    Take,
    /// 去那边接着聊
    Follow,
}

#[derive(Default)]
pub struct Give {
    pub id: String,
    pub title: String,
    to: Place,
    /// 看到的：那边有没有这段、缺哪些文件
    pub found: Option<Value>,
    done: Option<Value>,
    files: bool,
    newer: bool,
    working: Option<Receiver<Result<Value, String>>>,
}

impl Give {
    /// 从要带的那几行退回选地方；在带着的、已经带完的不退
    pub fn back(&mut self) {
        if self.looked() {
            self.found = None;
        }
    }

    pub fn looked(&self) -> bool {
        self.working.is_none() && self.done.is_none() && self.found.is_some()
    }
}

fn count(found: &Value, key: &str) -> u64 {
    found["count"][key].as_u64().unwrap_or(0)
}

/// 会话那行：那边有没有、会怎么样
fn about(found: &Value) -> &'static str {
    match found["state"].as_str().unwrap_or("") {
        "new" => "那边还没有，放一份过去",
        "more" => "那边有前面的，接上后面的",
        "same" => "那边已经一样了",
        "less" => "那边聊得比这边多，那边的不动",
        _ => "两边各自接着聊过，另存成一段，那边原来的也在",
    }
}

/// 项目文件那行；能不能带
fn files(found: &Value) -> (String, bool) {
    let n = count(found, "fresh") + count(found, "older");
    match found["left"].as_str().unwrap_or("") {
        "home" => ("这段会话在家目录里，不整个带".into(), false),
        "big" => ("超过 5 GB 或者 20 万个文件，不带；自己拷过去".into(), false),
        _ if n == 0 => ("没有要带的".into(), false),
        _ => (format!("{n} 个，{}；git 忽略的、.git 不带", bytes(found["count"]["bytes"].as_u64().unwrap_or(0))), true),
    }
}

/// 要的那些文件
fn picked(found: &Value, files: bool, newer: bool) -> Vec<&str> {
    let need = found["need"].as_array().into_iter().flatten();
    let wanted = need.filter(|f| match f["what"].as_str().unwrap_or("") {
        "attached" => true,
        "newer" => files && newer,
        _ => files,
    });
    wanted.filter_map(|f| f["id"].as_str()).collect()
}

/// 带完了说一句
fn said(done: &Value) -> String {
    let talk = match done["state"].as_str().unwrap_or("") {
        "same" | "less" => "",
        "apart" => "会话（另存成一段）",
        _ => "会话",
    };
    let n = done["written"].as_u64().unwrap_or(0);
    let all: Vec<String> = [talk.to_string(), if n > 0 { format!("{n} 个文件") } else { String::new() }].into_iter().filter(|s| !s.is_empty()).collect();
    if all.is_empty() { "那边都有了".into() } else { format!("带过去了：{}", all.join("、")) }
}

impl State {
    fn giving(&mut self) -> Option<&mut Give> {
        match self.page.as_mut().map(|p| &mut p.kind) {
            Some(Kind::Place { give, .. }) => give.as_deref_mut(),
            _ => None,
        }
    }

    pub fn press_give(&mut self, hit: Hit, o: &Opts) -> bool {
        let Hit::Give(what) = hit else { return false };
        if what == Do::Follow {
            return false; // main.rs：要换地方
        }
        self.brain.page_error.clear();
        match what {
            Do::Open(i) => {
                let Some(s) = self.brain.summaries.get(i) else { return true };
                let give = Give { id: s.id.clone(), title: s.title.clone(), ..Give::default() };
                self.close_page();
                let mut p = Page::new(Kind::Place { hosts: ssh_hosts(), folders: None, give: Some(Box::new(give)) });
                p.fields = (0..2).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
                self.page = Some(p);
            }
            Do::Take => self.hand_over(o, true),
            _ => {
                let Some(g) = self.giving().filter(|g| g.working.is_none()) else { return true };
                match what {
                    Do::Files => g.files = !g.files,
                    Do::Newer => g.newer = !g.newer,
                    _ => g.back(),
                }
            }
        }
        true
    }

    /// 选好了地方：看看要带什么
    pub fn give_to(&mut self, to: Place, o: &Opts) {
        self.brain.page_error.clear();
        if self.place.as_ref() == Some(&to) {
            self.brain.page_error = "就是现在这个目录，换一个".into();
            return;
        }
        if let Some(p) = self.page.as_mut() {
            p.fields[0].set(to.host.as_deref().unwrap_or(""));
            p.fields[1].set(&to.dir);
        }
        if let Some(g) = self.giving() {
            g.to = to;
            self.hand_over(o, false);
        }
    }

    /// 这头的 --give 接到那头的 --take 上；take 是假的只看
    fn hand_over(&mut self, o: &Opts, take: bool) {
        let Some(from) = self.place.clone() else { return };
        let proxy = self.proxy.clone();
        let Some(g) = self.giving().filter(|g| g.working.is_none()) else { return };
        let ids = g.found.as_ref().filter(|_| take).map(|f| json!(picked(f, g.files, g.newer)));
        let mut there = vec!["--take", g.to.dir.as_str()];
        there.extend(if !take { Some("--list") } else { (g.files && g.newer).then_some("--over") });
        let here = edith_command(o, &from, &["--give", &from.dir, &g.id, if take { "--pick" } else { "--list" }]);
        let there = edith_command(o, &g.to, &there);
        let (tx, rx) = channel();
        g.working = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(pipe(here, ids, there));
            let _ = proxy.send_event(UserEvent::Wake);
        });
    }

    pub fn follow_give(&mut self) {
        let Some(g) = self.giving() else { return };
        let Some(result) = g.working.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        g.working = None;
        match result {
            Ok(v) if v["count"].is_object() => {
                (g.files, g.newer) = (files(&v).1, false);
                g.found = Some(v);
            }
            Ok(v) => {
                let failed: Vec<&str> = v["failed"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let failed = if failed.is_empty() { String::new() } else { format!("{} 个文件没写成：{}", failed.len(), failed[..failed.len().min(3)].join("；")) };
                let said = said(&v);
                g.done = Some(v);
                self.say(said);
                self.brain.page_error = failed;
            }
            Err(e) => self.brain.page_error = e,
        }
    }

    /// 点了「去那边接着聊」：去哪、打开哪段
    pub fn given_place(&mut self) -> Option<(Place, String)> {
        let g = self.giving()?;
        let id = g.done.as_ref().or(g.found.as_ref())?["id"].as_str()?.to_string();
        Some((g.to.clone(), id))
    }

    /// 要带的那几行
    pub fn draw_give(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(g) = self.giving() else { return };
        let (title, to, working, found, done) = (g.title.clone(), g.to.clone(), g.working.is_some(), g.found.clone().unwrap_or_default(), g.done.clone());
        let (with, newer) = (g.files, g.newer);
        let (x, w, mut y) = self.draw_head(area, 600.0, &format!("带走「{title}」"), "拷一份到那边接着聊，这边的还在；里面写着的路径换成那边的", quads);
        let (about_files, can) = files(&found);
        let later = if can || found["left"] == "" { count(&found, "newer") } else { 0 };
        let kept = done.as_ref().map_or(0, |d| d["kept"].as_u64().unwrap_or(0) + if with && !newer { later } else { 0 });
        let rows = match &done {
            Some(_) => 2.0 + kept.min(1) as f32,
            None => 3.0 + later.min(1) as f32,
        };
        self.card([x, y, w, ROW * rows], ROW, NO_CLIP, quads);
        let back: &[(&str, u32, Hit)] = if working || done.is_some() { &[] } else { &[("换一个", look::FILL3, Hit::Give(Do::Back))] };
        let place = if found["exists"] == true || done.is_some() { to.detail() } else { format!("{}（会建一个）", to.detail()) };
        self.draw_row(x, y, w, &format!("到 {}", to.name()), ("", look::DIM), (&place, look::FAINT), false, true, back, NO_CLIP, quads);
        y += ROW;
        if let Some(done) = done {
            self.draw_row(x, y, w, &said(&done), ("", look::DIM), ("这边的还在；那边聊过的，用同样的办法带回来", look::FAINT), false, true, &[], NO_CLIP, quads);
            y += ROW;
            if kept > 0 {
                self.draw_row(x, y, w, &format!("那边改得更晚的 {kept} 个文件没动"), ("", look::DIM), ("要换成这边的，再带一次、打开那个开关", look::FAINT), false, true, &[], NO_CLIP, quads);
                y += ROW;
            }
            let r = self.button(x, y + 20.0, "去那边接着聊", look::TINT, look::INK, Hit::Give(Do::Follow), quads);
            self.button(x + r[2] + 8.0, y + 20.0, "好", look::FILL2, look::SOFT, Hit::ClosePicker, quads);
            self.draw_page_error(x, y + 64.0, w);
            return;
        }
        let n = count(&found, "attached");
        let talk = if n > 0 { format!("{}；提到的附件 {n} 个", about(&found)) } else { about(&found).to_string() };
        self.draw_row(x, y, w, "会话", ("", look::DIM), (&talk, look::FAINT), false, true, &[], NO_CLIP, quads);
        y += ROW;
        self.draw_row(x, y, w, "项目文件", ("", look::DIM), (&about_files, look::FAINT), false, true, &[], NO_CLIP, quads);
        if can {
            self.switch(x + w - 14.0, y + (ROW - 22.0) / 2.0, with, if working { Hit::Keep } else { Hit::Give(Do::Files) }, NO_CLIP, quads);
        }
        y += ROW;
        if later > 0 {
            let size = bytes(found["count"]["newer_bytes"].as_u64().unwrap_or(0));
            let (note, color) = if newer { (format!("{size}；会换成这边的，那边改的就没了"), look::AMBER) } else { (format!("{size}；留着那边的"), look::FAINT) };
            self.draw_row(x, y, w, &format!("那边改得更晚的 {later} 个也换掉"), ("", look::DIM), (&note, color), false, true, &[], NO_CLIP, quads);
            let hit = if working { Hit::Keep } else { Hit::Give(Do::Newer) };
            self.switch(x + w - 14.0, y + (ROW - 22.0) / 2.0, newer, hit, NO_CLIP, quads);
            y += ROW;
        }
        y += 20.0;
        let none = ["same", "less"].contains(&found["state"].as_str().unwrap_or("")) && picked(&found, with, newer).is_empty();
        if none {
            let r = self.button(x, y, "去那边接着聊", look::TINT, look::INK, Hit::Give(Do::Follow), quads);
            self.button(x + r[2] + 8.0, y, "好", look::FILL2, look::SOFT, Hit::ClosePicker, quads);
        } else {
            let r = self.button(x, y, if working { "正在带过去…" } else { "带过去" }, look::TINT, look::INK, Hit::Give(Do::Take), quads);
            if !working {
                self.button(x + r[2] + 8.0, y, "取消", look::FILL2, look::SOFT, Hit::ClosePicker, quads);
            }
        }
        self.draw_page_error(x, y + 44.0, w);
    }

    /// 选地方那页下面写的：正在看
    pub fn give_note(&mut self) -> Option<&'static str> {
        self.giving().map(|g| if g.working.is_some() { "正在看那边有什么…" } else { "" })
    }

    pub fn give_found(&mut self) -> bool {
        self.giving().is_some_and(|g| g.found.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_goes_over() {
        let found = json!({ "state": "more", "left": "", "count": { "fresh": 2, "older": 1, "newer": 1, "bytes": 2097152, "attached": 1 },
            "need": [{ "id": "project:a", "what": "fresh" }, { "id": "project:b", "what": "newer" }, { "id": "uploads:u/x", "what": "attached" }] });
        assert_eq!(files(&found), ("3 个，2.0 MB；git 忽略的、.git 不带".into(), true));
        assert_eq!(picked(&found, false, true), ["uploads:u/x"]);
        assert_eq!(picked(&found, true, false), ["project:a", "uploads:u/x"]);
        assert_eq!(picked(&found, true, true).len(), 3);
        assert!(!files(&json!({ "left": "home", "count": {} })).1 && !files(&json!({ "left": "", "count": {} })).1);
        assert_eq!(said(&json!({ "state": "new", "written": 3 })), "带过去了：会话、3 个文件");
        assert_eq!(said(&json!({ "state": "less", "written": 0 })), "那边都有了");
        assert_eq!(said(&json!({ "state": "apart", "written": 0 })), "带过去了：会话（另存成一段）");
    }
}
