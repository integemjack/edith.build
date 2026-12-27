# 输入框下面的目录：说过话的会话点开，系统的终端、文件管理器真打开了、在对的目录里；旁边写着 git 分支。STEPS=here_steps.py
def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)


def ask(*command):
    done = subprocess.run(command, capture_output=True)
    return (done.stdout + done.stderr).decode("utf-8", "replace").strip()


def shells():
    """开着的 shell、终端：编号、是什么、在哪个目录（Windows 上看不到在哪，看截图）"""
    if WIN:
        return set(ask("powershell", "-NoProfile", "-Command", "Get-CimInstance Win32_Process | Where-Object { $_.Name -in 'powershell.exe','WindowsTerminal.exe','OpenConsole.exe','conhost.exe' -and $_.CommandLine -notlike '*-NoProfile*' } | ForEach-Object { \"$($_.ProcessId) $($_.Name) $($_.CommandLine)\" }").splitlines())
    found = set()
    for line in ask("ps", "-axo", "pid=,comm=").splitlines():
        pid, name = line.split(None, 1)
        if name.split("/")[-1].lstrip("-") in ("bash", "zsh", "sh", "fish"):
            at = ask("lsof", "-a", "-d", "cwd", "-p", pid, "-Fn").split("\nn")[-1] if MAC else (os.readlink(f"/proc/{pid}/cwd") if os.access(f"/proc/{pid}/cwd", os.R_OK) else "")
            found.add(f"{pid} {name} {at}")
    return found


def folders():
    """文件管理器开着哪些目录（GNOME 的常驻着，看不出来，看截图）"""
    if WIN:
        return ask("powershell", "-NoProfile", "-Command", "(New-Object -ComObject Shell.Application).Windows() | ForEach-Object { $_.Document.Folder.Self.Path }")
    if MAC:
        return ask("osascript", "-e", 'tell application "Finder" to get POSIX path of (target of front window as alias)')
    return ask("sh", "-c", "ps -axo args= | grep -E 'nautilus|dolphin' | grep -v grep")


start()
do("press:新对话", "sleep:500")
say("看看排版的样子", 3000)
said = do("tree", quiet=True)
row = [line.strip() for line in said.splitlines() if "工作目录" in line]
right("说过话的会话也写着目录", bool(row), row)
branch = ask("git", "-C", WORK, "branch", "--show-current")
right("旁边写着分支", f"「{branch}」" in said, branch)
do("press:工作目录", "sleep:800")
said = do("tree", quiet=True)
print("\n".join(line for line in said.splitlines() if "MenuItem" in line or "menu item" in line.lower() or "目录" in line))
shot("目录的菜单")
do("press:打开目录", "sleep:5000")
now = folders()
right("文件管理器开了", os.path.basename(WORK) in now, now)
shot("文件管理器")
had = shells()
if WIN:
    # 盖住了我们的窗口就停画、菜单点不到：先关掉它
    ask("powershell", "-NoProfile", "-Command", "(New-Object -ComObject Shell.Application).Windows() | ForEach-Object { $_.Quit() }")
do("press:工作目录", "sleep:800", "press:打开系统终端", "sleep:6000")
new = shells() - had
right("终端开了", bool(new), new)
if not WIN:
    right("在那个目录里", any(os.path.realpath(WORK) in one for one in new))
shot("终端")
