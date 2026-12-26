//! 远程的下一条 ssh：先登录好，等着。登录要来回十来趟（来回 80 毫秒的线路上要一秒），点开那台的另一个目录时拿来就用。
//! 每个窗口最多备一条，跟着正用着的那条走：连上了才备，断了就扔。那台只有一个目录有会话的不备。

use std::process::Child;
use std::time::{Duration, Instant};

use crate::proto::{Conn, start};
use crate::{Opts, State};

/// 那头等着念一行，再去跑它；要跑的那句前面先回一声
const WAIT: &str = r#"exec sh -c 'IFS= read -r c && eval "$c"'"#;
const HERE: &str = r#"echo '{"method":"here"}'; "#;
/// 多久没回声就算它早没了（合过盖子、换了网）；刚开始登录的多等一会儿
const DEAF: Duration = Duration::from_secs(2);
const LOGIN: Duration = Duration::from_secs(12);

pub struct Spare {
    program: String,
    /// 最后那句换成了等着
    args: Vec<String>,
    child: Option<Child>,
    began: Instant,
}

impl Spare {
    /// program、args：平常去那台跑一句的命令
    fn new(program: String, mut args: Vec<String>) -> Option<Spare> {
        *args.last_mut()? = WAIT.into();
        let child = Some(start(&program, &args, &[]).ok()?);
        Some(Spare { program, args, child, began: Instant::now() })
    }

    /// 去的是同一台、它也还在：交出进程和要它跑的那句
    fn give(&mut self, program: &str, args: &[String]) -> Option<(Child, String)> {
        let (line, to) = args.split_last()?;
        let fits = program == self.program && Some(to) == self.args.split_last().map(|a| a.1) && !line.contains('\n');
        if !fits || !matches!(self.child.as_mut()?.try_wait(), Ok(None)) {
            return None;
        }
        Some((self.child.take()?, format!("{HERE}{line}\n")))
    }
}

impl Drop for Spare {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl State {
    /// 连一条：备着的能用就用它。用了备着的回 true（没成的话再正经连一次）
    pub fn dial(&mut self, (program, args, envs): (String, Vec<String>, Vec<(String, String)>), label: String, wake: impl Fn() + Send + 'static) -> (std::io::Result<Conn>, bool) {
        match self.spare.take().and_then(|mut s| Some((s.give(&program, &args)?, s.began.elapsed()))) {
            Some(((child, line), age)) => (Conn::over(child, label, wake).map(|c| c.begin(line, DEAF.max(LOGIN.saturating_sub(age)))), true),
            None => (Conn::spawn(&program, &args, &envs, label, wake), false),
        }
    }

    /// 连着远程、那台还有别的目录：备一条
    pub fn keep_spare(&mut self, o: &Opts) {
        let Some(place) = self.place.as_ref().filter(|p| p.host.is_some() && !self.spared) else { return };
        if self.brain.connected() && self.brain.others.as_ref().is_some_and(|all| !all.is_empty()) {
            let (program, args, _) = crate::command_of(o, place);
            (self.spare, self.spared) = (Spare::new(program, args), true);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::proto::Incoming;

    /// 假 ssh：最后那句交给 sh 跑，同真的
    fn args(line: &str) -> Vec<String> {
        ["-c", r#"exec sh -c "$1""#, "ssh", line].map(str::to_string).to_vec()
    }

    fn first(c: &Conn) -> Vec<String> {
        let mut said = Vec::new();
        while let Ok(m) = c.rx.recv_timeout(Duration::from_secs(5)) {
            match m {
                Incoming::Event { method, .. } => said.push(method),
                Incoming::Closed(why) => {
                    said.push(format!("断了：{why}"));
                    break;
                }
                _ => {}
            }
        }
        said
    }

    #[test]
    fn runs_what_it_is_given() {
        let mut s = Spare::new("sh".into(), args("随便")).unwrap();
        assert!(s.give("ssh", &args("true")).is_none() && s.give("sh", &args("a\nb")).is_none(), "不是去那台的、一行装不下的不给");
        let (child, line) = s.give("sh", &args(r#"X='有 空格' exec sh -c 'echo "{\"method\":\"$X\"}"'"#)).unwrap();
        let c = Conn::over(child, String::new(), || {}).unwrap().begin(line, DEAF);
        assert_eq!(first(&c), ["here", "有 空格", "断了："]);
        assert!(s.give("sh", &args("true")).is_none(), "只能用一次");
    }

    #[test]
    fn a_dead_line_is_noticed() {
        // 早退了的不给；看着还在、其实没人听的，等一会儿断开
        let mut gone = Spare { program: "sh".into(), args: args(WAIT), child: start("true", &[], &[]).ok(), began: Instant::now() };
        std::thread::sleep(Duration::from_millis(300));
        assert!(gone.give("sh", &args("true")).is_none());
        let deaf = start("sleep", &["30".into()], &[]).unwrap();
        let c = Conn::over(deaf, String::new(), || {}).unwrap().begin("true\n".into(), Duration::from_millis(200));
        assert_eq!(first(&c), [format!("断了：{}", crate::proto::SILENT)]);
    }
}
