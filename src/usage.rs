//! 模型那家服务还剩多少（同 Friday）：选模型的那个外框上，用掉的部分从左往右描实；停上去浮出额度、余额的进度条；菜单里写在模型名字下面。
//! 查的是 edith-friday（`services.usage`，密钥不出那台），没装助手的不显示。怎么写、哪些算用完和 Friday 一样。
//! 百炼的套餐用密钥查不了，要登录它的控制台：在这台的浏览器里确认，令牌存进那台的密钥库。
//! Claude 的余额没有接口可查，写这个月和今天花了多少：要另填一把管理员密钥。

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::brain::{Model, parse_iso, tokens};
use crate::gfx::{NO_CLIP, Quad, rgba, rim};
use crate::pages::Kind;
use crate::text::Src;
use crate::{Opts, Pref, State, look, when};

/// 多久之内不再问（用完了的一会儿就再问）
const FRESH: Duration = Duration::from_secs(300);
const FRESH_WARNING: Duration = Duration::from_secs(60);
/// 正用着的那家：在干活时隔这么久、一轮做完和鼠标停上去时至少隔这么久
const BUSY: Duration = Duration::from_secs(30);
const NOW: Duration = Duration::from_secs(10);
/// 只有余额的按这么多算满（剩 5 元 = 用了 95%），货币不换算
const FULL_BALANCE: f64 = 100.0;
/// 浮条多宽
const WIDE: f32 = 264.0;

/// 哪家：接口地址、密钥叫什么
type Key = (String, String);

#[derive(Default)]
pub struct Usage {
    asked: HashMap<Key, Instant>,
    /// 在问的
    asking: HashSet<Key>,
    /// 那头回的（report、observed）
    seen: HashMap<Key, Value>,
    /// 输入框下面写着的模型是哪家
    shown: Option<Key>,
    /// 写着的是替谁顶着的：那个叫什么、是哪家（它恢复了要换回来，接着问）、歇到几点
    stands: Option<(String, Key, i64)>,
    /// 查到它恢复了
    back: bool,
    /// 上回看时是哪家、那段在不在干活
    was: (Option<Key>, bool),
    /// 鼠标停在哪个模型上：哪家、模型名、服务的地址
    over: Option<(Key, String, String)>,
    /// 在浏览器里登录控制台：哪家、令牌存成什么名字、等着的令牌
    signing: Option<(Key, String, Receiver<Result<String, String>>)>,
    /// 刚登录好的：马上再问
    again: Option<Key>,
}

/// 外框上画的
#[derive(Debug, PartialEq, Clone)]
pub struct Meter {
    /// 用掉的部分 0–1
    pub used: f64,
    /// 用了八成以上
    pub warn: bool,
    /// 用完了时名字后面写的：「15:20 恢复」「额度用完」「余额不足」
    pub note: String,
}

/// 浮条里的一条：上面的字、填多少、该不该提醒、下面的字
#[derive(Debug, PartialEq)]
struct Bar {
    label: String,
    fill: f64,
    warn: bool,
    below: String,
}

impl Bar {
    fn tall(&self) -> f32 {
        32.0 + if self.below.is_empty() { 0.0 } else { 17.0 }
    }
}

fn bars_h(all: &[Bar], low: &[(String, bool)]) -> f32 {
    all.iter().map(Bar::tall).sum::<f32>() + low.len() as f32 * 17.0 + if low.is_empty() { 0.0 } else { 4.0 }
}

/// 能问的才有
fn key(m: &Model) -> Option<Key> {
    (!m.secret.is_empty() || m.url.starts_with("power://")).then(|| (m.url.clone(), m.secret.clone()))
}

impl Usage {
    /// 该问的（同一家的几个模型只问一次）：within 之内问过的不再问
    fn due(&mut self, keys: impl Iterator<Item = Key>, within: Duration) -> Vec<Key> {
        let mut out = Vec::new();
        for k in keys {
            let out_of = self.seen.get(&k).is_some_and(|v| meter(v, now()).is_some_and(|m| !m.note.is_empty()));
            let fresh = if out_of { within.min(FRESH_WARNING) } else { within };
            if !self.asking.contains(&k) && self.asked.get(&k).is_none_or(|at| at.elapsed() > fresh) {
                self.asked.insert(k.clone(), Instant::now());
                self.asking.insert(k.clone());
                out.push(k);
            }
        }
        out
    }

    pub fn stands(&mut self, chosen: Option<&Model>) {
        self.stands = chosen.and_then(|m| Some((m.title.clone(), key(m)?, m.standin.as_ref()?.1)));
    }

    pub fn told(&mut self, k: Key, v: Option<&Value>) {
        self.asking.remove(&k);
        let Some(mut v) = v.cloned() else { return };
        self.back |= self.stands.as_ref().is_some_and(|s| s.1 == k) && ran_out(&v, now()).is_none() && v["report"].is_object();
        // 这一次没查成、要登录：上次查到的还算数
        if v["report"].is_null() && (v["error"].is_string() || v["consoleLogin"].is_string() || v["adminKey"]["state"] == "refused") && let Some(old) = self.seen.get(&k) {
            v["report"] = old["report"].clone();
        }
        self.seen.insert(k, v);
    }

    /// 令牌存好了（没存成也一样）：再问一次
    pub fn signed_in(&mut self, k: Key) {
        // 用同一把密钥的别的套餐，用的也是这个令牌
        let seen = &self.seen;
        self.asked.retain(|a, _| *a != k && !seen.get(a).is_some_and(|v| v["consoleLogin"].is_string()));
        self.asking.remove(&k);
        self.again = Some(k);
    }

    /// 存好了一把密钥：查花费等着的就是它，马上再问
    pub fn refilled(&mut self, name: &str) {
        let of = self.seen.iter().find(|(_, v)| v["adminKey"]["secret"] == name).map(|(k, _)| k.clone());
        of.into_iter().for_each(|k| self.signed_in(k));
    }

    /// 打开了设置里的模型：刚才没问过的都再问一次
    pub fn refresh(&mut self) {
        self.asked.retain(|_, at| at.elapsed() < NOW);
    }

    /// 连接断了：在问的不会回了
    pub fn hang_up(&mut self) {
        self.asking.clear();
    }

    fn get(&self, m: &Model) -> Option<&Value> {
        self.seen.get(&key(m)?)
    }

    /// 名字下面那一句（菜单、设置里的模型）、该不该提醒
    pub fn says(&self, m: &Model) -> (String, bool) {
        let Some(v) = self.get(m) else { return Default::default() };
        let why = if self.signing(m) { Some("等浏览器里确认…".into()) } else { trouble(v) };
        match (line(v, now()), why) {
            // 上次查到的还写着，要登录的另外说一句
            (Some((l, warn)), Some(why)) if v["consoleLogin"].is_string() || v["adminKey"].is_object() => (format!("{l} · {why}"), warn),
            (l, why) => l.or(why.map(|w| (w, false))).unwrap_or_default(),
        }
    }

    pub fn of(&self, m: &Model) -> String {
        self.says(m).0
    }

    pub fn signing(&self, m: &Model) -> bool {
        self.signing.as_ref().is_some_and(|(k, ..)| key(m).as_ref() == Some(k))
    }

    /// 要登录控制台、要另填密钥才查得到的：按钮上的字
    pub fn sign_in(&self, m: &Model) -> Option<&'static str> {
        let v = self.get(m)?;
        if v["adminKey"]["secret"].is_string() {
            return Some(if v["adminKey"]["state"] == "refused" { "换管理员密钥" } else { "填管理员密钥" });
        }
        let v = Some(v).filter(|v| v["console"]["origin"].is_string())?;
        Some(if v["consoleLogin"].as_str()? == "expired" { "重新登录百炼控制台" } else { "登录百炼控制台" })
    }

    pub fn meter(&self, m: &Model) -> Option<Meter> {
        meter(self.get(m)?, now())
    }
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// 是不是同一家服务的：接口地址、密钥都一样
pub fn same_shop(a: &Model, b: &Model) -> bool {
    a.url.trim_end_matches('/') == b.url.trim_end_matches('/') && a.secret == b.secret
}

/// 交给 Claude Code 做的
pub const CLAUDE_CODE: &str = "power://claudecode";

/// 接口地址里的那台：「api.deepseek.com」
pub fn host(url: &str) -> &str {
    match url.strip_prefix("power://") {
        Some("claudecode") => "Claude Code",
        Some("llm") => "本地",
        Some(name) => name,
        None => url.split('/').nth(2).unwrap_or(""),
    }
}

/// 常见的几家叫什么、标记上写什么、什么底色（同 Friday）
const SHOPS: [(&str, &str, &str, u32); 32] = [
    ("aliyuncs.com", "阿里云百炼", "百炼", 0xFF6A00),
    ("qianwenaiapi.com", "阿里云百炼", "百炼", 0xFF6A00),
    ("volces.com", "火山方舟", "方舟", 0x1664FF),
    ("deepseek.com", "DeepSeek", "DS", 0x4D6BFE),
    ("moonshot.cn", "Kimi", "Kimi", 0x7B61FF),
    ("moonshot.ai", "Kimi", "Kimi", 0x7B61FF),
    ("kimi.com", "Kimi", "Kimi", 0x7B61FF),
    ("bigmodel.cn", "智谱", "GLM", 0x2F6BFF),
    ("z.ai", "智谱", "GLM", 0x2F6BFF),
    ("baidubce.com", "百度千帆", "文心", 0x2932E1),
    ("tencent.com", "腾讯混元", "混元", 0x0052D9),
    ("minimaxi.com", "MiniMax", "MiniMax", 0xFF4D4F),
    ("minimax.io", "MiniMax", "MiniMax", 0xFF4D4F),
    ("stepfun.com", "阶跃星辰", "Step", 0x005CFF),
    ("lingyiwanwu.com", "零一万物", "Yi", 0x00B37E),
    ("xf-yun.com", "讯飞星火", "星火", 0x1A6DFF),
    ("baichuan-ai.com", "百川智能", "百川", 0xFF7A00),
    ("siliconflow.cn", "硅基流动", "硅基", 0x7C3AED),
    ("ppinfra.com", "PPIO 派欧云", "PPIO", 0x0EA5E9),
    ("openai.com", "OpenAI", "OpenAI", 0x10A37F),
    ("anthropic.com", "Claude", "Claude", 0xD97757),
    ("googleapis.com", "Gemini", "Gemini", 0x4285F4),
    ("x.ai", "xAI Grok", "Grok", 0x3A3A3C),
    ("mistral.ai", "Mistral", "Mistral", 0xFA520F),
    ("groq.com", "Groq", "Groq", 0xF55036),
    ("together.xyz", "Together AI", "Together", 0x0F6FFF),
    ("fireworks.ai", "Fireworks AI", "Fireworks", 0x6720FF),
    ("perplexity.ai", "Perplexity", "Pplx", 0x20808D),
    ("cohere.ai", "Cohere", "Cohere", 0x39594D),
    ("cohere.com", "Cohere", "Cohere", 0x39594D),
    ("openrouter.ai", "OpenRouter", "Router", 0x6467F2),
    ("huggingface.co", "Hugging Face", "HF", 0xFFD21E),
];

fn known(at: &str) -> Option<&'static (&'static str, &'static str, &'static str, u32)> {
    SHOPS.iter().find(|shop| at.strip_suffix(shop.0).is_some_and(|rest| rest.is_empty() || rest.ends_with('.')))
}

/// 这家的标记：写什么、什么底色；不认得的取地址里的头两个字母，没有底色
pub fn mark(url: &str) -> (String, Option<u32>) {
    match url.strip_prefix("power://") {
        Some("claudecode") => return ("Claude".into(), Some(0xD97757)),
        Some("llm") => return ("本地".into(), Some(0x6E6E73)),
        _ => {}
    }
    if let Some((.., word, tint)) = known(host(url)) {
        return (word.to_string(), Some(*tint));
    }
    match shop(url).as_str() {
        "Ollama" => ("Ollama".into(), Some(0x6E6E73)),
        "LM Studio" => ("LM".into(), Some(0x4F46E5)),
        at => {
            // 「api.example.com」取 example
            let parts: Vec<&str> = at.split(':').next().unwrap_or("").split('.').collect();
            let word = if parts.iter().all(|p| p.parse::<u8>().is_ok()) { parts[parts.len() - 1] } else { parts[parts.len().saturating_sub(2)] };
            (word.chars().take(2).collect::<String>().to_uppercase(), None)
        }
    }
}

/// 哪家服务，写给人看的；套餐的地址后面写明是套餐，不认得的写那台的名字
pub fn shop(url: &str) -> String {
    let at = host(url);
    match at.split_once(':') {
        Some(("127.0.0.1" | "localhost", "11434")) => return "Ollama".into(),
        Some(("127.0.0.1" | "localhost", "1234")) => return "LM Studio".into(),
        _ => {}
    }
    let Some((_, name, ..)) = known(at) else { return at.into() };
    let plan = if url.contains("token-plan") { " Token Plan" } else if url.contains("coding") { " Coding Plan" } else { "" };
    format!("{name}{plan}")
}

impl State {
    /// 写着的那家换了、一轮做完、鼠标停上去时问；模型菜单开着时几家都问（没连着助手就先连）
    pub fn follow_usage(&mut self, o: &Opts) {
        if !self.brain.manage {
            return;
        }
        let listed = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Models));
        let menu = listed || self.menu.as_ref().is_some_and(|m| matches!(m.pref, Pref::Engine | Pref::For(_)));
        if !self.aide.connected() {
            self.aide.usage.hang_up();
            if menu && self.aide.status.is_empty() {
                self.reach_aide(o);
            }
            return;
        }
        self.follow_console();
        let busy = self.brain.current().is_some_and(|id| self.brain.busy(id));
        let usage = &mut self.aide.usage;
        let mine = usage.shown.clone();
        let (was, was_busy) = std::mem::replace(&mut usage.was, (mine.clone(), busy));
        let again = usage.again.take();
        if std::mem::take(&mut usage.back) {
            self.brain.look_models();
        }
        let mut due = usage.due(again.into_iter(), FRESH);
        if was != mine {
            due.extend(usage.due(mine.into_iter(), FRESH));
        } else if busy || was_busy {
            due.extend(usage.due(mine.into_iter(), if busy { BUSY } else { NOW }));
        }
        let rested = usage.stands.as_ref().map(|s| s.1.clone());
        due.extend(usage.due(rested.into_iter(), if busy { BUSY } else { FRESH_WARNING }));
        if let Some((k, ..)) = usage.over.clone() {
            due.extend(usage.due(std::iter::once(k), NOW));
        }
        if menu {
            due.extend(usage.due(self.brain.models.iter().filter_map(key), FRESH));
        }
        for (url, secret) in due {
            // 不认得的地址当中转服务问问看（多半是 one-api 那类），不认就没有
            let params = json!({ "baseURL": url, "secretName": secret, "custom": true });
            self.aide.ask("services.usage", params, Ask::Usage(url, secret));
        }
    }

    /// 登录那家的控制台：这台的浏览器里打开，等它把令牌发回来；Claude 的是填一把管理员密钥
    pub fn sign_in_console(&mut self, m: &Model) {
        if let Some(name) = self.aide.usage.get(m).and_then(|v| v["adminKey"]["secret"].as_str()).map(str::to_string) {
            self.menu = None;
            if !self.in_sheet() {
                self.open_tab(crate::settings::Tab::Models);
            }
            return self.edit_secret(name);
        }
        let Some((k, v)) = key(m).and_then(|k| Some((k.clone(), &self.aide.usage.seen.get(&k)?["console"]))) else { return };
        let (Some(origin), Some(name)) = (v["origin"].as_str(), v["secret"].as_str()) else { return };
        match crate::signin::console(origin) {
            Ok((page, rx)) => {
                self.aide.usage.signing = Some((k, name.to_string(), rx));
                crate::open_url(&page);
            }
            Err(e) => self.say(format!("没登录成：{e}")),
        }
    }

    /// 不等了
    pub fn leave_console(&mut self) {
        self.aide.usage.signing = None;
    }

    /// 令牌来了就存进那台的密钥库（助手的程序存，也是它查）
    fn follow_console(&mut self) {
        let Some((k, name, rx)) = &self.aide.usage.signing else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => self.wake_by(Instant::now() + Duration::from_millis(250)),
            Ok(Ok(token)) => {
                let (k, params) = (k.clone(), json!({ "name": name, "value": token }));
                self.aide.usage.signing = None;
                if self.aide.act("secrets.set", params, Ask::Console(k.0.clone(), k.1.clone())) {
                    self.aide.usage.asking.insert(k);
                }
            }
            end => {
                self.aide.usage.signing = None;
                if let Ok(Err(e)) = end {
                    self.say(e);
                }
            }
        }
    }

    /// 选模型的那个外框：淡淡一圈，用掉的部分从左往右描实，八成以上、用完了是橙的
    pub fn draw_meter(&mut self, r: [f32; 4], meter: Option<&Meter>, quads: &mut Vec<Quad>) {
        let mut ring = |color, right: f32| quads.push(Quad { line: 1.5, ..Quad::fill(r, color, r[3] / 2.0, [r[0] - 1.0, r[1] - 1.0, right, r[1] + r[3] + 1.0]) });
        ring(look::faded(0.14), r[0] + r[2] + 1.0);
        if let Some(m) = meter.filter(|m| m.used > 0.0) {
            ring(if m.warn { look::AMBER } else { look::faded(0.5) }, r[0] + r[2] * m.used as f32);
        }
    }

    /// 输入框下面写着的模型：鼠标停在上面就记着，浮条由 draw_tip 画。问不了还剩多少的回 false
    pub fn hover_usage(&mut self, m: &Model, r: [f32; 4]) -> bool {
        self.aide.usage.shown = key(m);
        let Some(k) = key(m).filter(|_| self.brain.manage && self.aide.linked()) else { return false };
        if self.over(r) {
            self.tip = Some((String::new(), r));
            self.aide.usage.over = Some((k, self.brain.model_name(m), shop(&m.url)));
        }
        true
    }

    /// 没停在模型上了
    pub fn leave_usage(&mut self) {
        self.aide.usage.over = None;
    }

    /// 一家的额度画在菜单上面：几条进度，要说明的（查不了的没有）
    fn shop_usage(&self, m: &Model, room: f32) -> (Vec<Bar>, Vec<(String, bool)>) {
        let Some(k) = key(m).filter(|_| self.aide.linked()) else { return Default::default() };
        let (at, asking) = (now(), self.aide.usage.asking.contains(&k));
        let Some(v) = self.aide.usage.seen.get(&k) else { return (Vec::new(), if asking { vec![("正在查…".into(), false)] } else { Vec::new() }) };
        let all = bars(v, at);
        let mut low: Vec<(String, bool)> = line(v, at).filter(|_| all.is_empty() || ran_out(v, at).is_some()).into_iter().collect();
        low.extend(spent_more(v).map(|t| (t, false)));
        low.extend(if self.aide.usage.signing(m) { Some("等浏览器里确认…".into()) } else { trouble(v) }.map(|t| (t, false)));
        (all, low.into_iter().flat_map(|(t, warn)| crate::wrap(&t, 11.5, room).into_iter().map(move |t| (t, warn))).collect())
    }

    pub fn shop_usage_h(&self, m: &Model, room: f32) -> f32 {
        let (all, low) = self.shop_usage(m, room);
        if all.is_empty() && low.is_empty() { 0.0 } else { bars_h(&all, &low) + 12.0 }
    }

    pub fn draw_shop_usage(&mut self, m: &Model, [x, y, room]: [f32; 3], quads: &mut Vec<Quad>) {
        let (all, low) = self.shop_usage(m, room);
        self.draw_bars(&all, &low, [x, y, room], quads);
        let y = y + bars_h(&all, &low) + 4.0;
        quads.push(Quad::fill([x, y, room, 1.0], look::FILL3, 0.0, NO_CLIP));
    }

    fn draw_bars(&mut self, all: &[Bar], low: &[(String, bool)], [x, mut y, room]: [f32; 3], quads: &mut Vec<Quad>) {
        for b in all {
            self.words(&b.label, 12.0, false, x, y, room, NO_CLIP, if b.warn { look::AMBER } else { look::INK });
            quads.push(Quad::new(x, y + 18.0, room, 6.0, rgba(look::FILL3, 1.0), 3.0, NO_CLIP));
            if b.fill > 0.0 {
                quads.push(Quad::new(x, y + 18.0, (room * b.fill as f32).max(6.0), 6.0, rgba(if b.warn { look::AMBER } else { look::SOFT }, 1.0), 3.0, NO_CLIP));
            }
            if !b.below.is_empty() {
                self.words(&b.below, 11.0, false, x, y + 27.0, room, NO_CLIP, look::DIM);
            }
            y += b.tall();
        }
        for (t, warn) in low {
            self.words(t, 11.5, false, x, y + 2.0, room, NO_CLIP, if *warn { look::AMBER } else { look::DIM });
            y += 17.0;
        }
        // 倒计时跟着走
        if all.iter().any(|b| !b.below.is_empty()) {
            self.wake_by(Instant::now() + Duration::from_secs(1));
        }
    }

    /// 浮条：模型、哪家，几条进度，上次什么时候查的
    pub fn draw_usage(&mut self, r: [f32; 4], w: f32, quads: &mut Vec<Quad>) {
        let Some((k, name, host)) = self.aide.usage.over.clone() else { return };
        let (at, asking, v) = (now(), self.aide.usage.asking.contains(&k), self.aide.usage.seen.get(&k).cloned().unwrap_or_default());
        let all = bars(&v, at);
        // 画成条的不再写一遍
        let mut below: Vec<(String, bool)> = line(&v, at).filter(|_| all.is_empty() || ran_out(&v, at).is_some()).into_iter().collect();
        below.extend(spent_more(&v).map(|t| (t, false)));
        if let Some((chosen, _, until)) = &self.aide.usage.stands {
            below.push((format!("{chosen} 额度用完了，先用着这个，{} 再用回它", clock(*until)), false));
        }
        let fetched = time(&v["report"]["fetchedAt"]).map(|t| format!("{} 查的", clock(t)));
        let more = if v["consoleLogin"] == "expired" { "。密钥里存上阿里云的 ALIBABA_CLOUD_ACCESS_KEY_ID、ALIBABA_CLOUD_ACCESS_KEY_SECRET 就自动续上" } else { "" };
        match (asking, trouble(&v)) {
            (true, _) => below.push(("正在查…".into(), false)),
            (false, why) => below.extend(why.map(|t| t + more).into_iter().chain(fetched).map(|t| (t, false))),
        }
        if below.iter().all(|l| l.0.contains("先用着这个")) && all.is_empty() {
            below.push(("这家查不到余额和用量".into(), false));
        }
        let room = WIDE - 28.0;
        let heads = [(self.text.label(&name, 13.0, true, Some(room)), look::INK), (self.text.label(&host, 11.5, false, Some(room)), look::DIM)];
        let low = below.into_iter().flat_map(|(t, warn)| crate::wrap(&t, 11.5, room).into_iter().map(move |t| (t, warn))).collect::<Vec<_>>();
        let h = 58.0 + bars_h(&all, &low);
        // 浮在上面；上面放不下时往下
        let x = (r[0] + (r[2] - WIDE) / 2.0).clamp(6.0, (w - WIDE - 6.0).max(6.0));
        let y = if r[1] - 6.0 - h > 6.0 { r[1] - 6.0 - h } else { r[1] + r[3] + 6.0 };
        let panel = [x, y, WIDE, h];
        quads.push(rim(panel, self.scale(), 10.0, NO_CLIP));
        quads.push(Quad::fill(panel, look::FILL1, 10.0, NO_CLIP));
        let (x, mut y) = (x + 14.0, y + 11.0);
        for ((k, _, h), color) in heads {
            self.text.push(Src::Label(k), x, y, NO_CLIP, color);
            y += h + 1.0;
        }
        y += 7.0;
        self.draw_bars(&all, &low, [x, y, room], quads);
        if asking {
            self.wake_by(Instant::now() + Duration::from_secs(1));
        }
    }

    /// 过了重置的时间，外框自己变
    pub fn wake_for_reset(&mut self, m: &Model) {
        let at = now();
        // 顶着的到点了，写回原来那个
        let standins = self.brain.models.iter().filter_map(|m| m.standin.as_ref()).map(|s| s.1);
        if let Some(until) = standins.filter(|t| *t > at).min() {
            self.wake_by(Instant::now() + Duration::from_secs((until - at) as u64 + 1));
        }
        let Some(v) = self.aide.usage.get(m) else { return };
        let resets = v["report"]["windows"].as_array().into_iter().flatten().map(|w| &w["resetAt"]).chain([&v["observed"]["resumeAt"]]);
        if let Some(next) = resets.filter_map(time).filter(|t| *t > at).min() {
            self.wake_by(Instant::now() + Duration::from_secs((next - at) as u64 + 1));
        }
    }
}

/// 停在那儿等恢复：什么时候再试（秒）。等网、等服务的没有「几点」，好了就接着做（at 是几时开始等的）
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rest {
    pub at: i64,
    pub lack: Lack,
}

/// 等的是什么：额度、用成过的服务连不上了、它说自己忙不过来
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lack {
    Quota,
    Network,
    Service,
}

const OFFLINE: &str = "在等网络，通了接着做";
const SWAMPED: &str = "模型服务忙，好了接着做";

impl Rest {
    /// 大脑报的等什么（usage / balance / network / busy）、等到几点
    pub fn of(kind: &Value, at: &Value) -> Option<Rest> {
        let lack = match kind.as_str() {
            Some("network") => Lack::Network,
            Some("busy") => Lack::Service,
            _ => Lack::Quota,
        };
        Some(Rest { at: crate::brain::parse_iso(at.as_str()?), lack })
    }

    pub fn words(self) -> String {
        match self.lack {
            Lack::Quota => format!("等额度，{} 再试", clock(self.at)),
            Lack::Network => OFFLINE.into(),
            Lack::Service => SWAMPED.into(),
        }
    }

    /// 派出去的几个这样，前面接「N 个子智能体」
    pub fn team(self) -> String {
        if self.lack == Lack::Service { "在等模型服务，好了接着做".into() } else { self.words() }
    }
}

/// 几个里停在那儿的有几个；有等额度的先说它，最早什么时候再试
pub fn foremost(all: impl Iterator<Item = Rest> + Clone) -> Option<(usize, Rest)> {
    Some((all.clone().count(), all.clone().filter(|r| r.lack == Lack::Quota).min().or(all.min())?))
}

/// 这句里已经写着在等什么
pub fn waits(text: &str) -> bool {
    ["等额度", OFFLINE, SWAMPED].iter().any(|w| text.contains(w))
}

/// 今天的只写几点
pub fn clock(t: i64) -> String {
    when::clock(t, when::today()).trim_start_matches("今天 ").to_string()
}

/// 还有多久：只写两级，后一级是 0 的不写
pub fn countdown(left: i64) -> String {
    let pair = |big: i64, unit: &str, small: i64, less: &str| if small > 0 { format!("{big} {unit} {small} {less}") } else { format!("{big} {unit}") };
    match left.max(0) {
        s @ 86400.. => pair(s / 86400, "天", s % 86400 / 3600, "小时"),
        s @ 3600.. => pair(s / 3600, "小时", s % 3600 / 60, "分"),
        s @ 60.. => pair(s / 60, "分", s % 60, "秒"),
        s => format!("{s} 秒"),
    }
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn time(v: &Value) -> Option<i64> {
    v.as_str().map(parse_iso)
}

/// 一段额度用了多少（0–1）；过了重置时间的算还没用
fn used(w: &Value, now: i64) -> Option<f64> {
    let limit = number(&w["limit"]).filter(|l| *l > 0.0);
    let part = match (number(&w["remainingPercent"]), limit, number(&w["remaining"]), number(&w["used"])) {
        (Some(percent), ..) => 1.0 - percent / 100.0,
        (_, Some(limit), Some(left), _) => 1.0 - left / limit,
        (_, Some(limit), _, Some(used)) => used / limit,
        _ => return None,
    };
    Some(if time(&w["resetAt"]).is_some_and(|t| t <= now) { 0.0 } else { part.clamp(0.0, 1.0) })
}

fn money(amount: f64, currency: &str) -> String {
    match currency {
        "CNY" => format!("¥{amount:.2}"),
        "USD" | "" => format!("${amount:.2}"),
        other => format!("{amount:.2} {other}"),
    }
}

/// 算得出用了多少的几段：叫什么、什么时候重置（过了的不算）、用了多少
fn windows(report: &Value, now: i64) -> Vec<(&str, Option<i64>, f64)> {
    let all = report["windows"].as_array().into_iter().flatten();
    all.filter_map(|w| Some((w["title"].as_str()?, time(&w["resetAt"]).filter(|t| *t > now), used(w, now)?))).collect()
}

/// 用得最多的两段，照原来的先后
fn most<T: Copy>(all: &[(T, Option<i64>, f64)]) -> Vec<(T, Option<i64>, f64)> {
    let mut order: Vec<usize> = (0..all.len()).collect();
    order.sort_by(|a, b| all[*b].2.total_cmp(&all[*a].2));
    order.truncate(2);
    order.sort();
    order.into_iter().map(|i| all[i]).collect()
}

/// 请求时碰上了额度用完、余额不足，之后还没成功过，也没查到已经恢复：是不是余额、什么时候恢复
fn ran_out(v: &Value, now: i64) -> Option<(bool, Option<i64>)> {
    let (report, seen) = (&v["report"], &v["observed"]);
    let out = time(&seen["quotaAt"]).filter(|t| time(&seen["okAt"]).is_none_or(|ok| ok <= *t))?;
    let balance = seen["quotaKind"] == "balance";
    let all = windows(report, now);
    let back = if balance {
        report["available"] == true || report["available"] != false && number(&report["balances"][0]["amount"]).is_some_and(|n| n > 0.0)
    } else {
        !all.is_empty() && all.iter().all(|w| w.2 < 1.0)
    };
    let resume = time(&seen["resumeAt"]);
    (!back && (balance || resume.map_or(now - out < 7 * 86400, |t| t > now))).then_some((balance, resume))
}

/// 外框上画的：几段额度取用得最多的那段，只有余额的按 100 算满
fn meter(v: &Value, now: i64) -> Option<Meter> {
    let full = |note: String| Some(Meter { used: 1.0, warn: true, note });
    let again = |t: Option<i64>| t.map_or("额度用完".into(), |t| format!("{} 恢复", clock(t)));
    let report = &v["report"];
    if let Some((balance, resume)) = ran_out(v, now) {
        return full(if balance { "余额不足".into() } else { again(resume) });
    }
    if report["available"] == false {
        return full("余额不足".into());
    }
    let part = match windows(report, now).into_iter().max_by(|a, b| a.2.total_cmp(&b.2)) {
        Some((_, reset, used)) if used >= 1.0 => return full(again(reset)),
        Some((.., used)) => used,
        None => match number(&report["balances"][0]["amount"])? {
            left if left <= 0.0 => return full("余额不足".into()),
            left => (1.0 - left / FULL_BALANCE).clamp(0.0, 1.0),
        },
    };
    Some(Meter { used: part, warn: part >= 0.8, note: String::new() })
}

/// 浮条里的：额度填用掉的，余额填剩的
fn bars(v: &Value, now: i64) -> Vec<Bar> {
    let report = &v["report"];
    let mut all: Vec<Bar> = most(&windows(report, now))
        .into_iter()
        .map(|(title, reset, used)| Bar {
            label: format!("{title} · 已用 {}%", (used * 100.0).round()),
            fill: used,
            warn: used >= 0.8,
            below: reset.map_or(String::new(), |t| format!("{}后重置", countdown(t - now))),
        })
        .collect();
    let b = &report["balances"][0];
    if let Some(left) = number(&b["amount"]) {
        let currency = b["currency"].as_str().unwrap_or("");
        let gift = number(&b["granted"]).filter(|g| *g > 0.0 && *g < left);
        let fill = (left / FULL_BALANCE).clamp(0.0, 1.0);
        let below = gift.map_or(String::new(), |g| format!("其中赠送 {}", money(g, currency)));
        all.push(Bar { label: format!("余额 {}", money(left, currency)), fill, warn: fill <= 0.2 || report["available"] == false, below });
    }
    all
}

/// 没查成是怎么回事
fn trouble(v: &Value) -> Option<String> {
    match v["adminKey"]["state"].as_str() {
        Some("refused") => return Some("管理员密钥不对，或者没有查花费的权限".into()),
        Some(_) => return Some("填上管理员密钥才看得到花了多少".into()),
        None => {}
    }
    match v["consoleLogin"].as_str() {
        Some("expired") => Some("百炼控制台的登录过期了（两天一过期）".into()),
        Some(_) => Some("登录百炼控制台才看得到还剩多少".into()),
        None => {
            let e = v["error"].as_str()?.split_whitespace().collect::<Vec<_>>().join(" ");
            Some(format!("查不到余额和用量：{}", if e.chars().count() > 80 { e.chars().take(80).chain(['…']).collect() } else { e }))
        }
    }
}

/// 只说得出花了多少的（Claude）：用了多少、数据到什么时候
fn spent_more(v: &Value) -> Option<String> {
    let report = &v["report"];
    let used = tokens(number(&report["tokensThisMonth"])? as u64);
    let times = number(&report["requestsThisMonth"]).unwrap_or(0.0);
    let until = time(&report["dataUntil"]).map_or("还没有出数".into(), |t| format!("数据到 {}，会晚几小时", clock(t)));
    Some(format!("本月 {used} token，{times} 次请求；{until}。余额只在 Claude 控制台的账单页上看得到"))
}

/// 菜单里那一句、是不是该提醒
fn line(v: &Value, now: i64) -> Option<(String, bool)> {
    let report = &v["report"];
    match ran_out(v, now) {
        Some((true, _)) => return Some(("余额不足，充值后恢复".into(), true)),
        Some((_, resume)) => return Some((resume.map_or("额度用完了".into(), |t| format!("额度用完，{} 恢复", clock(t))), true)),
        None => {}
    }
    let windows = windows(report, now);
    if let Some((title, reset, _)) = windows.iter().find(|w| w.2 >= 1.0) {
        let reset = reset.map_or(String::new(), |t| format!("，{} 重置", clock(t)));
        return Some((format!("{title}用完了{reset}"), true));
    }
    if !windows.is_empty() {
        let said = most(&windows).into_iter().map(|(title, _, used)| {
            let space = if title.ends_with(|c: char| c.is_ascii_alphabetic()) { " " } else { "" };
            format!("{title}{space}剩 {}%", ((1.0 - used) * 100.0).round())
        });
        return Some((said.collect::<Vec<_>>().join(" · "), false));
    }
    if let Some(warning) = report["warnings"][0].as_str() {
        return Some((warning.into(), true));
    }
    let mut parts = Vec::new();
    let mut short = report["available"] == false;
    let balance = &report["balances"][0];
    let currency = balance["currency"].as_str().unwrap_or("");
    if let Some(amount) = number(&balance["amount"]) {
        parts.push(format!("余额 {}", money(amount, currency)));
        if let Some(owed) = number(&balance["owed"]).filter(|n| *n > 0.0) {
            parts.push(format!("欠费 {}", money(owed, currency)));
            short = true;
        }
    } else if let Some(spent) = number(&report["spent"]) {
        parts.push(format!("累计已用 {}", money(spent, "USD")));
    } else if let Some(month) = number(&report["spentThisMonth"]) {
        let today = number(&report["spentToday"]).map_or(String::new(), |n| format!(" · 今天 {}", money(n, "USD")));
        parts.push(format!("本月已花 {}{today}", money(month, "USD")));
    }
    if report["available"] == false {
        parts.push("不够调用了".into());
    }
    (!parts.is_empty()).then(|| (parts.join("，"), short))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_left() {
        let words = |kind: &str| Rest::of(&json!(kind), &json!("2026-12-28T08:00:00Z")).map(|r| (r.words(), r.team())).unwrap();
        assert_eq!(words("busy"), ("模型服务忙，好了接着做".into(), "在等模型服务，好了接着做".into()));
        assert_eq!(words("network").0, words("network").1);
        assert!(words("usage").0.starts_with("等额度，") && waits(&words("busy").0) && !waits("看目录"));
        let now = parse_iso("2026-12-22T04:00:00Z");
        let say = |v: Value| line(&v, now);
        assert_eq!(say(json!({ "supported": false, "observed": {} })), None);
        assert_eq!(say(json!({ "report": { "balances": [{ "amount": 12.3, "currency": "CNY" }], "windows": [], "available": true } })), Some(("余额 ¥12.30".into(), false)));
        assert_eq!(say(json!({ "report": { "balances": [{ "amount": 0.0, "currency": "CNY", "owed": 1.5 }], "windows": [], "available": false } })), Some(("余额 ¥0.00，欠费 ¥1.50，不够调用了".into(), true)));
        // 三段里用得最多的两段；过了重置时间的算没用
        let windows = json!([{ "title": "5 小时", "remainingPercent": 40.0 }, { "title": "每周", "limit": 10, "used": 10, "resetAt": "2026-12-22T03:00:00Z" }, { "title": "tokens", "limit": 200, "remaining": 150 }]);
        assert_eq!(say(json!({ "report": { "windows": windows, "balances": [] } })), Some(("5 小时剩 40% · tokens 剩 75%".into(), false)));
        let (text, bad) = say(json!({ "report": { "windows": [{ "title": "每周", "remainingPercent": 0, "resetAt": "2026-12-25T03:00:00Z" }] } })).unwrap();
        assert!(bad && text.starts_with("每周用完了，") && text.ends_with("重置"), "{text}");
        // 请求时碰上的：后来成功过、或者查到又有了，就不算
        let out = |extra: Value| {
            let mut v = json!({ "observed": { "quotaAt": "2026-12-22T03:00:00Z", "quotaKind": "balance" } });
            v["observed"].as_object_mut().unwrap().extend(extra["observed"].as_object().cloned().unwrap_or_default());
            v["report"] = extra["report"].clone();
            say(v)
        };
        assert_eq!(out(json!({})), Some(("余额不足，充值后恢复".into(), true)));
        assert_eq!(out(json!({ "observed": { "okAt": "2026-12-22T03:30:00Z" } })), None);
        assert_eq!(out(json!({ "report": { "balances": [{ "amount": 5, "currency": "USD" }] } })), Some(("余额 $5.00".into(), false)));
        assert_eq!(out(json!({ "observed": { "quotaKind": "usage" } })), Some(("额度用完了".into(), true)));
    }

    #[test]
    fn frame_and_bars() {
        let now = parse_iso("2026-12-22T04:00:00Z");
        let see = |v: Value| meter(&v, now).map(|m| ((m.used * 100.0).round(), m.warn, m.note));
        let money = |n: f64| json!({ "report": { "balances": [{ "amount": n, "currency": "CNY", "granted": 2.0 }] } });
        // 只有余额的按 100 算满：剩得越少描得越多
        assert_eq!((see(money(110.0)), see(money(60.0))), (Some((0.0, false, "".into())), Some((40.0, false, "".into()))));
        assert_eq!((see(money(5.0)), see(money(0.0))), (Some((95.0, true, "".into())), Some((100.0, true, "余额不足".into()))));
        let plan = json!({ "report": { "windows": [{ "title": "5 小时", "remainingPercent": 38.0, "resetAt": "2026-12-22T06:15:00Z" }, { "title": "每周", "remainingPercent": 90 },
            { "title": "每月", "remainingPercent": 60 }], "balances": [{ "amount": 12.0, "currency": "USD" }] } });
        assert_eq!(see(plan.clone()), Some((62.0, false, "".into())));
        let shown: Vec<_> = bars(&plan, now).into_iter().map(|b| (b.label, (b.fill * 100.0).round(), b.warn, b.below)).collect();
        let bar = |l: &str, n: f64, warn: bool, below: &str| (l.to_string(), n, warn, below.to_string());
        assert_eq!(shown, [bar("5 小时 · 已用 62%", 62.0, false, "2 小时 15 分后重置"), bar("每月 · 已用 40%", 40.0, false, ""), bar("余额 $12.00", 12.0, true, "")]);
        assert_eq!(bars(&money(60.0), now)[0].below, "其中赠送 ¥2.00");
        let full = json!({ "report": { "windows": [{ "title": "每周", "remainingPercent": 0 }] } });
        assert_eq!((see(full), see(json!({ "report": null })), see(json!({ "report": { "available": false } }))), (Some((100.0, true, "额度用完".into())), None, Some((100.0, true, "余额不足".into()))));
        assert_eq!([countdown(90061), countdown(7200), countdown(270), countdown(0)], ["1 天 1 小时", "2 小时", "4 分 30 秒", "0 秒"]);
        assert_eq!((host("https://api.deepseek.com/v1"), host("power://claudecode")), ("api.deepseek.com", "Claude Code"));
    }

    #[test]
    fn asks_each_service_once() {
        let m = |id: &str, url: &str, secret: &str| Model { id: id.into(), url: url.into(), secret: secret.into(), ..Default::default() };
        let models = [m("1", "https://a", "A"), m("2", "https://a", "A"), m("3", "https://b", ""), m("4", "power://claudecode", "")];
        let mut u = Usage::default();
        let all = || models.iter().filter_map(key);
        assert_eq!(u.due(all(), FRESH).len(), 2);
        // 在问的、刚问过的不再问
        assert!(u.due(all(), Duration::ZERO).is_empty() && u.due(all(), FRESH).is_empty());
        u.told(("https://a".into(), "A".into()), Some(&json!({ "report": { "balances": [{ "amount": 1, "currency": "CNY" }] } })));
        assert_eq!((u.of(&models[1]), u.of(&models[2])), ("余额 ¥1.00".into(), String::new()));
        // 这回没查成：留着上次的
        u.told(("https://a".into(), "A".into()), Some(&json!({ "error": "超时" })));
        u.told(("https://a".into(), "A".into()), None);
        assert_eq!(u.of(&models[0]), "余额 ¥1.00");
        // 从没查成过的写原因
        u.told(("power://claudecode".into(), String::new()), Some(&json!({ "error": "连不上\n 它" })));
        assert_eq!(u.of(&models[3]), "查不到余额和用量：连不上 它");
    }

    #[test]
    fn asks_for_the_admin_key() {
        let m = Model { url: "https://api.anthropic.com/v1".into(), secret: "ANTHROPIC_API_KEY".into(), ..Default::default() };
        let (mut u, k) = (Usage::default(), key(&m).unwrap());
        let lacks = |state: &str| json!({ "adminKey": { "state": state, "secret": "ANTHROPIC_ADMIN_KEY" }, "observed": {} });
        u.told(k.clone(), Some(&lacks("missing")));
        assert_eq!((u.sign_in(&m), u.of(&m).as_str()), (Some("填管理员密钥"), "填上管理员密钥才看得到花了多少"));
        u.refilled("OTHER");
        assert!(u.again.is_none());
        u.refilled("ANTHROPIC_ADMIN_KEY");
        assert_eq!(u.again.take(), Some(k.clone()));
        let report = json!({ "spentThisMonth": 12.3456, "spentToday": 1.2, "tokensThisMonth": 5590800, "requestsThisMonth": 4210, "dataUntil": "2026-12-25T04:02:11Z" });
        u.told(k.clone(), Some(&json!({ "report": report })));
        assert_eq!((u.sign_in(&m), u.of(&m).as_str(), u.meter(&m)), (None, "本月已花 $12.35 · 今天 $1.20", None));
        let more = spent_more(u.get(&m).unwrap()).unwrap();
        assert!(more.contains("4210 次请求") && more.contains("数据到"), "{more}");
        // 后来不认了：上次查到的留着，说一句
        u.told(k, Some(&lacks("refused")));
        assert_eq!((u.sign_in(&m), u.of(&m).as_str()), (Some("换管理员密钥"), "本月已花 $12.35 · 今天 $1.20 · 管理员密钥不对，或者没有查花费的权限"));
    }

    #[test]
    fn asks_to_sign_in() {
        let m = Model { url: "https://coding.dashscope.aliyuncs.com/v1".into(), secret: "K".into(), ..Default::default() };
        let (mut u, k) = (Usage::default(), key(&m).unwrap());
        let console = json!({ "origin": "https://bailian.console.aliyun.com", "secret": "K_CONSOLE_TOKEN" });
        let told = |u: &mut Usage, v: Value| u.told(k.clone(), Some(&v));
        assert_eq!(u.sign_in(&m), None);
        told(&mut u, json!({ "consoleLogin": "missing", "console": console }));
        assert_eq!((u.sign_in(&m), u.of(&m).as_str()), (Some("登录百炼控制台"), "登录百炼控制台才看得到还剩多少"));
        // 旧的网关没说去哪登录：只写一句
        told(&mut u, json!({ "consoleLogin": "missing" }));
        assert_eq!((u.sign_in(&m), u.of(&m).is_empty()), (None, false));
        told(&mut u, json!({ "report": { "windows": [{ "title": "每月", "remainingPercent": 70 }] } }));
        assert_eq!((u.sign_in(&m), u.of(&m).as_str()), (None, "每月剩 70%"));
        // 过期了：上次查到的留着
        told(&mut u, json!({ "consoleLogin": "expired", "console": console }));
        assert_eq!((u.sign_in(&m), u.of(&m).as_str()), (Some("重新登录百炼控制台"), "每月剩 70% · 百炼控制台的登录过期了（两天一过期）"));
        assert!(u.meter(&m).is_some());
        // 登录好了：刚问过也马上再问
        assert_eq!((u.due([k.clone()].into_iter(), FRESH).len(), u.due([k.clone()].into_iter(), FRESH).len()), (1, 0));
        u.signed_in(k.clone());
        let again = u.again.take();
        assert_eq!(u.due(again.into_iter(), FRESH), [k]);
    }
}
