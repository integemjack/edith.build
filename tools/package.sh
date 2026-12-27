#!/bin/bash
# 打包（macOS、Linux；Windows 用 package.ps1）。用法：tools/package.sh <标签，如 v0.1.5> [目标平台三元组]
# 出 dist/EDITH-<标签>-<平台>，里面带一份 edith（大脑），头一次打开不用联网装：
#   macOS  .dmg（双击里面的程序就开，它自己问要不要移到「应用程序」）、.zip（自动更新用的）
#   Linux  .deb（要 dpkg-deb）、.rpm（要 rpmbuild）、.tar.gz（别的发行版解开跑 install.sh，装在家目录里；自动更新也用它）
# 环境变量：
#   CODE_SIGN_IDENTITY   macOS 的签名身份（Developer ID Application: …）；没有就临时签名，只能自己用
#   GLIBC                Linux 上用 zig 编、最低要的 glibc（如 2.28）；没有就照本机的编
#   EDITH_BRAIN=<程序> EDITH_BRAIN_TAG=<标签>   带这一份 edith；没给就下最新发布的（核对 SHA-256）
set -euo pipefail
cd "$(dirname "$0")/.."
TAG="${1:?用法：tools/package.sh <标签> [目标平台]}"
[[ "$TAG" =~ ^v[0-9]+(\.[0-9]+)*$ ]] || { echo "标签要像 v0.1.5" >&2; exit 1; }
TARGET="${2:-$(rustc -vV | sed -n 's/^host: //p')}"
case "$TARGET" in
  aarch64-apple-darwin) KEY=macos-arm64 ;;
  x86_64-apple-darwin) KEY=macos-x64 ;;
  x86_64-unknown-linux-gnu) KEY=linux-x64 ;;
  aarch64-unknown-linux-gnu) KEY=linux-arm64 ;;
  i686-unknown-linux-gnu) KEY=linux-x86 ;;
  armv7-unknown-linux-gnueabihf) KEY=linux-armv7 ;;
  riscv64gc-unknown-linux-gnu) KEY=linux-riscv64 ;;
  loongarch64-unknown-linux-gnu) KEY=linux-loong64 ;;
  *) echo "不会打 ${TARGET} 的包" >&2; exit 1 ;;
esac
NAME="EDITH-${TAG}-${KEY}"
WORK="dist/work-${KEY}"
rm -rf "$WORK" && mkdir -p "$WORK"

BUILD=build; [ -z "${GLIBC:-}" ] || BUILD=zigbuild
EDITH_DESKTOP_TAG="$TAG" cargo $BUILD --locked --release --target "$TARGET${GLIBC:+.$GLIBC}"
PROGRAM="target/${TARGET}/release/edith-desktop"
# 是不是这一版：给这种机器编的跑一下（自动更新换上之前也这么看），别的看里面写没写着
HOST="$(rustc -vV | sed -n 's/^host: //p')"
if [ "$TARGET" = "$HOST" ]; then
  [ "$("$PROGRAM" --version)" = "$TAG" ] || { echo "编出来的跑不起来，或者不是 $TAG" >&2; exit 1; }
else
  grep -aqF "$TAG" "$PROGRAM" || { echo "编出来的不是 $TAG" >&2; exit 1; }
fi

# macOS 26 起，用旧 SDK 编的程序窗口按钮、圆角还是老样子
if [[ "$KEY" == macos-* ]]; then
  SDK="$(vtool -show-build "$PROGRAM" | awk '$1 == "sdk" { print $2 }')"
  [ "${SDK%%.*}" -ge 26 ] || { echo "是用 macOS ${SDK} 的 SDK 编的，要 26 以上：换新一点的 Xcode" >&2; exit 1; }
fi

# 要带的大脑
if [ -n "${EDITH_BRAIN:-}" ]; then
  BRAIN="$EDITH_BRAIN"; BRAIN_TAG="${EDITH_BRAIN_TAG:?给了 EDITH_BRAIN 也要给 EDITH_BRAIN_TAG}"
else
  FROM=https://github.com/integemjack/edith/releases
  fetch() {
    curl -fsSL --retry 3 "$FROM/latest/download/SHA256SUMS" -o "$WORK/SUMS" &&
      LINE="$(grep -E "  edith-v[0-9.]+-${KEY}\.tar\.gz$" "$WORK/SUMS")" &&
      FILE="${LINE##* }" && BRAIN_TAG="${FILE#edith-}" && BRAIN_TAG="${BRAIN_TAG%-"${KEY}".tar.gz}" &&
      curl -fsSL --retry 3 "$FROM/download/${BRAIN_TAG}/${FILE}" -o "$WORK/$FILE" &&
      (cd "$WORK" && echo "$LINE" | shasum -a 256 -c -)
  }
  # edith 正好在换新版：刚看到的那一版转眼就删了，等一会儿从头再取
  for n in 1 2 3 4 5 6; do
    if fetch; then break; fi
    [ "$n" -lt 6 ] || { echo "取不到 edith 的包" >&2; exit 1; }
    sleep 20
  done
  tar -xzf "$WORK/$FILE" -C "$WORK"
  BRAIN="$WORK/${FILE%.tar.gz}/edith"
fi
echo "带上 edith ${BRAIN_TAG}"

if [[ "$KEY" == linux-* ]]; then
  D="$WORK/$NAME"; mkdir "$D"
  cp "$PROGRAM" "$BRAIN" "$D/"; cp assets/icon-256.png "$D/icon.png"; cp tools/linux-install.sh "$D/install.sh"
  echo "$BRAIN_TAG" > "$D/edith.version"
  chmod +x "$D/edith-desktop" "$D/edith" "$D/install.sh"
  tar -C "$WORK" -czf "dist/$NAME.tar.gz" "$NAME"
  tools/linux-packages.sh "$D" "$TAG" "$KEY" "dist/$NAME"
  rm -rf "$WORK"; ls -la "dist/$NAME".*; exit 0
fi

APP="$WORK/EDITH.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$PROGRAM" "$BRAIN" "$APP/Contents/MacOS/"
chmod +x "$APP/Contents/MacOS/"*
echo "$BRAIN_TAG" > "$APP/Contents/Resources/edith.version"
cp assets/icon.icns "$APP/Contents/Resources/"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>EDITH</string>
  <key>CFBundleDisplayName</key><string>EDITH</string>
  <key>CFBundleIdentifier</key><string>com.integem.edith.desktop</string>
  <key>CFBundleExecutable</key><string>edith-desktop</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${TAG#v}</string>
  <key>CFBundleVersion</key><string>${TAG#v}</string>
  <key>CFBundleDevelopmentRegion</key><string>zh_CN</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSDesktopFolderUsageDescription</key><string>EDITH 要读写你打开的目录。</string>
  <key>NSDocumentsFolderUsageDescription</key><string>EDITH 要读写你打开的目录。</string>
  <key>NSDownloadsFolderUsageDescription</key><string>EDITH 要读写你打开的目录。</string>
  <key>NSRemovableVolumesUsageDescription</key><string>EDITH 要读写你打开的目录。</string>
  <key>NSMicrophoneUsageDescription</key><string>说话变成字、和助手说话时用麦克风。</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>说的话变成字：写进输入框，或者跟助手说话。</string>
  <key>NSAppleEventsUsageDescription</key><string>会话里跑的命令要操作别的程序。</string>
  <key>NSNetworkVolumesUsageDescription</key><string>EDITH 要读写你打开的目录。</string>
</dict></plist>
PLIST
ID="${CODE_SIGN_IDENTITY:--}"
SIGN=(codesign --force --sign "$ID")
[ "$ID" = - ] || SIGN+=(--options runtime --timestamp)
"${SIGN[@]}" --identifier com.integem.edith "$APP/Contents/MacOS/edith"
# 加固的程序要点明才能用麦克风、让会话里的 osascript 操作别的程序（系统照样会问）
cat > "$WORK/entitlements.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>com.apple.security.device.audio-input</key><true/>
  <key>com.apple.security.automation.apple-events</key><true/>
</dict></plist>
PLIST
"${SIGN[@]}" --entitlements "$WORK/entitlements.plist" "$APP"
codesign --verify --strict --deep "$APP"
if [ -n "${NOTARIZE:-}" ]; then "$NOTARIZE" "$APP"; fi # 公证要在压包之前：票据钉在 .app 上
rm -f "dist/$NAME.zip" "dist/$NAME.dmg"
ditto -c -k --keepParent "$APP" "dist/$NAME.zip"
tools/dmg.sh "$APP" "dist/$NAME.dmg"
[ "$ID" = - ] || codesign --force --sign "$ID" --timestamp "dist/$NAME.dmg"
if [ -n "${NOTARIZE:-}" ]; then
  "$NOTARIZE" "dist/$NAME.dmg"
  # 系统的门禁认不认：别人下载了打开时问的就是这两句
  spctl --assess --type execute -vv "$APP"
  spctl --assess --type open --context context:primary-signature -vv "dist/$NAME.dmg"
fi
rm -rf "$WORK"
ls -la "dist/$NAME".*
