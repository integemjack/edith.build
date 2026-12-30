//! 等批准的事、智能体问你的题、要的密钥：对话最后面的卡片（inset.rs；样子同 Friday 工具卡片里的那几种）。
//! 题点一下选项就答，一次一题，答完最后一题一起交；在输入框里打的字算这一题的回答，多选的和勾着的一起交。

use crate::inset::Seat;
use crate::look;
use super::*;
use crate::pages::KEY;

/// 答到哪了
#[derive(Default)]
pub struct Quiz {
    /// 答的是哪一张卡片（Question.card）
    card: u64,
    answers: Vec<String>,
    /// 多选勾着的
    picked: Vec<usize>,
    /// 等批准的内容折好了的行（哪件、多宽折的）
    asked: (u64, f32, Vec<(String, u32)>),
    /// 开始打这句的时候等着批准的是哪件：打到一半才冒出来的不算，那句不是冲它说的
    pub over: Option<u64>,
}

/// 打的字就是点哪个按钮：整句只有这一个意思才算（同 Friday 的 AgentPowers.isApproval）
pub fn nod(text: &str) -> Option<&'static str> {
    let said = text.trim_matches(|c: char| c.is_whitespace() || "。！!.，,~～".contains(c)).to_lowercase();
    let all: [(&str, &[&str]); 3] = [
        ("allow", &["允许", "允许执行", "批准", "同意", "可以", "可以的", "好", "好的", "行", "行的", "是", "是的", "嗯", "确认", "继续", "执行", "yes", "y", "ok", "allow"]),
        ("always", &["都行", "都可以", "都允许", "这个会话里都行", "总是允许", "一直允许", "始终允许", "以后都允许", "always"]),
        ("deny", &["拒绝", "不", "不行", "不要", "不可以", "不允许", "不批准", "不同意", "别", "别执行", "取消", "no", "n", "deny"]),
    ];
    all.iter().find(|(_, words)| words.contains(&said.as_str())).map(|a| a.0)
}

/// 问题的一个选项
pub struct Choice {
    label: String,
    /// 说明，折好了的
    detail: Vec<String>,
    best: bool,
    on: bool,
}

impl Choice {
    /// w：这一行多宽
    pub fn new(label: &str, detail: &str, best: bool, on: bool, w: f32) -> Choice {
        let detail = if detail.is_empty() { Vec::new() } else { wrap(detail, 12.0, w - 48.0) };
        // 名字后面写的「（推荐）」不念两遍
        Choice { label: plain(label).into(), detail, best, on }
    }

    pub fn tall(&self) -> f32 {
        36.0 + self.detail.len() as f32 * 17.0
    }
}

/// 选项的名字，不带后面的「（推荐）」
fn plain(label: &str) -> &str {
    ["（推荐）", "(Recommended)"].iter().find_map(|t| label.strip_suffix(t)).map_or(label, str::trim_end)
}

/// 大脑说的一句「跑命令：rm x（在 /目录）」拆成：做什么、内容、在哪
fn split(summary: &str) -> (String, String, String) {
    let (title, body) = summary.split_once('：').filter(|(t, _)| t.chars().count() <= 24 && !t.contains('\n')).unwrap_or(("要确认", summary));
    let cut = |body: &'_ str, mark: &str| body.strip_suffix('）').and_then(|b| b.rsplit_once(mark)).filter(|(_, t)| !t.contains('\n')).map(|(b, t)| (b.to_string(), t.to_string()));
    let (body, hook) = cut(body, "（钩子：").map_or((body.to_string(), None), |(b, t)| (b, Some(format!("钩子：{t}"))));
    let (body, at) = cut(&body, "（在 ").map_or((body.clone(), None), |(b, t)| (b, Some(format!("在 {t}"))));
    let at = at.into_iter().chain(hook).collect::<Vec<_>>().join(" · ");
    (title.into(), body.trim_end().into(), at)
}

impl State {
    /// 正在问的是第几题；换了一张就从头答
    fn quiz_at(&mut self) -> Option<(usize, brain::Ask, usize)> {
        let q = self.brain.questioned()?;
        if self.quiz.card != q.card {
            self.quiz = Quiz { card: q.card, ..Quiz::default() };
            self.side.key.take();
            self.side.keying = false;
        }
        let q = self.brain.questioned()?;
        let at = self.quiz.answers.len();
        Some((at, q.asks.get(at)?.clone(), q.asks.len()))
    }

    /// 正在要哪个密钥（等批准的事先办）
    pub fn wants_secret(&self) -> Option<&str> {
        self.brain.questioned().filter(|_| self.brain.asking().is_none())?.secret.as_deref()
    }

    /// 答这一题（空的 = 跳过）；最后一题答完就交
    pub fn answer_ask(&mut self, answer: String) {
        let Some((at, _, all)) = self.quiz_at() else { return };
        self.quiz.answers.push(answer);
        self.quiz.picked.clear();
        if at + 1 == all {
            self.brain.reply_question(std::mem::take(&mut self.quiz).answers);
        }
    }

    /// 打的字当这一题的回答；多选的和勾着的一起
    pub fn answer_typed(&mut self, text: &str) {
        let Some((_, ask, _)) = self.quiz_at() else { return };
        self.quiz.picked.sort_unstable();
        let picked = self.quiz.picked.iter().filter_map(|i| ask.options.get(*i)).map(|o| o.0.as_str());
        let all: Vec<&str> = picked.chain(Some(text.trim()).filter(|t| !t.is_empty())).collect();
        self.answer_ask(all.join("、"));
    }

    pub fn press_quiz(&mut self, hit: Hit) {
        let Some((_, ask, _)) = self.quiz_at() else { return };
        if self.wants_secret().is_some() {
            let value = self.side.key.text.trim().to_string();
            if hit == Hit::SkipAsk || (hit == Hit::Chosen && !value.is_empty()) {
                self.brain.reply_secret(if hit == Hit::Chosen { &value } else { "" });
                self.side.key.take();
                self.side.keying = false;
            }
            return;
        }
        match hit {
            Hit::Choose(i) if ask.multiple => match self.quiz.picked.iter().position(|p| *p == i) {
                Some(at) => drop(self.quiz.picked.remove(at)),
                None => self.quiz.picked.push(i),
            },
            Hit::Choose(i) => {
                if let Some(option) = ask.options.get(i) {
                    self.answer_ask(option.0.clone());
                }
            }
            Hit::Chosen => {
                let text = self.composer.take();
                self.answer_typed(&text);
            }
            // 剩下的都不选，按它推荐的做
            Hit::SkipAsk => {
                while self.brain.questioned().is_some() && self.quiz_at().is_some() {
                    self.answer_ask(String::new());
                }
            }
            Hit::BackAsk => {
                self.quiz.answers.pop();
                self.quiz.picked.clear();
            }
            _ => {}
        }
    }

    /// 等批准的：要做什么、原样的内容、三个按钮
    pub fn draw_approval(&mut self, w: f32, seat: Seat, under: &mut Vec<Quad>) -> Option<f32> {
        let id = self.brain.current()?;
        let mut waiting = self.brain.approvals.iter().filter(|a| a.session == id);
        let a = waiting.next()?;
        let more = waiting.count();
        let (title, body, at) = split(&a.summary);
        let always = a.always.clone();
        let who = a.agent.as_ref().map(|id| self.brain.agents.iter().find(|r| r.id == *id).map_or("子智能体", |r| r.name.as_str()));
        let note = [who.map(|w| format!("{w} 要做的")), (more > 0).then(|| format!("后面还有 {more} 件"))].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let icon = brain::icon_of(&a.tool);
        if (self.quiz.asked.0, self.quiz.asked.1) != (a.card, w) {
            let all = brain::asked_lines(a, &body).into_iter().flat_map(|(line, color)| match line.is_empty() {
                true => vec![(line, color)],
                false => wrap(&line, 12.5, w - 56.0).into_iter().map(|l| (l, color)).collect(),
            });
            self.quiz.asked = (a.card, w, all.collect());
        }
        let block = self.quiz.asked.2.len() as f32 * 18.0 + 16.0;
        let h = 40.0 + block + if at.is_empty() { 0.0 } else { 22.0 } + 48.0;
        let Some((x, y, clip)) = self.plate(seat, w, h, under) else { return Some(h) };
        let (right, x) = (x + w, x + 14.0);
        self.text.push(Src::Icon(icon, 16), x, y + 12.0, clip, look::DIM);
        // 关掉就是不许
        let left = self.close_sign(right, y, Hit::Answer("deny"), clip, under) - 6.0;
        let (hand, hw, _) = self.text.label("待确认", 12.5, false, None);
        self.text.push(Src::Label(hand), left - hw, y + 12.0, clip, look::AMBER);
        self.text.push(Src::Icon(icon::Icon::Hand, 14), left - hw - 19.0, y + 12.0, clip, look::AMBER);
        let room = left - hw - 30.0 - x - 24.0;
        let tw = self.words(&title, 13.5, true, x + 24.0, y + 11.0, room, clip, look::INK);
        if !note.is_empty() && room - tw > 60.0 {
            self.words(&note, 12.5, false, x + 34.0 + tw, y + 12.0, room - tw - 10.0, clip, look::DIM);
        }
        under.push(Quad::fill([x, y + 40.0, w - 28.0, block], look::FILL1, 10.0, clip));
        let lines = std::mem::take(&mut self.quiz.asked.2);
        for (i, (line, color)) in lines.iter().enumerate() {
            let oy = y + 48.0 + i as f32 * 18.0;
            if oy + 18.0 > clip[1] && oy < clip[3] {
                let (k, _, _) = self.text.mono(line, 12.5);
                self.text.push(Src::Label(k), x + 10.0, oy, clip, *color);
            }
        }
        self.quiz.asked.2 = lines;
        if !at.is_empty() {
            self.words(&at, 12.0, false, x, y + 47.0 + block, w - 28.0, clip, look::DIM);
        }
        let mut right = right - 14.0;
        for (label, decision, bg, fg) in [("允许执行", "allow", look::AMBER, look::BG), ("这个会话里都行", "always", look::FILL2, look::INK), ("拒绝", "deny", look::FILL2, look::INK)] {
            let hit = Hit::Answer(decision);
            right -= self.button_w(label, hit, bg);
            let r = self.button_in(right, y + h - 38.0, label, bg, fg, hit, clip, under);
            if decision == "always" && !always.is_empty() {
                self.hint(&format!("以后不再问：{always}"), r, clip);
            }
            right -= 8.0;
        }
        Some(h)
    }

    /// 问题的一个选项，一行一个：圆圈、名字、「推荐」，下面是说明；推荐的、勾上的描边（会话里、助手页共用）
    pub fn draw_choice(&mut self, r: [f32; 4], one: &Choice, multiple: bool, hit: Hit, clip: [f32; 4], under: &mut Vec<Quad>) {
        let (edge, e) = if one.on || one.best { (look::ACCENT, 1.5) } else { (look::FILL3, 1.0) };
        under.push(Quad::fill(r, edge, 10.0, clip));
        let over = self.over(r) && self.mouse.1 > clip[1] && self.mouse.1 < clip[3];
        under.push(Quad::fill([r[0] + e, r[1] + e, r[2] - e * 2.0, r[3] - e * 2.0], if over { look::FILL1 } else { look::BG }, 10.0 - e, clip));
        self.hit_in(r, clip, hit);
        if multiple {
            self.name("", crate::bones::clip_rect(r, clip), Some(one.on));
        }
        // 圆圈：单选点着推荐的（跳过就按它），多选勾上是对号
        let (mx, my, full) = (r[0] + 11.0, r[1] + 10.0, if multiple { one.on } else { one.best });
        under.push(Quad::fill([mx, my, 16.0, 16.0], if full { look::ACCENT } else { look::FAINT }, 8.0, clip));
        match (full, multiple) {
            (false, _) => under.push(Quad::fill([mx + 1.0, my + 1.0, 14.0, 14.0], look::BG, 7.0, clip)),
            (true, false) => under.push(Quad::fill([mx + 5.0, my + 5.0, 6.0, 6.0], look::BG, 3.0, clip)),
            (true, true) => self.text.push(Src::Icon(icon::Icon::Check, 12), mx + 2.0, my + 2.0, clip, look::BG),
        }
        let x = r[0] + 37.0;
        let lw = self.words(&one.label, 13.5, false, x, r[1] + 9.0, r[2] - 100.0, clip, look::INK);
        if one.best {
            let (k, bw, _) = self.text.label("推荐", 11.0, false, None);
            under.push(Quad::fill([x + lw + 8.0, r[1] + 9.0, bw + 12.0, 18.0], look::TINT, 6.0, clip));
            self.text.push(Src::Label(k), x + lw + 14.0, r[1] + 11.0, clip, look::HEAD);
        }
        for (n, line) in one.detail.iter().enumerate() {
            self.words(line, 12.0, false, x, r[1] + 29.0 + n as f32 * 17.0, r[2] - 40.0, clip, look::DIM);
        }
    }

    /// 智能体问你的（要密钥的在下面）
    pub fn draw_quiz(&mut self, w: f32, seat: Seat, under: &mut Vec<Quad>) -> Option<f32> {
        let (at, ask, all) = self.quiz_at()?;
        if let Some(name) = self.wants_secret().map(str::to_string) {
            return Some(self.draw_wanted(&name, &ask.text, w, seat, under));
        }
        let room = w - 28.0;
        // 只有一题的，右上角的关闭在这一行
        let title = wrap(&ask.text, 14.0, if all > 1 { room } else { room - 30.0 });
        let rows: Vec<Choice> = ask.options.iter().enumerate().map(|(i, (label, detail))| Choice::new(label, detail, ask.recommended == Some(i), self.quiz.picked.contains(&i), room)).collect();
        let top = if all > 1 { 38.0 } else { 12.0 };
        let h = top + title.len() as f32 * 21.0 + 8.0 + rows.iter().map(|r| r.tall() + 6.0).sum::<f32>() + 44.0;
        let Some((x, y, clip)) = self.plate(seat, w, h, under) else { return Some(h) };
        // 关掉就是跳过
        let left = self.close_sign(x + w, y, Hit::SkipAsk, clip, under) - 6.0;
        let x = x + 14.0;
        if all > 1 {
            self.words(&format!("第 {} / {all} 题", at + 1), 12.0, false, x, y + 13.0, 200.0, clip, look::DIM);
            if at > 0 {
                self.buttons(left, y + 6.0, &[("上一题", look::FILL2, Hit::BackAsk)], clip, under);
            }
        }
        let mut oy = y + top;
        for line in &title {
            self.words(line, 14.0, true, x, oy, room, clip, look::INK);
            oy += 21.0;
        }
        oy += 8.0;
        for (i, one) in rows.iter().enumerate() {
            self.draw_choice([x, oy, room, one.tall()], one, ask.multiple, Hit::Choose(i), clip, under);
            oy += one.tall() + 6.0;
        }
        let (mut right, foot) = (x + room, y + h - 36.0);
        if ask.multiple {
            let ready = !self.quiz.picked.is_empty() || !self.composer.text.trim().is_empty();
            let (label, hit) = (if at + 1 == all { "确定" } else { "下一题" }, if ready { Hit::Chosen } else { Hit::Composer });
            let (bg, fg) = if ready { (look::ACCENT, look::BG) } else { (look::FILL2, look::FAINT) };
            right -= self.button_w(label, hit, bg);
            self.button_in(right, foot, label, bg, fg, hit, clip, under);
            right -= 8.0;
        }
        self.buttons(right, foot, &[("跳过", look::FILL2, Hit::SkipAsk)], clip, under);
        Some(h)
    }

    /// 要密钥的卡片：哪个、做什么用、填的那格
    fn draw_wanted(&mut self, name: &str, reason: &str, w: f32, seat: Seat, under: &mut Vec<Quad>) -> f32 {
        let room = w - 28.0;
        let lines = wrap(reason, 13.0, room);
        let body = lines.len() as f32 * 20.0;
        let h = 38.0 + body + 118.0;
        let Some((x, y, clip)) = self.plate(seat, w, h, under) else { return h };
        self.close_sign(x + w, y, Hit::SkipAsk, clip, under);
        let x = x + 14.0;
        self.text.push(Src::Icon(icon::Icon::Key, 16), x, y + 12.0, clip, look::HEAD);
        self.words(&format!("需要密钥 {name}"), 13.5, true, x + 24.0, y + 11.0, room - 54.0, clip, look::INK);
        for (i, line) in lines.iter().enumerate() {
            self.words(line, 13.0, false, x, y + 38.0 + i as f32 * 20.0, room, clip, look::DIM);
        }
        let ready = !self.side.key.text.trim().is_empty();
        let foot = y + 46.0 + body;
        self.draw_field(KEY, [x, foot, room, 36.0], "贴在这里", clip, under);
        self.words("直接存进大脑那台的密钥库，它只知道存好了，看不到是什么", 11.5, false, x, foot + 41.0, room, clip, look::DIM);
        let (bg, fg, hit) = if ready { (look::ACCENT, look::BG, Hit::Chosen) } else { (look::FILL2, look::FAINT, Hit::Field(KEY)) };
        let right = x + room - self.button_w("保存并继续", hit, bg);
        self.button_in(right, foot + 66.0, "保存并继续", bg, fg, hit, clip, under);
        self.buttons(right - 8.0, foot + 66.0, &[("拒绝", look::FILL2, Hit::SkipAsk)], clip, under);
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_words_press_the_button() {
        let all = ["可以", " 好的。", "OK!", "都行", "不行", "别。", "可以，但先看一眼", "不要删 build", "继续改登录页", ""];
        assert_eq!(all.map(nod), [Some("allow"), Some("allow"), Some("allow"), Some("always"), Some("deny"), Some("deny"), None, None, None, None]);
    }

    #[test]
    fn takes_an_approval_apart() {
        let part = |s| split(s);
        assert_eq!(part("跑命令：rm a\n# b（在 /x/小店）"), ("跑命令".into(), "rm a\n# b".into(), "在 /x/小店".into()));
        assert_eq!(part("跑命令：ls（在 /x）（钩子：先看看）"), ("跑命令".into(), "ls".into(), "在 /x · 钩子：先看看".into()));
        assert_eq!(part("访问本机 / 内网地址：http://10.0.0.2"), ("访问本机 / 内网地址".into(), "http://10.0.0.2".into(), String::new()));
        assert_eq!(part("没写冒号的"), ("要确认".into(), "没写冒号的".into(), String::new()));
        assert_eq!((plain("SQLite（推荐）"), plain("A (Recommended)"), plain("推荐")), ("SQLite", "A", "推荐"));
    }
}
