# 反复开、连上、关掉，看有没有哪次卡在刚开的时候：STEPS=again_steps.py。卡住的打出各个线程停在哪。
# 前一半当桌面还没摆好（刚登录）：托盘图标的扩展一直不回话，窗口也不该等它
TURNS = int(os.environ.get("TURNS", "6"))
if not WIN and not MAC:
    for name in gnome.shell("Main.extensionManager.getUuids()") or []:
        if "appindicator" in name.lower():
            gnome.shell(f"Main.extensionManager.enableExtension('{name}')")
    time.sleep(3)
for turn in range(TURNS):
    if not WIN and not MAC:
        gnome.shell(f"Main.layoutManager._startingUp = {'true' if turn < TURNS // 2 else 'false'}; 0")
    begun = time.time()
    start()
    print(f"第 {turn + 1} 次：{time.time() - begun:.1f} 秒", flush=True)
    app.kill()
    app.wait(20)
