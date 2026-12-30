# 对话里的视频：先露第一张，点了在原处放，放完停在最后一张；跳、停、交给系统的程序。片子一秒一个颜色：红、绿、蓝。STEPS=film_steps.py
import shutil


def right(what, ok, *more):
    print("◆", what, "：对" if ok else "：✗ 不对", *more, flush=True)


def until(word, long=12):
    end = time.time() + long
    while time.time() < end:
        said = do("tree", quiet=True)
        if word in said:
            return said
        time.sleep(0.2)
    return said


shutil.copy(os.path.join(HERE, "..", "src", "film-test.mp4"), os.path.join(WORK, "片.mp4"))
opened = os.path.join(OUT, "opened.txt")
fake = os.path.join(OUT, "open.cmd" if WIN else "open.sh")
with open(fake, "w") as f:
    f.write(f"@echo %*>>\"{opened}\"\n" if WIN else f"#!/bin/sh\necho \"$@\" >> '{opened}'\n")
os.chmod(fake, 0o755)
start(env={"EDITH_OPEN": fake})
do("press:新对话", "sleep:500")
say("看片子", 4000)
said = until("播放 片.mp4")
right("有一张能放的", "播放 片.mp4" in said and "用系统的程序打开 片.mp4" in said, "\n" + said)
shot("没放，露着红的")
do("press:播放 片.mp4", "sleep:1200")
shot("放着")
until("0:03 / 0:03")
said = until("播放 片.mp4")
right("放完停下", "播放 片.mp4" in said and "暂停 片.mp4" not in said, "\n" + said)
shot("放完，停在蓝的")
do("press:播放 片.mp4", "sleep:300")
shot("从头再放")
do("press:用系统的程序打开 片.mp4", "sleep:3000")
right("交给系统的程序", os.path.exists(opened) and "mp4" in open(opened, encoding="utf-8", errors="replace").read())
shot("交给系统的程序了")
