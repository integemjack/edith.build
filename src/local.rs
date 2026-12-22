//! 设置 › 模型 下面的两段：下在大脑那台的本地模型（下、设成默认、删），和跑它们、念话听写用的本地能力（装、更新、关、删）。
//! 都是 edith-friday 管的（`models.*`、`powers.*`，和 Friday 是同一份），走助手那条连接。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::composer::Composer;
use crate::gfx::{NO_CLIP, Quad};
use crate::pages::{Kind, Page};
use crate::{Hit, Opts, State, look};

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

/// 下好的一个：小标记、第二行、要不要标红、能怎么用（按钮上的字）
fn about(m: &Value, memory: u64, gpus: bool) -> (&'static str, String, bool, &'static str) {
    let s = |key: &str| m[key].as_str().unwrap_or("");
    let bytes = m["sizeBytes"].as_u64().unwrap_or(0);
    let (tag, make) = match s("kind") {
        "image" => ("生图", "用它生图"),
        "video" => ("生视频", "用它生视频"),
        "other" => ("不能聊天", ""),
        _ if m["hasVision"] == true => ("能看图", "设为默认"),
        _ => ("", "设为默认"),
    };
    let big = memory > 0 && !gpus && bytes > memory;
    let from = s("id").split(':').next().unwrap_or("");
    let mut all = vec![size(bytes), from.to_string(), if s("source") == "huggingFace" { "Hugging Face" } else { "魔搭" }.into()];
    if big {
        all.insert(0, format!("比那台的内存（{}）大，会很慢", size(memory)));
    }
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
        let looking = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Models { .. } | Kind::Fetch));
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

    /// 填好了要下哪个
    pub fn fetch_model(&mut self) {
        let text = self.page.as_ref().and_then(|p| p.fields.first()).map_or("", |f| f.text.trim()).to_string();
        if text.is_empty() {
            return;
        }
        let Some((id, source)) = wanted(&text) else {
            self.brain.page_error = "认不出来：要像 Qwen/Qwen3-8B-GGUF，或者魔搭、Hugging Face 上那个模型的网址".into();
            return;
        };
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
                let mut p = Page::new(Kind::Fetch);
                p.fields = vec![Composer::new(&mut self.text.fs, 14.0)];
                self.sheet(p);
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
        }
        y += PART;
        if downloads.is_empty() && local.is_empty() {
            let note = if asked { "还没有。下在那台机器上，不联网也能用；已经在魔搭、Hugging Face 缓存里的会自己列出来".into() } else { self.aide_note() };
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
        let memory = self.aide.stock["machine"]["memory"].as_u64().unwrap_or(0);
        let gpus = self.aide.stock["machine"]["gpus"].as_array().is_some_and(|g| !g.is_empty());
        for (i, m) in local.iter().enumerate() {
            if shown(y) {
                let (tag, line, big, make) = about(m, memory, gpus);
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
                    all.extend([(if off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchPower(i)), ("删掉…", look::FILL3, Hit::Confirm(POWERS + i))]);
                }
                let name = p["title"].as_str().unwrap_or("").to_string();
                self.draw_row(x, y, w, &name, (&tag, look::DIM), (&line, if bad { look::RED } else { look::FAINT }), off, sure || getting || !installed, &all, clip, quads);
            }
            y += ROW;
        }
    }

    pub fn draw_fetch(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "下载模型", "GGUF 格式的，下在大脑那台机器上；没写从哪下的走魔搭", quads);
        self.draw_field(0, [x, y, w, 36.0], "如 Qwen/Qwen3-8B-GGUF，或者网页地址", NO_CLIP, quads);
        self.words("不写量化档就挑 Q4_K_M；要别的写在后面，如 Qwen/Qwen3-8B-GGUF:Q8_0", 12.0, false, x, y + 46.0, w, NO_CLIP, look::FAINT);
        let r = self.button(x, y + 74.0, "下载", look::TINT, look::INK, Hit::SavePage, quads);
        self.button(x + r[2] + 8.0, y + 74.0, "取消", look::FILL2, look::SOFT, Hit::BackToList, quads);
        self.draw_page_error(x, y + 112.0, w);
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
    fn says_how_things_are() {
        let m = json!({ "id": "a/b:Q4", "source": "modelScope", "sizeBytes": 5_u64 << 30, "kind": "text", "hasVision": true });
        assert_eq!(about(&m, 16 << 30, false), ("能看图", "5.0 GB · a/b · 魔搭".into(), false, "设为默认"));
        assert!(about(&m, 4 << 30, false).2 && !about(&m, 4 << 30, true).2);
        assert_eq!(going(&json!({ "running": true, "completed": 1048576, "total": 4194304 })).0, "25% · 1 MB / 4 MB");
        assert_eq!(going(&json!({ "running": false, "error": "没有这一档" })), ("没下成：没有这一档".into(), true));
        let order = powers(&json!([{ "id": "devices" }, { "id": "x", "detail": "d" }, { "id": "llm", "detail": "很长" }]));
        assert_eq!(order.iter().map(|p| p["detail"].as_str().unwrap()).collect::<Vec<_>>(), ["用那台机器的显卡跑下好的模型", "d"]);
        let p = json!({ "title": "本地语音", "detail": "听写", "status": "installed", "installedVersion": "0.4", "latestVersion": "0.5", "updateAvailable": true });
        assert_eq!(power(&p), ("0.4，有 0.5".into(), "听写".into(), false));
        assert_eq!(power(&json!({ "status": "notInstalled", "installedVersion": "", "downloadSizeText": "1.2 GB", "detail": "听写" })).1, "1.2 GB · 听写");
    }
}
