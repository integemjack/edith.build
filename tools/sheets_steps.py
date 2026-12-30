# 设置里从里面点开的页：另弹一张盖在上面，底下那张还在；关一张退一张，回来还在原来的地方。STEPS=sheets_steps.py


def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)


def until(word, long=12, gone=False):
    end = time.time() + long
    while time.time() < end:
        said = do("tree", quiet=True)
        if (word in said) != gone:
            return said
        time.sleep(0.2)
    return said


start()
do("press:设置", "sleep:800")
until("连着的大脑")
do("press:模型", "sleep:600")
do("press:接一家服务", "sleep:600")
said = until("接口地址")
right("另弹一张：叫什么、能关", "「接一家服务」" in said and "「取消」" in said and "「关闭」" in said)
right("底下那张的不念", "子智能体用的模型" not in said, "\n" + said)
shot("接一家服务")
do("key:{ESC}", "sleep:600")
said = until("子智能体用的模型")
right("Esc 退一张", "子智能体用的模型" in said and "接口地址" not in said)
do("press:通用", "sleep:600")
until("连着的大脑")
for _ in range(6):
    do("press:往下翻", "sleep:300", quiet=True)
do("press:看看有什么", "sleep:3000")
said = until("看看有什么", gone=True)
right("滚下去点开的那张", "「关闭」" in said and "看看有什么" not in said and "「通用」" not in said, "\n" + said)
shot("从别处导入")
do("press:关闭", "sleep:600")
said = until("看看有什么")
right("关了还滚在底下", "看看有什么" in said and "往上翻" in said, "\n" + said)
shot("回来还在底下")
do("press:关闭", "sleep:600")
said = until("看看有什么", gone=True)
right("再关就没有了", "看看有什么" not in said and "「助手" in said, "\n" + said)
shot("都关了")
