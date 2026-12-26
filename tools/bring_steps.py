# 头一次打开、这台上有 Friday：搬过来，接着聊。STEPS=bring_steps.py。照各系统 Friday 平时放数据的地方造一份假的，已经有的不碰
base = os.environ["APPDATA"] if WIN else os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
friday = os.path.join(base, "Friday")
os.makedirs(friday)
make = lambda name, what: json.dump(what, open(os.path.join(friday, name), "w", encoding="utf-8"), ensure_ascii=False)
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
start("--home", os.path.join(ROOT, "新家"))
do("sleep:4000")
shot("头一次打开")
do("press:搬过来", "sleep:2500")
shot("能搬的")
do("press:导入", "sleep:3000")
shot("搬过来了")
do("press:改进货单", "sleep:2000")
shot("搬来的对话")
say("接着改", 5000)
shot("接着聊")
