//! 会话列表的层次：从一段会话里开出来的排在它下面、往右缩。

use crate::brain::Summary;
use std::collections::{BTreeSet, HashMap};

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
    // 自己置顶的单独放在上面；上一层删掉了的自己算一家
    let places: HashMap<&str, usize> = all.iter().enumerate().map(|(i, s)| (s.id.as_str(), i)).collect();
    let up = |i: usize| all[i].parent.as_ref().filter(|_| !all[i].pinned).and_then(|id| places.get(id.as_str()).copied());
    // 坏了的存档会互相指着：转不出去的也自己算一家
    let loops = |i: usize| {
        let mut at = up(i);
        for _ in 0..all.len() {
            match at {
                None => return false,
                Some(x) if x == i => break,
                Some(x) => at = up(x),
            }
        }
        at.is_some()
    };
    let ups: Vec<Option<usize>> = (0..all.len()).map(|i| up(i).filter(|_| !loops(i))).collect();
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
            out[i].shut = out[i].kids > 0 && shut.contains(&all[out[i].at].id);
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
    families.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
                dir: String::new(),
                working: false,
                team: false,
                pinned: id.ends_with('!'),
                queue: Vec::new(),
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
    }
}
