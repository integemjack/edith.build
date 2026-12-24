#!/usr/bin/env python3
"""真的自动更新一次：照人的样子装好、打开，等它自己下好最新的，点「重启更新」，看新的起来没有、旧的收拾干净没有。
用法：update_look.py <包> <放截图的目录> [换进包里的程序]。换进去的要标成旧版本（编的时候 EDITH_DESKTOP_TAG=v0.0.1），不给就是包本身是旧的。用的是缺省的数据目录，在一次性的机器上跑。macOS 要先编好 tools/axread.swift，放在 AXREAD。"""
import os, shutil, subprocess, sys, time

PACKAGE, OUT = (os.path.abspath(p) for p in sys.argv[1:3])
HERE = os.path.dirname(os.path.abspath(__file__))
WIN, MAC = os.name == "nt", sys.platform == "darwin"
if not WIN and not MAC:
    import gnome
NAME = os.path.basename(PACKAGE).removesuffix(".zip").removesuffix(".tar.gz")
# 名字里有中文、有空格的地方
AT = os.path.join(OUT, os.environ.get("AT_NAME", "我的 程序"))
os.makedirs(AT, exist_ok=True)
said = lambda *a, **k: subprocess.run(a, capture_output=True, **k).stdout.decode("utf-8", "replace").strip()
if MAC:
    subprocess.run(["ditto", "-xk", PACKAGE, AT], check=True)
    ROOT, TOP = os.path.join(AT, "EDITH.app"), AT
    EXE, BRAIN = os.path.join(ROOT, "Contents/MacOS/edith-desktop"), os.path.join(ROOT, "Contents/Resources/edith.version")
else:
    shutil.unpack_archive(PACKAGE, AT)
    ROOT = os.path.join(AT, NAME)
    if not WIN:
        print(said("sh", os.path.join(ROOT, "install.sh")))
        ROOT = os.path.expanduser("~/.local/share/edith-desktop")
    TOP, EXE, BRAIN = ROOT, os.path.join(ROOT, "edith-desktop" + (".exe" if WIN else "")), os.path.join(ROOT, "edith.version")
if len(sys.argv) > 3:
    shutil.copy(sys.argv[3], EXE)
    if MAC:
        subprocess.run(["codesign", "--force", "--sign", "-", ROOT], check=True, capture_output=True)


def about(when):
    print(f"{when}：{said(EXE, '--version')}，带的大脑 {open(BRAIN).read().strip()}，目录里 {sorted(os.listdir(TOP))}", flush=True)


def running():
    if WIN:
        ids = said("powershell", "-NoProfile", "-Command", "(Get-Process edith-desktop -ErrorAction SilentlyContinue).Id")
    else:
        ids = said("pgrep", "-f", EXE)
    return [int(i) for i in ids.split()]


def do(pid, *steps):
    if WIN:
        return said("powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "win.ps1"), str(pid), *steps)
    return said(os.environ["AXREAD"], str(pid), *steps) if MAC else gnome.run(pid, steps)


def shot(name):
    file = os.path.join(OUT, name + ".png")
    subprocess.run(["screencapture", "-x", file]) if MAC else print(do(running()[0] if running() else 0, "shot:" + file))


def wait(what, seconds, look):
    begun = time.time()
    while time.time() - begun < seconds:
        got = look()
        if got:
            print(f"{what}：等了 {time.time() - begun:.0f} 秒", flush=True)
            return got
        time.sleep(1)
    print(f"{what}：等了 {seconds} 秒也没有", flush=True)


about("升级之前")
log = open(os.path.join(OUT, "old.txt"), "w")
if MAC:
    subprocess.run(["open", ROOT])
else:
    subprocess.Popen([EXE], stdout=log, stderr=subprocess.STDOUT, cwd=os.path.expanduser("~"))
pid = wait("旧的打开了", 60, running)[0]
wait("界面出来了", 60, lambda: "设置" in do(pid, "tree"))
# 头一次用自己打开了「接模型」：关掉
print(do(pid, "press:关闭", "sleep:800"))
line = wait("新的下好了", 240, lambda: [l for l in do(pid, "tree").split("\n") if "重启更新到" in l])
shot("1-下好了")
if not line:
    print(do(pid, "tree"))
    about("没下好时")
    sys.exit(1)
print(line[0].strip())
print(do(pid, "press:重启更新到"))
fresh = wait("新的起来了", 60, lambda: [i for i in running() if i != pid])
wait("旧的退了", 30, lambda: pid not in running())
if fresh:
    wait("新的界面出来了", 60, lambda: "设置" in do(fresh[0], "tree"))
    time.sleep(3)
shot("2-换上了")
about("升级之后")
if fresh:
    print(do(fresh[0], "press:关闭", "sleep:800", "tree")[:3000])
    if not WIN and not MAC:
        print(do(fresh[0], "rect"))
        gnome.shell("Main.overview.show(); 0")
        shot("3-应用菜单里的图标")
