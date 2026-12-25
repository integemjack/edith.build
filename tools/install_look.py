#!/usr/bin/env python3
"""照人的样子装一遍、自动更新一次、卸掉。用法：install_look.py <放包的目录> <放截图的目录>
放包的目录里有 v0.0.1、v0.0.2 两版（tools/package.sh、package.ps1 打的）：装旧的，等它自己下好新的，点「点击更新到…」。
用的是缺省的数据目录，在一次性的机器上跑。macOS 只试更新，要先编好 tools/axread.swift，放在 AXREAD。"""
import glob, hashlib, os, pathlib, shutil, subprocess, sys, time

DIST, OUT = (os.path.abspath(p) for p in sys.argv[1:3])
HERE = os.path.dirname(os.path.abspath(__file__))
WIN, MAC = os.name == "nt", sys.platform == "darwin"
if not WIN and not MAC:
    import gnome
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
    ROOT = os.path.join(AT, "EDITH.app")
else:
    ROOT = "/opt/edith-desktop"
EXE = os.path.join(ROOT, "Contents/MacOS/edith-desktop" if MAC else "edith-desktop" + (".exe" if WIN else ""))


def about(when):
    print(f"{when}：{said(EXE, '--version')}，目录里 {sorted(os.listdir(AT if MAC else ROOT))}", flush=True)
    if WIN:
        print(said("reg", "query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\EDITH-Desktop_is1", "/v", "DisplayVersion"))
    elif not MAC:
        print(said("dpkg-query", "-W", "edith-desktop"))


def running(name="edith-desktop"):
    if WIN:
        ids = said("powershell", "-NoProfile", "-Command", f"(Get-Process '{name}' -ErrorAction SilentlyContinue).Id")
    else:
        ids = said("pgrep", "-f", "^" + EXE) if MAC else said("pgrep", "-x", name)
    return [int(i) for i in ids.split()]


def do(pid, *steps):
    if WIN:
        return said("powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "win.ps1"), str(pid), *steps)
    return said(os.environ["AXREAD"], str(pid), *steps) if MAC else gnome.run(pid, steps)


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


def setup(program, *pages):
    """开安装 / 卸载程序，一页一页点过去：(等到有哪几个字, 点哪个按钮)"""
    subprocess.Popen(program)
    for i, (word, button) in enumerate(pages):
        # 窗口在它解出来的那个 .tmp 里
        pid = wait(f"「{word}」", 60, lambda: next((p for p in running("*.tmp") if word in do(p, "tree")), None))
        if not pid:
            [print(do(p, "tree")) for p in running("*.tmp")]
            continue
        print(do(pid, "tree"))
        shot(f"{os.path.basename(program[0]).split('-')[0]}-{i + 1}", pid)
        print(do(pid, "press:" + button), flush=True)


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
    setup([package("-setup.exe"), f"/DIR={ROOT}"], ("装在哪", "安装"), ("装好了", "完成"))
elif MAC:
    subprocess.run(["ditto", "-xk", package(".zip"), AT], check=True)
    subprocess.run(["open", "--env", "EDITH_DESKTOP_RELEASES=" + os.environ["EDITH_DESKTOP_RELEASES"], ROOT])
else:
    done = subprocess.run(["sudo", "apt-get", "install", "-y", package(".deb")], capture_output=True, text=True)
    print(done.stdout[-1500:], done.stderr[-800:])
    subprocess.Popen(["edith-desktop"], stdout=open(os.path.join(OUT, "said.txt"), "w"), stderr=subprocess.STDOUT, cwd=os.path.expanduser("~"))
about("装好以后")
if not WIN and not MAC:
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
    setup([os.path.join(ROOT, "unins000.exe")], ("卸载 EDITH", "Yes"), ("卸载好了", "OK"))  # 这两个框的按钮是系统的，跟系统语言走
    wait("卸干净了", 30, lambda: not os.path.exists(ROOT))
    print("还在跑的：", running(), "图标：", links(), "目录里：", os.listdir(ROOT) if os.path.exists(ROOT) else "没了", "数据：", os.path.exists(os.path.expanduser("~/.edith")))
elif not MAC:
    gnome.shell("Main.overview.show(); 0")
    shot("应用菜单里的图标")
    print(said("sudo", "apt-get", "remove", "-y", "edith-desktop")[-600:])
    print("目录：", os.path.exists(ROOT), "命令：", shutil.which("edith-desktop"))
