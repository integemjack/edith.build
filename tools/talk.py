# 跟助手说话要用的：麦克风是假的（说什么由 tell 放进去），喇叭收到的存成 喇叭.raw（24 kHz 16 位），好量什么时候响、中间空没空。
# 放在前面：STEPS="talk.py talk_steps.py"。edith-friday 要放在大脑旁边
import array
import wave

mic, cue, raw = (os.path.join(ROOT, n) for n in ("mic.py", "说.wav", "喇叭.raw"))
write("mic.py", """import os, sys, time, wave
cue, data, start, sent = sys.argv[1], b"", time.time(), 0
while True:
    if not data and os.path.exists(cue):
        with wave.open(cue) as sound: data = sound.readframes(sound.getnframes())
        os.remove(cue)
    sys.stdout.buffer.write(data[:640].ljust(640, bytes(1))); sys.stdout.buffer.flush()
    data, sent = data[640:], sent + 1
    time.sleep(max(0, start + sent * 0.02 - time.time()))
""")
os.makedirs(os.path.join(ROOT, "home/friday/assistant"))
write("home/friday/assistant/settings.json", '{"enabled": true, "autoWakesPerHour": 0}')
ENV = {"EDITH_MIC": f'"{sys.executable}" "{mic}" "{cue}"', "EDITH_SPEAKER": f'cat > "{raw}"', "EDITH_TRACE": "1"}


def voiced(text):
    """这句话念出来的样子，16 kHz 16 位单声道。别的系统上换一个（没有 say）"""
    at = os.path.join(ROOT, "念.wav")
    subprocess.run(["say", "-v", "Tingting", "-o", at, "--data-format=LEI16@16000", text], check=True)
    with wave.open(at) as sound:
        return sound.readframes(sound.getnframes())


def tell(*texts, gap=0.0):
    """对着麦克风说，说完了才回来；几句的话中间正好静 gap 秒"""
    at, all = os.path.join(ROOT, "一句.wav"), b""
    for text in texts:
        pcm = array.array("h", voiced(text))
        there = [i for i, v in enumerate(pcm) if abs(v) > 200]
        tell.last = len(all) / 32000 + (gap if all else 0)
        all += (bytes(int(gap * 16000) * 2) if all else b"") + pcm[there[0] : there[-1]].tobytes()
    with wave.open(at, "wb") as sound:
        sound.setparams((1, 2, 16000, 0, "NONE", ""))
        sound.writeframes(all)
    os.replace(at, cue)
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
