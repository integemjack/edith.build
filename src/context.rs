//! 右键菜单：会话列表里的一段、对话里的一条、写字的框、文件和看着的文件、终端。
//! 每一项就是一个已经有的按钮（Hit），点中了照点那个按钮走；复制粘贴这几样没有按钮，在这里做。

use winit::event::MouseButton;
use winit::keyboard::{Key, NamedKey};

use crate::cards::Card;
use crate::chat::Target;
use crate::gfx::{self, NO_CLIP, Quad, rgba};
use crate::icon::Icon;
use crate::term::Afoot;
use crate::text::Src;
use crate::{Hit, Hold, State, TEXT_X, aloud, inside, look};

const ROW: f32 = 28.0;
const GAP: f32 = 9.0;

/// 没有按钮的几样
#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Do {
    Cut,
    Copy,
    /// 复制对话里选着的（输入框里也选着字时不拿它的）
    Heard,
    Paste,
    /// 全选：框里的、对话的
    All,
    Chat,
    /// 指着的链接、文件；文件从工作目录算起的写法、写进输入框、在访达里看
    Link,
    Short,
    Quote,
    Reveal,
    /// 用平时开它的那个程序打开
    Outside,
    /// 那台机器上的存到这台来
    Keep,
    /// 指着的代码块
    Code(usize, usize),
    /// 会话单独开窗口
    Alone(usize),
    /// 左边列着的终端：里面在跑的停掉、整个关掉
    Halt,
    End,
}

pub struct Popup {
    at: (f32, f32),
    /// 没有字的是一条线
    items: Vec<(&'static str, Hit)>,
    /// 哪段会话的：菜单开着时列表可能动，点的时候再找它在第几
    who: Option<String>,
    /// 左边列着的终端里的哪一件
    shell: Option<Afoot>,
    /// 指着的链接、文件
    link: String,
    /// 画出来的每一项：第几项、在哪
    rows: Vec<(usize, [f32; 4])>,
}

/// 按下的时候菜单开着：没开、点在外面、点中了哪个按钮、已经做完了
pub enum Popped {
    Shut,
    Away,
    On(Hit),
    Done,
}

/// 隔开几项的那条线
const LINE: (&str, Hit) = ("", Hit::Keep);

/// 说的是第几段会话的，换成它现在的位置
fn moved(hit: Hit, i: usize) -> Hit {
    match hit {
        Hit::Pin(_) => Hit::Pin(i),
        Hit::Rename(_) => Hit::Rename(i),
        Hit::Under(_) => Hit::Under(i),
        Hit::NewBeside(_) => Hit::NewBeside(i),
        Hit::Remove(_) => Hit::Remove(i),
        Hit::Give(crate::give::Do::Open(_)) => Hit::Give(crate::give::Do::Open(i)),
        Hit::Context(Do::Alone(_)) => Hit::Context(Do::Alone(i)),
        other => other,
    }
}

impl State {
    /// 右键按下了。回 false：不归这里管（智能体图里是转视角）
    pub fn press_right(&mut self, x: f32, y: f32) -> bool {
        if self.viewing.is_some() {
            self.pop(vec![("复制图片", Hit::CopyView)]);
            return true;
        }
        // 弹窗挡着的不算
        let on: Vec<Hit> = self.hits.iter().rev().filter(|h| inside(h.0, x, y)).map(|h| h.1).take_while(|h| *h != Hit::Sheet).collect();
        if !self.in_sheet() && self.card_on(Card::Term) && inside(self.terms.rect, x, y) {
            let mut items = Vec::new();
            if self.press_terminal(x, y, MouseButton::Right) {
                // 里面的程序自己要鼠标
                if self.hold != Hold::None {
                    return true;
                }
                if self.terminal().and_then(|t| t.selected()).is_some() {
                    items.push(("复制", Hit::Context(Do::Copy)));
                }
                items.push(("粘贴", Hit::Context(Do::Paste)));
            } else if let Some(i) = on.iter().find_map(|h| if let Hit::TerminalTab(i) = h { Some(*i) } else { None }) {
                self.pick_terminal(i);
            }
            items.extend(self.terminal_items());
            self.pop(items);
            return true;
        }
        // 点在终端外面了：复制、粘贴说的都不是终端
        self.terms.focused = false;
        if let Some(hit) = on.iter().copied().find(|h| matches!(h, Hit::Field(_) | Hit::Composer)) {
            self.pop_field(hit, x, y);
        } else if on.contains(&Hit::Code) {
            self.give_keys(!self.in_sheet());
            let copy = self.viewing_file().and_then(crate::viewer::Viewer::selected).map(|_| ("复制", Hit::Context(Do::Copy)));
            self.pop(copy.into_iter().chain([("全选", Hit::Context(Do::All))]).collect());
        } else if self.in_sheet() {
        } else if let Some(i) = on.iter().find_map(|h| if let Hit::Row(i) = h { Some(*i) } else { None }) {
            self.pop_row(i);
        } else if let Some(n) = on.iter().find_map(|h| if let Hit::Afoot(n) = h { Some(*n) } else { None }) {
            self.pop_afoot(n);
        } else if let Some(hit) = on.iter().copied().find(|h| matches!(h, Hit::File(_) | Hit::Leaf(_))) {
            self.pop_file(hit);
        } else if self.card_on(Card::Tree) && inside(self.panel.view_rect, x, y) {
            return false;
        } else if (self.page.is_none() || self.aide.shown) && inside(self.list_rect, x, y) {
            self.pop_chat(x, y);
        }
        true
    }

    /// 键盘的菜单键：走到哪就是哪，没在走是正写字的框
    pub fn pop_by_key(&mut self) {
        if self.ring.is_none() {
            let r = match self.focus_id() {
                Some(i) => self.hits.iter().rev().find(|h| h.1 == Hit::Field(i)).map(|h| h.0),
                None => self.writing().then(|| self.composer_rect()),
            };
            let Some(r) = r else { return };
            let had = self.field().selection().map(|s| (s.start, s.end)).unwrap_or((self.field().cursor, self.field().cursor));
            self.mouse = (r[0] + TEXT_X, r[1] + r[3] / 2.0);
            self.press_right(self.mouse.0, self.mouse.1);
            self.field().select(had.0, had.1);
            return;
        }
        self.press_right(self.mouse.0, self.mouse.1);
    }

    fn pop(&mut self, items: Vec<(&'static str, Hit)>) {
        if !items.is_empty() {
            (self.menu, self.tipping) = (None, None);
            self.popup = Some(Popup { at: self.mouse, items, who: None, shell: None, link: String::new(), rows: Vec::new() });
        }
    }

    /// 写字的框：没选着字就把光标挪过去
    fn pop_field(&mut self, hit: Hit, x: f32, y: f32) {
        let here = match hit {
            Hit::Field(i) => self.focus_id() == Some(i),
            _ => self.page.is_none() && self.focus_id().is_none(),
        };
        if !here || self.field().selection().is_none() {
            self.press_page(Some(hit));
            if hit == Hit::Composer {
                self.press_text(Hold::Composer, x, y);
            }
            // 不是拖着选字，也不算连点的第一下
            self.hold = Hold::None;
            self.clicks.2 = 0;
        }
        let (some, picked) = (!self.field().text.is_empty(), self.field().selected().is_some());
        let all = [(picked, "剪切", Do::Cut), (picked, "复制", Do::Copy), (true, "粘贴", Do::Paste), (some, "全选", Do::All)];
        self.pop(all.into_iter().filter(|i| i.0).map(|i| (i.1, Hit::Context(i.2))).collect());
    }

    /// 会话列表里的一段：右键、点后面那三个点
    pub fn pop_row(&mut self, i: usize) {
        let Some(s) = self.brain.listed(i).cloned() else { return };
        let (can, free, here) = (self.reaches(i) && (self.brain.manage || self.brain.there(i).is_some()), !self.busy_row(i), self.brain.far(i).is_none());
        let all = [
            (can, "在同一目录新建对话", Hit::NewBeside(i)),
            (can && here, "新建子会话", Hit::Under(i)),
            (can, LINE.0, LINE.1),
            (can, if s.pinned { "取消置顶" } else { "置顶" }, Hit::Pin(i)),
            (!self.elsewhere.contains(&s.id), "在新窗口中打开", Hit::Context(Do::Alone(i))),
            (can, "重命名", Hit::Rename(i)),
            (can && free && here, "带到别的机器", Hit::Give(crate::give::Do::Open(i))),
            (can, LINE.0, LINE.1),
            (self.reaches(i), "删除", Hit::Remove(i)),
        ];
        self.pop(all.into_iter().filter(|i| i.0).map(|i| (i.1, i.2)).collect());
        if let Some(p) = &mut self.popup {
            p.who = Some(s.id);
        }
    }

    /// 会话列表里列着的终端
    pub fn pop_afoot(&mut self, n: usize) {
        let Some(a) = self.afoot_at(n).cloned() else { return };
        let halt = a.running.then_some(("停掉这个命令", Hit::Context(Do::Halt)));
        self.pop(halt.into_iter().chain([("关掉这个终端", Hit::Context(Do::End))]).collect());
        if let Some(p) = &mut self.popup {
            p.shell = Some(a);
        }
    }

    /// 菜单开着的是哪个终端的
    pub fn popped_shell(&self) -> Option<&str> {
        self.popup.as_ref()?.shell.as_ref().map(|a| a.id.as_str())
    }

    /// 会话列表怎么排
    pub fn pop_sorts(&mut self) {
        self.pop(vec![("目录排序", Hit::ByTime(false)), ("时间排序", Hit::ByTime(true))]);
    }

    /// 是右键菜单里的一项
    pub fn in_popup(&self, r: [f32; 4]) -> bool {
        self.popup.as_ref().is_some_and(|p| p.rows.iter().any(|row| row.1 == r))
    }

    /// 菜单开着的是哪段会话的
    pub fn popped_row(&self) -> Option<&str> {
        self.popup.as_ref()?.who.as_deref()
    }

    /// 文件卡片里的一个文件、目录
    fn pop_file(&mut self, hit: Hit) {
        let mut all = Vec::new();
        let (path, gone, dir) = match hit {
            Hit::File(i) => {
                let Some(c) = self.brain.changes.get(i).cloned() else { return };
                let gone = c.status == "D";
                all.push((true, "看改动", Hit::File(i)));
                all.push((!gone, "打开", Hit::WholeFile(i)));
                all.push((c.known, "复制改动", Hit::CopyDiff(i)));
                all.push((c.known && !self.brain.generating(), "撤回", Hit::Revert(i)));
                (c.path, gone, false)
            }
            Hit::Leaf(i) => match self.leaf_path(i) {
                Some((path, dir)) => (path, false, dir),
                None => return,
            },
            _ => return,
        };
        let here = self.place.as_ref().is_some_and(|p| p.host.is_none());
        let reveal = if cfg!(target_os = "macos") { "在访达里看" } else { "看它在哪" };
        let short = self.brain.short(&path) != path;
        all.extend([(true, "写进话里", Do::Quote), (true, "复制路径", Do::Link), (short, "复制相对路径", Do::Short), (here && !gone && !dir, "用默认程序打开", Do::Outside), (!here && !gone && !dir, "存到这台", Do::Keep), (here && !gone, reveal, Do::Reveal)].map(|(on, label, what)| (on, label, Hit::Context(what))));
        self.pop_with(all.into_iter().filter(|i| i.0).map(|i| (i.1, i.2)).collect(), path, None);
    }

    /// 说的是这个文件的；at 是摆在哪（没有就在鼠标那儿）
    pub fn pop_with(&mut self, items: Vec<(&'static str, Hit)>, path: String, at: Option<(f32, f32)>) {
        self.pop(items);
        if let Some(p) = &mut self.popup {
            (p.link, p.at) = (path, at.unwrap_or(p.at));
        }
    }

    /// 对话里：选着的字、指着的链接和代码、这一条
    fn pop_chat(&mut self, x: f32, y: f32) {
        let mut items = Vec::new();
        if self.chat.selected_text().is_some_and(|t| !t.is_empty()) {
            items.push(("复制", Hit::Context(Do::Heard)));
        }
        let link = match self.chat.target(x, y) {
            Some(Target::Link(url)) if url.starts_with(crate::kin::GOTO) => String::new(),
            Some(Target::Link(url)) => {
                items.push((if url.contains("://") && !url.starts_with("file:") { "复制链接" } else { "复制路径" }, Hit::Context(Do::Link)));
                url
            }
            _ => String::new(),
        };
        if let Some((seg, piece)) = self.chat.code_under(x, y) {
            items.push(("复制代码", Hit::Context(Do::Code(seg, piece))));
        }
        if let Some(mi) = self.chat.bubble_at(x, y).filter(|_| !self.aide.shown) {
            let (msgs, live) = self.brain.messages();
            if let Some(m) = msgs.get(mi) {
                if m.user {
                    items.push(("复制这条", Hit::CopyMsg(mi)));
                    if let Some(at) = m.index.filter(|_| self.brain.editable(m)) {
                        items.extend([("重发", Hit::Retry(at)), ("编辑", Hit::Edit(at))]);
                    }
                } else if mi < live && !aloud::answer(m).is_empty() {
                    items.extend([("复制这条", Hit::CopyMsg(mi)), (self.reading_label(&m.id).unwrap_or("念"), Hit::ReadMsg(mi))]);
                    if self.brain.cut(mi).is_some() {
                        items.push(("另开一段", Hit::Part(mi)));
                    }
                }
            }
        }
        if self.chat.msg_count() > 0 {
            items.push(("全选", Hit::Context(Do::Chat)));
        }
        self.pop(items);
        if let Some(p) = &mut self.popup {
            p.link = link;
        }
    }

    /// 菜单开着时按下了
    pub fn press_popup(&mut self, x: f32, y: f32) -> Popped {
        let Some(p) = self.popup.take() else { return Popped::Shut };
        let Some(n) = p.rows.iter().find(|r| inside(r.1, x, y)).map(|r| r.0) else { return Popped::Away };
        let mut hit = p.items[n].1;
        if let Some(who) = &p.who {
            let Some(i) = self.brain.find_listed(who) else { return Popped::Done };
            hit = moved(hit, i);
        }
        // 改动列表也会变
        if let Hit::File(at) | Hit::WholeFile(at) | Hit::Revert(at) | Hit::CopyDiff(at) = &mut hit {
            let Some(i) = self.brain.changes.iter().position(|c| c.path == p.link) else { return Popped::Done };
            *at = i;
        }
        let Hit::Context(what) = hit else { return Popped::On(hit) };
        match what {
            Do::Copy => self.copy_picked(),
            Do::Heard => self.copy(self.chat.selected_text().unwrap_or_default()),
            Do::Cut => self.cut_picked(),
            Do::All => self.pick_all(false),
            Do::Chat => self.pick_all(true),
            Do::Paste if self.in_terminal() => self.paste_terminal(),
            Do::Paste => self.paste(false),
            Do::Link => self.copy(p.link),
            Do::Short => {
                let path = self.brain.short(&p.link).to_string();
                self.copy(path);
            }
            Do::Quote => self.quote_path(&p.link),
            Do::Reveal => self.show_file(p.link),
            Do::Outside => self.open_outside(&p.link),
            Do::Keep => {
                let path = self.brain.full(&p.link);
                self.keep_there(&path);
            }
            Do::Code(seg, piece) => {
                let code = self.chat.code_at(seg, piece);
                self.copy(code);
            }
            Do::Alone(i) => self.stand_alone(i, None),
            Do::Halt => p.shell.into_iter().for_each(|a| self.halt_afoot(a)),
            Do::End => p.shell.into_iter().for_each(|a| self.shut_terminal(a.place, a.id)),
        }
        self.relayout_composer();
        Popped::Done
    }

    /// 菜单开着时的键：上下走、回车点、别的收起来。回 true：在鼠标那里点一下
    pub fn popup_key(&mut self, key: &Key) -> bool {
        let Some(p) = &self.popup else { return false };
        let n = p.rows.len();
        let now = p.rows.iter().position(|r| self.over(r.1));
        let to = match key {
            Key::Named(NamedKey::ArrowDown) => now.map_or(0, |i| (i + 1) % n.max(1)),
            Key::Named(NamedKey::ArrowUp) => now.map_or(n.saturating_sub(1), |i| (i + n - 1) % n.max(1)),
            Key::Named(NamedKey::Enter | NamedKey::Space) if now.is_some() => return true,
            Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Super) => return false,
            _ => {
                self.popup = None;
                return false;
            }
        };
        if let Some((_, r)) = p.rows.get(to) {
            self.mouse = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        }
        false
    }

    /// 小菜单里能开能关的、几个里挑一个的：开着的打勾
    pub fn turned_on(&self, hit: Hit) -> Option<bool> {
        match hit {
            Hit::ByTime(on) => Some(on == self.kept.borrow().by_time()),
            Hit::Files(crate::files::Do::Wrap) => Some(self.kept.borrow().wraps()),
            Hit::Hidden => Some(self.files.dotted()),
            _ => None,
        }
    }

    pub fn draw_popup(&mut self, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let Some(mut p) = self.popup.take() else { return };
        let labels: Vec<_> = p.items.iter().map(|i| self.text.label(i.0, 13.0, false, None)).collect();
        let icon = |label, hit| match self.turned_on(hit) {
            Some(on) => on.then_some(Icon::Check),
            None => crate::signs::sign(label, hit, look::FILL1).map(|i| i.0),
        };
        let icons: Vec<_> = p.items.iter().map(|i| icon(i.0, i.1)).collect();
        // 有一项带图标，字就都往右让
        let left = if icons.iter().any(Option::is_some) { 34.0 } else { 11.0 };
        let high = |label: &str| if label.is_empty() { GAP } else { ROW };
        let pw = labels.iter().fold(90.0f32, |m, l| m.max(l.1)) + left + 25.0;
        let ph = p.items.iter().map(|i| high(i.0)).sum::<f32>() + 10.0;
        // 右边、下面放不下就往左、往上
        let x = if p.at.0 + pw > w - 6.0 { p.at.0 - pw } else { p.at.0 }.max(6.0);
        let y = if p.at.1 + ph > h - 6.0 { p.at.1 - ph } else { p.at.1 }.max(6.0);
        quads.push(gfx::rim([x, y, pw, ph], self.scale(), 10.0, NO_CLIP));
        quads.push(Quad::new(x, y, pw, ph, rgba(look::FILL1, 1.0), 10.0, NO_CLIP));
        p.rows.clear();
        let mut top = y + 5.0;
        for (i, (k, _, lh)) in labels.into_iter().enumerate() {
            let (label, hit) = p.items[i];
            let r = [x + 5.0, top, pw - 10.0, high(label)];
            top += r[3];
            if label.is_empty() {
                quads.push(Quad::fill([r[0] + 6.0, r[1] + GAP / 2.0 - 0.5, r[2] - 12.0, 1.0], look::FILL3, 0.0, NO_CLIP));
                continue;
            }
            let lit = self.over(r);
            if lit {
                quads.push(Quad::fill(r, look::ACCENT, 6.0, NO_CLIP));
            }
            if let Some(icon) = icons[i] {
                self.text.push(Src::Icon(icon, 15), r[0] + 10.0, r[1] + 6.5, NO_CLIP, if lit { look::BG } else { look::SOFT });
            }
            self.text.push(Src::Label(k), r[0] + left, r[1] + (ROW - lh) / 2.0, NO_CLIP, if lit { look::BG } else { look::INK });
            self.hits.push((r, hit));
            p.rows.push((i, r));
        }
        self.popup = Some(p);
    }

    // ---------------- 复制、剪切、全选：快捷键和菜单走同一处 ----------------

    /// 输入框里选着的先算，没有才是对话里、文件里选着的
    pub fn copy_picked(&mut self) {
        if self.in_terminal() {
            if let Some(text) = self.terminal().and_then(|t| t.selected()) {
                self.copy(text);
            }
            return;
        }
        let file = self.viewing_file().filter(|_| self.focus_id().is_none()).map(crate::viewer::Viewer::selected);
        let shown = file.unwrap_or_else(|| self.chat.selected_text());
        if let Some(t) = self.field().selected().map(str::to_string).or(shown) {
            self.copy(t);
        }
    }

    /// chat：说的是对话里的字，不是输入框里的
    pub fn pick_all(&mut self, chat: bool) {
        if self.viewing_file().is_some() && self.focus_id().is_none() {
            self.select_code();
        } else if chat {
            self.chat.select_all();
        } else {
            let end = self.field().text.len();
            self.field().select(0, end);
        }
    }

    pub fn cut_picked(&mut self) {
        if let Some(t) = self.field().selected().map(str::to_string) {
            self.copy(t);
            self.field().cut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_session_when_the_list_moves() {
        assert!(moved(Hit::Pin(3), 5) == Hit::Pin(5));
        assert!(moved(Hit::Remove(0), 2) == Hit::Remove(2));
        assert!(moved(Hit::Context(Do::Alone(1)), 0) == Hit::Context(Do::Alone(0)));
        // 不是说会话的不动
        assert!(moved(Hit::Retry(4), 1) == Hit::Retry(4));
    }
}
