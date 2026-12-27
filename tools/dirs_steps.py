# 这段会话另外加的目录：命令改了里面的文件，算不算改动、文件树里标没标、对比看不看得到；子会话带没带。STEPS=dirs_steps.py
import glob, re


def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)


def seen(*parts):
    return any(all(part in line for part in parts) for line in do("tree", quiet=True).splitlines())


DESIGN = os.path.join(ROOT, "设计稿")
os.makedirs(DESIGN, exist_ok=True)
write("设计稿/说明.md", "# 登录页\n\n超时 10 秒\n按钮：提交\n")
# 去改别处的脚本：命令里看不出改了哪
script = f"$d = '{DESIGN}'\nSet-Content -Encoding UTF8 \"$d\\说明.md\" \"# 登录页`n`n超时 30 秒`n按钮：提交\"\nSet-Content \"$d\\logo.svg\" '<svg/>'\nAdd-Content README.md '两件八折'\n"
if WIN:
    open(os.path.join(WORK, "sync.ps1"), "w", encoding="utf-8-sig").write(script)
else:
    write("小店/sync.sh", f"printf '# 登录页\\n\\n超时 30 秒\\n按钮：提交\\n' > '{DESIGN}/说明.md'\necho '<svg/>' > '{DESIGN}/logo.svg'\necho 两件八折 >> README.md\n")
start()
do("press:新对话", "sleep:500")
say("改一下登录页", 3000)
# 系统的选目录窗口脚本点不了：直接记上，换段会话再回来就看得到
kept = os.path.join(ROOT, "home", "friday.json")
one = max(glob.glob(os.path.join(ROOT, "home", "projects", "*", "sessions", "*")), key=os.path.getmtime)
value = json.load(open(kept, encoding="utf-8")) if os.path.exists(kept) else {}
value.setdefault("settings", {}).setdefault(os.path.basename(one).split(".")[0], {}).update(directories=[DESIGN], permissionMode="full")
json.dump(value, open(kept, "w", encoding="utf-8"), ensure_ascii=False)
do("press:新对话", "sleep:800", "press:改一下登录页", "sleep:1500")
right("输入框下面写着 +1", seen("工作目录：小店，另外加了 1 个"))
say("改设计", 6000)
do("tree")
do("press:文件", "sleep:2500")
shot("改了哪些")
right("里面的改动也列着", seen("说明.md", "+1", "设计稿") and seen("logo.svg", "设计稿"))
right("工作目录里的写短的", seen("README.md", "+1") and not seen("M，README.md", "小店"))
right("文件树里有另外加的目录", seen("另外加的目录"))
row = re.search("「(设计稿，[^」]+)」", do("tree", quiet=True))
do("press:" + (row[1] if row else "设计稿，"), "sleep:2000")
shot("展开了")
do("press:M，说明.md", "sleep:2500")
right("看得到改动", seen("超时 10 秒") and seen("超时 30 秒"))
shot("改动")
do("press:关掉这个文件", "sleep:800", "press:撤回这个文件的改动", "sleep:1000")
say("看看别的事", 4000)
do("press:开始", "sleep:4000", "press:过会儿做", "sleep:2500")
right("子会话也带着", seen("工作目录：小店，另外加了 1 个"))
shot("子会话")
