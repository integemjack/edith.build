# 头一次打开、这台上有 Friday：搬过来，接着聊。STEPS=bring_steps.py。照各系统 Friday 平时放数据的地方造一份假的，已经有的不碰
base = os.environ["APPDATA"] if WIN else os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
friday = os.path.join(base, "Friday")
os.makedirs(friday)


def make(name, what):
    path = os.path.join(friday, name)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write(what if isinstance(what, str) else json.dumps(what, ensure_ascii=False))


make("engines.json", [{"id": "E1", "title": "商店模型", "baseURL": url, "model": "m1", "apiKeySecret": "SHOP", "supportsVision": False, "visionChecked": url + "|m1"}])
make("secrets.json", {"SHOP": "k-1"})
block = lambda kind, value: {"id": kind, "kind": {kind: {"_0": value}}}
ran = {"id": "T1", "name": "edit_file", "arguments": "{\"path\": \"进货.md\"}", "status": "succeeded", "result": "改好了", "linesAdded": 4, "linesRemoved": 1}
nodes = [
    {"id": "N1", "role": "user", "blocks": [block("text", "把进货单改一下")], "createdAt": "2026-12-20T02:00:00Z"},
    {"id": "N2", "role": "assistant", "parentID": "N1", "blocks": [block("text", "先看看。"), block("tool", ran), block("text", "改好了，**四行**。")], "createdAt": "2026-12-20T02:01:00Z"},
]
make("conversations.json", [
    {"id": "0B66E59B-3C70-44B7-84DA-6B3664E1ABF5", "title": "改进货单", "updatedAt": "2026-12-20T02:01:00Z", "workingDirectory": WORK, "nodes": nodes},
    {"id": "4E05F9E2-DD96-488F-BB95-F50FE960C854", "title": "目录没了的", "updatedAt": "2026-12-19T02:01:00Z", "workingDirectory": os.path.join(ROOT, "没了"), "nodes": nodes[:1]},
])
# 归助手那头管的（要有 edith-friday，和 edith 放在一起就行）、远程机器
loop = lambda n, at, what, **more: {"id": f"L{n}", "number": n, "trigger": {"kind": "weekly", "days": 127, "minuteOfDay": at}, "content": what, "createdBy": "user", "createdAt": "2026-12-01T00:00:00Z", "runCount": 0, "history": [], **more}
make("loops.json", {"nextNumber": 3, "tasks": [
    loop(1, 540, "看看今天要进什么货", target="conversation", conversationID="0B66E59B-3C70-44B7-84DA-6B3664E1ABF5"),
    loop(2, 1320, "提醒我关店前盘点", target="assistant", createdBy="assistant"),
]})
make("Tools/count_lines/tool.json", {"name": "count_lines", "title": "数行数", "description": "数一个文件几行", "language": "python", "permission": "readOnly", "parameters": {"type": "object"}, "enabled": True})
make("Tools/count_lines/main.py", "print(1)\n")
make("Remotes/remotes.json", {"current": "", "remotes": [{"id": "R", "target": "ssh:me@shop.example:2222", "name": "店里那台"}]})
make("Assistant/settings.json", {"enabled": True, "name": "小周", "brainEngineID": "E1", "quietStart": 23, "quietEnd": 8})
note = os.path.join(friday, "Assistant", "attachments", "a", "单子.txt")
make(note, "进货单")
make("Assistant/journal/2026-12-20.jsonl", "".join(json.dumps(one, ensure_ascii=False) + "\n" for one in [
    {"id": "J1", "at": "2026-12-20T02:00:00Z", "kind": "user", "text": "把这张单子给进货那段会话", "data": {"attachments": [note]}},
    {"id": "J2", "at": "2026-12-20T02:00:05Z", "kind": "assistant", "text": "给它了。"},
]))
start("--home", os.path.join(ROOT, "新家"))
do("sleep:4000")
shot("头一次打开")
do("press:搬过来", "sleep:2500")
shot("能搬的")
do("press:导入", "sleep:3000")
shot("搬过来了")
do("press:设置", "sleep:1500", "press:智能体", "sleep:1000", "press:定时任务", "sleep:1500")
shot("搬来的定时任务")
do("press:关闭", "sleep:1000", "press:助手，", "sleep:2500")
shot("搬来的助手")
do("press:改进货单", "sleep:2000")
shot("搬来的对话")
say("接着改", 5000)
shot("接着聊")
