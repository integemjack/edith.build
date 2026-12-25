#!/usr/bin/env python3
"""出各处的图标：Friday 的波浪环，用 icon3d.swift 真的建模打光渲染出来（两三分钟，要 Mac），垫一块平的纯色底。
出 assets/icon.png（1024）、icon.icns、icon.ico、icon-256.png、.dmg 的底图 dmg.png，和菜单栏用的 tray.png（只有黑，系统自己换颜色）。
渲染好的留在 assets/icon-3d.png，只改尺寸时不重画；要重画删掉它。"""
import math, os, subprocess, tempfile
from PIL import Image, ImageDraw, ImageFilter, ImageFont

here = os.path.dirname(os.path.abspath(__file__))
assets = os.path.join(here, "..", "assets")
at = lambda name: os.path.join(assets, name)

if not os.path.exists(at("icon-3d.png")):
    with tempfile.TemporaryDirectory() as t:
        subprocess.run(["swiftc", "-O", os.path.join(here, "icon3d.swift"), "-o", f"{t}/icon3d"], check=True)
        subprocess.run([f"{t}/icon3d", at("icon-3d.png"), "1024", "1500"], check=True)
BACK = (0x17, 0x16, 0x2B, 255)
ring = Image.open(at("icon-3d.png")).convert("RGBA")
ring = ring.crop(ring.getbbox())
k = 1024 * 0.73 / max(ring.size)
ring = ring.resize((round(ring.width * k), round(ring.height * k)), Image.LANCZOS)
back = Image.new("RGBA", (4096, 4096), (0, 0, 0, 0))  # 先画大四倍再缩，边缘才平
ImageDraw.Draw(back).rounded_rectangle([0, 0, 4095, 4095], 920, fill=BACK)
full = back.resize((1024, 1024), Image.LANCZOS)
full.alpha_composite(ring, ((1024 - ring.width) // 2, (1024 - ring.height) // 2))


def fit(img, n):
    small = img.resize((n, n), Image.LANCZOS)
    return small.filter(ImageFilter.UnsharpMask(0.6, 60, 0)) if n <= 64 else small  # 缩得很小时边会糊


# macOS 的图标四周留一圈空、带影子
icon = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
shadow = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
shadow.paste((0, 0, 0, 110), (100, 112), fit(full, 824).getchannel("A").point(lambda a: a * 110 // 255))
icon.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(14)))
icon.alpha_composite(fit(full, 824), (100, 100))
icon.save(at("icon.png"))
with tempfile.TemporaryDirectory(suffix=".iconset") as t:
    for n in (16, 32, 128, 256, 512):
        fit(icon, n).save(f"{t}/icon_{n}x{n}.png")
        fit(icon, n * 2).save(f"{t}/icon_{n}x{n}@2x.png")
    subprocess.run(["iconutil", "-c", "icns", t, "-o", at("icon.icns")], check=True)
# Windows、Linux 占满
sizes = (16, 24, 32, 48, 64, 128, 256)
fit(full, 256).save(at("icon.ico"), sizes=[(n, n) for n in sizes], append_images=[fit(full, n) for n in sizes[:-1]])
fit(full, 256).save(at("icon-256.png"))
# .dmg 打开后的底图（540×380 的两倍，同 Friday 的）：中间一块垫着程序的图标，下面写「双击运行」
dmg = Image.new("RGB", (1080, 760))
d = ImageDraw.Draw(dmg, "RGBA")
for y in range(760):
    d.line([(0, y), (1080, y)], fill=tuple(round(a + (b - a) * y / 759) for a, b in zip((250, 251, 253), (233, 238, 246))))
d.rounded_rectangle([370, 130, 709, 469], 78, fill=(255, 255, 255, 150))
font = lambda size, bold: ImageFont.truetype("/System/Library/Fonts/Hiragino Sans GB.ttc", size, index=2 if bold else 0)
words, x = "双击运行", 540 - (4 * 54 + 3 * 16) / 2
for c in words:
    d.text((x, 528), c, font=font(54, True), fill=(90, 95, 107))
    x += 54 + 16
d.text((540, 606), "双击上方图标即可打开 EDITH", font=font(30, False), fill=(160, 165, 176), anchor="ma")
dmg.save(at("dmg.png"), dpi=(144, 144), optimize=True)

# 菜单栏：18 点见方的两倍图，同一个波浪环的影子
S = 1152
bar = Image.new("RGBA", (S, S), (0, 0, 0, 0))
d = ImageDraw.Draw(bar)
wave = lambda t: 0.78 * math.cos(7 * (t - 1.48)) + 0.22 * math.cos(3 * t + 0.6)  # 同 icon3d.swift
edge = [(math.cos(t) * r + S / 2, S / 2 - math.sin(t) * r) for t in (i * math.tau / 720 for i in range(720)) for r in [S * (0.445 + 0.045 * wave(t))]]
d.polygon(edge, fill=(0, 0, 0, 255))
d.ellipse([S * 0.27, S * 0.27, S * 0.73, S * 0.73], fill=(0, 0, 0, 0))
bar.resize((36, 36), Image.LANCZOS).save(at("tray.png"))
