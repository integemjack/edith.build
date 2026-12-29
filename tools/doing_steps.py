# 在跑的操作只写在最下面「正在处理」那里，跑完了才进对话；卡片排在它上面；派出去的一个一行。STEPS=doing_steps.py
def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)


def tree():
    return do("tree", quiet=True)


def among(said, what):
    """第几行写着它（树照从上到下排），没有的是 -1"""
    return next((i for i, line in enumerate(said.split("\n")) if what in line), -1)


def until(there, long):
    for _ in range(long):
        said = tree()
        if there(said):
            return said
        time.sleep(1)
    return tree()


for look in ["light", "dark"]:
    start("--look", "paper," + look)
    do("press:新对话", "sleep:500")
    say("慢慢跑", 3500)
    said = tree()
    right("在跑的那步写着", said.count(" · 在跑") == 1 and among(said, "跑命令") >= 0, "\n" + said if look == "light" else "")
    shot(look + " 在跑")
    do("press:跑命令", "sleep:800")
    shot(look + " 在跑的点开了")
    said = until(lambda t: "都做完了" in t, 70)
    # 写出来的多，名字那一行可能已经在屏幕上面了
    right("跑完了进对话", " · 在跑" not in said and "思考中" not in said and among(said, "跑命令") < among(said, "都做完了"))
    shot(look + " 跑完了，还开着")
    do("press:新对话", "sleep:500")
    say("干活", 9000)
    shot(look + " 几步收成一行")
    say("清一下", 5000)
    said = tree()
    right("卡片在等你确认上面", 0 <= among(said, "允许执行") < among(said, "等你确认"), "\n" + said)
    shot(look + " 要批准")
    do("press:拒绝", "sleep:4000")
    shot(look + " 拒绝了")
    do("press:新对话", "sleep:500")
    say("派两个人", 5000)
    said = tree()
    right("两个各一行", said.count("子智能体「") >= 2 and "2 个子智能体在干" in said, "\n" + said)
    shot(look + " 派出去两个")
    app.kill()
    time.sleep(3)
