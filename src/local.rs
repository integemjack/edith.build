//! 设置 › 模型 › 能力：下在大脑那台的本地模型（设成默认、删；下载是 hunt.rs），和跑它们、念话听写用的本地能力（装、更新、关、删，点开看详情）。
//! 都是 edith-friday 管的（`models.*`、`powers.*`，和 Friday 是同一份），走助手那条连接。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::composer::Composer;
use crate::gfx::Quad;
use crate::pages::{Kind, Page};
use crate::brain::{Job, Pref};
use crate::{Choice, Hit, Opts, State, look, wrap};

pub const ROW: f32 = crate::settings::ROW;
const PART: f32 = 46.0;

pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1048576.0;
    if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{mb:.0} MB") }
}

/// 那台放不放得下：内存、显存各多大（字节，没说的是 0）
#[derive(Clone, Copy)]
pub struct Room(pub u64, pub u64);

impl Room {
    pub fn of(machine: &Value) -> Room {
        let gpus = list(machine, "gpus").iter().filter_map(|g| g["memory"].as_u64()).sum();
        Room(machine["memory"].as_u64().unwrap_or(0), gpus)
    }

    /// 放不下、快占满了怎么说。系统和别的程序也要用内存，算七成（和 Friday 一样）
    pub fn tight(self, bytes: u64) -> Option<String> {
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

/// 能做什么，按 Friday 的叫法
fn does(p: &Value) -> String {
    let name = |c: &Value| match c.as_str().unwrap_or("") {
        "chat" => "对话（本地大模型）",
        "agentChat" => "交给它的智能体做",
        "transcription" => "听录音",
        "realtimeTranscription" => "实时听写",
        "speech" => "说话",
        "realtimeSpeech" => "边写边读",
        "speakerEmbedding" => "声纹",
        "voiceImport" => "导入音色",
        "voiceCloning" => "克隆音色",
        "imageGeneration" => "生图",
        "videoGeneration" => "生视频",
        other => other,
    }.to_string();
    list(p, "capabilities").iter().map(name).collect::<Vec<_>>().join("、")
}

/// 选着的是第几样
fn chosen(option: &Value) -> Option<usize> {
    let same = |a: &Value, b: &Value| a == b || a.as_f64().is_some_and(|a| b.as_f64() == Some(a));
    option["choices"].as_array()?.iter().position(|c| same(&c["value"], &option["value"]))
}

pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}

/// 没装的装上要下多少；那台的 Friday 里全有就一点不用下。还不知道是空的
pub fn to_get(p: &Value) -> String {
    match p["downloadSizeText"].as_str().unwrap_or("") {
        "" if p["status"] == "notInstalled" => "不用下载，Friday 里有".into(),
        "" => String::new(),
        size => format!("要下 {size}"),
    }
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
        "notInstalled" => (tag, [&*to_get(p), s("detail")].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · "), false),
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
        let looking = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Models | Kind::Fetch(_) | Kind::Tune(_)));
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

    pub fn press_local(&mut self, hit: Hit) -> bool {
        let (method, params, what) = match hit {
            Hit::Fetch => {
                self.brain.page_error.clear();
                let mut p = Page::new(Kind::Fetch(Default::default()));
                p.fields = vec![Composer::new(&mut self.text.fs, 14.0)];
                self.sheet(p);
                self.hunt();
                return true;
            }
            Hit::TunePower(i) => {
                if let Some(id) = self.local_list("powers").get(i).and_then(|p| p["id"].as_str()) {
                    self.sheet(Page::new(Kind::Tune(id.into())));
                }
                return true;
            }
            Hit::Tune(i, k) => {
                let Some(p) = self.tuned() else { return true };
                let Some(o) = list(&p, "options").get(i).filter(|o| chosen(o) != Some(k)) else { return true };
                ("powers.setOption", json!({ "id": p["id"], "key": o["key"], "value": o["choices"][k]["value"] }), "改选项")
            }
            Hit::PowersAgain => ("powers.refresh", json!({}), "看新版本"),
            Hit::RunPower(on) => {
                let Some(p) = self.tuned() else { return true };
                (if on { "powers.start" } else { "powers.stop" }, json!({ "id": p["id"] }), "启动、停下")
            }
            Hit::StopFetch(i) | Hit::RetryFetch(i) => {
                let Some(d) = self.local_list("downloads").get(i).cloned() else { return true };
                let method = if matches!(hit, Hit::RetryFetch(_)) { "models.retry" } else { "models.cancel" };
                (method, json!({ "id": d["id"] }), "下模型")
            }
            Hit::UseLocal(i) => {
                let Some(m) = self.local_list("local").get(i).cloned() else { return true };
                let chat = !matches!(m["kind"].as_str(), Some("image" | "video"));
                if self.aide.order("换模型", "models.use", json!({ "id": m["id"], "kind": m["kind"] })) {
                    // 跑它的「本地大模型」还没装的话，那头自己接着装
                    self.say(match (chat, self.aide.stock["chatAvailable"] == true) {
                        (true, true) => "新对话默认用它了".into(),
                        (true, false) => "新对话默认用它了；跑它的「本地大模型」还没装，正在装".into(),
                        _ => "以后在那台生成时用它".into(),
                    });
                }
                return true;
            }
            Hit::DropLocal(i) => {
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
        self.aide.tell(what, method, params);
        true
    }

    /// 设置 › 模型 › 能力
    pub fn draw_powers(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, clip) = self.draw_top(area, "", "装在大脑那台机器上，不联网也能用", &[], quads);
        let shown = |y: f32| y + ROW > clip[1] && y < clip[3];
        let tall = |n: usize| if n == 0 { 34.0 } else { n as f32 * ROW };
        let (downloads, local, powers) = (self.local_list("downloads"), self.local_list("local"), self.local_list("powers"));
        let mut y = clip[1] - self.scrolled(clip[1], clip[3], PART * 2.0 + tall(downloads.len() + local.len()) + tall(powers.len()) + 20.0);
        let asked = !self.aide.stock.is_null();
        self.words("本地模型", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        if asked {
            self.buttons(x + w, y + 8.0, &[("下载模型", look::TINT, Hit::Fetch)], clip, quads);
        }
        y += PART;
        if downloads.is_empty() && local.is_empty() {
            let note = if asked { "还没有。下在那台机器上，不联网也能用；已经在魔搭、Hugging Face 缓存里的会自己列出来".into() } else { self.aide_note() };
            self.draw_lack(&note, [x, y, w], clip, quads);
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
        // 新对话默认用着的那个
        let usual = self.brain.model_of(&self.brain.default_model).filter(|m| m.url == "power://llm").map_or(String::new(), |m| m.name.clone());
        for (i, m) in local.iter().enumerate() {
            if shown(y) {
                let (mut tag, line, big, mut make) = about(m, room);
                let used = !usual.is_empty() && m["id"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(&usual));
                if used {
                    (tag, make) = (if tag.is_empty() { "默认" } else { "默认 · 能看图" }, "");
                }
                let mut all = vec![(make, look::FILL3, Hit::UseLocal(i)), ("删掉", look::FILL3, Hit::DropLocal(i))];
                all.retain(|b| !b.0.is_empty());
                let name = m["name"].as_str().unwrap_or("").to_string();
                self.draw_row(x, y, w, &name, (tag, look::DIM), (&line, if big { look::AMBER } else { look::FAINT }), false, false, &all, clip, quads);
            }
            y += ROW;
        }

        // 没装：上面说过了，也没有能列的
        if self.aide.absent() {
            return;
        }
        let error = self.aide.powers["indexError"].as_str().unwrap_or("").to_string();
        let looking = self.aide.powers["refreshing"] == true;
        let lw = self.words("本地能力", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        if self.aide.known() {
            let left = self.buttons(x + w, y + 8.0, &[("看有没有新版本", look::FILL3, Hit::PowersAgain), ("看图、画图、语音用哪个", look::FILL3, Hit::Abilities)], clip, quads);
            let (note, color) = if looking { ("正在看有没有新版本…".into(), look::FAINT) } else if error.is_empty() { (String::new(), look::FAINT) } else { (format!("没查成：{error}"), look::AMBER) };
            if !powers.is_empty() {
                self.words(&note, 12.0, false, x + lw + 10.0, y + 15.0, left - x - lw - 22.0, clip, color);
            }
        }
        y += PART;
        if powers.is_empty() {
            let note = match () {
                _ if !self.aide.linked() && self.aide.powers.is_null() => self.aide_note(),
                _ if self.aide.powers.is_null() || looking => "正在看那台能装哪些…".into(),
                _ if error.is_empty() => self.aide.lacks().unwrap_or("没有给那种机器的").into(),
                _ => format!("列不出来：{error}"),
            };
            self.words(&note, 12.5, false, x, y, w, clip, look::FAINT);
        }
        self.card([x, y, w, powers.len() as f32 * ROW], ROW, clip, quads);
        for (i, p) in powers.iter().enumerate() {
            if shown(y) {
                let (tag, line, bad) = power(p);
                let installed = p["installedVersion"].as_str().is_some_and(|v| !v.is_empty());
                let (off, getting) = (p["enabled"] == false, p["status"] == "downloading");
                let mut all = Vec::new();
                if getting {
                    all.push(("取消", look::FILL3, Hit::StopPower(i)));
                } else if !installed {
                    all.push((if bad { "再试" } else { "装上" }, look::TINT, Hit::GetPower(i)));
                } else {
                    if p["updateAvailable"] == true {
                        all.push(("更新", look::TINT, Hit::GetPower(i)));
                    }
                    all.push((if off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchPower(i)));
                }
                let name = p["title"].as_str().unwrap_or("").to_string();
                self.hit_in([x + 4.0, y + 3.0, w - 8.0, ROW - 6.0], clip, Hit::TunePower(i));
                self.draw_row(x, y, w, &name, (&tag, look::DIM), (&line, if bad { look::RED } else { look::FAINT }), off, getting || !installed, &all, clip, quads);
            }
            y += ROW;
        }
        if let (Some(why), false) = (self.aide.lacks(), powers.is_empty()) {
            let why = format!("本地语音、大模型、生图没列：{why}");
            self.words(&why, 12.5, false, x, y + 8.0, w, clip, look::AMBER);
        }
    }

    /// 点开着的那项能力
    fn tuned(&self) -> Option<Value> {
        let Some(Kind::Tune(id)) = self.page.as_ref().map(|p| &p.kind) else { return None };
        self.local_list("powers").into_iter().find(|p| p["id"] == json!(id))
    }

    /// 能装的几种（显卡、处理器的）：哪一种、多大
    pub fn platform_offers(&self) -> (Vec<Choice>, String) {
        let p = self.tuned().unwrap_or_default();
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        let one = |t: &Value| (s(&t["id"]), s(&t["title"]), Some(t["size"].as_u64().unwrap_or(0)).filter(|b| *b > 0).map_or(String::new(), size));
        (list(&p, "targets").iter().map(one).collect(), s(&p["target"]))
    }

    /// 换一种：装着的重新下那一种，模型不用重下
    pub fn platform_assign(&mut self, target: &str) {
        if let Some(p) = self.tuned().filter(|p| p["target"] != target) {
            self.aide.tell("装能力", "powers.install", json!({ "id": p["id"], "target": target }));
        }
    }

    /// 一项能力的详情：在不在跑、哪一版、哪一种、它的选项
    pub fn draw_tune(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(p) = self.tuned() else {
            let note = self.aide_note();
            self.draw_top(area, "本地能力", &note, &[], quads);
            return;
        };
        let s = |key: &str| p[key].as_str().unwrap_or("");
        let i = self.local_list("powers").iter().position(|o| o["id"] == p["id"]).unwrap_or(0);
        let installed = !s("installedVersion").is_empty();
        let (off, status) = (p["enabled"] == false, s("status"));
        let getting = status == "downloading";
        let drop = [("删掉", look::FILL2, Hit::DropPower(i))];
        let (x, w, clip) = self.draw_top(area, s("title"), s("detail"), if installed && !getting { &drop } else { &[] }, quads);
        let (top, bottom) = (clip[1], clip[3]);
        let from = top - self.scrolled(top, bottom, self.page.as_ref().map_or(0.0, |p| p.high));
        let mut y = from;

        // 在不在跑
        let (color, about) = match status {
            "failed" => (look::RED, format!("没成：{}", s("error"))),
            "running" => (look::GREEN, s("statusText").to_string()),
            "installed" if off => (look::FAINT, "关着：不会自己启动，用到它的地方也不用它".into()),
            _ if !installed && !getting => (look::FAINT, ["还没装", &*to_get(&p)].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("，")),
            _ => (look::FAINT, s("statusText").to_string()),
        };
        let mut all = Vec::new();
        match status {
            "downloading" => all.push(("取消", look::FILL3, Hit::StopPower(i))),
            _ if !installed => all.push((if status == "failed" { "再试" } else { "装上" }, look::TINT, Hit::GetPower(i))),
            _ => {
                let running = matches!(status, "running" | "starting");
                if !off {
                    all.push((if running { "停下" } else { "启动" }, look::FILL3, Hit::RunPower(!running)));
                }
                all.push((if off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchPower(i)));
            }
        }
        let lines = if status == "failed" { wrap(&about, 11.5, w - 160.0) } else { vec![about] };
        self.card([x, y, w, ROW], ROW, clip, quads);
        self.draw_row(x, y, w, if installed { "用这项能力" } else { "装在那台机器上" }, ("", look::DIM), (lines.first().map_or("", String::as_str), color), off, true, &all, clip, quads);
        y += ROW + 6.0;
        for line in lines.iter().skip(1) {
            self.words(line, 12.0, false, x + 14.0, y, w - 28.0, clip, look::RED);
            y += 18.0;
        }

        // 哪一版、哪一种、能做什么
        self.words("关于它", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        y += PART;
        let newer = p["updateAvailable"] == true;
        let version = match () {
            _ if !installed => format!("最新的是 {}", s("latestVersion")),
            _ if newer => format!("装着 {}，有 {}", s("installedVersion"), s("latestVersion")),
            _ => format!("{}，是最新的", s("installedVersion")),
        };
        let targets = list(&p, "targets");
        let more = targets.iter().find(|t| t["id"] == p["target"]).and_then(|t| t["detail"].as_str()).unwrap_or("").to_string();
        let named = self.brain.models.iter().filter(|m| m.url.strip_prefix("power://") == Some(s("id"))).count();
        let mut rows: Vec<(&str, String, Vec<(&str, u32, Hit)>)> = vec![("版本", version, if newer && !getting { vec![("更新", look::TINT, Hit::GetPower(i))] } else { Vec::new() }), ("能做什么", does(&p), Vec::new())];
        if named > 0 {
            rows.push(("模型", format!("{named} 个，选模型时能挑到"), Vec::new()));
        }
        rows.retain(|r| !r.1.is_empty());
        let kinds = !s("targetTitle").is_empty();
        self.card([x, y, w, (rows.len() + kinds as usize) as f32 * ROW], ROW, clip, quads);
        for (name, about, all) in rows {
            self.draw_row(x, y, w, name, ("", look::DIM), (&about, look::FAINT), false, true, &all, clip, quads);
            y += ROW;
        }
        if kinds {
            let title = if more.is_empty() { s("targetTitle").to_string() } else { more };
            if targets.len() > 1 && !getting {
                self.draw_offer_row([x, y, w], "用哪种", &format!("{title}；换了要重新下，模型不用"), Pref::For(Job::Platform), clip, quads);
            } else {
                self.draw_row(x, y, w, "用哪种", ("", look::DIM), (&title, look::FAINT), false, false, &[], clip, quads);
            }
            y += ROW;
        }

        let options = list(&p, "options");
        if !options.is_empty() {
            let lw = self.words("选项", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
            self.words("改了它会重新启动", 12.0, false, x + lw + 10.0, y + 15.0, w - lw - 10.0, clip, look::FAINT);
            y += PART;
        }
        for (i, o) in options.iter().enumerate() {
            self.words(o["title"].as_str().unwrap_or(""), 14.0, false, x, y, w, clip, look::INK);
            y += 24.0;
            for line in wrap(o["detail"].as_str().unwrap_or(""), 12.0, w) {
                self.words(&line, 12.0, false, x, y, w, clip, look::DIM);
                y += 18.0;
            }
            let now = chosen(o);
            let names: Vec<String> = list(o, "choices").iter().map(|c| c["title"].as_str().map_or_else(|| c["value"].to_string(), str::to_string)).collect();
            let all: Vec<(&str, bool, Hit)> = names.iter().enumerate().map(|(k, n)| (n.as_str(), now == Some(k), Hit::Tune(i, k))).collect();
            y = self.picks(&all, [x, y + 6.0, w], clip, quads) + 8.0;
        }
        // 能力自己写的那段（列表里换成了一句短的）
        let whole = list(&self.aide.powers, "powers").iter().find(|o| o["id"] == p["id"]).and_then(|o| o["detail"].as_str()).unwrap_or("").to_string();
        if whole != s("detail") {
            self.words("说明", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
            y += PART - 6.0;
            for line in wrap(&whole, 12.5, w) {
                self.words(&line, 12.5, false, x, y, w, clip, look::DIM);
                y += 20.0;
            }
            y += 10.0;
        }
        if let Some(p) = self.page.as_mut() {
            p.high = y - from + 6.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(power(&json!({ "status": "notInstalled", "installedVersion": "", "downloadSizeText": "1.2 GB", "detail": "听写" })).1, "要下 1.2 GB · 听写");
        assert_eq!(power(&json!({ "status": "notInstalled", "installedVersion": "", "downloadSizeText": "", "detail": "听写" })).1, "不用下载，Friday 里有 · 听写");
        assert_eq!(to_get(&json!({ "status": "failed", "downloadSizeText": "" })), "");
    }
}
