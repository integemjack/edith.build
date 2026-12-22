#!/usr/bin/env python3
"""画图标：三条并行的时间线拼成一个 E，亮着的点是正在干的那个。出 assets/icon.png（1024）、icon.icns、icon.ico，和菜单栏用的 tray.png（只有黑，系统自己换颜色）。"""
import os, subprocess, tempfile
from PIL import Image, ImageDraw, ImageFilter

S = 4  # 先画大四倍再缩，边缘才平
N = 1024 * S
here = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")


def box(d, x0, y0, x1, y1, r, fill):
    d.rounded_rectangle([x0 * S, y0 * S, x1 * S, y1 * S], r * S, fill=fill)


img = Image.new("RGBA", (N, N), (0, 0, 0, 0))
# 影子
shadow = Image.new("RGBA", (N, N), (0, 0, 0, 0))
box(ImageDraw.Draw(shadow), 100, 112, 924, 936, 185, (0, 0, 0, 90))
img.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(14 * S)))
d = ImageDraw.Draw(img)
box(d, 100, 100, 924, 924, 185, (0x1D, 0x20, 0x25, 255))

LINE, BLUE = (0xE9, 0xE6, 0xDF, 255), (0x5A, 0xA9, 0xFF, 255)
x, w = 298, 76
box(d, x, 286, x + w, 738, w / 2, LINE)  # 竖的：主智能体
box(d, x, 286, 726, 286 + w, w / 2, LINE)
box(d, x, 474, 610, 474 + w, w / 2, BLUE)  # 正在干的
box(d, x, 662, 726, 662 + w, w / 2, LINE)
box(d, x, 286, x + w, 738, w / 2, LINE)
cx, cy = 676, 474 + w / 2
glow = Image.new("RGBA", (N, N), (0, 0, 0, 0))
ImageDraw.Draw(glow).ellipse([(cx - 74) * S, (cy - 74) * S, (cx + 74) * S, (cy + 74) * S], fill=(0x5A, 0xA9, 0xFF, 110))
img.alpha_composite(glow.filter(ImageFilter.GaussianBlur(20 * S)))
ImageDraw.Draw(img).ellipse([(cx - 42) * S, (cy - 42) * S, (cx + 42) * S, (cy + 42) * S], fill=(0xBF, 0xDD, 0xFF, 255))

icon = img.resize((1024, 1024), Image.LANCZOS)
icon.save(os.path.join(here, "icon.png"))
# Windows、Linux 不留 macOS 那圈空
full = icon.crop((88, 88, 936, 936))
full.save(os.path.join(here, "icon.ico"), sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])
full.resize((256, 256), Image.LANCZOS).save(os.path.join(here, "icon-256.png"))
with tempfile.TemporaryDirectory(suffix=".iconset") as t:
    for n in (16, 32, 128, 256, 512):
        icon.resize((n, n), Image.LANCZOS).save(f"{t}/icon_{n}x{n}.png")
        icon.resize((n * 2, n * 2), Image.LANCZOS).save(f"{t}/icon_{n}x{n}@2x.png")
    subprocess.run(["iconutil", "-c", "icns", t, "-o", os.path.join(here, "icon.icns")], check=True)

# 菜单栏：18 点见方的两倍图；线粗一点，不要底
bar = Image.new("RGBA", (N, N), (0, 0, 0, 0))
d = ImageDraw.Draw(bar)
INK, w = (0, 0, 0, 255), 124
for x0, y0, x1, y1 in [(180, 120, 180 + w, 904), (180, 120, 844, 120 + w), (180, 450, 600, 450 + w), (180, 780, 844, 780 + w)]:
    box(d, x0, y0, x1, y1, w / 2, INK)
d.ellipse([(690) * S, 440 * S, (690 + 144) * S, (440 + 144) * S], fill=INK)
bar.resize((36, 36), Image.LANCZOS).save(os.path.join(here, "tray.png"))
