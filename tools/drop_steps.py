# 从桌面自带的文件管理器往窗口里拖文件（Wayland 上是我们自己接的）
import base64, shutil

desk = linux.desk
HERE_IS = os.path.join(os.path.abspath(ROOT), "要拖的")
os.makedirs(os.path.join(HERE_IS, "账本"), exist_ok=True)
open(os.path.join(HERE_IS, "店 铺+100%.txt"), "w", encoding="utf-8").write("卖什么都行\n")
open(os.path.join(HERE_IS, "图.png"), "wb").write(base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="))
MANAGER = "dolphin" if linux.KDE else "nautilus"


def carry(x, y, tx, ty, name=None):
    """按住、慢慢挪过去、停一停（截一张）、松开"""
    desk.move(x, y)
    time.sleep(0.3)
    desk.button("left", True)
    time.sleep(0.2)
    for i in range(20):
        desk.nudge((tx - x) / 20, (ty - y) / 20)
        time.sleep(0.04)
    time.sleep(0.8)
    if name:
        shot(name)
    desk.button("left", False)
    time.sleep(1.5)


def attached():
    """输入框里附着哪些"""
    return [l.strip() for l in do("tree", quiet=True).splitlines() if any(n in l for n in ("店 铺", "图.png", "账本"))]


def still():
    """原来的都还在：附上只是抄个地址，不该挪走、删掉"""
    there = sorted(os.path.relpath(os.path.join(d, f), HERE_IS) for d, dirs, files in os.walk(HERE_IS) for f in dirs + files)
    return "原来的都在" if there == ["图.png", "店 铺+100%.txt", "账本"] else f"原来的变了：{there}"


def pid_of(name):
    return int(subprocess.run(["pgrep", "-n", "-x", name], capture_output=True, text=True).stdout or 0)


start(size="900x640")
for _ in range(10):  # 刚出来时桌面还没摆它，挪了不算
    time.sleep(1)
    if at()[:2] == [960, 100]:
        break
    desk.place(app.pid, 960, 100, 900, 640)
print("我们的窗口", at())
for way in ["Wayland", "X11"]:
    env = {**os.environ, **({"QT_QPA_PLATFORM": "xcb", "GDK_BACKEND": "x11"} if way == "X11" else {})}
    subprocess.Popen([MANAGER, "--new-window", HERE_IS], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(7)
    them = pid_of(MANAGER)
    desk.place(them, 40, 100, 860, 640)
    time.sleep(1.5)
    print(way, "文件管理器：", desk.windows(them))
    for name in ["店 铺", "图", "账本"]:
        node = linux.find(them, name)
        if not node:
            print("\n".join(f"{'  ' * d}{n.get_role_name()} {n.get_name()}" for n, d in linux.tree(them) if n.get_name())[:4000])
            break
        x, y = linux.middle(them, node)
        print("从", x, y)
        carry(x, y, 1500, 350, f"{way} 拖着{name}" if name == "店 铺" else None)
        print(f"放下了「{name}」：", attached())
    shot(way + " 都放下了")
    # 三个一起
    for _ in range(3):
        do("press:去掉", quiet=True)
    desk.front(them)
    linux.tap(linux.CODES["a"], linux.CTRL)
    time.sleep(0.5)
    carry(x, y, 1500, 350, f"{way} 三个一起拖")
    print("三个一起：", attached(), still())
    if way == "X11":  # 多拖几遍：有的桌面隔三差五给空的
        for i in range(6):
            do("press:去掉", quiet=True)
            carry(x, y, 1500, 350)
            if not any("账本" in a for a in attached()):
                print("第", i + 1, "遍没附上：", attached())
    # 拖过去又拖回来：不附。松在空白的地方：松在文件夹上，文件管理器会把选中的挪进去
    before = attached()
    if node:
        desk.move(x, y)
        desk.button("left", True)
        for tx, ty in ((1500 - x, 350 - y), (x - 1500, 650 - 350)):
            for i in range(20):
                desk.nudge(tx / 20, ty / 20)
                time.sleep(0.03)
            time.sleep(0.5)
        shot(way + " 又拖回来")
        desk.button("left", False)
        time.sleep(1)
    print("又拖回来：", "没变" if attached() == before else attached(), still())
    subprocess.run(["pkill", "-x", MANAGER])
    time.sleep(1)
    # 换一个新的对话，附着的清掉
    for _ in range(6):
        do("press:去掉", quiet=True)
    print("清掉以后：", attached())
# 拖的是一段字：不收，也不该出毛病
open(os.path.join(HERE_IS, "字.txt"), "w", encoding="utf-8").write("一二三四五六七八九十" * 3 + "\n")
editor = subprocess.Popen(["kwrite" if linux.KDE else "gnome-text-editor", os.path.join(HERE_IS, "字.txt")], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
time.sleep(4)
them = editor.pid if desk.windows(editor.pid) else pid_of("gnome-text-edit")
desk.place(them, 40, 100, 860, 640)
time.sleep(1)
desk.front(them)
linux.tap(linux.CODES["a"], linux.CTRL)
time.sleep(0.5)
carry(160, 100 + (118 if linux.KDE else 62), 1500, 350, "拖着一段字")
print("放下一段字：", attached(), "客户端还在" if app.poll() is None else "客户端没了")
editor.kill()
# 拖的是网页链接：和文件一样叫 text/uri-list，可是没有文件
if not linux.KDE:
    code = """import gi
gi.require_version('Gtk', '4.0')
from gi.repository import Gdk, GLib, Gtk
def up(app):
    w = Gtk.ApplicationWindow(application=app, title='链接', child=Gtk.Label(label='拖我'))
    d = Gtk.DragSource(actions=Gdk.DragAction.COPY)
    d.connect('prepare', lambda *_: Gdk.ContentProvider.new_for_bytes('text/uri-list', GLib.Bytes.new(b'https://example.com/a.png\\r\\n')))
    w.add_controller(d)
    w.present()
a = Gtk.Application(application_id='look.Link')
a.connect('activate', up)
a.run()"""
    link = subprocess.Popen(["/usr/bin/python3", "-c", code])
    time.sleep(4)
    desk.place(link.pid, 40, 100, 400, 300)
    time.sleep(1)
    carry(240, 280, 1500, 350, "拖着网页链接")
    print("放下网页链接：", attached(), "客户端还在" if app.poll() is None else "客户端没了")
    link.kill()
app.kill()
time.sleep(1)
