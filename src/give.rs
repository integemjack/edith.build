//! 把一段会话带到别的机器、别的目录接着聊：会话列表上点「带走」，选好地方，先看要带什么，再带过去；带完能直接去那边接着聊。
//! 带是大脑的程序做的：这头的 `edith --give` 接到那头的 `edith --take` 上（和带配置一样，见 bring.rs），东西不经过界面。
//! 选地方就是「打开一个目录」那页（start.rs），多一段要带的。

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use serde_json::{Value, json};

use crate::bring::{Flow, STOPPED, pipe};
use crate::files::bytes;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::places::Place;
use crate::{Hit, Opts, State, UserEvent, edith_command, look};

const ROW: f32 = crate::settings::ROW;

#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Do {
    /// 会话列表里的第几段
    Open(usize),
    Files,
    Newer,
    Back,
    Take,
    Stop,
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
    /// 正在看那边有什么；正在带（那一趟在 State.over，关了这页也接着带）
    looking: Option<Receiver<Result<Value, String>>>,
    taking: bool,
}

/// 在带的那一趟：一次只带一段
pub struct Over {
    /// 关了又点「带走」，照它接着显示
    give: Give,
    flow: Arc<Flow>,
    since: Instant,
    /// 一共多少字节；旧的那头不报，是 0
    total: u64,
    came: Receiver<Result<Value, String>>,
}

impl Give {
    /// 从要带的那几行退回选地方；在带着的、已经带完的不退
    pub fn back(&mut self) {
        if self.looked() {
            self.found = None;
        }
    }

    pub fn looked(&self) -> bool {
        !self.working() && self.done.is_none() && self.found.is_some()
    }

    fn working(&self) -> bool {
        self.taking || self.looking.is_some()
    }

    fn again(&self) -> Give {
        Give { id: self.id.clone(), title: self.title.clone(), to: self.to.clone(), found: self.found.clone(), files: self.files, newer: self.newer, taking: self.taking, ..Give::default() }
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
        "moved" => "这边改过重发，那边换成现在这支，原来的也留着",
        _ => "两边各自接着聊过，另存成一段，那边原来的也在",
    }
}

/// 会话那行，加上跟着去的。below：它下面有子会话
fn conversation(found: &Value, below: bool) -> String {
    let (branches, attached) = (found["branches"].as_u64().unwrap_or(0), count(found, "attached"));
    // 换支的那句已经说了
    let branches = if branches > 0 && found["state"] != "moved" { format!("；改之前的 {branches} 支") } else { String::new() };
    let attached = if attached > 0 { format!("；提到的附件 {attached} 个") } else { String::new() };
    let kids = |key: &str| found["kids"][key].as_u64().unwrap_or(0);
    let kids = match (kids("all"), kids("fresh")) {
        _ if found["kids"].is_null() && below => "；子会话不跟着（两边的 edith 都更新了才带得了）".into(),
        (_, 0) => String::new(),
        (all, fresh) if all == fresh => format!("；连它的 {all} 段子会话"),
        (_, fresh) => format!("；子会话有 {fresh} 段要带"),
    };
    format!("{}{kids}{branches}{attached}", about(found))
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

/// 传到哪了：几分之几、一句话
fn progress(sent: u64, total: u64, secs: f64) -> (Option<f32>, String) {
    if total == 0 || sent == 0 {
        return (None, if sent == 0 { "正在接上…".into() } else { format!("过去了 {}", bytes(sent)) });
    }
    let sent = sent.min(total);
    let speed = sent as f64 / secs.max(0.1);
    let left = match ((total - sent) as f64 / speed.max(1.0)).round() as u64 {
        _ if sent == total => "快好了".to_string(),
        _ if secs < 2.0 => String::new(),
        s @ 0..60 => format!("还要 {} 秒", s.max(1)),
        s => format!("还要 {} 分钟", s.div_ceil(60)),
    };
    let said = [format!("{} / {}", bytes(sent), bytes(total)), if secs < 2.0 { String::new() } else { format!("每秒 {}", bytes(speed as u64)) }, left];
    (Some((sent as f64 / total as f64) as f32), said.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "))
}

/// 要的那些文件一共多大
fn size(found: &Value, files: bool, newer: bool) -> u64 {
    let ids = picked(found, files, newer);
    let need = found["need"].as_array().into_iter().flatten();
    need.filter(|f| f["id"].as_str().is_some_and(|id| ids.contains(&id))).filter_map(|f| f["size"].as_u64()).sum()
}

/// 要的那些文件
fn picked(found: &Value, files: bool, newer: bool) -> Vec<&str> {
    let need = found["need"].as_array().into_iter().flatten();
    let wanted = need.filter(|f| match f["what"].as_str().unwrap_or("") {
        "attached" | "changes" => true,
        "newer" => files && newer,
        _ => files,
    });
    wanted.filter_map(|f| f["id"].as_str()).collect()
}

/// 带完了说一句
fn said(done: &Value) -> String {
    let talk = match done["state"].as_str().unwrap_or("") {
        "same" | "less" if done["branches"].as_u64().unwrap_or(0) > 0 => "改之前的几支",
        "same" | "less" => "",
        "apart" => "会话（另存成一段）",
        _ => "会话",
    };
    let some = |key: &str, unit: &str| done[key].as_u64().filter(|n| *n > 0).map_or(String::new(), |n| format!("{n} {unit}"));
    let all: Vec<String> = [talk.to_string(), some("kids", "段子会话"), some("written", "个文件")].into_iter().filter(|s| !s.is_empty()).collect();
    if all.is_empty() { "那边都有了".into() } else { format!("带过去了：{}", all.join("、")) }
}

/// 没照这边的：权限、模型
fn missed(done: &Value) -> Option<String> {
    let mode = (done["missed"]["mode"] == "full").then(|| "「完全」权限没带，那边照它默认的来".to_string());
    let engine = done["missed"]["engine"].as_str().map(|title| format!("那边没有 {title}，用它默认的模型"));
    let all: Vec<String> = [mode, engine].into_iter().flatten().collect();
    (!all.is_empty()).then(|| all.join("；"))
}

/// 这边另外加的目录，那边没加的（只写名字）
fn left_out(done: &Value) -> Vec<String> {
    let name = |dir: &str| dir.rsplit(['/', '\\']).next().unwrap_or(dir).to_string();
    done["missed"]["dirs"].as_array().into_iter().flatten().filter_map(|d| d.as_str().map(name)).collect()
}

impl State {
    fn giving(&mut self) -> Option<&mut Give> {
        match self.page.as_mut().map(|p| &mut p.kind) {
            Some(Kind::Place { give }) => give.as_deref_mut(),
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
                let over = self.over.as_ref().filter(|over| over.give.id == s.id);
                let give = over.map_or_else(|| Give { id: s.id.clone(), title: s.title.clone(), ..Give::default() }, |over| over.give.again());
                self.close_page();
                self.page = Some(Page::new(Kind::Place { give: Some(Box::new(give)) }));
            }
            Do::Take => self.hand_over(o, true),
            Do::Stop => {
                if let Some(over) = &self.over {
                    over.flow.stop.store(true, Ordering::Relaxed);
                }
            }
            _ => {
                let Some(g) = self.giving().filter(|g| !g.working()) else { return true };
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
        if let Some(g) = self.giving() {
            g.to = to;
            self.hand_over(o, false);
        }
    }

    /// 这头的 --give 接到那头的 --take 上；take 是假的只看
    fn hand_over(&mut self, o: &Opts, take: bool) {
        let Some(from) = self.place.clone() else { return };
        let proxy = self.proxy.clone();
        if let Some(over) = self.over.as_ref().filter(|_| take) {
            self.brain.page_error = format!("「{}」还在带，等它带完", over.give.title);
            return;
        }
        let Some(g) = self.giving().filter(|g| !g.working()) else { return };
        let ids = g.found.as_ref().filter(|_| take).map(|f| json!(picked(f, g.files, g.newer)));
        let mut there = vec!["--take", g.to.dir.as_str()];
        there.extend(if !take { Some("--list") } else { (g.files && g.newer).then_some("--over") });
        let here = edith_command(o, &from, &["--give", &from.dir, &g.id, if take { "--pick" } else { "--list" }]);
        let there = edith_command(o, &g.to, &there);
        let (tx, rx) = channel();
        let flow: Arc<Flow> = Arc::default();
        let (counted, wake) = (flow.clone(), move || _ = proxy.send_event(UserEvent::Wake));
        std::thread::spawn(move || {
            let _ = tx.send(pipe(here, ids, there, &counted, &wake));
            wake();
        });
        if !take {
            g.looking = Some(rx);
            return;
        }
        g.taking = true;
        let total = g.found.as_ref().map_or(0, |found| size(found, g.files, g.newer));
        let give = g.again();
        self.over = Some(Over { give, flow, since: Instant::now(), total, came: rx });
    }

    pub fn follow_give(&mut self, o: &Opts) {
        self.taken(o);
        let Some(g) = self.giving() else { return };
        let Some(result) = g.looking.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        g.looking = None;
        match result {
            Ok(v) => {
                (g.files, g.newer) = (files(&v).1, false);
                g.found = Some(v);
            }
            Err(e) => self.brain.page_error = e,
        }
    }

    /// 带的那一趟完了：那页还开着写在页上，关了说一句
    fn taken(&mut self, o: &Opts) {
        let Some(result) = self.over.as_ref().and_then(|over| over.came.try_recv().ok()) else { return };
        let give = self.over.take().unwrap().give;
        let Some(g) = self.giving().filter(|g| g.taking && g.id == give.id) else {
            self.say(match result {
                Ok(v) => format!("「{}」{}", give.title, said(&v)),
                Err(e) => format!("「{}」没带成：{e}", give.title),
            });
            return;
        };
        g.taking = false;
        match result {
            Ok(v) => {
                let failed: Vec<&str> = v["failed"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let failed = if failed.is_empty() { String::new() } else { format!("{} 个文件没写成：{}", failed.len(), failed[..failed.len().min(3)].join("；")) };
                let said = said(&v);
                g.done = Some(v);
                self.say(said);
                self.brain.page_error = failed;
            }
            // 到了的不用再带：重新看一遍还缺什么
            Err(e) => {
                self.hand_over(o, false);
                self.brain.page_error = if e == STOPPED { "停下了。到了的文件留着，再带一次接着带".into() } else { e };
            }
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
        let (title, to, working, found, done) = (g.title.clone(), g.to.clone(), g.working(), g.found.clone().unwrap_or_default(), g.done.clone());
        let (with, newer, taking) = (g.files, g.newer, g.taking);
        let id = g.id.clone();
        let below = self.brain.summaries.iter().any(|s| s.parent.as_ref() == Some(&id));
        let (x, w, mut y) = self.draw_head(area, 600.0, &format!("带走「{title}」"), "拷一份到那边接着聊，这边的还在；里面写着的路径换成那边的", quads);
        let (about_files, can) = files(&found);
        let later = if can || found["left"] == "" { count(&found, "newer") } else { 0 };
        let kept = done.as_ref().map_or(0, |d| d["kept"].as_u64().unwrap_or(0) + if with && !newer { later } else { 0 });
        // 那边的旧文件换掉了几个、留在哪（以前的 edith 不说）
        let replaced = done.as_ref().map_or(0, |d| d["replaced"].as_u64().unwrap_or(0));
        let dirs = done.as_ref().map_or(Vec::new(), left_out);
        let rows = match &done {
            Some(_) => 2.0 + (kept.min(1) + replaced.min(1) + dirs.len().min(1) as u64) as f32,
            None => 3.0 + later.min(1) as f32,
        };
        self.card([x, y, w, ROW * rows], ROW, NO_CLIP, quads);
        let back: &[(&str, u32, Hit)] = if working || done.is_some() { &[] } else { &[("换一个", look::FILL3, Hit::Give(Do::Back))] };
        let place = if found["exists"] == true || done.is_some() { to.detail() } else { format!("{}（会建一个）", to.detail()) };
        self.draw_row(x, y, w, &format!("到 {}", to.name()), ("", look::DIM), (&place, look::FAINT), false, true, back, NO_CLIP, quads);
        y += ROW;
        if let Some(done) = done {
            let note = missed(&done).unwrap_or_else(|| "这边的还在；那边聊过的，用同样的办法带回来".into());
            self.draw_row(x, y, w, &said(&done), ("", look::DIM), (&note, look::FAINT), false, true, &[], NO_CLIP, quads);
            y += ROW;
            if !dirs.is_empty() {
                let what = format!("另外加的目录没带：{}", dirs.join("、"));
                self.draw_row(x, y, w, &what, ("", look::DIM), ("那台的东西要你点头才给它看；要用，在那边点目录、「添加新目录」", look::FAINT), false, true, &[], NO_CLIP, quads);
                y += ROW;
            }
            if kept > 0 {
                self.draw_row(x, y, w, &format!("那边改得更晚的 {kept} 个文件没动"), ("", look::DIM), ("要换成这边的，再带一次、打开那个开关", look::FAINT), false, true, &[], NO_CLIP, quads);
                y += ROW;
            }
            if replaced > 0 {
                let aside = done["aside"].as_str().unwrap_or("").to_string();
                self.draw_row(x, y, w, &format!("换掉的 {replaced} 个旧文件留了一份"), ("", look::DIM), (&format!("在那边的 {aside}"), look::FAINT), false, true, &[], NO_CLIP, quads);
                y += ROW;
            }
            let r = self.button(x, y + 20.0, "去那边接着聊", look::TINT, look::INK, Hit::Give(Do::Follow), quads);
            self.button(x + r[2] + 8.0, y + 20.0, "好", look::FILL2, look::SOFT, Hit::ClosePicker, quads);
            self.draw_page_error(x, y + 64.0, w);
            return;
        }
        let talk = conversation(&found, below);
        self.draw_row(x, y, w, "会话", ("", look::DIM), (&talk, look::FAINT), false, true, &[], NO_CLIP, quads);
        y += ROW;
        self.draw_row(x, y, w, "项目文件", ("", look::DIM), (&about_files, look::FAINT), false, true, &[], NO_CLIP, quads);
        if can {
            self.switch(x + w - 14.0, y + (ROW - 22.0) / 2.0, with, if working { Hit::Keep } else { Hit::Give(Do::Files) }, NO_CLIP, quads);
        }
        y += ROW;
        if later > 0 {
            let size = bytes(found["count"]["newer_bytes"].as_u64().unwrap_or(0));
            let (note, color) = if newer { (format!("{size}；会换成这边的，那边原来的留一份"), look::AMBER) } else { (format!("{size}；留着那边的"), look::FAINT) };
            self.draw_row(x, y, w, &format!("那边改得更晚的 {later} 个也换掉"), ("", look::DIM), (&note, color), false, true, &[], NO_CLIP, quads);
            let hit = if working { Hit::Keep } else { Hit::Give(Do::Newer) };
            self.switch(x + w - 14.0, y + (ROW - 22.0) / 2.0, newer, hit, NO_CLIP, quads);
            y += ROW;
        }
        y += 20.0;
        let none = ["same", "less"].contains(&found["state"].as_str().unwrap_or("")) && found["branches"].as_u64().unwrap_or(0) == 0 && found["kids"]["fresh"].as_u64().unwrap_or(0) == 0 && picked(&found, with, newer).iter().all(|id| id.starts_with("changes:"));
        if none {
            let r = self.button(x, y, "去那边接着聊", look::TINT, look::INK, Hit::Give(Do::Follow), quads);
            self.button(x + r[2] + 8.0, y, "好", look::FILL2, look::SOFT, Hit::ClosePicker, quads);
        } else {
            if let Some(over) = self.over.as_ref().filter(|_| taking) {
                let stopping = over.flow.stop.load(Ordering::Relaxed);
                let (part, note) = progress(over.flow.sent.load(Ordering::Relaxed), over.total, over.since.elapsed().as_secs_f64());
                quads.push(Quad::new(x, y + 2.0, w, 6.0, rgba(look::FILL3, 1.0), 3.0, NO_CLIP));
                if let Some(part) = part {
                    quads.push(Quad::new(x, y + 2.0, (w * part).max(6.0), 6.0, rgba(look::ACCENT, 1.0), 3.0, NO_CLIP));
                }
                let left = if stopping { x + w } else { self.buttons(x + w, y + 20.0, &[("停下", look::FILL2, Hit::Give(Do::Stop))], NO_CLIP, quads) };
                let note = if stopping { "正在停…".into() } else { format!("{note}　关掉这页也接着带") };
                self.words(&note, 12.5, false, x, y + 26.0, left - x - 12.0, NO_CLIP, look::DIM);
                y += 20.0;
            } else if working {
                self.button(x, y, "正在看还缺什么…", look::FILL2, look::SOFT, Hit::Keep, quads);
            } else {
                let r = self.button(x, y, "带过去", look::TINT, look::INK, Hit::Give(Do::Take), quads);
                self.button(x + r[2] + 8.0, y, "取消", look::FILL2, look::SOFT, Hit::ClosePicker, quads);
            }
        }
        self.draw_page_error(x, y + 44.0, w);
    }

    /// 选地方那页下面写的：正在看
    pub fn give_note(&mut self) -> Option<&'static str> {
        self.giving().map(|g| if g.working() { "正在看那边有什么…" } else { "" })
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
        let sized = json!({ "need": [{ "id": "project:a", "what": "fresh", "size": 5 }, { "id": "project:b", "what": "newer", "size": 7 }, { "id": "uploads:u/x", "what": "attached", "size": 1 }] });
        assert_eq!((size(&sized, false, false), size(&sized, true, false), size(&sized, true, true), size(&found, true, true)), (1, 6, 13, 0));
        assert_eq!(said(&json!({ "state": "new", "written": 3 })), "带过去了：会话、3 个文件");
        assert_eq!(missed(&json!({ "missed": {} })), None);
        assert_eq!(missed(&json!({ "missed": { "mode": "full", "engine": "GLM" } })).unwrap(), "「完全」权限没带，那边照它默认的来；那边没有 GLM，用它默认的模型");
        assert_eq!(left_out(&json!({ "missed": { "dirs": ["/家/设计 图", "C:\\活\\b"] } })), ["设计 图", "b"]);
        assert_eq!(said(&json!({ "state": "less", "written": 0 })), "那边都有了");
        assert_eq!(said(&json!({ "state": "same", "written": 0, "branches": 1 })), "带过去了：改之前的几支");
        assert_eq!(conversation(&json!({ "state": "new", "branches": 2, "count": { "attached": 1 } }), true), "那边还没有，放一份过去；子会话不跟着（两边的 edith 都更新了才带得了）；改之前的 2 支；提到的附件 1 个");
        let kids = |state: &str, all: u64, fresh: u64| conversation(&json!({ "state": state, "kids": { "all": all, "fresh": fresh } }), true);
        assert_eq!(kids("new", 3, 3), "那边还没有，放一份过去；连它的 3 段子会话");
        assert_eq!((kids("same", 3, 2), kids("same", 3, 0)), ("那边已经一样了；子会话有 2 段要带".into(), "那边已经一样了".into()));
        assert_eq!(said(&json!({ "state": "same", "written": 0, "kids": 2 })), "带过去了：2 段子会话");
        assert!(!conversation(&json!({ "state": "moved", "branches": 1 }), false).contains('；'));
        assert_eq!(said(&json!({ "state": "apart", "written": 0 })), "带过去了：会话（另存成一段）");
    }

    #[test]
    fn says_how_far() {
        const M: u64 = 1 << 20;
        assert_eq!(progress(0, 9, 5.0), (None, "正在接上…".into()));
        assert_eq!(progress(3 * M, 0, 5.0), (None, "过去了 3.0 MB".into()));
        assert_eq!(progress(M, 4 * M, 1.0), (Some(0.25), "1.0 MB / 4.0 MB".into()));
        assert_eq!(progress(10 * M, 40 * M, 5.0), (Some(0.25), "10.0 MB / 40.0 MB · 每秒 2.0 MB · 还要 15 秒".into()));
        assert_eq!(progress(10 * M, 400 * M, 5.0).1, "10.0 MB / 400.0 MB · 每秒 2.0 MB · 还要 4 分钟");
        // 单子、每个文件前面那行也算在里面，会超一点
        assert_eq!(progress(41 * M, 40 * M, 5.0), (Some(1.0), "40.0 MB / 40.0 MB · 每秒 8.0 MB · 快好了".into()));
    }

    #[cfg(unix)]
    #[test]
    fn counts_and_stops() {
        let sh = |script: &str| ("sh".to_string(), vec!["-c".to_string(), script.to_string()], Vec::new());
        let flow: Arc<Flow> = Arc::default();
        let got = pipe(sh("head -c 1000000 /dev/zero"), None, sh("n=$(wc -c); echo {\\\"n\\\": $n}"), &flow, &|| ());
        assert_eq!((got, flow.sent.load(Ordering::Relaxed)), (Ok(json!({ "n": 1000000 })), 1000000));
        // 后面那头说的错
        let got = pipe(sh("echo x"), None, sh("cat >/dev/null; echo edith：满了 >&2; exit 1"), &Arc::default(), &|| ());
        assert_eq!(got, Err("那台：满了".into()));
        // 停：送的停了，收的那头读到头自己收拾
        let (flow, t) = (Arc::new(Flow::default()), Instant::now());
        let stop = || flow.stop.store(true, Ordering::Relaxed);
        let got = pipe(sh("exec sleep 30"), None, sh("cat >/dev/null; exit 1"), &flow, &stop);
        assert!(got == Err(STOPPED.into()) && t.elapsed().as_secs() < 3, "{got:?}");
    }
}
