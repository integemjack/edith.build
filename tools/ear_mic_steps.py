# Windows 上真的声卡（虚拟的那种，喇叭放什么麦克风就听到什么）：点「语音」，边放录音边看输入框里几秒出什么字；
# 再试连不上微软认字的服务器时：一种马上就断，一种一直没回音，都该很快换在线的那家听，说过的不丢（假的那家只说录音有多长）。
# ZH 是那段录音；edith-friday 放在大脑旁边。STEPS=ear_mic_steps.py
import re

HOSTS = os.path.join(os.environ["SystemRoot"], "System32", "drivers", "etc", "hosts")
MORE = {"EDITH_TRACE": "1", "FRIDAY_POWERS_INDEX": os.path.join(ROOT, "没有.json")}
write("没有.json", '{"version": 2, "powers": []}')
config = json.load(open(os.path.join(ROOT, "home/config.json"), encoding="utf-8"))
config["engines"].append({"id": "ear", "title": "听写站", "baseURL": url.replace("/v1", "/ear/v1"), "model": "x", "supportsVision": False})
write("home/config.json", json.dumps(config))
usual = Model.do_POST


def heard(self):
    if "/ear/" not in self.path:
        return usual(self)
    body = self.rfile.read(int(self.headers["Content-Length"]))
    long = (len(body) - body.index(b"RIFF") - 44) / 32000
    self.reply(json.dumps({"text": f"录音 {long:.1f} 秒。"}, ensure_ascii=False).encode(), "application/json")


Model.do_POST = heard


def field():
    return next((l for l in do("tree", quiet=True).splitlines() if "给 EDITH 的话" in l), "")


def listen(name, seconds):
    """点开、放一段，一秒看一次写了什么"""
    print("◆", name, flush=True)
    began = time.time()
    do("press:语音")
    subprocess.Popen(["powershell", "-NoProfile", "-Command", f"Start-Sleep 1; (New-Object System.Media.SoundPlayer '{os.environ['ZH']}').PlaySync()"])
    last = None
    while time.time() - began < seconds:
        tree = do("tree", quiet=True)
        now = " ｜ ".join(l.split("」")[0].split("「")[-1] + "」" + l.split("」", 1)[1].split(" ")[0] for l in tree.splitlines() if re.search("给 EDITH 的话|在听|正在打开|正在认|「语音|语音识别|认字|没听出来|本地语音|在线", l))
        if now != last:
            print(f"   {time.time() - began:5.1f}  {now}", flush=True)
        last = now
        if "「用在线的」" in tree:
            shot(name + "，问用不用在线的")
            do("press:用在线的", "sleep:300")
    shot(name)


for name, block in (("平常", ""), ("马上就断", "127.0.0.1"), ("没有回音", "10.255.255.1")):
    kept = open(HOSTS, encoding="utf-8", errors="replace").read()
    if block:
        open(HOSTS, "a", encoding="utf-8").write(f"\n{block} api.msedgeservices.com\n")
        subprocess.run(["ipconfig", "/flushdns"], capture_output=True)
    start(env=MORE)
    # 头一回会问用不用在线的（那一回说的不算），第二回就直接换过去
    for turn in ("", "，第二回"):
        listen(name + turn, 24)
        do("press:● 在听", "sleep:5000")
        print("   停了", field(), flush=True)
        do("set:给 EDITH 的话=", "sleep:300")
    subprocess.run([APP, "--config", os.path.join(ROOT, "config"), "--quit"], capture_output=True, timeout=30)
    time.sleep(2)
    app.kill()
    open(HOSTS, "w", encoding="utf-8").write(kept)
    time.sleep(2)
