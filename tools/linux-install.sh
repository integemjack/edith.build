#!/bin/sh
# 装到自己的家目录（不用管理员），应用菜单里就有 EDITH；自动更新换的也是这里。去掉：install.sh --remove
set -e
to="${XDG_DATA_HOME:-$HOME/.local/share}/edith-desktop"
menu="${XDG_DATA_HOME:-$HOME/.local/share}/applications/edith-desktop.desktop"
if [ "$1" = --remove ]; then rm -rf "$to" "$menu"; echo "去掉了"; exit 0; fi
from="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$to" "$(dirname "$menu")"
for f in edith-desktop edith edith.version icon.png install.sh; do cp "$from/$f" "$to/.new" && mv -f "$to/.new" "$to/$f"; done
cat > "$menu" <<DESKTOP
[Desktop Entry]
Type=Application
Name=EDITH
Exec="$to/edith-desktop"
Icon=$to/icon.png
Categories=Development;
StartupWMClass=edith-desktop
DESKTOP
echo "装好了：$to"
