#!/bin/bash
# 在没有屏幕的机器上起一个真的 GNOME（Wayland，画面在内存里），在里面跑一条命令。
# 用法：dbus-run-session -- tools/gnome.sh <命令…>。要装 gnome-shell ibus-libpinyin at-spi2-core python3-gi gir1.2-atspi-2.0
set -u
export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=GNOME GTK_A11Y=atspi
LOG="${GNOME_LOG:-/tmp/gnome-shell.log}"
gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us'), ('ibus', 'libpinyin')]"
gsettings set org.gnome.desktop.interface toolkit-accessibility true
gsettings set org.gnome.desktop.interface enable-hot-corners false
gsettings set org.gnome.shell welcome-dialog-last-shown-version '999'
# 深浅色归谁答：正式的桌面装着这一份
mkdir -p ~/.config/xdg-desktop-portal && printf '[preferred]\ndefault=gnome;gtk;\n' > ~/.config/xdg-desktop-portal/gnome-portals.conf
# SCREEN2：再接一块；一块一个放大倍数，一倍多也行
[ -z "${SCREEN2:-}" ] || gsettings set org.gnome.mutter experimental-features "['scale-monitor-framebuffer', 'xwayland-native-scaling']"
gnome-shell --headless --unsafe-mode --virtual-monitor "${SCREEN:-1920x1080}" ${SCREEN2:+--virtual-monitor "$SCREEN2"} --wayland-display=edith-look > "$LOG" 2>&1 &
shell=$!
for _ in $(seq 60); do gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell --method org.gnome.Shell.Eval '1' 2> /dev/null | grep -q true && break; sleep 0.5; done
export WAYLAND_DISPLAY=edith-look XMODIFIERS=@im=ibus # 后面这个是走 X11 的程序找输入法用的，正式的桌面登录时会设
DISPLAY="$(grep -o 'public X11 display :[0-9]*' "$LOG" | grep -o ':[0-9]*' | head -1)"; export DISPLAY="${DISPLAY:-:0}"
XAUTHORITY="$(ls "$XDG_RUNTIME_DIR"/.mutter-Xwaylandauth.* 2> /dev/null | head -1)"; export XAUTHORITY
dbus-update-activation-environment --all > /dev/null 2>&1
gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus --method org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled '<true>' > /dev/null
# 等它摆好（开场的动画走完）：没摆好时点窗口收不到，托盘图标的扩展也不回话
ask() { gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell --method org.gnome.Shell.Eval "$1"; }
for _ in $(seq 40); do ask 'Main.layoutManager._startingUp' | grep -q false && break; sleep 0.5; done
echo "桌面还没摆好：$(ask 'Main.layoutManager._startingUp')"
ask 'Main.overview.hide(); 0' > /dev/null
"$@"; said=$?
kill $shell 2> /dev/null
echo "gnome-shell 说的："; grep -v "^$" "$LOG" | tail -40
exit $said
