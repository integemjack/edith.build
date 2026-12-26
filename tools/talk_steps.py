# 跟助手说话，那台没装本地语音：听、念都用 macOS 自带的。STEPS="talk.py talk_steps.py"
# 准不准用是直接改系统的权限库，只能在 GitHub 的机器上这么干
ID = "com.integem.edith.desktop"
write("没有.json", '{"version": 2, "powers": []}')
ENV["FRIDAY_POWERS_INDEX"] = os.path.join(ROOT, "没有.json")


def allow(how):
    """2 准了，0 不准，None 当没问过"""
    if how is None:
        return subprocess.run(["tccutil", "reset", "SpeechRecognition", ID])
    row = f"insert or replace into access (service,client,client_type,auth_value,auth_reason,auth_version,indirect_object_identifier,flags,last_modified) values ('kTCCServiceSpeechRecognition','{ID}',0,{how},3,1,'UNUSED',0,0)"
    subprocess.run(["sudo", "sqlite3", os.path.expanduser("~/Library/Application Support/com.apple.TCC/TCC.db"), row])
    subprocess.run(["sudo", "pkill", "tccd"])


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
