#!/usr/bin/env python3
"""造一个隔离的 EDITH 数据目录：配置指向本地假模型、一段用文档拼成的长会话（带工具调用）。
用法：make_home.py <数据目录> <文档目录> <假模型端口> <工作目录>"""
import glob, json, os, sys, uuid
from datetime import datetime, timedelta, timezone

home, docs_dir, port, work = sys.argv[1], sys.argv[2], sys.argv[3], os.path.abspath(sys.argv[4])
import hashlib
os.makedirs(home, exist_ok=True)
os.makedirs(os.path.join(work, ".edith"), exist_ok=True)  # 让工作目录自成一个 EDITH 工作区（不往上找到外面的 git 仓库）


def project_key(path):
    # 同 EDITH home.rs project_key：不是字母数字的换成 -，留后 60 个字，加完整路径 SHA-256 前 8 位
    readable = "".join(c if c.isalnum() else "-" for c in path)[-60:]
    return readable.strip("-") + "-" + hashlib.sha256(path.encode()).hexdigest()[:8]


KEY = project_key(work)
json.dump({"baseURL": f"http://127.0.0.1:{port}/v1", "apiKey": "fake", "model": "fake", "thinking": "off"},
          open(os.path.join(home, "config.json"), "w"), ensure_ascii=False, indent=2)
tz = timezone(timedelta(hours=8))
def session(key, title, cwd, messages, when):
    d = os.path.join(home, "projects", KEY, "sessions")
    os.makedirs(d, exist_ok=True)
    sid = str(uuid.uuid5(uuid.NAMESPACE_URL, key + title))
    with open(os.path.join(d, sid + ".jsonl"), "w", encoding="utf-8") as f:
        f.write(json.dumps({"created": when.isoformat(timespec="seconds"), "cwd": cwd, "id": sid, "type": "meta"}, ensure_ascii=False) + "\n")
        f.write(json.dumps({"title": title, "type": "title"}, ensure_ascii=False) + "\n")
        for m in messages:
            f.write(json.dumps({"message": m, "type": "message"}, ensure_ascii=False) + "\n")
    t = when.timestamp()
    os.utime(os.path.join(d, sid + ".jsonl"), (t, t))

docs = sorted(glob.glob(os.path.join(docs_dir, "*.md")))
now = datetime.now(tz)
msgs = []
for i, p in enumerate(docs):
    name = os.path.basename(p)
    body = open(p, encoding="utf-8").read()
    call = f"call_{i:04d}"
    msgs.append({"role": "user", "content": f"讲讲 {name}"})
    msgs.append({"role": "assistant", "content": "", "reasoning_content": f"先读 {name} 再整理。",
                 "tool_calls": [{"id": call, "type": "function", "function": {"name": "read_file", "arguments": json.dumps({"path": p}, ensure_ascii=False)}}]})
    msgs.append({"role": "tool", "tool_call_id": call, "name": "read_file", "content": body[:400]})
    msgs.append({"role": "assistant", "content": body})
session("demo-long", "Friday Qt 文档逐篇讲解（63 万字）", work, msgs, now - timedelta(hours=2))
# 一些短会话，侧边栏有东西可看
for k in range(1, 31):
    p = docs[k % len(docs)]
    body = open(p, encoding="utf-8").read()
    session(f"demo-{k:02d}", f"第 {k} 段：{os.path.basename(p)} 的要点", work,
            [{"role": "user", "content": f"总结 {os.path.basename(p)}"}, {"role": "assistant", "content": body[:1500 + k * 40]}],
            now - timedelta(hours=3 + k * 5))
print("ok", home)
