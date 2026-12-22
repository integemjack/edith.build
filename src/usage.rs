//! 模型那家服务还剩多少：打开模型菜单时问一遍，写在模型名字下面。
//! 查的是 edith-friday（`services.usage`，密钥不出那台），没装助手的不显示。怎么写、哪些算用完和 Friday 一样。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::brain::{Model, parse_iso};
use crate::{Opts, Pref, State, when};

/// 多久之内不再问（用完了的一会儿就再问）
const FRESH: Duration = Duration::from_secs(300);
const FRESH_WARNING: Duration = Duration::from_secs(60);

/// 哪家：接口地址、密钥叫什么
type Key = (String, String);

#[derive(Default)]
pub struct Usage {
    asked: HashMap<Key, Instant>,
    lines: HashMap<Key, (String, bool)>,
}

fn key(m: &Model) -> Key {
    (m.url.clone(), m.secret.clone())
}

impl Usage {
    /// 该问的（同一家的几个模型只问一次）
    fn due(&mut self, models: &[Model]) -> Vec<Key> {
        let mut out = Vec::new();
        for k in models.iter().filter(|m| !m.secret.is_empty() || m.url.starts_with("power://")).map(key) {
            let fresh = if self.lines.get(&k).is_some_and(|l| l.1) { FRESH_WARNING } else { FRESH };
            if self.asked.get(&k).is_none_or(|at| at.elapsed() > fresh) {
                self.asked.insert(k.clone(), Instant::now());
                out.push(k);
            }
        }
        out
    }

    pub fn told(&mut self, k: Key, v: &Value) {
        match line(v, chrono::Utc::now().timestamp()) {
            Some(l) => self.lines.insert(k, l),
            // 这一次没查成：上次的还算数
            None if v["error"].is_string() => None,
            None => self.lines.remove(&k),
        };
    }

    pub fn of(&self, m: &Model) -> &str {
        self.lines.get(&key(m)).map_or("", |l| &l.0)
    }
}

impl State {
    /// 模型菜单开着：问一遍（没连着助手就先连）
    pub fn follow_usage(&mut self, o: &Opts) {
        if self.menu.as_ref().is_none_or(|m| m.pref != Pref::Engine) || !self.brain.manage {
            return;
        }
        if !self.aide.connected() {
            if self.aide.status.is_empty() {
                self.reach_aide(o);
            }
            return;
        }
        for (url, secret) in self.aide.usage.due(&self.brain.models) {
            // 不认得的地址当中转服务问问看（多半是 one-api 那类），不认就没有
            let params = json!({ "baseURL": url, "secretName": secret, "custom": true });
            self.aide.ask("services.usage", params, Ask::Usage(url, secret));
        }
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

/// 菜单里那一句、是不是该提醒
fn line(v: &Value, now: i64) -> Option<(String, bool)> {
    let (report, seen) = (&v["report"], &v["observed"]);
    let at = |t: i64| when::clock(t, when::today());
    let windows: Vec<(&str, &Value, f64)> = report["windows"].as_array().into_iter().flatten().filter_map(|w| Some((w["title"].as_str()?, w, used(w, now)?))).collect();
    let full = windows.iter().find(|w| w.2 >= 1.0);
    // 用完之后还没成功过，也没查到已经恢复
    if let Some(out) = time(&seen["quotaAt"]).filter(|t| time(&seen["okAt"]).is_none_or(|ok| ok <= *t)) {
        let back = match seen["quotaKind"].as_str() {
            Some("balance") => report["available"] == true || report["available"] != false && number(&report["balances"][0]["amount"]).is_some_and(|n| n > 0.0),
            _ => !windows.is_empty() && full.is_none(),
        };
        let resume = time(&seen["resumeAt"]);
        if !back && seen["quotaKind"] == "balance" {
            return Some(("余额不足，充值后恢复".into(), true));
        }
        if !back && resume.map_or(now - out < 7 * 86400, |t| t > now) {
            return Some((resume.map_or("额度用完了".into(), |t| format!("额度用完，{} 恢复", at(t))), true));
        }
    }
    if let Some((title, w, _)) = full {
        let reset = time(&w["resetAt"]).filter(|t| *t > now).map_or(String::new(), |t| format!("，{} 重置", at(t)));
        return Some((format!("{title}用完了{reset}"), true));
    }
    if !windows.is_empty() {
        // 用得最多的两段，照原来的先后
        let mut order: Vec<usize> = (0..windows.len()).collect();
        order.sort_by(|a, b| windows[*b].2.total_cmp(&windows[*a].2));
        order.truncate(2);
        order.sort();
        let said = order.iter().map(|i| {
            let (title, _, used) = windows[*i];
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
    fn asks_each_service_once() {
        let m = |id: &str, url: &str, secret: &str| Model { id: id.into(), url: url.into(), secret: secret.into(), ..Default::default() };
        let models = [m("1", "https://a", "A"), m("2", "https://a", "A"), m("3", "https://b", ""), m("4", "power://claudecode", "")];
        let mut u = Usage::default();
        assert_eq!(u.due(&models).len(), 2);
        assert!(u.due(&models).is_empty());
        u.told(("https://a".into(), "A".into()), &json!({ "report": { "balances": [{ "amount": 1, "currency": "CNY" }] } }));
        assert_eq!((u.of(&models[1]), u.of(&models[2])), ("余额 ¥1.00", ""));
        // 这回没查成：留着上次的
        u.told(("https://a".into(), "A".into()), &json!({ "error": "超时" }));
        assert_eq!(u.of(&models[0]), "余额 ¥1.00");
    }
}
