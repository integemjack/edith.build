//! 会话列表的层次：从一段会话里开出来的排在它下面、往右缩。

use crate::brain::Summary;
use std::collections::{BTreeSet, HashMap};

/// 对话里写着的一段会话「会话「甲」（1a2b3c4d）」：s 从「会话「」开始；给人看的（不带编号）、编号、一共几个字节
pub fn mention(s: &str) -> Option<(&str, &str, usize)> {
    const SHUT: &str = "」（";
    let line = s.strip_prefix("会话「")?.split('\n').next()?;
    let start = s.len() - s.strip_prefix("会话「")?.len();
    // 名字里的「」要成对：前面提到的没带编号时，别连后面那段一起当成名字
    let mut deep = 0;
    let last = line.char_indices().find(|(_, c)| {
        deep += (*c == '「') as i32 - (*c == '」') as i32;
        deep < 0
    });
    let last = last.map_or(line.len(), |(at, _)| at);
    line.match_indices(SHUT).take_while(|(at, _)| *at <= last).find_map(|(at, _)| {
        let id = line[at + SHUT.len()..].split('）').next().filter(|id| id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let end = start + at + SHUT.len() + id.len();
        s[end..].starts_with('）').then(|| (&s[..start + at + '」'.len_utf8()], id, end + '）'.len_utf8()))
    })
}

/// 状态板上有的短号换成的样子「[#3f2a](session:编号)」（board.rs 的 linked）：写着什么、编号、一共几个字节
fn tagged(s: &str) -> Option<(&str, &str, usize)> {
    let (name, rest) = s.strip_prefix('[')?.split_once("](session:")?;
    let (id, _) = rest.split_once(')')?;
    (name.starts_with('#') && !name.contains([' ', '['])).then_some((name, id, name.len() + id.len() + "[](session:)".len()))
}

/// 「会话」两个字后面的才算链接：「子会话「甲」」不从词中间断开
pub const WORD: &str = "会话";

/// 去掉那些编号的字；提到的会话的「名字」在第几个字节到第几个、编号
pub fn mentions(s: &str) -> (String, Vec<(std::ops::Range<usize>, &str)>) {
    let (mut out, mut found, mut rest) = (String::with_capacity(s.len()), Vec::new(), s);
    while let Some(at) = [rest.find("会话「"), rest.find("[#")].into_iter().flatten().min() {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with('[') {
            let (name, id, len) = tagged(rest).unwrap_or(("[", "", 1));
            let start = out.len();
            out.push_str(name);
            if !id.is_empty() {
                found.push((start..out.len(), id));
            }
            rest = &rest[len..];
            continue;
        }
        let (name, id, len) = mention(rest).unwrap_or(("会话「", "", "会话「".len()));
        let start = out.len();
        out.push_str(name);
        if !id.is_empty() {
            found.push((start + WORD.len()..out.len(), id));
        }
        rest = &rest[len..];
    }
    out.push_str(rest);
    (out, found)
}

/// 写进话里的样子（名字太长的截短，同大脑 between.rs 的 name）
pub fn written(id: &str, title: &str) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = title.chars().take(24).collect();
    let name = if title.is_empty() { "没标题".into() } else if cut.len() < title.len() { format!("{}…", cut.trim_end()) } else { cut };
    format!("会话「{name}」（{}）", id.get(..8).unwrap_or(id).to_lowercase())
}

/// 对话里点了它：链接前面这几个字加编号
pub const GOTO: &str = "session:";

/// 每一层往右多少
pub const STEP: f32 = 14.0;

/// 列表里的一段
#[derive(Clone, Debug, PartialEq)]
pub struct Kin {
    /// 会话列表里的第几个
    pub at: usize,
    /// 第几层（主会话是 0）、下面一共几段、收着没有（收着没列出来的是哪几段）
    pub deep: usize,
    pub kids: usize,
    pub shut: bool,
    pub hidden: Vec<usize>,
    /// 最外面那段下面最近一次动是什么时候；它置顶没有
    pub latest: i64,
    pub pinned: bool,
    /// 按内容搜到的那一段
    pub text: Option<String>,
}

impl Kin {
    pub fn alone(at: usize, s: &Summary) -> Kin {
        Kin { at, deep: 0, kids: 0, shut: false, hidden: Vec::new(), latest: s.updated, pinned: s.pinned, text: None }
    }

    pub fn inset(&self) -> f32 {
        STEP * self.deep.min(3) as f32
    }
}

/// all（新的在前）排成从上到下的样子：置顶的在前，一家按里面最近动过的那段算；子会话照开的先后。
/// shut：收着的；now：打开着的那段，它上面的收着也列出来
pub fn tree(all: &[Summary], shut: &BTreeSet<String>, now: Option<&str>) -> Vec<Kin> {
    families(all, shut, now).into_iter().flatten().collect()
}

/// 一家一家分开的
pub fn families(all: &[Summary], shut: &BTreeSet<String>, now: Option<&str>) -> Vec<Vec<Kin>> {
    // 自己置顶的单独放在上面；上一层删掉了的自己算一家
    let places: HashMap<&str, usize> = all.iter().enumerate().map(|(i, s)| (s.id.as_str(), i)).collect();
    let up: Vec<Option<usize>> = all.iter().map(|s| s.parent.as_deref().filter(|_| !s.pinned).and_then(|id| places.get(id).copied())).collect();
    // 坏了的存档会互相指着：转不出去的也自己算一家
    let loops = |i: usize| std::iter::successors(up[i], |x| up[*x]).take(all.len()).any(|x| x == i);
    let ups: Vec<Option<usize>> = (0..all.len()).map(|i| up[i].filter(|_| !loops(i))).collect();
    let mut kids: Vec<Vec<usize>> = vec![Vec::new(); all.len()];
    for (i, up) in ups.iter().enumerate() {
        if let Some(up) = up {
            kids[*up].push(i);
        }
    }
    kids.iter_mut().for_each(|k| k.sort_by(|a, b| (all[*a].born, &all[*a].id).cmp(&(all[*b].born, &all[*b].id))));
    let mut families: Vec<Vec<Kin>> = Vec::new();
    for root in (0..all.len()).filter(|i| ups[*i].is_none()) {
        let mut out: Vec<Kin> = Vec::new();
        let mut stack = vec![(root, 0)];
        while let Some((at, deep)) = stack.pop() {
            out.push(Kin { deep, ..Kin::alone(at, &all[at]) });
            stack.extend(kids[at].iter().rev().map(|k| (*k, deep + 1)));
        }
        let latest = out.iter().map(|k| k.latest).max().unwrap_or(0);
        for i in 0..out.len() {
            out[i].kids = out[i + 1..].iter().take_while(|k| k.deep > out[i].deep).count();
            out[i].shut = out[i].kids > 0 && shut.contains(crate::fleet::raw(&all[out[i].at].id));
            (out[i].latest, out[i].pinned) = (latest, all[root].pinned);
        }
        // 收着的：下面的不列（打开着的那段留着）
        let mut shown: Vec<Kin> = Vec::new();
        let mut under: Option<usize> = None;
        for k in out {
            if let Some(by) = under.filter(|by| k.deep > shown[*by].deep) {
                if now != Some(all[k.at].id.as_str()) {
                    shown[by].hidden.push(k.at);
                    continue;
                }
            } else {
                under = k.shut.then_some(shown.len());
            }
            shown.push(k);
        }
        families.push(shown);
    }
    families.sort_by_key(|f| (!f[0].pinned, std::cmp::Reverse(f[0].latest)));
    families
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_sessions_in_a_text() {
        for name in ["会话「甲（一）」", "会话「问问会话「小的」」", "会话「没写完的「引…」"] {
            assert_eq!(mention(&format!("{name}（1a2b3c4d）说")), Some((name, "1a2b3c4d", name.len() + "（1a2b3c4d）".len())), "{name}");
        }
        for no in ["会话「甲」", "会话「甲」（1a2b3c4）", "会话「甲」（1a2b3c4z）", "会话「甲」（1a2b3c4d", "会话「甲\n乙」（1a2b3c4d）", "会话甲（1a2b3c4d）"] {
            assert_eq!(mention(no), None, "{no}");
        }
        let (text, found) = mentions("问会话「甲」（1a2b3c4d）和会话「乙」，还有会话「丙」（00000000）。");
        assert_eq!(text, "问会话「甲」和会话「乙」，还有会话「丙」。");
        assert_eq!(found.iter().map(|(at, id)| (&text[at.clone()], *id)).collect::<Vec<_>>(), [("「甲」", "1a2b3c4d"), ("「丙」", "00000000")]);
        let (text, found) = mentions("[#1] 跑单测 [#3f2a](session:3f2a1111-2222) 做完了");
        assert_eq!((text.as_str(), found.len(), &text[found[0].0.clone()], found[0].1), ("[#1] 跑单测 #3f2a 做完了", 1, "#3f2a", "3f2a1111-2222"));
        // 写进去的自己认得出；太长的、换行的名字收拾一下
        let id = "1A2B3C4D-0000-4000-8000-000000000000";
        assert_eq!(written(id, "甲\n乙"), "会话「甲 乙」（1a2b3c4d）");
        assert_eq!(written(id, ""), "会话「没标题」（1a2b3c4d）");
        let long = written(id, &"长".repeat(40));
        assert_eq!((long.chars().filter(|c| *c == '长').count(), mention(&long).map(|m| m.2)), (24, Some(long.len())));
    }

    /// id、上一层、什么时候动过；开的先后照 id
    fn some(rows: &[(&str, &str, i64)]) -> Vec<Summary> {
        let mut all: Vec<Summary> = rows
            .iter()
            .map(|(id, up, updated)| Summary {
                id: id.to_string(),
                title: id.to_string(),
                parent: (!up.is_empty()).then(|| up.to_string()),
                born: id.bytes().next().unwrap() as i64,
                updated: *updated,
                cwd: String::new(),
                working: false,
                team: false,
                asks: None,
                rests: false,
                pinned: id.ends_with('!'),
                waiting: Vec::new(),
            })
            .collect();
        all.sort_by_key(|s| std::cmp::Reverse(s.updated));
        all
    }

    fn drawn(all: &[Summary], shut: &[&str], now: Option<&str>) -> String {
        let shut = shut.iter().map(|s| s.to_string()).collect();
        tree(all, &shut, now).iter().map(|k| format!("{}{}{}", ">".repeat(k.deep), all[k.at].title, if k.kids > 0 { k.kids.to_string() } else { String::new() })).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn children_sit_under_their_parent() {
        // 子会话照开的先后；一家按里面最近动过的那段排
        let all = some(&[("a", "", 10), ("b", "a", 90), ("c", "a", 20), ("d", "c", 5), ("e", "", 50), ("f", "没了的", 60)]);
        assert_eq!(drawn(&all, &[], None), "a3 >b >c1 >>d f e");
        assert_eq!(tree(&all, &BTreeSet::new(), None)[0].latest, 90);
        // 收着的；打开着的那段还在
        assert_eq!(drawn(&all, &["a"], None), "a3 f e");
        assert_eq!(tree(&all, &["a".to_string()].into(), Some("d"))[0].hidden.len(), 2);
        assert_eq!(drawn(&all, &["a"], Some("d")), "a3 >>d f e");
        assert_eq!(drawn(&all, &["c", "e"], None), "a3 >b >c1 f e");
        // 置顶的在最上面：主会话带着下面的，子会话自己上去
        assert_eq!(drawn(&some(&[("a", "", 90), ("b!", "a", 10), ("c!", "", 5), ("d", "c!", 1)]), &[], None), "b! c!1 >d a");
        // 坏了的存档互相指着：不会转不出来，也不会找不到
        assert_eq!(drawn(&some(&[("a", "b", 1), ("b", "a", 2), ("c", "", 3)]), &[], None), "c b a");
        assert_eq!(drawn(&some(&[("a", "b", 1), ("b", "a", 2), ("x", "a", 3)]), &[], None), "a1 >x b");
    }
}
