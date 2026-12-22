#!/usr/bin/env python3
"""本地假模型（OpenAI 兼容，只做流式 chat/completions）：先想一小段，再按 RATE 字/秒把一篇文档当回复流出来。
用法：fake_model.py <端口> <文档目录> [每秒字数]
这句话里有「样子」：回 sample.md（各种 Markdown）；有「并联」：并联派出四个子智能体，每个调几次工具再写结论。"""
import glob, hashlib, json, os, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(sys.argv[1])
DOCS = sorted(glob.glob(os.path.join(sys.argv[2], "*.md")))
RATE = float(sys.argv[3]) if len(sys.argv) > 3 else 90.0


def last_user(messages):
    for m in reversed(messages):
        if m.get("role") == "user":
            c = m.get("content")
            return c if isinstance(c, str) else json.dumps(c, ensure_ascii=False)
    return ""


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def do_GET(self):
        body = json.dumps({"data": [{"id": "fake", "object": "model"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def chunk(self, delta, finish=None):
        obj = {"id": "x", "object": "chat.completion.chunk", "model": "fake", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
        data = ("data: " + json.dumps(obj, ensure_ascii=False) + "\n\n").encode()
        self.wfile.write(b"%x\r\n%s\r\n" % (len(data), data))
        self.wfile.flush()

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))))
        text = last_user(req.get("messages", []))
        if not req.get("stream"):
            body = json.dumps({"choices": [{"index": 0, "message": {"role": "assistant", "content": "好的。"}, "finish_reason": "stop"}],
                               "usage": {"prompt_tokens": 10, "completion_tokens": 2, "total_tokens": 12}}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        pick = int(hashlib.md5(text.encode()).hexdigest(), 16) % max(1, len(DOCS))
        doc = open(DOCS[pick], encoding="utf-8").read() if DOCS else "收到。"
        n = 3000
        for k in ("短", "short"):
            if k in text:
                n = 200
        if "长" in text:
            n = 12000
        reply = doc[:n]
        think = "先看看用户要什么：" + text[:60] + "。挑一篇相关的文档整理出来。"
        users = [m for m in req.get("messages", []) if m.get("role") == "user"]
        first = json.dumps(users[0]["content"], ensure_ascii=False) if users else ""
        used = sum(1 for m in req.get("messages", []) if m.get("role") == "tool")
        call = None
        if "看看第" in first and "用户的原话" in first:  # 子智能体
            files = ["fake_model.py", "make_home.py", "不存在.md", "sample.md"]
            who = int(first.split("看看第")[1][0])
            if used < who + 1:
                call = ("read_file", {"path": files[(who + used) % 4]})
            reply = doc[:300 + who * 150]
        elif "交回" in text:
            reply = "四个都看完了，没有问题。"
        elif "并联" in text and not used:
            call = ("run_parallel_tasks", {"tasks": [{"name": f"检查员{k}", "task": f"看看第{k}部分的文件，写一段结论"} for k in range(1, 5)]})
        elif "并联" in text or "并联" in first and used:
            reply = "派出去了，等它们回来。"
        elif "样子" in text:
            reply = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "sample.md"), encoding="utf-8").read()
        try:
            for i in range(0, len(think), 8):
                self.chunk({"reasoning_content": think[i:i + 8]})
                time.sleep(8 / RATE / 2)
            if call:
                time.sleep(0.4)
                self.chunk({"tool_calls": [{"index": 0, "id": "call_%s_%d" % (hashlib.md5(first.encode()).hexdigest()[:6], used), "type": "function",
                                            "function": {"name": call[0], "arguments": json.dumps(call[1], ensure_ascii=False)}}]})
                reply = ""
            step = 6
            for i in range(0, len(reply), step):
                self.chunk({"content": reply[i:i + step]})
                time.sleep(step / RATE)
            obj = {"id": "x", "object": "chat.completion.chunk", "model": "fake", "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls" if call else "stop"}],
                   "usage": {"prompt_tokens": 1000, "completion_tokens": len(reply) // 2, "total_tokens": 1000 + len(reply) // 2}}
            data = ("data: " + json.dumps(obj) + "\n\ndata: [DONE]\n\n").encode()
            self.wfile.write(b"%x\r\n%s\r\n0\r\n\r\n" % (len(data), data))
        except (BrokenPipeError, ConnectionResetError):
            pass


ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
