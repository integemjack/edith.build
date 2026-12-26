# 没连上也能按发送、没有本地语音时用在线的听写、跟助手说「/loop」（麦克风、听录音的服务都是假的）。STEPS=send_steps.py
import shutil

# 慢八秒才起来的大脑
slow = os.path.join(ROOT, "慢大脑" + (".cmd" if WIN else ""))
write(slow, f'@echo off\r\nping -n 9 127.0.0.1 >nul\r\n"{BRAIN}" %*\r\n' if WIN else f'#!/bin/sh\nsleep 8\nexec "{BRAIN}" "$@"\n')
os.chmod(slow, 0o755)
# 放一段假的「话」当麦克风：响两秒、静一秒多、再响一秒半
mic = os.path.join(ROOT, "mic.py")
write(mic, """import math, struct, sys, time
n, start = 0, time.time()
for sec, loud in [(0.8, 0), (2, 0.25), (1.2, 0), (1.5, 0.25), (60, 0)]:
    for _ in range(int(sec * 50)):
        wave = [int(math.sin((n + i) * 0.07) * abs(math.sin((n + i) * 0.0006)) * loud * 32767) for i in range(320)]
        n += 320
        sys.stdout.buffer.write(struct.pack("<320h", *wave))
        sys.stdout.buffer.flush()
        time.sleep(max(0, start + n / 16000 - time.time()))
""")
config = json.loads(open(os.path.join(ROOT, "home", "config.json"), encoding="utf-8").read())
config["engines"].append({"id": "ear", "title": "听写站", "baseURL": url.replace("/v1", "/ear/v1"), "model": "x", "apiKeySecret": "EAR", "supportsVision": False})
write("home/config.json", json.dumps(config))
write("home/secrets.json", json.dumps({"EAR": "test"}))

args = [APP, WORK, "--edith", slow, "--home", os.path.join(ROOT, "home"), "--config", os.path.join(ROOT, "config"), "--size", "1000x690"]
env = {"EDITH_MIC": f'"{sys.executable}" "{mic}"'.replace("\\", "/"), "EDITH_SPEAKER": "cat > /dev/null", "FRIDAY_POWERS_INDEX": os.path.join(ROOT, "没有.json")}
write("没有.json", '{"version": 2, "powers": []}')
app = subprocess.Popen(args, stdout=log, stderr=subprocess.STDOUT, env={**os.environ, **env})
time.sleep(3)
do("set:给 EDITH 的话=看看排版的样子", "sleep:300", "press:发送", "sleep:700")
shot("没连上，先收下")
do("sleep:14000")
shot("连上自己发出去了")
do("press:新对话", "sleep:1200")
shot("新对话")
do("press:语音", "sleep:6000")
shot("问用不用在线的")
do("press:用在线的", "sleep:6500")
shot("说一句出一句")
do("press:发送", "sleep:3000")
shot("说完发出去")
app.kill()
time.sleep(2)
start(env=env)
do("press:助手", "sleep:1500", "press:打开助手", "sleep:3000", "set:给助手的话=/loop 1h 看看进货", "sleep:500", "press:发送", "sleep:9000")
shot("跟助手定时")
do("press:设置", "sleep:1000", "press:智能体", "sleep:800", "press:定时任务", "sleep:1500")
shot("定时任务")
