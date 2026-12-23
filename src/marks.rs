//! 成绩：一段对话交付 12 小时后判一次，一次做好了没有、有没有被追问。edith-friday 判的（和 Friday 是同一份），
//! 记忆页写最近 7 天 / 30 天的，提示词那页写每一版的。走助手那条连接的 `memory.get`，旧的给的是空的，不写。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::improve::text;
use crate::pages::Kind;
use crate::{Opts, State};

/// 「5 件事，一次交付 80%，追问 20%」；一件都没有是 None
fn score(m: &Value) -> Option<String> {
    let tasks = m["tasks"].as_i64().filter(|n| *n > 0)?;
    Some(format!("{tasks} 件事，一次交付 {}，追问 {}", text(m, "firstPassText"), text(m, "followupText")))
}

/// 记忆页那一行；那头太旧、还没拿到是空的
pub fn line(marks: &Value) -> String {
    if text(&marks["metrics"]["month"], "firstPassText").is_empty() {
        return String::new();
    }
    match (score(&marks["metrics"]["week"]), score(&marks["metrics"]["month"])) {
        (week, Some(month)) => format!("最近 7 天 {} · 30 天 {month}", week.unwrap_or("没有判过的".into())),
        _ => "成绩：还没有判过的对话（做完 12 小时后判一次）".into(),
    }
}

/// 这一版提示词最近 30 天的
pub fn of(marks: &Value, version: &str) -> Option<String> {
    marks["byVersion"].as_array()?.iter().find(|m| text(m, "version") == version).and_then(score)
}

impl State {
    /// 打开这两页时问一遍
    pub fn follow_marks(&mut self, o: &Opts) {
        if !matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Memory { editing: None, .. } | Kind::Prompts(_))) {
            self.aide.marked = false;
            return;
        }
        if self.aide.sender().is_none() && self.aide.status.is_empty() {
            self.reach_aide(o);
        }
        if self.aide.connected() && !std::mem::replace(&mut self.aide.marked, true) {
            // 只要成绩，记忆一条就够（0 是全都要）
            self.aide.ask("memory.get", json!({ "recent": 1 }), Ask::Marks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_well_it_did() {
        let m = |tasks: i64, first: &str, more: &str| json!({ "tasks": tasks, "firstPassText": first, "followupText": more });
        let marks = json!({ "metrics": { "week": m(0, "还没有", "还没有"), "month": m(5, "80%", "20%") }, "byVersion": [{ "version": "c495af1", "tasks": 5, "firstPassText": "80%", "followupText": "20%" }] });
        assert_eq!(line(&marks), "最近 7 天 没有判过的 · 30 天 5 件事，一次交付 80%，追问 20%");
        assert_eq!(of(&marks, "c495af1").unwrap(), "5 件事，一次交付 80%，追问 20%");
        assert_eq!(of(&marks, "别的"), None);
        assert!(line(&json!({ "metrics": { "week": m(0, "还没有", "还没有"), "month": m(0, "还没有", "还没有") } })).contains("还没有判过"));
        // 旧的、还没拿到
        assert_eq!((line(&json!({ "metrics": { "month": m(0, "", "") } })), line(&Value::Null)), (String::new(), String::new()));
    }
}
