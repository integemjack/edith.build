# look_steps.py 走完接着走的，Windows 上才有的：深色、任务栏、微软拼音、放大比例
subprocess.run(["reg", "add", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", "AppsUseLightTheme", "/t", "REG_DWORD", "/d", "0", "/f"])
forget()
start(size=None)
do("press:看看排版的样子", "sleep:2000")
shot("深色，自己定大小")
print("自己定的", at())
# 任务栏重建了：以前会自己等自己，卡死
for _ in range(5):
    do("taskbar", "sleep:500")
time.sleep(5)
do("rect")
# 微软拼音打字：正写着的跟着光标，空格选上
do("press:新对话", "sleep:800")
x, y, w, h = at()
do("lang:0804", "sleep:1500", "vk:nihao", "sleep:1500")
shot("拼音正写着")
do("vk: ", "sleep:800", "vk:shijie1", "sleep:800")
shot("拼音选上了")
do("tree")
# 对照：记事本里同样打一遍（也没有字就是输入法没起来，不是我们没接住）
ours, app = app, subprocess.Popen(["notepad"])
time.sleep(4)
do("lang:0804", "sleep:1500", "vk:nihao", "sleep:1500")
shot("记事本里正写着")
do("vk: ", "sleep:800")
do("tree")
note, app = app, ours
do("lang:0409", "sleep:500", "press:给 EDITH 的话", "vk:abc", "sleep:500")
do("tree")
shot("英文字母")
# 在桌面上按着一个键切过来：不算打在这里
do(f"click:{x + w + 60},{y + h // 2}", "sleep:300", "down:K", "sleep:200", f"click:{x + w // 2},{y + 22}", "sleep:500", "up:K", "sleep:300")
print("按着 k 切过来以后：")
do("tree")
# 开着的时候改放大比例：窗口跟着变大（记事本做对照）
def grow(name):
    do("scale:2")
    time.sleep(3)
    print(name, "放大后", do("rect", quiet=True))


app = note
grow("记事本")
do("scale:0")
note.kill()
app = ours
time.sleep(2)
print("缩回来", do("rect", quiet=True))
grow("客户端")
do("press:给 EDITH 的话", "vk:xyz", "sleep:500", "tree")
shot("放大到 150%")
do("scale:0")
app.kill()
time.sleep(1)
start(size=None, env={"EDITH_FRAME": "system"})
grow("系统标题栏的")
shot("系统标题栏的")
app.kill()
time.sleep(1)
forget()
start(size=None)
do("press:看看排版的样子", "sleep:2000")
shot("150% 头一次开")
print("150% 自己定的", at())
do("scale:0")
