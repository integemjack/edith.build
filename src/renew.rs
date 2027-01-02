//! 那台的后台程序（edith-friday）有新版就换上：每台一小时看一次；它说不会做的，当场看一次。
//! 包在这台下好、核对过再送过去（同 install.rs）：那台上不了 GitHub、下得慢都不要紧；这台下不了的才让它自己下。
//! 装好以后要重连才用得上，等那台手上没活了再重连。

use std::fs::File;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::aide::{Aide, Ask};
use crate::proto::text;
use crate::{Opts, State, UserEvent};

/// 没看成的、又碰上不会做的，隔多久能再看
const SOON: Duration = Duration::from_secs(600);
const NAME: &str = "edith-friday";
const INDEX: &str = "https://github.com/integemjack/edith.tools/releases/download/index/index.json";
/// 这么久没有动静的不等了
const LONG: Duration = Duration::from_secs(300);
const OLD: &str = "那台的后台程序太旧，还不会扫码接入";

/// 装上了新的没有
type Looked = Result<bool, String>;

#[derive(Default)]
pub struct Renew {
    looking: Option<Looking>,
    /// 装好了，还没换上
    ready: bool,
    /// 它说有件事不会做
    lacks: bool,
}

/// 正在看、正在装的那一次
struct Looking {
    news: Receiver<News>,
    /// 上回有动静
    since: Instant,
    stop: Arc<AtomicBool>,
}

enum News {
    /// 到哪了
    Going(String),
    Done(Looked),
}

/// 不要了就停下
impl Drop for Looking {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Looking {
    /// 有结果了没有；到哪了的那句写进 going
    fn hear(&mut self, going: &mut String) -> Option<Looked> {
        while let Ok(news) = self.news.try_recv() {
            self.since = Instant::now();
            match news {
                News::Going(text) => *going = text,
                News::Done(found) => return Some(found),
            }
        }
        (self.since.elapsed() >= LONG).then(|| Err("那台五分钟没有动静".into()))
    }
}

/// 跑一条，边跑边说到哪了；不要了就停掉它
fn wait(command: &mut Command, stop: &AtomicBool, mut on: impl FnMut()) -> Result<Output, String> {
    let mut child = crate::net::spawn(command.stdout(Stdio::piped()).stderr(Stdio::piped())).map_err(|e| e.to_string())?;
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(100));
        on();
    }
    child.wait_with_output().map_err(|e| e.to_string())
}

/// 它说装好了没有
fn told(out: Output) -> Looked {
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).contains("装好了"));
    }
    Err(crate::install::legible(&out.stderr).trim().lines().last().unwrap_or("那头没说原因").to_string())
}

/// 有新的就换上。run：在那台上跑 edith
fn bring(run: &dyn Fn(&[&str]) -> Command, index: &str, cache: &Path, stop: &AtomicBool, say: &dyn Fn(String)) -> Looked {
    match carry(run, index, cache, stop, say) {
        Some(done) => done,
        None => told(wait(&mut run(&["tools", "update", NAME]), stop, || {})?),
    }
}

/// 在这台下好送过去。那台的大脑还不会收、这台下不了：None
fn carry(run: &dyn Fn(&[&str]) -> Command, index: &str, cache: &Path, stop: &AtomicBool, say: &dyn Fn(String)) -> Option<Looked> {
    let out = wait(&mut run(&["tools", "have", NAME]), stop, || {}).ok()?;
    let said = String::from_utf8_lossy(&out.stdout);
    // 登录脚本可能先说别的
    let (platform, have) = said.lines().last()?.trim_end_matches('\r').split_once(' ')?;
    if have.is_empty() {
        return Some(Ok(false)); // 不是它管的：自己编的、别处装的
    }
    let all: Value = serde_json::from_str(&crate::net::text(index).ok()?).ok()?;
    let tool = &all["tools"][NAME];
    let (version, asset) = (text(tool, "version"), &tool["assets"][platform]);
    if version == have {
        return Some(Ok(false));
    }
    let (url, sha256) = (text(asset, "url"), text(asset, "sha256"));
    let file = cache.join(url.rsplit('/').next().filter(|name| name.starts_with(NAME))?);
    crate::net::download(url, &file, sha256, |got, all| say(format!("下了 {}", crate::install::got(got, all)))).ok()?;
    let give = || -> Looked {
        let pack = File::open(&file).map_err(|e| e.to_string())?;
        let all = pack.metadata().map_or(1, |m| m.len());
        let stdin = pack.try_clone().map_err(|e| e.to_string())?;
        told(wait(run(&["tools", "take", NAME, version, sha256]).stdin(stdin), stop, || say(crate::install::sent(&pack, all)))?)
    };
    let done = give();
    let _ = std::fs::remove_file(&file);
    Some(done)
}

/// 上回看了多久、看成没有：该再看了没有。lacks：碰上它不会做的；waits：人在等着用
fn due(last: Option<(Duration, bool)>, lacks: bool, waits: bool) -> bool {
    last.is_none_or(|(ago, done)| waits || ago >= if done && !lacks { crate::UPGRADE_EVERY } else { SOON })
}

impl Aide {
    /// 大脑换了新的：旧的看的那次不算
    pub fn look_again(&mut self) {
        self.renew.looking = None;
    }

    /// 它说没有这个方法
    pub fn cannot(&mut self) {
        self.renew.lacks = true;
    }

    /// 扫码：它还不会就先等它升级（扫码那张表上写着）；升过了还不会的不再等
    pub fn scan_later(&mut self) {
        let again = self.scan["renewed"] == true;
        let words = if again { format!("{OLD}。新的要么还没有，要么等那台手上的活做完才换上：过一会儿再扫") } else { format!("{OLD}：先给它升级…") };
        self.scan["stage"] = json!(if again { "failed" } else { "renewing" });
        self.scan["text"] = json!(words);
    }

    fn scan_waits(&self) -> bool {
        text(&self.scan, "stage") == "renewing"
    }

    /// 换上以后连好了：接着扫
    pub fn scan_again(&mut self) {
        if self.scan_waits() {
            let server = text(&self.scan, "server").to_string();
            self.scan = json!({ "stage": "connecting", "text": format!("在连 {server}…"), "server": server, "renewed": true });
            self.ask("assistant.channels.scan", json!({ "server": server }), Ask::Scan);
        }
    }

    /// 看完了一次
    fn looked(&mut self, found: &Looked) {
        // 没有更新的也重连一次：可能别处已经装好了，连着的还是旧的
        self.renew.ready |= *found == Ok(true) || self.scan_waits() && found.is_ok();
        if !self.scan_waits() {
            return;
        }
        let words = match found {
            Ok(_) => format!("{OLD}：正在换新的，那台手上有活的做完再换"),
            Err(why) => format!("{OLD}，升级也没成：{why}"),
        };
        self.scan["text"] = json!(words);
        if found.is_err() {
            self.scan["stage"] = json!("failed");
        }
    }

    /// 这会儿断开重连不耽误谁
    fn quiet(&self) -> bool {
        let open = |v: &Value| v.as_array().is_some_and(|all| !all.is_empty());
        self.connected() && self.idles() && self.terminals.is_empty() && !open(&self.browser["tabs"]) && !self.board.busy() && ["", "blank", "failed", "done", "renewing"].contains(&text(&self.scan, "stage"))
    }
}

impl State {
    /// 连着助手时看看有没有新版
    pub fn renew_aide(&mut self, o: &Opts) {
        let Some(place) = self.place.as_ref().filter(|_| self.settled() || self.aide.scan_waits()) else { return };
        let host = place.host.clone();
        if let Some(looking) = &mut self.aide.renew.looking {
            let mut going = String::new();
            let (found, at) = (looking.hear(&mut going), looking.since + LONG);
            if !going.is_empty() && self.aide.scan_waits() {
                self.aide.scan["text"] = json!(format!("{OLD}：先给它升级（{going}）…"));
            }
            let Some(found) = found else { return self.wake_by(at) };
            self.aide.renew.looking = None;
            self.refreshed.insert(host, (Instant::now(), found.is_ok()));
            // 什么动静都没有的时候也到点再看
            crate::later(if found.is_ok() { crate::UPGRADE_EVERY } else { SOON }, UserEvent::Wake, &self.proxy);
            self.aide.looked(&found);
        } else if !self.aide.renew.ready {
            let last = self.refreshed.get(&host).map(|(t, done)| (t.elapsed(), *done));
            if !due(last, std::mem::take(&mut self.aide.renew.lacks), self.aide.scan_waits()) {
                return;
            }
            let (o, to, cache) = (o.clone(), place.clone(), self.places.dir().join("packages"));
            let index = std::env::var("EDITH_TOOLS_INDEX").unwrap_or_else(|_| INDEX.into());
            let ((tx, news), proxy, stop) = (channel(), self.proxy.clone(), Arc::new(AtomicBool::new(false)));
            let stopped = stop.clone();
            std::thread::spawn(move || {
                let run = |what: &[&str]| {
                    let (program, args, envs) = crate::edith_command(&o, &to, what);
                    let mut command = crate::net::command(program);
                    command.args(args).envs(envs);
                    command
                };
                let last = std::cell::RefCell::new(String::new());
                let tell = |news| {
                    let _ = tx.send(news);
                    let _ = proxy.send_event(UserEvent::Wake);
                };
                let say = |text: String| {
                    if *last.borrow() != text {
                        last.replace(text.clone());
                        tell(News::Going(text));
                    }
                };
                tell(News::Done(bring(&run, &index, &cache, &stopped, &say)));
            });
            // 看到一半换到别处去了的，算没看成
            self.refreshed.insert(host, (Instant::now(), false));
            self.aide.renew.looking = Some(Looking { news, since: Instant::now(), stop });
        }
        if self.aide.renew.ready && self.dictation.is_none() && self.aide.quiet() {
            self.aide.renew.ready = false;
            self.aide.rejoin();
            let _ = self.proxy.send_event(UserEvent::Wake);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_to_look() {
        let hour = crate::UPGRADE_EVERY;
        let min = |n: u64| Duration::from_secs(n * 60);
        assert!(due(None, false, false));
        assert!(!due(Some((min(59), true)), false, false) && due(Some((hour, true)), false, false));
        // 没看成的、碰上不会做的：过一会儿就再看
        assert!(!due(Some((min(9), false)), false, false) && due(Some((min(10), false)), false, false));
        assert!(!due(Some((min(9), true)), true, false) && due(Some((min(10), true)), true, false));
        // 人在等着的马上看
        assert!(due(Some((min(0), true)), false, true));
    }

    fn scanning() -> Aide {
        let mut a = Aide::default();
        a.scan = json!({ "stage": "connecting", "text": "在连…", "server": "https://chat.example" });
        a
    }

    fn says(a: &Aide) -> (&str, &str) {
        (text(&a.scan, "stage"), text(&a.scan, "text"))
    }

    #[test]
    fn a_scan_waits_for_the_new_one() {
        let mut a = scanning();
        a.scan_later();
        assert!(a.scan_waits() && says(&a).1.contains("先给它升级"));
        a.looked(&Ok(true));
        assert!(a.scan_waits() && a.renew.ready && says(&a).1.contains("正在换新的"));
        a.scan_again();
        assert_eq!(says(&a), ("connecting", "在连 https://chat.example…"));
        // 换不下来、还是旧的在答：说清楚，不再转圈
        a.scan_later();
        assert!(says(&a).0 == "failed" && says(&a).1.contains("过一会儿再扫"), "{:?}", says(&a));
        a.scan_again();
        assert_eq!(says(&a).0, "failed");
    }

    /// 那台的 edith（假的）：会收的、不会收的
    #[cfg(unix)]
    #[test]
    fn brings_it_over_or_lets_it_fetch() {
        let root = std::env::temp_dir().join(crate::proto::new_id());
        std::fs::create_dir_all(&root).unwrap();
        let (pack, index, at) = (root.join("edith-friday-v2.zip"), root.join("index.json"), root.display().to_string());
        std::fs::write(&pack, "新的包").unwrap();
        let listed = |sha: &str, url: &str| {
            let asset = json!({ "url": url, "sha256": sha });
            std::fs::write(&index, json!({ "tools": { NAME: { "version": "v2", "assets": { "win": asset } } } }).to_string()).unwrap();
        };
        let digest = {
            let out = Command::new(if cfg!(target_os = "macos") { "shasum" } else { "sha256sum" }).args(if cfg!(target_os = "macos") { &["-a", "256"][..] } else { &[] }).arg(&pack).output().unwrap();
            String::from_utf8_lossy(&out.stdout)[..64].to_string()
        };
        let link = |path: &Path| format!("file://{}", path.display()).replace(' ', "%20");
        // have：它答的；take 收到什么记下来
        let bring = |have: &str, take: &str| {
            let _ = std::fs::remove_file(root.join("log"));
            let script = format!("echo \"$@\" >> '{at}/log'; case $2 in have) {have};; take) cat > '{at}/took'; {take};; update) echo 装好了 自己下的;; esac");
            let run = |what: &[&str]| {
                let mut c = crate::net::command("sh");
                c.args(["-c", &script, "edith"]).args(what);
                c
            };
            let said = std::cell::RefCell::new(Vec::new());
            let done = super::bring(&run, &link(&index), &root.join("cache"), &AtomicBool::new(false), &|text| said.borrow_mut().push(text));
            let log = std::fs::read_to_string(root.join("log")).unwrap();
            (done, log.lines().map(|l| l.split(' ').nth(1).unwrap().to_string()).collect::<Vec<_>>().join(" "), said.into_inner())
        };
        let url = link(&pack);
        listed(&digest, &url);
        let (done, asked, said) = bring("echo 欢迎登录; printf 'win v1\\r\\n'", "echo 装好了 edith-friday v2");
        assert_eq!((done, asked.as_str()), (Ok(true), "have take"));
        assert_eq!(std::fs::read_to_string(root.join("took")).unwrap(), "新的包");
        assert!(said.iter().any(|t| t.contains("传")), "{said:?}");
        assert_eq!(std::fs::read_dir(root.join("cache")).unwrap().count(), 0, "包没收走");
        // 一样新的、不归它管的：不动
        for have in ["echo win v2", "echo 'win '"] {
            assert_eq!(bring(have, "exit 1").0, Ok(false));
            assert!(!std::fs::read_to_string(root.join("log")).unwrap().contains("take"));
        }
        // 收了装不上的：说它说的
        let (done, asked, _) = bring("echo win v1", "echo 装不上：满了 >&2; exit 1");
        assert_eq!((done, asked.as_str()), (Err("装不上：满了".into()), "have take"));
        // 那台的大脑还不会收、没有它的包、包不对：让它自己下
        assert_eq!(bring("echo 用法 >&2; exit 1", "").1, "have update");
        assert_eq!(bring("echo mac v1", "").1, "have update");
        listed("不对", &url);
        assert_eq!((bring("echo win v1", "").0, bring("echo win v1", "").1), (Ok(true), "have update".into()));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 不等了就停掉；五分钟没动静算没成，有动静接着等
    #[cfg(unix)]
    #[test]
    fn stops_when_nobody_waits() {
        let (tx, news) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let mut looking = Looking { news, since: Instant::now(), stop: stop.clone() };
        let mut going = String::new();
        looking.since -= LONG;
        tx.send(News::Going("下了 3%".into())).unwrap();
        assert!(looking.hear(&mut going).is_none() && going == "下了 3%");
        looking.since -= LONG;
        assert!(looking.hear(&mut going).unwrap().is_err());
        let from = Instant::now();
        let job = std::thread::spawn(move || wait(crate::net::command("sleep").arg("30"), &stop, || {}));
        drop(looking);
        assert!(!job.join().unwrap().unwrap().status.success() && from.elapsed().as_secs() < 5);
    }

    #[test]
    fn a_scan_that_cannot_wait_says_why() {
        let mut a = scanning();
        a.scan_later();
        a.looked(&Err("下载断了".to_string()));
        assert!(says(&a).0 == "failed" && says(&a).1.contains("下载断了") && !a.renew.ready, "{:?}", says(&a));
        // 说没有新的：连着的也可能是换下来的那份，重连一次再问
        let mut a = scanning();
        a.scan_later();
        a.looked(&Ok(false));
        assert!(a.scan_waits() && a.renew.ready);
        let mut a = Aide::default();
        a.looked(&Ok(false));
        assert!(!a.renew.ready);
        // 没在等的：不碰扫码那张表
        let mut a = Aide::default();
        a.looked(&Ok(true));
        assert!(a.scan.is_null() && a.renew.ready);
    }
}
