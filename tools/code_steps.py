# 终端里的命令出错了：没看着的时候左边那一行是红的、写明退出码，照打的整行写、密钥遮住；点它就到那个终端。
# 放到后台的出错了也一样（Mac 上不试）。Windows 上再看 PowerShell 自己的命令也列着、打开的窗口不列。最后强行结束，看留下的临时文件再打开时清没清。STEPS=code_steps.py
import glob
import tempfile


def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)


def wait_wrong():
    end, said = time.time() + 40, ""
    while "出错了" not in said and time.time() < end:
        time.sleep(1)
        said = rows()
    return said


def rows():
    return "\n".join(line.strip() for line in do("tree", quiet=True).splitlines() if "终端里" in line)


line = "$FOO_TOKEN = 'abc'; ping -n 13 127.0.0.1 > $null; cmd /c exit 3" if WIN else "FOO_TOKEN=abc sleep 12; sh -c 'exit 3'"
behind = "$j = Start-Job { Start-Sleep 12; throw 'no' }" if WIN else "sleep 9 | sh -c 'sleep 10; exit 5' &"
begun = time.time()
# GNOME 上窗口是最大化的；Mac 上读屏很慢，按钮也用它自己点
start(*(["--click", "942,23,12", "--click", "942,23,27"] if MAC else []), *([] if WIN else ["--click", "760,400,20" if MAC else "1600,500,20", "--type", f"23,{line}", "--type", "24,\n"]), *(["--type", f"60,{behind}", "--type", "61,\n"] if not WIN and not MAC else []), **({"size": "880x620"} if WIN else {"env": {"SHELL": "/bin/zsh"}} if MAC else {}))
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
said = wait_wrong()
right("左边写明出错了、是哪一行", "终端里出错了（退出码 3），还没看：" + line.replace("abc", "••••") in said, "\n" + said)
shot("出错了")
do("press:终端里出错了")
time.sleep(3)
said = rows()
right("点了就到那里，看过的不列", not said, "\n" + said)
shot("到了那个终端")
if not MAC:
    if WIN:
        do(f"click:{x + 500},{y + 220}", "sleep:500", "key:" + behind.replace("{", "<").replace("}", "{}}").replace("<", "{{}") + "{ENTER}", "sleep:5000")
    else:
        time.sleep(max(0, begun + 65 - time.time()))
    shot("放到后台")
    do("press:收起" if WIN else "press:终端")
    print("左边：", rows(), flush=True)
    said = wait_wrong()
    right("放到后台的也写明", f"终端里放到后台的出错了（退出码 {1 if WIN else 5}），还没看：" + behind.removesuffix(" &") in said, "\n" + said)
    shot("后台的出错了")
    do("press:终端里放到后台的出错了", "sleep:3000")
    said = rows()
    right("看过的不列", not said, "\n" + said)
if WIN:
    # 打开一个窗口：它开着，可终端里没有在跑的
    do("key:charmap{ENTER}", "sleep:4000")
    do(f"click:{x + 500},{y + 220}", "sleep:4000", "press:收起", "sleep:1500")
    said = rows()
    there = subprocess.run(["tasklist", "/fi", "imagename eq charmap.exe"], capture_output=True, text=True, errors="replace").stdout
    right("打开的窗口不算在跑", "charmap.exe" in there and not said, "\n" + said)
    shot("开着窗口")
    subprocess.run(["taskkill", "/f", "/im", "charmap.exe"], capture_output=True)
    # PowerShell 自己的命令、放到后台的
    do("press:终端", "sleep:2000", f"click:{x + 500},{y + 220}", "sleep:500", "key:$j = Start-Job {{} Start-Sleep 300 {}}{ENTER}", "sleep:6000", "key:Start-Sleep 40{ENTER}", "sleep:4000", "press:收起", "sleep:1500")
    said = rows()
    right("自己的命令和后台的各一行", "Start-Sleep 40" in said and "$j = Start-Job { Start-Sleep 300 }" in said, "\n" + said)
    shot("自己的命令")


def kept():
    return set(glob.glob(os.path.join(tempfile.gettempdir(), "edith-shell-*")))


# 强行结束：来不及删，里面还有打的那一行
was = kept()
app.kill()
time.sleep(3)
left = kept()
typed = "".join(open(os.path.join(one, "typed"), encoding="utf-8", errors="replace").read() for one in left if os.path.exists(os.path.join(one, "typed")))
start()
end = time.time() + 20
while left & kept() and time.time() < end:
    time.sleep(1)
right("强行结束留下的，再打开就清掉", was and left == was and typed and not left & kept(), "\n", was, left, bool(typed), kept())

# 正常退的自己删（Mac 上叫它退走的是系统那条路）
if not MAC:
    do("press:终端", "sleep:9000")
    was = kept()
    subprocess.run([APP, "--config", os.path.join(ROOT, "config"), "--quit"], timeout=90)
    end = time.time() + 20
    while app.poll() is None and time.time() < end:
        time.sleep(0.5)
    time.sleep(1)
    right("正常退的不留", was and app.poll() is not None and not kept(), "\n", was, app.poll(), kept())
