//! 设置 › 通用 › 存储 › 换个地方：大脑那台的数据整个搬到别的文件夹（外置盘），本地模型也能单独搬。
//! 搬是 edith-friday 干的（`storage.*`，和 Friday 是同一份）：先登记；点「现在搬」它停掉那台的大脑、搬完退出，这边自己连回来。

use serde_json::{Value, json};

use crate::aide::Ask;
use crate::brain::Space;
use crate::composer::Composer;
use crate::files::bytes;
use crate::gfx::Quad;
use crate::proto::text;
use crate::pages::{Kind, Page};
use crate::{Hit, State, look};

const ROW: f32 = crate::settings::ROW;
const PART: f32 = 46.0;

#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Do {
    Open,
    /// 系统的选文件夹窗口
    Browse,
    /// 登记：都搬到填的那里；搬回默认的
    All,
    Home,
    Go,
    Cancel,
    /// 只搬本地模型；跟着数据放；默认缓存里剩下的搬过来
    Models,
    Follow,
    Adopt,
}

/// 本地模型那行的第二行、要不要标黄
fn models(state: &Value) -> (String, bool) {
    let moving = &state["modelsMove"];
    let size = |v: &Value| bytes(v.as_f64().unwrap_or(0.0) as u64);
    match () {
        _ if moving["active"] == true && moving["total"].as_f64().unwrap_or(0.0) < 1.0 => ("正在搬…".into(), false),
        _ if moving["active"] == true => (format!("正在搬 {} / {}", size(&moving["done"]), size(&moving["total"])), false),
        _ if !text(moving, "error").is_empty() => (format!("没搬成：{}", text(moving, "error")), true),
        _ if !text(state, "modelsEffective").is_empty() => (text(state, "modelsEffective").into(), false),
        _ => ("在魔搭、Hugging Face 默认的缓存里，和别的程序共用".into(), false),
    }
}

impl State {
    fn storing(&self) -> bool {
        matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Store))
    }

    pub fn press_store(&mut self, hit: Hit) -> bool {
        let Hit::Store(what) = hit else { return false };
        let typed = self.page.as_ref().and_then(|p| p.fields.first()).map(|f| f.text.trim().to_string()).unwrap_or_default();
        let (method, params) = match what {
            Do::Open => {
                self.brain.page_error.clear();
                let mut page = Page::new(Kind::Store);
                page.fields = vec![Composer::new(&mut self.text.fs, 14.0)];
                self.sheet(page);
                return true;
            }
            Do::Browse => {
                self.browse(&self.proxy);
                return true;
            }
            Do::All | Do::Models if typed.is_empty() => {
                self.brain.page_error = "先写搬到哪个文件夹".into();
                return true;
            }
            Do::All => ("storage.move", json!({ "folder": typed })),
            Do::Home => ("storage.move", json!({ "folder": "" })),
            Do::Cancel => ("storage.cancel", json!({})),
            Do::Models => ("storage.setModels", json!({ "folder": typed })),
            Do::Follow => ("storage.setModels", json!({ "folder": "" })),
            Do::Adopt => ("storage.adoptModels", json!({})),
            Do::Go => {
                self.brain.page_error.clear();
                self.aide.ask("storage.restart", json!({}), Ask::Restart);
                return true;
            }
        };
        self.brain.page_error.clear();
        self.aide.ask(method, params, Ask::Storage);
        true
    }

    /// 选好了文件夹；不是给这页选的回 false
    pub fn picked_store(&mut self, dir: &str) -> bool {
        let ours = self.storing();
        if ours && let Some(field) = self.page.as_mut().and_then(|p| p.fields.first_mut()) {
            field.set(dir);
        }
        ours
    }

    /// 看着这页时：没连着助手就连，连上问一次
    pub fn follow_store(&mut self, o: &crate::Opts) {
        // 在搬的：关了这页也要接着等它搬完，说一声
        if !self.storing() && !self.aide.moving {
            return;
        }
        if let Some(why) = self.aide.unmoved.take() {
            self.brain.page_error = why;
        }
        // 断过的：占多少重新问
        if self.brain.space.is_none() && self.reachable() && !std::mem::replace(&mut self.aide.sized, true) {
            self.brain.look_space();
        }
        if self.aide.connected() {
            if !std::mem::replace(&mut self.aide.stored, true) {
                self.aide.ask("storage.get", json!({}), Ask::Storage);
            }
        } else if self.aide.sender().is_none() && self.aide.status.is_empty() {
            self.reach_aide(o);
        }
    }

    pub fn draw_store(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let (x, w, y) = self.draw_head(area, 640.0, "数据放在哪", "对话、记忆、配置和本地能力都在一个文件夹里；换地方是整个搬过去，原来的删掉", quads);
        let top = self.draw_page_error(x, y, w);
        let bottom = area[1] + area[3] - 12.0;
        let clip = [area[0], top, area[0] + area[2], bottom];
        let state = self.aide.storage.clone();
        if !state.is_object() || self.aide.moving {
            let note = if self.aide.moving { "正在搬，搬完自己连回来；大的要几分钟，别关机".into() } else { self.aide_note() };
            self.words(&note, 13.0, false, x, top + 6.0, w, clip, look::DIM);
            return;
        }
        let here = self.place.as_ref().is_some_and(|p| p.host.is_none());
        let pending = state["pending"].as_str().map(str::to_string);
        // 旧的那份会把 edith 自己也搬走
        let fixed = match () {
            _ if state["keepsPrograms"] != true => "那台的助手程序太旧，换不了，等它自己升级",
            _ if state["overridden"] == true => "位置是环境变量 EDITH_HOME 定的，这里换不了",
            _ => "",
        };
        let left = state["leftoverModels"]["count"].as_u64().unwrap_or(0);
        let count = if left > 0 { 3.0 } else { 2.0 };
        let failed = text(&state, "error").to_string();
        let tall = ROW * count + if failed.is_empty() { 0.0 } else { 26.0 } + PART + if pending.is_some() { ROW } else { 100.0 } + 16.0;
        let mut y = top - self.scrolled(top, bottom, tall);

        self.card([x, y, w, ROW * count], ROW, clip, quads);
        let size = self.brain.space.as_ref().map(Space::total).filter(|n| *n > 0).map_or(String::new(), bytes);
        let away = !text(&state, "root").is_empty() && pending.is_none() && fixed.is_empty();
        let home: &[(&str, u32, Hit)] = if away { &[("搬回默认的地方", look::FILL3, Hit::Store(Do::Home))] } else { &[] };
        self.draw_row(x, y, w, "数据", (&size, look::DIM), (text(&state, "dataDir"), look::FAINT), false, true, home, clip, quads);
        y += ROW;
        let (about, warn) = models(&state);
        let busy = state["modelsMove"]["active"] == true;
        let apart = !text(&state, "modelsDir").is_empty() && !busy && fixed.is_empty();
        let follow: &[(&str, u32, Hit)] = match apart {
            true if text(&state, "root").is_empty() => &[("放回默认的缓存", look::FILL3, Hit::Store(Do::Follow))],
            true => &[("和数据放一起", look::FILL3, Hit::Store(Do::Follow))],
            false => &[],
        };
        self.draw_row(x, y, w, "本地模型", ("", look::DIM), (&about, if warn { look::AMBER } else { look::FAINT }), false, true, follow, clip, quads);
        y += ROW;
        if left > 0 {
            let about = format!("默认的缓存里还有 {left} 个，{}", bytes(state["leftoverModels"]["bytes"].as_f64().unwrap_or(0.0) as u64));
            let adopt: &[(&str, u32, Hit)] = if busy { &[] } else { &[("搬过来", look::FILL3, Hit::Store(Do::Adopt))] };
            self.draw_row(x, y, w, "以前下的模型", ("", look::DIM), (&about, look::FAINT), false, true, adopt, clip, quads);
            y += ROW;
        }
        if !failed.is_empty() {
            self.words(&format!("上次没搬成，还用着原来的：{failed}"), 12.5, false, x + 2.0, y + 8.0, w, clip, look::AMBER);
            y += 26.0;
        }

        self.words("换个地方", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        y += PART;
        if !fixed.is_empty() {
            self.words(fixed, 12.5, false, x, y, w, clip, look::DIM);
        } else if let Some(to) = pending {
            self.card([x, y, w, ROW], ROW, clip, quads);
            let to = if to.is_empty() { "默认的地方".to_string() } else { format!(" {to}") };
            let go = [("现在搬", look::TINT, Hit::Store(Do::Go)), ("不搬了", look::FILL3, Hit::Store(Do::Cancel))];
            self.draw_row(x, y, w, &format!("要搬到{to}"), ("", look::DIM), ("那台的对话和助手会断开一会儿，开着的终端会关掉", look::AMBER), false, true, &go, clip, quads);
        } else {
            self.card([x, y, w, 100.0], 100.0, clip, quads);
            let room = if here { 36.0 } else { 0.0 };
            self.draw_field(0, [x + 14.0, y + 12.0, w - 28.0 - room, 36.0], "文件夹的完整路径，没有的会建一个", clip, quads);
            if here {
                self.buttons(x + w - 14.0, y + 16.0, &[("选一个…", look::FILL3, Hit::Store(Do::Browse))], clip, quads);
            }
            let all = [("只搬本地模型", look::FILL3, Hit::Store(Do::Models)), ("都搬过去…", look::TINT, Hit::Store(Do::All))];
            let left = self.buttons(x + w - 14.0, y + 60.0, if busy { &[] } else { &all }, clip, quads);
            self.words("里面有别的东西时，在里面建一个 EDITH 文件夹", 11.5, false, x + 14.0, y + 68.0, left - x - 28.0, clip, look::FAINT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_where_the_models_are() {
        assert_eq!(models(&json!({})), ("在魔搭、Hugging Face 默认的缓存里，和别的程序共用".into(), false));
        assert_eq!(models(&json!({ "modelsEffective": "/盘/模型" })).0, "/盘/模型");
        let moving = json!({ "modelsEffective": "/旧", "modelsMove": { "active": true, "done": 1048576.0, "total": 3145728.0, "error": "" } });
        assert_eq!(models(&moving), ("正在搬 1.0 MB / 3.0 MB".into(), false));
        assert_eq!(models(&json!({ "modelsMove": { "active": false, "error": "空间不够" } })), ("没搬成：空间不够".into(), true));
    }
}
