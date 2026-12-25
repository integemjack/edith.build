# 系统的通知，和关了窗口藏在图标里再叫回来：STEPS=notice_steps.py。GNOME 上要装 gnome-shell-extension-appindicator（Ubuntu 自带的那种图标）

told = 0


def bubble(wait):
    """等它弹出来：（正中间在哪、写了什么）；没有就空的"""
    global told
    begun = time.time()
    while time.time() - begun < wait:
        if not WIN and (got := look()):
            return got
        # Windows 上弹出来的那块读屏查不到：看客户端说弹了哪条，再看右下角变没变（away 里开始看的）
        if WIN:
            all_of = [l.strip() for l in open(os.path.join(OUT, "log.txt"), encoding="utf-8", errors="replace") if l.startswith("通知：")]
            if len(all_of) > told:
                told = len(all_of)
                try:
                    seen = corner.communicate(timeout=20)[0].decode("utf-8", "replace").strip()
                except subprocess.TimeoutExpired:
                    corner.kill()
                    seen = ""
                print("右下角：", seen or "没变", flush=True)
                return [1720, 950, all_of[-1]] if seen else None
        time.sleep(0.5)


def look():
    if MAC:
        return [l.strip() for l in center("tree").splitlines() if "「EDITH, " in l]
    said = gnome.shell("""(() => { const t = Main.messageTray; const b = t._banner; if (!b) return null; const [x, y] = b.get_transformed_position(); const [w, h] = b.get_transformed_size();
      return [x + w / 2, y + h / 2, t._notification.source.title + ' / ' + t._notification.title + ' / ' + t._notification.body]; })()""")
    return said and [int(said[0]), int(said[1]), said[2]]


def center(*steps):
    """通知中心里有什么、按它"""
    pid = subprocess.run(["pgrep", "-f", "/NotificationCenter.app/"], capture_output=True, text=True).stdout.split()
    return subprocess.run([os.environ["AXREAD"], *pid[:1], *steps], capture_output=True, text=True).stdout


def away():
    """去别的程序里待着"""
    global other
    other = subprocess.Popen(["notepad"] if WIN else ["open", "-a", "TextEdit"] if MAC else ["gnome-text-editor", "--new-window"])
    time.sleep(3)
    watch()


def watch():
    """Windows：盯着右下角，变了就记下来。Win10 的弹窗是黑的，Win11 的跟着系统的深浅"""
    global corner
    if WIN:
        # 刚打过字的窗口占着前面，新开的记事本不一定抢得到
        code = "$w = New-Object -ComObject WScript.Shell; $w.SendKeys('%'); [void]$w.AppActivate('Untitled'); $w.SendKeys('{ESC}'); Add-Type -AssemblyName System.Drawing; $m = New-Object System.Drawing.Bitmap 1, 1; $g = [System.Drawing.Graphics]::FromImage($m); function Now { $g.CopyFromScreen(1700, 1015, 0, 0, $m.Size); $m.GetPixel(0, 0) }; $a = Now; for ($i = 0; $i -lt 1000; $i++) { $c = Now; if ([Math]::Abs($c.R - $a.R) + [Math]::Abs($c.G - $a.G) + [Math]::Abs($c.B - $a.B) -gt 60) { \"$($a.Name) -> $($c.Name)\"; break }; Start-Sleep -Milliseconds 100 }"
        corner = subprocess.Popen(["powershell", "-NoProfile", "-Command", code], stdout=subprocess.PIPE)
        time.sleep(3)


def back(name, wait=80):
    """等它弹出来，点它；窗口该回到前面"""
    got = bubble(wait)
    print(f"{name}，弹出来的：{got}", flush=True)
    snap(name + "，弹出来了")
    if not got:
        return print("没弹")
    # 照人的样子点它，不碰窗口
    if WIN:
        tap = f"Add-Type -Name M -Namespace W -MemberDefinition '[DllImport(\"user32.dll\")] public static extern bool SetProcessDPIAware(); [DllImport(\"user32.dll\")] public static extern bool SetCursorPos(int x, int y); [DllImport(\"user32.dll\")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);'; [void][W.M]::SetProcessDPIAware(); [void][W.M]::SetCursorPos({got[0]}, {got[1]}); Start-Sleep -Milliseconds 400; [W.M]::mouse_event(2,0,0,0,0); Start-Sleep -Milliseconds 60; [W.M]::mouse_event(4,0,0,0,0)"
        subprocess.run(["powershell", "-NoProfile", "-Command", tap])
    elif MAC:
        print(center("act:AXPress@「EDITH, "))
    else:
        gnome.click(got[0], got[1])
    time.sleep(3)
    snap(name + "，点了以后")
    print("前面的是：", ahead(), "我们的窗口：", [(w["x"], w["y"], w["w"], w["h"]) for w in gnome.windows(app.pid)] if not WIN and not MAC else "")


def snap(name):
    """拍一张，不把我们的窗口叫到前面"""
    global count
    count += 1
    file = os.path.join(OUT, f"{count:02}-{name}.png")
    if WIN:
        subprocess.run(["powershell", "-NoProfile", "-Command", f"Add-Type -AssemblyName System.Windows.Forms, System.Drawing; $b = [System.Windows.Forms.SystemInformation]::VirtualScreen; $m = New-Object System.Drawing.Bitmap $b.Width, $b.Height; [System.Drawing.Graphics]::FromImage($m).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); $m.Save('{file}')"])
    elif MAC:
        subprocess.run(["screencapture", "-x", file])
    else:
        gnome.run(0, ["shot:" + file])


def ahead():
    if MAC:
        front = subprocess.run(["lsappinfo", "front"], capture_output=True, text=True).stdout.strip()
        return subprocess.run(["lsappinfo", "info", "-only", "name", front], capture_output=True, text=True).stdout.strip()
    if not WIN:
        return gnome.shell("global.display.focus_window ? global.display.focus_window.get_wm_class() : ''")
    code = "Add-Type -Name F -Namespace W -MemberDefinition '[DllImport(\"user32.dll\")] public static extern IntPtr GetForegroundWindow(); [DllImport(\"user32.dll\")] public static extern int GetWindowThreadProcessId(IntPtr h, out int p);'; $p = 0; [void][W.F]::GetWindowThreadProcessId([W.F]::GetForegroundWindow(), [ref]$p); (Get-Process -Id $p).Name"
    return subprocess.run(["powershell", "-NoProfile", "-Command", code], capture_output=True, text=True).stdout.strip()


if not WIN and not MAC:
    print("扩展：", said := gnome.shell("Main.extensionManager.getUuids()"))
    for name in said or []:
        if "appindicator" in name.lower():
            gnome.shell(f"Main.extensionManager.enableExtension('{name}')")
    time.sleep(3)
if WIN:
    do("screen:1920,1080")
    time.sleep(2)
start()
time.sleep(3)
say("慢慢跑一下", 1500)
do("press:新对话", "sleep:800")
away()
if MAC:  # 头一次系统问让不让弹
    time.sleep(12)
    snap("问让不让弹")
    print(center("tree", "act:"))
    print(center("act:Allow"))
    time.sleep(2)
back("一段跑完")
do("tree")
say("过会儿清一下旧的", 300)
away()
back("要批准")
do("tree")
# 关了窗口：藏起来；它做完了照样弹，点了窗口回来
do("press:允许执行", "sleep:3000")
say("慢慢跑两下", 1500)
if MAC:
    subprocess.run(["osascript", "-e", 'tell application "System Events" to keystroke "w" using command down'])
    time.sleep(1.5)
else:
    x, y, w, h = at()
    do(f"click:{x + w - 23},{y + 22}", "sleep:1500")
snap("关了窗口")
print("关了以后：", "程序还在" if app.poll() is None else "程序没了", [w["title"] for w in gnome.windows(app.pid)] if not WIN and not MAC else "")
if app.poll() is None:
    watch()
    back("藏着时做完")
    do("tree")
    # 盖在别的窗口下面、点图标菜单里的「打开」也该到前面：借「又点开一次」走同一条路
    if not MAC:
        away()
        again = subprocess.Popen([APP, "--config", os.path.join(ROOT, "config")])
        again.wait(20)
        time.sleep(3)
        snap("又点开一次")
        print("又点开一次，前面的是：", ahead())
