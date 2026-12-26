# 「念」一条回答：什么语音都没装，用系统自带的声音。喇叭是假的，收到的存成 wav，好拿来听。STEPS=aloud_steps.py
# Windows 上先没有会说中文的声音（照旧问装不装语音），装上再念；Linux 没有自带的，只看照旧问
import array
import shutil
import wave

alone = os.path.join(ROOT, "只有大脑")
os.makedirs(alone)
BRAIN = shutil.copy2(BRAIN, alone)
raw = lambda name: os.path.join(ROOT, name + ".raw").replace("\\", "/")
speaker = lambda name: {"EDITH_SPEAKER": f"cat > '{raw(name)}'"}


def heard(name):
    data = open(raw(name), "rb").read() if os.path.exists(raw(name)) else b""
    pcm = array.array("h", data[: len(data) // 2 * 2])
    parts = [max(map(abs, pcm[i : i + 480]), default=0) > 120 for i in range(0, len(pcm), 480)]
    print(f"{name}：收到 {len(pcm) / 24000:.1f} 秒，有声音的 {sum(parts) / 50:.1f} 秒", flush=True)
    with wave.open(os.path.join(OUT, name + ".wav"), "wb") as w:
        w.setparams((1, 2, 24000, 0, "NONE", ""))
        w.writeframes(pcm.tobytes())


def reading():
    return any("在念" in l or "准备念" in l for l in do("tree", quiet=True).splitlines())


start(env=speaker("短的"))
say("做完了没有", 5000)
if not MAC:
    do("press:念", "sleep:5000")
    shot("系统里没有，照旧问装不装")
    do("press:取消", "sleep:800")
    shot("不装")
if WIN:
    got = subprocess.run(["powershell", "-NoProfile", "-Command", "Add-WindowsCapability -Online -Name 'Language.TextToSpeech~~~zh-CN~0.0.1.0' | Out-String"], capture_output=True)
    print(got.stdout.decode("utf-8", "replace"), got.stderr.decode("utf-8", "replace"), flush=True)
    # 系统在每个程序里记着有哪些声音：新装的要重开才认
    app.kill()
    time.sleep(2)
    start(env=speaker("短的"))
    say("做完了没有", 5000)
if WIN or MAC:
    do("press:念", "sleep:1800")
    shot("在念")
    for i in range(20):
        if not reading():
            break
        time.sleep(0.5)
    shot("念完了")
    heard("短的")
    app.kill()
    time.sleep(2)
    start(env=speaker("长的"))
    say("看看排版的样子", 5000)
    do("press:念", "sleep:40000")
    shot("念长的")
    do("press:在念，点一下停", "sleep:1500")
    was = os.path.getsize(raw("长的"))
    time.sleep(2)
    print("停了以后又放了", os.path.getsize(raw("长的")) - was, "字节，还在念：", reading(), flush=True)
    heard("长的")
