"""在 Linux 的 GNOME 上照人的样子操作一个窗口，步骤的写法同 win.ps1（tree、press、set、click、key、vk、lang、rect、shot……）。
读屏走 AT-SPI；键盘鼠标走 GNOME 的远程桌面接口，输入法收得到；窗口在哪问 gnome-shell（要用 --unsafe-mode 起它）。"""
import json, re, subprocess, time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib

bus = Gio.bus_get_sync(Gio.BusType.SESSION)


def ask(name, path, face, method, kind=None, *args):
    return bus.call_sync(name, path, face, method, GLib.Variant(kind, args) if kind else None, None, 0, 30000, None).unpack()


def shell(code):
    """在 gnome-shell 里跑一段，回它的值"""
    ok, said = ask("org.gnome.Shell", "/org/gnome/Shell", "org.gnome.Shell", "Eval", "(s)", code)
    if not ok:
        print("gnome-shell 说：", said)
        return None
    return json.loads(said) if said else None


MUTTER = "org.gnome.Mutter.RemoteDesktop"
remote = ask(MUTTER, "/org/gnome/Mutter/RemoteDesktop", MUTTER, "CreateSession")[0]
hand = lambda method, kind=None, *args: ask(MUTTER, remote, MUTTER + ".Session", method, kind, *args)
hand("Start")
CODES = {c: n for row, first in [("1234567890-=", 2), ("qwertyuiop[]", 16), ("asdfghjkl;'`", 30), ("\\zxcvbnm,./", 43)] for n, c in enumerate(row, first)}
CODES |= {" ": 57, "ESC": 1, "BACKSPACE": 14, "TAB": 15, "ENTER": 28, "UP": 103, "LEFT": 105, "RIGHT": 106, "DOWN": 108, "DELETE": 111, "HOME": 102, "END": 107}
SHIFTED = dict(zip('~!@#$%^&*()_+{}|:"<>?', ["`", *"1234567890-=[]\\;'", ",", ".", "/"]))
CTRL, SHIFT, ALT, SUPER = 29, 42, 56, 125


def key(code, down):
    hand("NotifyKeyboardKeycode", "(ub)", code, down)
    time.sleep(0.02)


def tap(code, *held):
    for k in held:
        key(k, True)
    key(code, True)
    key(code, False)
    for k in reversed(held):
        key(k, False)
    time.sleep(0.03)


def letter(c, *held):
    if c in SHIFTED:
        tap(CODES[SHIFTED[c]], *held, SHIFT)
    elif c.isupper():
        tap(CODES[c.lower()], *held, SHIFT)
    else:
        tap(CODES[c], *held)


def keys(what):
    """SendKeys 的写法：{ESC}、{BACKSPACE 7}、^k（Ctrl）、%x（Alt）、+x（Shift），别的照打"""
    held = []
    for word in re.findall(r"\{[^}]+\}|.", what):
        if word in "^%+":
            held.append({"^": CTRL, "%": ALT, "+": SHIFT}[word])
            continue
        if len(word) > 1:
            name, _, times = word[1:-1].partition(" ")
            for _ in range(int(times or 1)):
                tap(CODES[name], *held)
        else:
            letter(word, *held)
        held = []


# 头一个键按下去时系统才插上这把键盘，那一下窗口收不到：先空按一下。鼠标也一样
tap(SHIFT)
hand("NotifyPointerMotionRelative", "(dd)", 1.0, 1.0)
BUTTONS = {"left": 0x110, "right": 0x111}


def move(x, y):
    # 只能说挪多少：先挪到右下角（左上角是「活动」），再往回
    w, h = shell("[global.stage.width, global.stage.height]")
    hand("NotifyPointerMotionRelative", "(dd)", 20000.0, 20000.0)
    hand("NotifyPointerMotionRelative", "(dd)", float(x - (w - 1)), float(y - (h - 1)))
    time.sleep(0.08)


def button(which, down):
    hand("NotifyPointerButton", "(ib)", BUTTONS[which], down)
    time.sleep(0.04)


def click(x, y, which="left", times=1):
    move(x, y)
    for _ in range(times):
        button(which, True)
        button(which, False)


def windows(pid):
    return shell("""global.get_window_actors().map(a => a.meta_window).filter(w => w.get_pid() == %d).map(w => {
      const r = w.get_frame_rect(); const app = imports.gi.Shell.WindowTracker.get_default().get_window_app(w);
      return { x: r.x, y: r.y, w: r.width, h: r.height, title: w.get_title(), cls: w.get_wm_class(), app: app ? app.get_id() : '', name: app ? app.get_name() : '',
        x11: w.get_client_type() == 1, front: w.has_focus() }; })""" % pid) or []


def front(pid):
    shell("{ const l = global.get_window_actors().map(a => a.meta_window).filter(w => w.get_pid() == %d); if (l.length) l[l.length - 1].activate(global.get_current_time()); 0 }" % pid)


def tree(pid):
    """一样样往下数：（东西，深几层）"""
    desk = Atspi.get_desktop(0)
    todo = []
    for i in range(desk.get_child_count()):
        app = desk.get_child_at_index(i)
        if app and app.get_process_id() == pid:
            todo = [(app, 0)]
    while todo:
        node, deep = todo.pop(0)
        try:
            yield node, deep
            todo = [(k, deep + 1) for k in (node.get_child_at_index(i) for i in range(node.get_child_count())) if k] + todo
        except GLib.Error:
            continue


def find(pid, name):
    for node, _ in tree(pid):
        if (node.get_name() or "").startswith(name):
            return node
    print(f"没有「{name}」")


def middle(pid, node):
    """它的正中间在屏幕上哪（窗口自己不知道自己在哪，问 gnome-shell）"""
    r, w = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW), windows(pid)[-1]
    return w["x"] + r.x + r.width // 2, w["y"] + r.y + r.height // 2


def run(pid, steps):
    """照着做，回说的话"""
    said = []
    if pid and any(s.split(":")[0] not in ("tree", "rect", "sleep", "shot") for s in steps):
        front(pid)
        time.sleep(0.2)
    for step in steps:
        do, _, what = step.partition(":")
        if do == "sleep":
            time.sleep(int(what) / 1000)
        elif do == "tree":
            for node, deep in tree(pid):
                name, kind = node.get_name() or "", node.get_role_name()
                text = node.get_text_iface() if kind in ("entry", "text", "terminal") else None
                value = "=" + Atspi.Text.get_text(text, 0, -1) if text else ""
                if name or value:
                    said.append(f"{'  ' * deep}{kind} 「{name}」{value}")
        elif do == "press":
            node = find(pid, what)
            if node:
                action = node.get_action_iface()
                if not (action and action.get_n_actions() and action.do_action(0)):
                    click(*middle(pid, node))
        elif do == "set":
            name, _, text = what.partition("=")
            node = find(pid, name)
            if node and not (node.get_editable_text_iface() and Atspi.EditableText.set_text_contents(node.get_editable_text_iface(), text)):
                said.append(f"「{name}」填不了字")
        elif do in ("click", "double", "right", "move"):
            x, y = map(int, what.split(","))
            move(x, y) if do == "move" else click(x, y, "right" if do == "right" else "left", 2 if do == "double" else 1)
        elif do == "drag":
            x, y, tx, ty = map(int, what.split(","))
            move(x, y)
            button("left", True)
            for i in range(1, 11):
                hand("NotifyPointerMotionRelative", "(dd)", (tx - x) / 10, (ty - y) / 10)
                time.sleep(0.03)
            button("left", False)
        elif do == "wheel":
            x, y, n = map(int, what.split(","))
            move(x, y)
            hand("NotifyPointerAxisDiscrete", "(ui)", 0, -n)
        elif do == "key":
            keys(what)
        elif do == "vk":
            for c in what:
                letter(c)
                time.sleep(0.08)
        elif do == "lang":
            # 换到下一个
            said.append(f"输入法：{subprocess.run(['gsettings', 'get', 'org.gnome.desktop.input-sources', 'sources'], capture_output=True, text=True).stdout.strip()}")
            tap(CODES[" "], SUPER)
        elif do == "rect":
            all_of = windows(pid)
            if all_of:
                w = max(all_of, key=lambda w: w["w"] * w["h"])
                said.append(f"{w['x']},{w['y']},{w['w']},{w['h']} {w['title']} {'X11' if w['x11'] else 'Wayland'} 类={w['cls']} 应用={w['app']}「{w['name']}」{'在前面' if w['front'] else ''}")
            else:
                said.append("没有窗口")
        elif do == "shot":
            ask("org.gnome.Shell", "/org/gnome/Shell/Screenshot", "org.gnome.Shell.Screenshot", "Screenshot", "(bbs)", True, False, what)
        else:
            said.append(f"不认识 {step}")
    return "\n".join(said)
