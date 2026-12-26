# Windows 上窗口闪没闪过：打开、拉大小、开第二个窗口、收起再叫回来……深色下不该有白的，浅色下不该有黑的（flash.ps1 一直盯着屏幕）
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


def watch(name, time_ms, where, act, look=1, away=False):
    """盯着 where 这块，同时做 act。look：深色下看白（1），浅色下看黑（2）。away：中间窗口会收起来，露出来的桌面不算"""
    file = os.path.join(OUT, name + ".png")
    eye = subprocess.Popen(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "flash.ps1"), file, str(time_ms), ",".join(map(str, where))], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    time.sleep(2.5)  # 它自己起来要一会儿
    act()
    rows = [line.split() for line in eye.communicate()[0].decode("utf-8", "replace").splitlines()]
    rows = [[float(v) for v in r] for r in rows if len(r) == 3 and r[0].isdigit()] or print("没盯上")
    base, worst, other = rows[0][look], max(r[look] for r in rows), 3 - look
    print(f"  {len(rows)} 帧；{'白黑'[look - 1]}的原来占 {base}，最多 {worst}；另一样占", [r[other] for r in rows][:: max(1, len(rows) // 24)])
    if away:
        shares = [round(r[look]) for r in rows]
        base = max(v for v in shares if shares.count(v) > 15)  # 停住不动的：窗口在的时候，和只有桌面的时候
    ok = worst < base + 0.7  # 字也是白的，占一点；拉大时露出来的边只有窄窄一条
    print("◆", name, "：没闪" if ok else f"：✗ 闪了，{worst}%", flush=True)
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

# 开着以后的：每样都只看窗口盖着的那块。前后窗口露出来、收回去的动画里会透出桌面，存下来的图要看一眼
def dark(on):
    for name in ("AppsUseLightTheme", "SystemUsesLightTheme"):
        winreg.SetValueEx(key, name, 0, winreg.REG_DWORD, int(not on))


# 后面什么都没有：窗口收起来时露出来的只有桌面
subprocess.run(["powershell", "-NoProfile", "-Command", "(New-Object -ComObject Shell.Application).MinimizeAll()"])
for on in (True, False):
    dark(on)
    way, look = ("深色", 1) if on else ("浅色", 2)
    if os.path.exists(CONF + "/state.json"):
        os.remove(CONF + "/state.json")
    watch(f"{way} 打开", 9000, [600, 250, 700, 500], open_it, look)
    time.sleep(3)
    do("place:80,60,1000,700", "sleep:800", "press:终端", "sleep:5000")
    watch(f"{way} 卡片在新窗口中打开", 8000, [300, 200, 1000, 600], lambda: do("press:在新窗口中打开"), look)
    # 不能用 shot：它先把大的那个窗口叫到前面，盖住刚开的
    subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "flash.ps1"), os.path.join(OUT, way + " 卡片窗口.png"), "300", "0,0,1920,1080"], capture_output=True)
    do("press:放回主窗口", "sleep:1500")
    do("press:终端", "sleep:800")
    x, y, w, h = at()
    inside = [x + 40, y + 60, w - 80, h - 120]
    watch(f"{way} 最小化再叫回来", 8000, inside, lambda: do(f"click:{x + w - 115},{y + 22}", "sleep:1200") or subprocess.run([APP, "--config", CONF], timeout=20), look, away=True)
    watch(f"{way} 最大化再还原", 8000, inside, lambda: do(f"double:{x + w // 2},{y + 20}", "sleep:1500", f"double:{x + w // 2},20"), look)
    watch(f"{way} 关了再叫回来", 9000, inside, lambda: do(f"click:{x + w - 23},{y + 22}", "sleep:1500") or subprocess.run([APP, "--config", CONF], timeout=20), look, away=True)
    watch(f"{way} 设置", 6000, inside, lambda: do("press:设置", "sleep:1200", "key:{ESC}"), look)
    if on:
        watch("开着时换成浅色", 5000, inside, lambda: dark(False), 2)
        dark(True)
        time.sleep(2)
    app.kill()
    time.sleep(1.5)
print("◆ 闪了的：", bad or "没有")
