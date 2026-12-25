"""KDE Plasma 6：键盘鼠标走 KWin 的 fake_input（要用 KWIN_WAYLAND_NO_PERMISSION_CHECKS=1 起它，见 kde.sh）；窗口在哪在 KWin 里跑脚本问；截图走 ScreenShot2。"""
import json, os, socket, struct, subprocess, tempfile, threading, time

from gi.repository import Gio, GLib
from linux import ask, bus

# 自己连上 Wayland，只用得着那一个接口
wire = socket.socket(socket.AF_UNIX)
wire.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))


def send(thing, what, body=b""):
    wire.sendall(struct.pack("=II", thing, (8 + len(body)) << 16 | what) + body)


def word(s):
    raw = s.encode() + b"\0"
    return struct.pack("=I", len(raw)) + raw + b"\0" * (-len(raw) % 4)


fixed = lambda v: int(v * 256)
send(1, 1, struct.pack("=I", 2))  # wl_display.get_registry
send(1, 0, struct.pack("=I", 3))  # wl_display.sync
got, hand, over = b"", None, False
while not over:
    got += wire.recv(65536)
    while len(got) >= 8 and len(got) >= (size := struct.unpack("=I", got[4:8])[0] >> 16):
        thing, what = struct.unpack("=I", got[:4])[0], struct.unpack("=I", got[4:8])[0] & 0xFFFF
        body, got = got[8:size], got[size:]
        over = over or thing == 3
        if thing == 2 and what == 0:
            n = struct.unpack("=I", body[4:8])[0]
            if body[8 : 7 + n] == b"org_kde_kwin_fake_input":
                hand = struct.unpack("=I", body[:4])[0]
assert hand is not None, "KWin 没给 fake_input"
send(2, 0, struct.pack("=I", hand) + word("org_kde_kwin_fake_input") + struct.pack("=II", 4, 4))
send(4, 0, word("look") + word("look"))  # authenticate
BUTTONS = {"left": 0x110, "right": 0x111}


def key(code, down):
    send(4, 10, struct.pack("=II", code, down))
    time.sleep(0.02)


def move(x, y):
    send(4, 9, struct.pack("=ii", fixed(x), fixed(y)))
    time.sleep(0.08)


def nudge(x, y):
    send(4, 1, struct.pack("=ii", fixed(x), fixed(y)))


def button(which, down):
    send(4, 2, struct.pack("=II", BUTTONS[which], down))
    time.sleep(0.04)


def wheel(n):
    send(4, 3, struct.pack("=Ii", 0, fixed(-15 * n)))


said = []
face = Gio.DBusNodeInfo.new_for_xml("<node><interface name='look.Say'><method name='Say'><arg type='s' direction='in'/></method></interface></node>").interfaces[0]


def hear(_bus, _from, _path, _face, _method, args, reply):
    said.append(args.unpack()[0])
    reply.return_value(None)


bus.register_object("/look", face, hear, None, None)


def shell(code):
    """在 KWin 里算一个式子，回它的值"""
    said.clear()
    with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False) as file:
        file.write(f"let said; try {{ said = {code}; }} catch (e) {{ said = '出错 ' + e; }} callDBus('{bus.get_unique_name()}', '/look', 'look.Say', 'Say', JSON.stringify(said === undefined ? null : said));")
    n = ask("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "loadScript", "(ss)", file.name, file.name)[0]
    ask("org.kde.KWin", f"/Scripting/Script{n}", "org.kde.kwin.Script", "run")
    begun = time.time()
    while not said and time.time() - begun < 5:
        GLib.MainContext.default().iteration(False) or time.sleep(0.005)
    ask("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "unloadScript", "(s)", file.name)
    os.unlink(file.name)
    return json.loads(said[0]) if said else print("KWin 没回话：", code[:80])


ONE = """({ x: Math.round(w.frameGeometry.x), y: Math.round(w.frameGeometry.y), w: Math.round(w.frameGeometry.width), h: Math.round(w.frameGeometry.height), title: w.caption, cls: String(w.resourceClass), app: w.desktopFileName, name: '',
  x11: String(w).includes('X11'), front: w === workspace.activeWindow, pid: w.pid, bar: w.dock, note: w.notification || w.criticalNotification, bare: w.noBorder })"""


def windows(pid):
    return shell("workspace.stackingOrder.filter(w => w.pid == %d && !w.deleted && !w.minimized).map(w => %s)" % (pid, ONE)) or []


def front(pid):
    shell("(() => { const l = workspace.stackingOrder.filter(w => w.pid == %d); if (l.length) workspace.activeWindow = l[l.length - 1]; return l.length; })()" % pid)


def place(pid, x, y, w, h):
    """摆到哪、多大"""
    shell("(() => { const l = workspace.stackingOrder.filter(w => w.pid == %d); if (l.length) l[l.length - 1].frameGeometry = { x: %d, y: %d, width: %d, height: %d }; return l.length; })()" % (pid, x, y, w, h))


def ahead():
    """前面的是谁"""
    return shell("workspace.activeWindow ? String(workspace.activeWindow.resourceClass) : ''")


def shot(file):
    from PIL import Image

    out, into = os.pipe()
    raw = []
    reader = threading.Thread(target=lambda: raw.append(open(out, "rb").read()))
    reader.start()
    fds = Gio.UnixFDList.new_from_array([into])  # 这一头归它了
    how = bus.call_with_unix_fd_list_sync("org.kde.KWin", "/org/kde/KWin/ScreenShot2", "org.kde.KWin.ScreenShot2", "CaptureWorkspace", GLib.Variant("(a{sv}h)", ({"include-cursor": GLib.Variant("b", True), "native-resolution": GLib.Variant("b", True)}, 0)), None, 0, 30000, fds, None)[0].unpack()[0]
    del fds
    reader.join(20)
    # QImage 的格式：4、5、6 是 BGRA 的顺序，16、17、18 是 RGBA
    Image.frombuffer("RGBA", (how["width"], how["height"]), raw[0], "raw", "BGRA" if how["format"] < 16 else "RGBA", how["stride"], 1).convert("RGB").save(file)


def panel():
    return int(subprocess.run(["pgrep", "-x", "plasmashell"], capture_output=True, text=True).stdout or 0)


def names(pid):
    """这个程序的窗口里都写了什么（读屏看到的）"""
    from linux import tree

    return [n for n in (node.get_name() for node, _ in tree(pid)) if n]


def banner():
    """弹着的通知：（正中间在哪、写了什么）"""
    for w in windows(panel()):
        if w["note"]:
            return [w["x"] + w["w"] // 2, w["y"] + w["h"] // 2, " / ".join(n for n in names(panel()) if "做完" in n or "确认" in n or n == "EDITH")]


def tray():
    """托盘图标本来就有"""
    time.sleep(1)


def icon(name):
    """托盘里那个图标在屏幕上哪。任务栏上那一格也叫这个名字，托盘在它右边"""
    from linux import Atspi, tree

    bars = [w for w in windows(panel()) if w["bar"]]
    spots = []
    for node, _ in tree(panel()):
        if bars and (node.get_name() or "").startswith(name) and node.get_component_iface():
            r = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
            if 0 < r.width < 100:
                spots.append((bars[-1]["x"] + r.x + r.width // 2, bars[-1]["y"] + r.y + r.height // 2, node.get_role_name()))
    print("叫这个名字的：", spots)
    return max(spots)[:2] if spots and max(spots)[0] > 1000 else None


def tasks():
    """任务栏上有哪些窗口"""
    from linux import Atspi, tree

    return [node.get_name() for node, _ in tree(panel()) if node.get_name() and node.get_role_name() != "label" and (r := node.get_component_iface() and node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)) and 100 < r.x < 1000 and 30 < r.width < 80]


def lang(tap):
    """换到另一个输入法"""
    now = lambda *a: subprocess.run(["fcitx5-remote", *a], capture_output=True, text=True).stdout.strip()
    now("-s", "keyboard-us" if now("-n") == "pinyin" else "pinyin")
    time.sleep(0.3)
    return now("-n")
