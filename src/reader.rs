//! 读屏软件（VoiceOver、讲述人、Orca）：把画出来的报给系统。没有人听的时候什么都不做。
//! 能按的就是键盘能走到的那些（ring.rs）；名字是画在它上面的字，只有图标的用悬停时写的那句。

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use accesskit_winit::Adapter;
use accesskit::{
    Action, ActionData, ActionHandler, ActionRequest, ActivationHandler, Affine, DeactivationHandler, Live, Node, NodeId, Rect, Role, TextPosition, TextSelection, Toggled, TreeId, TreeInfo, TreeUpdate,
};
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::chat::Target;
use crate::doc::{Kind, State as Now};
use crate::ring::Place;
use crate::text::Src;
use crate::windows::Post;
use crate::{HEADER_H, Hit, State, UserEvent, inside};

/// 一秒最多报几次：写回答的时候每帧都在变
const EVERY: Duration = Duration::from_millis(120);
const ROOT: NodeId = NodeId(1);
const NEWS: NodeId = NodeId(2);

pub struct Reader {
    pub adapter: Adapter,
    /// 有人在听
    on: Arc<AtomicBool>,
    last: Instant,
    focus: Option<NodeId>,
    /// 刚才在写回答：写完了说一声
    busy: bool,
}

struct Door(Arc<AtomicBool>, Post);

impl ActivationHandler for Door {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.store(true, Ordering::Relaxed);
        let _ = self.1.send_event(UserEvent::Wake);
        None
    }
}

impl DeactivationHandler for Door {
    fn deactivate_accessibility(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

impl ActionHandler for Door {
    fn do_action(&mut self, request: ActionRequest) {
        let _ = self.1.send_event(UserEvent::Act(Box::new(request)));
    }
}

impl Reader {
    /// 要在窗口露出来之前
    pub fn new(el: &ActiveEventLoop, window: &Window, post: &Post) -> Reader {
        let on = Arc::new(AtomicBool::new(false));
        let door = || Door(on.clone(), post.clone());
        Reader { adapter: Adapter::with_direct_handlers(el, window, door(), door(), door()), on, last: Instant::now(), focus: None, busy: false }
    }

    pub fn on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }
}

/// 图标、开关是什么：画的时候记下来
pub struct Name {
    pub r: [f32; 4],
    pub word: String,
    pub on: Option<bool>,
    /// 几个里挑一个的：选着没有
    pub picked: Option<bool>,
    /// 第几张弹窗里的、浮在上面的（菜单）：下面那层的别认错
    pub sheet: usize,
    pub top: bool,
}

impl Name {
    /// 说的是不是 r 这个：大小差不多、在一块儿。sheet：开着几张弹窗；menu：r 是菜单里的一项
    fn fits(&self, r: [f32; 4], sheet: usize, menu: bool) -> bool {
        let n = self.r;
        self.sheet >= sheet && (self.top || !menu) && inside(r, n[0] + n[2] / 2.0, n[1] + n[3] / 2.0) && n[2] * n[3] > r[2] * r[3] * 0.4
    }
}

/// 一样东西：在哪、归哪组
struct Bit {
    id: NodeId,
    node: Node,
    r: [f32; 4],
    group: usize,
    /// 浮在对话上面的，不归哪句话
    loose: bool,
}

const GROUPS: [&str; 9] = ["标题行", "会话列表", "对话", "输入", "智能体", "设置", "菜单", "设置有哪几页", "终端"];
/// 菜单、设置的分页、终端
const MENU: usize = 6;
const TABS: usize = 7;
const TERM: usize = 8;

fn id(what: impl Hash, seen: &mut HashMap<u64, u64>) -> NodeId {
    let mut h = DefaultHasher::new();
    what.hash(&mut h);
    let n = seen.entry(h.finish()).or_default();
    n.hash(&mut h);
    *n += 1;
    NodeId(h.finish().max(FIRST))
}

/// 念的时候不要的：箭头、圆点
fn clean(s: &str) -> String {
    s.replace(['▾', '▸', '●', '✓'], "").trim().trim_matches('，').replace("，，", "，")
}

/// 能滚的一块：往哪翻
const ROLLS: [(Place, bool, &str); 12] = [
    (Place::Side, true, "往上翻"),
    (Place::Side, false, "往下翻"),
    (Place::Chat, true, "往上翻"),
    (Place::Chat, false, "往下翻"),
    (Place::Page, true, "往上翻"),
    (Place::Page, false, "往下翻"),
    (Place::Files, true, "往上翻"),
    (Place::Files, false, "往下翻"),
    (Place::File, true, "往上翻"),
    (Place::File, false, "往下翻"),
    (Place::Agents, true, "往上翻"),
    (Place::Agents, false, "往下翻"),
];
/// 编号不能撞，撞了整个程序会停：1 窗口、2 主动念的、再是各组、上下翻，别的从 FIRST 起
const ROLL: u64 = 3 + GROUPS.len() as u64;
const FIRST: u64 = 1000;
const _: () = assert!(ROLL + (ROLLS.len() as u64) < FIRST);

/// 填字的格子里写着什么、光标在哪（ends：选中的另一头、光标，按字节），一行一份：没有这个，Linux 上读不出也填不了，别处念不出光标走到哪个字
fn write_out(field: &mut Node, key: NodeId, text: &str, ends: [usize; 2], out: &mut Vec<(NodeId, Node)>) {
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    if text.is_empty() || text.ends_with('\n') {
        lines.push("");
    }
    let (mut start, mut spots, mut kids) = (0, [None; 2], Vec::with_capacity(lines.len()));
    for (i, line) in lines.iter().enumerate() {
        let run = id(("行", key.0, i), &mut HashMap::new());
        let last = i + 1 == lines.len();
        for (spot, end) in spots.iter_mut().zip(ends) {
            if spot.is_none() && (end < start + line.len() || last) {
                let before = end.saturating_sub(start).min(line.len());
                *spot = Some(TextPosition { node: run, character_index: line.char_indices().take_while(|c| c.0 < before).count() });
            }
        }
        let mut n = Node::new(Role::TextRun);
        n.set_value(*line);
        n.set_character_lengths(line.chars().map(|c| c.len_utf8() as u8).collect::<Vec<_>>());
        out.push((run, n));
        kids.push(run);
        start += line.len();
    }
    if let [Some(anchor), Some(focus)] = spots {
        field.set_text_selection(TextSelection { anchor, focus });
    }
    field.set_children(kids);
}

fn rect(r: [f32; 4]) -> Rect {
    Rect { x0: r[0] as f64, y0: r[1] as f64, x1: (r[0] + r[2]) as f64, y1: (r[1] + r[3]) as f64 }
}

/// 只有图标、又没写悬停说明的
fn plain(hit: Hit) -> &'static str {
    match hit {
        Hit::Send | Hit::AideSay => "发送",
        Hit::Stop | Hit::AideStop => "停下",
        Hit::New => "新对话",
        Hit::OpenSettings => "设置",
        Hit::Bottom => "回到最下面",
        Hit::ClosePicker | Hit::CloseFind => "关掉",
        Hit::DropFile(_) => "去掉这个附件",
        Hit::Forget(_) => "从最近里去掉",
        Hit::DropDir(_) => "去掉这个目录",
        Hit::Machine(crate::machines::Do::Drop(_)) => "从列表移除",
        Hit::Composer => "给 EDITH 的话",
        Hit::Field(crate::pages::RENAME) => "新名字",
        Hit::Field(crate::pages::SEARCH) => "搜索对话",
        Hit::Seek(1) => "下一处",
        Hit::Seek(_) => "上一处",
        _ => "",
    }
}

impl State {
    /// 画的时候要不要记名字
    pub fn heard(&self) -> bool {
        self.reader.as_ref().is_some_and(Reader::on)
    }

    /// 画完一帧：报上去。words：前几个字是界面上的（后面是悬停的说明）
    pub fn tell_reader(&mut self, words: usize) {
        let Some(mut reader) = self.reader.take() else { return };
        if reader.on() {
            let due = reader.last + EVERY;
            if Instant::now() >= due {
                reader.adapter.update_if_active(|| self.draw_up(words, &mut reader.focus, &mut reader.busy));
                reader.last = Instant::now();
            } else {
                self.wake_by(due);
            }
        }
        self.reader = Some(reader);
    }

    /// 哪一组
    fn group_of(&self, x: f32, y: f32) -> usize {
        let chat = self.chat_rect;
        if self.covered() {
            5
        } else if x < self.side() {
            1
        } else if y < HEADER_H && x < chat[0] + chat[2] {
            0
        } else if !self.on_chat(x, y) {
            4
        } else if y > chat[1] + chat[3] {
            TERM
        } else if y > self.composer_rect()[1] - 1.0 && (self.page.is_none() || self.aide.shown) && !self.card_full() {
            3
        } else {
            2
        }
    }

    fn draw_up(&mut self, count: usize, focus: &mut Option<NodeId>, busy: &mut bool) -> TreeUpdate {
        let stops = self.stops_now();
        let said: HashMap<u64, Target> = self.chat.areas().into_iter().map(|(_, t)| (self.chat.mark(&t), t)).collect();
        let mut seen = HashMap::new();
        // ---- 字：画在按钮上的归按钮，别的自己一条 ----
        let mut words: Vec<Vec<(i32, i32, String)>> = vec![Vec::new(); stops.len()];
        let mut bits: Vec<Bit> = Vec::new();
        let mut texts: Vec<(String, [f32; 4], usize)> = Vec::new();
        // 弹窗叠着时只念最上面那张
        let sheet = if self.in_sheet() { self.text.sheet } else { self.asking.is_some() as usize };
        let floor = sheet * 2 + self.asking.is_some() as usize;
        let in_menu: Vec<bool> = stops.iter().map(|s| matches!(s.1, Hit::Pick(_) | Hit::Shop(..) | Hit::ShopLogin(_) | Hit::Unsay(_)) || self.in_popup(s.0)).collect();
        for it in self.text.items.iter().take(count).filter(|it| it.layer >= floor) {
            // 居中的几个字从栏的左边记起：往里挪到它真在的地方
            let mut shift = 0.0;
            let (text, w, h, key) = match it.src {
                Src::Label(k) => {
                    let Some(l) = self.text.labels.get(&k) else { continue };
                    (l.buffer.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"), l.w, l.h, (k, 0))
                }
                Src::Piece(i, k) => {
                    let Some(p) = self.chat.segs.get(i).and_then(|s| s.pieces.get(k)) else { continue };
                    if matches!(p.kind, Kind::Middle(_) | Kind::Press) {
                        shift = (p.w - p.line_w) / 2.0;
                    }
                    let text = match &p.kind {
                        // 右边写着字的（等你确认、没批准）自己会念
                        Kind::Row(row) => {
                            let says = if matches!(row.state, Now::Asks(_) | Now::Denied) { row.words() } else { row.says() };
                            let says = crate::kin::mentions(&says).0;
                            match row.open {
                                _ if row.key.is_empty() || row.leads && !row.open => says,
                                true => format!("▾ {says}"),
                                false => format!("▸ {says}"),
                            }
                        }
                        _ => p.text(),
                    };
                    (text, p.line_w, p.h, (self.chat.segs[i].key, k + 1))
                }
                _ => continue,
            };
            let (left, right) = ((it.x + shift).max(it.clip[0]), (it.x + shift + w).min(it.clip[2]));
            let (top, bottom) = (it.y.max(it.clip[1]), (it.y + h).min(it.clip[3]));
            if text.trim().is_empty() || bottom - top < 4.0 || right <= left {
                continue;
            }
            let r = [left, top, right - left, bottom - top];
            let owner = (0..stops.len())
                .filter(|i| inside(stops[*i].0, left + 2.0, (top + bottom) / 2.0))
                // 浮在上面的（单数层）不归它盖着的输入框
                .filter(|i| it.layer % 2 == 0 || !matches!(stops[*i].1, Hit::Composer | Hit::Field(0)))
                .filter(|i| !matches!(stops[*i].1, Hit::Said(m) if !matches!(said.get(&m), Some(Target::Toggle(_)))))
                // 菜单里的字先归菜单，它盖着的那些小按钮再小也不是
                .min_by(|a, b| {
                    let of = |i: usize| (it.layer % 2 == 0 || !in_menu[i], stops[i].0[2] * stops[i].0[3]);
                    of(*a).partial_cmp(&of(*b)).unwrap_or(std::cmp::Ordering::Equal)
                });
            if let Some(i) = owner {
                // 菜单盖着的字（单数层是浮在上面的）不算菜单的
                if it.layer % 2 == 0 && in_menu[i] {
                    continue;
                }
                words[i].push(((top / 12.0) as i32, left as i32, text));
                continue;
            }
            let group = self.group_of(left, (top + bottom) / 2.0);
            // 终端里一行按颜色画成几截：接成一行
            if group == TERM
                && let Some((last, at, TERM)) = texts.last_mut()
                && (at[1] - top).abs() < 2.0
                && let Some(bit) = bits.last_mut()
            {
                last.push_str(if left - at[0] - at[2] > 4.0 { " " } else { "" });
                last.push_str(&text);
                at[2] = right - at[0];
                bit.r = *at;
                bit.node.set_value(last.as_str());
                continue;
            }
            let mut node = Node::new(Role::Label);
            node.set_value(clean(&text));
            bits.push(Bit { id: id(("字", key), &mut seen), node, r, group, loose: false });
            texts.push((text, r, group));
        }
        // 灰条占着的地方没有字：念「正在读」
        for name in self.names.iter().filter(|n| n.word == crate::bones::READING && n.sheet >= sheet) {
            let mut node = Node::new(Role::Label);
            node.set_value(name.word.as_str());
            let group = self.group_of(name.r[0] + 1.0, name.r[1] + name.r[3] / 2.0);
            bits.push(Bit { id: id(("灰条", group), &mut seen), node, r: name.r, group, loose: false });
        }
        // 这一行左边写着什么（最上面那句是标题）
        let beside = |r: [f32; 4], group: usize| {
            let mid = r[1] + r[3] / 2.0;
            let near = texts.iter().filter(|t| t.2 == group && t.1[0] < r[0] && (t.1[1] + t.1[3] / 2.0 - mid).abs() < 20.0);
            near.min_by(|a, b| a.1[1].total_cmp(&b.1[1])).map(|t| clean(&t.0))
        };
        // 整行也能按的：那几个字算在那一行里，拿它最上面那句
        let around = |words: &[Vec<_>], i: usize, r: [f32; 4]| {
            let holds = |o: [f32; 4]| o[2] > r[2] * 2.0 && inside(o, r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
            let row = (0..i).rev().find(|&j| holds(stops[j].0))?;
            // 改动那几行前面写的是「改了」：说是哪个文件
            if let Hit::File(at) = stops[row].1 {
                return self.brain.changes.get(at).map(|c| self.brain.named(&c.path).to_string());
            }
            words[row].iter().min().map(|w: &(_, _, String)| clean(&w.2))
        };
        // ---- 能按的 ----
        let mut at = None;
        let (ring, field) = (self.ring_at(), self.focus_id().map(Hit::Field).or(self.writing().then_some(Hit::Composer)));
        // 菜单开着时走到的那项
        let lit = self.menu_at();
        let mut runs = Vec::new();
        for (i, &(r, hit)) in stops.iter().enumerate() {
            let key = id(hit, &mut seen);
            words[i].sort();
            let raw = words[i].iter().map(|w| w.2.as_str()).collect::<Vec<_>>().join("，");
            let written = clean(&raw);
            let group = match hit {
                Hit::Pick(_) | Hit::Shop(..) | Hit::ShopLogin(_) | Hit::Unsay(_) => MENU,
                Hit::Forget(_) | Hit::DropDir(_) | Hit::Machine(_) if self.in_menu(r) => MENU,
                Hit::Settings(_) if floor > 0 => TABS,
                _ => self.group_of(r[0] + 1.0, r[1] + r[3] / 2.0),
            };
            let known = self.names.iter().rev().filter(|n| !self.in_popup(r) && n.fits(r, sheet, in_menu[i]));
            let chosen = match hit {
                Hit::Usual(i) => Some(self.brain.usual == crate::MODES[i].0),
                Hit::Fallback(switch) => Some(switch == (self.brain.fallback == "switch")),
                Hit::News(mode) => Some(self.kept.borrow().news() == mode),
                Hit::Full(full) => Some(full == self.kept.borrow().full()),
                _ => known.clone().find_map(|n| n.picked),
            };
            // 一个里面还有一个（音色里的「试听」）：大小最接近的那个才是它
            let name = known.filter(|n| n.picked.is_none()).min_by_key(|n| (n.r[2] * n.r[3] - r[2] * r[3]).abs() as i32);
            let mut node = match hit {
                Hit::Composer | Hit::Field(_) => {
                    let f = match hit {
                        Hit::Field(i) => self.field_at(i),
                        _ => Some(&self.composer),
                    };
                    let secret = f.is_some_and(|f| f.secret);
                    let many = hit == Hit::Composer || f.is_some_and(|f| f.wide.is_some());
                    let mut n = Node::new(if secret { Role::PasswordInput } else if many { Role::MultilineTextInput } else { Role::TextInput });
                    let text = f.map_or(String::new(), |f| if secret { "•".repeat(f.text.chars().count()) } else { f.text.clone() });
                    let hint = if text.is_empty() { written } else { String::new() };
                    let at = f.map_or([0; 2], |f| f.ends());
                    write_out(&mut n, key, &text, at.map(|b| if secret { f.map_or(0, |f| f.text[..b].chars().count() * "•".len()) } else { b }), &mut runs);
                    n.set_value(text);
                    let to_aide = hit == Hit::Field(0) && many && self.at_aide() && !self.in_sheet();
                    n.set_label(Some(if to_aide { "给助手的话" } else { plain(hit) }.to_string()).filter(|s| !s.is_empty()).or_else(|| beside(r, group).filter(|_| hit != Hit::Field(crate::find::FIND))).unwrap_or_else(|| [&hint, f.map_or(&hint, |f| &f.hint)].into_iter().find(|h| !h.is_empty()).map_or("填字的格子".into(), String::clone)));
                    if !hint.is_empty() {
                        n.set_placeholder(hint);
                    }
                    n.add_action(Action::SetValue);
                    n
                }
                _ => {
                    let on = name.and_then(|n| n.on);
                    let tick = self.turned_on(hit).filter(|_| self.in_popup(r));
                    let mut n = Node::new(match hit {
                        _ if tick.is_some() => Role::MenuItemCheckBox,
                        Hit::Pick(_) | Hit::Shop(..) | Hit::ShopLogin(_) | Hit::Unsay(_) => Role::MenuItem,
                        Hit::Settings(_) if floor > 0 => Role::Tab,
                        _ if chosen.is_some() => Role::RadioButton,
                        Hit::Said(m) if matches!(said.get(&m), Some(Target::Link(_))) => Role::Link,
                        _ if on.is_some() => Role::Switch,
                        _ => Role::Button,
                    });
                    if let Some(on) = on.or(tick) {
                        n.set_toggled(if on { Toggled::True } else { Toggled::False });
                    }
                    let own = match hit {
                        Hit::Said(m) => said.get(&m).map_or(String::new(), |t| match t {
                            Target::Toggle(_) => written.clone(),
                            Target::Link(url) if url.starts_with(crate::kin::GOTO) => {
                                self.title_of(&url[crate::kin::GOTO.len()..]).map_or("打开会话".into(), |title| format!("打开会话「{title}」"))
                            }
                            Target::Link(url) => url.clone(),
                            Target::CopyCode(..) => "复制代码".into(),
                            Target::Picture(path) => format!("图 {}", path.rsplit(['/', '\\']).next().unwrap_or(path)),
                            Target::Media(path) => self.play_label(path),
                        }),
                        Hit::Lane(who) => self.panel.tree.s.agents.get(who).map_or(String::new(), |a| a.name.clone()),
                        _ => name.map(|n| n.word.clone()).filter(|w| !w.is_empty()).unwrap_or_else(|| if written.is_empty() { plain(hit).into() } else { written.clone() }),
                    };
                    // 只露出一条边的，字还没露出来
                    if own.is_empty() && on.is_none() {
                        continue;
                    }
                    let open = match hit {
                        Hit::Going(n) => self.strip.open(n),
                        Hit::Said(_) | Hit::Leaf(_) | Hit::Files(crate::files::Do::Fold) => raw.starts_with(['▸', '▾']).then(|| raw.starts_with('▾')),
                        _ => None,
                    };
                    if let Some(open) = open {
                        // macOS 上这个库不报展开没有，写成说明
                        if cfg!(target_os = "macos") {
                            n.set_description(if open { "展开着" } else { "收着" });
                        } else {
                            n.set_expanded(open);
                        }
                    }
                    // 一行里的开关、小图标：说清是哪一行的
                    let row = if on.is_some() || matches!(hit, Hit::Unqueue(_) | Hit::Recall) || (r[2] < 220.0 && matches!(group, 2 | 5) && self.page.is_some()) { beside(r, group).or_else(|| around(&words, i, r)) } else { None };
                    match row {
                        Some(row) if own.is_empty() => n.set_label(row),
                        Some(row) => {
                            n.set_label(own);
                            n.set_description(row);
                        }
                        None => n.set_label(own),
                    }
                    let picked = match hit {
                        Hit::Settings(tab) if floor > 0 => Some(tab == self.tab),
                        Hit::Row(i) => Some(self.opened().is_some() && self.opened() == self.brain.listed(i).map(|s| s.id.as_str())),
                        _ => None,
                    };
                    if let Some(picked) = picked {
                        n.set_selected(picked);
                    }
                    if let Some(on) = chosen {
                        n.set_toggled(if on { Toggled::True } else { Toggled::False });
                    }
                    n.add_action(Action::Click);
                    n
                }
            };
            node.add_action(Action::Focus);
            let here = match (lit, ring) {
                (Some(h), _) => h == hit,
                (_, Some((h, spot))) => h == hit && inside(r, spot.0, spot.1),
                _ => field == Some(hit),
            };
            if here {
                at = Some(key);
            }
            bits.push(Bit { id: key, node, r, group, loose: hit == Hit::Bottom });
        }
        // ---- 分组，从上往下、从左往右 ----
        bits.sort_by_key(|b| (((b.r[1] + b.r[3] / 2.0) / 10.0).round() as i32, b.r[0] as i32));
        let mut nodes = Vec::with_capacity(bits.len() + runs.len() + 24);
        nodes.append(&mut runs);
        let mut groups: [Vec<NodeId>; 9] = Default::default();
        let mut talks: Vec<(NodeId, Node, Vec<NodeId>)> = Vec::new();
        let (msgs, _) = self.brain.messages();
        let chatting = self.writing();
        for Bit { id: key, mut node, r, group, loose } in bits {
            node.set_bounds(rect(r));
            // 一句话一组：谁说的
            let of = self.chat.bubbles.iter().find(|(_, b)| chatting && !loose && group == 2 && r[1] < self.list_rect[1] + self.list_rect[3] && r[1] + r[3] / 2.0 >= b[1] - 2.0 && r[1] <= b[1] + b[3] + 8.0);
            if let Some((mi, b)) = of
                && let Some(m) = msgs.get(*mi)
            {
                let talk = id(("话", &m.id), &mut HashMap::new());
                if talks.last().is_none_or(|t| t.0 != talk) && !talks.iter().any(|t| t.0 == talk) {
                    let mut n = Node::new(Role::Group);
                    n.set_label(if m.user { "你说" } else { "EDITH 说" });
                    n.set_bounds(rect(*b));
                    talks.push((talk, n, Vec::new()));
                    groups[2].push(talk);
                }
                talks.iter_mut().find(|t| t.0 == talk).unwrap().2.push(key);
            } else {
                groups[group].push(key);
            }
            nodes.push((key, node));
        }
        for (key, mut n, kids) in talks {
            n.set_children(kids);
            nodes.push((key, n));
        }
        // ---- 上面、下面还有没露出来的 ----
        for (i, (place, back, word)) in ROLLS.into_iter().enumerate() {
            if !self.zones.iter().any(|z| z.place == place && if back { z.up } else { z.down }) {
                continue;
            }
            let group = match place {
                Place::Side => 1,
                Place::Chat => 2,
                Place::Page if self.in_sheet() => 5,
                Place::Page => 2,
                Place::Files | Place::File | Place::Agents => 4,
            };
            if floor > 0 && group != 5 {
                continue;
            }
            let mut n = Node::new(Role::Button);
            n.set_label(word);
            n.add_action(Action::Click);
            let key = NodeId(ROLL + i as u64);
            groups[group].insert(if back { 0 } else { groups[group].len() }, key);
            nodes.push((key, n));
        }
        // ---- 要主动念出来的 ----
        let working = self.brain.generating();
        let mut news = Node::new(Role::Label);
        news.set_live(Live::Polite);
        let (line, fine) = self.state_line();
        let news_text = if let Some(title) = self.asked() {
            title
        } else if let Some((t, _)) = &self.toast {
            t.clone()
        } else if let Some(a) = self.brain.asking() {
            format!("等你批准：{}", a.summary)
        } else if self.brain.questioned().is_some() {
            "它有问题问你".into()
        } else if !fine {
            clean(&line)
        } else if working {
            "正在回答".into()
        } else if *busy {
            "回答完了".into()
        } else {
            String::new()
        };
        *busy |= working;
        news.set_value(news_text);
        nodes.push((NEWS, news));

        let mut root = Node::new(Role::Window);
        root.set_label("EDITH");
        // Wayland 上说的是点，别处是像素
        let scale = Affine::scale(if cfg!(target_os = "linux") && !self.x11 { self.zoom } else { self.scale() } as f64);
        root.set_transform(Affine::translate((0.0, self.sunk as f64)) * scale);
        let (w, h) = self.logical();
        root.set_bounds(rect([0.0, 0.0, w, h]));
        let mut top = Vec::new();
        for (i, kids) in groups.into_iter().enumerate().filter(|g| !g.1.is_empty()) {
            let key = NodeId(3 + i as u64);
            let mut n = Node::new(match i {
                5 => Role::Dialog,
                MENU => Role::Menu,
                TABS => Role::TabList,
                _ => Role::Group,
            });
            n.set_label(match i {
                2 if self.page.is_some() => "这一页",
                5 if self.asking.is_some() => "要你确认",
                5 if self.page.as_ref().is_some_and(crate::pages::Page::is_small) => "弹窗",
                _ => GROUPS[i],
            });
            n.set_children(kids);
            nodes.push((key, n));
            top.push(key);
        }
        top.push(NEWS);
        root.set_children(top);
        nodes.push((ROOT, root));
        *focus = at;
        TreeUpdate { nodes, tree: Some(TreeInfo::new(ROOT)), tree_id: TreeId::ROOT, focus: at.unwrap_or(ROOT) }
    }

    /// 读屏软件要按、要停在哪、要填什么：先走过去；要点一下回 true
    pub fn act(&mut self, req: &ActionRequest) -> bool {
        if let Some((place, back, _)) = req.target_node.0.checked_sub(ROLL).and_then(|i| ROLLS.get(i as usize)) {
            if let Some(high) = self.zones.iter().find(|z| z.place == *place).map(|z| z.bottom - z.top) {
                self.roll(*place, *back, high * 0.8);
            }
            return false;
        }
        let mut seen = HashMap::new();
        let Some(i) = self.stops_now().iter().position(|s| id(s.1, &mut seen) == req.target_node) else { return false };
        self.go_to_stop(i);
        self.window.request_redraw();
        req.action == Action::Click || std::mem::take(&mut self.poke)
    }

    /// 点过去以后：把整格换成它给的
    pub fn act_text(&mut self, req: &ActionRequest) {
        if let (Action::SetValue, Some(ActionData::Value(text))) = (req.action, &req.data) {
            let end = self.field().text.len();
            self.field().select(0, end);
            self.field().insert(text);
            self.relayout_composer();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spells_out_a_field() {
        let made = |text: &str, ends| {
            let (mut n, mut runs) = (Node::new(Role::TextInput), Vec::new());
            write_out(&mut n, NodeId(7), text, ends, &mut runs);
            assert_eq!(n.children().len(), runs.len());
            let sel = *n.text_selection().unwrap();
            let at = [sel.anchor, sel.focus].map(|p| (runs.iter().position(|r| r.0 == p.node).unwrap(), p.character_index));
            (runs.iter().map(|r| r.1.value().unwrap().to_string()).collect::<Vec<_>>(), at)
        };
        assert_eq!(made("", [0, 0]), (vec!["".into()], [(0, 0), (0, 0)]));
        assert_eq!(made("你好a", [6, 6]), (vec!["你好a".into()], [(0, 2), (0, 2)]));
        assert_eq!(made("你好a", [7, 0]), (vec!["你好a".into()], [(0, 3), (0, 0)]));
        // 换行后面是下一行的开头
        assert_eq!(made("一\n二\n", [4, 8]), (vec!["一\n".into(), "二\n".into(), "".into()], [(1, 0), (2, 0)]));
    }

    /// 菜单盖着一行有名字的：念的是菜单里的那项
    #[test]
    fn a_menu_is_read_by_its_own_names() {
        let name = |sheet, top| Name { r: [0.0, 0.0, 200.0, 28.0], word: "跑命令".into(), on: None, picked: None, sheet, top };
        let item = [10.0, 2.0, 180.0, 30.0];
        let fits = |sheet, top, open, menu| name(sheet, top).fits(item, open, menu);
        assert_eq!([fits(0, false, 0, false), fits(0, false, 0, true), fits(0, true, 0, true)], [true, false, true]);
        assert_eq!([fits(0, false, 1, false), fits(1, false, 1, false), fits(1, true, 1, true)], [false, true, true]);
        // 又弹了一张：底下那张的不算
        assert_eq!([fits(1, false, 2, false), fits(2, false, 2, false)], [false, true]);
        assert!(!name(0, false).fits([300.0, 0.0, 180.0, 30.0], 0, false) && !name(0, false).fits([0.0, 0.0, 400.0, 200.0], 0, false));
    }

    #[test]
    fn names_and_numbers() {
        assert_eq!(clean("▸ run_shell · 完成"), "run_shell · 完成");
        assert_eq!(clean("中性灰，不偏色，✓"), "中性灰，不偏色");
        // 一样的东西画两处也不撞；下一帧还是原来的编号
        let mut seen = HashMap::new();
        let (a, b) = (id(Hit::Send, &mut seen), id(Hit::Send, &mut seen));
        assert!(a != b && a.0 >= FIRST && b.0 >= FIRST);
        assert!(a == id(Hit::Send, &mut HashMap::new()));
    }
}
