# 跟助手说话，那台没装本地语音：听、念都用 macOS 自带的。麦克风是假的（说什么由这里放进去），喇叭收到的存成 wav。STEPS=talk_steps.py
# 准不准用是直接改系统的权限库，只能在 GitHub 的机器上这么干；edith-friday 要放在大脑旁边
import array
import wave

ID = "com.integem.edith.desktop"
mic, cue, raw = (os.path.join(ROOT, n) for n in ("mic.py", "说.wav", "喇叭.raw"))
write("mic.py", """import os, sys, time, wave
cue, data, start, sent = sys.argv[1], b"", time.time(), 0
while True:
    if not data and os.path.exists(cue):
        sound = wave.open(cue); data = sound.readframes(sound.getnframes()); os.remove(cue)
    sys.stdout.buffer.write(data[:640].ljust(640, bytes(1))); sys.stdout.buffer.flush()
    data, sent = data[640:], sent + 1
    time.sleep(max(0, start + sent * 0.02 - time.time()))
""")
write("没有.json", '{"version": 2, "powers": []}')
os.makedirs(os.path.join(ROOT, "home/friday/assistant"))
write("home/friday/assistant/settings.json", '{"enabled": true, "autoWakesPerHour": 0}')
ENV = {"EDITH_MIC": f'"{sys.executable}" "{mic}" "{cue}"', "EDITH_SPEAKER": f'cat > "{raw}"', "FRIDAY_POWERS_INDEX": os.path.join(ROOT, "没有.json"), "EDITH_TRACE": "1"}


def allow(how):
    """2 准了，0 不准，None 当没问过"""
    if how is None:
        return subprocess.run(["tccutil", "reset", "SpeechRecognition", ID])
    row = f"insert or replace into access (service,client,client_type,auth_value,auth_reason,auth_version,indirect_object_identifier,flags,last_modified) values ('kTCCServiceSpeechRecognition','{ID}',0,{how},3,1,'UNUSED',0,0)"
    subprocess.run(["sudo", "sqlite3", os.path.expanduser("~/Library/Application Support/com.apple.TCC/TCC.db"), row])
    subprocess.run(["sudo", "pkill", "tccd"])


def tell(text):
    """对着麦克风说一句，说完了才回来"""
    at = os.path.join(ROOT, "一句.wav")
    subprocess.run(["say", "-v", "Tingting", "-o", at, "--data-format=LEI16@16000", text], check=True)
    with wave.open(at) as sound:
        long = sound.getnframes() / 16000
    os.rename(at, cue)
    time.sleep(long)
    return time.time()


def loud(since):
    """从第几个字节起，喇叭里有声音的有几秒"""
    data = open(raw, "rb").read()[since // 2 * 2 :]
    pcm = array.array("h", data[: len(data) // 2 * 2])
    return sum(max(map(abs, pcm[i : i + 480]), default=0) > 120 for i in range(0, len(pcm), 480)) / 50


def answered(end, since, most=20):
    while time.time() - end < most:
        if loud(since) > 0:
            return print(f"说完 {time.time() - end:.1f} 秒出声", flush=True)
        time.sleep(0.05)
    print("一直没出声", flush=True)


def quiet(since, most=30):
    """等它说完"""
    for _ in range(most):
        was = loud(since)
        time.sleep(1)
        if loud(since) == was:
            return print(f"一共说了 {was:.1f} 秒", flush=True)


def shown():
    for line in do("tree", quiet=True).splitlines():
        if any(w in line for w in ("在听", "在想", "在说", "日志", "测试", "做完了")):
            print("  ", line.strip()[:160], flush=True)


size = lambda: os.path.getsize(raw)
allow(2)
start(env=ENV)
do("press:助手", "sleep:4000")
shot("助手页")
do("press:说话", "sleep:1500")
shot("接通了")
since = size()
end = tell("帮我看一下登录页的日志，有没有报错。")
answered(end, since)
shot("在说")
shown()
quiet(since)
# 小停顿不断开；念长的时候点停，再接着说
since = size()
end = tell("然后呢，[[slnc 250]]我想看看排版的样子。")
answered(end, since)
time.sleep(4)
shot("念长的")
do("press:停下", "sleep:700")
since = size()
time.sleep(2)
print(f"停了以后又响了 {loud(since):.1f} 秒", flush=True)
end = tell("好，再跑一遍测试。")
answered(end, since)
quiet(since)
shot("说完了")
shown()
# 它还在想的时候又说了一句
since = size()
tell("过会儿再告诉我。")
time.sleep(1)
end = tell("算了，现在就说。")
answered(end, since)
quiet(since)
shot("插了一句")
shown()
do("press:挂断", "sleep:1000")
shot("挂了")
data = open(raw, "rb").read()
with wave.open(os.path.join(OUT, "喇叭.wav"), "wb") as w:
    w.setparams((1, 2, 24000, 0, "NONE", ""))
    w.writeframes(data[: len(data) // 2 * 2])
do("press:设置", "sleep:1000", "press:助手", "sleep:1500")
shot("设置里怎么说")
app.kill()
time.sleep(2)

for how, name in [(0, "没让用系统的"), (None, "系统来问")]:
    allow(how)
    start(env=ENV)
    do("press:助手", "sleep:3000", "press:说话", "sleep:3000")
    shot(name)
    app.kill()
    time.sleep(2)
