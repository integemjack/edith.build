# macOS 自带的语音识别：点麦克风，字边说边写进输入框（麦克风是假的，放一段系统念出来的话）。STEPS=ear_steps.py。
# 准不准用是直接改系统的权限库，只能在 GitHub 的机器上这么干
ID = "com.integem.edith.desktop"
mic = os.path.join(ROOT, "mic.py")
write(mic, """import struct, sys, time, wave
sound = wave.open(sys.argv[1]); data = bytes(16000) + sound.readframes(sound.getnframes()) + bytes(32000 * 120)
start = time.time()
for at in range(0, len(data), 640):
    sys.stdout.buffer.write(data[at:at + 640]); sys.stdout.buffer.flush()
    time.sleep(max(0, start + at / 32000 - time.time()))
""")


def allow(how):
    """2 准了，0 不准，None 当没问过"""
    if how is None:
        return subprocess.run(["tccutil", "reset", "SpeechRecognition", ID])
    row = f"insert or replace into access (service,client,client_type,auth_value,auth_reason,auth_version,indirect_object_identifier,flags,last_modified) values ('kTCCServiceSpeechRecognition','{ID}',0,{how},3,1,'UNUSED',0,0)"
    subprocess.run(["sudo", "sqlite3", os.path.expanduser("~/Library/Application Support/com.apple.TCC/TCC.db"), row])
    subprocess.run(["sudo", "pkill", "tccd"])


def words(name, text):
    at = os.path.join(ROOT, name + ".wav")
    subprocess.run(["say", "-v", "Tingting", "-o", at, "--data-format=LEI16@16000", text], check=True)
    return {"EDITH_MIC": f'"{sys.executable}" "{mic}" "{at}"', "EDITH_SPEAKER": "cat > /dev/null", "FRIDAY_POWERS_INDEX": os.path.join(ROOT, "没有.json")}


def written():
    line = next((l for l in do("tree", quiet=True).splitlines() if "给 EDITH 的话" in l), "")
    print("输入框：", line.strip(), flush=True)


def quit():
    app.kill()
    time.sleep(2)


write("没有.json", '{"version": 2, "powers": []}')
allow(2)
start(env=words("短", "先看一下登录页的日志，然后把超时改成三十秒。[[slnc 2500]]再跑一遍测试，没问题就提交。"))
do("press:语音", "sleep:3500")
shot("说着")
do("sleep:9000")
shot("停顿之后接着写")
do("press:在听，点一下停", "sleep:2500")
shot("停了")
written()
quit()

# 一个请求最多听一分钟：说一分半，中间换几段也不能丢字
start(env=words("长", "[[slnc 1200]]".join(f"第{n}句，{t}。" for n, t in zip("一二三四五六七八九", ["先把仓库里的货都点一遍，记在本子上", "看看哪几样卖得最快，下周多进一些", "把过期的东西挑出来，放到后面的箱子里", "门口的灯坏了一个，找人来换", "收银的机器要更新，等晚上关门再弄", "明天上午有人来送水果，记得开后门", "价格牌换成新的，字写大一点", "周末人多，多排一个人", "最后把今天的账对一遍，发给我看"]))))
do("press:语音", "sleep:75000")
shot("说了一分多钟")
do("press:在听，点一下停", "sleep:3000")
written()
quit()

allow(0)
start(env=words("短", "先看一下日志。"))
do("press:语音", "sleep:3000")
shot("没让用系统的")
do("press:去打开", "sleep:6000")
shot("系统设置开在那一页")
do("press:语音", "sleep:1500", "press:用别的", "sleep:1500")
shot("用别的")
quit()

allow(None)
start(env=words("短", "先看一下日志。"))
do("press:语音", "sleep:4000")
shot("系统来问")
quit()
