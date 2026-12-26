# Windows 11 自带的「语音键入」：点麦克风、按住 Ctrl+D 说，字写进输入框。STEPS=ear_win_steps.py。
# 要先备好：一块虚拟声卡（放出去的声音就是麦克风听到的）、「在线语音识别」开着、键盘里有中文；ZH_WAV 是一段中文录音
import ctypes


def hold(*keys, up=False):
    for key in reversed(keys) if up else keys:
        ctypes.windll.user32.keybd_event(key, 0, 2 if up else 0, None)


def play():
    subprocess.run(["powershell", "-NoProfile", "-Command", f"(New-Object System.Media.SoundPlayer '{os.environ['ZH_WAV']}').PlaySync()"])


def written(name):
    shot(name)
    print("输入框：", next((l for l in do("tree", quiet=True).splitlines() if "给 EDITH 的话" in l), "").strip(), flush=True)


# 试验机上催更新 WSL 的窗口会抢走焦点：来一个关一个
subprocess.Popen(["powershell", "-NoProfile", "-Command", "while (1) { Stop-Process -Name wsl, WindowsTerminal -Force -ErrorAction SilentlyContinue; Start-Sleep 1 }"])
start()
do("place:60,40,1100,760", "sleep:800")
# 头一回它先说一声「点它的麦克风开始」，再按一次也行；英文键盘会换成中文的
do("press:语音", "sleep:9000")
shot("头一回")
do("press:语音", "sleep:3000")
shot("在听")
play()
do("sleep:4000")
written("点一下说的")
do("press:语音", "sleep:3000")
written("再点一下停了")

do("set:给 EDITH 的话=", "sleep:500")
hold(0x11, 0x44)
time.sleep(4)
shot("按住")
play()
time.sleep(3)
hold(0x11, 0x44, up=True)
time.sleep(3)
written("松开了")
do("press:发送", "sleep:4000")
shot("发出去了")
