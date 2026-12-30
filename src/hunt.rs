//! 下载模型：在魔搭、Hugging Face 上按名字搜，挑类型、换排法，点开一个看有哪几档。跑不了、那台放不下的先不列。
//! 找和下都是大脑那台的 edith-friday 做的（`models.search` / `models.files` / `models.download`）。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::brain::{Job, Pref, parse_iso};
use crate::gfx::{NO_CLIP, Quad};
use crate::local::{ROW, Room, size};
use crate::pages::Kind;
use crate::{Choice, Hit, State, look, when};

/// 一档多高
const TIER: f32 = 36.0;
/// 接着翻，几页都没有能看的就停下问一声
const DRY: u8 = 3;

const KINDS: [(&str, &str); 5] = [("", "全部类型"), ("text", "纯文本"), ("multimodal", "能看图"), ("image", "生图"), ("video", "生视频")];
const SORTS: [(&str, &str); 3] = [("downloads", "下得多的在前"), ("likes", "赞多的在前"), ("lastModified", "新的在前")];

/// 填的认成 (组织/仓库[:量化档], 从哪下)：名字、魔搭或 Hugging Face 的网页地址都行；点到某个文件的地址带上那一档
fn wanted(text: &str) -> Option<(String, &'static str)> {
    let text = text.trim();
    let web = text.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.");
    let hf = ["huggingface.co/", "hf.co/", "hf-mirror.com/"].iter().find_map(|host| web.strip_prefix(host));
    let ms = ["modelscope.cn/models/", "modelscope.ai/models/"].iter().find_map(|host| web.strip_prefix(host));
    let (path, source) = match (hf, ms) {
        (Some(path), _) => (path, "huggingFace"),
        (_, Some(path)) => (path, "modelScope"),
        _ if text.contains("://") => return None,
        _ => (text, ""),
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let (owner, repo) = (parts.next()?, parts.next()?);
    let fine = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c));
    if !fine(owner) || !fine(repo) || owner.contains(':') {
        return None;
    }
    let file = parts.next_back().and_then(|f| f.strip_suffix(".gguf"));
    // 「名字-Q4_K_M-00001-of-00002」
    let quant = file.and_then(|f| f.split(['-', '.']).rev().find(|p| {
        let p = p.to_uppercase();
        ["Q", "IQ", "BF", "F"].iter().any(|head| p.strip_prefix(head).is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit())))
    }));
    Some((format!("{owner}/{repo}{}", quant.map(|q| format!(":{}", q.to_uppercase())).unwrap_or_default()), source))
}

/// 找模型那页
#[derive(Default)]
pub struct Hunt {
    /// 从哪找（空的是网关默认的那个）、是不是自己点的
    source: &'static str,
    picked: bool,
    /// 只看哪类、怎么排：KINDS、SORTS 里第几个
    kind: usize,
    sort: usize,
    /// 跑不了、放不下的也列
    every: bool,
    /// 第几次问的、是不是在翻下一页
    turn: u64,
    more: bool,
    found: Option<Vec<Value>>,
    /// 下一页从哪接着（空的是没了）、连着几页没有能看的了
    next: String,
    dry: u8,
    /// 那头会排序、说得出跑不跑得了（旧的不会，直接写名字找到的那一个也不用）
    able: bool,
    /// 点开着的那个和它的几档
    open: Option<usize>,
    tiers: Option<Vec<Value>>,
    /// 点开的那个多半跑不了：为什么
    wrong: String,
}

impl Hunt {
    /// 回来了：搜到的（翻页的接在后面），或者点开的那个有哪几档
    fn told(&mut self, v: &Value) {
        if let Some(from) = ["modelScope", "huggingFace"].into_iter().find(|s| v["source"] == *s) {
            self.source = from;
        }
        if let Some(models) = v["models"].as_array() {
            let old = if self.more { self.found.take().unwrap_or_default() } else { Vec::new() };
            // 翻页时排名变了，前一页的会再来一次
            let new = models.iter().filter(|m| old.iter().all(|o| o["id"] != m["id"])).cloned().collect();
            self.found = Some([old, new].concat());
            self.able = v["sort"].is_string();
            self.next = v["next"].as_str().unwrap_or("").into();
        } else if let Some(files) = v["files"].as_array() {
            // 直接写的名字：列表里就它一个
            if self.found.is_none() {
                (self.found, self.open) = (Some(vec![v.clone()]), Some(0));
            }
            self.tiers = Some(files.clone());
            self.wrong = v["cannotRun"].as_str().unwrap_or("").into();
        }
        self.more = false;
    }

    /// 列哪几个：合着类型、跑得了的
    fn shown(&self, room: Room) -> Vec<usize> {
        let fits = |m: &Value| self.every || m["usable"] != false && room.tight(m["sizeBytes"].as_u64().unwrap_or(0)).is_none();
        let fine = |m: &Value| !self.able || (self.kind == 0 || m["kind"] == KINDS[self.kind].0) && fits(m);
        let all = self.found.iter().flatten().enumerate();
        all.filter(|(i, m)| self.open == Some(*i) || fine(m)).map(|(i, _)| i).collect()
    }

    /// 藏着几个跑不了、放不下的
    fn hidden(&self, room: Room) -> usize {
        let kind = |m: &&Value| self.kind == 0 || m["kind"] == KINDS[self.kind].0;
        let all = self.found.iter().flatten().filter(kind).count();
        if self.able && !self.every { all.saturating_sub(self.shown(room).len()) } else { 0 }
    }

    /// 几档上面多一行说跑不了
    fn warns(&self) -> bool {
        !self.wrong.is_empty() && self.tiers.as_ref().is_some_and(|t| !t.is_empty())
    }

    fn height(&self, rows: usize) -> f32 {
        let tiers = self.open.map_or(0, |_| self.tiers.as_ref().map_or(1, |t| t.len().max(1) + self.warns() as usize));
        rows as f32 * ROW + tiers as f32 * TIER
    }
}

/// 下过多少次
fn times(n: u64) -> String {
    if n >= 10_000 { format!("下过 {} 万次", n / 10_000) } else { format!("下过 {n} 次") }
}

/// 一个仓库的第二行；要不要标黄
fn line(m: &Value, room: Room, now: i64) -> (String, bool) {
    let n = |key: &str| m[key].as_u64().unwrap_or(0);
    let owner = m["id"].as_str().and_then(|id| id.split_once('/')).unwrap_or_default().0;
    let wrong = Some(m["cannotRun"].as_str().unwrap_or("").to_string()).filter(|w| !w.is_empty()).or_else(|| room.tight(n("sizeBytes")));
    let bad = wrong.is_some();
    let updated = parse_iso(m["updatedAt"].as_str().unwrap_or(""));
    let all = [
        wrong,
        Some(owner.to_string()),
        (n("sizeBytes") > 0).then(|| format!("约 {}", size(n("sizeBytes")))),
        (n("downloads") > 0).then(|| times(n("downloads"))),
        (n("likes") > 0).then(|| format!("{} 个赞", n("likes"))),
        (updated > 0).then(|| format!("{}更新", when::named(when::date(updated), when::date(now)))),
    ];
    (all.into_iter().flatten().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · "), bad)
}

/// 一档：第二段字、要不要标黄
fn tier(t: &Value, room: Room) -> (String, bool) {
    let bytes = t["sizeBytes"].as_u64().unwrap_or(0);
    let tight = room.tight(bytes);
    let big = tight.is_some();
    let more = tight.or_else(|| (t["suggested"] == true).then(|| "一般选这档".into()));
    (more.map_or(size(bytes), |m| format!("{} · {m}", size(bytes))), big)
}

/// 它在网上的那一页
fn page(source: &str, id: &str) -> String {
    if source == "huggingFace" { format!("https://huggingface.co/{id}") } else { format!("https://modelscope.cn/models/{id}") }
}

/// 要下的全名：组织/仓库[:量化档]
fn whole(m: &Value, t: &Value) -> String {
    let id = m["id"].as_str().unwrap_or("");
    match t["quant"].as_str().unwrap_or("") {
        "" => id.into(),
        quant => format!("{id}:{quant}"),
    }
}

impl State {
    fn hunting(&mut self) -> Option<&mut Hunt> {
        match self.page.as_mut().map(|p| &mut p.kind) {
            Some(Kind::Fetch(h)) => Some(h),
            _ => None,
        }
    }

    /// 问网关：之前问的不等了
    fn ask_hunt(&mut self, method: &str, params: Value) {
        self.brain.page_error.clear();
        if !self.aide.connected() {
            self.brain.page_error = self.aide_note();
            return;
        }
        self.aide.hunts += 1;
        let turn = self.aide.hunts;
        let Some(h) = self.hunting() else { return };
        (h.turn, h.more) = (turn, false);
        self.aide.ask(method, params, Ask::Hunt(turn));
    }

    /// 填好了（回车、点「找」、换了从哪找、换了排法）：写了量化档的直接下，全名字、网址看它有哪几档，别的按名字搜；空着就是从头列
    pub fn hunt(&mut self) {
        let text = self.page.as_ref().and_then(|p| p.fields.first()).map_or("", |f| f.text.trim()).to_string();
        let named = wanted(&text);
        if named.is_none() && text.contains("://") {
            self.brain.page_error = "认不出来：要魔搭、Hugging Face 上那个模型的网址".into();
            return;
        }
        let Some(h) = self.hunting() else { return };
        if let Some((id, source)) = &named {
            if !source.is_empty() {
                (h.source, h.picked) = (source, true);
            }
            if id.contains(':') {
                let source = h.source;
                return self.fetch_model(id, source, false);
            }
        }
        (h.found, h.open, h.tiers, h.dry) = (None, None, None, 0);
        h.next.clear();
        // 没点过从哪找的不写：网关先看默认的那个，没有再看另一个
        let from = Some(h.source).filter(|s| !s.is_empty() && (h.picked || named.is_none()));
        let sort = SORTS[h.sort].0;
        if let Some(p) = self.page.as_mut() {
            p.scroll = 0.0;
        }
        match named {
            Some((id, _)) => self.ask_hunt("models.files", json!({ "id": id, "source": from })),
            None => self.ask_hunt("models.search", json!({ "query": text, "source": from, "sort": sort })),
        }
    }

    /// 再翻一页，接在后面
    fn hunt_on(&mut self) {
        let text = self.page.as_ref().and_then(|p| p.fields.first()).map_or("", |f| f.text.trim()).to_string();
        let Some(h) = self.hunting().filter(|h| !h.next.is_empty()) else { return };
        let params = json!({ "query": text, "source": h.source, "sort": SORTS[h.sort].0, "cursor": h.next });
        self.ask_hunt("models.search", params);
        if let Some(h) = self.hunting() {
            h.more = true;
        }
    }

    /// 点开一个看它有哪几档，再点收起
    fn look_tiers(&mut self, i: usize) {
        let Some(h) = self.hunting() else { return };
        let Some(m) = h.found.as_ref().and_then(|f| f.get(i)).cloned() else { return };
        h.tiers = None;
        if h.open.take() == Some(i) {
            return;
        }
        h.open = Some(i);
        self.ask_hunt("models.files", json!({ "id": m["id"], "source": m["source"] }));
    }

    pub fn follow_hunt(&mut self) {
        let Some((turn, result)) = self.aide.hunted.take() else { return };
        let room = self.machine();
        let Some(h) = self.hunting().filter(|h| h.turn == turn) else { return };
        match result {
            Ok(v) => {
                let (more, before) = (h.more, h.shown(room).len());
                h.told(&v);
                h.dry = if more && h.shown(room).len() == before { h.dry + 1 } else { 0 };
            }
            Err((code, e)) => {
                // 翻页没翻成：列着的留着，点一下再翻
                (h.open, h.dry) = (None, if h.more { DRY } else { 0 });
                h.more = false;
                self.brain.page_error = if code == -32601 { "那台的助手程序太旧，还不能搜；写上量化档照样能下，如 Qwen/Qwen3-8B-GGUF:Q4_K_M".into() } else { e };
            }
        }
    }

    /// 下这个（组织/仓库[:量化档]）；after：下好了就用它（聊天的成新对话的默认，生图生视频的以后用它生成）
    fn fetch_model(&mut self, id: &str, source: &str, after: bool) {
        let mut params = json!({ "id": id });
        if !source.is_empty() {
            params["source"] = json!(source);
        }
        if !self.aide.order("下模型", if after { "models.use" } else { "models.download" }, params) {
            return;
        }
        if after {
            self.say("下好了就用它".into());
        }
        self.back_to_list();
    }

    pub fn press_hunt(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::HuntFrom(ms) => {
                if let Some(h) = self.hunting() {
                    (h.source, h.picked) = (if ms { "modelScope" } else { "huggingFace" }, true);
                    self.hunt();
                }
            }
            Hit::HuntOpen(i) => self.look_tiers(i),
            Hit::HuntEvery => {
                if let Some(h) = self.hunting() {
                    (h.every, h.dry) = (!h.every, 0);
                }
            }
            Hit::HuntOn => {
                if let Some(h) = self.hunting() {
                    h.dry = 0;
                }
                self.hunt_on();
            }
            Hit::HuntWeb(i) => {
                let Some(h) = self.hunting() else { return true };
                if let Some(id) = h.found.as_ref().and_then(|f| f.get(i)).and_then(|m| m["id"].as_str()) {
                    crate::open_url(&page(h.source, id));
                }
            }
            Hit::HuntGet(i) | Hit::HuntUse(i) => {
                let Some(h) = self.hunting() else { return true };
                let (Some(m), Some(t)) = (h.open.and_then(|k| h.found.as_ref()?.get(k)), h.tiers.as_ref().and_then(|t| t.get(i))) else { return true };
                let (id, source) = (whole(m, t), h.source);
                self.fetch_model(&id, source, matches!(hit, Hit::HuntUse(_)));
            }
            _ => return false,
        }
        true
    }

    /// 类型、排法那两个菜单
    pub fn hunt_offers(&self, sort: bool) -> (Vec<Choice>, String) {
        let Some(Kind::Fetch(h)) = self.page.as_ref().map(|p| &p.kind) else { return Default::default() };
        let (all, now): (&[(&str, &str)], usize) = if sort { (&SORTS, h.sort) } else { (&KINDS, h.kind) };
        (all.iter().map(|(v, label)| (v.to_string(), label.to_string(), String::new())).collect(), all[now].0.into())
    }

    pub fn hunt_assign(&mut self, sort: bool, value: &str) {
        let Some(h) = self.hunting() else { return };
        let at = |all: &[(&str, &str)]| all.iter().position(|(v, _)| *v == value).unwrap_or(0);
        if sort {
            h.sort = at(&SORTS);
            self.hunt();
        } else {
            (h.kind, h.open, h.dry) = (at(&KINDS), None, 0);
        }
    }

    fn machine(&self) -> Room {
        Room::of(&self.aide.stock["machine"])
    }

    pub fn draw_fetch(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "下载模型", "GGUF 格式的，下在大脑那台机器上。点开一个看有哪几档：越小越省内存，越大越准", quads);
        self.buttons(x + w, area[1] + 14.0, &[crate::settings::BACK], NO_CLIP, quads);
        self.draw_field(0, [x, y, w - 36.0, 36.0], "搜名字，如 qwen3 8b；也能贴 组织/仓库 或网页地址", NO_CLIP, quads);
        self.buttons(x + w, y + 4.0, &[("找", look::TINT, Hit::SavePage)], NO_CLIP, quads);
        // 借出来画，画完放回去；菜单要看着它，先画
        let able = self.hunting().is_some_and(|h| h.able);
        if able {
            let left = self.draw_offer([x + w, y + 46.0], Pref::For(Job::Hunt(true)), NO_CLIP, quads);
            self.draw_offer([left - 6.0, y + 46.0], Pref::For(Job::Hunt(false)), NO_CLIP, quads);
        }
        let Some(h) = self.hunting().map(std::mem::take) else { return };
        let (room, hf) = (self.machine(), h.source == "huggingFace");
        let bg = |on: bool| if on { look::TINT } else { look::FILL2 };
        let r = self.button(x, y + 46.0, "魔搭", bg(!hf), look::INK, Hit::HuntFrom(true), quads);
        self.picked(r, !hf);
        let r = self.button(x + r[2] + 6.0, y + 46.0, "Hugging Face", bg(hf), look::INK, Hit::HuntFrom(false), quads);
        self.picked(r, hf);
        let (shown, hidden) = (h.shown(room), h.hidden(room));
        let mut top = y + 88.0;
        if able && h.found.is_some() && (hidden > 0 || h.every) {
            let turn = if h.every { "不列跑不了的" } else { "也列出来" };
            let left = self.buttons(x + w, top - 4.0, &[(turn, look::FILL2, Hit::HuntEvery)], NO_CLIP, quads);
            let say = if h.every { "跑不了、那台放不下的标着橙色".into() } else { format!("有 {hidden} 个跑不了、那台放不下的没列") };
            self.words(&say, 12.0, false, x, top + 2.0, left - x - 12.0, NO_CLIP, look::DIM);
            top += 32.0;
        }
        let top = self.draw_page_error(x, top, w);
        let bottom = area[1] + area[3] - 12.0;
        let clip = [area[0], top, area[0] + area[2], bottom];
        let found = h.found.as_deref().unwrap_or_default();
        if shown.is_empty() && self.brain.page_error.is_empty() && (h.next.is_empty() || h.found.is_none()) {
            let none = match () {
                _ if h.found.is_none() => "正在找…",
                _ if hidden > 0 => "找到的那台都跑不了",
                _ if h.kind > 0 && !found.is_empty() => "没有这一类的，换个类型看看",
                _ => "没有叫这个的，换个词试试",
            };
            self.words(none, 13.0, false, x, top, w, clip, look::FAINT);
        }
        let has = |list: &[Value], id: &str| list.iter().any(|m| m["id"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(id)));
        let (local, going) = (self.local_list("local"), self.local_list("downloads"));
        let now = crate::usage::now();
        let end = if h.next.is_empty() { 0.0 } else { 40.0 };
        let mut ry = top - self.scrolled(top, bottom, h.height(shown.len()) + end + 12.0);
        for i in shown {
            let (m, open) = (&found[i], h.open == Some(i));
            if ry + ROW > top && ry < bottom {
                let name = m["id"].as_str().and_then(|id| id.split_once('/')).unwrap_or_default().1;
                let tag = match m["kind"].as_str() {
                    Some("image") => "生图",
                    Some("video") => "生视频",
                    Some("multimodal") => "能看图",
                    Some("other") => "不能聊天",
                    _ => "",
                };
                let (say, bad) = line(m, room, now);
                self.hit_in([x, ry, w, ROW], clip, Hit::HuntOpen(i));
                let all = [("在网页看", look::FILL3, Hit::HuntWeb(i)), (if open { "收起" } else { "选档" }, look::FILL3, Hit::HuntOpen(i))];
                self.draw_row(x, ry, w, name, (tag, look::DIM), (&say, if bad { look::AMBER } else { look::FAINT }), false, open, &all, clip, quads);
            }
            ry += ROW;
            if !open {
                continue;
            }
            let tiers = h.tiers.as_deref().unwrap_or_default();
            if tiers.is_empty() {
                self.words(if h.tiers.is_none() { "正在看有哪几档…" } else { "里面没有 GGUF 模型文件" }, 12.5, false, x + 34.0, ry + 8.0, w - 48.0, clip, look::FAINT);
                ry += TIER;
            }
            if h.warns() {
                self.words(&h.wrong, 12.5, false, x + 34.0, ry + 8.0, w - 48.0, clip, look::AMBER);
                ry += TIER;
            }
            for (k, t) in tiers.iter().enumerate() {
                if ry + TIER > top && ry < bottom {
                    let id = whole(m, t);
                    let r = [x + 24.0, ry + 1.0, w - 24.0, TIER - 2.0];
                    if self.over(r) && self.mouse.1 > top {
                        quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
                    }
                    let state = if has(&local, &id) { "已经下了" } else if has(&going, &id) { "正在下" } else { "" };
                    let (say, big) = tier(t, room);
                    let left = if state.is_empty() {
                        let best = t["suggested"] == true && !big && !h.warns();
                        let mut all = vec![("下载", look::FILL3, Hit::HuntGet(k))];
                        if m["kind"] != "other" {
                            all.push(("下好就用", if best { look::TINT } else { look::FILL3 }, Hit::HuntUse(k)));
                        }
                        self.buttons(x + w - 4.0, ry + 4.0, &all, clip, quads)
                    } else {
                        self.text_right(state, x + w - 14.0, ry + 9.0, clip, look::DIM);
                        x + w - 80.0
                    };
                    let quant = t["quant"].as_str().filter(|q| !q.is_empty()).unwrap_or("只有一档");
                    self.words(quant, 13.0, false, x + 34.0, ry + 8.0, 130.0, clip, look::INK);
                    self.words(&say, 12.0, false, x + 170.0, ry + 9.0, left - x - 180.0, clip, if big { look::AMBER } else { look::FAINT });
                }
                ry += TIER;
            }
        }
        // 快到底了接着翻；正看着的那个几档还没回来先等它
        let mut on = false;
        if !h.next.is_empty() && ry < bottom + 200.0 {
            if h.dry >= DRY && !h.more {
                self.buttons(x + 74.0, ry + 8.0, &[("接着找", look::FILL2, Hit::HuntOn)], clip, quads);
                self.words("后面还有，翻了几页没有合适的", 12.5, false, x + 84.0, ry + 14.0, w - 84.0, clip, look::FAINT);
            } else {
                self.words("正在找更多…", 12.5, false, x, ry + 12.0, w, clip, look::FAINT);
                on = !h.more && (h.open.is_none() || h.tiers.is_some());
            }
        }
        if let Some(now) = self.hunting() {
            *now = h;
        }
        if on {
            self.hunt_on();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_to_download() {
        let ok = |text: &str| wanted(text).unwrap_or_default();
        assert_eq!(ok(" Qwen/Qwen3-8B-GGUF "), ("Qwen/Qwen3-8B-GGUF".into(), ""));
        assert_eq!(ok("Qwen/Qwen3-8B-GGUF:Q8_0").0, "Qwen/Qwen3-8B-GGUF:Q8_0");
        assert_eq!(ok("https://modelscope.cn/models/Qwen/Qwen3-8B-GGUF/files"), ("Qwen/Qwen3-8B-GGUF".into(), "modelScope"));
        assert_eq!(ok("https://huggingface.co/a/b-GGUF/blob/main/sub/b-UD-Q4_K_XL-00001-of-00002.gguf?x=1"), ("a/b-GGUF:Q4_K_XL".into(), "huggingFace"));
        assert_eq!(ok("https://huggingface.co/a/b-GGUF/resolve/main/b.BF16.gguf").0, "a/b-GGUF:BF16");
        for bad in ["qwen", "https://example.com/a/b", "我想要 千问/八", ""] {
            assert!(wanted(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn finds_and_opens() {
        let mut h = Hunt::default();
        h.told(&json!({ "source": "huggingFace", "models": [{ "id": "a/b" }, { "id": "a/c" }] }));
        assert_eq!((h.source, h.height(h.found.as_ref().unwrap().len())), ("huggingFace", 2.0 * ROW));
        h.open = Some(1);
        assert_eq!(h.height(h.found.as_ref().unwrap().len()), 2.0 * ROW + TIER);
        h.told(&json!({ "source": "huggingFace", "id": "a/c", "files": [{ "quant": "Q4_K_M" }, { "quant": "Q8_0" }] }));
        assert_eq!((h.found.as_ref().unwrap().len(), h.height(h.found.as_ref().unwrap().len())), (2, 2.0 * ROW + 2.0 * TIER));
        // 直接写名字的：就它一个，开着
        let mut h = Hunt::default();
        h.told(&json!({ "source": "modelScope", "id": "a/b", "files": [{ "quant": "Q8_0" }] }));
        let m = h.found.as_ref().unwrap()[0].clone();
        assert_eq!((h.source, h.open, whole(&m, &h.tiers.as_ref().unwrap()[0])), ("modelScope", Some(0), "a/b:Q8_0".into()));
        assert_eq!(whole(&m, &json!({ "quant": "" })), "a/b");
        let t = json!({ "sizeBytes": 5_u64 << 30, "suggested": true });
        assert_eq!(tier(&t, Room(16 << 30, 0)), ("5.0 GB · 一般选这档".into(), false));
        // 比内存大、快占满、有显卡分担
        assert_eq!(tier(&t, Room(4 << 30, 0)), ("5.0 GB · 比那台的内存（4.0 GB）大，会很慢".into(), true));
        assert_eq!(tier(&t, Room(6 << 30, 0)), ("5.0 GB · 快占满那台的内存（6.0 GB），可能很慢".into(), true));
        assert!(!tier(&t, Room(4 << 30, 8 << 30)).1 && tier(&t, Room(1 << 30, 2 << 30)).0.contains("内存加显存（3.0 GB）"));
        assert!(!tier(&t, Room::of(&Value::Null)).1);
        // 多半跑不了的多一行
        let tall = h.height(h.found.as_ref().unwrap().len());
        h.told(&json!({ "id": "a/b", "files": [{ "quant": "Q8_0" }], "cannotRun": "不认识" }));
        assert_eq!(h.height(h.found.as_ref().unwrap().len()), tall + TIER);
        assert_eq!((times(9999), times(484_881)), ("下过 9999 次".into(), "下过 48 万次".into()));
    }

    #[test]
    fn hides_what_cannot_run() {
        let gb = 1u64 << 30;
        let m = |id: &str, kind: &str, size: u64, usable: bool| json!({ "id": id, "kind": kind, "sizeBytes": size * gb, "usable": usable });
        let page = |all: Vec<Value>, next: &str| json!({ "source": "modelScope", "sort": "downloads", "models": all, "next": next });
        let room = Room::of(&json!({ "memory": 16 * gb }));
        let mut h = Hunt::default();
        h.told(&page(vec![m("a/a", "text", 5, true), m("a/b", "multimodal", 40, true), m("a/c", "text", 1, false), m("a/d", "image", 0, true)], "2"));
        assert_eq!((h.shown(room), h.hidden(room)), (vec![0, 3], 2));
        h.kind = 1;
        assert_eq!((h.shown(room), h.hidden(room)), (vec![0], 1));
        h.every = true;
        assert_eq!((h.shown(room), h.hidden(room)), (vec![0, 2], 0));
        // 翻页接在后面，重复的不要
        h.more = true;
        h.told(&page(vec![m("a/a", "text", 5, true), m("a/e", "text", 2, true)], ""));
        assert!(h.found.as_ref().unwrap().len() == 5 && h.next.is_empty() && !h.more);
        // 旧的那头不说跑不跑得了：都列
        let mut h = Hunt::default();
        h.told(&json!({ "source": "modelScope", "models": [m("a/b", "text", 40, false)] }));
        assert_eq!((h.shown(room), h.able), (vec![0], false));
    }

    #[test]
    fn says_what_it_is() {
        let m = json!({ "id": "Qwen/x", "sizeBytes": 5_u64 << 30, "downloads": 120_000, "likes": 32, "updatedAt": "2026-12-20T12:00:00Z" });
        let now = parse_iso("2026-12-25T03:00:00Z");
        assert_eq!(line(&m, Room::of(&Value::Null), now), ("Qwen · 约 5.0 GB · 下过 12 万次 · 32 个赞 · 12月20日更新".into(), false));
        let odd = json!({ "id": "a/x", "cannotRun": "不认识" });
        assert_eq!(line(&odd, Room::of(&Value::Null), now), ("不认识 · a".into(), true));
        assert_eq!((page("huggingFace", "a/b"), page("modelScope", "a/b")), ("https://huggingface.co/a/b".into(), "https://modelscope.cn/models/a/b".into()));
    }
}
