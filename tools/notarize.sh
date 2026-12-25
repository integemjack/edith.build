#!/bin/bash
# 公证一个 .app 或 .dmg 并把票据钉上。要 NOTARY_KEY_ID、NOTARY_ISSUER_ID、NOTARY_KEY_P8（App Store Connect API 密钥）
set -euo pipefail
WHAT="$1"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
(umask 077; printf '%s\n' "$NOTARY_KEY_P8" > "$WORK/key.p8")
KEY=(--key "$WORK/key.p8" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID")
SEND="$WHAT"
[ ! -d "$WHAT" ] || { SEND="$WORK/app.zip"; ditto -c -k --keepParent "$WHAT" "$SEND"; }
OUT="$(xcrun notarytool submit "$SEND" "${KEY[@]}" --wait --timeout 45m --output-format json | grep '^{' | tail -1)" || true
echo "$OUT"
if [ "$(plutil -extract status raw -o - - <<< "$OUT" 2>/dev/null)" != Accepted ]; then
  ID="$(plutil -extract id raw -o - - <<< "$OUT" 2>/dev/null || true)"
  [ -z "$ID" ] || xcrun notarytool log "$ID" "${KEY[@]}" || true
  echo "公证没过" >&2; exit 1
fi
xcrun stapler staple "$WHAT"
