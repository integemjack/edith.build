//! 文件改动那页的差异：旧的、新的两份 → 一行一行要画的（改动前后各留三行，中间的省掉）。

use std::time::Duration;

use similar::{ChangeTag, TextDiff};

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// 中间省掉了几行
    Gap(usize),
    Same(usize, String),
    /// 加的（新的第几行）、删的（旧的第几行）
    Add(usize, String),
    Del(usize, String),
}

/// 一行最多画这么多字
const WIDE: usize = 600;

pub fn rows(old: &str, new: &str) -> Vec<Row> {
    let diff = TextDiff::configure().timeout(Duration::from_millis(100)).diff_lines(old, new);
    let mut out = Vec::new();
    // 上一段画到新的第几行
    let mut shown = 0;
    for group in diff.grouped_ops(3) {
        let start = group.first().map_or(shown, |op| op.new_range().start);
        if start > shown {
            out.push(Row::Gap(start - shown));
        }
        for change in group.iter().flat_map(|op| diff.iter_changes(op)) {
            let text = clean(change.value());
            let at = |i: Option<usize>| i.map_or(0, |i| i + 1);
            out.push(match change.tag() {
                ChangeTag::Equal => Row::Same(at(change.new_index()), text),
                ChangeTag::Insert => Row::Add(at(change.new_index()), text),
                ChangeTag::Delete => Row::Del(at(change.old_index()), text),
            });
        }
        shown = group.last().map_or(shown, |op| op.new_range().end);
    }
    let total = new.lines().count();
    if !out.is_empty() && total > shown {
        out.push(Row::Gap(total - shown));
    }
    out
}

fn clean(line: &str) -> String {
    let line = line.trim_end_matches(['\n', '\r']);
    let mut out = String::with_capacity(line.len());
    for c in line.chars().take(WIDE) {
        match c {
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    if line.chars().nth(WIDE).is_some() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_three_lines_around_a_change() {
        let old: String = (1..=20).map(|n| format!("{n}\n")).collect();
        let new = old.replace("10\n", "\t十\n");
        let got = rows(&old, &new);
        assert_eq!((&got[0], got.last().unwrap()), (&Row::Gap(6), &Row::Gap(7)));
        assert!(got.contains(&Row::Del(10, "10".into())) && got.contains(&Row::Add(10, "    十".into())), "{got:?}");
        assert_eq!(got.len(), 10);
        assert_eq!(rows("", "a\nb"), [Row::Add(1, "a".into()), Row::Add(2, "b".into())]);
        assert!(rows("a\n", "a\n").is_empty());
    }
}
