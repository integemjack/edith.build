//! 按钮上的字能换成图标的换成图标，原来的字鼠标停上去才写出来。
//! 认的是字：各页照旧写「删掉」「改」，画的时候在这里换。两步确认的、填表的（保存 / 取消）、允许 / 拒绝不换——按错了代价大。

use crate::gfx::{NO_CLIP, Quad, rgba};
use crate::icon::Icon;
use crate::text::Src;
use crate::reader::Name;
use crate::{Duration, Hit, Instant, State, inside, look};

/// 停多久才写出来
const WAIT: Duration = Duration::from_millis(400);
/// 最多写几行
const TALL: usize = 10;
/// 图标画多大；窗口顶上、卡片标题栏里的大一号
const SIZE: u8 = 17;
pub const TOP: u8 = 20;

fn icon(word: &str, hit: Hit) -> Option<Icon> {
    // 弹窗里的、填完一张表、空页中间的那一个：是这页的主要按钮，写字；它问你的选项叫什么就写什么
    if matches!(hit, Hit::Sure(_) | Hit::AideChoose(_) | Hit::AideInstall | Hit::AideRetry | Hit::Files(crate::files::Do::Keep)) || matches!((word, hit), ("装上" | "看看有什么", Hit::SavePage)) {
        return None;
    }
    Some(match word {
        "打开" if matches!(hit, Hit::OpenFile | Hit::Web(_)) => Icon::Out,
        "打开" | "关掉" => Icon::Power,
        "关闭" | "×" => Icon::Close,
        "返回" | "上一页" => Icon::Back,
        "设置" | "选项" | "看图、画图、语音用哪个" => Icon::Gear,
        "说话" | "语音" => Icon::Mic,
        "会话" | "有哪些" | "都列出来" => Icon::List,
        "发话" | "写进话里" => Icon::Chat,
        "终端" => Icon::Terminal,
        "网页" | "在网页看" => Icon::Globe,
        "文件" | "浏览" | "选一个" | "换个地方" | "在访达里看" | "看它在哪" => Icon::Folder,
        "智能体" => Icon::Robot,
        "附件" => Icon::Clip,
        "加一个" | "接一家服务" | "新建子会话" | "新建目录" | "写一个" | "记一条" | "+" | "大一点" => Icon::Plus,
        "−" | "小一点" => Icon::Minimize,
        "改" | "写" | "填" | "填密钥" | "编辑" | "改名" | "重命名" | "改全局的" => Icon::Pencil,
        "删掉" | "删除" | "删掉选着的" | "清掉" | "清空" | "丢掉" => Icon::Trash,
        "看文件" | "看全文" | "看改动" => Icon::File,
        "看看" | "看看有什么" | "看看缺什么" | "藏着的也列" | "也列出来" => Icon::Eye,
        "不列藏着的" | "不列跑不了的" => Icon::EyeOff,
        "展开" | "↓" | "选档" | "换" => Icon::Expand,
        "收起" | "↑" => Icon::Fold,
        "‹" => Icon::Left,
        "›" => Icon::Right,
        "更新" | "看有没有新版本" | "重新载入" | "再试" | "再连一次" | "连一下" | "重发" | "重开" | "换掉" | "换密钥" | "换一个" | "重新登记" => Icon::Refresh,
        "下载" | "下载模型" | "装上" | "从 GitHub 装" | "存到这台" => Icon::Download,
        "停下" | "停掉" => Icon::Stop,
        "启动" => Icon::Play,
        "暂停" => Icon::Pause,
        "恢复" if matches!(hit, Hit::LoopPause(_)) => Icon::Play,
        "播放" => Icon::Play,
        "马上跑" | "现在看一次" => Icon::Bolt,
        "复制" | "复制图片" | "复制全文" | "复制改动" => Icon::Copy,
        "复制路径" => Icon::Link,
        "念" => Icon::Speaker,
        "另开一段" => Icon::Branch,
        "撤回" | "全部撤回" | "还原" | "原样" | "恢复" | "退回这版" | "恢复成登记时的" | "恢复成自带的" => Icon::Undo,
        "置顶" | "设为常驻" => Icon::Pin,
        "取消置顶" | "不常驻" => Icon::Unpin,
        "设为默认" => Icon::Star,
        "带走" | "带到别的机器" => Icon::Leave,
        "归档" => Icon::Archive,
        "找" | "查旧对话" => Icon::Search,
        "存" | "改好" | "换上" | "用它" | "存下" => Icon::Check,
        "上一层" => Icon::Up,
        "在同一目录新建对话" => Icon::Compose,
        "在新窗口中打开" => Icon::Out,
        "剪切" => Icon::Cut,
        "粘贴" => Icon::Paste,
        "全选" => Icon::Select,
        _ => return None,
    })
}

/// 一个按钮画成什么：图标、它后面还写的（「智能体 2/3」的 2/3）。不换的是 None。
/// 要确认的那一下（红底）照旧写字
pub fn sign(label: &str, hit: Hit, bg: u32) -> Option<(Icon, &str)> {
    if bg == look::RED_BG {
        return None;
    }
    if let Some(icon) = icon(label, hit) {
        return Some((icon, ""));
    }
    let (word, rest) = label.split_once(' ').map_or((label, ""), |(word, rest)| (word, rest.rsplit(' ').next().unwrap_or("")));
    icon(word, hit).map(|i| (i, rest))
}

impl State {
    /// 按钮多宽（高都是 28）：只有图标的是正方形
    pub fn button_w(&mut self, label: &str, hit: Hit, bg: u32) -> f32 {
        match sign(label, hit, bg) {
            Some((_, "")) => 28.0,
            Some((_, rest)) => self.text.label(rest, 13.0, false, None).1 + 38.0,
            None => self.text.label(label, 13.0, false, None).1 + 22.0,
        }
    }

    /// 按钮的面：图标，或者字
    pub fn button_face(&mut self, label: &str, hit: Hit, bg: u32, fg: u32, r: [f32; 4], clip: [f32; 4]) {
        let (word, x) = match sign(label, hit, bg) {
            Some((icon, rest)) => {
                self.text.push(Src::Icon(icon, SIZE), r[0] + 5.5, r[1] + 5.5, clip, fg);
                self.explain(label, r, clip);
                (rest, r[0] + 27.0)
            }
            None => (label, r[0] + 11.0),
        };
        if !word.is_empty() {
            let (k, _, lh) = self.text.label(word, 13.0, false, None);
            self.text.push(Src::Label(k), x, r[1] + (r[3] - lh) / 2.0, clip, fg);
        }
    }

    /// 小一号的、没有底的图标（会话列表、消息下面）
    pub fn small_sign(&mut self, icon: Icon, label: &str, r: [f32; 4], clip: [f32; 4], color: u32) {
        self.bare_sign(icon, 14, label, r, clip, color);
    }

    /// 窗口右上角、卡片标题栏里的：鼠标在上面才有底
    pub fn bar_sign(&mut self, icon: Icon, label: &str, r: [f32; 4], color: u32, quads: &mut Vec<Quad>) {
        if self.over(r) {
            quads.push(Quad::fill(r, look::FILL2, 6.0, NO_CLIP));
        }
        self.bare_sign(icon, TOP, label, r, NO_CLIP, color);
    }

    fn bare_sign(&mut self, icon: Icon, size: u8, label: &str, r: [f32; 4], clip: [f32; 4], color: u32) {
        let (over, s) = (self.over(r), size as f32);
        self.text.push(Src::Icon(icon, size), r[0] + (r[2] - s) / 2.0, r[1] + (r[3] - s) / 2.0, clip, if over { look::INK } else { color });
        self.explain(label, r, clip);
    }

    /// 右上角的一个：和卡片标题栏里的一样，后面跟着数；从右往左排，返回它的左边
    pub fn corner(&mut self, right: f32, y: f32, label: &str, hit: Hit, color: u32, quads: &mut Vec<Quad>) -> f32 {
        self.corner_in(right, y, label, hit, color, NO_CLIP, quads)
    }

    /// 同上，在滚着的里面
    #[allow(clippy::too_many_arguments)]
    pub fn corner_in(&mut self, right: f32, y: f32, label: &str, hit: Hit, color: u32, clip: [f32; 4], quads: &mut Vec<Quad>) -> f32 {
        let Some((icon, rest)) = sign(label, hit, look::FILL2) else { return right };
        let count = (!rest.is_empty()).then(|| self.text.label(rest, 12.0, false, None));
        let w = 28.0 + count.map_or(0.0, |c| c.1 + 5.0);
        let r = [right - w, y, w, 28.0];
        let over = self.over(r) && (clip[1]..clip[3]).contains(&self.mouse.1);
        if over {
            quads.push(Quad::fill(r, look::FILL2, 6.0, clip));
        }
        let color = if over { look::INK } else { color };
        self.text.push(Src::Icon(icon, TOP), r[0] + 4.0, y + 4.0, clip, color);
        self.explain(label, r, clip);
        if let Some((k, _, lh)) = count {
            self.text.push(Src::Label(k), r[0] + 27.0, y + (28.0 - lh) / 2.0, clip, color);
        }
        self.hit_in(r, clip, hit);
        r[0]
    }

    /// 鼠标在 r 上：记下要写的话
    pub fn explain(&mut self, label: &str, r: [f32; 4], clip: [f32; 4]) {
        self.name(label, crate::bones::clip_rect(r, clip), None);
        self.hint(label, r, clip);
    }

    /// 鼠标停上去写出来的
    pub fn hint(&mut self, label: &str, r: [f32; 4], clip: [f32; 4]) {
        let (x, y) = self.mouse;
        if inside(r, x, y) && y >= clip[1] && y < clip[3] {
            self.tip = Some((label.to_string(), r));
        }
    }

    /// 给读屏软件记下来：这里是什么、开着没有。滚着的里面的先裁好，滚到外面的不记，不然盖住边上别的按钮的名字
    pub fn name(&mut self, word: &str, r: [f32; 4], on: Option<bool>) {
        if self.heard() && r[2] > 0.0 && r[3] > 0.0 {
            self.names.push(Name { r, word: word.to_string(), on, picked: None, sheet: self.text.sheet, top: self.text.top });
        }
    }

    /// 几个里挑一个的：这个选着没有
    pub fn picked(&mut self, r: [f32; 4], on: bool) {
        if self.heard() && r[2] > 0.0 && r[3] > 0.0 {
            self.names.push(Name { r, word: String::new(), on: None, picked: Some(on), sheet: self.text.sheet, top: self.text.top });
        }
    }

    /// 停够了就写在按钮下面（下面放不下写上面）
    pub fn draw_tip(&mut self, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let tip = self.tip.take().filter(|_| self.menu.is_none() && self.popup.is_none());
        if tip.as_ref().is_none_or(|t| !t.0.is_empty()) {
            self.leave_usage();
        }
        let Some((label, r)) = tip else { return self.tipping = None };
        let since = self.tipping.as_ref().filter(|t| t.0 == label && t.1 == r).map_or_else(Instant::now, |t| t.2);
        self.tipping = Some((label.clone(), r, since));
        let due = since + WAIT;
        if Instant::now() < due {
            self.wake_by(due);
            return;
        }
        if label.is_empty() {
            return self.draw_usage(r, w, quads);
        }
        // 整条命令、一段话：折行，太长的写头几行
        let mut lines = if label.len() > 60 || label.contains('\n') { crate::wrap(&label, 12.0, 420.0) } else { vec![label] };
        if lines.len() > TALL {
            lines.drain(TALL - 2..lines.len() - 1);
            lines.insert(TALL - 2, "…".into());
        }
        let (k, lw, lh) = self.text.label(&lines.join("\n"), 12.0, false, None);
        let (tw, th) = (lw + 16.0, lh + 8.0);
        let x = (r[0] + (r[2] - tw) / 2.0).clamp(6.0, (w - tw - 6.0).max(6.0));
        let y = if r[1] + r[3] + 5.0 + th < h { r[1] + r[3] + 5.0 } else { r[1] - 5.0 - th };
        quads.push(Quad::new(x, y, tw, th, rgba(look::INK, 1.0), 6.0, NO_CLIP));
        self.text.push(Src::Label(k), x + 8.0, y + 4.0, NO_CLIP, look::BG);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_that_have_a_sign() {
        let s = |label, hit, bg| sign(label, hit, bg);
        assert_eq!(s("删掉", Hit::Keep, look::FILL3), Some((Icon::Trash, "")));
        assert_eq!(s("智能体 2/3", Hit::Tree, look::FILL2), Some((Icon::Robot, "2/3")));
        assert_eq!(s("文件 · 改了 12", Hit::Changes, look::FILL2), Some((Icon::Folder, "12")));
        assert_eq!(s("停下 · 取了 10%", Hit::OpenFile, look::TINT), Some((Icon::Stop, "10%")));
        assert_eq!(s("从 GitHub 装", Hit::Keep, look::FILL3), Some((Icon::Download, "")));
        // 暂停着的定时任务：两个挨着，不能一样
        assert_ne!(s("马上跑", Hit::LoopRun(0), 0), s("恢复", Hit::LoopPause(0), 0));
        // 真要删的那一下、填表的、批准、选目录的主要按钮照旧写字
        assert_eq!(s("删掉", Hit::Keep, look::RED_BG), None);
        assert!(["留着", "保存", "取消", "允许", "拒绝", "加 SChat"].iter().all(|l| s(l, Hit::Keep, look::FILL3).is_none()));
        assert_eq!(s("打开", Hit::OpenFile, look::TINT), Some((Icon::Out, "")));
    }
}
