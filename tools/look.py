#!/usr/bin/env python3
"""在 Windows、Linux（GNOME、KDE）上把真窗口开起来走一遍，一步一张截图。用法：look.py <客户端> <edith> <放截图的目录>
模型是假的（在这个程序里），数据目录是新的；客户端照平时的样子起，按按钮、填字用 win.ps1 / linux.py。
Mac 上只走 notice_steps.py、ear_steps.py、screens_steps.py：客户端是「应用程序」里那个 .app 的，AXREAD 放编好的 tools/axread.swift。
步骤：两边一样的在 look_steps.py，各自的在 win_steps.py、gnome_steps.py、kde_steps.py；只走别的几份：STEPS="几份的名字"。"""
import json, os, subprocess, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

APP, BRAIN, OUT = (os.path.abspath(p) for p in sys.argv[1:4])
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(OUT, "家")
WIN, MAC = os.name == "nt", sys.platform == "darwin"
if not WIN and not MAC:
    import linux
WORK = os.path.join(ROOT, "小店")
SAMPLE = open(os.path.join(HERE, "sample.md"), encoding="utf-8").read()


class Model(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        self.reply(json.dumps({"data": [{"id": "whisper-1"} if "/ear/" in self.path else {"id": "m1", "context_length": 200000}]}).encode(), "application/json")

    def reply(self, body, kind, code=200):
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        if "/ear/" in self.path:
            self.rfile.read(int(self.headers["Content-Length"]))
            Model.heard = getattr(Model, "heard", 0) + 1
            return self.reply(json.dumps({"text": ["", "先看看排版的样子。", "再把门打开。"][min(Model.heard, 2)]}, ensure_ascii=False).encode(), "application/json")
        asked = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["messages"]
        text = lambda m: m["content"] if isinstance(m["content"], str) else (m["content"] or [{}])[0].get("text", "")
        last = max(i for i, m in enumerate(asked) if m["role"] == "user")
        said, used = text(asked[last]), len([m for m in asked[last:] if m["role"] == "tool"])
        call = lambda tool, **k: {"tool_calls": [{"index": 0, "id": f"c{time.time()}", "type": "function", "function": {"name": tool, "arguments": json.dumps(k, ensure_ascii=False)}}]}
        steps = []
        if "过会儿" in said and not used:
            time.sleep(7)
        if "干活" in said:
            steps = [
                call("run_shell", command="Get-ChildItem | Select-Object Name; Write-Output '中文也对'" if WIN else "ls; echo 中文也对"),
                call("write_file", path="新的.md", content="# 新的\n\n一段\n"),
                call("run_shell", command="exit 3"),
            ]
        elif "慢慢跑" in said:
            steps = [call("run_shell", command="1..45 | ForEach-Object { \"第 $_ 下\"; Start-Sleep 1 }" if WIN else "for i in 1 2 3 4 5 6 7 8; do echo 第 $i 下; sleep 1; done")]
        elif "派两个人" in said:
            steps = [call("delegate_task", tasks=[{"name": name, "task": f"慢慢跑，看{name[1:]}"} for name in ("查接口", "写测试")])]
        elif "问我" in said:
            place = [{"label": "SQLite（推荐）", "description": "一个文件，不用另装服务；备份就是把这个文件拷走"}, {"label": "PostgreSQL", "description": "要另外装一个服务"}]
            first = [{"label": "进货", "description": "扫码录入"}, {"label": "盘点"}]
            steps = [call("ask_user", questions=[{"question": "库存存在哪里？", "options": place}, {"question": "先做哪几样？", "multiple": True, "options": first}])]
        elif "清一下" in said:
            steps = [call("run_shell", command="\n".join(f"{'Write-Output' if WIN else 'echo'} '第 {i} 行'" for i in range(1, 41)) + ("\nRemove-Item -Recurse -Force build" if WIN else "\nrm -rf build"))]
        elif "还能接着" in said:
            steps = [call("offer_next", text="做盘点：扫一遍货架，和库存对不上的列出来，能导出成表格")]
        elif "别的事" in said:
            steps = [call("offer_next", text="过会儿做：另一个项目「博客」首页的图没压缩，打开要 6 秒，转成 webp 降到 2 秒以内", apart=True)]
        elif "要密钥" in said:
            steps = [call("request_secret", name="SHOP_KEY", reason="要读商店后台今天的订单")]
        elif "改设计" in said:
            steps = [call("run_shell", command="powershell -NoProfile -ExecutionPolicy Bypass -File sync.ps1" if WIN else "sh sync.sh")]
        elif "停在半路" in said:
            steps = [call("run_shell", command="echo 先看看")]
        if "接口坏了" in said or ("停在半路" in said and used):
            return self.reply(json.dumps({"error": {"message": "upstream rejected the request", "type": "invalid_request_error"}}).encode(), "application/json", 400)
        done = used >= len(steps)
        delta = {"content": SAMPLE if "样子" in said else "![片子](片.mp4)" if "看片子" in said else "好了，**都做完了**。"} if done else steps[used]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        usage = {"prompt_tokens": 8200, "completion_tokens": 64, "total_tokens": 8264}
        for part in [{"choices": [{"index": 0, "delta": delta, "finish_reason": None}]}, {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop" if done else "tool_calls"}], "usage": usage}]:
            self.wfile.write(b"data: " + json.dumps(part).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")
        self.close_connection = True


server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=server.serve_forever, daemon=True).start()
for d in ["home", "config", "小店/src"]:
    os.makedirs(os.path.join(ROOT, d), exist_ok=True)
url = f"http://127.0.0.1:{server.server_port}/v1"
write = lambda path, text: open(os.path.join(ROOT, path), "w", encoding="utf-8").write(text)
write("home/config.json", json.dumps({"baseURL": url, "model": "m1", "apiKey": "none", "supportsVision": False, "visionChecked": url + "|m1", "defaultEngine": "edith",
    # 再接一家（不真用），看两级的模型菜单
    "engines": [{"id": name, "title": name, "baseURL": "https://deepseek.example/v1", "model": name, "apiKeySecret": "SHOP2", "contextTokens": 131072, "visionChecked": "https://deepseek.example/v1|" + name} for name in ("第一个", "第二个")]}))
write("小店/README.md", "# 小店\n\n卖东西的。\n")
write("小店/src/店.rs", "fn main() {\n    println!(\"开门\");\n}\n")
subprocess.run('git init -q . && git add -A && git -c user.name=t -c user.email=t@example.com commit -qm "头一次"', shell=True, cwd=WORK)

log = open(os.path.join(OUT, "log.txt"), "w", encoding="utf-8")
app = None
stuck = False


def do(*steps, quiet=False):
    if WIN:
        out = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "win.ps1"), str(app.pid if app else 0), *steps], capture_output=True)
        said = (out.stdout + out.stderr).decode("utf-8", "replace").strip()
    elif MAC:
        for s in [s[5:] for s in steps if s.startswith("shot:")]:
            subprocess.run(["screencapture", "-x", s, s[:-4] + "，第二块.png"])  # 只有一块时就只有一张
        steps = [s for s in steps if not s.startswith("shot:")]
        said = subprocess.run([os.environ["AXREAD"], str(app.pid if app else 0), *steps], capture_output=True, text=True).stdout.strip() if steps else ""
    else:
        said = linux.run(app.pid if app else 0, steps)
    global stuck
    if "窗口没反应了" in said and not stuck:
        stuck = True
        stacks()
    if said and not quiet:
        print(f"[{' '.join(steps)[:80]}]\n{said}", flush=True)
    return said


class Mac:
    """照点开的样子起一个 .app"""

    def __init__(self, args, env):
        said = os.path.join(OUT, "log.txt")
        env = [part for item in env.items() for part in ("--env", "=".join(item))]
        subprocess.run(["open", "-n", "-a", APP.split("/Contents/")[0], *env, "--stdout", said, "--stderr", said, "--args", *args[1:]])
        time.sleep(3)
        self.pid = int(subprocess.run(["pgrep", "-n", "-x", "edith-desktop"], capture_output=True, text=True).stdout or 0)

    def poll(self):
        return None if self.pid and subprocess.run(["ps", "-p", str(self.pid)], capture_output=True).returncode == 0 else 0

    def kill(self):
        subprocess.run(["kill", str(self.pid)])


def start(*more, size="1000x690", env={}):
    """起客户端，等到窗口出来、大脑连上。size 空着就是客户端自己定多大"""
    global app
    args = [APP, WORK, "--edith", BRAIN, "--home", os.path.join(ROOT, "home"), "--config", os.path.join(ROOT, "config"), *(["--size", size] if size else []), *more]
    app = Mac(args, env) if MAC else subprocess.Popen(args, stdout=log, stderr=subprocess.STDOUT, env={**os.environ, "EDITH_IME_LOG": "1", **env})
    for tried in range(60):
        # 模型列出来了才算连上：没连上时发话不收。一个都没接的也写着「加一个模型」，多等几秒
        tree = do("tree", quiet=True)
        if app.poll() is not None or "m1" in tree or (tried > 10 and "加一个模型" in tree):
            return
        time.sleep(0.5)
    print("一直没连上")
    if not MAC:
        stacks()


count = 0


def shot(name, *steps):
    global count
    count += 1
    do(*steps, "sleep:500", "shot:" + os.path.join(OUT, f"{count:02}-{name}.png"))


def at():
    """窗口在屏幕上的位置：左、上、宽、高"""
    return [int(v) for v in do("rect", quiet=True).split(" ")[0].split(",")]


def knob(n):
    """窗口右上角的按钮在哪：0 关闭、1 最大化、2 最小化。Windows 上是系统的，窗口的边在看得见的外面还有 8 个点"""
    x, y, w, h = at()
    return f"{x + w - 23 - 46 * n - (8 if WIN else 0)},{y + (14 if WIN else 22)}"


def stacks():
    """卡住时各个线程停在哪（Windows 用 SDK 带的调试器，Linux 用 gdb）"""
    if not WIN:
        return print(subprocess.run(["sudo", "gdb", "-p", str(app.pid), "-batch", "-ex", "thread apply all bt 45"], capture_output=True, text=True, timeout=300).stdout[-40000:], flush=True)
    kits = os.path.join(os.environ.get("ProgramFiles(x86)", ""), "Windows Kits", "10", "Debuggers")
    here = "arm64" if "aarch64" in APP else "x64"
    cdb = os.path.join(kits, here, "cdb.exe")
    if not os.path.exists(cdb):
        return print("没有调试器：", os.listdir(kits) if os.path.exists(kits) else kits)
    symbols = "srv*C:\\symbols*https://msdl.microsoft.com/download/symbols;" + os.path.dirname(APP)
    out = subprocess.run([cdb, "-pv", "-p", str(app.pid), "-y", symbols, "-c", "~0 kn 80; !locks; ~*k 12; qd"], capture_output=True, timeout=300)
    said = out.stdout.decode("utf-8", "replace")
    # 前面一大截是装了哪些模块
    print(said[said.find("Child-SP") :][:30000], flush=True)


def forget():
    """窗口上次在哪、多大：当成没开过"""
    at = os.path.join(ROOT, "config", "state.json")
    if os.path.exists(at):
        os.remove(at)


def say(text, wait):
    do("set:给 EDITH 的话=" + text, "sleep:300", "press:发送", f"sleep:{wait}")


try:
    if WIN:
        do("full")  # 测试机上缺省关着，人用的都开着
    for part in (os.environ.get("STEPS") or "look_steps.py " + ("win_steps.py" if WIN else "shade_steps.py drop_steps.py " + ("kde_steps.py" if linux.KDE else "gnome_steps.py"))).split():
        exec(open(os.path.join(HERE, part), encoding="utf-8").read())
finally:
    if app:
        print("客户端还在" if app.poll() is None else f"客户端没了：{app.poll()}")
        app.kill()
    log.close()
    print(open(os.path.join(OUT, "log.txt"), encoding="utf-8", errors="replace").read())
