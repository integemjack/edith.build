#!/usr/bin/env python3
"""电脑重启后自己接着做：照客户端的装法摆好，开上开机的开关，活干到一半全结束掉，再照这个系统真的开机的办法起，看做没做完。
用法：boot_steps.py <edith> <edith-friday> [装作]
会往 ~/.edith 和开机项里写东西，只在 GitHub 的机器上直接跑；加「装作」就不走系统的开机，在空环境里起那条命令（先把 HOME 换成空目录）。"""
import glob, json, os, plistlib, re, shutil, signal, subprocess, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

WIN, MAC = os.name == "nt", sys.platform == "darwin"
HOME = os.path.expanduser("~")
ROOT = os.path.join(HOME, ".edith")
WORK = os.path.join(HOME, "boot-work")
EXT = ".exe" if WIN else ""
asked = []


class Model(BaseHTTPRequestHandler):
    """让它跑一条很长的命令；说「接着做完上一轮」的就说补完了"""

    def log_message(self, *a):
        pass

    def do_GET(self):
        self.send_response(404)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        said = [m for m in body["messages"] if m["role"] == "user"][-1]["content"]
        said = said if isinstance(said, str) else json.dumps(said, ensure_ascii=False)
        asked.append(said)
        if "接着做完上一轮" in said or "很长的活" not in said:
            delta, end = {"role": "assistant", "content": "补完了。" if "接着做完" in said else "好。"}, "stop"
        else:
            command = json.dumps({"command": "ping -n 50 127.0.0.1" if WIN else "sleep 50"})
            delta, end = {"role": "assistant", "content": "先跑一遍。", "tool_calls": [{"index": 0, "id": "c1", "type": "function", "function": {"name": "run_shell", "arguments": command}}]}, "tool_calls"
        part = {"id": "x", "object": "chat.completion.chunk", "model": "fake", "choices": [{"index": 0, "delta": delta, "finish_reason": end}]}
        data = ("data: " + json.dumps(part, ensure_ascii=False) + "\n\ndata: [DONE]\n\n").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream" if body.get("stream") else "application/json")
        if not body.get("stream"):
            data = json.dumps({"choices": [{"index": 0, "message": {"role": "assistant", "content": "好。"}, "finish_reason": "stop"}]}).encode()
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class Line:
    """一头一行 JSON 的程序"""

    def __init__(self, command, **env):
        self.p = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, cwd=WORK, env={**os.environ, **env}, text=True, encoding="utf-8")
        self.n = 0

    def write(self, m):
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", **m}, ensure_ascii=False) + "\n")
        self.p.stdin.flush()

    def until(self, want):
        for line in self.p.stdout:
            m = json.loads(line)
            if want(m):
                return m
        sys.exit("◆ 那头没了")

    def ask(self, method, params):
        self.n += 1
        n = self.n + 100
        self.write({"id": n, "method": method, "params": params})
        got = self.until(lambda m: m.get("id") == n and "method" not in m)
        if "error" in got:
            sys.exit(f"◆ {method}：{got['error']}")
        return got["result"]


def wait(what, seconds, test):
    began = time.time()
    while time.time() - began < seconds:
        got = test()
        if got:
            print(f"◆ {what}：是（{time.time() - began:.1f} 秒）", flush=True)
            return got
        time.sleep(0.3)
    print(f"◆ {what}：没有", flush=True)
    log = os.path.join(ROOT, "friday", "serve.log")
    print(open(log, encoding="utf-8").read()[-3000:] if os.path.exists(log) else "没有日志")
    sys.exit(1)


def running():
    """大脑、常驻那份的进程号"""
    pids = []
    for path in glob.glob(os.path.join(ROOT, "instances", "*.json")) + [os.path.join(ROOT, "friday", "serve.json")]:
        try:
            pids.append(json.load(open(path, encoding="utf-8"))["pid"])
        except (OSError, ValueError, KeyError):
            pass
    return pids


def off():
    """断电：都来不及收拾"""
    for pid in running():
        if WIN:
            subprocess.run(["taskkill", "/F", "/T", "/PID", str(pid)], capture_output=True)
        else:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
    time.sleep(1)


def boot(pretend):
    """照这个系统的办法开机"""
    if MAC:
        plist = os.path.join(HOME, "Library/LaunchAgents/com.integem.edith.plist")
        command = plistlib.load(open(plist, "rb"))["ProgramArguments"]
        print("◆ 开机项：", " ".join(command).replace(HOME, "~"))
        if pretend:
            return subprocess.Popen(command, env={"HOME": HOME}, cwd="/", stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        said = subprocess.run(["launchctl", "bootstrap", f"gui/{os.getuid()}", plist], capture_output=True, text=True)
        print("◆ launchd 收下了：", said.returncode, said.stderr.strip())
    elif WIN:
        said = subprocess.run(["reg", "query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "EDITH"], capture_output=True, text=True).stdout
        command = re.search(r"REG_SZ\s+(.*)", said).group(1).strip()
        print("◆ 开机项（", len(command), "个字符）：", command.replace(HOME, "~"))
        clean = {k: v for k, v in os.environ.items() if k.upper() in ("SYSTEMROOT", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "TEMP", "TMP", "COMSPEC", "PATHEXT", "SYSTEMDRIVE", "PROGRAMFILES")}
        subprocess.Popen(command, env={**clean, "PATH": os.path.expandvars(r"%SystemRoot%\System32;%SystemRoot%")}, cwd=os.environ["SYSTEMROOT"])
    else:
        table = subprocess.run(["crontab", "-l"], capture_output=True, text=True).stdout
        line = next(l for l in table.splitlines() if l.startswith("@reboot"))
        print("◆ 开机项（", len(line), "个字符）：", line.replace(HOME, "~"))
        # cron 靠这个文件认是不是刚开机
        said = subprocess.run("sudo rm -f /run/crond.reboot /var/run/crond.reboot; sudo systemctl restart cron; systemctl is-active cron", shell=True, capture_output=True, text=True)
        print("◆ cron 重新起来了：", said.stdout.strip(), said.stderr.strip())


def main():
    brain, gateway = (os.path.abspath(p) for p in sys.argv[1:3])
    pretend = "装作" in sys.argv
    if pretend and os.path.exists(ROOT):
        sys.exit("HOME 要换成空目录")
    # 照客户端的装法：大脑在 bin，后台程序在 tools
    edith = os.path.join(ROOT, "bin", "edith" + EXT)
    friday = os.path.join(ROOT, "tools", "edith-friday", "edith-friday" + EXT)
    for a, b in ((brain, edith), (gateway, friday)):
        os.makedirs(os.path.dirname(b), exist_ok=True)
        shutil.copy2(a, b)
    os.makedirs(WORK, exist_ok=True)
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config = {"autoContinue": True, "defaultEngine": "m", "engines": [{"id": "m", "title": "假的", "model": "fake", "thinking": "none", "apiKeySecret": "none", "baseURL": f"http://127.0.0.1:{server.server_port}/v1"}]}
    json.dump(config, open(os.path.join(ROOT, "config.json"), "w", encoding="utf-8"))

    desk = Line([edith, "--stdio", "--linger", "60", "attach", WORK])
    hello = desk.until(lambda m: m.get("method") == "initialize")
    desk.write({"id": hello["id"], "result": {"protocolVersion": "1", "name": "desktop", "receives": ["*", "changed", "rest"], "sessions": "all", "approves": True, "asks": True}})
    desk.until(lambda m: m.get("method") == "initialized")
    session = desk.ask("sessions.create", {})["id"]
    desk.ask("sense", {"text": "干一件很长的活", "kind": "user", "session": session, "mode": "auto"})
    going = os.path.join(ROOT, "projects", "*", "sessions", session + ".going")
    wait("干到一半", 60, lambda: any("run_shell" in open(p, encoding="utf-8").read() for p in glob.glob(going)))
    time.sleep(2)

    page = Line([friday, "--attach"], EDITH_BIN=edith, EDITH_FRIDAY_DIRECTORY=WORK)
    page.ask("hello", {"client": {"kind": "desktop", "name": "EDITH", "platform": "macos", "version": "0.1.0"}, "features": ["flow", "brief"], "protocol": 1})
    print("◆ 开关：", page.ask("loops.list", {})["startup"], "→", page.ask("loops.setStartup", {"on": True})["startup"])
    if not WIN and not MAC:
        print("◆ PATH", len(os.environ["PATH"]), "个字符")
    page.p.kill()
    desk.p.kill()
    off()
    before = len(asked)
    print("◆ 断电。还开着的：", [p for p in running() if alive(p)], flush=True)

    boot(pretend)
    wait("后台程序起来了", 90, lambda: any(alive(p) for p in running()))
    wait("它叫大脑接着做", 60, lambda: any("接着做完上一轮" in a for a in asked[before:]))
    done = os.path.join(ROOT, "projects", "*", "sessions", session + ".jsonl")
    wait("那一轮做完了，记进会话", 30, lambda: any("补完了" in open(p, encoding="utf-8").read() for p in glob.glob(done)))
    off()
    if MAC and not pretend:
        subprocess.run(["launchctl", "bootout", f"gui/{os.getuid()}/com.integem.edith"], capture_output=True)


def alive(pid):
    if WIN:
        return str(pid) in subprocess.run(["tasklist", "/FI", f"PID eq {pid}", "/NH"], capture_output=True, text=True, errors="replace").stdout
    try:
        os.kill(pid, 0)
        return True
    except OSError:
        return False


main()
