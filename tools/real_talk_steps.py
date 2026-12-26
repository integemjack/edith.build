# 跟助手说话，装上真的本地语音（将近 2 GB，真的下载；没显卡的机器上用 CPU 算）。STEPS="talk.py real_talk_steps.py"
# 麦克风里的话在 Mac 上是系统念的，别的系统上是本地语音自己先念好的。量：多快出声、念长的断不断、换到新的回答空多久、叫停多快
# 没显卡的念不过来，只写不念；缺显卡驱动（Vulkan）的 Windows 先看它怎么说，再补上接着走
import glob
import shutil
import urllib.request

home = os.path.join(ROOT, "home")
hub = subprocess.Popen(
    [os.path.join(os.path.dirname(BRAIN), "edith-friday" + (".exe" if WIN else "")), "--attach"],
    env={**os.environ, "EDITH_HOME": home, "EDITH_FRIDAY_DIRECTORY": WORK, "EDITH_BIN": BRAIN}, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
)


def rpc(method, **params):
    rpc.id = getattr(rpc, "id", 0) + 1
    hub.stdin.write(json.dumps({"jsonrpc": "2.0", "id": rpc.id, "method": method, "params": params}).encode() + b"\n")
    hub.stdin.flush()
    for line in hub.stdout:
        said = json.loads(line)
        if said.get("id") == rpc.id:
            return said.get("result") or print(method, said.get("error"), flush=True) or {}


rpc("hello", protocol=1, client={"name": "look"})
voice = lambda: next((p for p in rpc("powers.state").get("powers", []) if p["id"] == "voice"), None)
rpc("powers.refresh")
time.sleep(5)
for tried in range(2):
    # 装之前它怎么问
    print("缺什么：", rpc("powers.state").get("lacks"), flush=True)
    start(env=ENV)
    do("press:助手", "sleep:3000", "press:说话", "sleep:2500")
    shot("还没装，点说话")
    do("press:取消", "sleep:500", "press:设置", "sleep:1000", "press:助手", "sleep:1500")
    shot("还没装，助手的设置")
    do("press:模型", "sleep:800", "press:能力", "sleep:2000")
    shot("还没装，能力")
    app.kill()
    time.sleep(2)
    if not WIN or voice():
        break
    # Chrome 自己带着一份
    shutil.copy2(glob.glob("C:/Program Files*/Google/Chrome/Application/*/vulkan-1.dll")[0], os.path.join(os.environ["SystemRoot"], "System32"))
    rpc("powers.refresh")
    time.sleep(5)
began, asked = time.time(), False
while time.time() - began < 900:
    now = voice()
    if now and not asked:
        rpc("powers.install", id="voice")
        asked = True
    elif now and now["installedVersion"] and now["status"] != "downloading":
        break
    elif now and now["error"]:
        break
    time.sleep(3)
now = voice()
print(f"装语音用了 {time.time() - began:.0f} 秒：{now and {k: now[k] for k in ('installedVersion', 'targetTitle', 'status', 'statusText', 'error')}}", flush=True)

SAYS = [
    "帮我看一下登录页的日志，有没有报错。",
    "我想看看排版的样子。",
    "登录页的日志里有报错吗？",
    "停。",
]
# 单独起一个，念几句：看这台合成得多快，顺便把要对它说的话备好
exe = glob.glob(os.path.join(home, "friday", "powers", "voice", "**", "friday-voice" + (".exe" if WIN else "")), recursive=True)[0]
# 模型目录从它自己那儿数起：Windows 上路径里有中文它打不开
alone = subprocess.Popen([exe, "serve", "--models", os.path.relpath(os.path.join(home, "friday", "powers", "voice", "models"), os.path.dirname(exe)), "--host", "127.0.0.1", "--port", "0", "--token", "t", "--parent-stdin"],
    cwd=os.path.dirname(exe), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(os.path.join(OUT, "voice.txt"), "wb"))
at = json.loads(next(line for line in alone.stdout if b"listening" in line))["url"]


def made(text, **more):
    began = time.time()
    body = json.dumps({"input": text, "response_format": "pcm", "sample_rate": 16000, **more}).encode()
    pcm = urllib.request.urlopen(urllib.request.Request(at + "/v1/audio/speech", body, {"Authorization": "Bearer t", "Content-Type": "application/json"}), timeout=600).read()
    print(f"合成「{text}」{len(pcm) / 32000:.1f} 秒的声音用了 {time.time() - began:.1f} 秒", flush=True)
    return pcm


print("语音：", urllib.request.urlopen(urllib.request.Request(at + "/v1/info", headers={"Authorization": "Bearer t"}), timeout=60).read().decode()[:600], flush=True)
ready = {text: made(text) for text in SAYS}
if not MAC:
    voiced = ready.get
alone.stdin.close()
alone.wait(30)

start(env=ENV)
do("press:助手", "sleep:4000", "press:说话", "sleep:1000")
began = time.time()
while time.time() - began < 240 and "在听" not in do("sleep:1000", "tree", quiet=True):
    pass
print(f"接通用了 {time.time() - began + 1:.0f} 秒", flush=True)
shot("接通了")
shown()
answers = lambda: open(os.path.join(OUT, "log.txt"), encoding="utf-8", errors="replace").read().count('"kind":"assistant"')
mute = "只写不念" in do("tree", quiet=True)
if mute:
    for text in SAYS[:3]:
        since, had = size(), answers()
        end = tell(text)
        # 听成的字不一定一字不差：看多了几条
        while time.time() - end < 60 and answers() <= had:
            time.sleep(0.2)
        print(f"「{text}」说完 {time.time() - end:.1f} 秒写好了，响了 {loud(since):.1f} 秒", flush=True)
        shown()
    shot("只写不念")
    if WIN:
        # 念一条回答：不用没显卡的那个，用系统自带的（先装上会说中文的）
        app.kill()
        subprocess.run(["powershell", "-NoProfile", "-Command", "Add-WindowsCapability -Online -Name 'Language.TextToSpeech~~~zh-CN~0.0.1.0' | Out-Null"])
        start(env=ENV)
        say("做完了没有", 5000)
        # 头一回出声才开喇叭，那时从头写
        since, began = 0, time.time()
        do("press:念", "sleep:200")
        answered(began, since, 200)
        shot("念回答")
        quiet(since)
else:
    # 头一句：多快出声
    since = size()
    answered(tell(SAYS[0]), since, 90)
    shot("在说")
    quiet(since)
    shown()
    # 念长的：断不断
    since = size()
    answered(tell(SAYS[1]), since, 90)
    time.sleep(25)
    print(f"念长的：它响的是 {spans(since)}，中间最长空了 {hole(since):.2f} 秒", flush=True)
    # 念着的时候说一句：照念，新的来了才换
    begun = size()
    end = tell(SAYS[2])
    said = (size() - begun) / 48000
    shot("它念着你说完了")
    shown()
    time.sleep(20)
    print(f"你说的是 0–{said:.1f} 秒，它响的是 {spans(begun)}，中间最长空了 {hole(begun):.2f} 秒", flush=True)
    shown()
    quiet(begun)
    # 停
    since = size()
    answered(tell(SAYS[1]), since, 90)
    time.sleep(2)
    tell(SAYS[3])
    time.sleep(2.5)
    since = size()
    time.sleep(3)
    print(f"叫停以后又响了 {loud(since):.1f} 秒", flush=True)
    shown()
    do("press:挂断", "sleep:1000")
    shot("挂了")
data = open(raw, "rb").read()
with wave.open(os.path.join(OUT, "喇叭.wav"), "wb") as w:
    w.setparams((1, 2, 24000, 0, "NONE", ""))
    w.writeframes(data[: len(data) // 2 * 2])
hub.stdin.close()
