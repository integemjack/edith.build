# Windows 深色下：刚打开、拉大小的时候，窗口白没白过（flash.ps1 一直盯着屏幕）
import winreg

key = winreg.CreateKey(winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
for name in ("AppsUseLightTheme", "SystemUsesLightTheme"):
    winreg.SetValueEx(key, name, 0, winreg.REG_DWORD, 0)
do("screen:1920,1080")
time.sleep(2)
CONF = os.path.join(ROOT, "config")
ARGS = [APP, WORK, "--edith", BRAIN, "--home", os.path.join(ROOT, "home"), "--config", CONF]
WAYS = [("DX12", {"WGPU_BACKEND": "dx12"})]
if os.environ.get("VK_DRIVER_FILES") and not os.environ.get("ONE_WAY"):
    WAYS.append(("Vulkan", {"WGPU_BACKEND": "vulkan"}))
bad = []


def watch(name, time_ms, where, act):
    """盯着 where 这块，同时做 act"""
    file = os.path.join(OUT, name + ".png")
    eye = subprocess.Popen(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "flash.ps1"), file, str(time_ms), ",".join(map(str, where))], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    time.sleep(2.5)  # 它自己起来要一会儿
    act()
    rows = [line.split() for line in eye.communicate()[0].decode("utf-8", "replace").splitlines()]
    rows = [[float(v) for v in r] for r in rows if len(r) == 3 and r[0].isdigit()] or print("没盯上")
    base, worst = rows[0][1], max(r[1] for r in rows)
    print(f"  {len(rows)} 帧；白的原来占 {base}，最多 {worst}；深的占", [r[2] for r in rows][:: max(1, len(rows) // 24)])
    ok = worst < base + 0.7  # 字也是白的，占一点；拉大时露出来的边只有窄窄一条
    print("◆", name, "：没白过" if ok else f"：✗ 白过，{worst}%", flush=True)
    bad.extend([] if ok else [name])


for way, env in WAYS:
    subprocess.run(["taskkill", "/f", "/im", "edith-desktop.exe"], capture_output=True)
    if os.path.exists(CONF + "/state.json"):
        os.remove(CONF + "/state.json")

    def open_it():
        global app
        app = subprocess.Popen(ARGS, stdout=log, stderr=subprocess.STDOUT, env={**os.environ, **env})

    # 头一次开在正中间；第二次（着色器、字体都热了）也看
    for n in ("头一次", "第二次"):
        watch(f"{way} {n}打开", 9000, [600, 250, 700, 500], open_it)
        time.sleep(1)
        if n == "头一次":
            app.kill()
            time.sleep(1.5)
    do("place:80,60,900,600", "sleep:1200")
    # 右下角往外拉，一步 40 像素
    x, y, w, h = at()
    watch(f"{way} 往右下拉大", 7000, [60, 40, 1840, 960], lambda: do(f"pull:{x + w - 2},{y + h - 2},{x + w + 860},{y + h + 320}"))
    print("  拉完", at())
    x, y, w, h = at()
    watch(f"{way} 往里再往外", 8000, [60, 40, 1840, 960], lambda: do(f"pull:{x + w - 2},{y + h - 2},{x + w - 500},{y + h - 200}", "sleep:200", f"pull:{x + w - 502},{y + h - 202},{x + w - 2},{y + h - 2}"))
    do("place:700,420,900,600", "sleep:800")
    x, y, w, h = at()
    watch(f"{way} 往左上拉大", 7000, [60, 40, 1840, 990], lambda: do(f"pull:{x + 2},{y + 2},{x - 560},{y - 340}"))
    print("  拉完", at())
    shot(way + " 最后")
    app.kill()
    time.sleep(1)
print("◆ 白过的：", bad or "没有")
