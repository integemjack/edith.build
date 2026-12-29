//! 终端里的命令成没成、人打的整行是什么，只有 shell 自己知道：起它的时候带一小段，打了一行记下这一行，完了记一个退出码，
//! 都在临时文件里。人自己的配置照常读、一个字不改。不认识的 shell、配置里把提示符钩子整个换掉的没有，照旧只说跑完了、
//! 写看到的那个进程；老的 bash（4.4 以前，macOS 自带的）只有退出码。
//! 放到后台的跑完时 shell 停在提示符上，不会自己来记：给它发一个本来谁都不理的信号（SIGURG），听见了才记。
//! 规则同 edith-friday 的 mod codes（远程的由那边记，改了两处一起改）。

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::typed::Typed;

/// 停在提示符上是 Some(None)
pub type On = Option<Option<SystemTime>>;

/// 临时目录叫什么开头
const NAME: &str = "edith-shell-";

/// 一个终端的：放在自己的临时目录里，关了就删。开着的时候锁着里面的 held：程序怎么没的锁都会松，别的看得出这个目录没人要了
pub struct Codes(PathBuf, Option<File>);

/// 起这个 shell 要带的
pub struct Kit {
    pub args: Vec<String>,
    pub env: Option<(String, String)>,
    pub codes: Codes,
}

impl Codes {
    /// 先锁好再放 codes：有 codes 又锁得上的才是没人要的
    fn new(temp: &Path, id: &str) -> Option<Codes> {
        let mut codes = Codes(temp.join(format!("{NAME}{id}")), None);
        #[cfg_attr(windows, allow(unused_mut))]
        let mut maker = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut maker, 0o700);
        maker.create(&codes.0).ok()?;
        let held = codes.0.join("held");
        // 有的网络盘不会锁：当没有
        match File::create(&held).and_then(|f| f.lock().map(|()| f)) {
            Ok(f) => codes.1 = Some(f),
            Err(_) => _ = std::fs::remove_file(held),
        }
        // 有的 shell 只肯往已经有的文件后面接
        ["apart", "codes"].iter().try_for_each(|name| std::fs::write(codes.0.join(name), "")).ok()?;
        Some(codes)
    }

    fn file(&self) -> PathBuf {
        self.0.join("codes")
    }

    /// 删掉。Windows 上 shell 还没走干净时，它开着的文件删不掉、也还会往里写：过一会儿再删
    pub fn clear(&self, times: u32) -> bool {
        gone(&self.0, times)
    }

    /// 记到哪了
    pub fn len(&self) -> u64 {
        self.file().metadata().map_or(0, |m| m.len())
    }

    /// 放到后台的这一组最后那个进程：管道成没成看它。每停到提示符上一回，shell 列一遍
    pub fn last(&self, group: u32) -> Option<i64> {
        last(&std::fs::read_to_string(self.0.join("jobs")).ok()?, group)
    }

    /// 要问的是这几个；写好了再发信号
    pub fn ask(&self, all: &[i64]) {
        let _ = std::fs::write(self.0.join("ask"), all.iter().map(|key| format!("{key}\n")).collect::<String>());
    }

    /// 放到后台的这个成没成：还没说是 None，说了可是说不准是 Some(None)
    pub fn apart(&self, key: i64) -> Option<Option<i32>> {
        apart(&std::fs::read_to_string(self.0.join("apart")).ok()?, key, cfg!(windows))
    }

    /// 是 bash：4.3 以后的停在提示符上时，光收到 SIGURG 不当场理会
    pub fn drowsy(&self) -> bool {
        self.0.join("bashrc").exists()
    }

    /// 从 at 往后头一个
    pub fn after(&self, at: u64) -> Option<i32> {
        std::fs::read_to_string(self.file()).ok()?.get(at as usize..)?.lines().next()?.trim().parse().ok()
    }

    /// 停没停在提示符上：打了还没跑完的，是什么时候打的。外面看得出来的 shell 不说（None）
    pub fn on(&self) -> On {
        let on = std::fs::read(self.0.join("on")).ok()?;
        Some((!on.is_empty()).then(|| self.0.join("typed").metadata().ok()?.modified().ok()).flatten())
    }

    /// 刚打的那一行：since（Unix 秒）以后打的才算。早就打了的是别的命令：shell 换成别的了，没人再记
    pub fn line(&self, since: i64) -> Option<Typed> {
        let path = self.0.join("typed");
        let at = path.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        // 差一两秒是取整的
        if (at.as_secs() as i64) < since - 1 {
            return None;
        }
        let mut text = Vec::new();
        std::fs::File::open(path).ok()?.take(4096).read_to_end(&mut text).ok()?;
        let text = String::from_utf8_lossy(&text);
        if !self.0.join("before").exists() {
            return Typed::of(&text, true);
        }
        // bash 说的是历史里最后一条（「  12  make」）。带问号的和打之前一样：是又打了一遍，还是没记上，分不出来
        let line = text.trim_start_matches('?');
        let said = line.trim_start().trim_start_matches(|c: char| c.is_ascii_digit());
        Typed::of(said.get(2..)?, line.len() == text.len())
    }
}

impl Drop for Codes {
    fn drop(&mut self) {
        self.1 = None;
        if !self.clear(1) {
            let dir = self.0.clone();
            std::thread::spawn(move || gone(&dir, 100));
        }
    }
}

/// jobs 里这一组最后那个进程。zsh、fish：「running:+:12=done:13=running」；bash：「[1]+ 12 Running  make」，管道里后面的各占一行
fn last(jobs: &str, group: u32) -> Option<i64> {
    let mut all: Vec<Vec<i64>> = Vec::new();
    let first = |text: &str| text.split_whitespace().next()?.parse().ok();
    for line in jobs.lines() {
        if let Some((_, rest)) = line.strip_prefix('[').and_then(|l| l.split_once(']')) {
            all.push(first(rest.trim_start_matches(['+', '-'])).into_iter().collect());
        } else if line.starts_with(' ') {
            all.last_mut()?.extend(first(line));
        } else {
            all.push(line.split(':').skip(2).filter_map(|p| p.split_once('=')?.0.parse().ok()).collect());
        }
    }
    all.into_iter().find(|job| job.first() == Some(&(group as i64)))?.pop()
}

/// 一行一个：哪个进程、退出码；后面还有话的是 shell 也不知道。near：PowerShell 记的不是哪个进程，是什么时候起的（毫秒），
/// 进程紧跟着就起来，下一个还没起；每回整个重写，头一行是写的时候（那时还没起的不在里面），还在跑的写「-」
fn apart(said: &str, key: i64, near: bool) -> Option<Option<i32>> {
    let mut all = said.lines().filter_map(|line| line.split_once(' ')).filter_map(|(at, code)| Some((at.parse::<i64>().ok()?, code.trim_end())));
    let code = if near {
        all.next().filter(|(at, _)| *at >= key)?;
        all.filter(|(began, _)| *began <= key + 20).max_by_key(|(began, _)| *began)?.1
    } else {
        all.rfind(|(pid, _)| *pid == key)?.1
    };
    (code != "-").then(|| code.parse().ok())
}

/// 最多试几回，每回隔 50 毫秒
fn gone(dir: &Path, times: u32) -> bool {
    (0..times).any(|n| {
        if n > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
        std::fs::remove_dir_all(dir).is_ok() || !dir.exists()
    })
}

/// 上次闪退、被强行结束、关机时没来得及删的：里面有终端里最后打的那一行原文
pub fn sweep() {
    std::thread::spawn(|| sweep_in(&std::env::temp_dir()));
}

fn sweep_in(temp: &Path) {
    let ours = |e: &std::fs::DirEntry| e.file_name().to_str().is_some_and(|n| n.starts_with(NAME));
    for dir in std::fs::read_dir(temp).into_iter().flatten().flatten().filter(ours).map(|e| e.path()) {
        if own(&dir) && left(&dir) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// 是目录（不是指到别处的），是自己的：Linux 上 /tmp 大家一起用
fn own(dir: &Path) -> bool {
    dir.symlink_metadata().is_ok_and(|m| {
        #[cfg(unix)]
        let mine = std::os::unix::fs::MetadataExt::uid(&m) == unsafe { libc::geteuid() };
        #[cfg(windows)]
        let mine = true;
        mine && m.is_dir()
    })
}

/// 没人要了：锁得上。老版本的没有锁，刚建的还没锁上，说不准：一星期没动过才算
fn left(dir: &Path) -> bool {
    match File::options().write(true).open(dir.join("held")) {
        Ok(held) if dir.join("codes").exists() => held.try_lock().is_ok(),
        _ => {
            let old = |m: std::io::Result<std::fs::Metadata>| m.and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|t| t > Duration::from_secs(7 * 86400)));
            old(dir.metadata()) && std::fs::read_dir(dir).is_ok_and(|mut all| all.all(|e| old(e.and_then(|e| e.metadata()))))
        }
    }
}

/// 出错了：不是 0，也不是人按 Ctrl+C、Ctrl+Z 弄停的（Ctrl+Z 在 macOS 上是 146，Linux 上是 148）、kill 掉的（143）
pub fn failed(code: i32) -> bool {
    ![0, 130, 143, 146, 148, 0xC000013Au32 as i32].contains(&code)
}

/// login：当登录 shell 起
pub fn kit(program: &str, login: bool) -> Option<Kit> {
    make(program, login, std::env::var("ZDOTDIR").ok())
}

/// was：原来就有的 ZDOTDIR
fn make(program: &str, login: bool, was: Option<String>) -> Option<Kit> {
    let name = Path::new(program).file_stem()?.to_str()?.to_lowercase();
    let (temp, id) = (std::env::temp_dir(), crate::proto::new_id());
    let dir = temp.join(format!("{NAME}{id}")).to_str()?.to_string();
    // 我们的那段里 @CODES@ 这样的是哪个文件
    let fill = |script: &str, quoted: &dyn Fn(&str) -> String| {
        let put = |script: String, name: &str| script.replace(&format!("@{}@", name.to_uppercase()), &quoted(&format!("{dir}{}{name}", std::path::MAIN_SEPARATOR)));
        ["codes", "typed", "before", "on", "jobs", "ask", "apart"].into_iter().fold(script.to_string(), put)
    };
    let quoted = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let own = login.then(|| "-l".to_string());
    let (script, args, env) = match name.as_str() {
        "zsh" => {
            // 它先读 ZDOTDIR 里的：读我们的，那里再换回原来的
            let back = was.map_or("unset ZDOTDIR".into(), |was| format!("export ZDOTDIR={}", quoted(&was)));
            (Some((".zshenv", fill(&ZSH.replace("@BACK@", &back), &quoted))), own.into_iter().collect(), Some(("ZDOTDIR".to_string(), dir.clone())))
        }
        "bash" => {
            // 登录的不看 --rcfile：照它登录时的顺序自己读
            let read = if login { BASH_LOGIN } else { "[ ! -r ~/.bashrc ] || . ~/.bashrc" };
            (Some(("bashrc", fill(&BASH.replace("@READ@", read), &quoted))), vec!["--rcfile".into(), format!("{dir}/bashrc")], None)
        }
        "fish" => {
            let quoted = |text: &str| format!("'{}'", text.replace('\\', r"\\").replace('\'', r"\'"));
            (None, own.into_iter().chain(["-C".into(), fill(FISH, &quoted)]).collect(), None)
        }
        "powershell" | "pwsh" => {
            use base64::Engine;
            let quoted = |text: &str| format!("'{}'", text.replace('\'', "''"));
            let script: Vec<u8> = fill(POWERSHELL, &quoted).encode_utf16().flat_map(u16::to_le_bytes).collect();
            let script = base64::engine::general_purpose::STANDARD.encode(script);
            (None, ["-NoLogo", "-NoExit", "-EncodedCommand", &script].map(str::to_string).to_vec(), None)
        }
        _ => return None,
    };
    let codes = Codes::new(&temp, &id)?;
    if let Some((name, script)) = script {
        std::fs::write(codes.0.join(name), script).ok()?;
    }
    Some(Kit { args, env, codes })
}

const ZSH: &str = r#"# EDITH 的终端：打了一行记下是什么，完了记下退出码，好说哪条成没成。你自己的配置照常读
@BACK@
_edith_said() {
  { builtin print -r -- $? >> @CODES@; builtin print -rl -- "${(@v)jobstates}" >| @JOBS@ } 2>/dev/null
}
_edith_typed() {
  { builtin print -rn -- "${1##[[:space:]]*}" >| @TYPED@ } 2>/dev/null
}
# 问放到后台的成没成。在里面一层问：问过一次就没了，你自己的 wait 还要用
_edith_asked() {
  setopt localoptions no_xtrace
  local p s c
  while builtin read -r p; do
    s=$(builtin wait $p 2>&1) && c=0 || c=$?
    builtin print -r -- "$p $c$s"
  done < @ASK@ >> @APART@
}
trap '{ _edith_asked } 2>/dev/null' URG
precmd_functions=(_edith_said $precmd_functions)
preexec_functions=(_edith_typed $preexec_functions)
[[ ! -r ${ZDOTDIR-$HOME}/.zshenv ]] || source ${ZDOTDIR-$HOME}/.zshenv
"#;

/// 里面再开的 bash 不记（set -a 会把函数也传下去）。PS0 是打了一行、还没跑的时候。
/// 问放到后台的那句（URG）里只有定义函数、没有命令：有命令就会惊动人自己的 DEBUG 陷阱。4.3 以后的停在提示符上时，
/// 要 readline 自己也管的信号（WINCH）才叫得醒它，还得有人接：有放到后台的时候接一下，什么也不做。
/// 有人接了，拖窗口就会打断 wait，所以 wait 的时候不接
const BASH: &str = r#"# EDITH 的终端：打了一行记下是什么，完了记下退出码，好说哪条成没成。你自己的配置照常读
@READ@
_edith_pid=$$ _edith_ask=@ASK@ _edith_apart=@APART@
_edith_said() {
  local code=$?
  [ $$ != "$_edith_pid" ] || {
    builtin echo $code >>@CODES@; HISTTIMEFORMAT= builtin history 1 >|@BEFORE@
    builtin jobs -p >|@JOBS@
    [ ! -s @JOBS@ ] || {
      builtin echo "$(builtin jobs -l)" >|@JOBS@
      [ $BASH_VERSINFO -lt 4 ] || [ -n "$(builtin trap -p WINCH)" ] || builtin trap '_edith_none() { :; }' WINCH
    }
  }
  return $code
}
[ $BASH_VERSINFO -lt 4 ] || [ "$(builtin type -t wait)" != builtin ] || function wait {
  [[ $$ != "$_edith_pid" || $(builtin trap -p WINCH) != *_edith_none* ]] || builtin trap - WINCH
  builtin wait "$@"
}
builtin trap '{ _edith_none() { :; }; } 2>/dev/null <<<"$({ set +x; } 2>/dev/null
  while builtin read -r p; do s=$(builtin wait "$p" 2>&1) && c=0 || c=$?; builtin echo "$p $c$s"; done <"$_edith_ask" >>"$_edith_apart")"' URG
_edith_typed() {
  [ $$ = "$_edith_pid" ] || return
  local line=$(HISTTIMEFORMAT= builtin history 1)
  [ "$line" != "$(<@BEFORE@)" ] || line=?$line
  builtin printf %s "$line" >|@TYPED@
}
{ PS0='$({ _edith_typed; } 2>/dev/null)'${PS0-}; } 2>/dev/null
{ PROMPT_COMMAND="{ _edith_said; } 2>/dev/null"${PROMPT_COMMAND:+$'\n'$PROMPT_COMMAND}; } 2>/dev/null
"#;

const BASH_LOGIN: &str = r#"[ ! -r /etc/profile ] || . /etc/profile
if [ -r ~/.bash_profile ]; then . ~/.bash_profile
elif [ -r ~/.bash_login ]; then . ~/.bash_login
elif [ -r ~/.profile ]; then . ~/.profile
fi"#;

/// 放到后台的，最后那个进程完了它会说一声，不用问。没等到我们听就完了的（管道里前面的还在跑）漏了：整个完了再听一回，它马上就说
const FISH: &str = "function _edith_hear
  function _edith_over_$argv[1] --on-process-exit $argv[1]
    functions -e _edith_over_$argv[2]
    test -w @CODES@; and echo $argv[2..3] >>@APART@
  end
end
function _edith_said --on-event fish_postexec
  set -l code $status
  test -w @CODES@; or return
  echo $code >>@CODES@
  set -l all
  for g in (jobs -g)
    set -l p (jobs -p $g)
    set -a all ::(string join =: $p)=
    functions -q _edith_end_$p[-1]; and continue
    _edith_hear $p[-1]
    function _edith_end_$p[-1] --on-job-exit $p[-1] --inherit-variable p
      functions -e _edith_end_$p[-1]
      functions -q _edith_over_$p[-1]; and _edith_hear $p[-1]
    end
  end
  printf '%s\\n' $all >@JOBS@
end
function _edith_typed --on-event fish_preexec; test -w @CODES@; and string match -rv '^\\s' -- \"$argv[1]\" >@TYPED@; end";

/// $? 说没成、退出码又是 0 的说不准：写个问号，当不知道。用别名接在 prompt、读一行的那个函数前面：配置重读一遍、
/// PSReadLine 重新载入会把同名的函数换掉，换不掉别名。Windows 上从外面看不出停没停在提示符上，它自己说：on 是空的在等人打字，
/// 有字在跑；没有这个文件（没有 PSReadLine）说不出来，照旧看它有没有子进程。
/// Start-Job 的没做成（Failed）才说得准；做完了的里头那条命令成没成它也不知道，写问号。停在提示符上时它自己说变了没有
/// （不用 OnIdle：打了一半字的时候新的 PSReadLine 不给）
const POWERSHELL: &str = r#"function global:_edith_prompt {
  $ok = $global:?
  $code = if ($ok) { 0 } elseif ($global:LASTEXITCODE) { $global:LASTEXITCODE } else { '?' }
  try { [IO.File]::Delete(@ON@) } catch {}
  Add-Content -LiteralPath @CODES@ -Value $code -ErrorAction Ignore
  _edith_jobs
  if (!$ok) { Write-Error '-' -ErrorAction Ignore }
  & $function:prompt
}
function global:_edith_jobs {
  $all = @(Get-Job | Where-Object PSJobTypeName -eq BackgroundJob)
  if (!$all) { return }
  $on = @($all | Where-Object State -eq Running)
  $on | Where-Object { $global:_edith_on -notcontains $_.InstanceId } | ForEach-Object {
    $null = Register-ObjectEvent $_ StateChanged -SupportEvent -Action {
      _edith_jobs
      if ($Sender.PSEndTime) { Unregister-Event -SubscriptionId $EventSubscriber.SubscriptionId -Force }
    }
  }
  $global:_edith_on = @($on | ForEach-Object InstanceId)
  $said = @("$([DateTimeOffset]::Now.ToUnixTimeMilliseconds()) now") + @($all | Where-Object PSBeginTime | ForEach-Object {
    "$(([DateTimeOffset]$_.PSBeginTime).ToUnixTimeMilliseconds()) $(switch ($_.State) { Failed { 1 } Stopped { 130 } Completed { '?' } default { '-' } })"
  })
  try { [IO.File]::WriteAllLines(@APART@, [string[]]$said) } catch {}
}
Set-Alias prompt _edith_prompt -Scope Global
if ($function:PSConsoleHostReadLine) {
  function global:_edith_read {
    $ok = $global:?
    if (!$function:PSConsoleHostReadLine) { return }
    try { [IO.File]::WriteAllText(@ON@, '') } catch {}
    if (!$ok) { Write-Error '-' -ErrorAction Ignore }
    $line = & $function:PSConsoleHostReadLine
    try { [IO.File]::WriteAllText(@TYPED@, $line); [IO.File]::WriteAllText(@ON@, '1') } catch {}
    $line
  }
  Set-Alias PSConsoleHostReadLine _edith_read -Scope Global
}"#;

#[cfg(all(test, unix))]
mod tests {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    use alacritty_terminal::event::WindowSize;
    use alacritty_terminal::tty::{self, Options, Shell};

    use super::*;

    /// 在一个只有这几个配置文件的家目录里起一个，一行行打进去。回：记下的退出码、打的各行、屏幕上的字
    fn run(program: &str, login: bool, zdotdir: Option<&str>, files: &[(&str, &str)], lines: &[&str]) -> (Vec<i32>, Vec<Option<Typed>>, String) {
        let home = std::env::temp_dir().join(format!("edith-codes-{}", crate::proto::new_id()));
        for (name, text) in [("cfg/x", "")].iter().chain(files) {
            let path = home.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let was = zdotdir.map(|d| home.join(d).to_str().unwrap().to_string());
        let kit = make(program, login, was.clone()).unwrap();
        let mut env: std::collections::HashMap<String, String> = [("HOME", home.to_str().unwrap()), ("PS1", "$ "), ("LC_ALL", "C"), ("TERM", "xterm-256color"), ("skip_global_compinit", "1"), ("XDG_CONFIG_HOME", home.join(".config").to_str().unwrap())].map(|(k, v)| (k.into(), v.into())).into();
        env.extend(was.map(|w| ("ZDOTDIR".into(), w)));
        env.extend(kit.env.clone());
        let options = Options { shell: Some(Shell::new(program.into(), kit.args.clone())), working_directory: Some(home.clone()), env, ..Default::default() };
        let pty = tty::new(&options, WindowSize { num_lines: 24, num_cols: 200, cell_width: 1, cell_height: 1 }, 0).unwrap();
        let mut put = pty.file().try_clone().unwrap();
        let (mut text, mut typed, mut kept) = (Vec::new(), Vec::new(), false);
        // 读一口；没了是 false
        let (mut answer, mut buf) = (pty.file().try_clone().unwrap(), [0; 4096]);
        let mut read = |text: &mut Vec<u8>| {
            match pty.file().read(&mut buf) {
                Ok(n) if n > 0 => {
                    text.extend(&buf[..n]);
                    // fish 4 问是什么终端，不答它要等两秒
                    if [&b"\x1b[c"[..], b"\x1b[0c"].iter().any(|ask| buf[..n].windows(ask.len()).any(|w| w == *ask)) {
                        let _ = answer.write_all(b"\x1b[?6c");
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                _ => return false,
            }
            true
        };
        // fish 打过一行才开始记
        if program.ends_with("fish") {
            put.write_all(b"true\r").unwrap();
        }
        // 头一个提示符也记一个；做完一行记一个，再打下一行
        for n in 0..=lines.len() + 1 {
            let start = Instant::now();
            // 退出的那回一直读到它走：输出没人读，它退不掉
            while (codes(&kit).len() <= n || n > lines.len()) && start.elapsed() < Duration::from_secs(20) && read(&mut text) {}
            if (1..=lines.len()).contains(&n) {
                typed.push(kit.codes.line(0));
                kept |= !program.ends_with("bash") && std::fs::read_to_string(kit.codes.0.join("typed")).unwrap().starts_with(' ');
            }
            let mut line = *lines.get(n).unwrap_or(&"exit");
            // 里面再开一层 fish 的，等它起来再打：4 一起来先把早打的字丢掉
            if let Some((open, then)) = line.split_once(" -i\r").filter(|_| program.ends_with("fish")) {
                let (had, start) = (text.len(), Instant::now());
                let _ = write!(put, "{open} -i\r");
                let up = |text: &[u8]| String::from_utf8_lossy(&text[had..]).rsplit_once("Welcome to fish").is_some_and(|(_, then)| then.contains("> "));
                while !up(&text) && start.elapsed() < Duration::from_secs(20) && read(&mut text) {}
                line = then;
            }
            let _ = write!(put, "{line}\r");
        }
        let all = codes(&kit);
        let dir = kit.codes.0.clone();
        drop((pty, kit));
        assert!(!dir.exists());
        assert!(!kept, "空格开头的，文件里也不留");
        let _ = std::fs::remove_dir_all(home);
        (all, typed, String::from_utf8_lossy(&text).into_owned())
    }

    fn codes(kit: &Kit) -> Vec<i32> {
        std::fs::read_to_string(kit.codes.file()).unwrap().lines().map(|l| l.parse().unwrap()).collect()
    }

    /// 各种配置都照常、都记得下来
    #[test]
    fn shells_say_how_it_went() {
        let mine = "my() { builtin echo \"我看到 $?\"; }\n";
        let zsh = format!("{mine}precmd_functions+=(my)\nprint() {{ echo 坏了; }}\nsetopt noclobber ksh_arrays hist_ignore_space\n");
        let bash = |more: &str| format!("{mine}PROMPT_COMMAND=${{PROMPT_COMMAND-my}}\nalias echo='printf 坏了'\n{more}\n");
        let (plain, strict, passing) = (bash(""), bash("set -u -o noclobber\nHISTCONTROL=ignoreboth"), bash("set -a"));
        let wrong = "echo 不该读\n";
        type Case<'a> = (&'a str, bool, Option<&'a str>, &'a [(&'a str, &'a str)]);
        let cases: [Case; 7] = [
            ("/bin/zsh", true, None, &[(".zshrc", &zsh)]),
            // 配置放在别处的两种：.zshenv 里换的，本来就在环境里的
            ("/bin/zsh", false, None, &[(".zshenv", "export ZDOTDIR=$HOME/cfg\n"), ("cfg/.zshrc", &zsh), (".zshrc", wrong)]),
            ("/bin/zsh", false, Some("cfg"), &[("cfg/.zshenv", "FOO=1\n"), ("cfg/.zshrc", &zsh), (".zshenv", wrong)]),
            ("/bin/bash", true, None, &[(".bash_profile", &strict), (".profile", wrong)]),
            ("/bin/bash", false, None, &[(".bashrc", &plain), (".bash_profile", wrong)]),
            // 什么都往下传的
            ("/bin/bash", false, None, &[(".bashrc", &passing)]),
            ("/usr/bin/fish", true, None, &[(".config/fish/config.fish", "function my --on-event fish_postexec; echo \"我看到 $status\"; end\n")]),
        ];
        for (n, (program, login, zdotdir, files)) in cases.into_iter().enumerate().filter(|(_, c)| Path::new(c.0).exists()) {
            // 里面再开一层的不混进来；环境里什么都不留
            let inside = format!("{program} -i\rexit 9");
            // 老的 fish 不认 $(…)
            let (left, status) = if program.ends_with("fish") { ("printf 'left-%s' (env | grep -c edith-shell)", "status") } else { ("printf 'left-%s' $(env | grep -c edith-shell)", "?") };
            let still = format!("builtin echo \"still ${status}\"");
            let lines = ["false", &still, "sh -c 'exit 3'", &inside, left, "sleep 0.1; sh -c 'exit 7'", "set -x; true", "false", "false", " true", "true 'a\rb'"];
            let (all, typed, text) = run(program, login, zdotdir, files, &lines);
            assert_eq!(all.get(1..12), Some(&[1, 0, 3, 9, 0, 7, 0, 1, 1, 0, 0][..]), "第 {n} 种 {all:?}\n{text}");
            assert!(["我看到 1", "我看到 3", "我看到 7", "still 1"].iter().all(|w| text.contains(w)) && (n == 5 || text.contains("left-0")), "第 {n} 种\n{text}");
            // 打了什么。老的 bash 说不出来；空格开头的不写；又开了一层的由里面的说
            let old = program.ends_with("bash") && crate::net::output(std::process::Command::new(program).args(["-c", "[ $BASH_VERSINFO -lt 4 ] || [ $BASH_VERSINFO = 4 -a ${BASH_VERSINFO[1]} -lt 4 ]"])).unwrap().status.success();
            let same = n == 3;
            let want = |n: usize| match lines[n] {
                _ if old || n == 3 => None,
                // 和上一条一样的、没记进历史的：bash 分不出来，看着是上一条
                "false" if n == 8 => Some(("false".to_string(), !same)),
                " true" => same.then(|| ("false".to_string(), false)),
                line => Some((line.replace('\r', " "), true)),
            };
            assert_eq!(typed.into_iter().map(|t| t.map(|t| (t.line, t.sure))).collect::<Vec<_>>(), (0..lines.len()).map(want).collect::<Vec<_>>(), "第 {n} 种\n{text}");
            // 开着 set -x 也看不到我们的那几行
            assert!(["坏了\r", "不该读", "_edith"].iter().all(|w| !text.contains(w)), "第 {n} 种\n{text}");
        }
        assert!(kit("/bin/dash", false).is_none() && kit("C:\\cmd.exe", false).is_none());
        // 早就打了的那一行不是在跑的这条
        let kit = make("/bin/zsh", false, None).unwrap();
        assert!(kit.codes.line(0).is_none());
        std::fs::write(kit.codes.0.join("typed"), "make").unwrap();
        assert!(kit.codes.line(crate::usage::now()).is_some() && kit.codes.line(crate::usage::now() + 5).is_none());
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// 原来的提示符拿到的 $?、$LASTEXITCODE 和没包的时候一样；说不准的写问号
    #[test]
    fn powershell_says_how_it_went() {
        use base64::Engine;
        assert!(*crate::net::POWERSHELL);
        let kit = make("C:\\x\\PowerShell.exe", false, None).unwrap();
        let script: Vec<u16> = base64::engine::general_purpose::STANDARD.decode(&kit.args[3]).unwrap().chunks(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        let script = format!(
            "function prompt {{ \"saw $? $LASTEXITCODE\" }}\n{}\ncmd /c exit 3; prompt\ncmd /c exit 0; prompt\nGet-Item no-such -ErrorAction SilentlyContinue; prompt\ncmd /c exit 5; Get-Date > $null; prompt",
            String::from_utf16(&script).unwrap()
        );
        let out = crate::net::output(std::process::Command::new("powershell").args(["-NoProfile", "-Command", &script])).unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        assert_eq!(said.lines().collect::<Vec<_>>(), ["saw False 3", "saw True 0", "saw False 0", "saw True 5"]);
        let told = std::fs::read_to_string(kit.codes.file()).unwrap();
        assert_eq!(told.lines().collect::<Vec<_>>(), ["3", "0", "?", "0"]);
        assert_eq!((kit.codes.after(0), kit.codes.after(3), kit.codes.after(6), kit.codes.after(kit.codes.len())), (Some(3), Some(0), None, None));
    }
}

#[cfg(test)]
mod left_tests {
    use super::*;

    #[test]
    fn reads_what_shells_say_of_the_ones_behind() {
        let zsh = "running:+:30352=done:30353=running\nsuspended:-:41=suspended\n\n";
        let bash = "[1]   512 Done                    sleep 1\n     513 Running                 | sh -c 'x: 9=1' &\n[2]-  600 Running                 make &\n[13]+ 700 Stopped (signal)        vim\n";
        let fish = "::12=:13=:14=\n::20=\n";
        let all = [(zsh, 30352, Some(30353)), (zsh, 41, Some(41)), (zsh, 30353, None), (bash, 512, Some(513)), (bash, 600, Some(600)), (bash, 700, Some(700)), (bash, 9, None), (fish, 12, Some(14)), (fish, 20, Some(20)), ("", 1, None), (" 5 x", 5, None)];
        for (jobs, group, want) in all {
            assert_eq!(last(jobs, group), want, "{jobs} {group}");
        }
        // 说不准的有话跟在后面；同一个号又用了一回的看后一回
        let said = "12 0\n13 5\n14 127pid 14 is not a child of this shell\n12 3\n";
        assert_eq!([12, 13, 14, 15].map(|key| apart(said, key, false)), [Some(Some(3)), Some(Some(5)), Some(None), None]);
        // PowerShell：时候对得上的那个；还在跑的、写的时候还没起的，都还没说
        let said = "9000 now\r\n1000 1\r\n5000 ?\r\n7000 -\r\n";
        assert_eq!([900, 1060, 4990, 5080, 7050, 9500].map(|key| apart(said, key, true)), [None, Some(Some(1)), Some(None), Some(None), None, None]);
        assert_eq!((apart("", 5, true), apart("9 now", 5, true), apart("9 now\n1 0\n", 15, true)), (None, None, None));
    }

    /// 别的程序还开着的、刚建的、说不准的不动；没人要的删掉，它自己关的时候也删
    #[test]
    fn sweeps_what_was_left() {
        let temp = std::env::temp_dir().join(format!("edith-sweep-{}", crate::proto::new_id()));
        // 不是我们的：样子一样也不动
        std::fs::create_dir_all(temp.join("other")).unwrap();
        ["held", "codes"].iter().for_each(|name| std::fs::write(temp.join("other").join(name), "").unwrap());
        let there = || {
            let mut all: Vec<String> = std::fs::read_dir(&temp).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            all.sort();
            all.iter().map(|n| n.trim_start_matches(NAME).to_string()).collect::<Vec<_>>()
        };
        let live = Codes::new(&temp, "live").unwrap();
        // 程序没了：锁松了，目录还在
        let mut gone = Codes::new(&temp, "gone").unwrap();
        std::fs::write(gone.0.join("typed"), "deploy --password abc").unwrap();
        gone.1 = None;
        std::mem::forget(gone);
        // 老版本的：没有锁
        let long = SystemTime::now() - Duration::from_secs(8 * 86400);
        for (name, files, all) in [("old", &["codes", "typed"][..], true), ("odd", &["codes", "typed"], false), ("new", &["codes"], false), ("making", &["held"], false), ("bare", &[], false)] {
            let dir = temp.join(format!("{NAME}{name}"));
            std::fs::create_dir(&dir).unwrap();
            for (n, file) in files.iter().enumerate() {
                let f = File::create(dir.join(file)).unwrap();
                // odd 的只有头一个是老的：还在用
                if all || name == "odd" && n == 0 {
                    f.set_modified(long).unwrap();
                }
            }
            age(&dir, if all || name == "odd" { long } else { SystemTime::now() });
        }
        std::fs::write(temp.join(format!("{NAME}file")), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(temp.join("other"), temp.join(format!("{NAME}link"))).unwrap();
        let link = if cfg!(unix) { &["link"][..] } else { &[] };
        // 别的测试正好在起子进程的那一下，锁跟着过去了，会锁不上
        for _ in 0..50 {
            sweep_in(&temp);
            if !there().contains(&"gone".into()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let kept = |all: &[&str]| {
            let mut all: Vec<&str> = all.iter().chain(link).copied().collect();
            all.sort_by_key(|n| if *n == "other" { n.to_string() } else { format!("{NAME}{n}") });
            all.into_iter().map(str::to_string).collect::<Vec<_>>()
        };
        assert_eq!(there(), kept(&["bare", "file", "live", "making", "new", "odd", "other"]));
        assert!(live.file().exists());
        drop(live);
        assert_eq!(there(), kept(&["bare", "file", "making", "new", "odd", "other"]));
        std::fs::remove_dir_all(temp).unwrap();
    }

    /// 目录自己的时刻
    fn age(dir: &Path, at: SystemTime) {
        let mut how = File::options();
        #[cfg(unix)]
        how.read(true);
        // 打开目录、改时刻要这两样（FILE_FLAG_BACKUP_SEMANTICS、FILE_WRITE_ATTRIBUTES）
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(std::os::windows::fs::OpenOptionsExt::access_mode(&mut how, 0x100), 0x0200_0000);
        how.open(dir).unwrap().set_modified(at).unwrap();
    }
}
