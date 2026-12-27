# Windows 的窗口按钮：和标题行一样高、图标在正中间，最大化上停着出贴靠布局；拖边改大小不会按着关闭。STEPS=caption_steps.py
import ctypes
import winreg

NEW = sys.getwindowsversion().build >= 22000
HIGH = 41  # 标题行除掉下面那条线
bad = []
ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))  # 放大以后也按真的点数量
alive = lambda: app.poll() is None
win = lambda: (lambda r: (r[0] + r[2], r[1], r))(at())  # 右、上、整个


def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)
    bad.extend([] if ok else [what])


def spot(n, s=1.0):
    """第几个按钮（0 关闭、1 最大化、2 最小化）的中间。系统的边框在右边外面还有 8 个点；铺满时四边都伸到屏幕外面"""
    r, t, box = win()
    return int(r - (8 + 23 + 46 * n) * s), int(max(t, 0) + (21 if NEW else 14) * s)


def grab(w, h):
    """屏幕上窗口右上角那一块，一行一行的颜色"""
    from ctypes import c_int, c_uint, c_uint32, c_void_p
    user, gdi = ctypes.WinDLL("user32"), ctypes.WinDLL("gdi32")
    user.GetDC.restype = gdi.CreateCompatibleDC.restype = gdi.CreateDIBSection.restype = c_void_p
    gdi.CreateCompatibleDC.argtypes = gdi.DeleteDC.argtypes = gdi.DeleteObject.argtypes = [c_void_p]
    gdi.CreateDIBSection.argtypes = [c_void_p, c_void_p, c_uint, c_void_p, c_void_p, c_uint]
    gdi.SelectObject.argtypes = user.ReleaseDC.argtypes = [c_void_p, c_void_p]
    gdi.BitBlt.argtypes = [c_void_p] + [c_int] * 4 + [c_void_p, c_int, c_int, c_uint]
    r, t, box = win()
    screen = user.GetDC(None)
    mine, bits = gdi.CreateCompatibleDC(screen), c_void_p()
    image = gdi.CreateDIBSection(mine, (ctypes.c_int32 * 11)(40, w, -h, 1 | 32 << 16), 0, ctypes.byref(bits), None, 0)
    gdi.SelectObject(mine, image)
    gdi.BitBlt(mine, 0, 0, w, h, screen, min(r - 8, user.GetSystemMetrics(0)) - w, max(t, 0), 0x00CC0020)
    gdi.GdiFlush()
    px = [v & 0xFFFFFF for v in (c_uint32 * (w * h)).from_address(bits.value)]
    gdi.DeleteDC(mine), gdi.DeleteObject(image), user.ReleaseDC(None, screen)
    return [px[y * w:(y + 1) * w] for y in range(h)]


def seen():
    """三个按钮真画出来了没有：那一块里，哪几个的位置有东西"""
    px = grab(146, 36)
    return "".join(name for i, name in enumerate("小大关") if len({px[y][x] for y in (range(11, 31) if NEW else range(7, 25)) for x in range(i * 46 + 26, i * 46 + 36)}) > 1)


def size(n, s=1.0):
    """第几个按钮（0 关闭、1 最大化、2 最小化）：亮着的底多高，图标从哪行到哪行、从哪列到哪列（按钮里面的）"""
    wide = round(46 * s)
    px = [row[-wide * (n + 1):][:wide] for row in grab(wide * 3, round(60 * s))]
    back = px[round(6 * s)][round(4 * s)]
    high = next((y for y in range(round(6 * s), len(px)) if px[y][round(4 * s)] != back), 0)
    ink = [(x, y) for y in range(round(5 * s), round((HIGH - 5) * s)) for x in range(round(10 * s), wide - round(10 * s)) if px[y][x] != back]
    xs, ys = [p[0] for p in ink] or [0], [p[1] for p in ink] or [0]
    return high, (min(ys), max(ys) + 1), (min(xs), max(xs) + 1)


def fits(what, n, s=1.0):
    """亮着时和标题行一样高（下面那条线是标题行的），图标上下左右都在正中"""
    high, (top, low), (left, over) = got = size(n, s)
    # 最大化的：布局一弹出来就盖住最下面几个点
    right(what, (HIGH - 5 if n == 1 else HIGH * s - 1) <= high <= HIGH * s + 1 and abs((top + low) / 2 - (1 + HIGH * s) / 2) <= 0.6 and abs((left + over) / 2 - 23 * s) <= 1, "底高", high, "图标", got[1:])


def menus():
    """系统的菜单出来了几张"""
    from ctypes import c_bool, c_ssize_t, c_void_p
    user, found = ctypes.WinDLL("user32"), []

    @ctypes.WINFUNCTYPE(c_bool, c_void_p, c_ssize_t)
    def each(h, _):
        name = ctypes.create_unicode_buffer(64)
        user.GetClassNameW(c_void_p(h), name, 64)
        found.extend([h] if name.value == "#32768" and user.IsWindowVisible(c_void_p(h)) else [])
        return True

    user.EnumWindows(each, 0)
    return len(found)


def light(on):
    key = winreg.CreateKey(winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
    for name in ("AppsUseLightTheme", "SystemUsesLightTheme"):
        winreg.SetValueEx(key, name, 0, winreg.REG_DWORD, int(on))
    ctypes.windll.user32.SendMessageTimeoutW(0xFFFF, 0x1A, 0, "ImmersiveColorSet", 2, 500, None)  # 设置里改时系统也这么说一声


light(True)
print("系统", sys.getwindowsversion().build)
subprocess.run(["taskkill", "/f", "/im", "StartMenuExperienceHost.exe"], capture_output=True)  # 试验机上一开始它盖着
start(size=None)
do("move:20,700", "sleep:300")
right("一打开，三个按钮都在", seen() == "小大关", seen())
for w, h in [(900, 600), (776, 500), (880, 560), (780, 500)]:
    do(f"place:120,100,{w},{h}", "sleep:700")
    right(f"改成 {w} 宽，三个按钮都在", seen() == "小大关", seen())
shot("平时")
was = at()
x, y = spot(1)
# 从画布上过去，停着
do(f"move:{x},{y + 120}", "sleep:200", f"move:{x},{y}", "sleep:120")
NEW and fits("最大化和标题行一样高，图标在正中", 1)
shot("停在最大化上", "sleep:1500")
x, y = spot(0)
shot("停在关闭上", f"move:{x - 200},{y + 200}", "sleep:600", f"move:{x},{y}", "sleep:700")
NEW and fits("关闭和标题行一样高，图标在正中", 0)
do(f"move:{x - 92},{y}", "sleep:400")
NEW and fits("最小化和标题行一样高，图标在正中", 2)
shot("挪开了", f"move:{x - 200},{y + 200}", "sleep:800")
# 压着关闭的上边、右上角、右边往外拖：是改大小
for name, (dx, dy), (tx, ty) in [("上边", (0, None), (0, -50)), ("右上角", (28, None), (40, -30)), ("右边", (28, 14), (60, 0))]:
    if name == "右上角" and not NEW:
        continue  # 系统自己的标题栏：那一角算哪边由它定
    do("place:120,100,776,500", "sleep:500")
    r, t, box = win()
    x = r - 31 + dx
    y = t + 2 if dy is None else t + dy
    if dy is None and not NEW:
        x = r - 300  # 系统自己的标题栏上，按钮顶上那一条算按钮的；按着挪开也不关
    do(f"drag:{x},{y},{x + tx},{y + ty}", "sleep:800")
    if not alive():
        right(f"拖{name}", False, "窗口关了")
        start(size=None)
        continue
    now = at()
    right(f"拖{name}是改大小", (now[2] > box[2]) == (tx > 0) and (now[3] > box[3]) == (ty < 0), box, "→", now)
do("place:120,100,776,500", "sleep:500")
x, y = spot(0)
do(f"drag:{x},{y},{x - 260},{y + 200}", "sleep:800")
right("按着关闭挪开再松手，不关", alive())
# 标题行：拖着走、双击、右键
do("place:120,100,776,500", "sleep:500")
r, t, box = win()
bar = t + (20 if NEW else 14)
do(f"drag:{r - 300},{bar},{r - 260},{bar + 60}", "sleep:800")
now = at()
right("拖标题行，窗口跟着走", abs(now[0] - box[0] - 40) < 20 and abs(now[1] - box[1] - 60) < 20 and now[2:] == box[2:], box, "→", now)
r, t, box = win()
shot("标题行上右键", f"right:{r - 300},{t + 20}", "sleep:700")
right("标题行上右键，出系统的菜单", menus() == 1, menus())
do("key:{ESC}", "sleep:300", f"double:{r - 300},{t + 20}", "sleep:1200")
big = at()
right("双击标题行，铺满", big[2] >= 1024, big)
shot("铺满", "move:500,400", "sleep:500")
x, y = spot(1)
shot("铺满，停在还原上", f"move:{x},{y + 120}", "sleep:200", f"move:{x},{y}", "sleep:1500")
do("move:500,400", "sleep:600", f"move:{x + 46},{y}", "sleep:400")
NEW and fits("铺满时也一样高、在正中", 0)
# 甩到屏幕最右上角也是关闭
do("move:500,400", "sleep:300", f"move:{big[0] + big[2] - 9},0", "sleep:400")
NEW and right("铺满时最右上角那一点是关闭", size(0)[0] >= HIGH - 1 and grab(146, 40)[6][-4] == 0xC42B1C, hex(grab(146, 40)[6][-4]))
do("move:500,400", "sleep:700")
# 铺满时最上面几行在屏幕外面：按的地方要对得上
for name in ("设置", "加号", "文件"):
    print(name, "在", do("where:" + name, quiet=True))
do("tree")
here = do("where:设置", quiet=True)
shot("铺满时开设置", f"click:{here}", "sleep:1200")
right("铺满时按得准", "通用" in do("tree", quiet=True))
do("key:{ESC}", "sleep:500")
x, y = spot(1)
do(f"click:{x},{y}", "sleep:1000")
right("按还原，回到原来那么大", at() == box, box, "→", at())
x, y = spot(1)
do(f"click:{x},{y}", "sleep:1000")
right("按最大化，铺满", at() == big, at())
do(f"click:{spot(1)[0]},{spot(1)[1]}", "sleep:1000")
x, y = spot(2)
do(f"click:{x},{y}", "sleep:1200")
small = at()
shot("最小化了")
subprocess.run([APP, "--config", os.path.join(ROOT, "config")], timeout=20)
time.sleep(1.5)
right("最小化，再点开回来", small != box and at() == box, small, "→", at())
shot("叫回来了")
# 选一个布局：左半边
if NEW:
    do("place:120,60,776,500", "sleep:500")
    x, y = spot(1)
    do(f"move:{x},{y + 120}", "sleep:200", f"move:{x},{y}", "sleep:1500")
    shot("布局出来了")
    # 弹出来的头一格是左半边；离按钮多远是按截图量的
    do(f"move:{x - 30},{y + 30}", "sleep:150", f"move:{x - 70},{y + 55}", "sleep:300", f"click:{x - 79},{y + 62}", "sleep:1500")
    now = at()
    right("点贴靠布局里的一格，窗口贴过去", now[2] < 1024 and now[3] >= 700, now)
    shot("贴过去了")
    do("key:{ESC}", "sleep:500")
do("place:120,100,776,500", "sleep:500", "press:设置", "sleep:900")
shot("开着设置")
do("key:{ESC}", "sleep:300", "press:终端", "sleep:2500", "press:在新窗口中打开", "sleep:2500")
shot("卡片的窗口")
do("rects")
do("press:放回主窗口", "sleep:1200", "press:终端", "sleep:500")
light(False)
time.sleep(2)
right("开着时换成深色，三个按钮都在", seen() == "小大关", seen())
shot("深色")
x, y = spot(1)
shot("深色，停在最大化上", f"move:{x},{y + 120}", "sleep:200", f"move:{x},{y}", "sleep:1500")
do("move:300,500", "press:设置", "sleep:900")
shot("深色，开着设置")
do("key:{ESC}", "sleep:500")
do("scale:2")
time.sleep(3)
do("place:60,40,900,640", "sleep:800")
shot("放大")
big = int(do("rect", quiet=True).split("dpi=")[1].split("/")[0]) / 96  # 屏幕小的给不到 150%
x, y = spot(1, big)
do(f"move:{x},{y + 150}", "sleep:200", f"move:{spot(0, big)[0]},{y}", "sleep:600")
NEW and fits(f"放大到 {big:.0%} 时也一样高、在正中", 0, big)
shot("放大，停在最大化上", f"move:{x},{y + 150}", "sleep:200", f"move:{x},{y}", "sleep:1500")
do("scale:0")
time.sleep(3)
do("place:120,100,820,520", "sleep:800")
x, y = spot(0)
do(f"click:{x},{y}", "sleep:1500")
right("按关闭，收起来", "没有窗口" in do("rects", quiet=True) or not do("rects", quiet=True).strip())
subprocess.run([APP, "--config", os.path.join(ROOT, "config")], timeout=20)
time.sleep(1.5)
box = at()
app.kill()
time.sleep(1)
start(size=None)
right("再开还是那么大、在那儿", at() == box, box, "→", at())
app.kill()
time.sleep(1)
light(True)

# 自己画的那三个（Linux 上是这样）：也是先认边、松手才算
start(size="776x500", env={"EDITH_FRAME": "own"})
do("place:120,100,776,500", "sleep:500")
shot("自己画的")
r, t, box = win()
for name, (x, y), (tx, ty) in [("上边", (r - 23, t + 2), (0, -50)), ("右边", (r - 2, t + 18), (60, 0))]:
    do(f"drag:{x},{y},{x + tx},{y + ty}", "sleep:800")
    right(f"自己画的：压着关闭拖{name}，是改大小", alive() and at() != box, box, "→", alive() and at())
    do("place:120,100,776,500", "sleep:500")
do(f"right:{r - 300},{t + 20}", "sleep:700")
right("自己画的：右键出系统的菜单", menus() == 1, menus())
do("key:{ESC}", "sleep:300", f"drag:{r - 23},{t + 18},{r - 260},{t + 200}", "sleep:800")
right("自己画的：按着关闭挪开，不关", alive() and at() == box)
do(f"click:{r - 69},{t + 18}", "sleep:900")
right("自己画的：最大化", at()[2] >= 1024, at())
do(f"click:{at()[0] + at()[2] - 69},{t + 18 - 100}", "sleep:1500")
right("自己画的：还原", at() == box, box, "→", at())
# 刚才那下在最大化上停过：等贴靠布局收了再点
do(f"move:{r - 400},{t + 300}", "sleep:900", f"click:{r - 23},{t + 18}", "sleep:1500")
shot("自己画的，点了关闭")
# 托盘图标还没放上去的，点关闭就是退出
left = "" if app.poll() == 0 else do("rects", quiet=True).strip()
right("自己画的：关闭", not left or "没有窗口" in left, app.poll(), left)
app.kill()
time.sleep(1)

# Windows 11 上也能要系统的标题栏；更早的一直是它
if NEW:
    start(size="776x500", env={"EDITH_FRAME": "system"})
    shot("系统的标题栏")
    app.kill()
print("◆ 不对的：", bad or "没有")
