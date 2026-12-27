//! 那台机器不认这台电脑的密钥：用密码登录一次，把公钥放过去，以后就不用密码了（同 Friday 的 RemoteKeySetup）。
//! 密码只在内存里、只交给这一次的 ssh：ssh 要密码时跑 SSH_ASKPASS 指着的程序，指的就是我们自己，从环境变量里念给它。

use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::composer::Composer;
use crate::gfx::Quad;
use crate::pages::{Kind, Page};
use crate::far::{HELLO, Script};
use crate::machines::{self, Machine};
use crate::{install, look, net, wrap, Hit, State, UserEvent, NO_CLIP};

const SECRET: &str = "EDITH_ASKPASS";

/// 是 ssh 来要密码的：念给它，回 true（main 一开头就看）
pub fn answer_ssh() -> bool {
    let Ok(password) = std::env::var(SECRET) else { return false };
    println!("{password}");
    true
}

/// 带着密码跑 ssh 要的环境
pub fn envs(password: &str) -> Vec<(String, String)> {
    let me = std::env::current_exe().unwrap_or_default().to_string_lossy().into_owned();
    // 老的 ssh 没有 DISPLAY 就不问 SSH_ASKPASS
    let display = std::env::var("DISPLAY").unwrap_or_else(|_| ":0".into());
    [("SSH_ASKPASS", me.as_str()), ("SSH_ASKPASS_REQUIRE", "force"), ("DISPLAY", &display), (SECRET, password)].map(|(k, v)| (k.into(), v.into())).to_vec()
}

/// 公钥从标准输入读进去
pub const PUT_KEY: Script = Script {
    sh: r#"umask 077
fail() { echo "EDITH-SETUP fail $1"; exit 1; }
f="$HOME/.ssh/authorized_keys"
mkdir -p "$HOME/.ssh" && touch "$f" || fail "写不了 ~/.ssh"
k="$(cat)"; [ -n "$k" ] || fail "没收到公钥"
if ! grep -qxF "$k" "$f"; then
  [ -s "$f" ] && [ -n "$(tail -c 1 "$f")" ] && echo >> "$f"
  printf "%s\n" "$k" >> "$f" || fail "写不进 ~/.ssh/authorized_keys"
fi
chmod 700 "$HOME/.ssh"; chmod 600 "$f"
echo "EDITH-SETUP installed key"
exit 0"#,
    // 管理员的密钥 Windows 只认 ProgramData 里那一份，还要求别人都碰不到它
    windows: r#"$k = (Hear).ReadToEnd().Trim(); if (-not $k) { Fail '没收到公钥' }
$admin = [bool]((whoami /groups) -match 'S-1-5-32-544')
$f = if ($admin) { Join-Path $env:ProgramData 'ssh\administrators_authorized_keys' } else { Join-Path $env:USERPROFILE '.ssh\authorized_keys' }
try {
  New-Item -ItemType Directory -Force -Path (Split-Path $f) -ErrorAction Stop | Out-Null
  $t = ''; if (Test-Path -LiteralPath $f) { $t = [IO.File]::ReadAllText($f) }
  if (@($t -split '\r?\n' | ForEach-Object { $_.Trim() }) -notcontains $k) {
    if ($t -and -not $t.EndsWith("`n")) { $t += "`r`n" }
    [IO.File]::WriteAllText($f, "$t$k`r`n", (New-Object Text.UTF8Encoding $false))
  }
  if ($admin) { icacls.exe $f /inheritance:r /grant '*S-1-5-32-544:F' /grant '*S-1-5-18:F' | Out-Null }
} catch { Fail "写不进 ${f}：$_" }
Say 'installed key'
exit 0"#,
};

/// 连那台时 ssh 会用哪把密钥：设置里写了的、平常的那几把里挑有公钥的；一把都没有就生成一把
fn key_file(to: &Machine, home: &Path) -> Result<PathBuf, String> {
    let told = net::command(install::program()).arg("-G").args(to.to()).stdin(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let usual = home.join(".ssh/id_ed25519");
    let mut all: Vec<PathBuf> = told
        .lines()
        .filter_map(|l| l.strip_prefix("identityfile "))
        .map(|f| f.strip_prefix("~/").map_or_else(|| PathBuf::from(f), |rest| home.join(rest)))
        .collect();
    if all.is_empty() {
        all.push(usual.clone());
    }
    let public = |key: &Path| PathBuf::from(format!("{}.pub", key.display()));
    if let Some(key) = all.iter().find(|k| k.is_file() && public(k).is_file()) {
        return Ok(public(key));
    }
    let new = if all.contains(&usual) { &usual } else { &all[0] };
    if new.exists() {
        return Err(format!("{} 没有配套的公钥（{}）", new.display(), public(new).display()));
    }
    let dir = new.parent().unwrap_or(home);
    std::fs::create_dir_all(dir).map_err(|e| format!("建不了 {}：{e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let made = net::command("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "edith", "-f"]).arg(new).stdin(Stdio::null()).output();
    let made = made.map_err(|e| format!("跑不了 ssh-keygen：{e}"))?;
    if !public(new).is_file() {
        return Err(format!("没生成成密钥：{}", String::from_utf8_lossy(&made.stderr).trim()));
    }
    Ok(public(new))
}

/// 把公钥放过去，再不带密码登录一次看看
pub fn put_key(to: &Machine, password: &str, home: &Path) -> Result<(), String> {
    let public = key_file(to, home)?;
    let key = std::fs::File::open(&public).map_err(|e| e.to_string())?;
    let said = install::there(to, &PUT_KEY, Some(&key), Some(password))?;
    if said.installed != "key" {
        return Err(format!("公钥没放成：{}", if said.failed.is_empty() { "中途断了" } else { &said.failed }));
    }
    install::there(to, &HELLO, None, None)
        .map(|_| ())
        .map_err(|_| format!("公钥放过去了，还是登录不了。{} 有口令的话，先在终端里跑一次 ssh-add；没有的话，那台可能不让用密钥登录", public.with_extension("").display()))
}

impl State {
    /// 点了「用密码登录一次」。从选远程目录那个弹窗来的把它留着，登录好了回去接着选
    pub fn open_login(&mut self) {
        let looking = self.folders().map(|f| f.host.clone());
        let Some(host) = looking.or_else(|| self.place.as_ref()?.host.clone()) else { return };
        self.brain.page_error.clear();
        let from = self.in_sheet();
        let under = if from { self.page.take().map(Box::new) } else { None };
        let mut p = Page::new(Kind::Login { host, from: under, busy: false });
        p.fields = vec![Composer::new(&mut self.text.fs, 14.0)];
        p.fields[0].secret = true;
        if from {
            self.page = Some(p);
        } else {
            self.sheet(p);
        }
    }

    pub fn login(&mut self) {
        let Some(Page { kind: Kind::Login { host, busy, .. }, fields, .. }) = self.page.as_mut() else { return };
        if *busy || fields[0].text.is_empty() {
            return;
        }
        *busy = true;
        self.brain.page_error.clear();
        let (host, password, proxy) = (host.clone(), fields[0].take(), self.proxy.clone());
        std::thread::spawn(move || {
            let done = put_key(&machines::find(&host), &password, &std::env::home_dir().unwrap_or_default());
            let _ = proxy.send_event(UserEvent::LoggedIn(host, done));
        });
    }

    /// 登录好了没有。回 true：该重新连了
    pub fn logged_in(&mut self, host: &str, done: Result<(), String>) -> bool {
        let here = matches!(self.page.as_ref().map(|p| &p.kind), Some(Kind::Login { host: h, .. }) if h == host);
        match done {
            Ok(()) => {
                if here {
                    self.leave_login();
                    if let Some(at) = self.page.as_ref().filter(|p| matches!(p.kind, Kind::Folders(_))).map(|p| p.fields[0].text.clone()) {
                        self.open_folders(host, &at);
                    }
                }
                !self.in_sheet() && self.host() == host && !self.brain.has_conn()
            }
            Err(e) if here => {
                self.brain.page_error = e;
                if let Some(Page { kind: Kind::Login { busy, .. }, .. }) = self.page.as_mut() {
                    *busy = false;
                }
                false
            }
            Err(e) => {
                self.say(e);
                false
            }
        }
    }

    pub fn leave_login(&mut self) {
        let Some(Page { kind: Kind::Login { from, .. }, .. }) = self.page.take() else { return };
        self.brain.page_error.clear();
        self.page = from.map_or_else(|| self.back.take(), |p| Some(*p));
    }

    pub fn draw_login(&mut self, w: f32, h: f32, quads: &mut Vec<Quad>) {
        let Some(Kind::Login { host, busy, .. }) = self.page.as_ref().map(|p| &p.kind) else { return };
        let (title, busy) = (format!("登录 {}", machines::title(host)), *busy);
        const INNER: f32 = 440.0;
        let note = wrap("密码只用这一次、不存：登录后把这台电脑的公钥放过去（没有就生成一把），以后用密钥登录。", 12.5, INNER);
        let (said, color) = if busy { ("正在登录…".into(), look::DIM) } else { (self.brain.page_error.clone(), look::AMBER) };
        let said = if said.is_empty() { Vec::new() } else { wrap(&said, 12.5, INNER) };
        let below = if said.is_empty() { 0.0 } else { said.len() as f32 * 18.0 + 8.0 };
        let [x, mut y] = self.small_box(w, h, [INNER + 40.0, 156.0 + note.len() as f32 * 18.0 + below], &title, quads);
        for l in &note {
            self.words(l, 12.5, false, x, y, INNER, NO_CLIP, look::DIM);
            y += 18.0;
        }
        self.draw_field(0, [x, y + 8.0, INNER, 36.0], "这台机器的登录密码", NO_CLIP, quads);
        y += 44.0 + if said.is_empty() { 0.0 } else { 8.0 };
        for l in &said {
            self.words(l, 12.5, false, x, y, INNER, NO_CLIP, color);
            y += 18.0;
        }
        self.buttons(x + INNER, y + 16.0, &[("取消", look::FILL2, Hit::ClosePicker), ("登录", if busy { look::FILL2 } else { look::TINT }, Hit::Login)], NO_CLIP, quads);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// 假的 ssh：带着对的密码、或者公钥已经放过去了才让进，在一个临时的家目录里跑那句话
    #[test]
    fn a_password_once_then_the_key() {
        let _one = net::FAKE_SSH.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("edith-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (here, there) = (root.join("here"), root.join("there"));
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(there.join(".ssh")).unwrap();
        // 那台上原来就有一把，末尾没有换行
        std::fs::write(there.join(".ssh/authorized_keys"), "ssh-ed25519 AAAA old").unwrap();
        let fake = root.join("ssh");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\n[ \"$1\" = -G ] && {{ echo 'identityfile ~/.ssh/id_rsa'; echo 'identityfile ~/.ssh/id_ed25519'; exit 0; }}\n\
                 while [ \"$1\" != -- ]; do shift; done\n\
                 grep -qxF \"$(cat '{0}/.ssh/id_ed25519.pub')\" '{1}/.ssh/authorized_keys' || [ \"$EDITH_ASKPASS\" = 对的 ] || {{ echo 'me@there: Permission denied (publickey,password).' >&2; exit 255; }}\n\
                 HOME='{1}' exec sh -c \"$3\"\n",
                here.display(),
                there.display()
            ),
        )
        .unwrap();
        std::process::Command::new("chmod").arg("+x").arg(&fake).status().unwrap();
        unsafe { std::env::set_var("EDITH_SSH", &fake) };
        let to = Machine { host: "there".into(), ..Machine::default() };

        assert_eq!(put_key(&to, "错的", &here), Err("密码不对，或者那台不让用密码登录".into()));
        let made = std::fs::read_to_string(here.join(".ssh/id_ed25519.pub")).unwrap();
        assert_eq!(put_key(&to, "对的", &here), Ok(()));
        assert_eq!(put_key(&to, "对的", &here), Ok(())); // 再来一次不会放两份
        assert_eq!(std::fs::read_to_string(there.join(".ssh/authorized_keys")).unwrap(), format!("ssh-ed25519 AAAA old\n{made}"));
        assert_eq!(std::fs::read_to_string(here.join(".ssh/id_ed25519.pub")).unwrap(), made, "没有重新生成");
        unsafe { std::env::remove_var("EDITH_SSH") };
        let _ = std::fs::remove_dir_all(&root);
    }
}
