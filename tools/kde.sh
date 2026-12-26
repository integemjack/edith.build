#!/bin/bash
# 在没有屏幕的机器上起一个真的 KDE Plasma 6（Wayland，画面在内存里），在里面跑一条命令。
# 用法：dbus-run-session -- tools/kde.sh <命令…>。要装的见 kde-box.sh
set -u
export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=KDE DESKTOP_SESSION=plasma KDE_FULL_SESSION=true KDE_SESSION_VERSION=6 XDG_MENU_PREFIX=plasma-
export NODEVICE_SELECT=1 # vgem 不插在 PCI 上，Mesa 挑显卡的那一层见了会崩
LOG="${KDE_LOG:-/tmp/kwin.log}"
ime="$(grep -ls 'X-KDE-Wayland-VirtualKeyboard=true' /usr/share/applications/*fcitx* | head -1)"
kwriteconfig6 --file kwinrc --group Wayland --key InputMethod "$ime"
kwriteconfig6 --file kscreenlockerrc --group Daemon --key Autolock false
kwriteconfig6 --file kdeglobals --group KDE --key AnimationDurationFactor 0
mkdir -p ~/.config/fcitx5
printf '[Groups/0]\nName=Default\nDefault Layout=us\nDefaultIM=pinyin\n\n[Groups/0/Items/0]\nName=keyboard-us\nLayout=\n\n[Groups/0/Items/1]\nName=pinyin\nLayout=\n\n[GroupOrder]\n0=Default\n' > ~/.config/fcitx5/profile
# 桌面自己登录时先把这些告诉 D-Bus：输入法一起来就要 portal，晚了 portal 找不到窗口在哪
export WAYLAND_DISPLAY=edith-look
dbus-update-activation-environment --all > /dev/null 2>&1
# 走 X11 的程序该连哪：KWin 起好 Xwayland 以后告诉它带起来的程序
printf '#!/bin/sh\nprintf "%%s\\n" "export DISPLAY=$DISPLAY XAUTHORITY=$XAUTHORITY" > /tmp/kwin.env\n' > /tmp/say-env && chmod +x /tmp/say-env
env -u WAYLAND_DISPLAY KWIN_WAYLAND_NO_PERMISSION_CHECKS=1 KWIN_SCREENSHOT_NO_PERMISSION_CHECKS=1 kwin_wayland --virtual --output-count "${SCREENS:-1}" --xwayland --width "${WIDE:-1920}" --height "${HIGH:-1080}" --socket edith-look /tmp/say-env > "$LOG" 2>&1 &
shell=$!
for _ in $(seq 60); do gdbus call --session --dest org.kde.KWin --object-path /KWin --method org.kde.KWin.supportInformation > /tmp/kwin.txt 2> /dev/null && break; sleep 0.5; done
for _ in $(seq 20); do [ -s /tmp/kwin.env ] && break; sleep 0.5; done
[ -s /tmp/kwin.env ] || { cat "$LOG"; exit 1; }
. /tmp/kwin.env; export XMODIFIERS=@im=fcitx # 走 X11 的程序找输入法用的，正式的桌面登录时会设
dbus-update-activation-environment --all > /dev/null 2>&1
gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus --method org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled '<true>' > /dev/null
kbuildsycoca6 > /dev/null 2>&1
kded6 > /tmp/kded.log 2>&1 &
QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 plasmashell > /tmp/plasmashell.log 2>&1 &
for _ in $(seq 60); do gdbus call --session --dest org.kde.plasmashell --object-path /PlasmaShell --method org.freedesktop.DBus.Peer.Ping > /dev/null 2>&1 && break; sleep 0.5; done
sleep 5
echo "X11：$DISPLAY；输入法：$ime $(fcitx5-remote -n 2>&1)；$(plasmashell --version) $(grep -i '^compositing type\|^opengl renderer' /tmp/kwin.txt)"
"$@"; said=$?
kill $shell 2> /dev/null
for f in "$LOG" /tmp/plasmashell.log; do echo "$f 说的："; grep -v '^$' "$f" | tail -${LINES_OF:-25}; done
exit $said
