//! 有能接着做的：对话最后弹一张卡片，写明继续哪一块，点「开始」就做，点关闭就不做。
//! 谁说的：大脑里的智能体做完一轮说的（工具 offer_next）；没有的话，助手看过这段以后说的（那张卡片在助手页也能点）。
//! 跟这段会话无关的：卡片是「新建会话」，挑好模型另开一段做。
//! 卡片上的齿轮：以后自动继续——不再问，做完一块直接做下一块（大脑记着，连着最多五轮）。

use serde_json::{Value, json};

use super::*;
use crate::brain::Job;
use crate::inset::{Seat, plate};
use crate::look;

/// 智能体说接着做哪一块用的工具
pub const TOOL: &str = "offer_next";

/// 能接着做的一块
struct Offer {
    text: String,
    /// 在助手页：说的是哪段会话
    from: String,
    /// 另开一段会话做
    apart: bool,
    /// 助手说的：是它哪张卡片、点哪个算开始
    by: Option<(String, String)>,
}

/// 助手那张卡片里的
fn proposed(card: &Value) -> Option<Offer> {
    let text = |v: &Value| v.as_str().filter(|t| !t.is_empty()).map(str::to_string);
    let by = Some((text(&card["id"])?, text(&card["questions"][0]["options"][0]["label"])?));
    Some(Offer { text: text(&card["proposal"])?, from: text(&card["session"]).unwrap_or_default(), apart: card["proposalApart"] == true, by })
}

impl State {
    /// 眼前能接着做的一块：打开着的会话的；在助手页是它正问着的那张
    fn offer(&self) -> Option<Offer> {
        if self.at_aide() {
            return proposed(self.aide.asked()?);
        }
        let id = self.brain.current().filter(|_| !self.brain.moving())?;
        match self.brain.next() {
            Some((text, apart)) => Some(Offer { text: text.into(), from: String::new(), apart, by: None }).filter(|o| !self.kept.borrow().closed(id, &o.text)),
            None => proposed(self.aide.offered(id)?).map(|o| Offer { from: String::new(), ..o }),
        }
    }

    pub fn draw_next(&mut self, w: f32, seat: Seat, under: &mut Vec<Quad>) -> Option<f32> {
        let offer = self.offer()?;
        let room = w - 28.0;
        let lines = wrap(&offer.text, 14.0, room);
        let h = 40.0 + lines.len() as f32 * 21.0 + 48.0;
        let Some((x, y, clip)) = plate(seat, w, h, look::TINT1, under) else { return Some(h) };
        let left = self.close_sign(x + w, y, Hit::NextDrop, clip, under);
        if !offer.apart {
            self.gear(left, y, clip, under);
        }
        let x = x + 14.0;
        let title = match (offer.apart, offer.from.as_str()) {
            (true, "") => "新建会话 · 跟这段对话无关".to_string(),
            (true, from) => format!("新建会话 · 跟 {from} 无关"),
            (_, "") => "可以接着做".to_string(),
            (_, from) => format!("可以接着做 · {from}"),
        };
        self.words(&title, 12.0, false, x, y + 13.0, room - 80.0, clip, look::DIM);
        for (i, line) in lines.iter().enumerate() {
            self.words(line, 14.0, false, x, y + 40.0 + i as f32 * 21.0, room, clip, look::INK);
        }
        let right = x + room - self.button_w("开始", Hit::NextGo, look::ACCENT);
        self.button_in(right, y + h - 38.0, "开始", look::ACCENT, look::BG, Hit::NextGo, clip, under);
        if offer.apart && !self.brain.models.is_empty() {
            let foot = y + h - 38.0;
            let left = self.draw_offer([right - 8.0, foot], Pref::For(Job::Fresh), clip, under);
            self.explain("新会话用哪个模型", [left, foot, right - 8.0 - left, 28.0], clip);
        }
        Some(h)
    }

    /// 关闭左边的齿轮；旧的大脑不会自己接着做，没有
    fn gear(&mut self, right: f32, y: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        if self.brain.auto.is_some() {
            self.corner_in(right, y + 6.0, "选项", Hit::NextMore, look::DIM, clip, quads);
        }
    }

    pub fn press_next(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::NextGo => self.go_on(),
            Hit::NextDrop => match self.offer() {
                Some(Offer { by: Some((card, _)), .. }) => self.answer_offer(card, ""),
                Some(offer) => self.drop_offer(&offer.text),
                None => {}
            },
            Hit::NextMore => {
                let on = self.brain.auto == Some(true);
                self.pop_with(vec![(if on { "不再自动继续" } else { "以后自动继续" }, Hit::AutoNext(!on))], String::new(), None);
            }
            Hit::AutoNext(on) => {
                self.brain.set_auto(on);
                // 助手核对出没做到的也一样，不再先问
                if on && self.aide.connected() && self.aide.state["config"]["autoContinue"] == false {
                    self.aide.tell("改设置", "assistant.settings.update", json!({ "autoContinue": true }));
                }
                if on && self.offer().is_some_and(|o| !o.apart) {
                    self.go_on();
                    self.say("以后有能接着做的就直接做。要关：设置 › 智能体".into());
                }
            }
            _ => return false,
        }
        true
    }

    fn go_on(&mut self) {
        let Some(offer) = self.offer() else { return };
        if let Some((card, yes)) = offer.by {
            if offer.apart {
                self.say("新会话开了，在左边的列表里".into());
            }
            return self.answer_offer(card, &yes);
        }
        if !self.brain.connected() {
            return self.say("还没连上，连上了再点".into());
        }
        if offer.apart {
            self.drop_offer(&offer.text);
            self.new_conversation();
            if let Some(engine) = self.fresh.take() {
                self.brain.choose(Pref::Engine, &engine);
            }
        }
        // 就当是你说的一句；输入框里附着的是别的话的
        let files = std::mem::take(&mut self.brain.files);
        self.brain.send(if offer.apart { offer.text } else { format!("接着做：{}", offer.text) }, false);
        self.brain.files = files;
        self.chat.at_bottom = true;
    }

    /// 不做了，记着：关了再开也不再弹
    fn drop_offer(&mut self, text: &str) {
        let id = self.brain.current().unwrap_or_default().to_string();
        self.kept.borrow_mut().close(&id, text);
    }

    fn answer_offer(&mut self, card: String, answer: &str) {
        let engine = self.fresh.take().unwrap_or_default();
        self.aide.tell("回答", "assistant.answerQuestion", json!({ "id": card, "engine": engine, "answer": { "answers": [answer] } }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_assistants_card() {
        let card = |proposal: Value| json!({ "id": "a1", "proposal": proposal, "questions": [{ "options": [{ "label": "是" }, { "label": "否" }] }] });
        let offer = proposed(&card(json!("补上测试"))).unwrap();
        assert_eq!((offer.text.as_str(), offer.apart, offer.by), ("补上测试", false, Some(("a1".into(), "是".into()))));
        let mut other = card(json!("另一个项目的图没压缩"));
        other["proposalApart"] = json!(true);
        assert!(proposed(&other).unwrap().apart);
        assert!(proposed(&card(Value::Null)).is_none(), "问你怎么选的不算");
    }
}
