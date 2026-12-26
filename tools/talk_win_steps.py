# Windows 上跟助手说话，没装本地语音：听是后台的 Edge，念是系统自带的声音。STEPS="talk.py talk_win_steps.py"
# 试验机上没有中文声音，说的话先录好：VOICES 里的 1.wav、2.wav……（16 kHz 16 位单声道）
write("没有.json", '{"version": 2, "powers": []}')
ENV["FRIDAY_POWERS_INDEX"] = os.path.join(ROOT, "没有.json")


def voiced(name):
    with wave.open(os.path.join(os.environ["VOICES"], name + ".wav")) as sound:
        return sound.readframes(sound.getnframes())


keeper = subprocess.Popen(["powershell", "-NoProfile", "-Command", "while (1) { Stop-Process -Name wsl, WindowsTerminal -Force -ErrorAction SilentlyContinue; Start-Sleep 1 }"])
do("screen:1920,1080")
start(env=ENV)
do("press:助手", "sleep:4000")
shot("助手页")
do("press:说话", "sleep:1500")
shot("接通了")
for n in "1", "2", "3":
    since = size()
    end = tell(n)
    time.sleep(1.5)
    shown()
    answered(end, since)
    shot("在说" + n)
    quiet(since)
shown()
app.kill()
keeper.kill()
for line in open(os.path.join(OUT, "log.txt"), encoding="utf-8", errors="replace"):
    if "Edge" in line or "panicked" in line:
        print("  ", line.rstrip()[:200])
