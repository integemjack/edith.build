//! 设置 › 助手 里手机上找它的那几样：聊天工具（SChat、Telegram）绑着谁、推不推，打电话、免打扰，它说话的快慢。
//! 都在 edith-friday 那头（`assistant.channels.*`、`assistant.settings.update`，和 Friday 是同一份），走助手那条连接；变了它自己推过来。

use crate::aide::{Aide, Ask};
use crate::proto::text;
use crate::composer::Composer;
use crate::gfx::{rgba, Quad, NO_CLIP};
use crate::pages::{Kind, Page};
use crate::{look, wrap, Hit, State};
use serde_json::{json, Value};

/// 绑着的人和群排成一串：是不是群、是谁、叫什么
fn bound(channel: &Value) -> Vec<(bool, String, String)> {
    let part = |key: &str, id: &str, group: bool| {
        let one = |v: &Value| (group, text(v, id).to_string(), text(v, "name").to_string());
        channel[key].as_array().into_iter().flatten().map(one).collect::<Vec<_>>()
    };
    [part("owners", "senderID", false), part("groups", "chatKey", true)].concat()
}

/// 能在上面打电话的：SChat，那台的助手也带了通话
fn calls(channel: &Value) -> bool {
    channel["kind"] == "schat" && channel["callsBuilt"] != false
}

/// 说话快慢的几档（百分之几，0 是自动）；在别处设成了别的，多一档它
fn speeds(config: &Value) -> (Vec<(i64, String)>, i64) {
    let mut all: Vec<(i64, String)> = [(80, "慢一点"), (100, "正常"), (125, "快一点"), (150, "很快")].map(|(n, t)| (n, t.to_string())).to_vec();
    let now = match config["autoSpeed"] == true {
        true => 0,
        false => (config["speechSpeed"].as_f64().unwrap_or(1.0) * 100.0).round() as i64,
    };
    if now != 0 && all.iter().all(|s| s.0 != now) {
        all.push((now, format!("{:.2} 倍", now as f64 / 100.0)));
        all.sort();
    }
    all.push((0, "自动：越长念得越快".into()));
    (all, now)
}

/// 自动语速最慢、最快各是百分之几
fn paces(config: &Value) -> [i64; 2] {
    [("autoSpeedMin", 0.9), ("autoSpeedMax", 1.3)].map(|(key, usual)| (config[key].as_f64().unwrap_or(usual) * 100.0).round() as i64)
}

/// 一头挪一格（0.05 倍，0.5–2 倍之间）；越过另一头就带着它走（同 Friday）
fn paced([slow, fast]: [i64; 2], end: bool, step: i64) -> [i64; 2] {
    let to = |at: i64| (at + step * 5).clamp(50, 200);
    if end { [slow.min(to(fast)), to(fast)] } else { [to(slow), fast.max(to(slow))] }
}

/// 免打扰的一头往前、往后挪一小时；挪到和另一头一样就跳过去（一样是不设）
fn moved(at: i64, step: i64, other: i64) -> i64 {
    let next = (at + step).rem_euclid(24);
    if next == other { (next + step).rem_euclid(24) } else { next }
}

impl Aide {
    /// 聊天工具变了；绑定码有人用掉了（多了一个人、一个群）就不再写着
    pub fn take_channels(&mut self, v: &Value) {
        let new = v["channels"].as_array().cloned().unwrap_or_default();
        let count = |all: &[Value], id: &str| all.iter().find(|c| c["id"] == id).map_or(0, |c| bound(c).len());
        if self.code.as_ref().is_some_and(|(id, _)| count(&new, id) > count(&self.channels, id)) {
            self.code = None;
        }
        self.channels = new;
    }
}

const BLANK: &str = "先填服务器：你的 SChat 在哪，https:// 开头的那个地址";

impl State {
    /// 点开的那个聊天工具（别处删了就没有）
    fn room(&self) -> Option<&Value> {
        let Some(Kind::Room(id)) = self.page.as_ref().map(|p| &p.kind) else { return None };
        self.aide.channels.iter().find(|c| c["id"] == json!(id))
    }

    /// 绑着的第几个：是不是群、认它的、叫什么
    pub fn bound_to(&self, i: usize) -> Option<(bool, String, String)> {
        bound(self.room()?).get(i).cloned()
    }

    /// 这几样上点了一下；归这里管的回 true
    pub fn press_channel(&mut self, hit: Hit) -> bool {
        let set = |st: &mut State, changes: Value| st.aide.tell("改设置", "assistant.settings.update", changes);
        let config = self.aide.state["config"].clone();
        let id = |st: &State, i: usize| st.aide.channels.get(i).map(|c| c["id"].clone());
        match hit {
            Hit::AideSet(key, value) => set(self, json!({ key: value })),
            Hit::AideSpeed(0) => set(self, json!({ "autoSpeed": true })),
            Hit::AideSpeed(n) => set(self, json!({ "autoSpeed": false, "speechSpeed": n as f64 / 100.0 })),
            Hit::AidePace(end, step) => {
                let [slow, fast] = paced(paces(&config), end, step).map(|n| n as f64 / 100.0);
                set(self, json!({ "autoSpeedMin": slow, "autoSpeedMax": fast }));
            }
            Hit::AideQuiet(on) => set(self, if on { json!({ "quietStart": 22, "quietEnd": 8 }) } else { json!({ "quietStart": 0, "quietEnd": 0 }) }),
            Hit::AideHour(end, step) => {
                let (key, other) = if end { ("quietEnd", "quietStart") } else { ("quietStart", "quietEnd") };
                let hour = |k: &str| config[k].as_i64().unwrap_or(0);
                set(self, json!({ key: moved(hour(key), step, hour(other)) }));
            }
            Hit::ChannelSwitch(i) => {
                if let Some(id) = id(self, i) {
                    let on = self.aide.channels[i]["enabled"] != false;
                    self.aide.tell("开关", "assistant.channels.update", json!({ "id": id, "enabled": !on }));
                }
            }
            Hit::ChannelRemove(i) => {
                if let Some(id) = id(self, i) {
                    self.aide.tell("删掉", "assistant.channels.remove", json!({ "id": id }));
                }
            }
            Hit::ChannelAdd(kind) => {
                let mut p = Page::new(Kind::Channel(kind));
                p.fields = (0..if kind == "schat" { 2 } else { 1 }).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
                p.fields.last_mut().unwrap().secret = true;
                self.sheet(p);
            }
            Hit::ChannelScan if !self.aide.connected() => self.aide.put_off(),
            Hit::ChannelScan => {
                let server = self.page.as_ref().map_or(String::new(), |p| p.fields[0].text.trim().to_string());
                if server.is_empty() {
                    self.aide.scan = json!({ "stage": "blank", "text": BLANK });
                } else {
                    self.aide.scan = json!({ "stage": "connecting", "text": format!("在连 {server}…"), "server": server });
                    self.aide.ask("assistant.channels.scan", json!({ "server": server }), Ask::Scan);
                }
            }
            Hit::ChannelUnscan => self.stop_scan(),
            Hit::ChannelOpen(i) => {
                if let Some(id) = id(self, i) {
                    self.aide.code = None;
                    let mut p = Page::new(Kind::Room(id.as_str().unwrap_or("").into()));
                    p.fields = vec![Composer::new(&mut self.text.fs, 14.0)];
                    p.fields[0].secret = true;
                    self.sheet(p);
                }
            }
            Hit::ChannelCode | Hit::ChannelFlip(_) | Hit::ChannelUnpin | Hit::Unbind(_) => {
                let Some(c) = self.room().cloned() else { return true };
                match hit {
                    Hit::ChannelCode => _ = self.aide.act("assistant.channels.bindCode", json!({ "id": c["id"] }), Ask::Code(text(&c, "id").into())),
                    Hit::ChannelFlip("calls") => {
                        self.aide.tell("改设置", "assistant.channels.update", json!({ "id": c["id"], "options": { "calls": c["calls"] != true } }));
                    }
                    Hit::ChannelFlip(key) => self.aide.tell("改设置", "assistant.channels.update", json!({ "id": c["id"], key: c[key] != true })),
                    Hit::ChannelUnpin => self.aide.tell("清掉证书", "assistant.channels.update", json!({ "id": c["id"], "clearPin": true })),
                    Hit::Unbind(i) => {
                        if let Some((group, who, _)) = bound(&c).get(i) {
                            let (method, key) = if *group { ("assistant.channels.removeGroup", "chatKey") } else { ("assistant.channels.removeOwner", "senderID") };
                            self.aide.tell("解绑", method, json!({ "id": c["id"], key: who }));
                        }
                    }
                    _ => {}
                }
            }
            _ => return self.press_more(hit),
        }
        true
    }

    fn stop_scan(&mut self) {
        // 没开始的、没成的、接好了的，那头没有在扫的
        if self.aide.connected() && !["blank", "failed", "done", "renewing", ""].contains(&text(&self.aide.scan, "stage")) {
            self.aide.tell("不扫了", "assistant.channels.scan.cancel", json!({}));
        }
        self.aide.scan = Value::Null;
    }

    /// 接好了：回到助手那页；没扫完就走开的不扫了
    pub fn follow_scan(&mut self) {
        if self.aide.scan.is_null() {
            return;
        }
        if !matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Channel("schat"))) {
            // 已经在建机器人的让它建完
            if text(&self.aide.scan, "stage") != "creating" {
                self.stop_scan();
            }
        } else if text(&self.aide.scan, "stage") == "done" {
            self.say(text(&self.aide.scan, "text").to_string());
            self.aide.scan = Value::Null;
            self.open_tab(crate::settings::Tab::Aide);
        }
    }

    /// 加聊天工具那张表填好了；点开的那个换了 token
    pub fn save_channel(&mut self) {
        let Some(Page { kind, fields, .. }) = &self.page else { return };
        let token = fields.last().map_or(String::new(), |f| f.text.trim().to_string());
        if token.is_empty() {
            // 只填了服务器就回车：扫码
            if matches!(kind, Kind::Channel("schat")) {
                self.press_channel(Hit::ChannelScan);
            } else {
                self.brain.page_error = "先填 token".into();
            }
            return;
        }
        match kind {
            Kind::Room(id) => {
                if self.aide.order("换 token", "assistant.channels.update", json!({ "id": id, "token": token })) {
                    self.brain.page_error.clear();
                    self.page.as_mut().unwrap().fields[0].set("");
                }
            }
            Kind::Channel(kind) => {
                let server = if *kind == "schat" { fields[0].text.trim() } else { "" };
                if *kind == "schat" && server.is_empty() {
                    self.press_channel(Hit::ChannelScan);
                    return;
                }
                let options = if server.is_empty() { json!({}) } else { json!({ "server": server }) };
                if self.aide.order("加聊天工具", "assistant.channels.add", json!({ "kind": kind, "options": options, "token": token })) {
                    self.open_tab(crate::settings::Tab::Aide);
                }
            }
            _ => {}
        }
    }

    // ---------------- 画 ----------------

    /// 几个里挑一个，排不下换行；返回下面从哪开始
    pub fn picks(&mut self, all: &[(&str, bool, Hit)], [x, mut y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let mut bx = x;
        for (label, on, hit) in all {
            let lw = self.text.label(label, 13.0, false, None).1 + 22.0;
            if bx > x && bx + lw > x + w {
                (bx, y) = (x, y + 34.0);
            }
            let r = self.button_in(bx, y, label, if *on { look::TINT } else { look::FILL2 }, look::INK, *hit, clip, quads);
            self.picked(crate::bones::clip_rect(r, clip), *on);
            bx += r[2] + 6.0;
        }
        y + 40.0
    }

    /// 一块里几个开关：开着没有、叫什么、一句说明；返回下面从哪开始
    pub fn switches(&mut self, all: &[(bool, &str, &str, Hit)], [x, mut y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        self.card([x, y, w, all.len() as f32 * 50.0], 50.0, clip, quads);
        for (on, name, about, hit) in all {
            self.switch(x + w - 14.0, y + 15.0, *on, *hit, clip, quads);
            self.words(name, 14.0, false, x + 14.0, y + 6.0, w - 84.0, clip, look::INK);
            self.words(about, 11.5, false, x + 14.0, y + 27.0, w - 84.0, clip, look::FAINT);
            y += 50.0;
        }
        y
    }

    /// 说话快慢那一排
    pub fn draw_speed(&mut self, [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        self.words("说话快慢", 12.5, false, x, y + 4.0, w, clip, look::DIM);
        let (all, now) = speeds(&self.aide.state["config"]);
        let all: Vec<_> = all.iter().map(|(n, label)| (label.as_str(), *n == now, Hit::AideSpeed(*n))).collect();
        let y = self.picks(&all, [x, y + 30.0, w], clip, quads);
        if now != 0 {
            return y;
        }
        self.card([x, y, w, 50.0], 50.0, clip, quads);
        let ends = paces(&self.aide.state["config"]);
        let all = [(1, "最快"), (0, "最慢")].map(|(i, name)| (format!("{name} {:.2} 倍", ends[i] as f64 / 100.0), Hit::AidePace(i == 1, -1), Hit::AidePace(i == 1, 1)));
        let left = self.steps(x + w, y, &all, clip, quads);
        self.words("自动在哪之间", 14.0, false, x + 14.0, y + 6.0, left - x - 20.0, clip, look::INK);
        self.words("30 字以内用最慢的，400 字起用最快的", 11.5, false, x + 14.0, y + 27.0, left - x - 20.0, clip, look::FAINT);
        y + 60.0
    }

    /// 一行右边的几个数，各带「−」「+」，从右往左排；返回左边到哪
    fn steps(&mut self, right: f32, y: f32, all: &[(String, Hit, Hit)], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let mut right = right - 14.0;
        for (line, less, more) in all {
            right = self.buttons(right, y + 11.0, &[("−", look::FILL3, *less), ("+", look::FILL3, *more)], clip, quads) - 6.0;
            let lw = self.text.label(line, 13.0, false, None).1;
            self.words(line, 13.0, false, right - lw, y + 16.0, lw + 4.0, clip, look::INK);
            right -= lw + 12.0;
        }
        right
    }

    /// 设置里它那页最下面：聊天工具一行一个，加上以后再问打电话的事；返回下面从哪开始
    pub fn draw_channels(&mut self, [x, mut y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        self.words("聊天工具", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        self.buttons(x + w, y + 8.0, &[("加 SChat", look::FILL2, Hit::ChannelAdd("schat")), ("加 Telegram", look::FILL2, Hit::ChannelAdd("telegram"))], clip, quads);
        y += 44.0;
        let channels = self.aide.channels.clone();
        if channels.is_empty() {
            self.words("还没有。加上后不在电脑前也能在手机上跟它说话、批准", 12.5, false, x, y, w, clip, look::FAINT);
            return y + 30.0;
        }
        self.card([x, y, w, channels.len() as f32 * 50.0], 50.0, clip, quads);
        for (i, c) in channels.iter().enumerate() {
            let off = c["enabled"] == false;
            self.hit_in([x + 4.0, y + 3.0, w - 8.0, 44.0], clip, Hit::ChannelOpen(i));
            let all = [("设置", look::FILL3, Hit::ChannelOpen(i)), ("删掉", look::FILL3, Hit::ChannelRemove(i)), (if off { "打开" } else { "关掉" }, look::FILL3, Hit::ChannelSwitch(i))];
            let who: Vec<String> = bound(c).into_iter().map(|b| b.2).collect();
            let detail = if who.is_empty() { "还没绑人：点「设置」出绑定码".into() } else { format!("绑了 {}", who.join("、")) };
            let detail = [text(c, "statusText"), &detail].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            let color = if text(c, "status") == "error" { look::RED } else { look::FAINT };
            self.draw_row(x, y, w, text(c, "title"), ("", look::DIM), (&detail, color), off, false, &all, clip, quads);
            y += 50.0;
        }
        let config = self.aide.state["config"].clone();
        let on = |key: &str| config[key] == true;
        let talks = channels.iter().any(calls);
        let mut all = vec![(on("voiceReplies"), "语音消息用语音回", "你发文字它就回文字", Hit::AideSwitch("voiceReplies"))];
        if talks {
            all.splice(0..0, [
                (on("answerCalls"), "接我打来的电话", "在 SChat 里给它打，能一直说着", Hit::AideSwitch("answerCalls")),
                (on("ambientCalls"), "电话一直开着当耳朵", "旁边人说的也记下，要不要回它自己判断；打电话时先发 /voiceprint 登记你的声音", Hit::AideSwitch("ambientCalls")),
            ]);
        }
        y = self.switches(&all, [x, y + 14.0, w], clip, quads);
        if !talks {
            return y;
        }
        self.words("它主动打给你", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        let policy: Vec<_> = [("important", "有要紧的事"), ("asked", "只在我让它打的时候"), ("never", "不打")].map(|(v, label)| (label, config["callPolicy"] == v, Hit::AideSet("callPolicy", v))).to_vec();
        y = self.picks(&policy, [x, y + 40.0, w], clip, quads);
        let hour = |key: &str| config[key].as_i64().unwrap_or(0);
        let (from, to) = (hour("quietStart"), hour("quietEnd"));
        let quiet = from != to;
        self.card([x, y, w, 50.0], 50.0, clip, quads);
        self.switch(x + w - 14.0, y + 15.0, quiet, Hit::AideQuiet(!quiet), clip, quads);
        self.words("免打扰", 14.0, false, x + 14.0, y + 6.0, 200.0, clip, look::INK);
        self.words("这段时间不打，改发消息；你让它打的照打", 11.5, false, x + 14.0, y + 27.0, w - 330.0, clip, look::FAINT);
        if quiet {
            let all = [(true, format!("到 {to} 点")), (false, format!("{from} 点"))].map(|(end, line)| (line, Hit::AideHour(end, -1), Hit::AideHour(end, 1)));
            self.steps(x + w - 52.0, y, &all, clip, quads);
        }
        y + 50.0
    }

    /// 点开的那个：绑着谁、推不推、能不能打、换 token
    pub fn draw_room(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let c = self.room().cloned().unwrap_or_default();
        let name = [text(&c, "title"), text(&c, "botName")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        let note = [text(&c, "statusText"), text(&c, "server")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        if c.is_null() {
            let gone = if self.aide.connected() { "这个聊天工具已经删掉了".to_string() } else { self.aide.status.clone() };
            self.draw_top(area, "聊天工具", &gone, &[], quads);
            return;
        }
        let (x, w, clip) = self.draw_top(area, &name, &note, &[], quads);
        let (top, bottom) = (clip[1], clip[3]);
        let high = self.page.as_ref().map_or(0.0, |p| p.high);
        let from = top - self.scrolled(top, bottom, high);

        // 绑着的人和群
        let all = bound(&c);
        let left = self.buttons(x + w, from, &[("出绑定码", look::FILL2, Hit::ChannelCode)], clip, quads);
        self.words("绑着的人和群", 13.0, true, x, from + 5.0, left - x - 12.0, clip, look::SOFT);
        let mut y = from + 38.0;
        let code = self.aide.code.as_ref().filter(|(id, _)| c["id"] == json!(id)).map(|c| c.1.clone());
        let line = match code {
            Some(code) => format!("在 {} 里给机器人发：/bind {code}（30 分钟内，用一次；在群里发就绑那个群）", text(&c, "title")),
            None if all.is_empty() => "还没有。出一个绑定码，在那边发给机器人；只有绑了的人它才听".into(),
            None => String::new(),
        };
        if !line.is_empty() {
            self.words(&line, 12.5, false, x, y, w, clip, look::DIM);
            y += 28.0;
        }
        self.card([x, y, w, all.len() as f32 * 44.0], 44.0, clip, quads);
        for (i, (group, _, name)) in all.iter().enumerate() {
            let left = self.buttons(x + w - 14.0, y + 8.0, &[("解绑", look::FILL3, Hit::Unbind(i))], clip, quads);
            let name = if *group { format!("{name} · 群") } else { name.clone() };
            self.words(&name, 14.0, false, x + 14.0, y + 11.0, left - x - 26.0, clip, look::INK);
            y += 44.0;
        }
        y += 14.0;

        let on = |key: &str| c[key] == true;
        let mut all = vec![
            (on("notify"), "做完了、等你点头的也发到这里", "关了就只回你说的话", Hit::ChannelFlip("notify")),
            (on("groupCommands"), "在群里也听绑了的人的话", "关着时群里只发通知", Hit::ChannelFlip("groupCommands")),
        ];
        if calls(&c) {
            let about = match (on("calls"), on("callsReady"), text(&c, "status")) {
                (true, true, _) => "通话连上了",
                (true, false, "online") => "通话还没连上：那台服务器可能不支持",
                _ => "你打给它、它打给你",
            };
            all.push((on("calls"), "能打电话", about, Hit::ChannelFlip("calls")));
        }
        y = self.switches(&all, [x, y, w], clip, quads) + 14.0;

        self.words("换 token", 13.0, true, x, y, w, clip, look::SOFT);
        y += 26.0;
        if y > top - 36.0 && y < bottom {
            self.draw_field(0, [x, y, w - 36.0, 36.0], if on("hasToken") { "存着一个，不换就空着" } else { "还没有" }, clip, quads);
        }
        self.buttons(x + w, y + 4.0, &[("换上", look::TINT, Hit::SavePage)], clip, quads);
        y += 50.0;
        if !self.brain.page_error.is_empty() {
            self.words(&self.brain.page_error.clone(), 13.0, false, x, y - 8.0, w, clip, look::RED);
            y += 20.0;
        }
        if !text(&c, "pin").is_empty() {
            let left = self.buttons(x + w, y, &[("清掉", look::FILL2, Hit::ChannelUnpin)], clip, quads);
            self.words("记着那台服务器的证书。它换了证书、连不上了，才需要清掉", 12.5, false, x, y + 6.0, left - x - 12.0, clip, look::DIM);
            y += 40.0;
        }
        if let Some(p) = self.page.as_mut() {
            p.high = y - from;
        }
    }

    pub fn draw_channel_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Channel(kind)) = self.page.as_ref().map(|p| &p.kind) else { return };
        let schat = *kind == "schat";
        let (title, note) = if schat { ("加 SChat", "扫一下就好：它自己建机器人、加你为好友，只听你的") } else { ("加 Telegram", "找 @BotFather 建一个机器人，把它给的 token 填进来") };
        let (x, w, mut y) = self.draw_head(area, 640.0, title, note, quads);
        let scan = self.aide.scan.clone();
        let (stage, said) = (text(&scan, "stage"), text(&scan, "text"));
        if let Some(code) = Some(text(&scan, "qr")).filter(|c| !c.is_empty()).and_then(|c| crate::qr::encode(c.as_bytes(), None)) {
            // 白底黑格，不跟配色变：手机要认得出；四周留四格白
            let (cell, n) = (6.0, code.len() as f32);
            let side = (n + 8.0) * cell;
            let left = x + ((w - side) / 2.0).round();
            quads.push(Quad::new(left, y, side, side, rgba(0xFFFFFF, 1.0), 10.0, NO_CLIP));
            for (row, line) in code.iter().enumerate() {
                let mut at = 0;
                for run in line.chunk_by(|a, b| a == b) {
                    if run[0] {
                        quads.push(Quad::new(left + (at as f32 + 4.0) * cell, y + (row as f32 + 4.0) * cell, run.len() as f32 * cell, cell, rgba(0x000000, 1.0), 0.0, NO_CLIP));
                    }
                    at += run.len();
                }
            }
            y += side + 14.0;
            let tw = self.text.label(said, 14.0, false, None).1;
            self.words(said, 14.0, false, x + ((w - tw) / 2.0).max(0.0), y, w, NO_CLIP, look::INK);
            let bw = self.text.label("不扫了", 13.0, false, None).1 + 22.0;
            self.button(x + (w - bw) / 2.0, y + 32.0, "不扫了", look::FILL2, look::SOFT, Hit::ChannelUnscan, quads);
            return;
        }
        if schat {
            self.words("服务器", 13.0, false, x, y + 9.0, 60.0, NO_CLIP, look::SOFT);
            self.draw_field(0, [x + 60.0, y, w - 60.0, 36.0], "https://…", NO_CLIP, quads);
            y += 46.0;
            // 正在连、正在建的写在按钮那儿，没成的能再来
            let (failed, busy) = (stage == "failed", !["", "blank", "failed"].contains(&stage));
            let mut right = x + 60.0;
            if !busy {
                right += self.button(right, y, if failed { "再扫一次" } else { "扫码接入" }, look::TINT, look::INK, Hit::ChannelScan, quads)[2] + 12.0;
            }
            let (said, color) = if stage.is_empty() { ("用手机上的 SChat App 扫", look::FAINT) } else { (said, if !busy { look::RED } else { look::DIM }) };
            for line in wrap(said, 13.0, x + w - right) {
                self.words(&line, 13.0, false, right, y + 5.0, x + w - right, NO_CLIP, color);
                y += 20.0;
            }
            y += 30.0;
            if busy {
                return;
            }
            self.words("或者自己建好机器人，把它的 token 填进来", 12.0, false, x, y, w, NO_CLIP, look::DIM);
            y += 26.0;
        }
        self.words("token", 13.0, false, x, y + 9.0, 60.0, NO_CLIP, look::SOFT);
        self.draw_field(if schat { 1 } else { 0 }, [x + 60.0, y, w - 60.0, 36.0], "", NO_CLIP, quads);
        self.draw_save(x, y + 50.0, w, quads);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_and_quiet_hours() {
        // 自动、常用的几档、在 Friday 里拖出来的别的数
        let (all, now) = speeds(&json!({ "autoSpeed": true, "speechSpeed": 1.35 }));
        assert!(all.len() == 5 && now == 0);
        let (all, now) = speeds(&json!({ "speechSpeed": 1.35 }));
        assert_eq!((all.iter().map(|s| s.0).collect::<Vec<_>>(), now), (vec![80, 100, 125, 135, 150, 0], 135));
        assert_eq!(speeds(&json!({})).1, 100);
        // 自动的两头：没设过的、越过另一头带着走、到头了不动
        let ends = paces(&json!({ "autoSpeedMax": 1.35 }));
        assert_eq!((ends, paced(ends, true, 1), paced([130, 130], true, -1), paced([130, 130], false, 1)), ([90, 135], [90, 140], [125, 125], [135, 135]));
        assert_eq!((paced([50, 200], false, -1), paced([50, 200], true, 1)), ([50, 200], [50, 200]));
        // 过零点，碰上另一头跳过去
        assert_eq!((moved(23, 1, 8), moved(0, -1, 22), moved(7, 1, 8), moved(9, -1, 8)), (0, 23, 9, 7));
    }

    #[test]
    fn a_used_code_goes_away() {
        let with = |n: usize| json!({ "channels": [{ "id": "schat", "owners": vec![json!({ "senderID": "7" }); n] }] });
        let mut a = Aide::default();
        a.take_channels(&with(2));
        a.code = Some(("schat".into(), "123456".into()));
        a.take_channels(&with(1)); // 解绑一个不算
        assert!(a.code.is_some());
        a.take_channels(&with(2));
        assert!(a.code.is_none());
    }

    #[test]
    fn lists_who_is_bound() {
        let c = json!({ "owners": [{ "senderID": "7", "name": "小王" }], "groups": [{ "chatKey": "g:1", "name": "值班" }] });
        assert_eq!(bound(&c), [(false, "7".into(), "小王".into()), (true, "g:1".into(), "值班".into())]);
        assert!(bound(&json!({})).is_empty());
        // 旧的那头不说带没带通话，照有算
        assert!(calls(&json!({ "kind": "schat" })) && !calls(&json!({ "kind": "schat", "callsBuilt": false })) && !calls(&json!({ "kind": "telegram" })));
    }
}
