# 显卡中途掉线：不崩，换一个接着画，写着的字、开着的几个窗口都在。STEPS=ruin_steps.py
import re

def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)


def said(since=0):
    log.flush()
    with open(os.path.join(OUT, "log.txt"), encoding="utf-8", errors="replace") as f:
        f.seek(since)
        return f.read()


def tree():
    return do("tree", quiet=True) or ""


# Windows 上由系统收走；Linux 上中间夹一层，说它没了（tools/lost）；Mac 上只能自己把它毁掉
LINUX = not WIN and not MAC
REMOVE = "remove" if WIN else "gpu"
LOST = os.path.join(OUT, "lost")
ENV = {"VK_LAYER_PATH": os.path.join(HERE, "lost"), "VK_INSTANCE_LAYERS": "VK_LAYER_EDITH_lost", "LOST": LOST, "WGPU_BACKEND": "vulkan"} if LINUX else {}


def lose(n):
    with open(LOST, "w") as f:
        f.write(str(n))


turns = 0
# 每次早几毫秒晚几毫秒：有时正画着一半
for name, first, more in [("在写", "慢慢跑", ()), ("停着", "", ()), ("开着 3D", "", ("--panel", "3d"))] * int(os.environ.get("ROUNDS", 1)):
    since = len(said().encode())
    start("--look", "paper,dark", *([] if LINUX else [x for i in range(6) for x in ("--ruin", f"{14 + i * 3},{REMOVE}{i * 5 if WIN else ''}")]), *more, env=ENV)
    do("press:新对话", "sleep:500")
    if first:
        say(first, 1000)
    do("set:给 EDITH 的话=掉线前写的")
    for _ in range(6 if LINUX else 0):
        turns = turns + 1
        lose(turns)
        # 停着不画就不碰显卡，画面还在；下一笔才知道
        do(f"set:给 EDITH 的话=掉线前写的 {turns}", quiet=True)
        time.sleep(3)
    time.sleep(3 if LINUX else 30)
    log_ = said(since)
    right(name + "：掉了六次都接着画", app.poll() is None and log_.count("接着画：") >= 6, "退出码", app.poll(), log_.count("接着画："), "次；崩在里面又接住的", log_.count("panicked"), "次；还画不出来", log_.count("还画不出来"), "次；最多", max([0, *map(int, re.findall(r"第 (\d+) 回要来", log_))]), "回才要来")
    right(name + "：写着的还在", "掉线前写的" in tree())
    do("set:给 EDITH 的话=掉线后写的", "sleep:800")
    right(name + "：还写得进去", "掉线后写的" in tree())
    shot(name + " 掉过六次")
    app.kill()
    time.sleep(3)

# 崩在 wgpu、驱动里的，日志里没有话：进程没了就说
if WIN:
    # 停着不动、开着两个窗口：没人碰它，也自己画回来
    since = len(said().encode())
    start("--look", "paper,dark", "--ruin", "3,remove40000")
    do("press:终端", "sleep:2500", "press:在新窗口中打开", "sleep:3000")
    shot("两个窗口，掉线前")
    before = said(since)
    for _ in range(60):
        if "把显卡设备收走" in said(since):
            break
        time.sleep(1)
    time.sleep(6)
    log_ = said(since)
    right("停着、两个窗口：都自己画回来", log_.count("接着画：") - before.count("接着画：") >= 2, log_[len(before):][-1500:])
    shot("两个窗口，掉线后")
    app.kill()
    time.sleep(3)

# 画到一半崩了：接住；一直崩就不是掉线，照常崩、留下记录
since = len(said().encode())
start("--look", "paper,dark", "--ruin", "10,slip1", "--ruin", "14,slip2")
time.sleep(18)
log_ = said(since)
right("画到一半崩了，接着画", app.poll() is None and log_.count("接着画：") >= 3 and log_.count("画到一半崩了") == 3, log_.count("接着画："), log_.count("画到一半崩了"))
shot("画到一半崩过")
app.kill()
time.sleep(3)
start("--look", "paper,dark", "--ruin", "10,slip9")
time.sleep(16)
right("一直崩：不硬撑", app.poll() is not None)
right("留下了记录", os.path.exists(os.path.join(ROOT, "config", "crash.log")))
