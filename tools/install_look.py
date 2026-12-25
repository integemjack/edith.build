#!/usr/bin/env python3
"""照人的样子装一遍、自动更新一次、卸掉。用法：install_look.py <放包的目录> <放截图的目录>
放包的目录里有 v0.0.1、v0.0.2 两版（tools/package.sh、package.ps1 打的）：装旧的，等它自己下好新的，点「点击更新到…」。
用的是缺省的数据目录，在一次性的机器上跑。macOS 从「下载」、从 .dmg 里打开，看它移到「应用程序」；要先编好 tools/axread.swift，放在 AXREAD。"""
import glob, hashlib, os, pathlib, shutil, subprocess, sys, time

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
new = os.path.join(RELEASE, "download", "v0.0.2")
os.makedirs(new)
os.makedirs(os.path.join(RELEASE, "latest", "download"))
with open(os.path.join(RELEASE, "latest", "download", "SHA256SUMS"), "w", newline="\n") as sums:
    for file in sorted(glob.glob(os.path.join(DIST, "EDITH-v0.0.2-*"))):
        shutil.copy(file, new)
        sums.write(f"{hashlib.sha256(open(file, 'rb').read()).hexdigest()}  {os.path.basename(file)}\n")
os.environ["EDITH_DESKTOP_RELEASES"] = pathlib.Path(RELEASE).as_uri()
AT = os.path.join(OUT, "我的 程序")  # 名字里有中文、有空格的地方
if WIN:
    ROOT = os.path.join(AT, "EDITH")
elif MAC:
    AT = "/Applications"
    ROOT = "/Applications/EDITH.app"
else:
    DEB = shutil.which("apt-get")  # 不是 deb 的发行版：解开 .tar.gz，用里面的 install.sh 装到家目录
    ROOT = "/opt/edith-desktop" if DEB else os.path.expanduser("~/.local/share/edith-desktop")
EXE = os.path.join(ROOT, "Contents/MacOS/edith-desktop" if MAC else "edith-desktop" + (".exe" if WIN else ""))


def about(when):
    print(f"{when}：{said(EXE, '--version')}，目录里 {sorted(f for f in os.listdir(AT if MAC else ROOT) if 'EDITH' in f or not MAC)}", flush=True)
    if WIN:
        print(said("reg", "query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\EDITH-Desktop_is1", "/v", "DisplayVersion"))
    elif not MAC and DEB:
        print(said("dpkg-query", "-W", "edith-desktop"))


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


def update(name):
    """等新的下好、点它；回起来的那个"""
    old = wait("打开了", 60, running)[0]
    wait("界面出来了", 60, lambda: "设置" in do(old, "tree"))
    if not wait("新的下好了", 120, lambda: "点击更新到" in do(old, "tree")):
        print(do(old, "tree"))
        about("没下好时")
        sys.exit(1)
    shot(name + "-下好了")
    print(do(old, "press:点击更新到"))
    fresh = wait("又起来一个", 120, lambda: [i for i in running() if i != old])
    wait("前一个退了", 30, lambda: old not in running())
    if fresh:
        wait("它的界面出来了", 60, lambda: "设置" in do(fresh[0], "tree"))
        time.sleep(2)
        print(do(fresh[0], "tree")[:2500])
    shot(name + "-点了以后")
    about(name + "以后")


if WIN:
    # 以前的安装程序（Inno Setup）装过、正开着的，拿新的装上去：只剩一条登记，它的卸载程序也没了
    if old := glob.glob(os.path.join(DIST, "old", "*-setup.exe")):
        subprocess.run([old[0], "/VERYSILENT", "/SUPPRESSMSGBOXES", f"/DIR={ROOT}"], check=True)
        about("以前的装好以后")
        subprocess.Popen([EXE])
        wait("以前的打开了", 60, lambda: running() and "设置" in do(running()[0], "tree"))
    setup("装", [package("-setup.exe")] + ([] if old else [f"/D={ROOT}"]), ("立即安装", "立即安装"), ("安装完成", "开始使用"))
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
    print(said(glob.glob(os.path.join(OUT, "EDITH*", "install.sh"))[0]))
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
if not WIN and not MAC and DEB:
    # 问不到密码（这台机器没有密码框）：旧的又打开，说一声为什么
    update("没给密码")
    rule = 'polkit.addRule(function(a, s) { if (a.id == "org.freedesktop.policykit.exec") return polkit.Result.YES; });'
    subprocess.run(["sudo", "tee", "/etc/polkit-1/rules.d/49-look.rules"], input=rule.encode(), stdout=subprocess.DEVNULL)
    time.sleep(2)
update("更新")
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
elif not MAC and not DEB:
    print(said(os.path.join(ROOT, "install.sh"), "--remove"), "目录：", os.path.exists(ROOT))
elif not MAC:
    linux.desk.shell("Main.overview.show(); 0")
    shot("应用菜单里的图标")
    print(said("sudo", "apt-get", "remove", "-y", "edith-desktop")[-600:])
    print("目录：", os.path.exists(ROOT), "命令：", shutil.which("edith-desktop"))
