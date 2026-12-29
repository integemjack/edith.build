//! 要问一声再做的（删掉、撤回、推送……）：点了先弹出来问，盖住整个窗口（设置开着也盖），答应了才做。
//! 各页的按钮带的就是要做的那件事；哪些要问、问什么都在这里。

use std::collections::BTreeSet;
use std::sync::Mutex;

use serde_json::json;

use crate::gfx::{self, NO_CLIP, Quad, rgba};
use crate::text::Src;
use crate::files::bytes;
use crate::{Hit, State, improve, look, peek, prompts, services, wrap};

const PAD: f32 = 22.0;
/// 名字太长的只写这么多字
const NAME: usize = 60;
/// 技能、子智能体、命令删了去哪
const ASIDE: &str = "文件先挪到一边，在「设置 › 通用 › 存储」里清掉之前还找得回来。";

/// 会话上改了、还没存上的（断着），哪个窗口的都算
static UNSAVED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// 现在有哪些没存上；变了没有
pub fn unsaved(now: BTreeSet<String>) -> bool {
    let mut was = UNSAVED.lock().unwrap();
    let new = *was != now;
    *was = now;
    new
}

/// 退出会丢东西，要先问：终端里还有在跑的、有没存上的
pub fn holds() -> bool {
    peek::check() || !UNSAVED.lock().unwrap().is_empty()
}

/// 问的一句。who 认的是哪一个：列表自己会变，第几个对不上人就不问了
pub struct Question {
    who: String,
    pub title: String,
    said: String,
    buttons: Vec<(&'static str, u32, Hit)>,
}

/// 这些不能一点就做
pub fn asks(hit: Hit) -> bool {
    match hit {
        Hit::Remove(_) | Hit::Serve(services::Do::Drop(_)) | Hit::DropLocal(_) | Hit::DropPower(_) | Hit::RemoveServer(_) | Hit::RemoveSecret(_) => true,
        Hit::RemoveSkill(_) | Hit::RemoveDef(_) | Hit::RemoveScript(_) | Hit::RemovePlugin(_) | Hit::LoopRemove(_) | Hit::RemoveMemo(_) => true,
        Hit::Clear(_) | Hit::ChannelRemove(_) | Hit::Unbind(_) | Hit::AideClear | Hit::DropVoice(_) | Hit::PrintDo("clear") => true,
        Hit::Revert(_) | Hit::RevertAll => true,
        Hit::Improve(improve::Do::Push(_) | improve::Do::Discard(_)) | Hit::Prompts(prompts::Do::Bundled | prompts::Do::Back(_)) => true,
        _ => false,
    }
}

fn short(name: &str) -> String {
    let line = name.trim().lines().next().unwrap_or("");
    let cut: String = line.chars().take(NAME).collect();
    if cut.len() < name.trim().len() { cut + "…" } else { cut }
}

fn question(who: impl Into<String>, title: String, said: impl Into<String>, does: &'static str) -> Question {
    Question { who: who.into(), title, said: said.into(), buttons: vec![("取消", look::FILL3, Hit::Unsure), (does, look::RED_BG, Hit::Sure(false))] }
}

/// 关了就没了的：在跑的各条、没存上的各段。问着的时候跑完了、存上了就没有了
fn stops(does: &str, running: &[String], unsaved: &[String]) -> String {
    const MOST: usize = 4;
    let mut said = Vec::new();
    for (why, all) in [(format!("终端里还没完，{does}就停了："), running), (format!("刚改的还没存上，{does}就没了："), unsaved)] {
        if all.is_empty() {
            continue;
        }
        said.push(why);
        said.extend(all.iter().take(MOST).map(|name| short(name)));
        if all.len() > MOST {
            said.push(format!("还有 {} 条", all.len() - MOST));
        }
    }
    if said.is_empty() { "刚才没完的已经好了。".into() } else { said.join("\n") }
}

/// 删一段会话。kids：下面有几段子会话
fn session(id: &str, title: &str, kids: usize, busy: bool) -> Question {
    let mut said = Vec::new();
    if kids > 0 {
        said.push(format!("它下面有 {kids} 段子会话，可以一起删，也可以留着。"));
    }
    if busy {
        said.push("还在干活的会先停下。".into());
    }
    said.push("删掉不能恢复。".into());
    let mut q = question(id, format!("删除「{}」？", short(title)), said.join("\n"), "删除");
    if kids > 0 {
        q.buttons.truncate(1);
        q.buttons.extend([("只删它", look::RED_BG, Hit::Sure(false)), ("一起删", look::RED_BG, Hit::Sure(true))]);
    }
    q
}

impl State {
    /// 这件事该怎么问；没有那一项了是 None
    fn question(&self, hit: Hit) -> Option<Question> {
        let b = &self.brain;
        let text = |v: &serde_json::Value, key: &str| v[key].as_str().unwrap_or("").to_string();
        Some(match hit {
            Hit::Remove(i) => {
                let s = b.listed(i)?;
                let (kids, busy) = b.family(i, |id| b.busy(id) || self.said_of(id).is_some_and(|r| r.busy()));
                session(&s.id, &s.title, kids, busy)
            }
            Hit::Serve(services::Do::Drop(i)) => {
                let (who, name, said) = self.drop_question(i)?;
                question(who, format!("不要「{}」了？", short(&name)), said, "删掉")
            }
            Hit::DropLocal(i) => {
                let m = self.local_list("local").get(i)?.clone();
                question(text(&m, "id"), format!("删掉「{}」？", short(&text(&m, "name"))), "那台机器上下好的文件会删掉，要用得重新下。", "删掉文件")
            }
            Hit::DropPower(i) => {
                let p = self.local_list("powers").get(i)?.clone();
                question(text(&p, "id"), format!("删掉「{}」？", short(&text(&p, "title"))), "要用得重新装。", "删掉")
            }
            Hit::RemoveServer(i) => {
                let name = &b.servers.get(i)?.name;
                question(name, format!("删掉 MCP 服务「{}」？", short(name)), "", "删掉")
            }
            Hit::RemoveSecret(i) => {
                let s = b.secrets.as_ref()?.get(i)?;
                let said = if s.users.is_empty() { "命令、脚本里可能写着它。".into() } else { format!("删了，{} 就连不上了。", s.users) };
                question(&s.name, format!("删掉密钥「{}」？", short(&s.name)), said, "删掉")
            }
            Hit::RemoveSkill(i) => {
                let s = b.skills.get(i)?;
                question(&s.file, format!("删掉技能「{}」？", short(&s.name)), ASIDE, "删掉")
            }
            Hit::RemoveDef(i) => {
                let d = b.defs.get(i)?;
                let title = if d.agent { format!("删掉子智能体「{}」？", short(&d.name)) } else { format!("删掉命令「/{}」？", short(&d.name)) };
                question(format!("{}{}", d.agent, d.name), title, ASIDE, "删掉")
            }
            Hit::RemoveScript(i) => {
                let name = text(self.aide.scripts.as_ref()?.get(i)?, "name");
                question(&name, format!("删掉脚本工具「{}」？", short(&name)), "会挪到那台工具文件夹的 .trash 里，还能找回来。", "删掉")
            }
            Hit::RemovePlugin(i) => {
                let p = self.aide.plugins.as_ref()?.get(i)?;
                let (name, title) = (text(p, "name"), text(&p["contents"], "title"));
                question(&name, format!("删掉插件「{}」？", short(if title.is_empty() { &name } else { &title })), "它带来的技能、命令、MCP 服务、钩子也跟着没了。", "删掉")
            }
            Hit::LoopRemove(i) => {
                let t = self.aide.loops.as_ref()?.get(i)?;
                question(t["id"].to_string(), format!("删掉定时任务「{}」？", short(&text(t, "content"))), "", "删掉")
            }
            Hit::RemoveMemo(i) => {
                let m = b.memos.get(i)?;
                question(&m.id, "删掉这条记忆？".into(), format!("「{}」", short(&m.text)), "删掉")
            }
            Hit::Clear(i) => {
                let (id, _, spare) = b.space.as_ref()?.items.get(i)?;
                let (title, said) = match id.as_str() {
                    "uploads" => ("清掉没在用的图和附件？", "哪段对话都没在用、放了 7 天的"),
                    "logs" => ("清掉旧日志？", "7 天没再写的"),
                    "trash" => ("把挪到一边的都清掉？", "删掉的技能、子智能体，带会话时换掉的旧文件，清掉就找不回来了"),
                    _ => return None,
                };
                question(id, title.into(), format!("{said}，共 {}。", bytes(*spare)), "清掉")
            }
            Hit::ChannelRemove(i) => {
                let c = self.aide.channels.get(i)?;
                question(c["id"].to_string(), format!("删掉「{}」？", short(&text(c, "title"))), "再用得重新加、重新绑人。", "删掉")
            }
            Hit::Unbind(i) => {
                let (group, who, name) = self.bound_to(i)?;
                question(who, format!("解绑「{}」？", short(&name)), if group { "这个群里说的话它就不听了。" } else { "这个人说的话它就不听了。" }, "解绑")
            }
            Hit::AideClear => {
                let said = format!("{}说过的话、收到的回执都删掉，找不回来；记忆和各段会话不动。", self.aide.at_work());
                question("", "清空跟它说过的话？".into(), said, "都删掉")
            }
            Hit::DropVoice(i) => {
                let name = self.voice_name(i)?;
                question(&name, format!("删掉声音「{}」？", short(&name)), "念话换回默认的声音。", "删掉")
            }
            Hit::PrintDo("clear") => question("", "删掉你的声纹？".into(), "再用得重新念三句话登记。", "删掉"),
            Hit::Revert(i) => {
                let c = b.changes.get(i).filter(|_| !b.generating())?;
                let said = match c.status.as_str() {
                    _ if b.is_mixed(&c.path) => "后来别人也改了同一处，分不开：整份换回去，后来改的也会没。",
                    "A" => "它是这段会话新建的，撤回就是删掉。",
                    _ => "这段会话改的退回去，别人后来改的留着。",
                };
                question(format!("{}{said}", c.path), format!("撤回「{}」？", short(b.short(&c.path))), said, "撤回")
            }
            Hit::RevertAll => {
                let n = b.changes.iter().filter(|c| c.known).count();
                let id = b.current().filter(|_| !b.generating() && n > 0)?;
                question(id, format!("撤回这段会话改的 {n} 个文件？"), "都回到这段会话改之前的样子，别人后来改的留着。", "撤回")
            }
            Hit::EndShell => {
                let (id, going) = self.ending()?;
                question(id, "关掉这个终端？".into(), stops("关掉", &going, &[]), "关掉")
            }
            Hit::Quit(again) => {
                let (title, does) = if again { ("重启换上新版？", "重启") } else { ("退出 EDITH？", "退出") };
                let unsaved = UNSAVED.lock().unwrap().iter().cloned().collect::<Vec<_>>();
                question("", title.into(), stops(does, &peek::running(), &unsaved), does)
            }
            Hit::Leave => question("", "关掉这个窗口？".into(), stops("关掉", &[], &b.loses()), "关掉"),
            Hit::Fit => {
                let (title, said, does) = self.fit_question()?;
                let mut q = question(self.host(), title.into(), said, does);
                q.buttons[1].1 = look::TINT;
                if let Some(other) = self.other_way() {
                    q.buttons.insert(1, (other, look::TINT, Hit::Sure(true)));
                }
                q
            }
            Hit::Improve(improve::Do::Push(i)) => {
                let p = self.aide.improve["proposals"].get(i)?;
                let mut q = question(text(p, "id"), format!("推送「{}」？", short(&text(p, "summary"))), format!("把分支 {} 推到远程仓库；合并由你决定。", text(p, "branch")), "推送");
                q.buttons[1].1 = look::TINT;
                q
            }
            Hit::Improve(improve::Do::Discard(i)) => {
                let p = self.aide.improve["proposals"].get(i)?;
                question(text(p, "id"), format!("丢掉「{}」？", short(&text(p, "summary"))), "改好的那个分支一起删掉。", "丢掉")
            }
            Hit::Prompts(prompts::Do::Bundled) => {
                let kept = self.aide.prompts["gitAvailable"] != false;
                question("", "都恢复成自带的？".into(), if kept { "现在的会留着一版，还退得回来。" } else { "那台没有 git：改过的都没了，找不回来。" }, "都换成自带的")
            }
            Hit::Prompts(prompts::Do::Back(i)) => {
                let v = self.aide.prompts["history"].get(i)?;
                let mut q = question(text(v, "id"), format!("退回「{}」？", short(&text(v, "message"))), "现在的也留着一版，还换得回来。", "退回去");
                q.buttons[1].1 = look::TINT;
                q
            }
            _ => return None,
        })
    }

    /// 前面有弹窗挡着：设置，或者正问着
    pub fn covered(&self) -> bool {
        self.in_sheet() || self.asking.is_some()
    }

    pub fn ask(&mut self, hit: Hit) {
        // 断着：答应了也做不了，先不问
        if matches!(hit, Hit::Revert(_) | Hit::RevertAll) && !self.brain.connected() {
            return self.say(crate::brain::COMING.into());
        }
        self.asking = self.question(hit).map(|q| (hit, q.who));
    }

    /// 要关、要退了才问的：窗口藏着、在后面的话先叫出来
    pub fn ask_first(&mut self, hit: Hit) {
        if !self.focused {
            self.come_back();
        }
        self.ask(hit);
        self.window.request_redraw();
    }

    /// 弹窗后面暗下去多少
    pub fn shade(&self) -> f32 {
        if self.dark { 0.5 } else { 0.28 }
    }

    /// 正问着什么（给读屏软件念的）
    pub fn asked(&self) -> Option<String> {
        self.asking.as_ref().and_then(|a| self.question(a.0)).map(|q| q.title)
    }

    /// 还问不问：那一项在别处删了、换了人就不问了
    pub fn still_asked(&mut self) -> bool {
        let Some((hit, who)) = self.asking.take() else { return false };
        // 会话的先后会变：还是那一段，看它现在在第几
        let hit = if let Hit::Remove(_) = hit { self.brain.find_listed(&who).map(Hit::Remove) } else { Some(hit) };
        self.asking = hit.filter(|hit| self.question(*hit).is_some_and(|q| q.who == who)).map(|hit| (hit, who));
        self.asking.is_some()
    }

    /// 答了：点在别处不算。答应了的回要做的那件事（删会话、关终端、退出在这里就做了）
    pub fn settle(&mut self, hit: Option<Hit>) -> Option<Hit> {
        match hit {
            Some(Hit::Unsure) => self.asking = None,
            Some(Hit::Sure(kids)) if self.still_asked() => match self.asking.take()? {
                (Hit::Remove(_), id) => self.remove_session(&id, kids),
                (Hit::Fit, _) if kids => self.go_other_way(),
                (Hit::EndShell, _) => self.end_asked(),
                (Hit::Quit(again), _) => self.quits = Some((again, true)),
                (Hit::Leave, _) => {
                    self.brain.give_up();
                    self.closing = true;
                }
                (hit, _) => return Some(hit),
            },
            _ => {}
        }
        None
    }

    fn remove_session(&mut self, id: &str, kids: bool) {
        if self.brain.current().is_some_and(|now| now == id || kids && self.brain.below(now, id)) {
            self.cancel_edit();
            self.page = None;
        }
        self.manage(id, "sessions.remove", json!({ "id": id, "kids": kids }));
    }

    pub fn draw_ask(&mut self, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let Some(q) = self.asking.as_ref().and_then(|a| self.question(a.0)) else { return };
        let pw = (w - 40.0).min(380.0);
        let mut lines = Vec::new();
        for (text, size, bold, color) in [(q.title, 15.0, true, look::INK), (q.said, 13.0, false, look::SOFT)] {
            // 两截之间空一点
            let gap = if lines.is_empty() { 0.0 } else { 8.0 };
            for (i, l) in wrap(&text, size, pw - PAD * 2.0).iter().enumerate() {
                let (k, _, high) = self.text.label(l, size, bold, None);
                lines.push((k, if i == 0 { gap } else { 0.0 }, high, color));
            }
        }
        let ph = PAD * 2.0 + lines.iter().map(|l| l.1 + l.2).sum::<f32>() + 20.0 + 28.0;
        let (x, y) = (((w - pw) / 2.0).round(), ((h - ph) / 2.0).max(8.0).round());
        self.cover(w, h, [x, y, pw, ph], quads);
        let bg = if self.dark { look::FILL1 } else { look::BG };
        quads.push(Quad::new(x, y, pw, ph, rgba(bg, 1.0), 16.0, NO_CLIP));
        let mut ty = y + PAD;
        for (k, gap, high, color) in lines {
            self.text.push(Src::Label(k), x + PAD, ty + gap, NO_CLIP, color);
            ty += gap + high;
        }
        self.buttons(x + pw - PAD, y + ph - PAD - 28.0, &q.buttons, NO_CLIP, quads);
    }

    /// 弹窗后面压暗、都点不着；窗口边上一圈淡影、一道边
    pub fn cover(&mut self, w: f32, h: f32, [x, y, pw, ph]: [f32; 4], quads: &mut Vec<Quad>) {
        self.hits.clear();
        self.zones.clear();
        self.lanes_at = None;
        self.hits.push(([0.0, 0.0, w, h], Hit::Sheet));
        quads.push(Quad::new(0.0, 0.0, w, h, rgba(0, self.shade()), 0.0, NO_CLIP));
        for grow in [14.0, 8.0, 3.0] {
            quads.push(Quad::new(x - grow, y - grow + 4.0, pw + grow * 2.0, ph + grow * 2.0, rgba(0, 0.05), 16.0 + grow, NO_CLIP));
        }
        quads.push(gfx::rim([x, y, pw, ph], self.scale(), 16.0, NO_CLIP));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_goes() {
        let labels = |kids, busy| {
            let q = session("1", "甲", kids, busy);
            format!("{}{}{}", q.title, q.said, q.buttons.iter().map(|b| b.0).collect::<Vec<_>>().join("/"))
        };
        assert_eq!(labels(0, false), "删除「甲」？删掉不能恢复。取消/删除");
        assert_eq!(labels(2, true), "删除「甲」？它下面有 2 段子会话，可以一起删，也可以留着。\n还在干活的会先停下。\n删掉不能恢复。取消/只删它/一起删");
        let names = |n: usize| (1..=n).map(|i| format!("第 {i} 条 · 甲")).collect::<Vec<_>>();
        assert_eq!(stops("退出", &names(1), &[]), "终端里还没完，退出就停了：\n第 1 条 · 甲");
        assert_eq!(stops("关掉", &names(6), &[]), "终端里还没完，关掉就停了：\n第 1 条 · 甲\n第 2 条 · 甲\n第 3 条 · 甲\n第 4 条 · 甲\n还有 2 条");
        let lost = ["权限、模型 · 甲".to_string()];
        assert_eq!(stops("关掉", &[], &lost), "刚改的还没存上，关掉就没了：\n权限、模型 · 甲");
        assert_eq!(stops("退出", &names(1), &lost), "终端里还没完，退出就停了：\n第 1 条 · 甲\n刚改的还没存上，退出就没了：\n权限、模型 · 甲");
        assert_eq!(stops("退出", &[], &[]), "刚才没完的已经好了。");
        // 一起删的那个才带下面的
        assert!(session("1", "甲", 2, false).buttons.iter().all(|b| (b.0 == "一起删") == (b.2 == Hit::Sure(true))));
        assert_eq!((short(&"长".repeat(80)), short("看看邮件\n再说"), short(" 短 ")), ("长".repeat(NAME) + "…", "看看邮件…".into(), "短".into()));
    }
}
