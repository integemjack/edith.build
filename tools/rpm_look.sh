#!/bin/sh
# 在别的用 .rpm 的发行版里（容器，没有桌面）装 v0.0.1、换成 v0.0.2、卸掉：docker run --rm -v "$PWD/dist:/d" -v "$PWD/tools:/t" 镜像 sh /t/rpm_look.sh
set -eu
. /etc/os-release
begun="$(cut -d. -f1 /proc/uptime)"
put() {
  if command -v zypper > /dev/null; then zypper --non-interactive --gpg-auto-import-keys install --no-recommends --allow-unsigned-rpm "$1"; else dnf install -y --setopt=install_weak_deps=False "$1"; fi > /tmp/said 2>&1 || { tail -40 /tmp/said; echo "$PRETTY_NAME：装不上"; exit 1; }
}
put /d/EDITH-v0.0.1-linux-x64.rpm; echo "$PRETTY_NAME：装上了，用了 $(cut -d. -f1 /proc/uptime | { read -r now; echo $((now - begun)); }) 秒"; one="$(edith-desktop --version)"
rpm -U --nosignature /d/EDITH-v0.0.2-linux-x64.rpm # 和自动更新用的一样（src/update.rs）
two="$(edith-desktop --version)"
for so in libX11.so.6 libxcb.so.1 libxkbcommon.so.0 libwayland-client.so.0 libEGL.so.1 libvulkan.so.1; do ldconfig -p | grep -qF "$so" || echo "$PRETTY_NAME：没带上 $so"; done
own="$(ls -ld /opt/edith-desktop/edith | cut -d' ' -f1,3,4)"
if command -v zypper > /dev/null; then zypper --non-interactive remove edith-desktop; else dnf remove -y edith-desktop; fi > /tmp/said 2>&1
echo "$PRETTY_NAME：$one → $two，$own，卸了以后：$(ls /opt/edith-desktop 2> /dev/null || echo 没了) $(command -v edith-desktop || true)"
[ "$one $two" = "v0.0.1 v0.0.2" ] && [ ! -e /opt/edith-desktop ]
