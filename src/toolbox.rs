//! 设置 › 扩展 › 工具 最上面自带的几十个工具：按类收起来，一类一行（几个、关了几个、整类的开关），点开才一个个列。怎么分同 Friday 的。
//! 一个工具一行，点开看整段说明；MCP 服务的详情（servers.rs）里也这样列。

use crate::brain::ToolItem;
use crate::gfx::{Quad, rgba};
use crate::icon::Icon;
use crate::settings::{PART, ROW};
use crate::text::Src;
use crate::{Hit, State, look, wrap};

/// 几类、哪几个算进去；都不是的归「其他」
const KINDS: [(&str, &[&str]); 7] = [
    ("文件", &["list_directory", "read_file", "find_files", "search_files", "search_keywords", "write_file", "edit_file", "get_diagnostics", "send_file"]),
    ("命令与终端", &["run_shell", "run_in_terminal", "read_terminal", "close_terminal", "check_job"]),
    ("网页", &["web_search", "fetch_url"]),
    (
        "记忆与技能",
        &[
            "save_memory", "search_memory", "remember", "recall", "forget", "read_history", "use_skill", "search_skills", "save_skill", "delete_skill",
            "use_command", "save_command", "delete_command", "manage_commands",
        ],
    ),
    (
        "子智能体",
        &[
            "delegate_task", "run_parallel_tasks", "run_workflow", "message_agent", "stop_agent", "rework_agent", "read_agent_log", "wait_agents",
            "report_to_parent", "save_subagent", "delete_subagent", "update_task_state",
        ],
    ),
    (
        "会话与助手",
        &[
            "create_session", "list_sessions", "read_session", "manage_session", "send_to_session", "list_machines", "resolve_approval", "answer_question",
            "call_user", "send_voice", "set_quiet_hours", "post_detail",
        ],
    ),
    ("其他", &[]),
];

/// 能力带来的前面有它的名字（friday__browser_read），不用给人看
fn bare(name: &str) -> &str {
    name.rsplit("__").next().unwrap_or(name)
}

/// 说明前面的「（能力「friday」）」也是给模型看的
fn plain(said: &str) -> &str {
    said.strip_prefix("（能力「").and_then(|rest| rest.split_once("」）")).map_or(said, |(_, rest)| rest)
}

fn kind(name: &str) -> usize {
    let name = bare(name);
    if name.starts_with("browser_") {
        return 2;
    }
    KINDS.iter().position(|k| k.1.contains(&name)).unwrap_or(KINDS.len() - 1)
}

/// 有东西的几类：第几类、里面的（在 brain.tools 里排第几）
fn sorted(tools: &[(usize, ToolItem)]) -> Vec<(usize, Vec<&(usize, ToolItem)>)> {
    let of = |k: usize| tools.iter().filter(|(_, t)| kind(&t.name) == k).collect::<Vec<_>>();
    (0..KINDS.len()).map(|k| (k, of(k))).filter(|(_, all)| !all.is_empty()).collect()
}

/// 展开的说明一行多高
const LINE: f32 = 18.0;

impl State {
    /// 自带的：脚本工具、MCP 服务的另有一段
    fn own_tools(&self) -> Vec<(usize, ToolItem)> {
        self.brain.tools.iter().cloned().enumerate().filter(|(_, t)| t.server.is_empty() && !self.is_script(&t.name)).collect()
    }

    pub fn press_toolbox(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::ToolKind(k) => self.kinds ^= 1 << k,
            Hit::OpenTool(i) => {
                if let Some(t) = self.brain.tools.get(i) {
                    self.unfolded = if self.unfolded == t.name { String::new() } else { t.name.clone() };
                }
            }
            Hit::SwitchTool(i) => {
                if let Some((name, off)) = self.brain.tools.get(i).map(|t| (t.name.clone(), t.off)) {
                    self.brain.switch_tools(vec![name], off);
                }
            }
            // 有一个开着就算开：整类拨到另一边
            Hit::SwitchKind(k) => {
                let mine: Vec<ToolItem> = self.own_tools().into_iter().map(|t| t.1).filter(|t| kind(&t.name) == k).collect();
                let on = mine.iter().all(|t| t.off);
                self.brain.switch_tools(mine.into_iter().filter(|t| t.off == on).map(|t| t.name).collect(), on);
            }
            _ => return false,
        }
        true
    }

    /// 展开着的话，它的整段说明
    fn told(&self, t: &ToolItem, w: f32) -> Vec<String> {
        if self.unfolded == t.name { wrap(plain(&t.whole).trim(), 12.0, w - 86.0) } else { Vec::new() }
    }

    fn tool_height(&self, t: &ToolItem, w: f32) -> f32 {
        ROW + (self.told(t, w).len().max(1) - 1) as f32 * LINE
    }

    /// 一个工具一行：名字、只读、说明（点开看整段）、开关；返回画到哪
    fn draw_tool(&mut self, i: usize, [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let t = self.brain.tools[i].clone();
        let (told, h) = (self.told(&t, w), self.tool_height(&t, w));
        if y + h <= clip[1] || y >= clip[3] {
            return y + h;
        }
        let turn = [(if t.off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchTool(i))];
        let tag = if t.reads && !t.server.is_empty() { "只读" } else { "" };
        let whole = (!told.is_empty()).then(|| plain(&t.whole).trim().to_string());
        self.draw_told(Hit::OpenTool(i), whole, bare(&t.name), (tag, look::DIM), plain(&t.about), t.off, &turn, [x, y, w], clip, quads)
    }

    /// 点开看整段的一行：whole 是展开着时的整段，没展开写一行 short。返回画到哪
    #[allow(clippy::too_many_arguments)]
    pub fn draw_told(&mut self, hit: Hit, whole: Option<String>, name: &str, tag: (&str, u32), short: &str, off: bool, turn: &[(&str, u32, Hit)], [x, y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let told = whole.map_or(Vec::new(), |t| wrap(&t, 12.0, w - 86.0));
        let h = ROW + (told.len().max(1) - 1) as f32 * LINE;
        if y + h <= clip[1] || y >= clip[3] {
            return y + h;
        }
        self.hit_in([x + 4.0, y + 3.0, w - 8.0, h - 6.0], clip, hit);
        self.draw_row(x, y, w, name, tag, (if told.is_empty() { short } else { "" }, look::FAINT), off, false, turn, clip, quads);
        for (n, line) in told.iter().enumerate() {
            self.words(line, 12.0, false, x + 14.0, y + 26.0 + n as f32 * LINE, w - 80.0, clip, look::SOFT);
        }
        y + h
    }

    /// 一块里的几个工具；返回画到哪
    pub fn draw_tool_rows(&mut self, tools: &[usize], [x, mut y, w]: [f32; 3], clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let high = tools.iter().map(|i| self.tool_height(&self.brain.tools[*i], w)).sum();
        self.card([x, y, w, high], f32::INFINITY, clip, quads);
        for (n, i) in tools.iter().enumerate() {
            if n > 0 {
                quads.push(line(x, y, w, clip));
            }
            y = self.draw_tool(*i, [x, y, w], clip, quads);
        }
        y
    }

    pub fn toolbox_height(&self, w: f32) -> f32 {
        let tools = self.own_tools();
        let open = |k: usize| self.kinds & 1 << k > 0;
        PART + sorted(&tools).iter().map(|(k, all)| ROW + all.iter().filter(|_| open(*k)).map(|t| self.tool_height(&t.1, w - 16.0)).sum::<f32>()).sum::<f32>()
    }

    pub fn draw_toolbox(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        self.words("自带的工具", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        let high = self.toolbox_height(w) - PART;
        y += PART;
        self.card([x, y, w, high], f32::INFINITY, clip, quads);
        let tools = self.own_tools();
        for (n, (k, all)) in sorted(&tools).into_iter().enumerate() {
            let (off, open) = (all.iter().filter(|t| t.1.off).count(), self.kinds & 1 << k > 0);
            if n > 0 {
                quads.push(line(x, y, w, clip));
            }
            if y + ROW > clip[1] && y < clip[3] {
                let count = if off == 0 { format!("{} 个", all.len()) } else { format!("{} 个 · 关了 {off} 个", all.len()) };
                let names = all.iter().map(|t| bare(&t.1.name)).collect::<Vec<_>>().join("、");
                self.hit_in([x + 4.0, y + 3.0, w - 8.0, ROW - 6.0], clip, Hit::ToolKind(k));
                let turn = [(if off < all.len() { "关掉" } else { "打开" }, look::FILL3, Hit::SwitchKind(k))];
                let end = self.draw_row(x, y, w, KINDS[k].0, (&count, look::DIM), (&names, look::FAINT), off == all.len(), false, &turn, clip, quads);
                self.text.push(Src::Icon(if open { Icon::Expand } else { Icon::Right }, 12), end + 8.0, y + 9.0, clip, look::DIM);
            }
            y += ROW;
            for (i, _) in all.into_iter().filter(|_| open) {
                quads.push(line(x + 16.0, y, w - 16.0, clip));
                y = self.draw_tool(*i, [x + 16.0, y, w - 16.0], clip, quads);
            }
        }
    }
}

/// 行和行之间的一道线
fn line(x: f32, y: f32, w: f32, clip: [f32; 4]) -> Quad {
    Quad::new(x + 14.0, y, w - 28.0, 1.0, rgba(look::FILL2, 1.0), 0.0, clip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_go_to_their_kind() {
        let names = ["read_file", "run_shell", "friday__browser_open", "search_memory", "run_workflow", "read_session", "没见过的"];
        assert_eq!(names.map(kind), [0, 1, 2, 3, 4, 5, 6]);
        let tool = |name: &str| ToolItem { name: name.into(), about: String::new(), whole: "".into(), off: false, server: String::new(), reads: false };
        let all: Vec<_> = ["x", "write_file", "edit_file"].iter().map(|n| tool(n)).enumerate().collect();
        let got: Vec<_> = sorted(&all).into_iter().map(|(k, t)| (k, t.iter().map(|t| t.0).collect::<Vec<_>>())).collect();
        assert_eq!(got, [(0, vec![1, 2]), (6, vec![0])]);
        assert_eq!((plain("（能力「friday」）读网页"), plain("读文件")), ("读网页", "读文件"));
    }
}
