# 缺什么就地装（没有后台程序的机器上打「/loop」、点「念」，都是真的下载，语音将近 2 GB；这几台没有麦克风，不点它），左边列表的菜单、拖宽窄。STEPS=fit_steps.py
import glob
import json
import shutil

alone = os.path.join(ROOT, "只有大脑")
os.makedirs(alone)
BRAIN = shutil.copy2(BRAIN, alone)
start()
say("看看排版的样子", 4000)
# 菜单伸到对话上面，鼠标停的那行要亮
x, y, w, h = at()
do(f"right:{x + 200},{y + 170}", "sleep:600", f"move:{x + 300},{y + 208}", "sleep:300", f"move:{x + 310},{y + 211}")
shot("菜单盖着对话")
do("key:{ESC}", "sleep:300", f"drag:{x + 256},{y + 400},{x + 380},{y + 400}")
shot("列表拖宽了")
do("set:给 EDITH 的话=/loop 10m 看看今天进了什么货", "sleep:300", "press:发送", "sleep:2500")
shot("没装，问装不装")
do("press:下载安装", "sleep:1500")
shot("正在装")
do("sleep:45000")
shot("装好了，定时交给它了")
# 到点做的是同一个大脑：在同一个目录里另起一个，这边就看不到
brains = [json.load(open(f, encoding="utf-8")) for f in glob.glob(os.path.join(ROOT, "home", "instances", "*.json"))]
print("在跑的大脑：", [(b["workspace"], b["pid"], b["version"]) for b in brains], flush=True)
do("press:念", "sleep:3000")
shot("没有语音，问装不装")
do("press:下载安装", "sleep:6000")
shot("正在装语音")
for i in range(60):
    if "正在装语音" not in do("sleep:10000", "tree", quiet=True):
        print("装语音用了", (i + 1) * 10, "秒", flush=True)
        break
shot("语音装好了")
do("sleep:15000")
shot("念出来")
do("press:设置", "sleep:1000", "press:模型", "sleep:800", "press:能力", "sleep:3000")
shot("能力")
do("press:智能体", "sleep:800", "press:定时任务", "sleep:1500")
shot("定时任务")
# 点一下外面：焦点走了就记住
do("press:关闭", "sleep:500", f"click:{x + w + 60},{y + h // 2}", "sleep:1000")
app.kill()
time.sleep(2)
start(size=None)
shot("再开还是那么宽")
