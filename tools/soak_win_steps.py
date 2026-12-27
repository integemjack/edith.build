# Windows 上一样一样反复做，看会不会越占越多：内存、句柄、线程、画图和窗口对象。每样中间量三次，后两次之间还在涨的才算。
# 麦克风是假的（ZH 是一段录音，见 ear_win_steps.py）。STEPS=soak_win_steps.py
import ctypes, winreg

user, kernel = ctypes.windll.user32, ctypes.windll.kernel32
kernel.OpenProcess.restype = ctypes.c_void_p
user.GetGuiResources.argtypes = [ctypes.c_void_p, ctypes.c_uint]
CONF = os.path.join(ROOT, "config")
bad = []


def used():
    """内存（MB）、句柄、线程、GDI、USER"""
    ask = f"$p = Get-Process -Id {app.pid}; '{{0:0.0}} {{1}} {{2}}' -f ($p.PrivateMemorySize64 / 1MB), $p.HandleCount, $p.Threads.Count"
    out = subprocess.run(["powershell", "-NoProfile", "-Command", ask], capture_output=True, text=True).stdout.split()
    h = kernel.OpenProcess(0x1000, False, app.pid)
    return [float(v) for v in out] + [user.GetGuiResources(h, 0), user.GetGuiResources(h, 1)]


def edges():
    return subprocess.run(["powershell", "-NoProfile", "-Command", "@(Get-Process msedge -ErrorAction SilentlyContinue).Count"], capture_output=True, text=True).stdout.strip()


def again(name, times, *steps, act=None):
    """分四截做：头一截是热身。steps 一次交给 win.ps1 做一截的；act 是一次一次叫的"""
    rows, missed = [], 0
    for part in range(4):
        said = do(*(steps * times), quiet=True) if steps else [act() for _ in range(times)]
        if "没有「" in str(said):
            missed += str(said).count("没有「")
            print("  ", str(said)[:300])
        time.sleep(4)
        rows.append(used())
    grew = [round(b - a, 1) for a, b in zip(rows[1], rows[3])]
    ok = grew[0] < 6 and grew[1] < 25 and grew[2] < 4 and grew[3] < 6 and grew[4] < 6 and not missed
    print(f"◆ {name}，{times * 4} 回：", "没越占越多" if ok else f"✗ {missed} 下没按到，不算数" if missed else "✗ 还在涨", "｜", " → ".join(f"{r[0]:.0f} MB" for r in rows), "｜ 后一半涨了：内存 {} MB，句柄 {:.0f}，线程 {:.0f}，画图 {}，窗口 {}".format(*grew), flush=True)
    bad.extend([] if ok else [name])


def back(x, y):
    """点窗口右上角的一个按钮，再叫回来"""
    do(f"click:{x},{y}", "sleep:900", quiet=True)
    subprocess.run([APP, "--config", CONF], timeout=20)
    time.sleep(1.2)


def dark(on):
    key = winreg.CreateKey(winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
    for name in ("AppsUseLightTheme", "SystemUsesLightTheme"):
        winreg.SetValueEx(key, name, 0, winreg.REG_DWORD, int(not on))
    time.sleep(1)


write("没有.json", '{"version": 2, "powers": []}')
voice = f'"{sys.executable}" "{os.path.join(HERE, "mic.py")}" "{os.environ["ZH"]}"'.replace("\\", "/")
do("screen:1920,1080")
start(env={"EDITH_MIC": voice, "EDITH_SPEAKER": "cat > /dev/null", "FRIDAY_POWERS_INDEX": os.path.join(ROOT, "没有.json")})
say("看看排版的样子", 5000)
do("place:80,60,1100,760", "sleep:1500")
print("  开着：", used(), flush=True)
again("读屏的读一遍（对照）", 8, "tree")
again("点麦克风说一会儿再停", 5, "press:语音", "sleep:1800", "press:● 在听", "sleep:1500", "set:给 EDITH 的话=")
print("  Edge", edges(), "个", flush=True)
again("改大小", 10, "place:80,60,1300,860", "sleep:250", "place:80,60,900,640", "sleep:250")
do("place:80,60,1100,760", "press:终端", "sleep:5000")
again("终端在新窗口中打开再放回来", 4, "press:在新窗口中打开", "sleep:1500", "press:放回主窗口", "sleep:1000")
do("press:终端", "sleep:800")
again("设置翻几页", 3, "press:设置", "sleep:500", "press:模型", "sleep:500", "press:扩展", "sleep:500", "press:助手", "sleep:500", "key:{ESC}", "sleep:400")
x, y, w, h = at()
again("最小化再叫回来", 4, act=lambda: back(x + w - 115, y + 22))
again("关了再叫回来", 4, act=lambda: back(x + w - 23, y + 22))
again("换深浅", 4, act=lambda: (dark(True), dark(False)))
shot("最后")
print("  最后：", used(), flush=True)
print("◆ 没过的：", bad or "没有")
