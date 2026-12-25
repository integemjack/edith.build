//! 设置 › 扩展 › 工具 里的 MCP 服务，同 Friday 的：一行一个（怎么样了、几个工具、开关），点开是它的详情——
//! 连不连得上、缺哪个密钥、带来的每个工具（逐个开关）、信不信任它，改和删也在里面。

use crate::brain::Server;
use crate::composer::{Composer, Go};
use crate::gfx::{NO_CLIP, Quad};
use crate::pages::{Kind, Page};
use crate::settings::{PART, ROW};
use crate::{Hit, State, look, wrap};

/// 大脑说这个服务要登录（mcp.rs 的 NEEDS_SIGN_IN）
const SIGN_IN: &str = "要登录";
/// 说明、连不上的原因，一行多高
const LINE: f32 = 18.0;

/// 现在怎么样
enum Now {
    Off,
    Busy(&'static str),
    /// 连不上（要不要登录、原因）
    Failed(bool, String),
    /// 还没连过，不知道有哪些工具
    Unknown,
    Ready,
}

/// 头一行和最后几行（服务自己说的，要紧的在最后）
fn ends(text: &str, last: usize) -> Vec<&str> {
    let mut lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.len() > last + 1 {
        lines.drain(1..lines.len() - last);
    }
    lines
}

/// 配置里用了哪几个密钥（`${secret:名字}`）
fn wants(config: &str) -> Vec<&str> {
    let mut all: Vec<&str> = config.split("${secret:").skip(1).filter_map(|rest| rest.split_once('}')).map(|(name, _)| name).filter(|name| name.chars().all(|c| c.is_alphanumeric() || c == '_')).collect();
    all.sort_unstable();
    all.dedup();
    all
}

impl State {
    fn server_now(&self, s: &Server) -> Now {
        match self.brain.checked.get(&s.name) {
            _ if s.off => Now::Off,
            Some(None) if self.brain.signing.as_ref().is_some_and(|(name, _)| *name == s.name) => Now::Busy("在浏览器里登录…"),
            Some(None) => Now::Busy("正在连…"),
            Some(Some(Err(e))) => Now::Failed(e == SIGN_IN || e.starts_with("没登录成") || e.starts_with("等了五分钟"), e.clone()),
            _ if s.tools.is_none() => Now::Unknown,
            _ => Now::Ready,
        }
    }

    /// 它带来的工具：在 brain.tools 里排第几、关着没有
    fn server_tools(&self, name: &str) -> Vec<(usize, bool)> {
        self.brain.tools.iter().enumerate().filter(|(_, t)| t.server == name).map(|(i, t)| (i, t.off)).collect()
    }

    fn server_count(&self, name: &str) -> String {
        let all = self.server_tools(name);
        match all.iter().filter(|t| !t.1).count() {
            on if on == all.len() => format!("{on} 个工具"),
            on => format!("开着 {on} / {} 个工具", all.len()),
        }
    }

    /// 密钥库里没有的
    fn missing(&self, s: &Server) -> Vec<String> {
        let Some(have) = &self.brain.secrets else { return Vec::new() };
        wants(&s.config).into_iter().filter(|name| !have.iter().any(|k| k.name == *name)).map(str::to_string).collect()
    }

    /// 点开的是哪个；第几个（刚加上、还没列出来的没有）
    fn open_server_at(&self) -> Option<(String, Option<usize>)> {
        let Some(Kind::Server(name)) = self.page.as_ref().map(|p| &p.kind) else { return None };
        Some((name.clone(), self.brain.servers.iter().position(|s| s.name == *name)))
    }

    pub fn open_server(&mut self, name: &str) {
        self.brain.page_error.clear();
        self.brain.look_secrets();
        self.sheet(Page::new(Kind::Server(name.into())));
    }

    /// 点开的那个没了（删了、在别处改了名）：回列表
    pub fn follow_server(&mut self) {
        if let Some((name, None)) = self.open_server_at()
            && !self.brain.waiting
            && !self.brain.checked.contains_key(&name)
        {
            self.back_to_list();
        }
    }

    /// 在密钥那张表填好了、不填了：是给哪个服务填的就回哪个
    pub fn back_to_server(&mut self, secret: &str) -> bool {
        let of = self.brain.servers.iter().find(|s| wants(&s.config).contains(&secret)).map(|s| s.name.clone());
        of.map(|name| self.open_server(&name)).is_some()
    }

    /// 加一个、改一个
    fn edit_server(&mut self, old: Option<(String, String)>) {
        self.brain.page_error.clear();
        let mut p = Page::new(Kind::Tools { form: Some(old.as_ref().map_or(String::new(), |o| o.0.clone())) });
        p.fields = (0..2).map(|_| Composer::new(&mut self.text.fs, 14.0)).collect();
        p.fields[0].wide = Some(560.0);
        if let Some((name, config)) = old {
            p.fields[0].set(&config);
            p.fields[0].go(Go::Start, false);
            p.fields[1].set(&name);
        }
        self.sheet(p);
    }

    pub fn press_servers(&mut self, hit: Hit) -> bool {
        let nth = |st: &State, i: usize| st.brain.servers.get(i).cloned();
        match hit {
            Hit::AddServer => self.edit_server(None),
            Hit::Server(i) | Hit::EditServer(i) | Hit::CheckServer(i) | Hit::SignIn(i) | Hit::SwitchServer(i) | Hit::TrustServer(i) | Hit::RemoveServer(i) => {
                let Some(s) = nth(self, i) else { return true };
                match hit {
                    Hit::Server(_) => {
                        self.open_server(&s.name);
                        // 还没连过的这就连：点开就是要看它有哪些工具
                        if matches!(self.server_now(&s), Now::Unknown) {
                            self.brain.check_server(&s.name);
                        }
                    }
                    Hit::EditServer(_) => self.edit_server(Some((s.name, s.config))),
                    Hit::CheckServer(_) => self.brain.check_server(&s.name),
                    Hit::SignIn(_) => self.brain.sign_in(&s.name),
                    Hit::SwitchServer(_) => self.brain.switch_server(&s.name, s.off),
                    Hit::TrustServer(_) => self.brain.trust_server(&s.name, !s.trusted),
                    _ => self.brain.remove_server(&s.name),
                }
            }
            Hit::AllTools(on) => {
                let Some((name, _)) = self.open_server_at() else { return true };
                let names: Vec<String> = self.server_tools(&name).into_iter().filter(|t| t.1 == on).map(|t| self.brain.tools[t.0].name.clone()).collect();
                self.brain.switch_tools(names, on);
            }
            Hit::ServerSecret(k) => {
                let name = self.open_server_at().and_then(|(_, i)| nth(self, i?)).and_then(|s| self.missing(&s).into_iter().nth(k));
                if let Some(name) = name {
                    self.edit_secret(name);
                }
            }
            Hit::CopyWhy => {
                let why = self.open_server_at().and_then(|(name, _)| self.brain.checked.get(&name)?.as_ref()?.as_ref().err().cloned());
                if let Some(why) = why {
                    self.copy(why);
                }
            }
            _ => return false,
        }
        true
    }

    // ---------------- 画 ----------------

    pub fn servers_height(&self) -> f32 {
        PART + if self.brain.servers.is_empty() { 34.0 } else { self.brain.servers.len() as f32 * ROW }
    }

    pub fn draw_servers(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        let servers = self.brain.servers.clone();
        self.words("MCP 服务", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        self.buttons(x + w, y + 8.0, &[("加一个", look::TINT, Hit::AddServer)], clip, quads);
        y += PART;
        if servers.is_empty() {
            self.words("还没有。给智能体带来外面的工具：GitHub、数据库、浏览器……写法和 Claude Desktop、Cursor 通用", 12.5, false, x, y, w, clip, look::FAINT);
        }
        self.card([x, y, w, servers.len() as f32 * ROW], ROW, clip, quads);
        for (i, s) in servers.iter().enumerate() {
            let ry = y + i as f32 * ROW;
            if ry + ROW <= clip[1] || ry >= clip[3] {
                continue;
            }
            let (dot, say, sign) = match self.server_now(s) {
                Now::Off => (look::FAINT, s.what.clone(), false),
                Now::Busy(say) => (look::AMBER, say.into(), false),
                Now::Failed(true, _) => (look::AMBER, SIGN_IN.into(), true),
                Now::Failed(_, e) => (look::RED, format!("连不上：{}", ends(&e, 1).join("　")), false),
                Now::Unknown => (look::FAINT, format!("还没连过 · {}", s.what), false),
                Now::Ready => (look::GREEN, format!("{}{}", self.server_count(&s.name), if s.trusted { " · 已信任" } else { "" }), false),
            };
            let tag = if s.project { "这个项目的".into() } else if s.plugin.is_empty() { String::new() } else { format!("插件 {}", s.plugin) };
            let mut all: Vec<(&str, u32, Hit)> = Vec::new();
            if sign {
                all.push(("登录", look::TINT, Hit::SignIn(i)));
            }
            all.push((if s.off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchServer(i)));
            self.hit_in([x + 4.0, ry + 3.0, w - 8.0, ROW - 6.0], clip, Hit::Server(i));
            self.draw_row(x + 16.0, ry, w - 16.0, &s.name, (&tag, look::DIM), (&say, if dot == look::RED { dot } else { look::FAINT }), s.off, sign, &all, clip, quads);
            quads.push(Quad::fill([x + 14.0, ry + 11.0, 7.0, 7.0], dot, 3.5, clip));
        }
    }

    /// 点开的那个
    pub fn draw_server(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some((name, at)) = self.open_server_at() else { return };
        let Some((i, s)) = at.map(|i| (i, self.brain.servers[i].clone())) else {
            self.draw_head(area, 640.0, &name, "正在连…", quads);
            return;
        };
        let (x, w, top) = self.draw_head(area, 640.0, &name, &s.what, quads);
        let own = s.plugin.is_empty();
        let mut all = vec![("返回", look::FILL2, Hit::BackToList)];
        if own {
            all.insert(0, ("删掉…", look::FILL2, Hit::RemoveServer(i)));
            // 旧的大脑改不了
            if !s.config.is_empty() {
                all.insert(0, ("改", look::FILL2, Hit::EditServer(i)));
            }
        }
        self.buttons(x + w, area[1] + 14.0, &all, NO_CLIP, quads);
        let top = self.draw_page_error(x, top, w);
        let bottom = area[1] + area[3];
        let clip = [area[0], top, area[0] + area[2], bottom];
        let high = self.page.as_ref().map_or(0.0, |p| p.high);
        let from = top - self.scrolled(top, bottom, high);
        let mut y = from;

        // 连得上吗
        let now = self.server_now(&s);
        let (color, about) = match &now {
            Now::Off => (look::FAINT, "关着：打开了才用得到它的工具".to_string()),
            Now::Busy(say) => (look::AMBER, format!("{say}第一次用 npx、uvx 起的要先下载，可能要一会儿")),
            Now::Failed(true, _) => (look::AMBER, format!("{SIGN_IN}：在浏览器里登录一次，以后自己续")),
            Now::Failed(..) => (look::RED, "连不上：原因在下面，改好了再连一下".into()),
            Now::Unknown => (look::FAINT, "还没连过：用到时才连，现在连一下就能看到它有哪些工具".into()),
            Now::Ready => (look::GREEN, "能用：用到时自己连上".into()),
        };
        let mut all: Vec<(&str, u32, Hit)> = match &now {
            Now::Off | Now::Busy(_) => Vec::new(),
            Now::Failed(true, _) => vec![("登录", look::TINT, Hit::SignIn(i))],
            _ => vec![("连一下", look::FILL3, Hit::CheckServer(i))],
        };
        all.push((if s.off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchServer(i)));
        self.card([x, y, w, ROW], ROW, clip, quads);
        self.draw_row(x, y, w, "用这个服务", ("", look::DIM), (&about, color), s.off, true, &all, clip, quads);
        y += ROW + 10.0;
        for (k, name) in self.missing(&s).into_iter().enumerate() {
            let left = self.buttons(x + w - 14.0, y, &[("填密钥", look::TINT, Hit::ServerSecret(k))], clip, quads);
            self.words(&format!("缺密钥 {name}：填上了再连一下"), 12.5, false, x + 14.0, y + 6.0, left - x - 24.0, clip, look::AMBER);
            y += 36.0;
        }
        if let Now::Failed(_, e) = &now
            && e != SIGN_IN
        {
            let left = self.buttons(x + w - 14.0, y, &[("复制", look::FILL2, Hit::CopyWhy)], clip, quads);
            for line in ends(e, 12).into_iter().flat_map(|l| wrap(l, 12.5, left - x - 24.0)) {
                self.words(&line, 12.5, false, x + 14.0, y, left - x - 20.0, clip, look::RED);
                y += LINE;
            }
            y += 12.0;
        }

        // 它带来的工具
        let tools = self.server_tools(&name);
        self.words("工具", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        if tools.len() > 1 {
            let off = tools.iter().filter(|t| t.1).count();
            let mut all = Vec::new();
            if off > 0 {
                all.push(("全部打开", look::FILL2, Hit::AllTools(true)));
            }
            if off < tools.len() {
                all.push(("全部关掉", look::FILL2, Hit::AllTools(false)));
            }
            let left = self.buttons(x + w, y + 8.0, &all, clip, quads);
            self.text_right(&self.server_count(&name), left - 6.0, y + 15.0, clip, look::FAINT);
        }
        y += PART;
        if tools.is_empty() {
            let say = match now {
                Now::Ready => "它没有带来工具",
                Now::Off => "打开以后这里列出它的工具",
                _ => "连上以后这里列出它的工具",
            };
            self.words(say, 12.5, false, x, y, w, clip, look::FAINT);
            y += 34.0;
        }
        y = self.draw_tool_rows(&tools.iter().map(|t| t.0).collect::<Vec<_>>(), [x, y, w], clip, quads);

        if !own {
            self.words(&format!("插件「{}」带来的：不想用就在「插件」页关掉或删掉它", s.plugin), 12.5, false, x, y + 14.0, w, clip, look::DIM);
            y += 40.0;
        } else if self.brain.trusts {
            self.words("权限", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
            y += PART;
            self.card([x, y, w, ROW], ROW, clip, quads);
            let turn = [(if s.trusted { "关掉" } else { "打开" }, look::FILL3, Hit::TrustServer(i))];
            self.draw_row(x, y, w, "信任这个服务", ("", look::DIM), ("用它的工具不再一次次问你；标着「只读」的本来就不问", look::FAINT), false, true, &turn, clip, quads);
            y += ROW;
        }
        if let Some(p) = self.page.as_mut() {
            p.high = y - from + 20.0;
        }
    }

    pub fn draw_server_form(&mut self, area: [f32; 4], quads: &mut Vec<Quad>) {
        let Some(Kind::Tools { form: Some(old) }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let project = self.brain.servers.iter().any(|s| s.name == *old && s.project);
        let (title, note, h) = match (old.is_empty(), project) {
            (true, _) => ("加一个 MCP 服务", "记在大脑那台机器上，哪个目录都能用；存好就连一下看看", 132.0),
            (_, true) => ("改这个 MCP 服务", "改的是这个项目目录里的那份，用这个项目的人都会跟着变；存好就连一下看看", 260.0),
            _ => ("改这个 MCP 服务", "密钥写成 ${secret:名字} 就不用明着放在这里；存好就连一下看看", 260.0),
        };
        let (x, w, y) = self.draw_head(area, 640.0, title, note, quads);
        self.draw_wide(0, x, y, w, h, "启动它的命令、网址，或者把说明里的 JSON 整段贴进来\n例：npx -y @modelcontextprotocol/server-filesystem ~/文稿", quads);
        self.words("名字", 13.0, false, x, y + h + 21.0, 60.0, NO_CLIP, look::SOFT);
        self.draw_field(1, [x + 50.0, y + h + 12.0, 240.0, 36.0], "可以空着，字母、数字", NO_CLIP, quads);
        self.draw_save(x, y + h + 62.0, w, quads);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_matters() {
        assert_eq!(ends("退出了\n它说：一\n  二\n\n三\n", 1), ["退出了", "三"]);
        assert_eq!(ends("退出了\n它说：一", 3), ["退出了", "它说：一"]);
        assert_eq!(ends("", 1), [""; 0]);
        let config = r#"{ "env": { "A": "${secret:GITHUB_TOKEN}", "B": "x ${secret:B_KEY}", "C": "${secret:GITHUB_TOKEN}", "D": "${secret:没写完" } }"#;
        assert_eq!(wants(config), ["B_KEY", "GITHUB_TOKEN"]);
        assert!(wants("npx x").is_empty());
    }
}
