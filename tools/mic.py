# 假麦克风（EDITH_MIC）：先静半秒，照平时说话那么快放一段 16000 的录音，之后一直静着
import sys, time, wave

sound = wave.open(sys.argv[1])
data = bytes(16000) + sound.readframes(sound.getnframes()) + bytes(32000 * 120)
start = time.time()
for at in range(0, len(data), 640):
    sys.stdout.buffer.write(data[at : at + 640])
    sys.stdout.buffer.flush()
    time.sleep(max(0, start + at / 32000 - time.time()))
