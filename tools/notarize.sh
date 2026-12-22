#!/bin/bash
# 公证一个 .app 并把票据钉上。要 NOTARY_KEY_ID、NOTARY_ISSUER_ID、NOTARY_KEY_P8（App Store Connect API 密钥）
set -euo pipefail
APP="$1"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
(umask 077; printf '%s\n' "$NOTARY_KEY_P8" > "$WORK/key.p8")
KEY=(--key "$WORK/key.p8" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID")
ditto -c -k --keepParent "$APP" "$WORK/app.zip"
OUT="$(xcrun notarytool submit "$WORK/app.zip" "${KEY[@]}" --wait --timeout 45m --output-format json | grep '^{' | tail -1)" || true
echo "$OUT"
if [ "$(plutil -extract status raw -o - - <<< "$OUT" 2>/dev/null)" != Accepted ]; then
  ID="$(plutil -extract id raw -o - - <<< "$OUT" 2>/dev/null || true)"
  [ -z "$ID" ] || xcrun notarytool log "$ID" "${KEY[@]}" || true
  echo "公证没过" >&2; exit 1
fi
xcrun stapler staple "$APP"
