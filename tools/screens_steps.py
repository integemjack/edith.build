# 两块屏幕、放大比例不一样：来回挪、拖、铺满、拔掉、重开，看窗口在哪、多大、点得准不准。接屏幕的在 screens.py
import screens

BIG = 2 if MAC else 1.5
X11 = {"WAYLAND_DISPLAY": ""} if os.environ.get("X11") else {}
KNOWS = WIN or MAC or X11  # Wayland 不告诉程序窗口在哪，由桌面放
bad = []


def lay(*scales):
    """接上、拔掉以后，Windows 会把头一块改回 1024×768"""
    now = screens.set_up(*scales)
    if WIN:
        do("screen:1920,1080")
        time.sleep(2)
        now = screens.every()
        print("屏幕：", now)
    return now


one, two = lay(1, BIG)


def check(name, ok, *more):
    print("◆", name, "：对" if ok else "：✗ 不对", *more, flush=True)
    bad.extend([] if ok else [name])


def lies(r):
    """在第几块屏幕上（看正中间）、按点算多大。Windows、X11 说的是像素"""
    x, y = r[0] + r[2] / 2, r[1] + r[3] / 2
    now = screens.every()
    i = next((i for i, s in enumerate(now) if s[0] <= x < s[0] + s[2] and s[1] <= y < s[1] + s[3]), None)
    if i is None:
        return 0, r[2], r[3]
    s = now[i][4] if WIN else 1
    return i + 1, round(r[2] / s), round(r[3] / s)


def rects():
    return [[int(v) for v in line.split(" ")[0].split(",")] for line in do("rects", quiet=True).splitlines() if line[:1] in "-0123456789"]


near = lambda a, b, by=6: all(abs(m - n) <= by for m, n in zip(a, b))


def aim(name):
    """照读屏说的位置，真的点它一下"""
    spot = do("where:" + name, quiet=True).splitlines()[-1]
    if "," in spot:
        do("click:" + spot, "sleep:900")
    return spot


def clicks(when):
    a = aim("新对话")
    fresh = "有什么可以帮你" in do("tree", quiet=True)
    b = aim("看看排版的样子")
    check(when + "，点得准", fresh and "有什么可以帮你" not in do("tree", quiet=True), "新对话", a, "会话", b)


def leave():
    if MAC:  # Mac 上这样开的不听「--quit」
        do("quit")
    else:
        subprocess.run([APP, "--config", os.path.join(ROOT, "config"), "--quit"], capture_output=True, timeout=30)
    for _ in range(30):
        if app.poll() is not None:
            break
        time.sleep(0.3)
    else:
        print("退不掉")
        app.kill()
    time.sleep(1)


def again():
    """正常退出再打开"""
    leave()
    start(size=None, env=X11)
    time.sleep(1)


def bar(r):
    """标题行正中间"""
    s = (one if lies(r)[0] == 1 else two)[4] if WIN else 1
    return r[0] + r[2] // 2, r[1] + round(20 * s)


start(size=None, env=X11)
say("看看排版的样子", 4000)
say("干活", 9000)
if MAC:  # 第二块只有 900 高，还有菜单栏：头一次那么大放不下
    x, y = at()[:2]
    do(f"place:{x},{y},1200,780", "sleep:1500")
size = lies(at())[1:]
print("头一次", at(), size)
clicks("第一块上")
shot("第一块上")

# 挪到第二块（系统挪的：Win+Shift+方向键那种）
x, y, w, h = at()
do(f"place:{two[0] + 60},{two[1] + 50},{w},{h}", "sleep:1500")
check("挪到第二块，还是那么大", lies(at())[0] == 2 and near(lies(at())[1:], size), at(), lies(at()))
clicks("第二块上")
shot("第二块上")

# 用鼠标拖标题行回第一块，再拖过去
x, y = bar(at())
do(f"drag:{x},{y},{one[0] + 900},{one[1] + 120}", "sleep:1500")
check("拖回第一块", lies(at())[0] == 1 and near(lies(at())[1:], size), at(), lies(at()))
clicks("拖回第一块")
shot("拖回第一块")
x, y = bar(at())
do(f"drag:{x},{y},{two[0] + two[2] // 2},{two[1] + 90}", "sleep:1500")
check("又拖到第二块", lies(at())[0] == 2 and near(lies(at())[1:], size), at(), lies(at()))
clicks("又拖到第二块")

# 关了再开：还在第二块、还是那么大
had = at()
again()
check("重开", (not KNOWS or near(at(), had)) and near(lies(at())[1:], size), had, at(), lies(at()))
clicks("重开")
shot("重开")

# 铺满第二块，关了再开
had = at()
x, y = bar(had)
do(f"double:{x},{y}", "sleep:1500")
full = at()
check("铺满第二块", lies(full)[0] == 2 and full[2] > two[2] * 0.9, full)
again()
check("铺满着重开", near(at(), full, 12) or (not KNOWS and at()[2] > one[2] * 0.9), full, at())
clicks("铺满着重开")
shot("铺满着重开")
x, y = bar(at())
do(f"double:{x},{y}", "sleep:1500")
check("放回原来那么大", near(lies(at())[1:], size), had, at(), lies(at()))

# 从第二块把一段会话拖到第一块：单独一个窗口，在手底下
if not near(lies(at()), [2], 0):
    do(f"place:{two[0] + 60},{two[1] + 50},{at()[2]},{at()[3]}", "sleep:1500")
main = at()
aim("新对话")
spot = do("where:看看排版的样子", quiet=True).splitlines()[-1]
to = [one[0] + 700, one[1] + 200]
do(f"drag:{spot},{to[0]},{to[1]}", "sleep:4000")
new = [r for r in rects() if not near(r, main, 3)]
print("几个窗口", rects(), "原来", main)
if new:
    r = new[0]
    inside = r[0] <= to[0] <= r[0] + r[2] and r[1] <= to[1] <= r[1] + r[3]
    check("拖出来的窗口在手底下", not KNOWS or (inside and lies(r)[0] == 1), r, "手在", to)
    check("拖出来的窗口多大", near(lies(r)[1:], [720, 780]), lies(r))
else:
    check("拖出来一个窗口", False)
shot("拖出来一段")
again()

# 第二块拔了：窗口得看得见
if lies(at())[0] != 2:
    do(f"place:{two[0] + 60},{two[1] + 50},{at()[2]},{at()[3]}", "sleep:1500")
lay(1)
time.sleep(1)
r = at()
seen = lambda r: one[0] - 8 <= r[0] and one[1] - 8 <= r[1] and r[0] + r[2] <= one[0] + one[2] + 8 and r[1] + r[3] <= one[1] + one[3] + 8
check("拔了第二块，窗口在第一块上", lies(r)[0] == 1, r, lies(r))
clicks("拔了以后")
shot("拔了第二块")
again()
check("拔了以后重开", lies(at())[0] == 1 and seen(at()), at(), lies(at()))

# 记着的是第二块，打开时它不在
one, two = lay(1, BIG)
w, h = at()[2:]
do(f"place:{two[0] + 60},{two[1] + 50},{w},{h}", "sleep:1500")
print("又挪到第二块", at(), lies(at()))
size = lies(at())[1:]
leave()
lay(1)
start(size=None, env=X11)
time.sleep(1)
check("上次那块不在了", lies(at())[0] == 1 and seen(at()) and near(lies(at())[1:], size, 60), at(), lies(at()))
shot("上次那块不在了")

# 开着的时候改第一块的比例
if not MAC:
    lay(1.5)
    check("开着时改成一倍半", lies(at())[0] == 1, at(), lies(at()))
    clicks("改成一倍半")
    shot("改成一倍半")
    lay(1)
    check("开着时改回来", lies(at())[0] == 1, at(), lies(at()))
    clicks("改回来")
print("◆ 不对的：", bad or "没有")
