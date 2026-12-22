//! 智能体问你的题：画在输入框上面，点一下选项就答。一次一题，答完最后一题一起交；在输入框里打的字算这一题的回答。

use crate::look;
use super::*;

const ROW: f32 = 36.0;

/// 答到哪了
#[derive(Default)]
pub struct Quiz {
    call: String,
    answers: Vec<String>,
    /// 多选勾着的
    picked: Vec<usize>,
}

impl State {
    /// 正在问的是第几题；换了一张就从头答
    fn quiz_at(&mut self) -> Option<(usize, brain::Ask, usize)> {
        let q = self.brain.questioned()?;
        if self.quiz.call != q.call {
            self.quiz = Quiz { call: q.call.clone(), ..Quiz::default() };
        }
        let at = self.quiz.answers.len();
        Some((at, q.asks.get(at)?.clone(), q.asks.len()))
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

    pub fn press_quiz(&mut self, hit: Hit) {
        let Some((_, ask, _)) = self.quiz_at() else { return };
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
                self.quiz.picked.sort_unstable();
                let labels: Vec<&str> = self.quiz.picked.iter().filter_map(|i| ask.options.get(*i)).map(|o| o.0.as_str()).collect();
                self.answer_ask(labels.join("、"));
            }
            Hit::SkipAsk => self.answer_ask(String::new()),
            Hit::BackAsk => {
                self.quiz.answers.pop();
                self.quiz.picked.clear();
            }
            _ => {}
        }
    }

    /// 返回卡片的上沿；没在问就是 None
    pub fn draw_quiz(&mut self, cr: [f32; 4], under: &mut Vec<Quad>) -> Option<f32> {
        let (at, ask, all) = self.quiz_at()?;
        let mut lines = wrap(&ask.text, 14.0, cr[2] - 40.0);
        lines.truncate(6);
        let foot = if ask.multiple { 40.0 } else { 0.0 };
        let h = 40.0 + lines.len() as f32 * 22.0 + 6.0 + ask.options.len() as f32 * ROW + foot + 10.0;
        let (x, y, w) = (cr[0] + 16.0, cr[1] - h - 8.0, cr[2] - 32.0);
        under.push(Quad::new(cr[0], y, cr[2], h, rgba(look::TINT1, 1.0), 16.0, NO_CLIP));
        let title = if all > 1 { format!("想问你 · {}/{all}", at + 1) } else { "想问你".into() };
        self.words(&title, 12.0, false, x, y + 14.0, 200.0, NO_CLIP, look::HEAD);
        let mut links = vec![("跳过", look::TINT2, Hit::SkipAsk)];
        if at > 0 {
            links.insert(0, ("上一题", look::TINT2, Hit::BackAsk));
        }
        self.buttons(x + w, y + 8.0, &links, NO_CLIP, under);
        let mut oy = y + 40.0;
        for line in &lines {
            self.words(line, 14.0, true, x, oy, w, NO_CLIP, look::INK);
            oy += 22.0;
        }
        oy += 6.0;
        for (i, (label, detail)) in ask.options.iter().enumerate() {
            let r = [cr[0] + 10.0, oy + 2.0, cr[2] - 20.0, ROW - 4.0];
            let on = self.quiz.picked.contains(&i);
            let bg = if inside(r, self.mouse.0, self.mouse.1) { look::TINT } else { look::TINT2 };
            under.push(Quad::new(r[0], r[1], r[2], r[3], rgba(bg, 1.0), 6.0, NO_CLIP));
            self.hits.push((r, Hit::Choose(i)));
            let mut lx = r[0] + 12.0;
            if ask.multiple {
                under.push(Quad::new(lx, r[1] + 9.0, 14.0, 14.0, rgba(if on { look::ACCENT } else { look::FILL3 }, 1.0), 4.0, NO_CLIP));
                if on {
                    self.words("✓", 11.0, true, lx + 2.0, r[1] + 8.0, 14.0, NO_CLIP, look::BG);
                }
                lx += 24.0;
            }
            let end = r[0] + r[2] - 12.0;
            lx += self.words(label, 13.5, false, lx, r[1] + 6.0, (end - lx) * 0.6, NO_CLIP, look::INK) + 10.0;
            if ask.recommended == Some(i) {
                lx += self.words("推荐", 11.5, false, lx, r[1] + 8.0, 40.0, NO_CLIP, look::HEAD) + 10.0;
            }
            if !detail.is_empty() && end - lx > 40.0 {
                self.words(detail, 12.5, false, lx, r[1] + 7.0, end - lx, NO_CLIP, look::DIM);
            }
            oy += ROW;
        }
        if ask.multiple {
            let ready = !self.quiz.picked.is_empty();
            let hit = if ready { Hit::Chosen } else { Hit::Composer };
            self.button(cr[0] + 10.0, oy + 6.0, "选好了", if ready { look::TINT } else { look::FILL2 }, if ready { look::INK } else { look::SOFT }, hit, under);
        }
        Some(y)
    }
}
