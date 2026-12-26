"""GNOME：键盘鼠标走它的远程桌面接口，输入法收得到；窗口在哪问 gnome-shell（要用 --unsafe-mode 起它，见 gnome.sh）。"""
import json, subprocess, time

from linux import ask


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


def key(code, down):
    hand("NotifyKeyboardKeycode", "(ub)", code, down)
    time.sleep(0.02)


BUTTONS = {"left": 0x110, "right": 0x111}


def move(x, y):
    # 只能说挪多少：问它现在在哪，差多少挪多少。中间撞上屏幕的边会差一截，再来一回
    for _ in range(4):
        at = shell("global.get_pointer().slice(0, 2)")
        if abs(at[0] - x) < 2 and abs(at[1] - y) < 2:
            break
        hand("NotifyPointerMotionRelative", "(dd)", float(x - at[0]), float(y - at[1]))
        time.sleep(0.08)


def button(which, down):
    hand("NotifyPointerButton", "(ib)", BUTTONS[which], down)
    time.sleep(0.04)


def nudge(x, y):
    hand("NotifyPointerMotionRelative", "(dd)", float(x), float(y))


def wheel(n):
    hand("NotifyPointerAxisDiscrete", "(ui)", 0, -n)


def windows(pid):
    return shell("""global.get_window_actors().map(a => a.meta_window).filter(w => w.get_pid() == %d).map(w => {
      const r = w.get_frame_rect(); const app = imports.gi.Shell.WindowTracker.get_default().get_window_app(w);
      return { x: r.x, y: r.y, w: r.width, h: r.height, title: w.get_title(), cls: w.get_wm_class(), app: app ? app.get_id() : '', name: app ? app.get_name() : '',
        x11: w.get_client_type() == 1, front: w.has_focus() }; })""" % pid) or []


def front(pid):
    shell("{ const l = global.get_window_actors().map(a => a.meta_window).filter(w => w.get_pid() == %d); if (l.length) l[l.length - 1].activate(global.get_current_time()); 0 }" % pid)


def place(pid, x, y, w, h):
    """摆到哪、多大"""
    shell("{ const l = global.get_window_actors().map(a => a.meta_window).filter(w => w.get_pid() == %d); if (l.length) l[l.length - 1].move_resize_frame(true, %d, %d, %d, %d); 0 }" % (pid, x, y, w, h))


def ahead():
    """前面的是谁"""
    return shell("global.display.focus_window ? global.display.focus_window.get_wm_class() : ''")


def shot(file):
    ask("org.gnome.Shell", "/org/gnome/Shell/Screenshot", "org.gnome.Shell.Screenshot", "Screenshot", "(bbs)", True, False, file)


def banner():
    """弹着的通知：（正中间在哪、写了什么）"""
    said = shell("""(() => { const t = Main.messageTray; const b = t._banner; if (!b) return null; const [x, y] = b.get_transformed_position(); const [w, h] = b.get_transformed_size();
      return [x + w / 2, y + h / 2, t._notification.source.title + ' / ' + t._notification.title + ' / ' + t._notification.body]; })()""")
    return said and [int(said[0]), int(said[1]), said[2]]


def tray():
    """托盘图标的扩展（Ubuntu 自带、默认开着的那种）"""
    for name in shell("Main.extensionManager.getUuids()") or []:
        if "appindicator" in name.lower():
            shell(f"Main.extensionManager.enableExtension('{name}')")
    time.sleep(3)


def lang(tap):
    """换到下一个输入法"""
    tap(57, 125)
    return subprocess.run(["gsettings", "get", "org.gnome.desktop.input-sources", "sources"], capture_output=True, text=True).stdout.strip()
