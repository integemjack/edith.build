#!/usr/bin/env python3
"""照人的样子装一遍、自动更新一次、卸掉。用法：install_look.py <放包的目录> <放截图的目录>
放包的目录里有 v0.0.1、v0.0.2 两版（tools/package.sh、package.ps1 打的）：装旧的，等它自己下好新的，点「点击更新到…」。
还有 v0.0.3 的（Windows、macOS）：没人碰它，看它自己换上，不抢到前面、藏着的还藏着。
用的是缺省的数据目录，在一次性的机器上跑。macOS 从「下载」、从 .dmg 里打开，看它移到「应用程序」；要先编好 tools/axread.swift，放在 AXREAD。"""
import glob, hashlib, json, os, pathlib, shutil, subprocess, sys, time

DIST, OUT = (os.path.abspath(p) for p in sys.argv[1:3])
HERE = os.path.dirname(os.path.abspath(__file__))
WIN, MAC = os.name == "nt", sys.platform == "darwin"
if not WIN and not MAC:
    import linux
os.makedirs(OUT, exist_ok=True)
said = lambda *a, **k: subprocess.run(a, capture_output=True, **k).stdout.decode("utf-8", "replace").strip()
package = lambda end: glob.glob(os.path.join(DIST, "EDITH-v0.0.1-*" + end))[0]
# 当成发布的地方：最新的是 v0.0.2
RELEASE = os.path.join(OUT, "release")
os.makedirs(os.path.join(RELEASE, "latest", "download"))


def publish(tag):
    new = os.path.join(RELEASE, "download", tag)
    os.makedirs(new)
    with open(os.path.join(RELEASE, "latest", "download", "SHA256SUMS"), "w", newline="\n") as sums:
        for file in sorted(glob.glob(os.path.join(DIST, f"EDITH-{tag}-*"))):
            shutil.copy(file, new)
            sums.write(f"{hashlib.sha256(open(file, 'rb').read()).hexdigest()}  {os.path.basename(file)}\n")


publish("v0.0.2")
os.environ["EDITH_DESKTOP_RELEASES"] = pathlib.Path(RELEASE).as_uri()
AT = os.path.join(OUT, "我的 程序")  # 名字里有中文、有空格的地方
if WIN:
    ROOT = os.path.join(AT, "EDITH")
elif MAC:
    AT = "/Applications"
    ROOT = "/Applications/EDITH.app"
else:
    DEB = shutil.which("apt-get")  # 不是的就用 .rpm
    ROOT = "/opt/edith-desktop"
EXE = os.path.join(ROOT, "Contents/MacOS/edith-desktop" if MAC else "edith-desktop" + (".exe" if WIN else ""))


def about(when):
    print(f"{when}：{said(EXE, '--version')}，目录里 {sorted(f for f in os.listdir(AT if MAC else ROOT) if 'EDITH' in f or not MAC)}", flush=True)
    if WIN:
        [print(who, said("reg", "query", who + r"\Software\Microsoft\Windows\CurrentVersion\Uninstall\EDITH-Desktop_is1", "/v", "DisplayVersion")) for who in ("HKCU", "HKLM")]
    elif not MAC:
        print(said("dpkg-query", "-W", "edith-desktop") if DEB else said("rpm", "-q", "edith-desktop"))


def running():
    if WIN:
        ids = said("powershell", "-NoProfile", "-Command", "(Get-Process edith-desktop -ErrorAction SilentlyContinue).Id")
    else:
        ids = said("pgrep", "-x", "edith-desktop")
    return [int(i) for i in ids.split()]


def do(pid, *steps):
    if WIN:
        return said("powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "win.ps1"), str(pid), *steps)
    return said(os.environ["AXREAD"], str(pid), *steps) if MAC else linux.run(pid, steps)


def shot(name, pid=0):
    file = os.path.join(OUT, name + ".png")
    subprocess.run(["screencapture", "-x", file]) if MAC else print(do(pid or (running() or [0])[0], "shot:" + file))


def wait(what, seconds, look):
    begun = time.time()
    while time.time() - begun < seconds:
        got = look()
        if got:
            print(f"{what}：等了 {time.time() - begun:.0f} 秒", flush=True)
            return got
        time.sleep(1)
    print(f"{what}：等了 {seconds} 秒也没有", flush=True)


def setup(name, program, *pages, new=True):
    """开一个（装、卸、问要不要移的那个小窗口），一步一步点过去：(等到有哪几个字, 点哪个按钮)"""
    before = running() if new else []
    subprocess.Popen(program)
    for i, (word, button) in enumerate(pages):
        pid = wait(f"「{word}」", 60, lambda: next((p for p in running() if p not in before and word in do(p, "tree")), None))
        if not pid:
            [print(p, do(p, "tree")) for p in running()]
            shot(name + "-没等到")
            continue
        print(do(pid, "tree"))
        shot(f"{name}-{i + 1}", pid)
        print(do(pid, "press:" + button), flush=True)
    return before


def refused():
    """问不到密码（这台机器没有密码框）：窗口不关，说一声为什么"""
    pid = wait("打开了", 60, running)[0]
    wait("新的下好了", 120, lambda: "点击更新到" in do(pid, "tree"))
    print(do(pid, "press:点击更新到"))
    wait("说了没成", 60, lambda: "更新失败" in do(pid, "tree"))
    print([l.strip() for l in do(pid, "tree").splitlines() if "失败" in l], "还是原来那个：", running() == [pid])
    shot("没给密码")
    about("没给密码以后")


def update(name, word="点击更新到"):
    """等新的下好、点它；回起来的那个"""
    old = wait("打开了", 60, running)[0]
    wait("界面出来了", 60, lambda: "设置" in do(old, "tree"))
    if not wait("新的下好了", 120, lambda: word in do(old, "tree")):
        print(do(old, "tree"))
        about("没下好时")
        sys.exit(1)
    shot(name + "-下好了")
    print(do(old, "press:" + word))
    fresh = wait("又起来一个", 120, lambda: [i for i in running() if i != old])
    wait("前一个退了", 30, lambda: old not in running())
    if fresh:
        wait("它的界面出来了", 60, lambda: "设置" in do(fresh[0], "tree"))
        time.sleep(2)
        print(do(fresh[0], "tree")[:2500])
    shot(name + "-点了以后")
    about(name + "以后")


def front():
    """最前面的是哪个程序"""
    if WIN:
        return said("powershell", "-NoProfile", "-Command", """Add-Type -Name F -Namespace L -MemberDefinition '[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow(); [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);'
$p = [uint32]0; [void][L.F]::GetWindowThreadProcessId([L.F]::GetForegroundWindow(), [ref]$p); (Get-Process -Id $p).ProcessName""")
    return said("sh", "-c", 'lsappinfo info -only name "$(lsappinfo front)"')


def itself():
    """没人点：自己换上。Windows 上先关了窗口（藏着），macOS 上窗口开着、人在用别的"""
    print("现在的关掉：", said("taskkill", "/F", "/IM", "edith-desktop.exe") if WIN else said("pkill", "-x", "edith-desktop"))
    wait("退了", 20, lambda: not running())
    publish("v0.0.3")
    if WIN:
        os.environ["EDITH_AWAY"] = "25"
        subprocess.Popen([EXE])
    else:
        said("launchctl", "setenv", "EDITH_AWAY", "25")
        said("open", ROOT)
    old = wait("打开了", 60, running)[0]
    wait("界面出来了", 60, lambda: "设置" in do(old, "tree"))
    if WIN:
        print(do(old, "key:%{F4}", "sleep:1500"))
    subprocess.Popen(["notepad"] if WIN else ["open", "-a", "TextEdit"])
    time.sleep(5)
    print("换之前最前面的：", front(), flush=True)
    fresh = wait("自己换了、又起来一个", 180, lambda: [i for i in running() if i != old])
    wait("前一个退了", 30, lambda: old not in running())
    time.sleep(8)
    print("换了以后最前面的：", front())
    if WIN:
        print("窗口（0 是藏着）：", said("powershell", "-NoProfile", "-Command", "(Get-Process edith-desktop).MainWindowHandle"))
    shot("自己换了以后", *fresh or [])
    about("自己换了以后")
    if WIN:
        # 再点开：叫出来的还是它
        subprocess.Popen([EXE])
        time.sleep(4)
        shot("藏着换的再点开")
        print("再点开：", running() == fresh, "窗口：", said("powershell", "-NoProfile", "-Command", "(Get-Process edith-desktop).MainWindowHandle"))
        said("taskkill", "/F", "/IM", "notepad.exe")
        del os.environ["EDITH_AWAY"]
        return
    # 藏着换的：照换之前那样再打开，窗口不出来；再点开才出来
    said("launchctl", "unsetenv", "EDITH_AWAY")
    said("pkill", "-x", "edith-desktop")
    wait("退了", 20, lambda: not running())
    file = os.path.expanduser("~/Library/Application Support/EDITH Desktop/state.json")
    state = json.load(open(file))
    print("换的时候记下的用掉了：", state.get("back") is None)
    state["back"] = {"seat": "Hidden"}
    json.dump(state, open(file, "w"))
    said("open", "-n", "-g", ROOT, "--args", "--back")
    wait("藏着打开了", 60, running)
    time.sleep(8)
    shot("藏着打开")
    print("藏着时有窗口吗：", "设置" in do(running()[0], "tree"))
    said("open", ROOT)
    print("再点开，窗口出来了：", bool(wait("出来了", 20, lambda: "设置" in do(running()[0], "tree"))), "几个：", len(running()))
    shot("藏着的再点开")


if WIN:
    setup("装", [package("-setup.exe"), f"/D={ROOT}"], ("立即安装", "立即安装"), ("安装完成", "开始使用"))
    print(said("powershell", "-NoProfile", "-Command", r"Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* | Where-Object DisplayName -like 'EDITH*' | Format-List DisplayName, DisplayVersion, InstallLocation, UninstallString, EstimatedSize"))
elif MAC:
    subprocess.run(["launchctl", "setenv", "EDITH_DESKTOP_RELEASES", os.environ["EDITH_DESKTOP_RELEASES"]])
    MOVE = "移到「应用程序」并打开"
    # 浏览器下的、人点过「打开」的：系统会换到一个只读的地方跑
    got = os.path.expanduser("~/Downloads/EDITH.app")
    subprocess.run(["ditto", "-xk", package(".zip"), os.path.dirname(got)], check=True)
    subprocess.run(["xattr", "-w", "com.apple.quarantine", "00c1;65000000;Safari;11111111-2222-3333-4444-555555555555", got])
    subprocess.Popen(["open", got])
    wait("打开了", 60, running)
    print("从哪跑的：", said("ps", "-axo", "comm=").count("AppTranslocation"), flush=True)
    setup("下载", ["true"], (MOVE, MOVE), new=False)
    wait("到了「应用程序」、开起来了", 60, lambda: said("pgrep", "-f", "^" + EXE))
    print("下载里还有吗：", os.path.exists(got), "记号：", said("xattr", "-r", ROOT)[:200])
    subprocess.run(["pkill", "-x", "edith-desktop"])
    wait("退了", 20, lambda: not running())
    shutil.rmtree(ROOT)
    if not os.path.exists("/Volumes/EDITH/EDITH.app"):
        said("hdiutil", "attach", "-noautoopen", package(".dmg"))
    setup("映像", ["open", "/Volumes/EDITH/EDITH.app"], (MOVE, MOVE))
    wait("到了「应用程序」、开起来了", 60, lambda: said("pgrep", "-f", "^" + EXE))
    wait("映像推出了", 20, lambda: not os.path.exists("/Volumes/EDITH/EDITH.app"))
elif not DEB:
    subprocess.run(["tar", "-xzf", package(".tar.gz"), "-C", OUT], check=True)
    # 两种包都不认的发行版：装到家目录
    print(said(glob.glob(os.path.join(OUT, "EDITH*", "install.sh"))[0]))
    home = os.path.expanduser("~/.local/share/edith-desktop")
    print(said(os.path.join(home, "edith-desktop"), "--version"), said(os.path.join(home, "install.sh"), "--remove"), "目录：", os.path.exists(home))
    done = subprocess.run(["sudo", "dnf", "install", "-y", package(".rpm")], capture_output=True, text=True)
    print(done.stdout[-1500:], done.stderr[-800:])
    # 从应用菜单里开：按一下 Meta，打名字，回车
    time.sleep(3)
    linux.tap(125)
    time.sleep(2)
    linux.keys("edith")
    time.sleep(3)
    shot("应用菜单里找")
    linux.keys("{ENTER}")
else:
    done = subprocess.run(["sudo", "apt-get", "install", "-y", package(".deb")], capture_output=True, text=True)
    print(done.stdout[-1500:], done.stderr[-800:])
    subprocess.Popen(["edith-desktop"], stdout=open(os.path.join(OUT, "said.txt"), "w"), stderr=subprocess.STDOUT, cwd=os.path.expanduser("~"))
about("装好以后")
if not WIN and not MAC:
    refused()
    rule = 'polkit.addRule(function(a, s) { if (a.id == "org.freedesktop.policykit.exec") return polkit.Result.YES; });'
    subprocess.run(["sudo", "tee", "/etc/polkit-1/rules.d/49-look.rules"], input=rule.encode(), stdout=subprocess.DEVNULL)
    time.sleep(2)
update("更新", "点击更新到" if WIN or MAC else "更新失败，点击重试")
if WIN or MAC:
    itself()
if WIN:
    # 窗口关了、藏在右下角的时候卸
    print(do(running()[0], "key:%{F4}", "sleep:1500"), "藏起来还在跑：", running())
    links = lambda: [p for d in ("AppData/Roaming/Microsoft/Windows/Start Menu/Programs", "Desktop") for p in glob.glob(os.path.join(os.path.expanduser("~"), d, "EDITH*"))]
    print("图标：", links())
    # 顺便看深色的
    said("reg", "add", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", "AppsUseLightTheme", "/t", "REG_DWORD", "/d", "0", "/f")
    setup("卸", [EXE, "--uninstall"], ("只删程序", "卸载"), ("已卸载", "完成"))
    wait("卸干净了", 30, lambda: not os.path.exists(ROOT))
    print("还在跑的：", running(), "图标：", links(), "目录里：", os.listdir(ROOT) if os.path.exists(ROOT) else "没了", "数据：", os.path.exists(os.path.expanduser("~/.edith")))
    # 给所有人装。测试的机器上本来就是管理员：当成还不是，看它另起一个、自己藏起来。先给自己装一份，看收走没有
    os.environ["EDITH_ASK_ADMIN"] = "1"
    said(package("-setup.exe"), "/S")
    print("只给自己装的：", links())
    links = lambda: [p for d in (os.path.expanduser("~/AppData/Roaming/Microsoft/Windows/Start Menu/Programs"), os.path.expanduser("~/Desktop"), r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs", r"C:\Users\Public\Desktop") for p in glob.glob(os.path.join(d, "EDITH*"))]
    ROOT = os.path.join(os.environ["ProgramFiles"], "EDITH")
    EXE = os.path.join(ROOT, "edith-desktop.exe")
    setup("所有人", [package("-setup.exe")], ("立即安装", "给这台电脑上所有人装"), ("系统会问管理员", "立即安装"), ("安装完成", "开始使用"))
    about("给所有人装好以后")
    print("图标：", links())
    # 人不要的桌面图标，更新以后不该又冒出来
    os.remove(r"C:\Users\Public\Desktop\EDITH.lnk")
    update("所有人更新")
    print("更新以后的图标：", links())
    setup("所有人卸", [EXE, "--uninstall"], ("系统会问管理员", "卸载"), ("已卸载", "完成"))
    wait("卸干净了", 30, lambda: not os.path.exists(ROOT))
    print("还在跑的：", running(), "图标：", links(), "目录里：", os.listdir(ROOT) if os.path.exists(ROOT) else "没了")
    print("登记的：", [said("reg", "query", who + r"\Software\Microsoft\Windows\CurrentVersion\Uninstall\EDITH-Desktop_is1") for who in ("HKCU", "HKLM")])
elif not MAC:
    if not linux.KDE:
        linux.desk.shell("Main.overview.show(); 0")
        shot("应用菜单里的图标")
    print(said("sudo", "apt-get" if DEB else "dnf", "remove", "-y", "edith-desktop")[-600:])
    print("目录：", os.path.exists(ROOT), "命令：", shutil.which("edith-desktop"))
