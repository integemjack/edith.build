# Windows 自带的语音识别（后台不露面的 Edge，edge.rs）：点麦克风，字边说边写进输入框，没有窗口。
# 麦克风是假的（mic.py 放一段录音）：ZH 是一句话、停两秒半、再一句；LONG 说一分多钟。STEPS=ear_win_steps.py
import re

write("没有.json", '{"version": 2, "powers": []}')


def mic(file, **more):
    line = f'"{sys.executable}" "{os.path.join(HERE, "mic.py")}" "{file}"'.replace("\\", "/")
    return {"EDITH_MIC": line, "EDITH_SPEAKER": "cat > /dev/null", "FRIDAY_POWERS_INDEX": os.path.join(ROOT, "没有.json"), "EDITH_TRACE": "1", **more}


def written(when):
    line = next((l for l in do("tree", quiet=True).splitlines() if "给 EDITH 的话" in l), "")
    print("◆", when, "：", line.strip()[:400], flush=True)


def edges(when):
    """后台的 Edge：几个、露没露面、占多少"""
    ask = "$e = @(Get-Process msedge -ErrorAction SilentlyContinue); '{0} 个，有窗口的 {1} 个，共 {2:0} MB' -f $e.Count, @($e | Where-Object { $_.MainWindowHandle -ne 0 }).Count, (($e | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB)"
    print("◆", when, "，Edge：", subprocess.run(["powershell", "-NoProfile", "-Command", ask], capture_output=True, text=True).stdout.strip(), flush=True)


def close():
    subprocess.run([APP, "--config", os.path.join(ROOT, "config"), "--quit"], capture_output=True, timeout=30)
    time.sleep(2)


# 试验机上催更新 WSL 的窗口会抢走焦点：来一个关一个
keeper = subprocess.Popen(["powershell", "-NoProfile", "-Command", "while (1) { Stop-Process -Name wsl, WindowsTerminal -Force -ErrorAction SilentlyContinue; Start-Sleep 1 }"])
do("screen:1920,1080")
start(env=mic(os.environ["ZH"]))
do("press:语音", "sleep:3000")
shot("说着")
edges("说着")
written("说着")
do("sleep:9000")
written("说完了")
do("press:● 在听", "sleep:2500")
shot("停了")
written("停了")
do("set:给 EDITH 的话=", "sleep:300", "press:语音", "sleep:2500")
shot("第二次")
do("sleep:9000", "press:● 在听", "sleep:2500")
written("第二次")
# 按住 Ctrl+D 说，松开就停
import ctypes

key = lambda k, up=0: ctypes.windll.user32.keybd_event(k, 0, up, None)
do("set:给 EDITH 的话=", "sleep:500")
key(0x11), key(0x44)
time.sleep(6)
shot("按住")
key(0x44, 2), key(0x11, 2)
time.sleep(3)
written("按住说的")
do("press:发送", "sleep:4000")
shot("发出去了")
close()
edges("程序退了")

start(env=mic(os.environ["LONG"]))
do("press:语音", "sleep:80000")
shot("说了一分多钟")
do("press:● 在听", "sleep:3000")
written("说了一分多钟")
# 说到一半程序被杀
do("set:给 EDITH 的话=", "press:语音", "sleep:2000")
app.kill()
time.sleep(3)
edges("程序被杀了")

start(env=mic(os.environ["ZH"], EDITH_EDGE="C:/没有/msedge.exe"))
do("press:语音", "sleep:3000")
shot("这台没有 Edge")
app.kill()
keeper.kill()
for line in open(os.path.join(OUT, "log.txt"), encoding="utf-8", errors="replace"):
    if re.search("Edge|panicked", line):
        print("  ", line.rstrip()[:200])
