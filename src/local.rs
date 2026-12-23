//! 设置 › 模型 下面的两段：下在大脑那台的本地模型（下、设成默认、删），和跑它们、念话听写用的本地能力（装、更新、关、删）。
//! 都是 edith-friday 管的（`models.*`、`powers.*`，和 Friday 是同一份），走助手那条连接。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::composer::Composer;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::{Hit, Opts, State, inside, look, wrap};

/// 「删掉…」问着的时候 confirm 里从这里数：本地模型、本地能力（前面的是在线模型）
pub const LOCAL: usize = 1 << 20;
pub const POWERS: usize = 1 << 21;
const ROW: f32 = crate::settings::ROW;
const PART: f32 = 46.0;

fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1048576.0;
    if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{mb:.0} MB") }
}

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

/// 找模型那页：从哪找（空的是网关默认的那个）、是不是自己点的、第几次问的、找到的、点开着的那个和它的几档
#[derive(Default)]
pub struct Hunt {
    source: &'static str,
    picked: bool,
    turn: u64,
    found: Option<Vec<Value>>,
    open: Option<usize>,
    tiers: Option<Vec<Value>>,
    /// 点开的那个多半跑不了：为什么
    wrong: String,
}

const TIER: f32 = 36.0;

impl Hunt {
    /// 回来了：搜到的，或者点开的那个有哪几档
    fn told(&mut self, v: &Value) {
        if let Some(from) = ["modelScope", "huggingFace"].into_iter().find(|s| v["source"] == *s) {
            self.source = from;
        }
        if let Some(models) = v["models"].as_array() {
            self.found = Some(models.clone());
        } else if let Some(files) = v["files"].as_array() {
            // 直接写的名字：列表里就它一个
            if self.found.is_none() {
                (self.found, self.open) = (Some(vec![v.clone()]), Some(0));
            }
            self.tiers = Some(files.clone());
            self.wrong = v["cannotRun"].as_str().unwrap_or("").into();
        }
    }

    /// 几档上面多一行说跑不了
    fn warns(&self) -> bool {
        !self.wrong.is_empty() && self.tiers.as_ref().is_some_and(|t| !t.is_empty())
    }

    fn height(&self) -> f32 {
        let tiers = self.open.map_or(0, |_| self.tiers.as_ref().map_or(1, |t| t.len().max(1) + self.warns() as usize));
        self.found.as_ref().map_or(0, Vec::len) as f32 * ROW + tiers as f32 * TIER
    }
}

/// 下过多少次
fn times(n: u64) -> String {
    if n >= 10_000 { format!("下过 {} 万次", n / 10_000) } else { format!("下过 {n} 次") }
}

/// 那台放不放得下：内存、显存各多大（字节，没说的是 0）
#[derive(Clone, Copy)]
struct Room(u64, u64);

impl Room {
    fn of(machine: &Value) -> Room {
        let gpus = list(machine, "gpus").iter().filter_map(|g| g["memory"].as_u64()).sum();
        Room(machine["memory"].as_u64().unwrap_or(0), gpus)
    }

    /// 放不下、快占满了怎么说。系统和别的程序也要用内存，算七成（和 Friday 一样）
    fn tight(self, bytes: u64) -> Option<String> {
        let Room(memory, gpus) = self;
        let all = format!("{}（{}）", if gpus > 0 { "内存加显存" } else { "内存" }, size(memory + gpus));
        match () {
            _ if memory == 0 => None,
            _ if bytes > memory + gpus => Some(format!("比那台的{all}大，会很慢")),
            _ if bytes > memory / 10 * 7 + gpus => Some(format!("快占满那台的{all}，可能很慢")),
            _ => None,
        }
    }
}

/// 一档：第二段字、要不要标黄
fn tier(t: &Value, room: Room) -> (String, bool) {
    let bytes = t["sizeBytes"].as_u64().unwrap_or(0);
    let tight = room.tight(bytes);
    let big = tight.is_some();
    let more = tight.or_else(|| (t["suggested"] == true).then(|| "一般选这档".into()));
    (more.map_or(size(bytes), |m| format!("{} · {m}", size(bytes))), big)
}

/// 下好的一个：小标记、第二行、要不要标红、能怎么用（按钮上的字）
fn about(m: &Value, room: Room) -> (&'static str, String, bool, &'static str) {
    let s = |key: &str| m[key].as_str().unwrap_or("");
    let bytes = m["sizeBytes"].as_u64().unwrap_or(0);
    let (tag, make) = match s("kind") {
        "image" => ("生图", "用它生图"),
        "video" => ("生视频", "用它生视频"),
        "other" => ("不能聊天", ""),
        _ if m["hasVision"] == true => ("能看图", "设为默认"),
        _ => ("", "设为默认"),
    };
    // 跑不了的不用再说大小合不合适
    let wrong = Some(s("cannotRun").to_string()).filter(|w| !w.is_empty()).or_else(|| room.tight(bytes));
    let big = wrong.is_some();
    let from = s("id").split(':').next().unwrap_or("");
    let mut all = vec![size(bytes), from.to_string(), if s("source") == "huggingFace" { "Hugging Face" } else { "魔搭" }.into()];
    all.splice(0..0, wrong);
    all.retain(|p| !p.is_empty());
    (tag, all.join(" · "), big, make)
}

/// 正在下的那行
fn going(d: &Value) -> (String, bool) {
    if d["running"] != true {
        return (format!("没下成：{}", d["error"].as_str().unwrap_or("")), true);
    }
    let (done, total) = (d["completed"].as_u64().unwrap_or(0), d["total"].as_u64().unwrap_or(0));
    if total == 0 { ("正在看有哪些文件…".into(), false) } else { (format!("{:.0}% · {} / {}", done as f64 * 100.0 / total as f64, size(done), size(total)), false) }
}

/// 常见的几项按这个顺序列、说明用短的（索引里那段太长）
const KNOWN: [(&str, &str); 4] = [
    ("llm", "用那台机器的显卡跑下好的模型"),
    ("voice", "听写和念话，助手通话、语音输入用"),
    ("claudecode", "把那台装着的 Claude Code 接进来，选模型时多一组"),
    ("diffusion", "生图、改图、生视频，要另外下模型"),
];

/// 列哪几项：客户端设备是 Friday 客户端才有的，装着的才列（好删）
fn powers(all: &Value) -> Vec<Value> {
    let installed = |p: &Value| p["installedVersion"].as_str().is_some_and(|v| !v.is_empty());
    let mut all: Vec<Value> = all.as_array().into_iter().flatten().filter(|p| p["id"] != "devices" || installed(p)).cloned().collect();
    let at = |p: &Value| KNOWN.iter().position(|k| p["id"] == k.0).unwrap_or(KNOWN.len());
    all.sort_by_key(at);
    for p in &mut all {
        if let Some((_, short)) = KNOWN.get(at(p)) {
            p["detail"] = json!(short);
        }
    }
    all
}

/// 选着的是第几样
fn chosen(option: &Value) -> Option<usize> {
    let same = |a: &Value, b: &Value| a == b || a.as_f64().is_some_and(|a| b.as_f64() == Some(a));
    option["choices"].as_array()?.iter().position(|c| same(&c["value"], &option["value"]))
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}

/// 一项能力：小标记、第二行、是不是出错了
fn power(p: &Value) -> (String, String, bool) {
    let s = |key: &str| p[key].as_str().unwrap_or("");
    let installed = !s("installedVersion").is_empty();
    let tag = match () {
        _ if !installed => String::new(),
        _ if p["enabled"] == false => "关着".into(),
        _ if p["updateAvailable"] == true => format!("{}，有 {}", s("installedVersion"), s("latestVersion")),
        _ => s("installedVersion").into(),
    };
    match s("status") {
        "failed" => (tag, format!("没成：{}", s("error")), true),
        "notInstalled" => (tag, [s("downloadSizeText"), s("detail")].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · "), false),
        "downloading" => (tag, format!("正在装：{}", s("statusText")), false),
        "starting" | "running" => (tag, format!("{} · {}", s("statusText"), s("detail")), false),
        _ => (tag, s("detail").into(), false),
    }
}

impl State {
    pub fn local_list(&self, key: &str) -> Vec<Value> {
        if key == "powers" {
            return powers(&self.aide.powers["powers"]);
        }
        self.aide.stock[key].as_array().cloned().unwrap_or_default()
    }

    /// 连上了问一遍，之后那头变了会推过来
    pub fn follow_local(&mut self, o: &Opts) {
        let looking = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Models { .. } | Kind::Fetch(_) | Kind::Tune(..)));
        self.follow_hunt();
        if looking && self.aide.sender().is_none() && self.aide.status.is_empty() {
            self.reach_aide(o);
        }
        if looking && self.aide.connected() && !std::mem::replace(&mut self.aide.stocked, true) {
            self.aide.ask("models.subscribe", json!({}), Ask::Stock);
            self.aide.ask("powers.subscribe", json!({}), Ask::Powers);
            // 别的程序也会往模型文件夹里下
            self.aide.ask("models.refresh", json!({}), Ask::Do("看本地模型"));
        }
        // 在这页时写在那一行上了
        if let Some(why) = self.aide.unfetched.take().filter(|_| !looking) {
            self.say(why);
        }
        // 模型装了、删了、换了默认：在线那段的列表也跟着变
        if std::mem::take(&mut self.aide.engines) {
            self.brain.look_models();
            self.brain.reask();
        }
    }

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
        h.turn = turn;
        self.aide.ask(method, params, Ask::Hunt(turn));
    }

    /// 填好了（回车、点「找」、换了从哪找）：写了量化档的直接下，全名字、网址看它有哪几档，别的按名字搜；空着是下得最多的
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
                return self.fetch_model(id, source);
            }
        }
        (h.found, h.open, h.tiers) = (None, None, None);
        // 没点过从哪找的不写：网关先看默认的那个，没有再看另一个
        let from = Some(h.source).filter(|s| !s.is_empty() && (h.picked || named.is_none()));
        if let Some(p) = self.page.as_mut() {
            p.scroll = 0.0;
        }
        match named {
            Some((id, _)) => self.ask_hunt("models.files", json!({ "id": id, "source": from })),
            None => self.ask_hunt("models.search", json!({ "query": text, "source": from })),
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

    fn follow_hunt(&mut self) {
        let Some((turn, result)) = self.aide.hunted.take() else { return };
        let Some(h) = self.hunting().filter(|h| h.turn == turn) else { return };
        match result {
            Ok(v) => h.told(&v),
            Err((code, e)) => {
                h.open = None;
                self.brain.page_error = if code == -32601 { "那台的助手程序太旧，还不能搜；写上量化档照样能下，如 Qwen/Qwen3-8B-GGUF:Q4_K_M".into() } else { e };
            }
        }
    }

    /// 下这个（组织/仓库[:量化档]）
    fn fetch_model(&mut self, id: &str, source: &str) {
        let mut params = json!({ "id": id });
        if !source.is_empty() {
            params["source"] = json!(source);
        }
        self.aide.ask("models.download", params, Ask::Do("下模型"));
        self.back_to_list();
    }

    pub fn press_local(&mut self, hit: Hit) -> bool {
        let (method, params, what) = match hit {
            Hit::Fetch => {
                self.brain.page_error.clear();
                let mut p = Page::new(Kind::Fetch(Hunt::default()));
                p.fields = vec![Composer::new(&mut self.text.fs, 14.0)];
                self.sheet(p);
                self.hunt();
                return true;
            }
            Hit::TunePower(i) => {
                if let Some(id) = self.local_list("powers").get(i).and_then(|p| p["id"].as_str()) {
                    self.sheet(Page::new(Kind::Tune(id.into(), 0.0)));
                }
                return true;
            }
            Hit::Tune(i, k) => {
                let Some(p) = self.tuned() else { return true };
                let Some(o) = list(&p, "options").get(i).filter(|o| chosen(o) != Some(k)) else { return true };
                ("powers.setOption", json!({ "id": p["id"], "key": o["key"], "value": o["choices"][k]["value"] }), "改选项")
            }
            Hit::HuntFrom(ms) => {
                if let Some(h) = self.hunting() {
                    (h.source, h.picked) = (if ms { "modelScope" } else { "huggingFace" }, true);
                    self.hunt();
                }
                return true;
            }
            Hit::HuntOpen(i) => {
                self.look_tiers(i);
                return true;
            }
            Hit::HuntGet(i) => {
                let Some(h) = self.hunting() else { return true };
                let (Some(m), Some(t)) = (h.open.and_then(|k| h.found.as_ref()?.get(k)), h.tiers.as_ref().and_then(|t| t.get(i))) else { return true };
                let (id, source) = (whole(m, t), h.source);
                self.fetch_model(&id, source);
                return true;
            }
            Hit::StopFetch(i) | Hit::RetryFetch(i) => {
                let Some(d) = self.local_list("downloads").get(i).cloned() else { return true };
                let method = if matches!(hit, Hit::RetryFetch(_)) { "models.retry" } else { "models.cancel" };
                (method, json!({ "id": d["id"] }), "下模型")
            }
            Hit::UseLocal(i) => {
                let Some(m) = self.local_list("local").get(i).cloned() else { return true };
                let chat = !matches!(m["kind"].as_str(), Some("image" | "video"));
                self.say(match (chat, self.aide.stock["chatAvailable"] == true) {
                    (true, true) => "新对话默认用它了".into(),
                    (true, false) => "先装「本地大模型」，装好就能用".into(),
                    _ => "以后在那台生成时用它".into(),
                });
                ("models.use", json!({ "id": m["id"], "kind": m["kind"] }), "换模型")
            }
            Hit::DropLocal(i) => {
                self.unconfirm();
                let Some(m) = self.local_list("local").get(i).cloned() else { return true };
                ("models.delete", json!({ "id": m["id"], "source": m["source"] }), "删模型")
            }
            Hit::GetPower(i) | Hit::StopPower(i) | Hit::SwitchPower(i) | Hit::DropPower(i) => {
                let Some(p) = self.local_list("powers").get(i).cloned() else { return true };
                let mut params = json!({ "id": p["id"] });
                match hit {
                    Hit::GetPower(_) => ("powers.install", params, "装能力"),
                    Hit::StopPower(_) => ("powers.cancel", params, "取消"),
                    Hit::DropPower(_) => {
                        self.unconfirm();
                        ("powers.uninstall", params, "删能力")
                    }
                    _ => {
                        params["enabled"] = json!(p["enabled"] == false);
                        ("powers.setEnabled", params, "开关")
                    }
                }
            }
            _ => return false,
        };
        self.aide.ask(method, params, Ask::Do(what));
        true
    }

    /// 两段一共多高
    pub fn local_height(&self) -> f32 {
        let tall = |n: usize| if n == 0 { 34.0 } else { n as f32 * ROW };
        PART * 2.0 + tall(self.local_list("downloads").len() + self.local_list("local").len()) + tall(self.local_list("powers").len()) + 20.0
    }

    pub fn draw_local(&mut self, x: f32, mut y: f32, w: f32, confirm: Option<usize>, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let shown = |y: f32| y + ROW > clip[1] && y < clip[3];
        let (downloads, local, powers) = (self.local_list("downloads"), self.local_list("local"), self.local_list("powers"));
        let asked = !self.aide.stock.is_null();
        self.words("本地模型", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        if asked {
            self.buttons(x + w, y + 8.0, &[("下载模型", look::TINT, Hit::Fetch)], clip, quads);
        } else if self.aide.absent() {
            self.buttons(x + w, y + 8.0, &[("装上助手", look::TINT, Hit::AideInstall)], clip, quads);
        }
        y += PART;
        if downloads.is_empty() && local.is_empty() {
            let note = if asked { "还没有。下在那台机器上，不联网也能用；已经在魔搭、Hugging Face 缓存里的会自己列出来".into() } else if self.aide.absent() { "模型由助手来下、来跑：先装上它".into() } else { self.aide_note() };
            self.words(&note, 12.5, false, x, y, w, clip, look::FAINT);
            y += 34.0;
        }
        self.card([x, y, w, (downloads.len() + local.len()) as f32 * ROW], ROW, clip, quads);
        for (i, d) in downloads.iter().enumerate() {
            if shown(y) {
                let (line, bad) = going(d);
                let all: &[(&str, u32, Hit)] = if bad { &[("再试", look::TINT, Hit::RetryFetch(i)), ("算了", look::FILL3, Hit::StopFetch(i))] } else { &[("取消", look::FILL3, Hit::StopFetch(i))] };
                let id = d["id"].as_str().unwrap_or("").to_string();
                self.draw_row(x, y, w, &id, ("", look::DIM), (&line, if bad { look::RED } else { look::FAINT }), false, true, all, clip, quads);
            }
            y += ROW;
        }
        let room = Room::of(&self.aide.stock["machine"]);
        for (i, m) in local.iter().enumerate() {
            if shown(y) {
                let (tag, line, big, make) = about(m, room);
                let sure = confirm == Some(LOCAL + i);
                let mut all = vec![(make, look::FILL3, Hit::UseLocal(i)), ("删掉…", look::FILL3, Hit::Confirm(LOCAL + i))];
                all.retain(|b| !b.0.is_empty());
                if sure {
                    all = vec![("删掉文件", look::RED_BG, Hit::DropLocal(i)), ("留着", look::FILL3, Hit::Unconfirm)];
                }
                let name = m["name"].as_str().unwrap_or("").to_string();
                self.draw_row(x, y, w, &name, (tag, look::DIM), (&line, if big { look::AMBER } else { look::FAINT }), false, sure, &all, clip, quads);
            }
            y += ROW;
        }

        self.words("本地能力", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        if self.aide.connected() {
            self.buttons(x + w, y + 8.0, &[("看图、画图、语音用哪个", look::FILL3, Hit::Abilities)], clip, quads);
        }
        y += PART;
        if powers.is_empty() {
            let error = self.aide.powers["indexError"].as_str().unwrap_or("").to_string();
            let note = match () {
                _ if !self.aide.connected() => self.aide_note(),
                _ if self.aide.powers.is_null() || self.aide.powers["refreshing"] == true => "正在看那台能装哪些…".into(),
                _ if error.is_empty() => "没有给那种机器的".into(),
                _ => format!("列不出来：{error}"),
            };
            self.words(&note, 12.5, false, x, y, w, clip, look::FAINT);
        }
        self.card([x, y, w, powers.len() as f32 * ROW], ROW, clip, quads);
        for (i, p) in powers.iter().enumerate() {
            if shown(y) {
                let (tag, line, bad) = power(p);
                let installed = p["installedVersion"].as_str().is_some_and(|v| !v.is_empty());
                let (off, sure, getting) = (p["enabled"] == false, confirm == Some(POWERS + i), p["status"] == "downloading");
                let mut all = Vec::new();
                if sure {
                    all.extend([("删掉", look::RED_BG, Hit::DropPower(i)), ("留着", look::FILL3, Hit::Unconfirm)]);
                } else if getting {
                    all.push(("取消", look::FILL3, Hit::StopPower(i)));
                } else if !installed {
                    all.push((if bad { "再试" } else { "装上" }, look::TINT, Hit::GetPower(i)));
                } else {
                    if p["updateAvailable"] == true {
                        all.push(("更新", look::TINT, Hit::GetPower(i)));
                    }
                    if !off && !list(p, "options").is_empty() {
                        all.push(("选项", look::FILL3, Hit::TunePower(i)));
                    }
                    all.extend([(if off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchPower(i)), ("删掉…", look::FILL3, Hit::Confirm(POWERS + i))]);
                }
                let name = p["title"].as_str().unwrap_or("").to_string();
                self.draw_row(x, y, w, &name, (&tag, look::DIM), (&line, if bad { look::RED } else { look::FAINT }), off, sure || getting || !installed, &all, clip, quads);
            }
            y += ROW;
        }
    }

    /// 在改选项的那项能力
    fn tuned(&self) -> Option<Value> {
        let Some(Kind::Tune(id, _)) = self.page.as_ref().map(|p| &p.kind) else { return None };
        self.local_list("powers").into_iter().find(|p| p["id"] == json!(id))
    }

    pub fn draw_tune(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let p = self.tuned().unwrap_or_default();
        let title = format!("{}的选项", p["title"].as_str().unwrap_or("这项能力"));
        let (x, w, top) = self.draw_head(area, 640.0, &title, "存在那台机器上，和 Friday 用的是同一份", quads);
        let bottom = area[1] + area[3] - 12.0;
        let clip = [area[0], top, area[0] + area[2], bottom];
        let options = list(&p, "options");
        if options.is_empty() {
            let note = if self.aide.connected() { "没有能改的了".into() } else { self.aide_note() };
            self.words(&note, 13.0, false, x, top, w, clip, look::FAINT);
        }
        // 上回画了多高，按它滚
        let high = match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Tune(_, high)) => *high,
            _ => 0.0,
        };
        let from = top - self.scrolled(top, bottom, high);
        let mut y = from;
        for (i, o) in options.iter().enumerate() {
            self.words(o["title"].as_str().unwrap_or(""), 14.0, true, x, y, w, clip, look::INK);
            y += 26.0;
            for line in wrap(o["detail"].as_str().unwrap_or(""), 12.5, w) {
                self.words(&line, 12.5, false, x, y, w, clip, look::DIM);
                y += 19.0;
            }
            y += 8.0;
            let (now, mut bx) = (chosen(o), x);
            for (k, c) in list(o, "choices").iter().enumerate() {
                let label = c["title"].as_str().map_or_else(|| c["value"].to_string(), str::to_string);
                let lw = self.text.label(&label, 13.0, false, None).1 + 22.0;
                if bx > x && bx + lw > x + w {
                    (bx, y) = (x, y + 34.0);
                }
                let r = self.button_in(bx, y, &label, if now == Some(k) { look::TINT } else { look::FILL2 }, look::INK, Hit::Tune(i, k), clip, quads);
                self.picked(r, now == Some(k));
                bx += r[2] + 6.0;
            }
            y += 56.0;
        }
        if let Some(Kind::Tune(_, high)) = self.page.as_mut().map(|p| &mut p.kind) {
            *high = y - from;
        }
    }

    pub fn draw_fetch(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "下载模型", "GGUF 格式的，下在大脑那台机器上。点开一个看有哪几档：越小越省内存，越大越准", quads);
        self.draw_field(0, [x, y, w - 36.0, 36.0], "搜名字，如 qwen3 8b；也能贴 组织/仓库 或网页地址", NO_CLIP, quads);
        self.buttons(x + w, y + 4.0, &[("找", look::TINT, Hit::SavePage)], NO_CLIP, quads);
        // 借出来画，画完放回去
        let Some(h) = self.hunting().map(std::mem::take) else { return };
        let hf = h.source == "huggingFace";
        let bg = |on: bool| if on { look::TINT } else { look::FILL2 };
        let r = self.button(x, y + 46.0, "魔搭", bg(!hf), look::INK, Hit::HuntFrom(true), quads);
        self.picked(r, !hf);
        let r = self.button(x + r[2] + 6.0, y + 46.0, "Hugging Face", bg(hf), look::INK, Hit::HuntFrom(false), quads);
        self.picked(r, hf);
        if h.found.as_ref().is_some_and(|f| f.len() > 1) {
            self.text_right("下得多的在前，最多 30 个", x + w, y + 51.0, NO_CLIP, look::FAINT);
        }
        let top = self.draw_page_error(x, y + 88.0, w);
        let bottom = area[1] + area[3] - 12.0;
        let clip = [area[0], top, area[0] + area[2], bottom];
        let found = h.found.as_deref().unwrap_or_default();
        if found.is_empty() && self.brain.page_error.is_empty() {
            self.words(if h.found.is_none() { "正在找…" } else { "没有叫这个的，换个词试试" }, 13.0, false, x, top, w, clip, look::FAINT);
        }
        let room = Room::of(&self.aide.stock["machine"]);
        let has = |list: &[Value], id: &str| list.iter().any(|m| m["id"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(id)));
        let (local, going) = (self.local_list("local"), self.local_list("downloads"));
        let mut ry = top - self.scrolled(top, bottom, h.height() + 12.0);
        for (i, m) in found.iter().enumerate() {
            let open = h.open == Some(i);
            if ry + ROW > top && ry < bottom {
                let (owner, name) = m["id"].as_str().and_then(|id| id.split_once('/')).unwrap_or_default();
                let tag = match m["kind"].as_str() {
                    Some("image") => "生图",
                    Some("video") => "生视频",
                    Some("multimodal") => "能看图",
                    Some("other") => "不能聊天",
                    _ => "",
                };
                let line = m["downloads"].as_u64().map_or(owner.to_string(), |n| format!("{owner} · {}", times(n)));
                self.hit_in([x, ry, w, ROW], clip, Hit::HuntOpen(i));
                self.draw_row(x, ry, w, name, (tag, look::DIM), (&line, look::FAINT), false, open, &[(if open { "收起" } else { "选档" }, look::FILL3, Hit::HuntOpen(i))], clip, quads);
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
                    if inside(r, self.mouse.0, self.mouse.1) && self.mouse.1 > top {
                        quads.push(Quad::new(r[0], r[1], r[2], r[3], rgba(look::FILL2, 1.0), 6.0, clip));
                    }
                    let state = if has(&local, &id) { "已经下了" } else if has(&going, &id) { "正在下" } else { "" };
                    let (line, big) = tier(t, room);
                    let left = if state.is_empty() {
                        self.buttons(x + w - 4.0, ry + 4.0, &[("下载", if t["suggested"] == true && !big && !h.warns() { look::TINT } else { look::FILL3 }, Hit::HuntGet(k))], clip, quads)
                    } else {
                        self.text_right(state, x + w - 14.0, ry + 9.0, clip, look::DIM);
                        x + w - 80.0
                    };
                    let quant = t["quant"].as_str().filter(|q| !q.is_empty()).unwrap_or("只有一档");
                    self.words(quant, 13.0, false, x + 34.0, ry + 8.0, 130.0, clip, look::INK);
                    self.words(&line, 12.0, false, x + 170.0, ry + 9.0, left - x - 180.0, clip, if big { look::AMBER } else { look::FAINT });
                }
                ry += TIER;
            }
        }
        if let Some(now) = self.hunting() {
            *now = h;
        }
    }
}

/// 要下的全名：组织/仓库[:量化档]
fn whole(m: &Value, t: &Value) -> String {
    let id = m["id"].as_str().unwrap_or("");
    match t["quant"].as_str().unwrap_or("") {
        "" => id.into(),
        quant => format!("{id}:{quant}"),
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
        assert_eq!((h.source, h.height()), ("huggingFace", 2.0 * ROW));
        h.open = Some(1);
        assert_eq!(h.height(), 2.0 * ROW + TIER);
        h.told(&json!({ "source": "huggingFace", "id": "a/c", "files": [{ "quant": "Q4_K_M" }, { "quant": "Q8_0" }] }));
        assert_eq!((h.found.as_ref().unwrap().len(), h.height()), (2, 2.0 * ROW + 2.0 * TIER));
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
        let tall = h.height();
        h.told(&json!({ "id": "a/b", "files": [{ "quant": "Q8_0" }], "cannotRun": "不认识" }));
        assert_eq!(h.height(), tall + TIER);
        assert_eq!((times(9999), times(484_881)), ("下过 9999 次".into(), "下过 48 万次".into()));
    }

    #[test]
    fn says_how_things_are() {
        let m = json!({ "id": "a/b:Q4", "source": "modelScope", "sizeBytes": 5_u64 << 30, "kind": "text", "hasVision": true });
        assert_eq!(about(&m, Room(16 << 30, 0)), ("能看图", "5.0 GB · a/b · 魔搭".into(), false, "设为默认"));
        assert!(about(&m, Room(4 << 30, 0)).2 && !about(&m, Room(4 << 30, 8 << 30)).2);
        let mut odd = m.clone();
        odd["cannotRun"] = json!("不认识（x）");
        assert_eq!(about(&odd, Room(4 << 30, 0)).1, "不认识（x） · 5.0 GB · a/b · 魔搭");
        assert_eq!(going(&json!({ "running": true, "completed": 1048576, "total": 4194304 })).0, "25% · 1 MB / 4 MB");
        assert_eq!(going(&json!({ "running": false, "error": "没有这一档" })), ("没下成：没有这一档".into(), true));
        let order = powers(&json!([{ "id": "devices" }, { "id": "x", "detail": "d" }, { "id": "llm", "detail": "很长" }]));
        assert_eq!(order.iter().map(|p| p["detail"].as_str().unwrap()).collect::<Vec<_>>(), ["用那台机器的显卡跑下好的模型", "d"]);
        let o = json!({ "value": 4, "choices": [{ "value": 0 }, { "value": 4.0 }] });
        assert_eq!((chosen(&o), chosen(&json!({ "value": "x", "choices": [{ "value": "off" }] })), chosen(&json!({}))), (Some(1), None, None));
        let p = json!({ "title": "本地语音", "detail": "听写", "status": "installed", "installedVersion": "0.4", "latestVersion": "0.5", "updateAvailable": true });
        assert_eq!(power(&p), ("0.4，有 0.5".into(), "听写".into(), false));
        assert_eq!(power(&json!({ "status": "notInstalled", "installedVersion": "", "downloadSizeText": "1.2 GB", "detail": "听写" })).1, "1.2 GB · 听写");
    }
}
