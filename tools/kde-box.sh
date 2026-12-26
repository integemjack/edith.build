#!/bin/bash
# 在一个干净的 Fedora 容器里装上 KDE Plasma，用普通用户跑 tools/kde.sh <命令…>。
# 用法：docker run --privileged -v "$PWD:/w" -w /w fedora:latest tools/kde-box.sh <命令…>（kwin 要 SYS_NICE，缺省的容器不给）
set -eu
for n in 1 2 3; do # 镜像有时一下子连不上
  dnf install -y -q --setopt=install_weak_deps=False plasma-desktop plasma-workspace plasma-workspace-wayland kwin-wayland xorg-x11-server-Xwayland xdg-desktop-portal-kde libkscreen kwrite dolphin breeze-icon-theme \
  fcitx5 fcitx5-chinese-addons fcitx5-gtk fcitx5-qt google-noto-sans-cjk-fonts google-noto-sans-fonts at-spi2-core python3-gobject gobject-introspection python3-pillow dbus-daemon dbus-tools \
  mesa-dri-drivers mesa-libEGL mesa-libGL libglvnd-gles mesa-vulkan-drivers libX11-xcb libxkbcommon-x11 libXcursor libXi libXrandr git-core curl tar gzip unzip procps-ng util-linux sudo gdb polkit wl-clipboard desktop-file-utils ${MORE:-} > /tmp/dnf.log 2>&1 && break
  [ $n = 3 ] && { tail -40 /tmp/dnf.log; exit 1; }
  sleep 20
done
. /etc/os-release; echo "$PRETTY_NAME；$(rpm -q kwin plasma-workspace fcitx5 mesa-vulkan-drivers | tr '\n' ' ')"
useradd -u "$(stat -c %u .)" me 2> /dev/null || useradd me
echo 'me ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/me
chmod 666 /dev/dri/* 2> /dev/null || true # 外面 modprobe vgem 给的：没有显卡接口 KWin 只会最简单的画法，一截图就崩
mkdir -p /run/dbus && dbus-daemon --system --fork
install -d -m 700 -o me /run/user/me
exec runuser -u me -- env HOME=/home/me USER=me XDG_RUNTIME_DIR=/run/user/me LANG="${LANG:-C.UTF-8}" PYTHONUTF8=1 STEPS="${STEPS:-}" SCREENS="${SCREENS:-1}" WIDE="${WIDE:-1920}" HIGH="${HIGH:-1080}" GH_TOKEN="${GH_TOKEN:-}" ${EDITH_DESKTOP_RELEASES:+"EDITH_DESKTOP_RELEASES=$EDITH_DESKTOP_RELEASES"} dbus-run-session -- tools/kde.sh "$@"
