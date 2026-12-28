# 菜单栏（托盘）图标的菜单：终端里在跑的、跑完没看的列在里面，点一条就到那个终端。STEPS=tray_steps.py
def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)


MENU = """
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class T {
  [StructLayout(LayoutKind.Sequential)] struct Id { public uint size; public IntPtr h; public uint id; public Guid guid; }
  [StructLayout(LayoutKind.Sequential)] struct Rect { public int l, t, r, b; }
  [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref Id id, out Rect r);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr p, IntPtr after, string c, string t);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
  [DllImport("shell32.dll")] static extern bool Shell_NotifyIconW(int what, IntPtr data);
  delegate bool Each(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, System.Text.StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr m);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetMenuStringW(IntPtr m, uint i, System.Text.StringBuilder s, int n, uint how);
  [DllImport("user32.dll")] static extern bool GetMenuItemRect(IntPtr h, IntPtr m, uint i, out Rect r);
  static IntPtr Menu() {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => { var s = new System.Text.StringBuilder(64); GetClassNameW(h, s, 64); if (s.ToString() == "#32768" && IsWindowVisible(h)) found = SendMessageW(h, 0x1E1, IntPtr.Zero, IntPtr.Zero); return found == IntPtr.Zero; }, IntPtr.Zero);
    return found;
  }
  // 开着的菜单里一行行写着什么（读屏的接口读不到它）
  public static string[] Lines() {
    IntPtr m = Menu(); if (m == IntPtr.Zero) return new string[0];
    var said = new string[GetMenuItemCount(m)];
    for (uint i = 0; i < said.Length; i++) { var s = new System.Text.StringBuilder(300); GetMenuStringW(m, i, s, 300, 0x400); said[i] = s.Length > 0 ? s.ToString() : "——"; }
    return said;
  }
  public static string Pick(string what) {
    string[] all = Lines();
    for (uint i = 0; i < all.Length; i++) { Rect r; if (all[i].Contains(what) && GetMenuItemRect(IntPtr.Zero, Menu(), i, out r)) { Click(new[] { (r.l + r.r) / 2, (r.t + r.b) / 2 }, 2); return "点了 " + all[i]; } }
    return "菜单里没有";
  }
  // 系统那边还有没有它：什么也不改地「改」一下，在的才成
  public static string There(uint pid) {
    string said = ""; IntPtr d = Marshal.AllocHGlobal(976);
    for (IntPtr h = FindWindowExW(IntPtr.Zero, IntPtr.Zero, "tray_icon_app", null); h != IntPtr.Zero; h = FindWindowExW(IntPtr.Zero, h, "tray_icon_app", null)) {
      uint p; GetWindowThreadProcessId(h, out p); if (p != pid) continue; said += "窗口 " + h + "：";
      for (int id = 0; id < 40; id++) { for (int i = 0; i < 976; i += 4) Marshal.WriteInt32(d, i, 0); Marshal.WriteInt32(d, 976); Marshal.WriteIntPtr(d, 8, h); Marshal.WriteInt32(d, 16, id); if (Shell_NotifyIconW(1, d)) said += "第 " + id + " 个在 "; }
    }
    return said == "" ? "没有它的窗口" : said;
  }
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Rect r);
  // Windows 10 的小箭头
  public static int[] Arrow() {
    IntPtr h = FindWindowExW(FindWindowExW(FindWindowExW(IntPtr.Zero, IntPtr.Zero, "Shell_TrayWnd", null), IntPtr.Zero, "TrayNotifyWnd", null), IntPtr.Zero, "Button", null); Rect r;
    return GetWindowRect(h, out r) ? new[] { (r.l + r.r) / 2, (r.t + r.b) / 2 } : null;
  }
  public static string Said = "";
  // 图标在哪：收在小箭头里的，箭头没点开时给的是箭头，也可能不给
  public static int[] Spot(uint pid) {
    for (IntPtr h = FindWindowExW(IntPtr.Zero, IntPtr.Zero, "tray_icon_app", null); h != IntPtr.Zero; h = FindWindowExW(IntPtr.Zero, h, "tray_icon_app", null)) {
      uint p; GetWindowThreadProcessId(h, out p); if (p != pid) continue;
      for (uint i = 0; i < 40; i++) { Rect r; Id id = new Id { h = h, id = i }; id.size = (uint)Marshal.SizeOf(id); int back = Shell_NotifyIconGetRect(ref id, out r); if (back == 0) return new[] { (r.l + r.r) / 2, (r.t + r.b) / 2 }; if (i == 2) Said = back.ToString("x"); }
    }
    return null;
  }
  public static void Click(int[] at, uint down) { SetCursorPos(at[0], at[1]); System.Threading.Thread.Sleep(200); mouse_event(down, 0, 0, 0, IntPtr.Zero); mouse_event(down * 2, 0, 0, 0, IntPtr.Zero); }
}
'@
function names { foreach ($i in 1..6) { $said = [T]::Lines(); if ($said) { return $said }; Start-Sleep -Milliseconds 400 } }
"""


def windows(code):
    out = subprocess.run(["powershell", "-NoProfile", "-Command", MENU + code], capture_output=True)
    return (out.stdout + out.stderr).decode("utf-8", "replace").strip()


def away():
    """Windows：收起菜单、收起小箭头里的那一片"""
    windows("1..2 | ForEach-Object { [Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep -Milliseconds 400 }")


def look(name):
    """开着菜单截一张"""
    if not WIN:
        return shot(name)
    global count
    count += 1
    path = os.path.join(OUT, f"{count:02}-{name}.png")
    windows(f"$b = [Windows.Forms.SystemInformation]::VirtualScreen; $m = New-Object Drawing.Bitmap $b.Width, $b.Height; $g = [Drawing.Graphics]::FromImage($m); $g.CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size); $m.Save('{path}')")


def item():
    """Linux：托盘里我们的那个（在总线上叫什么）、菜单在哪"""
    get = lambda name, path, face, key: linux.ask(name, path, "org.freedesktop.DBus.Properties", "Get", "(ss)", face, key)[0]
    for one in get("org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", "org.kde.StatusNotifierWatcher", "RegisteredStatusNotifierItems"):
        name, _, path = one.partition("/")
        path = path or "StatusNotifierItem"
        if get(name, "/" + path, "org.kde.StatusNotifierItem", "Title") == "EDITH":
            return name, get(name, "/" + path, "org.kde.StatusNotifierItem", "Menu"), get(name, "/" + path, "org.kde.StatusNotifierItem", "ToolTip")


def menu():
    """点开，里面一行行写着什么。Linux 上直接问它，不点"""
    if WIN:
        # 收在小箭头里的，先点开。不用 win.ps1：它先把窗口叫到前面来，窗口藏着时什么也不做
        said = windows(f"$app = {app.pid}" + """
$at = [T]::Spot($app)
if (-not $at) { $more = [T]::Arrow(); "问不出在哪（$([T]::Said)），$([T]::There($app))，小箭头在 $more"; if ($more) { [T]::Click($more, 2); Start-Sleep 1; $at = [T]::Spot($app) } }
if (-not $at) { "点开了也没有（$([T]::Said)）"; exit }; "图标在 $at"; [T]::Click($at, 8); $said = names
if ($said -notcontains '退出') { [Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep 1; $now = [T]::Spot($app)
  # 给的是箭头：点开它。图标自己左键是叫窗口出来，不能点
  if ($now -and $now[1] -gt [Windows.Forms.Screen]::PrimaryScreen.WorkingArea.Bottom) { [T]::Click($now, 2); Start-Sleep 1; $now = [T]::Spot($app) }
  "再点一次，在 $now"; if ($now) { [T]::Click($now, 8); $said = names } }
$said""")
        return "\n".join(line for line in said.splitlines() if line.strip())
    if MAC:
        do("poke:" + do("icon", quiet=True).split("\n")[1].split(" ")[0], "sleep:1000")
        return do("icon", quiet=True)
    name, path, tip = item()
    lines = linux.ask(name, path, "com.canonical.dbusmenu", "GetLayout", "(iias)", 0, -1, [])[1][2]
    return "\n".join([str(tip[2:])] + [f"{one[0]} {one[1].get('label', '——')}" for one in lines])


def pick(what):
    """点里面的一条"""
    if WIN:
        return print(windows(f"[T]::Pick('{what}')"))
    if MAC:
        return do("poke:" + do("where:" + what, quiet=True))
    n = next(line.split(" ")[0] for line in menu().split("\n") if what in line)
    name, path, _ = item()
    linux.ask(name, path, "com.canonical.dbusmenu", "Event", "(isvu)", int(n), "clicked", linux.GLib.Variant("i", 0), 0)


def until(what, wait):
    """等菜单里有 what；Mac 上只看图标旁边的数字，不去点"""
    end = time.time() + wait
    while time.time() < end:
        said = do("icon", quiet=True) if MAC else menu()
        if WIN:
            away()
        if what in said:
            return True
        time.sleep(2)


if not WIN and not MAC:
    linux.desk.tray()
typed = ["ping -n 70 127.0.0.1 > $null"] if WIN else ["sleep 600 &", "sleep 110 &", "sleep 70"]
FRONT = "ping" if WIN else "sleep 70"
begun = time.time()
if WIN and b"explorer" not in subprocess.run(["tasklist"], capture_output=True).stdout.lower():
    subprocess.Popen(["explorer.exe"])
    time.sleep(10)
# GNOME 上窗口是最大化的；Mac 上读屏很慢，按钮也用它自己点
start(*(["--click", "942,23,12"] if MAC else []), *([] if WIN else ["--click", "760,400,26" if MAC else "1600,500,26"]), *[part for i, line in enumerate([] if WIN else typed) for part in ("--type", f"{29 + 2 * i},{line}", "--type", f"{29.7 + 2 * i},\n")], **({"size": "880x620"} if WIN else {}))
if WIN:
    said = menu()  # 还什么都没跑，菜单没换过
    right("能点开", "退出" in said, "\n" + said)
    look("菜单没换过")
    away()
    x, y, w, h = at()
    do(f"click:{x + 500},{y + 18}", "press:终端", "sleep:6000", f"click:{x + 500},{y + 220}", "sleep:500", "key:" + typed[0] + "{ENTER}", "sleep:6000")
elif not MAC:
    do("press:终端", "sleep:1000")
time.sleep(max(0, begun + 45 - time.time()))
shot("终端")
said = menu()
right("在跑的列着", f"终端里在跑 {len(typed)}" in said and all(line.split(" >")[0].strip(" &") in said for line in typed[1:] or ["ping"]), "\n" + said)
look("菜单")
away() if WIN else MAC and do("poke:" + do("icon", quiet=True).split("\n")[1].split(" ")[0], quiet=True)
time.sleep(1)
do("close") if MAC else do("click:" + knob(0))
time.sleep(2)
print("关了窗口：", windows(f"[T]::There({app.pid})") if WIN else do("rects" if MAC else "rect", quiet=True), flush=True)
if WIN:
    # 跑完那一下弹的通知正好盖着小箭头里的图标：鼠标挪开，等它收了再点
    windows("[Windows.Forms.Cursor]::Position = '9,9'")
    time.sleep(85)
right("跑完了", until("「2」" if MAC else "跑完了", 90))
said = menu()
right("跑完的列着", "终端里跑完了，还没看 1" in said and FRONT in said.split("跑完了")[-1], "\n" + said)
look("跑完了")
if MAC:
    if "退出" not in said:
        said = menu()
    # 开着的时候后台那条也跑完了：菜单不能自己关掉，点的还是看见的那条
    for _ in range(12):
        time.sleep(5)
        print("  开着的菜单：", len(do("icon", quiet=True).split("\n")), "行，", subprocess.run("pgrep -x sleep | wc -l", shell=True, capture_output=True, text=True).stdout.strip(), "条在跑", flush=True)
    said = do("icon", quiet=True)
    right("变了，菜单还开着", "退出" in said and "sleep 70" in said, "\n" + said)
    shot("还开着")
elif not WIN:
    right("后台那条也跑完了", until("还没看 2", 70), "\n" + menu())
pick(FRONT)
time.sleep(4)
print("点了以后：", do("rects" if MAC else "rect", quiet=True), flush=True)
shot("到了那个终端")
said = menu()
right("看过的不列了", "跑完了" not in said, "\n" + said)
look("看过以后")
