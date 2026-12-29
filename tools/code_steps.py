# 终端里的命令出错了：没看着的时候左边那一行是红的、写明退出码，照打的整行写、密钥遮住；点它就到那个终端。STEPS=code_steps.py
def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)


def rows():
    return "\n".join(line.strip() for line in do("tree", quiet=True).splitlines() if "终端里" in line)


line = "$FOO_TOKEN = 'abc'; ping -n 13 127.0.0.1 > $null; cmd /c exit 3" if WIN else "FOO_TOKEN=abc sleep 12; sh -c 'exit 3'"
begun = time.time()
# GNOME 上窗口是最大化的；Mac 上读屏很慢，按钮也用它自己点
start(*(["--click", "942,23,12", "--click", "942,23,27"] if MAC else []), *([] if WIN else ["--click", "760,400,20" if MAC else "1600,500,20", "--type", f"23,{line}", "--type", "24,\n"]), **({"size": "880x620"} if WIN else {"env": {"SHELL": "/bin/zsh"}} if MAC else {}))
if WIN:
    x, y, w, h = at()
    do(f"click:{x + 500},{y + 18}", "press:终端", "sleep:9000", f"click:{x + 500},{y + 220}", "sleep:500", "key:" + line + "{ENTER}", "sleep:3000")
elif not MAC:
    do("press:终端", "sleep:1000")
# Windows 上是等窗口好了才打的，不用再等：趁它还在跑收起来
if not WIN:
    time.sleep(max(0, begun + 28 - time.time()))
if not MAC:
    shot("在跑")
    do("press:收起" if WIN else "press:终端")  # Linux 上「收起」先碰上收起会话列表的
print("左边：", rows(), flush=True)
end, said = time.time() + 40, ""
while "出错了" not in said and time.time() < end:
    time.sleep(1)
    said = rows()
right("左边写明出错了、是哪一行", "终端里出错了（退出码 3），还没看：" + line.replace("abc", "••••") in said, "\n" + said)
shot("出错了")
do("press:终端里出错了")
time.sleep(3)
said = rows()
right("点了就到那里，看过的不列", not said, "\n" + said)
shot("到了那个终端")
