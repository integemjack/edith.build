# 模型菜单里 Claude Code 那家（说明、更多版本、更新后才有的），大脑旁边要放着 edith-friday；看文件关掉自动换行：横着滚、改动里也一样。STEPS=wrap_steps.py
hold = lambda on: do("down:\x10" if on else "up:\x10") if WIN else linux.desk.key(linux.SHIFT, on)


def ticked():
    """文件卡片「更多」里点一下自动换行"""
    do("press:更多", "sleep:600")
    shot("更多")
    do("press:自动换行", "sleep:800")


path = os.path.join(ROOT, "home", "config.json")
kept = json.load(open(path, encoding="utf-8"))
one = lambda n, title, **more: {"id": f"cc{n}", "title": "Claude Code · " + title, "baseURL": "power://claudecode", "model": f"cc{n}", "apiKeySecret": "none", "supportsTools": False, "thinking": "none", **more}
kept["engines"] += [
    one(1, "默认", summary="Opus 5.6 with 1M context · Best for everyday, complex tasks", needsUpdate=["Fable 5.2", "Mythos 5.2"]),
    one(2, "Opus 4.7", summary="Previous generation, strong at long tasks", group="overflow"),
    one(3, "Opus 5.6", summary="Most capable for ambitious work"),
    one(4, "Opus 4.6", group="overflow"),
]
json.dump(kept, open(path, "w", encoding="utf-8"), ensure_ascii=False)
row = lambda n: f"    let 第{n}个 = 算一下(\"参数_{n}\", {', '.join(str(n * k) for k in range(n % 40))});\n"
write("小店/src/长行.rs", "fn main() {\n" + "".join(row(n) for n in range(90)) + "}\n")
subprocess.run('git add -A && git -c user.name=t -c user.email=t@example.com commit -qm "长行"', shell=True, cwd=WORK)
if WIN:
    do("screen:1920,1080")
# 那家算装着的（没装，后台程序会把它的模型关掉）；单子空着，它就不去更新
power = os.path.join(ROOT, "home", "friday", "powers", "claudecode", "0.3.1")
os.makedirs(power, exist_ok=True)
open(os.path.join(power, "friday-claudecode" + (".exe" if WIN else "")), "w").close()
target = ("windows" if WIN else "linux") + "-x64"
serve = ["serve", "--host", "127.0.0.1", "--port", "0", "--data-dir", "{models}", "--token", "{token}", "--parent-stdin"]
one = {"version": "0.3.1", "target": target, "dir": power, "executable": "friday-claudecode", "serve": serve, "capabilities": ["agentChat"], "title": "Claude Code", "detail": "", "enabled": True}
json.dump({"powers": {"claudecode": one}}, open(os.path.join(ROOT, "home", "friday", "powers", "state.json"), "w", encoding="utf-8"))
write("没有.json", '{"version": 2, "powers": []}')
start(size="1000x690", env={"FRIDAY_POWERS_INDEX": os.path.join(ROOT, "没有.json")})
time.sleep(8)  # 后台程序起来了才有那家
do("press:m1", "sleep:900")
shot("模型菜单")
do("press:Claude Code", "sleep:900")
shot("Claude Code 那家")
do("press:更多版本", "sleep:900")
shot("更多版本")
do("press:Opus 4.7", "sleep:900")
shot("选了 Opus 4.7")
do("key:{ESC}", "sleep:500", "press:文件", "sleep:1500", "press:src", "sleep:900", "press:长行.rs", "sleep:1500")
ticked()
shot("不换行")
x, y, w, h = at()
near = f"{x + w - 160},{y + h // 2}"
hold(True)
do(f"wheel:{near},-4", "sleep:500")
hold(False)
shot("按住 Shift 转滚轮，往右了")
do(f"wheel:{near},-4", "sleep:500")
shot("松开再转，往下了")
do(f"click:{near}", "key:{LEFT 30}", "sleep:500")
shot("左键回到最左")
ticked()
shot("又换行了")
app.kill()
