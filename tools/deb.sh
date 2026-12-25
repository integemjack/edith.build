#!/bin/bash
# 把装好的目录打成 .deb：tools/deb.sh <目录> <标签> <平台，如 linux-x64> <出到哪>。装在 /opt/edith-desktop，
# 应用菜单里有，命令是 edith-desktop。更新由程序自己下新的 .deb、请系统问密码（src/update.rs）。
set -euo pipefail
FROM="$1"; VERSION="${2#v}"; KEY="$3"; OUT="$4"
command -v dpkg-deb > /dev/null || { echo "没有 dpkg-deb，不打 .deb" >&2; [ -z "${CI:-}" ]; exit; }
case "$KEY" in
  linux-x64) ARCH=amd64 ;; linux-arm64) ARCH=arm64 ;; linux-x86) ARCH=i386 ;;
  linux-armv7) ARCH=armhf ;; linux-riscv64) ARCH=riscv64 ;; linux-loong64) ARCH=loong64 ;;
  *) echo "不会打 $KEY 的 .deb" >&2; exit 1 ;;
esac
LIBC=2.28; [ "$KEY" != linux-loong64 ] || LIBC=2.36
D="$(mktemp -d)"; trap 'rm -rf "$D"' EXIT; chmod 755 "$D"
mkdir -p "$D/DEBIAN" "$D/opt/edith-desktop" "$D/usr/bin" "$D/usr/share/applications" "$D/usr/share/icons/hicolor/256x256/apps" "$D/usr/share/doc/edith-desktop"
install -m 755 "$FROM/edith-desktop" "$FROM/edith" "$D/opt/edith-desktop/"
install -m 644 "$FROM/edith.version" "$D/opt/edith-desktop/"
install -m 644 "$FROM/icon.png" "$D/usr/share/icons/hicolor/256x256/apps/edith-desktop.png"
ln -s /opt/edith-desktop/edith-desktop "$D/usr/bin/edith-desktop"
cat > "$D/usr/share/applications/edith-desktop.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=EDITH
Exec=/opt/edith-desktop/edith-desktop
Icon=edith-desktop
Categories=Development;
StartupWMClass=edith-desktop
DESKTOP
printf 'EDITH 桌面端 https://github.com/integemjack/edith.build\nMIT 或 Apache-2.0，随你选。\n' > "$D/usr/share/doc/edith-desktop/copyright"
chmod 644 "$D/usr/share/applications/edith-desktop.desktop" "$D/usr/share/doc/edith-desktop/copyright"
# 系统库是跑起来才找的（X11、Wayland 有哪个用哪个），程序里看不出来，照着写
cat > "$D/DEBIAN/control" <<CONTROL
Package: edith-desktop
Version: $VERSION
Architecture: $ARCH
Maintainer: integemjack <integemjack@users.noreply.github.com>
Installed-Size: $(du -sk "$D/opt" | cut -f1)
Depends: libc6 (>= $LIBC), libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-egl1, libegl1, libvulkan1, curl, xdg-utils
Recommends: mesa-vulkan-drivers, fonts-noto-cjk | fonts-wqy-microhei | fonts-droid-fallback, pkexec | policykit-1, xdg-desktop-portal, openssh-client, pulseaudio-utils
Section: devel
Priority: optional
Homepage: https://github.com/integemjack/edith.build
Description: EDITH desktop client
 The desktop app for the EDITH agent. Comes with EDITH itself.
CONTROL
rm -f "$OUT"
dpkg-deb --root-owner-group -Zxz --build "$D" "$OUT" # 老一点的 dpkg 不认 zstd
