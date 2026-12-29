# 立体的环，浅色、深色各一遍：新对话中间的、左边「助手」的、在跑的那一行。STEPS=ring_steps.py
for name, face in [("浅色", "0,light"), ("深色", "0,dark")]:
    start("--look", face, env={"EDITH_TRACE": "1"})
    shot(f"新对话，{name}", "sleep:1500")
    say("慢慢跑", 3500)
    shot(f"在跑，{name}")
    shot(f"在跑，过一会儿，{name}", "sleep:700")
    app.kill()
    time.sleep(2)
