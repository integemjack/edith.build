# 常用的操作一样样量：从按下到看见要多久，等的是谁。STEPS=speed_steps.py
# 客户端开着 EDITH_TRACE=1，按了、发了、收了、画完了都记着时刻（src/proto.rs 的 mark）。机器上没有显卡，画一帧慢，主要看等了什么
import glob, hashlib, re, uuid
from datetime import datetime, timedelta, timezone

said = os.path.join(OUT, "log.txt")
# FAR=80（只在 Linux 上）：大脑在「远程」，隔着 80 毫秒来回的真 ssh（tools/far.sh）
FAR = os.environ.get("FAR")
if FAR:
    subprocess.run([os.path.join(HERE, "far.sh"), FAR, str(server.server_port)], check=True, stdin=subprocess.DEVNULL)
LINE = re.compile(r"^(\d+\.\d) (?:(\d+)([→←]) (.*)|(起|按)|画 ([\d.]+))$")
size = lambda: os.path.getsize(said)


def marks(since):
    for line in open(said, "rb").read()[since:].decode("utf-8", "replace").splitlines():
        if m := LINE.match(line):
            yield float(m[1]), m[5] or m[3] or "画", m[2], m[4] or m[6]


def settle(since, still, most=60):
    """等到不再收发"""
    end, last, seen = time.time() + most, time.time(), -1
    while time.time() < end and time.time() - last < still:
        now = sum(what in "→←" for _, what, _, _ in marks(since))
        if now != seen:
            seen, last = now, time.time()
        time.sleep(0.2)


def tell(name, since, origin="按"):
    """按下（origin）以后：第一帧、每个请求多久、最后一个回话到、它画出来"""
    all_ = list(marks(since))
    begun = next((t for t, what, _, _ in all_ if what == origin), None)
    if begun is None:
        return print(f"◆ {name}：没按着", flush=True)
    asked, took, frames, back = {}, [], [], begun
    for t, what, conn, body in all_:
        if t < begun:
            continue
        if what == "画":
            frames.append((t, float(body)))
        elif what in "→←":
            method = re.search(r'"method":"([^"]+)"', body)
            number = re.search(r'"id":(\d+)', body)
            if what == "→" and method and number:
                asked[conn, number[1]] = (t, method[1])
            elif what == "←" and not method and number and (conn, number[1]) in asked:
                at, method = asked.pop((conn, number[1]))
                took.append((t - at, method, at - begun))
                back = max(back, t)
    first = next((t for t, _ in frames), None)
    seen = next((t for t, _ in frames if t > back), None)
    ms = lambda t: "没画" if t is None else f"{t - begun:.0f}"
    slow = "、".join(f"{method} {d:.0f}（{at:.0f} 时问的）" for d, method, at in sorted(took, reverse=True)[:6] if d >= 5)
    print(f"◆ {name}：第一帧 {ms(first)}，回话到齐 {ms(back)}，画出来 {ms(seen)}；{len(took)} 个请求{'，' + slow if slow else ''}；画了 {len(frames)} 帧，最长 {max([d for _, d in frames], default=0):.0f}", flush=True)
    if asked:
        print("  没回的：", [m for _, m in asked.values()], flush=True)


def step(name, *steps, still=1.2):
    since = size()
    do(*steps, quiet=True)
    settle(since, still)
    tell(name, since)


def idle(name):
    """停在这儿不动：该只有光标在闪（一秒两下）"""
    time.sleep(0.8)
    since = size()
    time.sleep(3)
    n = sum(what == "画" for _, what, _, _ in marks(since))
    print(f"◇ 停在{name}：3 秒画了 {n} 帧{'　← 停不下来' if n > 12 else ''}", flush=True)


# 一段两百来问的、三百段短的
def room(work):
    readable = re.sub(r"[^0-9A-Za-z\u4e00-\u9fff]", "-", work)[-60:].strip("-")
    place = os.path.join(ROOT, "home", "projects", f"{readable}-{hashlib.sha256(work.encode()).hexdigest()[:8]}", "sessions")
    os.makedirs(place, exist_ok=True)
    return place


def session(title, messages, ago, work=WORK):
    when = datetime.now(timezone.utc) - timedelta(hours=ago)
    sid = str(uuid.uuid5(uuid.NAMESPACE_URL, title))
    place = room(work)
    rows = [{"created": when.isoformat(timespec="seconds"), "cwd": work, "id": sid, "type": "meta"}, {"title": title, "type": "title"}, *({"message": m, "type": "message"} for m in messages)]
    with open(os.path.join(place, sid + ".jsonl"), "w", encoding="utf-8") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
    os.utime(f.name, (when.timestamp(),) * 2)


docs = [open(p, encoding="utf-8").read() for p in sorted(glob.glob(os.path.join(HERE, "..", "docs", "*.md")))]
long = []
for i, body in enumerate(docs):
    long += [{"role": "user", "content": f"讲讲第 {i} 篇"}, {"role": "assistant", "content": "", "tool_calls": [{"id": f"c{i}", "type": "function", "function": {"name": "read_file", "arguments": json.dumps({"path": f"{i}.md"})}}]},
        {"role": "tool", "tool_call_id": f"c{i}", "name": "read_file", "content": body[:400]}, {"role": "assistant", "content": body}]
session("很长的一段", long, 1)
for i in range(300):
    session(f"短的第 {i} 段", [{"role": "user", "content": f"第 {i} 件事"}, {"role": "assistant", "content": docs[i % len(docs)][:1500]}], 3 + i)
other = os.path.join(ROOT, "书房")
os.makedirs(other, exist_ok=True)
for i in range(3):
    session(f"书房第 {i} 段", [{"role": "user", "content": f"第 {i} 本"}, {"role": "assistant", "content": docs[i][:1500]}], 0.2 + i / 10, other)
for i in range(200):
    write(f"小店/src/第{i}个.rs", f"fn main() {{\n    println!(\"{i}\");\n}}\n")

for name in ["头一次开（大脑也没起）", "再开一次（大脑在）"]:
    since = size()
    start(*(["--ssh", "far"] if FAR else []), env={"EDITH_TRACE": "1"})
    settle(since, 3)
    tell(name, since, "起")
    if name.startswith("头"):
        time.sleep(3)  # 登录 shell 的 PATH 在后台问来记下，要一会儿
        app.kill()
        time.sleep(2)
print([line for line in do("tree", quiet=True).splitlines() if "段" in line][:4])
step("打开一段短的", "press:短的第 0 段")
step("打开一段很长的", "press:很长的一段")
step("再打开短的", "press:短的第 0 段")
do("press:给 EDITH 的话")
step("点开别的目录里的", "press:书房第 0 段")
step("再点回来", "press:短的第 1 段")
step("又点过去", "press:书房第 1 段")
step("又点回来", "press:短的第 0 段")
step("输入框里打一个字", "key:a")
idle("输入框里")
step("打「/」出菜单", "key:{BACKSPACE}", "sleep:300", "key:/")
idle("「/」菜单")
do("key:{BACKSPACE}", "sleep:300")
step("打「@」出菜单", "key:@")
do("key:{BACKSPACE}", "sleep:300", "set:给 EDITH 的话=好了没有", "sleep:300")
step("短的里发一句", "press:发送", still=2)
step("新对话", "press:新对话")
do("set:给 EDITH 的话=好了没有", "sleep:300")
step("新对话里发一句", "press:发送", still=2)
do("press:很长的一段", "sleep:3000", "set:给 EDITH 的话=好了没有", "sleep:300")
step("很长的里发一句", "press:发送", still=2)
do("set:给 EDITH 的话=干活", "sleep:300")
step("让它跑三个命令", "press:发送", still=4)
step("打开文件", "press:文件")
step("点开一个文件", "press:README.md")
idle("文件")
step("打开终端", "press:终端", still=2)
x, y, w, h = at()
do(f"click:{x + w - 200},{min(y + h - 60, 700)}", "sleep:500")  # Windows 的测试机只有 768 高，再低就点到任务栏了
for _ in range(3):
    since = size()
    do("key:a", quiet=True)
    time.sleep(1)
    pressed = [t for t, what, _, _ in marks(since) if what == "按"]
    print("◆ 终端里打一个字：", [f"{t - pressed[0]:.0f}" for t, what, _, _ in marks(since) if what == "画" and pressed and t > pressed[0]][:6], flush=True)
idle("终端里")
step("模型菜单", "press:m1")
do("key:{ESC}", "sleep:300")
step("打开设置", "press:设置")
for page in ["模型", "能力", "智能体", "记忆", "扩展", "助手", "通用"]:
    step(f"设置 › {page}", f"press:{page}")
    idle(f"设置 › {page}")
do("key:{ESC}", "sleep:300")
step("助手", "press:助手")
idle("助手页")
do("press:搜索对话", "sleep:300")
step("搜会话", "key:3")
idle("搜索框里")
shot("量完了")
