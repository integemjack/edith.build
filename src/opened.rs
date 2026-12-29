//! 点开了哪几行：各段会话各记各的，换一段、关了程序再回来，点开着的还开着。
//!
//! 画的时候认一行靠它的键（`Row::key`），键里有消息的编号、同号的第几步：重新取一遍就变了，别的会话里也有一样的。
//! 所以存下来的是记号，照这一行写的算；取到消息时再对出它现在的键。助手页的行编号不会变，键就是记号。

use std::collections::HashSet;

use sha2::{Digest, Sha256};

use crate::State;
use crate::brain::{self, Block, Msg};

/// 派出去的子智能体那行：编号哪儿都不重，键就是记号
const AGENT: &str = "agent:";
/// 收成一行的几步：第一步的键、记号后面加上它
pub const RUN: &str = "…";

/// 这一行的记号：哪句话起的那一轮、写的是什么。同一轮里一模一样的两步分不开
fn mark(said: &str, b: &Block) -> Option<String> {
    let what = match b {
        Block::Tool(t) => [t.id.as_str(), &t.name, &t.brief],
        Block::Think(t) => ["", "想", t.trim()],
        Block::Fold(title, t) => ["", title, t.trim()],
        Block::Note(t) => ["", "说", t.trim()],
        _ => return None,
    };
    let mut all = Sha256::new();
    for part in [said].iter().chain(&what) {
        all.update(part.len().to_le_bytes());
        all.update(part);
    }
    Some(all.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect())
}

/// 键是这个的那行，记号是什么。还在想的没有：写完了才知道是哪一段
fn mark_of(msgs: &[&Msg], live: bool, key: &str) -> Option<String> {
    if key.starts_with(AGENT) {
        return Some(key.into());
    }
    let (bare, run) = key.strip_suffix(RUN).map_or((key, ""), |bare| (bare, RUN));
    let (i, n) = msgs.iter().enumerate().rev().find_map(|(i, m)| (0..m.blocks.len()).find(|n| brain::key(m, *n) == bare).map(|n| (i, n)))?;
    if live && i + 1 == msgs.len() && brain::thinking(msgs[i]) == Some(n) {
        return None;
    }
    let said = msgs[..=i].iter().rfind(|m| m.starts()).map_or("", |m| m.text());
    mark(said, &msgs[i].blocks[n]).map(|mark| mark + run)
}

/// 记着点开过的，在这几条里现在是哪几个键
fn keys(msgs: &[&Msg], fresh: impl Fn(&Msg) -> bool, marks: &[String]) -> Vec<String> {
    let marks: HashSet<&str> = marks.iter().map(String::as_str).collect();
    let mut out: Vec<String> = marks.iter().filter(|m| m.starts_with(AGENT)).map(|m| m.to_string()).collect();
    let mut said = "";
    for m in msgs {
        if m.starts() {
            said = m.text();
        }
        for (n, b) in m.blocks.iter().enumerate().filter(|_| fresh(m)) {
            let Some(mark) = mark(said, b) else { continue };
            let key = brain::key(m, n);
            if marks.contains(format!("{mark}{RUN}").as_str()) {
                out.push(format!("{key}{RUN}"));
            }
            if marks.contains(mark.as_str()) {
                out.push(key);
            }
        }
    }
    out
}

impl State {
    /// 正画着的那页点开了哪几行
    pub fn opened_here(&self) -> &HashSet<String> {
        if self.at_aide() { &self.aide.open } else { &self.open }
    }

    /// 收着的点开、点开着的收起，记到这段名下。回点开了没有
    pub fn turn_row(&mut self, key: &str) -> bool {
        let aide = self.at_aide();
        let open = if aide { &mut self.aide.open } else { &mut self.open };
        let on = !open.remove(key);
        if on {
            open.insert(key.into());
        }
        if aide {
            self.kept.borrow_mut().open_row(&self.aide_key(), key.into(), on);
        } else if !self.note_row(key, on) && on {
            self.unnoted.push(key.into());
        }
        on
    }

    /// 回记下了没有
    fn note_row(&self, key: &str, on: bool) -> bool {
        let (Some(id), Some(mark)) = (self.brain.current(), mark_of(&self.brain.messages().0, self.brain.generating(), key)) else { return false };
        self.kept.borrow_mut().open_row(id, mark, on);
        true
    }

    /// 新画上来的几条里，以前点开过的接着开着；想着的时候点开的，想完了记下
    pub fn open_again(&mut self) {
        for key in std::mem::take(&mut self.unnoted) {
            if self.open.contains(&key) && !self.note_row(&key, true) {
                self.unnoted.push(key);
            }
        }
        let kept = self.kept.borrow();
        let marks = self.brain.current().map_or(&[][..], |id| kept.opened(id));
        if !marks.is_empty() {
            let drawn: HashSet<&str> = self.chat.msg_ids().into_iter().collect();
            self.open.extend(keys(&self.brain.messages().0, |m| !drawn.contains(m.id.as_str()), marks));
        }
    }
}

#[cfg(test)]
pub mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::brain::history;

    /// 每一行的记号、照记号找回来的键
    pub fn marks(msgs: &[&Msg]) -> (Vec<String>, HashSet<String>) {
        let all = msgs.iter().flat_map(|m| (0..m.blocks.len()).map(|n| brain::key(m, n)));
        let marks: Vec<String> = all.filter_map(|key| mark_of(msgs, false, &key)).collect();
        let keys = keys(msgs, |_| true, &marks).into_iter().collect();
        (marks, keys)
    }

    fn call(thought: &str, id: &str, command: &str) -> [Value; 2] {
        let call = json!({ "id": id, "function": { "name": "run_shell", "arguments": json!({ "command": command }).to_string() } });
        [json!({ "role": "assistant", "content": "", "reasoning_content": thought, "tool_calls": [call] }), json!({ "role": "tool", "tool_call_id": id, "content": "退出码 0" })]
    }

    fn ask(text: &str, at: i64) -> Value {
        json!({ "role": "user", "content": text, "x_edith_at": at })
    }

    #[test]
    fn finds_the_same_rows_again() {
        let mut items = vec![ask("查账", 1)];
        items.extend(call("先看三月", "call_0", "cat 三月"));
        items.extend(call("再看四月", "call_1", "cat 四月"));
        items.push(json!({ "role": "assistant", "content": "查完了" }));
        let msgs = history(&items, 0);
        let msgs: Vec<&Msg> = msgs.iter().collect();
        let of = |key: &str| mark_of(&msgs, false, key).unwrap();
        let open = [of("h1#0"), of("call_1"), of("call_0…"), of("agent:a1")];
        let found = |msgs: &[Msg], marks: &[String]| {
            let mut keys = keys(&msgs.iter().collect::<Vec<_>>(), |_| true, marks);
            keys.sort();
            keys
        };
        assert_eq!(found(&history(&items, 0), &open), ["agent:a1", "call_0…", "call_1", "h1#0"]);
        // 前面又取来几条，消息的编号都变了
        assert_eq!(found(&history(&items, 40), &open), ["agent:a1", "call_0…", "call_1", "h41#0"]);
        // 编号每回从头编的：别的会话、这段下一轮里同号的不算
        let mut other = vec![ask("查税", 1)];
        other.extend(call("先看三月", "call_0", "cat 三月"));
        other.extend(call("再看五月", "call_1", "cat 五月"));
        assert_eq!(found(&history(&other, 0), &open[..3]), [""; 0]);
        // 画着的不再动：你收起来的不会又开
        assert_eq!(keys(&msgs, |m| m.id != "h1", &open[..3]), [""; 0]);
        assert_eq!(mark_of(&msgs, false, "没有这行"), None);
    }

    /// 有的服务每回都从头编号：一轮里同号的两步，点开后一步，前一步不跟着开
    #[test]
    fn tells_steps_with_one_number_apart() {
        let mut items = vec![ask("查账", 1)];
        items.extend(call("先看三月", "call_0", "cat 三月"));
        items.extend(call("再看四月", "call_0", "cat 四月"));
        let mut msgs = history(&items, 0);
        let steps = msgs.iter_mut().flat_map(|m| &mut m.blocks).filter_map(|b| if let Block::Tool(t) = b { Some(t) } else { None });
        steps.zip(1..).for_each(|(t, n)| t.twin = n);
        let msgs: Vec<&Msg> = msgs.iter().collect();
        assert_eq!(keys(&msgs, |_| true, &[mark_of(&msgs, false, "call_0~2").unwrap()]), ["call_0~2"]);
    }

    /// 干活时补充的话不算另起一轮
    #[test]
    fn a_word_in_the_middle_changes_nothing() {
        let mut items = vec![ask("查账", 1)];
        items.extend(call("先看三月", "call_0", "cat 三月"));
        items.push(json!({ "role": "user", "content": "（用户在你工作时补充了下面这段）\n快点" }));
        items.extend(call("再看四月", "call_1", "cat 四月"));
        let msgs = history(&items, 0);
        assert_eq!(msgs.iter().filter(|m| m.starts()).count(), 1);
        assert_eq!(mark("查账", &msgs[3].blocks[1]), mark_of(&msgs.iter().collect::<Vec<_>>(), false, "call_1"));
    }

    /// 正在想的还没有记号，想完了才有
    #[test]
    fn a_thought_counts_when_it_is_done() {
        let mut m = Msg::new("t-1".into(), false, vec![Block::Think("先看".into())]);
        let of = |m: &Msg, live: bool| mark_of(&[m], live, "t-1#0");
        assert_eq!(of(&m, true), None);
        assert!(of(&m, false).is_some());
        m.blocks[0] = Block::Think("先看看哪个文件\n".into());
        m.blocks.push(Block::Text("好".into()));
        // 存档里两头的空行去掉了
        assert_eq!(of(&m, true), mark("", &Block::Think("先看看哪个文件".into())));
    }
}
