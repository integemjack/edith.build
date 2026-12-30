//! 设置 › 记忆：你让它记住的、它自己学到的。一条写到三行，点一下看全文；鼠标放上去出现常驻、改、归档、删掉。最下面是成绩（marks.rs）。
//! 存在大脑那台机器上，和 Friday 是同一份（`memory.*`）。

use crate::composer::Composer;
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::pages::{Kind, Page};
use crate::settings::{PART, ROW};
use crate::{Hit, State, look, wrap};

/// 正文一行多高、没点开时最多几行
const LINE: f32 = 20.0;
const MOST: usize = 3;
/// 右边四个按钮的地方
const SIDE: f32 = 142.0;

/// 一条画成几行：没点开的写到三行，后面还有的带「…」
fn lines(text: &str, open: bool, w: f32) -> Vec<String> {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if open {
        return wrap(&flat, 14.0, w);
    }
    // 三行怎么也写不下这么多字，后面的不用排
    let most = (w / 14.0 / 0.62) as usize * MOST + 40;
    let head: String = flat.chars().take(most).collect();
    let mut all = wrap(&head, 14.0, w);
    if all.len() > MOST {
        all.truncate(MOST);
        let last = &mut all[MOST - 1];
        last.pop();
        last.push('…');
    }
    all
}

fn tall(lines: usize) -> f32 {
    ROW + (lines.max(1) - 1) as f32 * LINE
}

/// 列表上面那句：一共几条、搜到几条
fn caption(query: &str, away: bool, here: usize, total: usize) -> String {
    match () {
        _ if !query.is_empty() && here == 0 => format!("没有和「{query}」对得上的，换几个词试试"),
        _ if !query.is_empty() => format!("和「{query}」对得上的 {total} 条"),
        _ if away => format!("归档了的 {total} 条：不再带给它，也查不到；恢复了从现在重新数"),
        _ if total > here => format!("最近更新的 {here} 条（一共 {total} 条，别的搜一下就能找到）"),
        _ if total == 0 => "还没有。对它说「记住……」，或者点上面的加号自己记一条".into(),
        _ => format!("一共 {total} 条"),
    }
}

impl State {
    pub fn list_memos(&mut self, query: String) {
        self.brain.page_error.clear();
        self.brain.forget_memos();
        let mut p = Page::new(Kind::Memory { open: None, editing: None, query: query.clone(), away: false });
        let mut search = Composer::new(&mut self.text.fs, 14.0);
        search.set(&query);
        p.fields = vec![search];
        self.sheet(p);
    }

    fn edit_memo(&mut self, i: Option<usize>) {
        self.brain.page_error.clear();
        let query = match self.page.as_ref().map(|p| &p.kind) {
            Some(Kind::Memory { query, .. }) => query.clone(),
            _ => String::new(),
        };
        let mut field = Composer::new(&mut self.text.fs, 14.0);
        field.wide = Some(560.0);
        let memo = i.and_then(|i| self.brain.memos.get(i));
        if let Some(memo) = memo {
            field.set(&memo.text);
        }
        let mut p = Page::new(Kind::Memory { open: None, editing: Some(memo.map_or(String::new(), |m| m.id.clone())), query, away: false });
        p.fields = vec![field];
        self.sheet(p);
    }

    pub fn press_memo(&mut self, hit: Hit) -> bool {
        let Some(Page { kind: Kind::Memory { open, away, .. }, scroll, .. }) = self.page.as_mut() else { return false };
        let of = |i: usize| self.brain.memos.get(i).map(|m| (m.id.clone(), m.pinned));
        match hit {
            Hit::Memo(i) => *open = of(i).map(|m| m.0).filter(|id| open.as_ref() != Some(id)),
            Hit::AwayMemos => (*open, *away, *scroll) = (None, !*away, 0.0),
            Hit::NewMemo => self.edit_memo(None),
            Hit::EditMemo(i) => self.edit_memo(Some(i)),
            Hit::PinMemo(i) => {
                if let Some((id, pinned)) = of(i) {
                    self.brain.pin_memo(&id, !pinned);
                }
            }
            Hit::PutMemo(i) => {
                let away = *away;
                if let Some((id, _)) = of(i) {
                    self.brain.put_memo(&id, !away);
                }
            }
            Hit::RemoveMemo(i) => {
                if let Some((id, _)) = of(i) {
                    self.brain.remove_memo(&id);
                }
            }
            _ => return false,
        }
        true
    }

    pub fn draw_memos(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "", "你让它记住的、它自己学到的，和 Friday 是同一份。常驻的和你定的规矩（「不要」「别再」这样的）每次都带着，别的用到时才查", quads);
        let add_w = 28.0;
        self.draw_field(0, [x, y, w - add_w - 8.0, 36.0], "搜记忆", NO_CLIP, quads);
        self.button(x + w - add_w, y + 4.0, "记一条", look::TINT, look::INK, Hit::NewMemo, quads);
        let typed = self.page.as_ref().map_or(String::new(), |p| p.fields[0].text.trim().to_string());
        let (mut opened, mut away) = (None, false);
        if let Some(Page { kind: Kind::Memory { open, query, away: a, .. }, .. }) = self.page.as_mut() {
            (opened, away) = (open.clone(), *a);
            if *query != typed {
                query.clone_from(&typed);
            }
        }
        self.brain.look_memos(&typed, away);
        // 断着：别的一句的照列着，写一声；归档的、在用的不混（按钮不一样）
        let behind = !self.linked() && !self.brain.memos_are(&typed, away);
        let memos = if behind && self.brain.memos_away() != away { Vec::new() } else { self.brain.memos.clone() };
        let (put, top) = (self.brain.memo_away.unwrap_or(0), y + 46.0);
        let mut right = x + w;
        if put > 0 || away {
            let turn = if away { "看在用的".to_string() } else { format!("归档的 {put} 条") };
            right = self.buttons(right, top, &[(&turn, look::FILL2, Hit::AwayMemos)], NO_CLIP, quads);
        }
        let said = match memos.is_empty() && self.brain.asking_memos() {
            _ if behind => self.awaiting("正在读…").into(),
            true if self.brain.page_error.is_empty() => "正在读…".into(),
            true => String::new(),
            false => caption(&typed, away, memos.len(), self.brain.memo_total),
        };
        self.words(&said, 12.0, false, x, top + 6.0, right - x - 12.0, NO_CLIP, look::DIM);
        let top = self.draw_page_error(x, top + 38.0, w);
        let bottom = area[1] + area[3];
        let clip = [area[0], top, area[0] + area[2], bottom];

        let room = w - 28.0 - SIDE;
        let rows: Vec<Vec<String>> = memos.iter().map(|m| lines(&m.text, opened.as_ref() == Some(&m.id), room)).collect();
        let all: f32 = rows.iter().map(|l| tall(l.len())).sum();
        // 在搜、在看归档了的时候不用看成绩
        let marks = if typed.is_empty() && !away { crate::marks::rows(&self.aide.marks) } else { Vec::new() };
        let below = if marks.is_empty() { 0.0 } else { PART + marks.len() as f32 * 36.0 };
        let mut ry = top - self.scrolled(top, bottom, all + below + 20.0);
        self.card([x, ry, w, all], f32::INFINITY, clip, quads);
        for (i, (m, lines)) in memos.iter().zip(&rows).enumerate() {
            if i > 0 {
                quads.push(Quad::new(x + 14.0, ry, w - 28.0, 1.0, rgba(look::FILL2, 1.0), 0.0, clip));
            }
            let h = tall(lines.len());
            if ry + h > top && ry < bottom {
                self.draw_memo(i, m, lines, away, [x, ry, w, h], clip, quads);
            }
            ry += h;
        }
        if !marks.is_empty() {
            let lw = self.words("成绩", 13.0, true, x, ry + 14.0, w, clip, look::SOFT);
            // 旧的那头不说有几轮
            let wait = self.aide.marks["pending"].as_u64().filter(|n| *n > 0).map_or(String::new(), |n| format!("{n} 轮在等判。"));
            self.words(&format!("{wait}一段对话交付 12 小时后判一次；老帮倒忙、没用上的记忆自己归档"), 12.0, false, x + lw + 10.0, ry + 15.0, w - lw - 10.0, clip, look::FAINT);
            ry += PART;
            self.card([x, ry, w, marks.len() as f32 * 36.0], 36.0, clip, quads);
            for (name, score) in marks {
                self.words(&name, 13.0, false, x + 14.0, ry + 9.0, w, clip, look::INK);
                self.text_right(&score, x + w - 14.0, ry + 9.0, clip, look::DIM);
                ry += 36.0;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_memo(&mut self, i: usize, m: &crate::brain::Memo, lines: &[String], away: bool, r: [f32; 4], clip: [f32; 4], quads: &mut Vec<Quad>) {
        let [x, y, w, h] = r;
        let area = [x + 4.0, y + 3.0, w - 8.0, h - 6.0];
        let over = self.over(area) && self.mouse.1 > clip[1];
        if over {
            quads.push(Quad::fill(area, look::FILL2, 6.0, clip));
        }
        self.hit_in(area, clip, Hit::Memo(i));
        for (n, line) in lines.iter().enumerate() {
            self.words(line, 14.0, false, x + 14.0, y + 5.0 + n as f32 * LINE, w - 28.0 - SIDE + 14.0, clip, look::INK);
        }
        let pinned = m.pinned && !away;
        let note = if pinned { format!("常驻 · {}", m.note) } else { m.note.clone() };
        self.words(&note, 11.5, false, x + 14.0, y + h - 24.0, w - 28.0 - SIDE, clip, if pinned { look::ACCENT } else { look::FAINT });
        let mut all = vec![("删掉", look::FILL3, Hit::RemoveMemo(i))];
        // 旧的 edith 不会归档
        if away || self.brain.memo_away.is_some() {
            all.insert(0, (if away { "恢复" } else { "归档" }, look::FILL3, Hit::PutMemo(i)));
        }
        if !away {
            all.splice(0..0, [(if m.pinned { "不常驻" } else { "设为常驻" }, look::FILL3, Hit::PinMemo(i)), ("改", look::FILL3, Hit::EditMemo(i))]);
        }
        if over || self.ring.is_some() {
            self.buttons(x + w - 14.0, y + 11.0, &all, clip, quads);
        } else if self.heard() {
            self.unseen(x + w - 14.0, y + 11.0, &all, clip);
        }
    }

    pub fn draw_memo_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let new = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Memory { editing: Some(id), .. }) if id.is_empty());
        let (x, w, y) = self.draw_head(area, 640.0, if new { "记一条" } else { "改这一条" }, "一条写一件事，写清楚什么时候用得上", quads);
        self.draw_wide(0, x, y, w, 132.0, "例：提交说明用中文，一行说清改了什么", quads);
        self.draw_save(x, y + 146.0, w, quads);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_lines_until_opened() {
        let long = "记".repeat(200);
        let shut = lines(&long, false, 14.0 * 20.0);
        assert!(shut.len() == 3 && shut[2].ends_with('…') && shut[2].chars().count() == 20, "{shut:?}");
        assert_eq!(lines(&long, true, 14.0 * 20.0).len(), 10);
        assert_eq!(lines("短的\n一条", false, 280.0), ["短的 一条"]);
        assert_eq!((tall(0), tall(3)), (ROW, ROW + 40.0));
    }

    #[test]
    fn says_how_many() {
        assert_eq!(caption("", false, 200, 512), "最近更新的 200 条（一共 512 条，别的搜一下就能找到）");
        assert_eq!(caption("", false, 3, 3), "一共 3 条");
        assert_eq!(caption("署名", false, 2, 2), "和「署名」对得上的 2 条");
        assert!(caption("署名", true, 0, 0).starts_with("没有和「署名」") && caption("", false, 0, 0).starts_with("还没有"));
    }
}
