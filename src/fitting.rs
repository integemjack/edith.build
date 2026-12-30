//! 要用的东西那台还没有：就地问一句，答应了就装上，装好接着做刚才那件事。不叫人自己去别的页找，也不会把助手打开。
//! - 点麦克风、「念出来」、跟助手说话：后台程序、本地语音（关着的打开），进度写在麦克风旁边
//! - 点麦克风时那台有能听录音的在线服务：也可以就用它，录音要发出去，每一家答应过一次才用
//! - 打了「/loop …」：后台程序，装好就把这句交给它
//! - 设置里归后台程序管的各页（定时任务、插件、钩子……）：那一行旁边就有「装上」（`draw_lack`）

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::gfx::Quad;
use crate::{Hit, Opts, State, look};

/// 为了什么要装
#[derive(Clone, PartialEq, Debug)]
pub enum Need {
    Voice,
    /// 点了麦克风；哪家在线服务也能听（空的是没有）、系统自带的为什么不行（空的是没有自带的）
    Listen(String, String),
    /// 点了麦克风，系统自带的就能听，只是没打开；哪家在线的同上，不打开系统的话接着问
    System(String),
    /// 哪段会话里打的「/loop …」
    Loop(String, String),
}

impl Need {
    fn speech(&self) -> bool {
        !matches!(self, Need::Loop(..))
    }

    /// 能用哪家在线的
    fn online(&self) -> Option<&String> {
        if let Need::Listen(by, _) = self { Some(by).filter(|by| !by.is_empty()) } else { None }
    }
}

/// 那头说做不了，是因为本地语音没装、关着
pub fn no_voice(why: &str) -> bool {
    why.contains("没装本地语音") || why.contains("「voice」还没安装") || why.contains("本地语音") && why.contains("被关掉了")
}

pub struct Fitting {
    need: Need,
    /// 在哪台装：换了机器就不等了（那边照样装完）
    host: String,
    /// 什么时候叫它取的能装哪些、看到它在取了；叫它装过（打开过）了、看到它在下了
    looked: Option<Instant>,
    busy: bool,
    sent: bool,
    seen: bool,
    /// 后台程序是刚装的：先问它有没有在线的能听，有就不用急着下那么大的；问过了
    fresh: bool,
    asked: bool,
}

pub const ONLINE: &str = "用在线的";

/// 叫它取能装哪些，这么久还是空的就是没有（正在取的那一下可能没报到这里）
const LONG: Duration = Duration::from_secs(5);

/// 接下来怎么办
#[derive(Debug, PartialEq)]
enum Then {
    Wait,
    Look,
    Install,
    /// 装着，关了：打开
    Enable,
    Done,
    /// 在别处按了取消
    Stop,
    /// 没有给这种机器的
    Lacking,
    Fail(String),
}

impl Fitting {
    fn new(need: Need, host: &str, fresh: bool) -> Fitting {
        Fitting { need, host: host.into(), looked: None, busy: false, sent: false, seen: false, fresh, asked: false }
    }

    /// all：那台能装哪些、装得怎么样了。叫它取、叫它装之后，之前报来的不算（调用的人清掉）
    fn next(&mut self, all: &Value) -> Then {
        let said = |v: &Value| v.as_str().filter(|e| !e.is_empty()).map(str::to_string);
        // 只要后台程序：连上了就行
        if !self.need.speech() {
            return Then::Done;
        }
        let Some(list) = all["powers"].as_array() else { return Then::Wait };
        let Some(voice) = list.iter().find(|p| p["id"] == "voice") else {
            if said(&all["lacks"]).is_some() {
                return Then::Lacking;
            }
            // 后台程序刚起来，过一会儿才自己去取；取到了没有它，就是这台机器用不了
            return match said(&all["indexError"]) {
                _ if all["refreshing"] == true => {
                    self.busy = self.looked.is_some();
                    Then::Wait
                }
                None if !list.is_empty() || self.busy || self.looked.is_some_and(|at| at.elapsed() > LONG) => Then::Lacking,
                _ if self.looked.is_none() => {
                    self.looked = Some(Instant::now());
                    Then::Look
                }
                Some(why) => Then::Fail(why),
                None => Then::Wait,
            };
        };
        if voice["status"] == "downloading" {
            self.seen = true;
            Then::Wait
        } else if said(&voice["installedVersion"]).is_some() {
            // 关着的叫它打开一次；它不听也别一直等
            if voice["enabled"] == false && !std::mem::replace(&mut self.sent, true) { Then::Enable } else { Then::Done }
        } else if !self.seen && !std::mem::replace(&mut self.sent, true) {
            Then::Install
        } else if voice["status"] == "failed" {
            Then::Fail(said(&voice["error"]).unwrap_or("那头没说原因".into()))
        } else {
            Then::Stop
        }
    }
}

impl State {
    /// 缺了：问装不装。正装着就说一声
    pub fn want(&mut self, need: Need) {
        if self.fitting.is_some() {
            return self.say("还在装，好了会说一声".into());
        }
        let need = match need {
            Need::Listen(by, _) if crate::ear::refused() => Need::System(by),
            need => need,
        };
        // 问的时候写上要下多大
        if self.aide.connected() && self.aide.powers.is_null() {
            self.aide.ask("powers.subscribe", json!({}), Ask::Powers);
        }
        self.aide.voiceless &= self.aide.speech().is_null();
        self.need = Some(need);
        self.ask(Hit::Fit);
    }

    /// 弹窗里写什么：标题、说明、按钮
    pub fn fit_question(&self) -> Option<(&'static str, String, &'static str)> {
        let need = self.need.as_ref()?;
        let there = if self.host().is_empty() { "这台".to_string() } else { format!("「{}」", crate::machines::title(self.host())) };
        let voice = self.aide.speech();
        // 后台程序还没装、刚起来时不知道多大：那也得先说一声是个大的
        let size = voice["downloadSizeText"].as_str().filter(|s| !s.is_empty()).map_or("将近 2 GB".into(), |s| format!("要下 {s}"));
        let program = if self.aide.missing { "后台程序（四十多 MB）" } else { "" };
        let and = if program.is_empty() { "" } else { "和" };
        // 已经开着的不用说这句
        let still = if self.aide.enabled() { "" } else { "不会打开助手。" };
        let kind = if self.host().is_empty() { "" } else { &there };
        let uses = if voice["slow"] == true {
            format!("说话变成字要用它。{there}没有显卡，念不过来：念一句要等半分钟，跟助手说话时只写不念。")
        } else {
            "说话变成字要用它，念出回答也会用它。".into()
        };
        let without = match self.aide.lacks() {
            Some(why) => why.replacen("这台", &there, 1),
            None => format!("还没有给{kind}这种机器做的本地语音"),
        };
        // 也能用在线的：多一个按钮（ask.rs）
        let online = need.online().map_or(String::new(), |by| format!("\n也可以用在线的「{by}」：不用下载，边说边出字，录音会发给它。"));
        if let Need::System(_) = need {
            return Some(("打开系统的语音识别？", "系统自带的就能把说的话变成字，不用下载。到系统设置的「隐私与安全性 › 语音识别」里打开 EDITH，再回来说。".into(), "去打开"));
        }
        // 先说清系统自带的为什么没用上
        let failed = if let Need::Listen(_, why) = need && !why.is_empty() { format!("系统自带的听不了：{why}。\n") } else { String::new() };
        let (title, text, yes) = match (need, need.online()) {
            (Need::Loop(..), _) => ("装上后台程序？", format!("到点由它来做，{there}还没装（四十多 MB）。装好就把这句定时交给它。{still}"), "下载安装"),
            (_, Some(by)) if self.aide.without_voice() => {
                ("用在线的听写？", format!("{without}。「{by}」能把说的话变成字：边说边出，录音会发给它。"), ONLINE)
            }
            _ if self.aide.without_voice() => (
                "没有能用的本地语音",
                format!("{without}。可以接一家在线的服务，说话变成字、念出回答都能用；跟助手说话还用不了。"),
                "看能接哪家",
            ),
            _ if voice["enabled"] == false => ("打开本地语音？", format!("说话变成字要用它，念出回答也会用它，{there}装着，关了。{online}"), "打开"),
            _ => ("装上语音？", format!("{uses}会在{there}装上{program}{and}本地语音（{size}），在后台装，好了说一声。{still}{online}"), "下载安装"),
        };
        Some((title, failed + &text, yes))
    }

    /// 弹窗里还有什么别的办法
    pub fn other_way(&self) -> Option<&'static str> {
        match self.need.as_ref()? {
            Need::System(_) => Some("用别的"),
            need => (!self.aide.without_voice() && need.online().is_some()).then_some(ONLINE),
        }
    }

    /// 选了别的办法：不打开系统的，问装不装；答应用在线的，记住这一家，接着就听
    pub fn go_other_way(&mut self) {
        if let Some(Need::System(by)) = &self.need {
            self.need = Some(Need::Listen(by.clone(), String::new()));
            return self.ask(Hit::Fit);
        }
        if let Some(by) = self.need.take().and_then(|n| n.online().cloned()) {
            self.kept.borrow_mut().trust_ear(by);
            self.dictate_with(None);
        }
    }

    /// 答应了
    pub fn fit(&mut self, o: &Opts) {
        if self.aide.without_voice() && self.need.as_ref().is_some_and(|n| n.online().is_some()) {
            return self.go_other_way();
        }
        let Some(need) = self.need.take() else { return };
        if matches!(need, Need::System(_)) {
            return crate::open_with_system("x-apple.systempreferences:com.apple.preference.security?Privacy_SpeechRecognition");
        }
        if need.speech() && self.aide.without_voice() {
            self.open_tab(crate::settings::Tab::Powers);
            self.press_abilities(Hit::Abilities);
            return;
        }
        let absent = self.aide.absent();
        if absent {
            self.install_aide(o);
        }
        if let Need::Loop(id, text) = &need {
            self.take_back(id, text);
            self.say("正在装后台程序，装好就交给它".into());
        }
        if self.aide.powers.is_null() {
            self.aide.powered = false; // 上回没问成的再问一次
        }
        self.aide.unfit = None;
        let fresh = absent && matches!(need, Need::Listen(..));
        self.fitting = Some(Fitting::new(need, self.host(), fresh));
    }

    /// 语音装到哪了（写在麦克风旁边）
    pub fn fitting_note(&self) -> Option<String> {
        self.fitting.as_ref().filter(|f| f.need.speech())?;
        let done = self.aide.speech()["progress"].as_f64().filter(|_| self.aide.speech()["status"] == "downloading");
        Some(done.map_or("正在装语音…".into(), |done| format!("正在装语音 {:.0}%", done * 100.0)))
    }

    pub fn follow_fitting(&mut self, o: &Opts) {
        // 说着话断了：缺语音就问装不装，别的照实说
        if let Some(why) = self.aide.refused.take() {
            match no_voice(&why) {
                // 系统自带的就行，只是没让用
                true if crate::ear::refused() => self.want(Need::System(String::new())),
                true => self.want(Need::Voice),
                false => self.say(why),
            }
        }
        let failed = self.aide.unfit.take();
        if let Some(f) = self.fitting.take_if(|f| f.host != self.place.as_ref().and_then(|p| p.host.as_deref()).unwrap_or(""))
            && let Need::Loop(id, text) = f.need
        {
            self.hand_back(&id, &text);
            self.say("换了机器，那句定时还没交：留在原来那段的输入框里".into());
        }
        if self.fitting.is_none() || self.aide.installing.is_some() {
            return;
        }
        if let Some(why) = failed {
            return self.unfit(format!("没装成：{why}"));
        }
        if self.aide.missing || !self.aide.connected() && self.aide.sender().is_none() && !self.aide.status.is_empty() {
            return self.unfit(self.aide.status.clone());
        }
        if !self.aide.connected() {
            return self.reach_aide(o);
        }
        if self.aide.powers.is_null() && !std::mem::replace(&mut self.aide.powered, true) {
            self.aide.ask("powers.subscribe", json!({}), Ask::Powers);
        }
        let Some(f) = &mut self.fitting else { return };
        if f.fresh {
            if !std::mem::replace(&mut f.asked, true) {
                self.aide.dictated = None;
                return self.aide.ask("voice.dictate", json!({ "sampleRate": crate::voice::HEARD }), Ask::Dictate);
            }
            let Some(v) = self.aide.dictated.take() else { return };
            f.fresh = false;
            let by = v["online"].as_str().unwrap_or("").to_string();
            // 本来就能用：只是问问，不真的听
            let ready = v["active"] == true;
            if ready {
                self.aide.ask("voice.dictateStop", json!({ "cancel": true }), Ask::Dictate);
            }
            if ready || self.kept.borrow().ears().contains(&by) {
                return self.fitted();
            }
            if !by.is_empty() {
                self.fitting = None;
                return self.want(Need::Listen(by, String::new()));
            }
        }
        let Some(f) = &mut self.fitting else { return };
        let (method, params) = match f.next(&self.aide.powers) {
            // 它不再报什么的话，到点了自己再看一眼
            Then::Wait => {
                let due = f.looked.map(|at| at + LONG + Duration::from_millis(50)).filter(|at| *at > Instant::now());
                due.into_iter().for_each(|at| self.wake_by(at));
                return;
            }
            Then::Look => ("powers.refresh", json!({})),
            Then::Install => ("powers.install", json!({ "id": "voice" })),
            Then::Enable => ("powers.setEnabled", json!({ "id": "voice", "enabled": true })),
            Then::Done => return self.fitted(),
            Then::Stop => return self.fitting = None,
            Then::Lacking => {
                self.aide.voiceless = true;
                return if let Some(f) = self.fitting.take() { self.want(f.need) };
            }
            Then::Fail(why) => return self.unfit(format!("没装成：{why}")),
        };
        // 之前报来的不算了，等它报新的
        self.aide.powers = Value::Null;
        self.aide.ask(method, params, Ask::Fit);
    }

    fn fitted(&mut self) {
        match self.fitting.take().map(|f| f.need) {
            Some(Need::Loop(id, text)) => self.aide.looping = Some((id, text)),
            Some(_) => self.say("语音好了，点麦克风就能说".into()),
            None => {}
        }
    }

    /// 没装成：打的那句还回去
    fn unfit(&mut self, why: String) {
        if let Some(Need::Loop(id, text)) = self.fitting.take().map(|f| f.need) {
            self.hand_back(&id, &text);
        }
        self.say(why);
    }

    /// 没交出去的话还给那段：看着它就放回输入框，已经写了别的接在前面
    pub fn hand_back(&mut self, id: &str, text: &str) {
        if self.draft_key() == id { self.brain.returned = Some(text.into()) } else { self.kept.borrow_mut().add(id, text, Vec::new()) }
    }

    /// 还回去过的又交了：拿走，后面写的留着
    fn take_back(&mut self, id: &str, text: &str) {
        self.brain.returned = None;
        if self.draft_key() == id && let Some(rest) = self.composer.text.strip_prefix(text).map(|r| r.trim_start().to_string()) {
            self.composer.set(&rest);
        }
        self.kept.borrow_mut().sub(id, text);
    }

    /// 归后台程序管的还没拿到：在这写一行为什么；那台没装的，旁边就能装，装好自己接着列
    pub fn draw_lack(&mut self, note: &str, [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) {
        let absent = self.aide.absent();
        let lw = self.words(note, 12.5, false, x, if absent { y + 6.0 } else { y }, w - 70.0, clip, look::FAINT);
        if absent {
            self.button_in(x + lw + 12.0, y, "装上", look::TINT, look::INK, Hit::AideInstall, clip, quads);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when_it_is_the_voice() {
        for why in ["这台没装本地语音：设置 › 能力 里装好「本地语音」才能用语音", "本地语音被关掉了（设置 › 能力）", "本地能力「本地语音」被关掉了（设置 › 能力）", "本地能力「voice」还没安装（设置 › 能力）"] {
            assert!(no_voice(why), "{why}");
        }
        assert!(!no_voice("这台的本地语音不能实时听写") && !no_voice("后台程序断开了"));
    }

    #[test]
    fn installs_once_and_says_how_it_went() {
        let voice = |status: &str, version: &str| json!({ "powers": [{ "id": "voice", "status": status, "installedVersion": version, "error": if status == "failed" { "盘满了" } else { "" } }] });
        let run = |all: &[Value]| {
            let mut f = Fitting::new(Need::Voice, "", false);
            all.iter().map(|v| f.next(v)).collect::<Vec<_>>()
        };
        let empty = |busy: bool, why: &str| json!({ "powers": [], "refreshing": busy, "indexError": why });
        // 后台程序刚装上，还没取过：叫它取，再叫它装
        let said = run(&[Value::Null, empty(false, ""), empty(false, ""), empty(true, ""), voice("notInstalled", ""), voice("downloading", ""), voice("installed", "0.5.0")]);
        assert_eq!(said, [Then::Wait, Then::Look, Then::Wait, Then::Wait, Then::Install, Then::Wait, Then::Done]);
        assert_eq!(run(&[empty(false, "上回的"), empty(false, "没有网")]), [Then::Look, Then::Fail("没有网".into())]);
        assert_eq!(run(&[json!({ "powers": [{ "id": "llm" }] })]), [Then::Lacking]);
        // 缺显卡驱动：不用等取列表
        assert_eq!(run(&[json!({ "powers": [], "lacks": "这台没有 Vulkan" })]), [Then::Lacking]);
        // 一个能装的都没有（Windows arm64）：取过了还是空的，不再一直等
        assert_eq!(run(&[empty(false, ""), empty(true, ""), empty(false, "")]), [Then::Look, Then::Wait, Then::Lacking]);
        // 「正在取」没报到这里的，到点了也算
        let mut late = Fitting::new(Need::Voice, "", false);
        late.next(&empty(false, ""));
        late.looked = Instant::now().checked_sub(LONG * 2);
        assert!(late.looked.is_none() || late.next(&empty(false, "")) == Then::Lacking);
        // 上回没装成的：再叫一次，这回的结果才算
        assert_eq!(run(&[voice("failed", ""), voice("downloading", ""), voice("failed", "")]), [Then::Install, Then::Wait, Then::Fail("盘满了".into())]);
        // 装着、关了的：打开就行
        let off = |on: bool| json!({ "powers": [{ "id": "voice", "status": "installed", "installedVersion": "0.5.0", "enabled": on }] });
        assert_eq!(run(&[off(false), off(true)]), [Then::Enable, Then::Done]);
        // 只要后台程序的：连上就好了
        assert_eq!(Fitting::new(Need::Loop("a".into(), "/loop 10m 看 CI".into()), "", false).next(&Value::Null), Then::Done);
        // 点麦克风的一样要装语音；知道哪家在线的能听才给选
        assert_eq!(Fitting::new(Need::Listen("听写站".into(), String::new()), "", false).next(&voice("notInstalled", "")), Then::Install);
        assert_eq!([Need::Voice, Need::Listen(String::new(), String::new())].iter().filter_map(Need::online).count(), 0);
        // 在设置里已经在装了，又按了取消
        assert_eq!(run(&[voice("downloading", ""), voice("notInstalled", "")]), [Then::Wait, Then::Stop]);
    }
}
