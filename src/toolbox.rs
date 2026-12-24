//! 设置 › 扩展 › 工具 最下面自带的几十个工具：按类收起来，一类一行（几个、关了几个、整类的开关），点开才一个个列。怎么分同 Friday 的。

use crate::brain::ToolItem;
use crate::gfx::Quad;
use crate::icon::Icon;
use crate::settings::{PART, ROW};
use crate::text::Src;
use crate::{Hit, State, look};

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
fn about(t: &ToolItem) -> &str {
    t.about.strip_prefix("（能力「").and_then(|rest| rest.split_once("」）")).map_or(&t.about, |(_, rest)| rest)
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

impl State {
    /// 自带的：脚本工具另有一段
    fn own_tools(&self) -> Vec<(usize, ToolItem)> {
        self.brain.tools.iter().cloned().enumerate().filter(|(_, t)| !self.is_script(&t.name)).collect()
    }

    pub fn press_toolbox(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::ToolKind(k) => self.kinds ^= 1 << k,
            Hit::SwitchTool(i) => {
                if let Some((name, off)) = self.brain.tools.get(i).map(|t| (t.name.clone(), t.off)) {
                    self.brain.switch_tool(&name, off);
                }
            }
            // 有一个开着就算开：整类拨到另一边
            Hit::SwitchKind(k) => {
                let mine: Vec<ToolItem> = self.own_tools().into_iter().map(|t| t.1).filter(|t| kind(&t.name) == k).collect();
                let on = mine.iter().all(|t| t.off);
                mine.iter().filter(|t| t.off == on).for_each(|t| self.brain.switch_tool(&t.name, on));
            }
            _ => return false,
        }
        true
    }

    pub fn toolbox_height(&self) -> f32 {
        let tools = self.own_tools();
        let rows: usize = sorted(&tools).iter().map(|(k, all)| 1 + if self.kinds & 1 << k > 0 { all.len() } else { 0 }).sum();
        PART + rows as f32 * ROW
    }

    pub fn draw_toolbox(&mut self, x: f32, mut y: f32, w: f32, clip: [f32; 4], quads: &mut Vec<Quad>) {
        self.words("自带的工具", 13.0, true, x, y + 14.0, w, clip, look::SOFT);
        let high = self.toolbox_height() - PART;
        y += PART;
        self.card([x, y, w, high], ROW, clip, quads);
        let tools = self.own_tools();
        let shown = |y: f32| y + ROW > clip[1] && y < clip[3];
        for (k, all) in sorted(&tools) {
            let (off, open) = (all.iter().filter(|t| t.1.off).count(), self.kinds & 1 << k > 0);
            if shown(y) {
                let count = if off == 0 { format!("{} 个", all.len()) } else { format!("{} 个 · 关了 {off} 个", all.len()) };
                let names = all.iter().map(|t| bare(&t.1.name)).collect::<Vec<_>>().join("、");
                self.hit_in([x + 4.0, y + 3.0, w - 8.0, ROW - 6.0], clip, Hit::ToolKind(k));
                let turn = [(if off < all.len() { "关掉" } else { "打开" }, look::FILL3, Hit::SwitchKind(k))];
                let end = self.draw_row(x, y, w, KINDS[k].0, (&count, look::DIM), (&names, look::FAINT), off == all.len(), false, &turn, clip, quads);
                self.text.push(Src::Icon(if open { Icon::Expand } else { Icon::Right }, 12), end + 8.0, y + 9.0, clip, look::DIM);
            }
            y += ROW;
            for (i, t) in all.into_iter().filter(|_| open) {
                if shown(y) {
                    let turn = [(if t.off { "打开" } else { "关掉" }, look::FILL3, Hit::SwitchTool(*i))];
                    self.draw_row(x + 16.0, y, w - 16.0, bare(&t.name), ("", look::DIM), (about(t), look::FAINT), t.off, false, &turn, clip, quads);
                }
                y += ROW;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_go_to_their_kind() {
        let names = ["read_file", "run_shell", "friday__browser_open", "search_memory", "run_workflow", "read_session", "没见过的"];
        assert_eq!(names.map(kind), [0, 1, 2, 3, 4, 5, 6]);
        let tool = |name: &str| ToolItem { name: name.into(), about: String::new(), off: false };
        let all: Vec<_> = ["x", "write_file", "edit_file"].iter().map(|n| tool(n)).enumerate().collect();
        let got: Vec<_> = sorted(&all).into_iter().map(|(k, t)| (k, t.iter().map(|t| t.0).collect::<Vec<_>>())).collect();
        assert_eq!(got, [(0, vec![1, 2]), (6, vec![0])]);
        let said = |text: &str| about(&ToolItem { name: String::new(), about: text.into(), off: false }).to_string();
        assert_eq!((said("（能力「friday」）读网页"), said("读文件")), ("读网页".into(), "读文件".into()));
    }
}
