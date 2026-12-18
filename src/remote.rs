//! 客户端手里的状态：会话列表、打开着的会话（消息树 + 选中的分支）、在生成的会话。
//! 全部以服务端为准：事件带的是完整快照，覆盖就行（REMOTE.md §5）。

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::chat::{LineKind, MsgView};

pub const ROOT: &str = "00000000-0000-0000-0000-000000000000";

#[derive(Clone)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub updated: i64,
    pub pinned: bool,
    pub dir: String,
}

pub fn summaries(v: &Value) -> Vec<Summary> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|s| Summary {
                    id: s["id"].as_str().unwrap_or("").to_string(),
                    title: s["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("新对话").to_string(),
                    updated: parse_iso(s["updatedAt"].as_str().unwrap_or("")),
                    pinned: s["pinned"].as_bool().unwrap_or(false),
                    dir: s["workingDirectoryName"].as_str().unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// ISO 8601（2026-12-18T10:46:07Z / +08:00 / 带小数秒）→ Unix 秒
pub fn parse_iso(s: &str) -> i64 {
    let b = s.as_bytes();
    if b.len() < 19 {
        return 0;
    }
    let n = |a: usize, l: usize| s.get(a..a + l).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
    let (y, mo, d, h, mi, se) = (n(0, 4), n(5, 2), n(8, 2), n(11, 2), n(14, 2), n(17, 2));
    // days_from_civil
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let mut t = days * 86400 + h * 3600 + mi * 60 + se;
    // 时区
    let rest = &s[19..];
    let rest = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if let Some(sign) = rest.chars().next().filter(|c| *c == '+' || *c == '-') {
        let tz = &rest[1..];
        let hh = tz.get(0..2).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        let mm = tz.get(3..5).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        let off = hh * 3600 + mm * 60;
        t -= if sign == '+' { off } else { -off };
    }
    t
}

pub fn ago(t: i64, now: i64) -> String {
    let d = (now - t).max(0);
    match d {
        0..=59 => "刚刚".into(),
        60..=3599 => format!("{} 分钟前", d / 60),
        3600..=86399 => format!("{} 小时前", d / 3600),
        _ => format!("{} 天前", d / 86400),
    }
}

pub struct Conv {
    pub id: String,
    pub title: String,
    pub nodes: HashMap<String, Value>,
    order: Vec<String>,
    selected: HashMap<String, String>,
}

fn parent(m: &Value) -> String {
    m["parentID"].as_str().unwrap_or(ROOT).to_string()
}

impl Conv {
    pub fn from_json(c: &Value) -> Conv {
        let mut conv = Conv { id: String::new(), title: String::new(), nodes: HashMap::new(), order: Vec::new(), selected: HashMap::new() };
        conv.replace(c);
        conv
    }

    /// 整段快照换上；返回变了内容的消息 id
    pub fn replace(&mut self, c: &Value) -> HashSet<String> {
        self.id = c["id"].as_str().unwrap_or("").to_string();
        self.title = c["title"].as_str().unwrap_or("").to_string();
        let mut changed = HashSet::new();
        let mut nodes = HashMap::new();
        let mut order = Vec::new();
        for n in c["nodes"].as_array().into_iter().flatten() {
            let id = n["id"].as_str().unwrap_or("").to_string();
            if self.nodes.get(&id) != Some(n) {
                changed.insert(id.clone());
            }
            order.push(id.clone());
            nodes.insert(id, n.clone());
        }
        self.nodes = nodes;
        self.order = order;
        self.selected = c["selectedChildren"]
            .as_object()
            .map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
            .unwrap_or_default();
        changed
    }

    /// 一条消息的新内容；返回它是不是新出现的（新出现要重算路径）
    pub fn set_message(&mut self, m: &Value) -> bool {
        let id = m["id"].as_str().unwrap_or("").to_string();
        let fresh = !self.nodes.contains_key(&id);
        if fresh {
            self.order.push(id.clone());
        }
        self.nodes.insert(id, m.clone());
        fresh
    }

    /// 当前分支：从根沿着选中的孩子往下走（没选的取最后一个孩子）
    pub fn path(&self) -> Vec<String> {
        let mut kids: HashMap<String, Vec<&String>> = HashMap::new();
        for id in &self.order {
            kids.entry(parent(&self.nodes[id])).or_default().push(id);
        }
        let mut out = Vec::new();
        let mut cur = ROOT.to_string();
        let mut seen = HashSet::new();
        loop {
            let next = match self.selected.get(&cur).filter(|n| self.nodes.contains_key(*n)) {
                Some(n) => n.clone(),
                None => match kids.get(&cur).and_then(|k| k.last()) {
                    Some(n) => (*n).clone(),
                    None => break,
                },
            };
            if !seen.insert(next.clone()) {
                break;
            }
            out.push(next.clone());
            cur = next;
        }
        out
    }
}

fn tool_line(t: &Value) -> String {
    let title = t["title"].as_str().filter(|s| !s.is_empty()).or(t["name"].as_str()).unwrap_or("工具");
    let who = t["agentName"].as_str().map(|a| format!("{a} · ")).unwrap_or_default();
    let status = match t["status"].as_str().unwrap_or("") {
        "running" => "在跑",
        "succeeded" => "完成",
        "failed" => "失败",
        "denied" => "没批准",
        "awaitingApproval" => "等你确认",
        other => other,
    };
    let steps = t["transcript"].as_array().map(|a| a.len()).unwrap_or(0);
    let steps = if steps > 0 { format!(" · {steps} 步") } else { String::new() };
    format!("{who}{title} · {status}{steps}")
}

/// 一条消息 → 要画的行（正文按行；思考、工具各收成一行）
pub fn view(m: &Value) -> MsgView {
    let user = m["role"].as_str() == Some("user");
    let mut lines: Vec<(LineKind, String)> = Vec::new();
    for b in m["blocks"].as_array().into_iter().flatten() {
        let k = &b["kind"];
        if let Some(t) = k["text"]["_0"].as_str() {
            if !lines.is_empty() && lines.last().is_some_and(|l| l.0 != LineKind::Body) {
                lines.push((LineKind::Body, String::new()));
            }
            for l in t.split('\n') {
                lines.push((LineKind::Body, l.to_string()));
            }
        } else if let Some(t) = k["thinking"]["_0"].as_str() {
            lines.push((LineKind::Think, format!("思考 · {} 字", t.chars().count())));
        } else if let Some(t) = k.get("tool").map(|x| &x["_0"]) {
            lines.push((LineKind::Tool, tool_line(t)));
        }
    }
    if let Some(e) = m["error"].as_str() {
        lines.push((LineKind::Tool, format!("出错：{e}")));
    }
    while lines.last().is_some_and(|l| l.0 == LineKind::Body && l.1.trim().is_empty()) && lines.len() > 1 {
        lines.pop();
    }
    MsgView { id: m["id"].as_str().unwrap_or("").to_string(), user, lines }
}
