//! 文件改动那页的差异：旧的、新的两份 → 一行一行要画的（改动前后各留三行，中间的省掉）。

use std::time::Duration;

use similar::{ChangeTag, TextDiff};

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// 中间省掉的：旧的、新的里头从哪起（从 0 数），几行
    Gap { old: usize, new: usize, n: usize },
    /// 没变的：旧的、新的第几行
    Same(usize, usize, String),
    /// 加的（新的第几行）、删的（旧的第几行）
    Add(usize, String),
    Del(usize, String),
}

/// 一行最多画这么多字
const WIDE: usize = 600;
/// 省掉的只有这么几行就不省了
const FEW: usize = 2;

pub fn rows(old: &str, new: &str) -> Vec<Row> {
    let diff = TextDiff::configure().timeout(Duration::from_millis(100)).diff_lines(old, new);
    let mut out = Vec::new();
    // 上一段画到旧的、新的第几行
    let mut shown = (0, 0);
    let skip = |out: &mut Vec<Row>, (old, at): (usize, usize), n: usize| match n {
        0 => {}
        ..=FEW => out.extend(same(new, old, at, n)),
        _ => out.push(Row::Gap { old, new: at, n }),
    };
    for group in diff.grouped_ops(3) {
        let start = group.first().map_or(shown.1, |op| op.new_range().start);
        skip(&mut out, shown, start - shown.1);
        for change in group.iter().flat_map(|op| diff.iter_changes(op)) {
            let text = clean(change.value());
            let at = |i: Option<usize>| i.map_or(0, |i| i + 1);
            out.push(match change.tag() {
                ChangeTag::Equal => Row::Same(at(change.old_index()), at(change.new_index()), text),
                ChangeTag::Insert => Row::Add(at(change.new_index()), text),
                ChangeTag::Delete => Row::Del(at(change.old_index()), text),
            });
        }
        shown = group.last().map_or(shown, |op| (op.old_range().end, op.new_range().end));
    }
    if !out.is_empty() {
        skip(&mut out, shown, new.lines().count().saturating_sub(shown.1));
    }
    out
}

/// 没变的几行：旧的从 old、新的从 at 起
fn same(new: &str, old: usize, at: usize, n: usize) -> impl Iterator<Item = Row> {
    new.lines().skip(at).take(n).enumerate().map(move |(i, text)| Row::Same(old + i + 1, at + i + 1, clean(text)))
}

/// 省掉的那一段摆出来
pub fn unfold(rows: &mut Vec<Row>, i: usize, new: &str) {
    if let Some(&Row::Gap { old, new: at, n }) = rows.get(i) {
        rows.splice(i..=i, same(new, old, at, n));
    }
}

/// 拿得去用的改动（git apply、patch 认的那种写法）；path 是从工作目录算起的，status 是 A 新建 / D 删了
pub fn patch(path: &str, status: &str, old: &str, new: &str) -> String {
    let path = path.replace('\\', "/");
    let name = |side: &str, none: bool| if none { "/dev/null".to_string() } else { format!("{side}/{}", path.trim_start_matches('/')) };
    let diff = TextDiff::configure().timeout(Duration::from_secs(1)).diff_lines(old, new);
    diff.unified_diff().context_radius(3).header(&name("a", status == "A"), &name("b", status == "D")).to_string()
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
        assert_eq!((&got[0], got.last().unwrap()), (&Row::Gap { old: 0, new: 0, n: 6 }, &Row::Gap { old: 13, new: 13, n: 7 }));
        assert!(got.contains(&Row::Del(10, "10".into())) && got.contains(&Row::Add(10, "    十".into())), "{got:?}");
        assert_eq!(got.len(), 10);
        let mut whole = got.clone();
        unfold(&mut whole, 9, &new);
        unfold(&mut whole, 0, &new);
        unfold(&mut whole, 0, &new);
        assert_eq!((whole.len(), &whole[0], &whole[5], whole.last().unwrap()), (21, &Row::Same(1, 1, "1".into()), &Row::Same(6, 6, "6".into()), &Row::Same(20, 20, "20".into())));
        assert_eq!(rows("", "a\nb"), [Row::Add(1, "a".into()), Row::Add(2, "b".into())]);
        assert!(rows("a\n", "a\n").is_empty());
        // 前面多了一行：两边的行号错开；只隔一两行的不收
        let got = rows("a\nb\nc\nd\ne\n", "新\na\nb\nc\nd\ne\n");
        assert_eq!(got.last(), Some(&Row::Same(5, 6, "e".into())), "{got:?}");
    }

    /// 复制出去的真能用：git apply 打上去和新的一字不差
    #[test]
    fn a_copied_patch_applies() {
        let dir = std::env::temp_dir().join(format!("edith-patch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("子 目录")).unwrap();
        let long: String = (1..=40).map(|n| format!("第 {n} 行\n")).collect();
        let cases = [
            ("子 目录\\a b.txt", "M", long.clone(), long.replace("第 5 行\n", "\t五\n").replace("第 30 行\n", "")),
            ("新的.txt", "A", String::new(), "一\n二".into()),
            ("没了.txt", "D", "一\r\n二\r\n".into(), String::new()),
            ("尾巴.txt", "M", "一\n二".into(), "一\n二\n".into()),
        ];
        for (path, status, old, new) in cases {
            let file = dir.join(path.replace('\\', "/"));
            if status != "A" {
                std::fs::write(&file, &old).unwrap();
            }
            std::fs::write(dir.join("p"), patch(path, status, &old, &new)).unwrap();
            let out = std::process::Command::new("git").args(["-c", "core.autocrlf=false", "apply", "--whitespace=nowarn", "p"]).current_dir(&dir).env("GIT_CEILING_DIRECTORIES", std::env::temp_dir()).output().unwrap();
            assert!(out.status.success(), "{path}：{}\n{}", String::from_utf8_lossy(&out.stderr), patch(path, status, &old, &new));
            assert_eq!(std::fs::read_to_string(&file).ok(), (status != "D").then_some(new), "{path}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
