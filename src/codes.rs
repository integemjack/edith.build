//! 终端里的命令成没成，只有 shell 自己知道：起它的时候带一小段，每条命令完了往临时文件里记一个退出码。
//! 人自己的配置照常读、一个字不改。不认识的 shell、配置里把提示符钩子整个换掉的没有，照旧只说跑完了。
//! 规则同 edith-friday 的 mod codes（远程的由那边记，改了两处一起改）。

use std::path::{Path, PathBuf};

/// 一个终端的：放在自己的临时目录里，关了就删
pub struct Codes(PathBuf);

/// 起这个 shell 要带的
pub struct Kit {
    pub args: Vec<String>,
    pub env: Option<(String, String)>,
    pub codes: Codes,
}

impl Codes {
    fn file(&self) -> PathBuf {
        self.0.join("codes")
    }

    /// 记到哪了
    pub fn len(&self) -> u64 {
        self.file().metadata().map_or(0, |m| m.len())
    }

    /// 从 at 往后头一个
    pub fn after(&self, at: u64) -> Option<i32> {
        std::fs::read_to_string(self.file()).ok()?.get(at as usize..)?.lines().next()?.trim().parse().ok()
    }
}

impl Drop for Codes {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 出错了：不是 0，也不是人按 Ctrl+C、Ctrl+Z 弄停的（Ctrl+Z 在 macOS 上是 146，Linux 上是 148）
pub fn failed(code: i32) -> bool {
    ![0, 130, 146, 148, 0xC000013Au32 as i32].contains(&code)
}

/// login：当登录 shell 起
pub fn kit(program: &str, login: bool) -> Option<Kit> {
    make(program, login, std::env::var("ZDOTDIR").ok())
}

/// was：原来就有的 ZDOTDIR
fn make(program: &str, login: bool, was: Option<String>) -> Option<Kit> {
    let name = Path::new(program).file_stem()?.to_str()?.to_lowercase();
    let codes = Codes(std::env::temp_dir().join(format!("edith-shell-{}", crate::proto::new_id())));
    let dir = codes.0.to_str()?.to_string();
    let file = codes.file().to_str()?.to_string();
    let quoted = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let own = login.then(|| "-l".to_string());
    let (script, args, env) = match name.as_str() {
        "zsh" => {
            // 它先读 ZDOTDIR 里的：读我们的，那里再换回原来的
            let back = was.map_or("unset ZDOTDIR".into(), |was| format!("export ZDOTDIR={}", quoted(&was)));
            (Some((".zshenv", ZSH.replace("@BACK@", &back))), own.into_iter().collect(), Some(("ZDOTDIR".to_string(), dir)))
        }
        "bash" => {
            // 登录的不看 --rcfile：照它登录时的顺序自己读
            let read = if login { BASH_LOGIN } else { "[ ! -r ~/.bashrc ] || . ~/.bashrc" };
            (Some(("bashrc", BASH.replace("@READ@", read))), vec!["--rcfile".into(), format!("{dir}/bashrc")], None)
        }
        "fish" => {
            let file = file.replace('\\', r"\\").replace('\'', r"\'");
            (None, own.into_iter().chain(["-C".into(), FISH.replace("@FILE@", &format!("'{file}'"))]).collect(), None)
        }
        "powershell" | "pwsh" => {
            use base64::Engine;
            let script: Vec<u8> = POWERSHELL.replace("@FILE@", &format!("'{}'", file.replace('\'', "''"))).encode_utf16().flat_map(u16::to_le_bytes).collect();
            let script = base64::engine::general_purpose::STANDARD.encode(script);
            (None, ["-NoLogo", "-NoExit", "-EncodedCommand", &script].map(str::to_string).to_vec(), None)
        }
        _ => return None,
    };
    #[cfg_attr(windows, allow(unused_mut))]
    let mut maker = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut maker, 0o700);
    maker.create(&codes.0).ok()?;
    std::fs::write(codes.file(), "").ok()?;
    if let Some((name, script)) = script {
        std::fs::write(codes.0.join(name), script.replace("@FILE@", &quoted(&file))).ok()?;
    }
    Some(Kit { args, env, codes })
}

const ZSH: &str = r#"# EDITH 的终端：每条命令完了记一下退出码，好说它成没成。你自己的配置照常读
@BACK@
_edith_said() {
  { builtin print -r -- $? >> @FILE@ } 2>/dev/null
}
precmd_functions=(_edith_said $precmd_functions)
[[ ! -r ${ZDOTDIR-$HOME}/.zshenv ]] || source ${ZDOTDIR-$HOME}/.zshenv
"#;

/// 里面再开的 bash 不记（set -a 会把函数也传下去）
const BASH: &str = r#"# EDITH 的终端：每条命令完了记一下退出码，好说它成没成。你自己的配置照常读
@READ@
_edith_pid=$$
_edith_said() {
  local code=$?
  [ $$ != "$_edith_pid" ] || builtin echo $code >>@FILE@
  return $code
}
{ PROMPT_COMMAND="{ _edith_said; } 2>/dev/null"${PROMPT_COMMAND:+$'\n'$PROMPT_COMMAND}; } 2>/dev/null
"#;

const BASH_LOGIN: &str = r#"[ ! -r /etc/profile ] || . /etc/profile
if [ -r ~/.bash_profile ]; then . ~/.bash_profile
elif [ -r ~/.bash_login ]; then . ~/.bash_login
elif [ -r ~/.profile ]; then . ~/.profile
fi"#;

const FISH: &str = "function _edith_said --on-event fish_postexec; set -l code $status; test -w @FILE@; and echo $code >>@FILE@; end";

/// $? 说没成、退出码又是 0 的说不准：写个问号，当不知道
const POWERSHELL: &str = r#"$global:_edith_prompt = $function:prompt
function global:prompt {
  $ok = $global:?
  $code = if ($ok) { 0 } elseif ($global:LASTEXITCODE) { $global:LASTEXITCODE } else { '?' }
  Add-Content -LiteralPath @FILE@ -Value $code -ErrorAction Ignore
  if (!$ok) { Write-Error '-' -ErrorAction Ignore }
  & $global:_edith_prompt
}"#;

#[cfg(all(test, unix))]
mod tests {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    use alacritty_terminal::event::WindowSize;
    use alacritty_terminal::tty::{self, Options, Shell};

    use super::*;

    /// 在一个只有这几个配置文件的家目录里起一个，一行行打进去。回：记下的退出码、屏幕上的字
    fn run(program: &str, login: bool, zdotdir: Option<&str>, files: &[(&str, &str)], lines: &[&str]) -> (Vec<i32>, String) {
        let home = std::env::temp_dir().join(format!("edith-codes-{}", crate::proto::new_id()));
        for (name, text) in [("cfg/x", "")].iter().chain(files) {
            let path = home.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let was = zdotdir.map(|d| home.join(d).to_str().unwrap().to_string());
        let kit = make(program, login, was.clone()).unwrap();
        let mut env: std::collections::HashMap<String, String> = [("HOME", home.to_str().unwrap()), ("PS1", "$ "), ("LC_ALL", "C"), ("skip_global_compinit", "1"), ("XDG_CONFIG_HOME", home.join(".config").to_str().unwrap())].map(|(k, v)| (k.into(), v.into())).into();
        env.extend(was.map(|w| ("ZDOTDIR".into(), w)));
        env.extend(kit.env.clone());
        let options = Options { shell: Some(Shell::new(program.into(), kit.args.clone())), working_directory: Some(home.clone()), env, ..Default::default() };
        let pty = tty::new(&options, WindowSize { num_lines: 24, num_cols: 200, cell_width: 1, cell_height: 1 }, 0).unwrap();
        let mut put = pty.file().try_clone().unwrap();
        let (mut text, mut buf) = (Vec::new(), [0; 4096]);
        // fish 打过一行才开始记
        if program.ends_with("fish") {
            put.write_all(b"true\r").unwrap();
        }
        // 头一个提示符也记一个；做完一行记一个，再打下一行
        for n in 0..=lines.len() + 1 {
            let start = Instant::now();
            // 退出的那回一直读到它走：输出没人读，它退不掉
            while (codes(&kit).len() <= n || n > lines.len()) && start.elapsed() < Duration::from_secs(20) {
                match pty.file().read(&mut buf) {
                    Ok(n) if n > 0 => text.extend(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                    _ => break,
                }
            }
            let _ = write!(put, "{}\r", lines.get(n).unwrap_or(&"exit"));
        }
        let all = codes(&kit);
        let dir = kit.codes.0.clone();
        drop((pty, kit));
        assert!(!dir.exists());
        let _ = std::fs::remove_dir_all(home);
        (all, String::from_utf8_lossy(&text).into_owned())
    }

    fn codes(kit: &Kit) -> Vec<i32> {
        std::fs::read_to_string(kit.codes.file()).unwrap().lines().map(|l| l.parse().unwrap()).collect()
    }

    /// 各种配置都照常、都记得下来
    #[test]
    fn shells_say_how_it_went() {
        let mine = "my() { builtin echo \"我看到 $?\"; }\n";
        let zsh = format!("{mine}precmd_functions+=(my)\nprint() {{ echo 坏了; }}\nsetopt noclobber ksh_arrays\n");
        let bash = |more: &str| format!("{mine}PROMPT_COMMAND=${{PROMPT_COMMAND-my}}\nalias echo='printf 坏了'\n{more}\n");
        let (plain, strict, passing) = (bash(""), bash("set -u -o noclobber"), bash("set -a"));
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
            let left = "printf 'left-%s' $(env | grep -c edith-shell)";
            let (all, text) = run(program, login, zdotdir, files, &["false", "true", "sh -c 'exit 3'", &inside, left, "sleep 0.1; sh -c 'exit 7'", "set -x; true", "false"]);
            assert_eq!(all[1..9], [1, 0, 3, 9, 0, 7, 0, 1], "第 {n} 种\n{text}");
            assert!(["我看到 1", "我看到 3", "我看到 7"].iter().all(|w| text.contains(w)) && (n == 5 || text.contains("left-0")), "第 {n} 种\n{text}");
            // 开着 set -x 也看不到我们的那几行
            assert!(["坏了\r", "不该读", "_edith"].iter().all(|w| !text.contains(w)), "第 {n} 种\n{text}");
        }
        assert!(kit("/bin/dash", false).is_none() && kit("C:\\cmd.exe", false).is_none());
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// 原来的提示符拿到的 $?、$LASTEXITCODE 和没包的时候一样；说不准的写问号
    #[test]
    fn powershell_says_how_it_went() {
        use base64::Engine;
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
