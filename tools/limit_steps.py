# 限制登录次数、还丢包的远程：从没装过 EDITH 开始走一遍（Linux）。STEPS=limit_steps.py，先跑 tools/far.sh（LIMIT=1 LOSS=3）
# 客户端装上去的 edith 是 EDITH_PACKAGES 里的包
import re, shutil

said = os.path.join(OUT, "log.txt")
home = os.path.expanduser("~")
shop, books = os.path.join(home, "shop"), os.path.join(home, "books")
size = lambda: os.path.getsize(said)
logins = lambda: subprocess.run("sudo grep -c 'Accepted publickey' /tmp/far-sshd.log", shell=True, capture_output=True, text=True).stdout.strip()
refused = lambda: subprocess.run("sudo ip netns exec far iptables -nvL INPUT | awk '/REJECT/ {print $1}'", shell=True, capture_output=True, text=True).stdout.strip()
subprocess.run([os.path.join(HERE, "far.sh"), "80", str(server.server_port)], check=True, stdin=subprocess.DEVNULL, env={**os.environ, "LIMIT": "1", "LOSS": "3"})
shutil.rmtree(os.path.join(home, ".edith"), ignore_errors=True)
for d in [shop, books, os.path.join(home, ".edith")]:
    os.makedirs(d, exist_ok=True)
# 那边的网络空间上不了网，装不了助手：先放好
os.makedirs(os.path.join(home, ".edith", "bin"), exist_ok=True)
shutil.copy(os.path.join(os.path.dirname(BRAIN), "edith-friday"), os.path.join(home, ".edith", "bin"))
shutil.copy(os.path.join(ROOT, "home", "config.json"), os.path.join(home, ".edith", "config.json"))


def far(*more):
    global app
    app = subprocess.Popen([APP, shop, "--ssh", "far", "--config", os.path.join(ROOT, "config"), "--size", "1000x690", *more], stdout=log, stderr=subprocess.STDOUT, env={**os.environ, "EDITH_TRACE": "1"})


def until(what, most):
    """等到界面上有这几个字，回过了几秒"""
    begun = time.time()
    while time.time() - begun < most and app.poll() is None:
        if what in do("tree", quiet=True):
            return f"{time.time() - begun:.0f} 秒"
        time.sleep(0.5)
    do("tree")
    return f"{most} 秒还没有"


def news(since):
    for line in open(said, "rb").read()[since:].decode("utf-8", "replace").splitlines():
        if re.search(r'"here"|"initialize"|sessions\.get|按$|那头', line):
            print("   ", line[:130])


def tell(name, more=""):
    print(f"◆ {name}{'：' + more if more else ''}；一共登录了 {logins()} 次，被挡 {refused()} 个包", flush=True)


far()
tell("第一次连，自动装好 EDITH", until("m1", 150))
shot("第一次连上")
do("press:终端")
time.sleep(5)
shot("开了终端")
do("press:终端")
tell("助手也连上", until("没有在跑的", 60))
shot("助手连上了")
for d, words in [(shop, "小店头一段"), (books, "书房头一段")]:
    subprocess.run([os.path.join(home, ".edith/bin/edith"), words], cwd=d, stdin=subprocess.DEVNULL, capture_output=True)
app.kill()
time.sleep(2)
since = size()
far()
tell("关了马上再开", until("书房头一段", 90))
until("m1", 90)
news(since)
for n in range(8):
    since = size()
    do("press:" + ["书房头一段", "小店头一段"][n % 2])
    time.sleep(1.2)
    news(since)
tell("连着换了八回目录")
shot("换完了")
time.sleep(45)
tell("又过了 45 秒（看过有没有新版）")
app.kill()
time.sleep(1)
for _ in range(7):
    subprocess.run(["ssh", "-T", "-o", "BatchMode=yes", "far", "true"], capture_output=True)
since = size()
far()
time.sleep(5)
shot("一打开就被挡着")
tell("被挡着时打开", until("m1", 120))
news(since)
shot("自己连上了")
print(subprocess.run("ls -la ~/.edith/bin; ps axo pid,ppid,etimes,command | grep '[.]edith/bin'", shell=True, capture_output=True, text=True).stdout)
