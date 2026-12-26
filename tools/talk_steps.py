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


def tell(*texts, gap=0.0):
    """对着麦克风说，说完了才回来；几句的话中间正好静 gap 秒"""
    at, all = os.path.join(ROOT, "一句.wav"), b""
    for text in texts:
        subprocess.run(["say", "-v", "Tingting", "-o", at, "--data-format=LEI16@16000", text], check=True)
        with wave.open(at) as sound:
            pcm = array.array("h", sound.readframes(sound.getnframes()))
        there = [i for i, v in enumerate(pcm) if abs(v) > 200]
        tell.last = len(all) / 32000 + (gap if all else 0)
        all += (bytes(int(gap * 16000) * 2) if all else b"") + pcm[there[0] : there[-1]].tobytes()
    with wave.open(at, "wb") as sound:
        sound.setparams((1, 2, 16000, 0, "NONE", ""))
        sound.writeframes(all)
    os.rename(at, cue)
    time.sleep(len(all) / 32000)
    return time.time()


def spans(since):
    """喇叭响的几段：从 since 起第几秒到第几秒"""
    data = open(raw, "rb").read()[since // 2 * 2 :]
    pcm, out = array.array("h", data[: len(data) // 2 * 2]), []
    for i in range(0, len(pcm), 480):
        if max(map(abs, pcm[i : i + 480])) > 120:
            at = i / 24000
            if out and at - out[-1][1] < 0.5:
                out[-1][1] = at
            else:
                out.append([at, at])
    return "、".join(f"{a:.1f}–{b:.1f}" for a, b in out) or "没响"


def hole(since):
    """响起来到响完，中间最长静了几秒"""
    data = open(raw, "rb").read()[since // 2 * 2 :]
    pcm = array.array("h", data[: len(data) // 2 * 2])
    on = [i / 100 for i in range(len(pcm) // 240) if max(map(abs, pcm[i * 240 : i * 240 + 240])) > 60]
    return max((b - a for a, b in zip(on, on[1:])), default=0)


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
# 它答完了你还在说：先不放出来，说完了只答后一句（停的比算一句的 0.45 秒长一点，它来不及先开口）
since = size()
end = tell("先跑测试", "不对，先别跑，你先把登录页的日志从头到尾看一遍，再把报错的地方一条一条列出来给我", gap=0.55)
spoke = (size() - since) / 48000
print(f"后一句 {tell.last:.1f}–{spoke:.1f} 秒，它响的是 {spans(since)}", flush=True)
answered(end, since)
quiet(since)
print(f"都说完了，它响的是 {spans(since)}", flush=True)
shot("它答完了还在说")
shown()
# 它在念的时候你说话：「嗯」不理；说了事的照念，新的回答来了才换过去，中间不空着；「停」当场停
since = size()
answered(tell("我想再看看排版的样子。"), since)
tell("嗯。")
time.sleep(0.5)
begun = size()
end = tell("登录页的日志里有报错吗？")
said = (size() - begun) / 48000
shot("它念着你说完了")
shown()
quiet(begun)
print(f"你说的是 0–{said:.1f} 秒，它响的是 {spans(begun)}，中间最长空了 {hole(begun):.2f} 秒", flush=True)
shown()
since = size()
answered(tell("我想再看看排版的样子。"), since)
time.sleep(1)
tell("停。")
time.sleep(1.5)
since = size()
time.sleep(2)
print(f"叫停以后又响了 {loud(since):.1f} 秒", flush=True)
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
