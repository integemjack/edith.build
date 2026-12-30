//! 别的机器：左下角那行写着现在在哪台，点开的菜单里换一台、移除、加一台（同 Friday）。「添加远程机器」的弹窗也在这里。
//! 地址照 ssh 的写法：user@host、user@host:端口、~/.ssh/config 里的名字；显示名和指定的私钥跟着记在配置目录的 machines.json。
//! 起 ssh 的地方多、又都在别的线程里，手上只有地址：端口和私钥在这里补（`Machine::to`）。

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::ask::Exit;
use crate::brain::Pref;
use crate::composer::Composer;
use crate::far::{HELLO, Shell};
use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::icon::Icon;
use crate::pages::{Kind, Page};
use crate::places::{self, Place};
use crate::text::Src;
use crate::{Choice, HEAD, Hit, State, UserEvent, install, look, login, wrap};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub host: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 指定的私钥文件（空的用 ssh 平常会用的）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// 那台的登录 shell
    #[serde(default, skip_serializing_if = "Shell::plain")]
    pub shell: Shell,
}

/// 问出来的登录 shell：还没记进单子的那台也要知道
static SHELLS: RwLock<Vec<(String, Shell)>> = RwLock::new(Vec::new());

/// 记在哪个文件、有哪几台
static KNOWN: RwLock<(PathBuf, Vec<Machine>)> = RwLock::new((PathBuf::new(), Vec::new()));

/// 地址里写着的端口；IPv6 的端口要写成 [地址]:端口
fn port_of(address: &str) -> (String, Option<&str>) {
    match address.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && (!host.contains(':') || host.ends_with(']')) => (host.replace(['[', ']'], ""), Some(port)),
        _ => (address.replace(['[', ']'], ""), None),
    }
}

impl Machine {
    /// 菜单里、标题上叫什么
    pub fn title(&self) -> &str {
        if self.name.is_empty() { &self.host } else { &self.name }
    }

    /// 给 ssh 的：端口、私钥、是哪台（-- 之后的不会被当成选项）
    pub fn to(&self) -> Vec<String> {
        let (host, port) = port_of(&self.host);
        let mut args: Vec<String> = port.iter().flat_map(|p| ["-p".to_string(), p.to_string()]).collect();
        if !self.key.is_empty() {
            args.extend(["-i".into(), at_home(&self.key).to_string_lossy().into_owned(), "-o".into(), "IdentitiesOnly=yes".into()]);
        }
        args.extend(["--".into(), host]);
        args
    }
}

/// ~/ 开头的在家目录里
fn at_home(path: &str) -> PathBuf {
    path.strip_prefix("~/").and_then(|rest| Some(std::env::home_dir()?.join(rest))).unwrap_or_else(|| path.into())
}

/// 刚打开：读记着的。以前的版本没有单独记，从打开过的目录里认
pub fn load(dir: &Path, recent: &[Place]) {
    let file = dir.join("machines.json");
    let all = places::read(&file).unwrap_or_else(|| {
        let mut all: Vec<Machine> = Vec::new();
        for host in recent.iter().filter_map(|p| p.host.as_ref()) {
            if !all.iter().any(|m| m.host == *host) {
                all.push(Machine { host: host.clone(), ..Machine::default() });
            }
        }
        all
    });
    *KNOWN.write().unwrap() = (file, all);
}

pub fn all() -> Vec<Machine> {
    KNOWN.read().unwrap().1.clone()
}

/// 这个地址是哪台；没记着的就照地址本身
pub fn find(host: &str) -> Machine {
    all().into_iter().find(|m| m.host == host).unwrap_or_else(|| Machine { host: host.into(), ..Machine::default() })
}

/// 那台的登录 shell 是哪种
pub fn shell(host: &str) -> Shell {
    let asked = SHELLS.read().unwrap().iter().find(|s| s.0 == host).map(|s| s.1);
    asked.unwrap_or_else(|| find(host).shell)
}

/// 问出来了是哪种
pub fn speaks(host: &str, shell: Shell) {
    {
        let mut asked = SHELLS.write().unwrap();
        asked.retain(|s| s.0 != host);
        asked.push((host.into(), shell));
    }
    if all().iter().any(|m| m.host == host && m.shell != shell) {
        change(|all| all.iter_mut().filter(|m| m.host == host).for_each(|m| m.shell = shell));
    }
}

pub fn title(host: &str) -> String {
    find(host).title().to_string()
}

/// 改之前先读一遍：另开着的程序可能也记过
fn change(f: impl FnOnce(&mut Vec<Machine>)) {
    let mut known = KNOWN.write().unwrap();
    let (file, all) = &mut *known;
    if let Some(now) = places::read(file) {
        *all = now;
    }
    f(all);
    if !file.as_os_str().is_empty() {
        places::write(file, all);
    }
}

/// 加一台；已经有的换成新填的
pub fn keep(mut new: Machine) {
    new.shell = shell(&new.host);
    change(|all| match all.iter_mut().find(|m| m.host == new.host) {
        Some(old) => *old = new,
        None => all.push(new),
    });
}

/// Friday 里加过、这里没记着的（它的 Remotes/remotes.json；data 是它的数据目录）。它只有 ssh 的能照搬
pub fn theirs(data: &Path) -> Vec<Machine> {
    let had = all();
    let found: serde_json::Value = places::read(&data.join("Remotes/remotes.json")).unwrap_or_default();
    let text = |v: &serde_json::Value, key: &str| v[key].as_str().unwrap_or("").trim().to_string();
    let one = |v: &serde_json::Value| {
        let host = text(v, "target").strip_prefix("ssh:")?.trim_start_matches('/').to_string();
        let name = text(v, "name");
        Some(Machine { name: if name == host { String::new() } else { name }, key: text(v, "identityFile"), host, ..Machine::default() })
    };
    let all = found["remotes"].as_array().into_iter().flatten().filter_map(one);
    all.filter(|m| !m.host.is_empty() && !had.iter().any(|h| h.host == m.host)).collect()
}

/// 记着的都是连上过的
pub fn known(host: &str) -> bool {
    all().iter().any(|m| m.host == host)
}

/// 连上了一台没记着的（命令行里写的）：也列上
pub fn met(host: &str) {
    if !known(host) {
        keep(Machine { host: host.into(), ..Machine::default() });
    }
}

fn forget(host: &str) {
    change(|all| all.retain(|m| m.host != host));
}

// ---------------- 左下角那行 ----------------

/// 菜单里不是机器的那几项
pub const ADD: &str = "+";
const CARRY: &str = "+配置";
pub const AWAY: &str = "-";

/// 菜单里点了的，剩下的要窗口那头接着做（main.rs）
#[derive(Debug, PartialEq)]
pub enum After {
    Nothing,
    /// 去选附件
    Files,
    /// 去选本机的目录
    Browse,
    /// 选一个目录，另外加给这段会话（here.rs）
    Add(String),
    /// 去这里；没有的是哪也不在了
    Go(Option<Place>),
    /// 看看配置还缺什么
    Carry,
}

#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Do {
    /// 打开「添加远程机器」
    Add,
    /// 怎么登录
    By(Way),
    /// 选私钥文件
    Key,
    Save,
    /// 不要第几台了
    Drop(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Way {
    #[default]
    Key,
    File,
    Password,
}

/// 正在加的那台
#[derive(Default)]
pub struct Adding {
    way: Way,
    /// ~/.ssh/config 里写着、还没加的
    hosts: Vec<String>,
    /// 正在连的是哪个
    busy: Option<String>,
}

impl State {
    /// 现在在哪台（本机是空的）
    pub fn host(&self) -> &str {
        self.place.as_ref().and_then(|p| p.host.as_deref()).unwrap_or("")
    }

    /// 上次在那台上开着哪
    pub fn last_on(&self, host: &str) -> Option<Place> {
        self.places.recent.iter().find(|p| p.host.as_deref().unwrap_or("") == host).cloned()
    }

    /// 菜单里：本机、各台、加一台；在远程上还有带配置、断开
    pub fn machine_choices(&self) -> (Vec<Choice>, usize) {
        let here = self.host();
        // 为什么没连着写在窗口中间，这里只说一声
        let cut = self.place.is_some() && !self.brain.has_conn() && !self.linked() && self.setup.is_none();
        let fleet = self.fleet.borrow();
        let about = |host: &str| match () {
            _ if host == here && cut => "没连着".into(),
            _ if host == here => self.state_line().0,
            _ if !fleet.lost(host).is_empty() => fleet.lost(host).into(),
            _ => self.last_on(host).map_or(String::new(), |p| p.brief(34)),
        };
        let rule = || (HEAD.to_string(), String::new(), String::new());
        let mut list = vec![(String::new(), "本机".to_string(), about(""))];
        let known = all();
        if !known.is_empty() {
            list.push(rule());
        }
        list.extend(known.iter().map(|m| (m.host.clone(), m.title().to_string(), about(&m.host))));
        let now = list.iter().position(|c| c.0 == here).unwrap_or(0);
        list.extend([rule(), (ADD.into(), "添加远程机器".into(), String::new())]);
        if !here.is_empty() {
            list.push(rule());
            if self.brain.manage && self.brain.connected() {
                list.push((CARRY.into(), "把这台电脑的配置带过去".into(), String::new()));
            }
            list.push((AWAY.into(), "断开".into(), String::new()));
        }
        (list, now)
    }

    pub fn machine_icon(value: &str) -> Icon {
        match value {
            "" => Icon::Computer,
            ADD => Icon::Plus,
            CARRY => Icon::Leave,
            AWAY => Icon::Power,
            _ => Icon::Server,
        }
    }

    /// 选了菜单里的：换到那台上次开着的目录；没去过的从家目录开始
    pub fn choose_machine(&mut self, value: &str) -> After {
        match value {
            ADD => self.add_machine(),
            CARRY => return After::Carry,
            AWAY if self.parts(Exit::Off) => {}
            AWAY => {
                self.fleet.borrow_mut().leave(self.host());
                return After::Go(self.last_on(""));
            }
            host if host == self.host() && self.place.is_some() => return if self.brain.has_conn() { After::Nothing } else { After::Go(self.place.clone()) },
            host => {
                return match self.last_on(host) {
                    None if host.is_empty() => After::Browse,
                    None => After::Go(Some(Place { host: Some(host.into()), dir: "~".into() })),
                    place => After::Go(place),
                };
            }
        }
        After::Nothing
    }

    /// 选了换目录菜单里的
    pub fn choose_dir(&mut self, value: &str) -> After {
        let host = self.place.as_ref().and_then(|p| p.host.clone());
        if value == ADD {
            let Some(host) = host else { return After::Browse };
            let dir = self.place.as_ref().map_or("~".into(), |p| p.dir.clone());
            self.open_folders(&host, &dir);
            return After::Nothing;
        }
        let place = Place { host, dir: value.into() };
        if self.place.as_ref() == Some(&place) && self.brain.has_conn() { After::Nothing } else { After::Go(Some(place)) }
    }

    /// 从列表里去掉（那台上的 EDITH 和会话都还在）；正看着的断开
    pub fn drop_machine(&mut self, i: usize) -> After {
        let Some(m) = all().into_iter().nth(i) else { return After::Nothing };
        if self.host() == m.host && self.parts(Exit::Drop(m.host.clone())) { After::Nothing } else { self.drop_host(&m.host) }
    }

    pub fn drop_host(&mut self, host: &str) -> After {
        forget(host);
        self.places.forget_host(host);
        if self.host() == host { After::Go(self.last_on("")) } else { After::Nothing }
    }

    /// 侧边栏最下面：在哪台、连得怎么样；点了出菜单
    pub fn draw_machine(&mut self, h: f32, quads: &mut Vec<Quad>) {
        let wide = self.side();
        let clip = [0.0, 0.0, wide, h];
        let wash = self.wash();
        let (line, fine) = self.state_line();
        let host = self.host().to_string();
        let r = [8.0, h - 32.0, wide - 52.0, 28.0];
        if self.over(r) || self.menu.as_ref().is_some_and(|m| m.pref == Pref::Machine) {
            quads.push(Quad::fill(r, 0, 6.0, clip));
            quads.last_mut().unwrap().color = wash(look::FILL2);
        }
        self.text.push(Src::Icon(Self::machine_icon(&host), 16), r[0] + 8.0, r[1] + 6.0, clip, look::SOFT);
        // 远程的带个点：绿的连着；没连好的都带，橙的
        if self.place.is_some() && !(fine && host.is_empty()) {
            let (x, y) = (r[0] + 19.0, r[1] + 17.0);
            quads.push(Quad::new(x - 1.5, y - 1.5, 10.0, 10.0, rgba(look::SIDE, 1.0), 5.0, clip));
            quads.push(Quad::new(x, y, 7.0, 7.0, rgba(if fine { look::GREEN } else { look::AMBER }, 1.0), 3.5, clip));
        }
        let name = if host.is_empty() { "本机".into() } else { title(&host) };
        let (x, right) = (r[0] + 34.0, r[0] + r[2] - 22.0);
        let named = self.words(&name, 12.5, false, x, r[1] + 6.0, right - x, clip, look::INK);
        if !fine && self.brain.has_conn() && right - x - named > 40.0 {
            self.words(&line, 11.5, false, x + named + 8.0, r[1] + 6.5, right - x - named - 8.0, clip, look::AMBER);
        }
        self.text.push(Src::Icon(Icon::Updown, 13), right + 3.0, r[1] + 7.5, clip, look::DIM);
        self.name(&format!("在哪台机器：{name}"), r, None);
        self.hint(&line, r, clip);
        self.hits.push((r, Hit::Menu(Pref::Machine)));
    }

    // ---------------- 添加远程机器 ----------------

    pub fn add_machine(&mut self) {
        self.brain.page_error.clear();
        let known = all();
        let hosts = places::ssh_hosts().into_iter().filter(|h| !known.iter().any(|m| m.host == *h)).collect();
        let mut p = Page::new(Kind::Machine(Adding { hosts, ..Adding::default() }));
        p.fields = (0..4).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        p.fields[3].secret = true;
        self.sheet(p);
    }

    fn adding(&mut self) -> Option<(&mut Adding, &mut Vec<Composer>, &mut usize)> {
        match self.page.as_mut() {
            Some(Page { kind: Kind::Machine(a), fields, focus, .. }) if a.busy.is_none() => Some((a, fields, focus)),
            _ => None,
        }
    }

    pub fn press_machine(&mut self, what: Do) {
        match what {
            Do::Add => self.add_machine(),
            Do::By(way) => {
                if let Some((a, _, focus)) = self.adding() {
                    (a.way, *focus) = (way, [0, 2, 3][way as usize]);
                    self.brain.page_error.clear();
                }
            }
            Do::Save => self.try_machine(),
            Do::Key | Do::Drop(_) => {} // 要窗口那头做（main.rs）、菜单里的（menus.rs）
        }
    }

    /// 点了 ~/.ssh/config 里的一台
    pub fn fill_host(&mut self, i: usize) {
        if let Some((a, fields, focus)) = self.adding()
            && let Some(host) = a.hosts.get(i)
        {
            fields[0].set(host);
            *focus = 0;
        }
    }

    /// 选好了私钥文件；不是在加机器的回 false
    pub fn picked_key(&mut self, file: &str) -> bool {
        let Some((_, fields, _)) = self.adding() else { return false };
        fields[2].set(file);
        true
    }

    /// 先登录一次看看，进得去才记下来
    fn try_machine(&mut self) {
        let Some((a, fields, _)) = self.adding() else { return };
        let at = |i: usize| fields[i].text.trim().to_string();
        let way = a.way;
        let m = Machine { host: address(&at(0)), name: at(1), key: if way == Way::File { at(2) } else { String::new() }, ..Machine::default() };
        let wrong = if m.host.is_empty() {
            "先写地址"
        } else if m.host.starts_with('-') || m.host.contains(char::is_whitespace) {
            "地址写成 user@host 或 user@host:端口"
        } else if way == Way::File && !at_home(&m.key).is_file() {
            "没有这个私钥文件"
        } else if way == Way::Password && fields[3].text.is_empty() {
            "填那台的登录密码"
        } else {
            ""
        };
        if !wrong.is_empty() {
            self.brain.page_error = wrong.into();
            return;
        }
        let password = (way == Way::Password).then(|| fields[3].take());
        a.busy = Some(m.host.clone());
        self.brain.page_error.clear();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let done = match password {
                Some(password) => login::put_key(&m, &password, &std::env::home_dir().unwrap_or_default()),
                None => install::there(&m, &HELLO, None, None).map(|_| ()),
            };
            let _ = proxy.send_event(UserEvent::Added(m, done));
        });
    }

    /// 试过了：进得去的记下来，接着去哪；弹窗关了的就算了
    pub fn added(&mut self, m: Machine, done: Result<(), String>) -> Option<Place> {
        let Some(Page { kind: Kind::Machine(a), focus, .. }) = self.page.as_mut() else { return None };
        if a.busy.as_ref() != Some(&m.host) {
            return None;
        }
        a.busy = None;
        if let Err(e) = done {
            let locked = a.way == Way::Key && e.contains(install::DENIED);
            if locked {
                (a.way, *focus) = (Way::Password, 3);
            }
            self.brain.page_error = if locked { format!("{e}。填密码登录一次，以后就不用了") } else { e };
            return None;
        }
        let host = m.host.clone();
        keep(m);
        self.close_page();
        // 在选带到哪里：接着选那台上的目录
        if self.give_note().is_some() {
            self.open_folders(&host, "~");
            return None;
        }
        Some(self.last_on(&host).unwrap_or(Place { host: Some(host), dir: "~".into() }))
    }

    pub fn draw_adding(&mut self, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let Some(Kind::Machine(a)) = self.page.as_ref().map(|p| &p.kind) else { return };
        let (way, hosts, busy) = (a.way, a.hosts.clone(), a.busy.clone());
        const INNER: f32 = 440.0;
        let note = wrap("经 SSH 连：写 user@host 或 user@host:端口。那台还没有 EDITH 的，连上时自动装。", 12.5, INNER);
        let about = wrap(
            match way {
                Way::Key => "用 ssh-agent 或 ~/.ssh 里的默认密钥，要已经能免密登录这台机器。",
                Way::File => "有口令的私钥要先用 ssh-add 加进 ssh-agent。",
                Way::Password => "密码只用这一次、不存：登录后把这台电脑的公钥放过去（没有就生成一把），以后用密钥登录。",
            },
            12.0,
            INNER,
        );
        let (said, color) = match &busy {
            Some(host) => (format!("正在连 {host}…"), look::DIM),
            None => (self.brain.page_error.clone(), look::AMBER),
        };
        let said = if said.is_empty() { Vec::new() } else { wrap(&said, 12.5, INNER) };
        let chips = if hosts.is_empty() { 0.0 } else { 36.0 };
        let more = if way == Way::Key { 0.0 } else { 44.0 };
        let below = if said.is_empty() { 0.0 } else { said.len() as f32 * 18.0 + 8.0 };
        let high = 248.0 + note.len() as f32 * 18.0 + chips + more + about.len() as f32 * 17.0 + below;
        let [x, mut y] = self.small_box(w, h, [INNER + 40.0, high], "添加远程机器", quads);
        for l in &note {
            self.words(l, 12.5, false, x, y, INNER, NO_CLIP, look::DIM);
            y += 18.0;
        }
        y += 8.0;
        self.draw_field(0, [x, y, INNER, 36.0], "地址，如 root@192.0.2.10", NO_CLIP, quads);
        y += 44.0;
        // ~/.ssh/config 里的：点一下就填上，放不下的不列
        let mut hx = x;
        for (i, host) in hosts.iter().enumerate() {
            if hx + self.button_w(host, Hit::Host(i), look::FILL2) > x + INNER {
                break;
            }
            hx += self.button(hx, y, host, look::FILL2, look::SOFT, Hit::Host(i), quads)[2] + 6.0;
        }
        y += chips;
        self.draw_field(1, [x, y, INNER, 36.0], "显示名（可选，如「公司的服务器」）", NO_CLIP, quads);
        y += 46.0;
        let by = |w| Hit::Machine(Do::By(w));
        self.segments(x, y, &[(by(Way::Key), "密钥"), (by(Way::File), "指定私钥文件"), (by(Way::Password), "密码")], by(way), quads);
        y += 38.0;
        match way {
            Way::Key => {}
            Way::File => {
                self.draw_field(2, [x, y, INNER - 36.0, 36.0], "私钥文件，如 ~/.ssh/id_ed25519", NO_CLIP, quads);
                self.button(x + INNER - 28.0, y + 4.0, "选一个", look::FILL2, look::SOFT, Hit::Machine(Do::Key), quads);
            }
            Way::Password => self.draw_field(3, [x, y, INNER, 36.0], "这台机器的登录密码", NO_CLIP, quads),
        }
        y += more;
        for l in &about {
            self.words(l, 12.0, false, x, y, INNER, NO_CLIP, look::DIM);
            y += 17.0;
        }
        y += if said.is_empty() { 0.0 } else { 8.0 };
        for l in &said {
            self.words(l, 12.5, false, x, y, INNER, NO_CLIP, color);
            y += 18.0;
        }
        let go = if busy.is_some() { look::FILL2 } else { look::TINT };
        self.buttons(x + INNER, y + 16.0, &[("取消", look::FILL2, Hit::ClosePicker), ("添加并连接", go, Hit::Machine(Do::Save))], NO_CLIP, quads);
    }

    /// 居中的小弹窗：底、标题；返回里面从哪开始
    pub fn small_box(&mut self, w: f32, h: f32, [pw, ph]: [f32; 2], title: &str, quads: &mut Vec<Quad>) -> [f32; 2] {
        let (x, y) = (((w - pw) / 2.0).round(), ((h - ph) / 2.0).max(8.0).round());
        self.cover(w, h, [x, y, pw, ph], quads);
        quads.push(Quad::fill([x, y, pw, ph], if self.dark { look::FILL1 } else { look::BG }, 16.0, NO_CLIP));
        self.words(title, 16.0, true, x + 20.0, y + 18.0, pw - 40.0, NO_CLIP, look::INK);
        [x + 20.0, y + 48.0]
    }
}

/// 从终端里拷来的「ssh user@host -p 22」也认
fn address(typed: &str) -> String {
    let words: Vec<&str> = typed.split_whitespace().skip_while(|w| *w == "ssh").collect();
    match words[..] {
        [host, "-p", port] | ["-p", port, host] => format!("{host}:{port}"),
        _ => words.join(" "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dials_with_the_port_and_key() {
        let to = |host: &str, key: &str| Machine { host: host.into(), name: String::new(), key: key.into(), ..Machine::default() }.to().join(" ");
        assert_eq!(to("me@box", ""), "-- me@box");
        assert_eq!(to("me@box:2222", ""), "-p 2222 -- me@box");
        assert_eq!((to("me@[::1]:22", "").as_str(), to("me@::1", "").as_str()), ("-p 22 -- me@::1", "-- me@::1"));
        assert_eq!(to("box:x", "/k"), "-i /k -o IdentitiesOnly=yes -- box:x");
        assert_eq!((address("ssh me@box -p 22").as_str(), address(" -p 22 me@box").as_str(), address("me@box").as_str(), address("a b").as_str()), ("me@box:22", "me@box:22", "me@box", "a b"));
    }

    #[test]
    fn remembers_machines() {
        let dir = std::env::temp_dir().join(format!("edith-machines-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let at = |host: Option<&str>| Place { host: host.map(str::to_string), dir: "~".into() };
        // 以前的版本只记了打开过的目录
        load(&dir, &[at(Some("m177-a")), at(None), at(Some("m177-b")), at(Some("m177-a"))]);
        let hosts = || all().iter().map(|m| m.host.clone()).collect::<Vec<_>>();
        assert_eq!(hosts(), ["m177-a", "m177-b"]);
        keep(Machine { host: "m177-b".into(), name: "公司".into(), key: "~/k".into(), ..Machine::default() });
        assert_eq!((title("m177-b").as_str(), title("m177-a").as_str(), title("没记着的").as_str()), ("公司", "m177-a", "没记着的"));
        // 另一个程序也记了一台
        std::fs::write(dir.join("machines.json"), r#"[{"host":"m177-b","name":"公司"},{"host":"m177-c"}]"#).unwrap();
        met("m177-d");
        forget("m177-b");
        assert_eq!(hosts(), ["m177-c", "m177-d"]);
        load(&dir, &[at(Some("m177-a"))]);
        assert_eq!(hosts(), ["m177-c", "m177-d"], "单子有了就不再从目录里认");
        // Friday 里加过的：只要 ssh 的、没有的
        std::fs::create_dir_all(dir.join("Remotes")).unwrap();
        let one = |target: &str, name: &str, key: &str| serde_json::json!({ "id": "x", "target": target, "name": name, "identityFile": key });
        let all = [one("ssh:me@m177-e:2222", "家里", "~/k"), one("ssh:m177-c", "", ""), one("wss://m177-f", "旧的", ""), one("ssh://m177-g", "m177-g", "")];
        std::fs::write(dir.join("Remotes/remotes.json"), serde_json::json!({ "current": "", "remotes": all }).to_string()).unwrap();
        let found: Vec<_> = theirs(&dir).into_iter().map(|m| (m.host, m.name, m.key)).collect();
        assert_eq!(found, [("me@m177-e:2222".into(), "家里".into(), "~/k".into()), ("m177-g".into(), String::new(), String::new())] as [(String, String, String); 2]);
        assert!(theirs(Path::new("/没有")).is_empty());
        load(Path::new(""), &[]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
