#!/bin/bash
# 打包（macOS、Linux；Windows 用 package.ps1）。用法：tools/package.sh <标签，如 v0.1.5> [目标平台三元组]
# 出 dist/EDITH-<标签>-<平台>：macOS 是 .zip（自动更新用）和 .dmg，Linux 是 .tar.gz。包里带一份 edith（大脑），头一次打开不用联网装。
# 环境变量：
#   CODE_SIGN_IDENTITY   macOS 的签名身份（Developer ID Application: …）；没有就临时签名，只能自己用
#   EDITH_BRAIN=<程序> EDITH_BRAIN_TAG=<标签>   带这一份 edith；没给就下最新发布的（核对 SHA-256）
set -euo pipefail
cd "$(dirname "$0")/.."
TAG="${1:?用法：tools/package.sh <标签> [目标平台]}"
[[ "$TAG" =~ ^v[0-9]+(\.[0-9]+)*$ ]] || { echo "标签要像 v0.1.5" >&2; exit 1; }
TARGET="${2:-$(rustc -vV | sed -n 's/^host: //p')}"
case "$TARGET" in
  aarch64-apple-darwin) KEY=macos-arm64 ;;
  x86_64-apple-darwin) KEY=macos-x64 ;;
  aarch64-unknown-linux-gnu) KEY=linux-arm64 ;;
  x86_64-unknown-linux-gnu) KEY=linux-x64 ;;
  *) echo "不会打 ${TARGET} 的包" >&2; exit 1 ;;
esac
NAME="EDITH-${TAG}-${KEY}"
WORK="dist/work-${KEY}"
rm -rf "$WORK" && mkdir -p "$WORK"

EDITH_DESKTOP_TAG="$TAG" cargo build --locked --release --target "$TARGET"
PROGRAM="target/${TARGET}/release/edith-desktop"

# 要带的大脑
if [ -n "${EDITH_BRAIN:-}" ]; then
  BRAIN="$EDITH_BRAIN"; BRAIN_TAG="${EDITH_BRAIN_TAG:?给了 EDITH_BRAIN 也要给 EDITH_BRAIN_TAG}"
else
  FROM=https://github.com/integemjack/edith/releases
  curl -fsSL --retry 3 "$FROM/latest/download/SHA256SUMS" -o "$WORK/SUMS"
  LINE="$(grep -E "  edith-v[0-9.]+-${KEY}\.tar\.gz$" "$WORK/SUMS")"
  FILE="${LINE##* }"; BRAIN_TAG="${FILE#edith-}"; BRAIN_TAG="${BRAIN_TAG%-"${KEY}".tar.gz}"
  curl -fsSL --retry 3 "$FROM/download/${BRAIN_TAG}/${FILE}" -o "$WORK/$FILE"
  (cd "$WORK" && echo "$LINE" | shasum -a 256 -c -)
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
  rm -rf "$WORK"; ls -la "dist/$NAME.tar.gz"; exit 0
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
  <key>NSMicrophoneUsageDescription</key><string>和助手说话时用麦克风。</string>
  <key>NSNetworkVolumesUsageDescription</key><string>EDITH 要读写你打开的目录。</string>
</dict></plist>
PLIST
ID="${CODE_SIGN_IDENTITY:--}"
SIGN=(codesign --force --sign "$ID")
[ "$ID" = - ] || SIGN+=(--options runtime --timestamp)
"${SIGN[@]}" --identifier com.integem.edith "$APP/Contents/MacOS/edith"
# 加固的程序要点明才能用麦克风
cat > "$WORK/entitlements.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.device.audio-input</key><true/></dict></plist>
PLIST
"${SIGN[@]}" --entitlements "$WORK/entitlements.plist" "$APP"
codesign --verify --strict --deep "$APP"
if [ -n "${NOTARIZE:-}" ]; then "$NOTARIZE" "$APP"; fi # 公证要在压包之前：票据钉在 .app 上
rm -f "dist/$NAME.zip" "dist/$NAME.dmg"
ditto -c -k --keepParent "$APP" "dist/$NAME.zip"
mkdir "$WORK/dmg" && mv "$APP" "$WORK/dmg/" && ln -s /Applications "$WORK/dmg/Applications"
hdiutil create -quiet -volname EDITH -srcfolder "$WORK/dmg" -format UDZO "dist/$NAME.dmg"
[ "$ID" = - ] || codesign --force --sign "$ID" --timestamp "dist/$NAME.dmg"
rm -rf "$WORK"
ls -la "dist/$NAME".*
