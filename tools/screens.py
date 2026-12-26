"""两块屏幕：各多大、放大几倍、接上还是拔了。look.py 的步骤里用（screens_steps.py）。
GNOME：gnome.sh 起它时 SCREEN2=宽x高；KDE：SCREENS=2；Windows 用 screens.ps1（先 build）；Mac 用 screens.m（编好的放在 SCREENS 里）。"""
import os, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
WIN, MAC = os.name == "nt", sys.platform == "darwin"
held = None


def tool(*args):
    how = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "screens.ps1")] if WIN else [os.environ["SCREENS"]]
    out = subprocess.run([*how, *map(str, args)], capture_output=True)
    return (out.stdout + out.stderr).decode("utf-8", "replace").strip()


def every():
    """从左到右：[左, 上, 宽, 高, 放大几倍]"""
    if WIN or MAC:
        said = [[*map(int, line.split()[0].split(",")), float(line.split()[1])] for line in tool("list").splitlines() if line[:1] in "-0123456789"]
    elif os.environ.get("XDG_CURRENT_DESKTOP") == "KDE":
        from linux import desk

        said = desk.shell("workspace.screens.map(s => [s.geometry.x, s.geometry.y, s.geometry.width, s.geometry.height, s.devicePixelRatio])")
    else:
        from linux import desk

        said = desk.shell("[...Array(global.display.get_n_monitors()).keys()].map(i => { const r = global.display.get_monitor_geometry(i); return [r.x, r.y, r.width, r.height, global.display.get_monitor_scale(i)]; })")
    return sorted(said)


def gnome(scales):
    from linux import ask

    name, path = "org.gnome.Mutter.DisplayConfig", "/org/gnome/Mutter/DisplayConfig"
    serial, monitors, _, _ = ask(name, path, name, "GetCurrentState")
    x, want = 0, []
    for (spec, modes, _), scale in zip(sorted(monitors), scales):
        mode = next(m for m in modes if m[6].get("is-current") or m[6].get("is-preferred"))
        near = min(mode[5], key=lambda s: abs(s - scale))
        want.append((x, 0, near, 0, not want, [(spec[0], mode[0], {})]))
        x += round(mode[1] / near)
    ask(name, path, name, "ApplyMonitorsConfig", "(uua(iiduba(ssa{sv}))a{sv})", serial, 1, want, {})


def set_up(*scales, size=(1440, 900)):
    """几块屏幕、各放大几倍；少说一块就是把它拔了"""
    global held
    if MAC:
        if held:
            held.kill()
            held = None
            time.sleep(3)
        if len(scales) > 1:
            held = subprocess.Popen([os.environ["SCREENS"], "add", f"{size[0]},{size[1]},{scales[1]}"])
            time.sleep(5)
    elif WIN:
        there = len(every())
        if len(scales) < there:
            print(tool("remove"))
        elif len(scales) > there:
            print(tool("add"))
            time.sleep(2)
        for i, s in enumerate(scales):
            tool("scale", i + 1, round(s * 100))
    elif os.environ.get("XDG_CURRENT_DESKTOP") == "KDE":
        # 编号从 1 起；一块块往右排
        steps = ["output.2.enable"] if len(scales) > 1 else ["output.2.disable"]
        x = 0
        for i, s in enumerate(scales):
            steps += [f"output.{i + 1}.scale.{s}", f"output.{i + 1}.position.{x},0"]
            x += round(int(os.environ.get("WIDE", 1920)) / s)
        print(subprocess.run(["kscreen-doctor", *steps], capture_output=True, text=True).stderr.strip()[-300:])
    else:
        gnome(scales)
    time.sleep(2)
    print("屏幕：", every(), flush=True)
    return every()
