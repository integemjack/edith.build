//! 时间线：主智能体的几轮和派出去的子智能体，每一步什么时候开始、多久（大脑记的时间，毫秒）。
//! 边干边从事件里攒（Track::event），打开旧会话从存档里读；画之前拼成 Agent 树要的样子（assemble），没人干活的空当压短。

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::agents::{Agent, Session, Step, StepKind};
use crate::brain;
use crate::shapes::{Shape, of_tool};

/// 没人干活的空当最多画这么长（毫秒）：隔了一夜再说一句，不至于整张图都是空的
const IDLE: i64 = 4000;

/// 子智能体的一步最多留这么多字（点开看）
const FULL: usize = 4000;

#[derive(Clone)]
pub struct Entry {
    pub kind: &'static str,
    call: String,
    pub at: i64,
    /// 还没完的没有
    pub ms: Option<i64>,
    pub label: String,
    /// 头一行写完了，后面的不接在标题上
    cut: bool,
    /// 哪个工具
    pub name: String,
    pub ok: bool,
    /// 点开看的：给工具的参数；写的、想的、工具的结果。只有子智能体的留（主智能体的在对话里）
    pub input: Value,
    pub said: String,
    /// 读到、写出来的图片、声音、视频，也只有子智能体的留
    pub media: Vec<String>,
}

/// 一个智能体做过的每一步
#[derive(Clone, Default)]
pub struct Track {
    turns: Vec<(i64, String)>,
    pub steps: Vec<Entry>,
    /// 每一步的全文也留着
    keep: bool,
}

/// 参数太长的（整个文件写进去）只留开头
fn given(input: &Value) -> Value {
    let cut = |v: &Value| match v.as_str() {
        Some(s) if s.len() > FULL => json!(format!("{}…", s.chars().take(FULL).collect::<String>())),
        _ => v.clone(),
    };
    match input.as_object() {
        Some(all) => all.iter().map(|(key, v)| (key.clone(), cut(v))).collect(),
        None => cut(input),
    }
}

fn short(text: &str) -> String {
    text.trim_start().lines().next().unwrap_or("").chars().take(60).collect()
}

/// 每个的那一次派的最早什么时候开始（秒）：一起派的正好跨了一秒也算一起
pub fn since(all: &[Rec]) -> Vec<i64> {
    let mut first: HashMap<&str, i64> = HashMap::new();
    for r in all {
        first.entry(&r.call).and_modify(|at| *at = r.started.min(*at)).or_insert(r.started);
    }
    all.iter().map(|r| if r.call.is_empty() { r.started } else { first[r.call.as_str()] } / 1000).collect()
}

/// 先派的在前，一起派的照派的先后（一秒里先后各派的认不出谁先，照名字）
pub fn line_up(all: &mut Vec<Rec>) {
    let from = since(all);
    let mut rows: Vec<(i64, Rec)> = from.into_iter().zip(all.drain(..)).collect();
    rows.sort_by(|(at, a), (bt, b)| (at, a.slot, &a.name).cmp(&(bt, b.slot, &b.name)));
    all.extend(rows.into_iter().map(|r| r.1));
}

/// 大脑报的一件：状态变了（agent）、它做了一步（agent.event）。回看得出的变没变
pub fn hear(all: &mut Vec<Rec>, kind: &str, data: &Value, at: i64) -> bool {
    let id = data[if kind == "agent" { "id" } else { "agent" }].as_str().unwrap_or("");
    match (kind, all.iter_mut().find(|a| a.id == id)) {
        ("agent", Some(rec)) => rec.update(data, at),
        ("agent", None) => all.push(Rec::new(data, at)),
        ("agent.event", Some(rec)) => {
            let steps = rec.track.len();
            rec.track.event(data["type"].as_str().unwrap_or(""), &data["data"], at);
            return rec.track.len() != steps;
        }
        _ => return false,
    }
    true
}

/// 标题够了：换行了，或者够长了
fn done(text: &str) -> bool {
    let text = text.trim_start();
    text.contains('\n') || text.chars().count() >= 60
}

impl Track {
    /// 到现在几步
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn turn(&mut self, at: i64, said: &str) {
        self.turns.push((at, short(said)));
    }

    /// 一个事件（主会话的，或者 agent.event 里的）
    pub fn event(&mut self, kind: &str, d: &Value, at: i64) {
        let text = |key: &str| d[key].as_str().unwrap_or("");
        let keep = self.keep;
        match kind {
            "text" | "thinking" => {
                let kind = if kind == "text" { "text" } else { "thinking" };
                // 重写的另起一段
                let (apart, more) = (d["apart"] == true, text("text"));
                let more = if apart { more.trim_start() } else { more };
                match self.steps.last_mut().filter(|_| !apart) {
                    Some(last) if last.kind == kind => {
                        last.ms = Some(at - last.at);
                        if !last.cut {
                            let all = format!("{}{more}", last.label);
                            (last.label, last.cut) = (short(&all), done(&all));
                        }
                    }
                    _ => self.steps.push(Entry { kind, call: String::new(), at, ms: Some(0), label: short(more), cut: done(more), name: String::new(), ok: true, input: Value::Null, said: String::new(), media: Vec::new() }),
                }
                if let Some(last) = self.steps.last_mut().filter(|s| keep && s.said.len() < FULL) {
                    last.said.push_str(more);
                }
            }
            "tool" => self.tool(text("id"), at, text("name"), &d["arguments"]),
            "result" => self.settle(text("id"), at, d["ok"] == true, text("text"), &d["media"]),
            "external" => {
                if !self.steps.iter().any(|s| s.kind == "tool" && s.call == text("id")) {
                    self.tool(text("id"), at, text("name"), &d["input"]);
                }
                if text("status") != "running" {
                    self.settle(text("id"), at, text("status") == "success", "", &Value::Null);
                }
            }
            "input" => self.turn(at, text("text")),
            _ => {}
        }
    }

    fn tool(&mut self, call: &str, at: i64, name: &str, input: &Value) {
        let label = short(&format!("{} {}", brain::tool_title(name), brain::brief(input)));
        let input = if self.keep { given(&brain::parsed(input)) } else { Value::Null };
        self.steps.push(Entry { kind: "tool", call: call.to_string(), at, ms: None, label, cut: true, name: name.to_string(), ok: true, input, said: String::new(), media: Vec::new() });
    }

    /// 这次调用从什么时候起；做完了的没有
    pub fn began(&self, call: &str) -> Option<i64> {
        self.steps.iter().rev().find(|s| s.call == call && s.ms.is_none()).map(|s| s.at)
    }

    /// 这会儿在干什么
    pub fn shape(&self) -> Shape {
        match self.steps.last() {
            Some(s) if s.kind == "text" => Shape::Text,
            Some(s) if s.kind == "tool" && s.ms.is_none() => of_tool(&s.name),
            _ => Shape::Think,
        }
    }

    fn settle(&mut self, call: &str, at: i64, ok: bool, result: &str, media: &Value) {
        let keep = self.keep;
        if let Some(step) = self.steps.iter_mut().rev().find(|s| s.kind == "tool" && s.call == call) {
            step.ms = Some(at - step.at);
            step.ok = ok;
            if keep {
                step.said = result.chars().take(FULL).collect();
                step.media = brain::media_of(media);
            }
        }
    }

    /// 存档里的一步；没记时间的（老的存档）不要
    pub fn push(&mut self, kind: &str, (call, name): (&str, &str), at: i64, ms: Option<i64>, label: &str, ok: bool) {
        let kind = match kind {
            "text" => "text",
            "thinking" => "thinking",
            "tool" => "tool",
            _ => return,
        };
        if at > 0 {
            self.steps.push(Entry { kind, call: call.to_string(), at, ms, label: short(label), cut: true, name: name.to_string(), ok, input: Value::Null, said: String::new(), media: Vec::new() });
        }
    }

    /// 停在这里：还没完的算到 at；不知道停在什么时候（0）就算一秒
    pub fn end(&mut self, at: i64) {
        for s in self.steps.iter_mut().filter(|s| s.ms.is_none()) {
            s.ms = Some(if at > s.at { at - s.at } else { 1000 });
        }
    }

    pub fn append(&mut self, other: &Track) {
        self.turns.extend(other.turns.iter().cloned());
        self.steps.extend(other.steps.iter().cloned());
    }

    /// 换成存档里那样的一步步（这一轮做完，跟着回答收进历史）
    pub fn stored(&self) -> Vec<Value> {
        self.steps.iter().map(|s| json!({ "type": s.kind, "call": s.call, "at": s.at, "ms": s.ms, "ok": s.ok, "label": s.label, "name": s.name })).collect()
    }
}

/// 派出去的一个子智能体
#[derive(Default)]
pub struct Rec {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub state: String,
    pub task: String,
    pub reply: String,
    pub started: i64,
    pub finished: i64,
    pub track: Track,
    /// 哪种派法（delegate / parallel / workflow）、哪一次派的、那一次里第几个
    pub kind: String,
    pub call: String,
    pub slot: usize,
    /// 用的模型、用了多少（旧的 edith 不报，是空的）
    pub usage: Value,
    /// 补给它、还没看的：id、说了什么
    pub inbox: Vec<(String, String)>,
    /// 在等额度、等网
    pub rest: Option<crate::usage::Rest>,
}

impl Rec {
    /// agents.list 里的一个（带运行记录），或者 agent 事件里头一次见到的
    pub fn new(v: &Value, now: i64) -> Rec {
        let mut rec = Rec { id: v["id"].as_str().unwrap_or("").to_string(), track: Track { keep: true, ..Default::default() }, ..Default::default() };
        for p in v["transcript"].as_array().into_iter().flatten() {
            let kind = p["type"].as_str().unwrap_or("");
            let label = match kind {
                "tool" => format!("{} {}", brain::tool_title(p["name"].as_str().unwrap_or("")), brain::brief(&brain::parsed(&p["arguments"]))),
                _ => p["text"].as_str().unwrap_or("").to_string(),
            };
            let had = rec.track.steps.len();
            rec.track.push(kind, (p["call"].as_str().unwrap_or(""), p["name"].as_str().unwrap_or("")), p["at"].as_i64().unwrap_or(0), p["ms"].as_i64(), &label, p["status"] != "failed");
            if let Some(step) = rec.track.steps.get_mut(had) {
                let said = if kind == "tool" { &p["result"] } else { &p["text"] };
                step.said = said.as_str().unwrap_or("").chars().take(FULL).collect();
                step.input = if kind == "tool" { given(&brain::parsed(&p["arguments"])) } else { Value::Null };
                step.media = brain::media_of(&p["media"]);
            }
        }
        rec.update(v, now);
        rec
    }

    /// 状态变了（agent 事件）
    pub fn update(&mut self, v: &Value, now: i64) {
        let text = |key: &str| v[key].as_str().unwrap_or("").to_string();
        (self.name, self.state, self.task, self.reply) = (text("name"), text("state"), text("task"), text("reply"));
        self.parent = v["parent"].as_str().map(str::to_string);
        (self.kind, self.call, self.slot, self.usage) = (text("kind"), text("call"), v["slot"].as_u64().unwrap_or(0) as usize, v["usage"].clone());
        let rests = self.running() && v["activity"]["kind"] == "quota";
        self.rest = crate::usage::Rest::of(&v["activity"]["of"], &v["activity"]["resumeAt"]).filter(|_| rests);
        self.inbox = v["inbox"].as_array().into_iter().flatten().filter_map(|w| Some((w["id"].as_str()?.into(), w["text"].as_str()?.into()))).collect();
        // 大脑记的开始、结束只到秒，运行记录到毫秒：取早的、晚的
        if self.started == 0 {
            let first = self.track.steps.first().map(|s| s.at);
            self.started = Some(brain::parse_iso(&text("started")) * 1000).filter(|t| *t > 0).into_iter().chain(first).min().unwrap_or(now);
        }
        if self.running() {
            self.finished = 0;
        } else {
            let last = self.track.steps.iter().map(|s| s.at + s.ms.unwrap_or(0)).max().unwrap_or(0);
            self.finished = (brain::parse_iso(&text("finished")) * 1000).max(last).max(self.started);
            self.track.end(self.finished);
        }
    }

    /// 是别的子智能体派的（不是主智能体派的）
    pub fn nested(&self) -> bool {
        self.parent.is_some()
    }

    /// 对话里的那一行
    pub fn row(&self) -> brain::Tool {
        brain::Tool {
            id: format!("agent:{}", self.id),
            twin: 1,
            name: format!("子智能体「{}」", self.name),
            brief: format!("{} 步{}", self.track.steps.len(), self.rests().map_or(String::new(), |words| format!(" · {words}"))),
            status: match self.mood() {
                "waiting" => "等着",
                "done" => "交回了",
                "failed" => "没做成",
                "stopped" => "停掉了",
                _ => "在跑",
            },
            lines: None,
            media: Vec::new(),
            arguments: serde_json::json!({ "task": self.task }),
            result: self.reply.clone(),
            icon: Some(crate::icon::Icon::Robot),
        }
    }

    pub fn running(&self) -> bool {
        matches!(self.state.as_str(), "running" | "waiting")
    }

    /// 画成哪种状态：等额度、等网的和排着队的一样，没在动
    pub fn mood(&self) -> &str {
        if self.rest.is_some() { "waiting" } else { &self.state }
    }

    /// 在等额度、等网的话怎么说
    pub fn rests(&self) -> Option<String> {
        self.rest.map(crate::usage::Rest::words)
    }

    /// 到 now 干了多久（毫秒）
    pub fn took(&self, now: i64) -> i64 {
        (if self.running() { now } else { self.finished } - self.started).max(0)
    }
}

/// 对话里有自己一行的那个：主智能体派的就是它自己，再往下派的往上数
pub fn top<'a>(all: &'a [Rec], id: &str) -> Option<&'a Rec> {
    let of = |id: &str| all.iter().find(|r| r.id == id);
    std::iter::successors(of(id), |r| of(r.parent.as_deref()?)).take(8).last()
}

/// 派子智能体的工具
pub fn spawns(tool: &str) -> bool {
    ["delegate_task", "run_parallel_tasks", "run_workflow"].contains(&tool)
}

/// 真的时间 → 图上的时间（秒）：有人干活的段照长度，空当压短
struct Scale {
    /// (段的开头, 段的结尾, 图上从哪开始)，按先后
    spans: Vec<(i64, i64, i64)>,
}

impl Scale {
    fn new(mut busy: Vec<(i64, i64)>) -> Scale {
        busy.sort();
        let mut merged: Vec<(i64, i64)> = Vec::new();
        for (a, b) in busy {
            match merged.last_mut() {
                Some(last) if a <= last.1 => last.1 = last.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        let (mut at, mut prev) = (0, None);
        let spans = merged
            .into_iter()
            .map(|(a, b)| {
                at += prev.map_or(0, |p: i64| (a - p).min(IDLE));
                let span = (a, b, at);
                at += b - a;
                prev = Some(b);
                span
            })
            .collect();
        Scale { spans }
    }

    fn at(&self, t: i64) -> f32 {
        let i = self.spans.partition_point(|s| s.0 <= t).saturating_sub(1);
        let Some(&(a, b, from)) = self.spans.get(i) else { return 0.0 };
        let over = (t - b).clamp(0, IDLE);
        ((from + (t.min(b) - a).max(0) + over) as f64 / 1000.0) as f32
    }
}

/// 拼成 Agent 树要的一段会话。live：主智能体正在干；now：大脑那台现在几点
pub fn assemble(main: Track, recs: &[Rec], live: bool, now: i64) -> Session {
    let end_of = |s: &Entry| s.at + s.ms.unwrap_or((now - s.at).max(0));
    let mut busy: Vec<(i64, i64)> = main.steps.iter().map(|s| (s.at, end_of(s))).collect();
    // 一句话交过去到它开口之间也算在干
    for (i, (at, _)) in main.turns.iter().enumerate() {
        let next = main.turns.get(i + 1).map_or(i64::MAX, |t| t.0);
        let last = main.steps.iter().filter(|s| (*at..next).contains(&s.at)).map(&end_of).max();
        busy.push((*at, if live && i + 1 == main.turns.len() { now.max(*at) } else { last.unwrap_or(*at).max(*at) }));
    }
    busy.extend(recs.iter().map(|r| (r.started, if r.running() { now.max(r.started) } else { r.finished })));
    let scale = Scale::new(busy);
    let end = scale.spans.last().map(|s| scale.at(s.1)).unwrap_or(0.0).max(0.1);
    let steps = |track: &Track| -> Vec<Step> {
        let mut steps: Vec<Step> = track
            .steps
            .iter()
            .map(|s| {
                let t = scale.at(s.at);
                let (kind, shape) = match s.kind {
                    "thinking" => (StepKind::Think, Shape::Think),
                    "text" => (StepKind::Text, Shape::Text),
                    _ if spawns(&s.name) => (StepKind::Spawn, Shape::Team),
                    _ => (StepKind::Tool, of_tool(&s.name)),
                };
                Step { t, d: (scale.at(end_of(s)) - t).max(0.05), kind, shape, label: s.label.clone(), fail: !s.ok }
            })
            .collect();
        steps.sort_by(|a, b| a.t.total_cmp(&b.t));
        steps
    };
    let place = |id: &str| recs.iter().position(|r| r.id == id).map(|i| i + 1);
    let mut agents = vec![Agent {
        id: 0,
        key: String::new(),
        parent: None,
        name: "主智能体".into(),
        main: true,
        live,
        wait: false,
        asks: false,
        fail: false,
        task: main.turns.last().map(|t| t.1.clone()).unwrap_or_default(),
        reply: String::new(),
        start: 0.0,
        end,
        steps: steps(&main),
    }];
    for (i, r) in recs.iter().enumerate() {
        agents.push(Agent {
            id: i + 1,
            key: r.id.clone(),
            parent: Some(r.parent.as_deref().and_then(place).unwrap_or(0)),
            name: r.name.clone(),
            main: false,
            live: r.running(),
            wait: r.mood() == "waiting",
            asks: false,
            fail: matches!(r.state.as_str(), "failed" | "stopped"),
            task: r.task.clone(),
            reply: r.reply.clone(),
            start: scale.at(r.started),
            // 还在跑的没有头：画到「现在」
            end: if r.running() { f32::INFINITY } else { scale.at(r.finished) },
            steps: steps(&r.track),
        });
    }
    Session { turns: main.turns.iter().map(|(at, said)| (scale.at(*at), said.clone())).collect(), agents, end }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_time_is_squeezed() {
        let s = Scale::new(vec![(1_000_000, 1_010_000), (1_005_000, 1_020_000), (9_000_000, 9_003_000)]);
        assert_eq!([1_000_000, 1_020_000, 1_022_000, 5_000_000, 9_000_000, 9_003_000].map(|t| s.at(t)), [0.0, 20.0, 22.0, 24.0, 24.0, 27.0]);
    }

    /// 子智能体重写的那段另起一段，不接在前一段后面；和重新读来的一样
    #[test]
    fn what_a_helper_writes_again_stands_apart() {
        let said = |rec: &Rec| rec.track.steps.iter().map(|s| (s.kind, s.said.clone(), s.label.clone())).collect::<Vec<_>>();
        let agent = |transcript: Value| json!({ "id": "a1", "name": "小助手", "state": "running", "transcript": transcript });
        let mut all = vec![Rec::new(&agent(json!([])), 0)];
        let steps = [json!({ "text": "没人" }), json!({ "text": "补话" }), json!({ "text": "\n\n看到", "apart": true }), json!({ "text": "了" })];
        for (at, data) in (1000..).zip(steps) {
            hear(&mut all, "agent.event", &json!({ "agent": "a1", "type": "text", "data": data }), at);
        }
        let again = json!([{ "type": "text", "text": "没人补话", "at": 1000, "ms": 1 }, { "type": "text", "text": "看到了", "apart": true, "at": 1002, "ms": 1 }]);
        assert_eq!(said(&all[0]), [("text", "没人补话".into(), "没人补话".into()), ("text", "看到了".into(), "看到了".into())]);
        assert_eq!(said(&all[0]), said(&Rec::new(&agent(again), 0)));
    }

    /// 它读到、写出来的图片、声音、视频：边做边收的和重新读来的一样
    #[test]
    fn keeps_what_a_helper_saw_and_made() {
        let agent = |transcript: Value| json!({ "id": "a1", "name": "小助手", "state": "running", "transcript": transcript });
        let seen = |rec: &Rec| rec.track.steps.iter().map(|s| s.media.clone()).collect::<Vec<_>>();
        let mut all = vec![Rec::new(&agent(json!([])), 0)];
        hear(&mut all, "agent.event", &json!({ "agent": "a1", "type": "tool", "data": { "id": "x", "name": "write_file", "arguments": {} } }), 1000);
        assert_eq!(seen(&all[0]), [Vec::<String>::new()]);
        hear(&mut all, "agent.event", &json!({ "agent": "a1", "type": "result", "data": { "id": "x", "ok": true, "text": "好", "media": ["/w/图.png", "/w/片.mp4"] } }), 2000);
        assert_eq!(seen(&all[0]), [["/w/图.png", "/w/片.mp4"]]);
        let again = json!([{ "type": "tool", "call": "x", "name": "write_file", "status": "succeeded", "at": 1000, "ms": 1000, "media": ["/w/图.png", "/w/片.mp4"] }]);
        assert_eq!(seen(&all[0]), seen(&Rec::new(&agent(again), 0)));
        // 主智能体的在对话里，这里不留
        let mut main = Track::default();
        main.event("tool", &json!({ "id": "x", "name": "write_file" }), 1000);
        main.event("result", &json!({ "id": "x", "ok": true, "media": ["/w/图.png"] }), 2000);
        assert!(main.steps[0].media.is_empty());
    }

    #[test]
    fn finds_whose_row_it_is_and_since_when() {
        let rec = |id: &str, parent: Option<&str>| Rec::new(&json!({ "id": id, "parent": parent, "state": "running" }), 0);
        let all = [rec("a", None), rec("b", Some("a")), rec("c", Some("b")), rec("d", None)];
        let of = |id: &str| top(&all, id).map(|r| r.id.as_str());
        assert_eq!(["a", "b", "c", "d", "没有"].map(of), [Some("a"), Some("a"), Some("a"), Some("d"), None]);
        let mut track = Track::default();
        for (call, at) in [("x", 1000), ("y", 2000)] {
            track.event("tool", &json!({ "id": call, "name": "write_file" }), at);
        }
        track.event("result", &json!({ "id": "x", "ok": true }), 3000);
        assert_eq!((track.began("x"), track.began("y"), track.began("z")), (None, Some(2000), None));
        // 有的服务每一轮从头编号：说的是这一次
        track.event("tool", &json!({ "id": "x", "name": "write_file" }), 4000);
        assert_eq!(track.began("x"), Some(4000));
    }

    #[test]
    fn events_and_the_stored_record_give_the_same_picture() {
        let t0 = 1_766_390_400_000;
        let mut live = Track::default();
        live.turn(t0, "干活\n第二行");
        live.event("thinking", &json!({ "text": "先" }), t0 + 1000);
        live.event("thinking", &json!({ "text": "想想\n再" }), t0 + 2000);
        live.event("thinking", &json!({ "text": "说" }), t0 + 2000); // 第二行不接在标题上
        live.event("tool", &json!({ "id": "c1", "name": "read_file", "arguments": { "path": "a.md" } }), t0 + 2500);
        live.event("result", &json!({ "id": "c1", "ok": false }), t0 + 4000);
        live.event("tool", &json!({ "id": "c2", "name": "delegate_task", "arguments": { "name": "小助手" } }), t0 + 4000);
        live.end(t0 + 5000);
        let mut again = Track::default();
        again.turn(t0, "干活");
        for s in live.stored() {
            again.push(s["type"].as_str().unwrap(), (s["call"].as_str().unwrap(), s["name"].as_str().unwrap()), s["at"].as_i64().unwrap(), s["ms"].as_i64(), s["label"].as_str().unwrap(), s["ok"] == true);
        }
        let agent = json!({ "id": "a1", "name": "小助手", "state": "done", "started": "2025-12-22T08:00:04Z", "finished": "2025-12-22T08:00:09Z", "transcript": [
            { "type": "tool", "call": "x", "name": "run_shell", "arguments": "{\"command\":\"ls\"}", "status": "failed", "at": t0 + 4500, "ms": 700 } ] });
        let draw = |main: Track| {
            let s = assemble(main, &[Rec::new(&agent, 0)], false, t0 + 99_000);
            let steps = |i: usize| s.agents[i].steps.iter().map(|p| format!("{:.1}+{:.1} {:?} {}{}", p.t, p.d, p.shape, p.label, if p.fail { " ✗" } else { "" })).collect::<Vec<_>>();
            (steps(0), steps(1), s.agents[1].start, s.agents[1].end, s.end, s.turns)
        };
        // 派活的那一步认得出来：时间线上是它自己的颜色
        let s = assemble(again.clone(), &[], false, t0 + 99_000);
        assert!(s.agents[0].steps.last().is_some_and(|p| p.kind == StepKind::Spawn));
        let got = draw(live);
        assert_eq!(got.0, ["1.0+1.0 Think 先想想", "2.5+1.5 Read 读文件 a.md ✗", "4.0+1.0 Team 派子智能体 小助手"]);
        assert_eq!(got.1, ["4.5+0.7 Run 跑命令 ls ✗"]);
        assert_eq!((got.2, got.3, got.4), (4.0, 9.0, 9.0));
        assert_eq!(got, draw(again));

        // 最后一步一下子就完了：到头时主智能体不算还在跑
        let mut short = Track::default();
        short.turn(t0, "干活");
        short.push("text", ("", ""), t0 + 1000, Some(0), "好了", true);
        let s = assemble(short, &[], false, t0 + 99_000);
        assert!(matches!(s.agents[0].state(s.end), crate::agents::St::Idle));
    }
}
