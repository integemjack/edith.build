# Windows：平常要做的都做一遍，除了我们自己的窗口，不该有别的冒出来（一闪的黑窗口也算）。pops.ps1 一直盯着
seen = os.path.join(OUT, "窗口.txt")
subprocess.Popen(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(HERE, "pops.ps1"), seen])
while not os.path.exists(seen):
    time.sleep(0.2)
time.sleep(1)
marks = []


def now(name):
    marks.append((time.time() * 1000, name))
    print("—", name, flush=True)


HOME = os.path.join(ROOT, "home")
os.makedirs(os.path.join(HOME, "friday/assistant"), exist_ok=True)
write("home/friday/assistant/settings.json", '{"enabled": true, "autoWakesPerHour": 0}')
# 一个 MCP 服务（npx 那样的 .cmd），一个钩子
write("srv.py", """import json, sys
for line in sys.stdin:
    q = json.loads(line)
    if "id" in q:
        r = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "店", "version": "1"}} if q["method"] == "initialize" else {"tools": [{"name": "look", "description": "看库存", "inputSchema": {"type": "object", "properties": {}}}]}
        print(json.dumps({"jsonrpc": "2.0", "id": q["id"], "result": r}), flush=True)
""")
write("srv.cmd", f'@"{sys.executable}" "{os.path.join(ROOT, "srv.py")}"\r\n')
config = json.load(open(os.path.join(HOME, "config.json"), encoding="utf-8"))
config["mcpServers"] = {"店": {"command": os.path.join(ROOT, "srv.cmd"), "args": []}}
write("home/config.json", json.dumps(config, ensure_ascii=False))
write("home/hooks.json", json.dumps({"hooks": {"PreToolUse": [{"matcher": "*", "hooks": [{"type": "command", "command": "exit 0"}]}], "UserPromptSubmit": [{"hooks": [{"type": "command", "command": "exit 0"}]}]}}))

do("screen:1920,1080")
now("打开客户端")
start()
time.sleep(6)
now("发一句")
say("看看排版的样子", 4000)
now("跑命令、写文件")
say("干活", 14000)
now("看文件")
do("press:文件", "sleep:2500", "press:新的.md", "sleep:1500")
shot("文件")
now("终端")
do("press:终端", "sleep:6000")
shot("终端")
now("设置，一页页看")
do("press:设置", "sleep:1500")
for group in ("通用", "模型", "智能体", "记忆", "扩展", "助手"):
    do("press:" + group, "sleep:2500")
for page in ("存储", "本地能力", "插件", "钩子", "工具", "定时任务"):
    do("press:" + page, "sleep:2500", quiet=True)
shot("设置")
do("key:{ESC}", "sleep:500")
now("助手")
do("press:助手", "sleep:4000", "set:给助手的话=你好", "sleep:300", "press:发送", "sleep:6000")
shot("助手")
now("另开一段，再发一句")
do("press:新对话", "sleep:800")
say("干活", 14000)
now("后台命令，点停")
say("慢慢跑", 6000)
do("press:停", "sleep:4000")
now("删一段")
x, y, w, h = at()
do(f"right:{x + 110},{y + 175}", "sleep:800")
shot("右键")
do("press:删除", "sleep:1200", "press:删除", "sleep:5000")
now("会话单独开窗口")
x, y, w, h = at()
do(f"right:{x + 110},{y + 175}", "sleep:800", "press:在新窗口中打开", "sleep:4000")
shot("单独的窗口")
now("关窗口、再叫回来")
x, y, w, h = at()
do(f"click:{x + w - 23},{y + 22}", "sleep:2500")
again = subprocess.Popen([APP, "--config", os.path.join(ROOT, "config")])
time.sleep(5)
shot("叫回来")
now("资源管理器没了又回来")
# 它在忙、没起来时图标放不上去：回来以后要自己补上。这一段里它自己的窗口不算
GONE = """
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class T {
  [DllImport("shell32.dll")] static extern bool Shell_NotifyIconW(int what, IntPtr data);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr p, IntPtr after, string c, string t);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  public static string Look(uint pid) {
    IntPtr h = IntPtr.Zero, d = Marshal.AllocHGlobal(976); string said = "";
    while ((h = FindWindowExW(IntPtr.Zero, h, "tray_icon_app", null)) != IntPtr.Zero) {
      uint p; GetWindowThreadProcessId(h, out p); if (p != pid) continue;
      // 什么也不改地「改」一下：在的才成
      for (int id = 0; id < 40; id++) { for (int i = 0; i < 976; i += 4) Marshal.WriteInt32(d, i, 0); Marshal.WriteInt32(d, 976); Marshal.WriteIntPtr(d, 8, h); Marshal.WriteInt32(d, 16, id); if (Shell_NotifyIconW(1, d)) said += "在（第 " + id + " 个）"; }
    }
    return said == "" ? "不在" : said;
  }
}
'@
"""


def icon(name):
    out = subprocess.run(["powershell", "-NoProfile", "-Command", GONE + f"[Console]::OutputEncoding = [Text.Encoding]::UTF8; [T]::Look({app.pid})"], capture_output=True)
    print("  图标，", name, "：", (out.stdout + out.stderr).decode("utf-8", "replace").strip()[:300], flush=True)


icon("平时")
end = time.time() + 14
downs = threading.Thread(target=lambda: [subprocess.run(["taskkill", "/f", "/im", "explorer.exe"], capture_output=True) or time.sleep(0.3) for _ in iter(lambda: time.time() < end, False)])
downs.start()
time.sleep(2)
say("看看排版的样子", 3000)
icon("资源管理器没了")
downs.join()
time.sleep(1)
if b"explorer" not in subprocess.run(["tasklist"], capture_output=True).stdout.lower():
    subprocess.Popen(["explorer.exe"])
time.sleep(16)
icon("它回来以后")
shot("图标")
x, y, w, h = at()
do(f"click:{x + w - 23},{y + 22}", "sleep:2000")
print("  关了窗口，程序", "还在" if app.poll() is None else "没了", flush=True)
now("退出")
subprocess.run([APP, "--config", os.path.join(ROOT, "config"), "--quit"], timeout=30)
time.sleep(8)
now("完")
open(seen + ".停", "w").close()
time.sleep(1.5)
ours = ("edith-desktop",)
rows = [line.split("|") for line in open(seen, encoding="utf-8").read().splitlines() if line.count("|") >= 7]
for begin, end in zip(marks, marks[1:]):
    # Windows 终端里的，关的时候标题才是跑的什么。wsl 是 GitHub 的机器自己隔一会儿弹的；没大小的是它里面用的
    new = [r for r in rows if begin[0] <= float(r[0]) < end[0] and r[1] == ("没了" if r[2].startswith("CASCADIA") else "出来") and r[4] not in ours]
    new = [r for r in new if "wsl" not in r[3] and r[6] != "0x0" and r[7] != "藏着" and (r[7] != "不可见" or r[1] == "没了")]
    print("◆", begin[1], "：", "没有别的窗口" if not new else f"✗ {len(new)} 个")
    said = {}
    for r in new:
        said[(r[4], r[2], r[3][:90], r[7])] = said.get((r[4], r[2], r[3][:90], r[7]), 0) + 1
    for k, n in said.items():
        print("     ", n, "×", " | ".join(k))
print("我们自己的：", sorted({(r[2], r[3], r[6]) for r in rows if r[4] in ours and r[1] == "出来"}))
