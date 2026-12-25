#!/bin/bash
# 打 .dmg：tools/dmg.sh <EDITH.app> <出到哪>。里面只有程序：双击就打开，它自己问要不要移到「应用程序」（src/setup/mac.rs）。
# 位置、底图要请访达来摆（会打开一下窗口）；它不答应就打个没摆过的，一样能用。
set -uo pipefail
APP="$1"; OUT="$2"; VOL=EDITH; HERE="$(cd "$(dirname "$0")" && pwd)"
FROM="$(dirname "$OUT")/dmg-$$"; RW="$FROM.dmg"
place() {
  hdiutil create -quiet -volname "$VOL" -srcfolder "$FROM" -format UDRW "$RW" || return 1
  AT="$(hdiutil attach "$RW" -noautoopen | sed -n 's/.*\(\/Volumes\/.*\)/\1/p')" || return 1
  [ -d "$AT" ] || return 1
  sleep 2
  osascript <<OSA || return 1
with timeout of 60 seconds
  tell application "Finder" to tell disk "$(basename "$AT")"
    open
    set w to container window
    set current view of w to icon view
    set toolbar visible of w to false
    set statusbar visible of w to false
    set bounds of w to {200, 120, 740, 500}
    set o to icon view options of w
    set arrangement of o to not arranged
    set icon size of o to 128
    set text size of o to 13
    set background picture of o to file ".background:dmg.png"
    set position of item "EDITH.app" of w to {270, 150}
    update without registering applications
    delay 2
    close
  end tell
end timeout
OSA
  sync
  for i in 1 2 3 4 5 6; do hdiutil detach -quiet "$AT" && break; sleep 2; [ "$i" -lt 6 ] || hdiutil detach -quiet -force "$AT"; done
  for _ in 1 2 3; do hdiutil convert -quiet "$RW" -format UDZO -o "$OUT" && return 0; sleep 5; done
  return 1
}
rm -rf "$OUT" "$FROM"
mkdir -p "$FROM/.background" && cp "$HERE/../assets/dmg.png" "$FROM/.background/" && ditto "$APP" "$FROM/EDITH.app" || exit 1
if [ -n "${CI:-}" ] && ! place; then
  echo "::warning::访达没摆好，打个没摆过的"
  [ -z "${AT:-}" ] || hdiutil detach -quiet -force "$AT"
fi
[ -f "$OUT" ] || hdiutil create -quiet -volname "$VOL" -srcfolder "$FROM" -format UDZO "$OUT"
rm -rf "$FROM" "$RW"
[ -f "$OUT" ]
