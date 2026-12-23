#!/usr/bin/env python3
"""假的 Wayland 桌面 + 输入法（text-input-v3），测 Linux 上的窗口和中文输入用，不用装合成器。

fake_wayland.py [--echo] [--no-ime] [--clip] [--scale 1.25] [--whole] -- 程序 参数…     步骤从标准输入读，一行一个：
  preedit 字   组字（空着 = 清掉）      commit 字   上屏
  keys 29+30   组合键（29 Ctrl、42 Shift、56 Alt）   board 字   别的程序复制了   board?   别的程序来粘
  key 键码     按一下（evdev 键码，14 退格、28 回车）   click x y   drag x y x2 y2   size 宽 高 [1 放大]   scale 倍数   how   shot 图.png   sleep 秒   blur   focus
--echo：每次 commit 都回一个 done（有的合成器这样）；--no-ime：不给 text-input；--clip：给剪贴板；--scale：屏幕放大几倍（--whole：老办法，只有整数倍）
"""
import array, mmap, os, socket, struct, subprocess, sys, threading, time, zlib

args, cmd = sys.argv[1:sys.argv.index("--")], sys.argv[sys.argv.index("--") + 1:]
ECHO, IME = "--echo" in args, "--no-ime" not in args
KEYMAP = b'xkb_keymap { xkb_keycodes { include "evdev+aliases(qwerty)" }; xkb_types { include "complete" }; xkb_compat { include "complete" }; xkb_symbols { include "pc+us+inet(evdev)" }; };\0'
W, H = 1100, 800
path = os.path.join(os.environ["XDG_RUNTIME_DIR"], "wayland-fake")
if os.path.exists(path):
    os.unlink(path)
srv = socket.socket(socket.AF_UNIX)
srv.bind(path)
srv.listen(4)
GLOBALS = [("wl_compositor", 5), ("wl_subcompositor", 1), ("wl_shm", 1), ("wl_output", 4), ("xdg_wm_base", 3), ("wl_seat", 5)] + ([("zwp_text_input_manager_v3", 1)] if IME else []) + ([("zwlr_data_control_manager_v1", 1)] if "--clip" in args else [])
SCALE = float(args[args.index("--scale") + 1]) if "--scale" in args else 1.0
WHOLE = "--whole" in args
if not WHOLE:
    GLOBALS += [("wp_viewporter", 1), ("wp_fractional_scale_manager_v1", 1)]
TOP = {5: "拖窗口", 6: "拖边", 9: "放大", 10: "还原", 11: "全屏", 13: "收起"}
clip = {"text": None, "from": None, "types": []}
t0 = time.time()


def u(*v):
    return b"".join(struct.pack("<i" if x < 0 else "<I", x) for x in v)


def s(text):
    if text is None:
        return u(0)
    b = text.encode() + b"\0"
    return u(len(b)) + b + b"\0" * (-len(b) % 4)


class Client:
    def __init__(self, sock):
        self.k, self.obj, self.fds, self.lock = sock, {1: "wl_display"}, [], threading.RLock()
        self.pools, self.bufs, self.pend, self.shown, self.frames = {}, {}, {}, {}, {}
        self.serial, self.main, self.keyboard, self.pointer, self.ti, self.ready = 1, None, None, None, None, False
        self.view_of, self.dest, self.fs, self.bs, self.output = {}, None, None, 1, None
        self.mine, self.held = 0xFF000000, None
        self.commits, self.rect, self.enabled, self.area, self.paints = 0, None, False, None, 0

    def ev(self, obj, op, body=b"", fd=None):
        m = struct.pack("<II", obj, (8 + len(body)) << 16 | op) + body
        with self.lock:
            if self.held is not None:  # 几条要一起到（同真的桌面，一轮只发一次）
                self.held += m
                return
            try:
                self.k.sendmsg([m], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [fd]))] if fd is not None else [])
            except OSError:
                pass  # 对方走了

    def next(self):
        self.serial += 1
        return self.serial

    def run(self):
        data = b""
        while True:
            try:
                got, anc, _, _ = self.k.recvmsg(65536, socket.CMSG_SPACE(64))
            except OSError:
                return
            if not got:
                return
            for _, _, d in anc:
                self.fds += array.array("i", d[: len(d) // 4 * 4]).tolist()
            data += got
            while len(data) >= 8:
                obj, so = struct.unpack_from("<II", data)
                n = so >> 16
                if len(data) < n:
                    break
                body, data = data[8:n], data[n:]
                with self.lock:
                    self.req(obj, so & 0xFFFF, body)

    def req(self, o, op, b):
        kind = self.obj.get(o, "?")
        a = lambda i: struct.unpack_from("<I", b, i * 4)[0]
        i = lambda k: struct.unpack_from("<i", b, k * 4)[0]
        if kind == "wl_display" and op == 0:
            self.ev(a(0), 0, u(0)), self.ev(1, 1, u(a(0)))
        elif kind == "wl_display":
            self.obj[a(0)] = "wl_registry"
            for n, (name, v) in enumerate(GLOBALS):
                self.ev(a(0), 0, u(n) + s(name) + u(v))
        elif kind == "wl_registry":
            name, new = GLOBALS[a(0)][0], struct.unpack_from("<I", b, len(b) - 4)[0]
            self.obj[new] = name
            if name == "wl_shm":
                self.ev(new, 0, u(0)), self.ev(new, 0, u(1))
            if name == "wl_seat":
                self.ev(new, 0, u(3)), self.ev(new, 1, s("seat0"))
            if name == "wl_output":
                self.ev(new, 0, u(0, 0, 300, 200, 0) + s("x") + s("y") + u(0)), self.ev(new, 1, u(3, 1920, 1200, 60000)), self.ev(new, 3, u(int(SCALE + 0.999) if WHOLE else 1)), self.ev(new, 2)
                self.output = new
        elif kind == "wl_compositor":
            self.obj[a(0)] = "wl_surface" if op == 0 else "wl_region"
        elif kind == "wl_subcompositor" and op == 1:
            self.obj[a(0)] = "wl_subsurface"
        elif kind == "wl_shm":
            self.obj[a(0)] = "wl_shm_pool"
            self.pools[a(0)] = self.fds.pop(0)
        elif kind == "wl_shm_pool" and op == 0:
            self.obj[a(0)] = "wl_buffer"
            self.bufs[a(0)] = (self.pools[o], a(1), a(2), a(3), a(4))
        elif kind == "wl_surface":
            if op == 1:
                self.pend[o] = a(0)
            elif op == 3:
                self.frames.setdefault(o, []).append(a(0))
            elif op == 6:
                self.commit(o)
            elif op == 8 and o == self.main:
                self.bs = a(0)
        elif kind == "wp_viewporter" and op == 1:
            self.obj[a(0)] = "wp_viewport"
            self.view_of[a(0)] = a(1)
        elif kind == "wp_viewport" and op == 2 and self.view_of.get(o) == self.main:
            self.dest = (a(0), a(1))
        elif kind == "wp_fractional_scale_manager_v1" and op == 1:
            self.obj[a(0)] = "wp_fractional_scale"
            self.main = self.main or a(1)
            self.fs = a(0) if a(1) == self.main else self.fs
            self.ev(a(0), 0, u(round(SCALE * 120)))
        elif kind == "xdg_wm_base" and op == 2:
            self.obj[a(0)] = "xdg_surface"
            self.main = self.main or a(1)
        elif kind == "xdg_wm_base" and op == 1:
            self.obj[a(0)] = "xdg_positioner"
        elif kind == "xdg_surface" and op == 1:
            self.obj[a(0)] = "xdg_toplevel"
            self.top, self.xs = a(0), o
        elif kind == "wl_seat" and op == 0:
            self.obj[a(0)] = "wl_pointer"
            self.pointer = a(0)
        elif kind == "wl_seat" and op == 1:
            self.obj[a(0)] = "wl_keyboard"
            self.keyboard = a(0)
            fd = os.memfd_create("keymap")
            os.write(fd, KEYMAP)
            self.ev(a(0), 0, u(1, len(KEYMAP)), fd)
            self.ev(a(0), 5, u(25, 600))
        elif kind == "zwp_text_input_manager_v3" and op == 1:
            self.obj[a(0)] = "text_input"
            self.ti = a(0)
        elif kind == "text_input":
            if op in (1, 2):
                self.enabled = op == 1
                self.area = None if op == 1 else self.area
                print("输入法", "开" if op == 1 else "关")
            elif op == 6:
                self.rect = [i(0), i(1), i(2), i(3)]
            elif op == 7:
                self.commits += 1
                if self.rect and self.rect != self.area:
                    self.area = self.rect
                    print("光标 %d,%d %dx%d" % tuple(self.rect))
                if ECHO:
                    self.ev(self.ti, 5, u(self.commits))
        elif kind == "xdg_toplevel" and op in TOP:
            print("窗口：" + TOP[op] + (" 边 %d" % a(2) if op == 6 else ""))
        elif kind == "zwlr_data_control_manager_v1" and op == 0:
            self.obj[a(0)] = "source"
            clip["types"] = []
        elif kind == "zwlr_data_control_manager_v1" and op == 1:
            self.obj[a(0)] = "clip_device"
            if clip["text"] is not None or clip["from"]:
                new, self.mine = self.mine, self.mine + 1
                self.obj[new] = "offer"
                self.held = b""
                self.ev(a(0), 0, u(new))
                for t in clip["types"] or ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"]:
                    self.ev(new, 0, s(t))
                self.ev(a(0), 1, u(new))
                m, self.held = self.held, None
                self.k.sendall(m)
            else:
                self.ev(a(0), 1, u(0))
        elif kind == "source" and op == 0:
            clip["types"].append(b[4 : 3 + a(0)].decode())
        elif kind == "clip_device" and op == 0:
            clip["from"], clip["text"] = (self, a(0)) if a(0) else None, None
            print("剪贴板换了")
        elif kind == "offer" and op == 0:
            fd = self.fds.pop(0)
            if clip["from"]:
                c, src = clip["from"]
                c.ev(src, 0, b, fd)
            else:
                os.write(fd, clip["text"].encode())
            os.close(fd)
        if op == 0 and kind in ("wl_surface", "wl_region", "wl_buffer", "wl_subsurface") or kind == "wl_shm_pool" and op == 1:
            self.ev(1, 1, u(o))

    def commit(self, o):
        if o == self.main and not self.ready:
            self.ready = True
            self.ev(self.top, 0, u(W, H, 0)), self.ev(self.xs, 0, u(self.next()))
        b = self.pend.pop(o, 0)
        if b:
            old = self.shown.get(o)
            self.shown[o] = b
            self.paints += o == self.main
            if o == self.main and not old and self.output:
                self.ev(o, 0, u(self.output))
            if old and old != b:
                self.ev(old, 0)
        done, self.frames[o] = self.frames.get(o, []), []
        if done:
            threading.Timer(1 / 60, lambda: [(self.ev(c, 0, u(int((time.time() - t0) * 1000))), self.ev(1, 1, u(c))) for c in done]).start()

    def focus(self, on=True):
        n = self.next()
        if on:
            self.ev(self.keyboard, 1, u(n, self.main, 0)), self.ev(self.keyboard, 4, u(n, 0, 0, 0, 0))
        else:
            self.ev(self.keyboard, 2, u(n, self.main))
        if self.ti:
            self.ev(self.ti, 0 if on else 1, u(self.main))

    def step(self, line):
        op, _, rest = line.strip().partition(" ")
        ms = int((time.time() - t0) * 1000)
        if op in ("preedit", "commit"):
            if not self.ti or not self.enabled:
                return print("输入法没开：", line.strip())
            n = len(rest.encode())
            self.ev(self.ti, 2, s(rest or None) + u(n, n)) if op == "preedit" else self.ev(self.ti, 3, s(rest))
            self.ev(self.ti, 5, u(self.commits))
        elif op == "key":
            for down in (1, 0):
                self.ev(self.keyboard, 3, u(self.next(), ms, int(rest), down))
        elif op == "click":
            x, y = (int(v) * 256 for v in rest.split())
            self.ev(self.pointer, 0, u(self.next(), self.main, x, y)), self.ev(self.pointer, 2, u(ms, x, y)), self.ev(self.pointer, 5)
            time.sleep(0.1)
            for down in (1, 0):
                self.ev(self.pointer, 3, u(self.next(), ms, 272, down)), self.ev(self.pointer, 5)
        elif op == "drag":  # 按下、挪开、放开
            x, y, x2, y2 = (int(v) * 256 for v in rest.split())
            self.ev(self.pointer, 0, u(self.next(), self.main, x, y)), self.ev(self.pointer, 2, u(ms, x, y)), self.ev(self.pointer, 5)
            time.sleep(0.1)
            self.ev(self.pointer, 3, u(self.next(), ms, 272, 1)), self.ev(self.pointer, 5)
            for k in range(1, 6):
                time.sleep(0.03)
                self.ev(self.pointer, 2, u(ms + k * 30, x + (x2 - x) * k // 5, y + (y2 - y) * k // 5)), self.ev(self.pointer, 5)
            self.ev(self.pointer, 3, u(self.next(), ms + 200, 272, 0)), self.ev(self.pointer, 5)
        elif op == "scale":  # 挪到另一块屏幕上
            if WHOLE:
                self.ev(self.output, 3, u(int(rest))), self.ev(self.output, 2)
            else:
                self.ev(self.fs, 0, u(round(float(rest) * 120)))
        elif op == "how":  # 画了多大、摆成多大
            _, _, w, h, _ = self.bufs[self.shown[self.main]]
            dw, dh = self.dest or (w / self.bs, h / self.bs)
            print(f"画了 {w}x{h}，摆成 {dw:g}x{dh:g}，{w / dw:.3f} 倍")
        elif op == "size":  # 桌面给窗口定大小
            w, h, *st = [int(v) for v in rest.split()]
            self.ev(self.top, 0, u(w, h, 4 * len(st), *st)), self.ev(self.xs, 0, u(self.next()))
        elif op == "shot":
            self.shot(rest)
        elif op == "sleep":
            time.sleep(float(rest))
        elif op in ("blur", "focus"):
            self.focus(op == "focus")
        elif op == "board":  # 别的程序复制了
            clip.update(text=rest, **{"from": None}, types=[])
        elif op == "board?":  # 别的程序来粘
            r, w = os.pipe()
            c, src = clip["from"] or (None, 0)
            c and c.ev(src, 0, s("text/plain;charset=utf-8"), w)
            os.close(w)
            print("粘出来：", os.read(r, 9999).decode() if c else clip["text"])
        elif op == "keys":  # keys 29+30：按着前面的按最后一个
            *mods, last = [int(k) for k in rest.split("+")]
            bits = sum({29: 4, 42: 1, 56: 8, 125: 64}[m] for m in mods)
            self.ev(self.keyboard, 4, u(self.next(), bits, 0, 0, 0))
            self.step(f"key {last}")
            self.ev(self.keyboard, 4, u(self.next(), 0, 0, 0, 0))
        elif op == "count":
            p, c = self.paints, self.commits
            time.sleep(float(rest))
            print(f"{rest} 秒里画了 {self.paints - p} 次，输入法收到 {self.commits - c} 次")

    def shot(self, name):
        fd, off, w, h, stride = self.bufs[self.shown[self.main]]
        with mmap.mmap(fd, off + h * stride, prot=mmap.PROT_READ) as m:
            rows = b"".join(b"\0" + bytes(v for x in range(0, w * 4, 4) for v in (r[x + 2], r[x + 1], r[x])) for r in (m[off + y * stride : off + (y + 1) * stride] for y in range(h)))
        chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
        with open(name, "wb") as f:
            f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


env = dict(os.environ, WAYLAND_DISPLAY="wayland-fake", XDG_SESSION_TYPE="wayland")
env.pop("DISPLAY", None)
app = subprocess.Popen(cmd, env=env)
clients = []


def accept():
    while True:
        c = Client(srv.accept()[0])
        clients.append(c)
        threading.Thread(target=c.run, daemon=True).start()


threading.Thread(target=accept, daemon=True).start()
for _ in range(100):
    main = next((c for c in clients if c.paints and c.keyboard), None)
    if main or app.poll() is not None:
        break
    time.sleep(0.1)
if main:
    print("窗口出来了")
    main.focus()
    time.sleep(0.5)
    for line in sys.stdin:
        if app.poll() is not None:
            print("程序退了", app.returncode)
            break
        main.step(line)
        time.sleep(0.1)
else:
    print("没等到窗口", app.poll())
app.terminate()
app.wait()
os.unlink(path)
