#!/usr/bin/env python3
"""在 Windows 上把真窗口开起来走一遍，一步一张截图。用法：win_look.py <客户端.exe> <edith.exe> <放截图的目录>
模型是假的（在这个程序里），数据目录是新的；客户端照平时的样子起，用 win.ps1 按按钮、填字。"""
import json, os, subprocess, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

APP, BRAIN, OUT = (os.path.abspath(p) for p in sys.argv[1:4])
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(OUT, "家")
WORK = os.path.join(ROOT, "小店")
SAMPLE = open(os.path.join(HERE, "sample.md"), encoding="utf-8").read()


class Model(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        self.reply(json.dumps({"data": [{"id": "m1", "context_length": 200000}]}).encode(), "application/json")

    def reply(self, body, kind):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        asked = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["messages"]
        text = lambda m: m["content"] if isinstance(m["content"], str) else (m["content"] or [{}])[0].get("text", "")
        last = max(i for i, m in enumerate(asked) if m["role"] == "user")
        said, used = text(asked[last]), len([m for m in asked[last:] if m["role"] == "tool"])
        call = lambda name, **k: {"tool_calls": [{"index": 0, "id": f"c{time.time()}", "type": "function", "function": {"name": name, "arguments": json.dumps(k, ensure_ascii=False)}}]}
        steps = []
        if "干活" in said:
            steps = [
                call("run_shell", command="Get-ChildItem | Select-Object Name; Write-Output '中文也对'"),
                call("write_file", path="新的.md", content="# 新的\n\n一段\n"),
                call("run_shell", command="exit 3"),
            ]
        elif "慢慢跑" in said:
            steps = [call("run_shell", command="1..8 | ForEach-Object { \"第 $_ 下\"; Start-Sleep 1 }")]
        done = used >= len(steps)
        delta = {"content": SAMPLE if "样子" in said else "好了，**都做完了**。"} if done else steps[used]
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
write("home/config.json", json.dumps({"baseURL": url, "model": "m1", "apiKey": "none", "supportsVision": False, "visionChecked": url + "|m1", "permissionMode": "auto"}))
write("小店/README.md", "# 小店\n\n卖东西的。\n")
write("小店/src/店.rs", "fn main() {\n    println!(\"开门\");\n}\n")
subprocess.run('git init -q . && git add -A && git -c user.name=t -c user.email=t@example.com commit -qm "头一次"', shell=True, cwd=WORK)

log = open(os.path.join(OUT, "log.txt"), "w", encoding="utf-8")
app = None


def do(*steps, quiet=False):
    out = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "win.ps1"), str(app.pid if app else 0), *steps], capture_output=True)
    said = (out.stdout + out.stderr).decode("utf-8", "replace").strip()
    if said and not quiet:
        print(f"[{' '.join(steps)[:80]}]\n{said}", flush=True)
    return said


def start(*more):
    """起客户端，等到窗口出来、大脑连上"""
    global app
    app = subprocess.Popen([APP, WORK, "--edith", BRAIN, "--home", os.path.join(ROOT, "home"), "--config", os.path.join(ROOT, "config"), "--size", "1100x760", *more], stdout=log, stderr=subprocess.STDOUT)
    for _ in range(60):
        if app.poll() is not None or "EDITH " in do("tree", quiet=True):
            return
        time.sleep(0.5)
    print("一直没连上")


count = 0


def shot(name, *steps):
    global count
    count += 1
    do(*steps, "sleep:500", "shot:" + os.path.join(OUT, f"{count:02}-{name}.png"))


def at():
    """窗口在屏幕上的位置：左、上、宽、高"""
    return [int(v) for v in do("rect", quiet=True).split(" ")[0].split(",")]


def say(text, wait):
    do("set:给 EDITH 的话=" + text, "sleep:300", "press:发送", f"sleep:{wait}")


try:
    exec(open(os.path.join(HERE, "win_steps.py"), encoding="utf-8").read())
finally:
    print("客户端还在" if app.poll() is None else f"客户端没了：{app.poll()}")
    app.kill()
    log.close()
    print(open(os.path.join(OUT, "log.txt"), encoding="utf-8", errors="replace").read())
