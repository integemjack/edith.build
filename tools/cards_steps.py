# 对话里的卡片只有一圈边框、左边在跑的是闪的点：接着做、再试一次、可以接着做、新建会话。STEPS=cards_steps.py
def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)


for look in ["light", "dark"]:
    start("--look", "paper," + look)
    if look == "light":
        do("press:新对话", "sleep:500")
        say("接口坏了", 4000)
        right("没做成的卡片", "「再试一次」" in do("tree", quiet=True))
        shot("没做成")
        do("press:新对话", "sleep:500")
        say("停在半路", 5000)
        right("停在半路的卡片", "「接着做」" in do("tree", quiet=True))
        shot("停在半路")
        do("press:新对话", "sleep:500")
        say("还能接着做什么", 5000)
        right("可以接着做的卡片", "可以接着做" in do("tree", quiet=True))
        shot("可以接着做")
    do("press:新对话", "sleep:500")
    say("还有别的事吗", 5000)
    right("新建会话的卡片", "新建会话" in do("tree", quiet=True))
    shot(look + " 新建会话")
    do("press:开始", "sleep:2500")
    shot(look + " 另开的在跑", "sleep:600")
    shot(look + " 另开的在跑，点暗下去", "sleep:300")
    do("sleep:12000")
    shot(look + " 另开的跑完了")
    app.kill()
    time.sleep(3)
