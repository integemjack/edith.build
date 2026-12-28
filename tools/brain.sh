#!/bin/bash
# 下最新发布的 edith（大脑）的包，打安装包时带上（核对 SHA-256）。用法：tools/brain.sh <目录> [平台…]，没给平台就是客户端打的那几种
# 环境变量：WAIT=分钟  它正在打新版的话，最多等这么久（要 gh）：两边一起推的，装出来是一套
set -euo pipefail
DIR="${1:?用法：tools/brain.sh <目录> [平台…]}"; shift
[ $# -gt 0 ] || set -- macos-{arm64,x64} windows-{x64,x86,arm64} linux-{x64,arm64,x86,armv7,riscv64,loong64}
REPO=integemjack/edith
FROM="https://github.com/$REPO/releases"
SUM="$(command -v sha256sum || echo shasum -a 256)"

# 没成的再看几分钟：没分到机器的会自动重跑
bad=0
for ((left = ${WAIT:-0}; left > 0; left--)); do
  state="$(gh run list -R "$REPO" -b main -w build -L 1 --json status,conclusion -q '.[0] | "\(.status) \(.conclusion)"' || true)"
  case "$state" in
    "completed success") break ;;
    completed* | "") bad=$((bad + 1)); [ "$bad" -lt 5 ] || break ;;
    *) bad=0 ;;
  esac
  echo "edith 的打包：${state:-问不到}，等一分钟再看"
  sleep 60
done

fetch() {
  rm -f "$DIR"/edith-v*
  curl -fsSL --retry 3 "$FROM/latest/download/SHA256SUMS" -o "$DIR/SUMS" || return
  local key line file tag
  for key in "$@"; do
    line="$(grep -E "  edith-v[0-9.]+-$key\.(tar\.gz|zip)$" "$DIR/SUMS")" || { echo "最新的 edith 发布里没有 $key 的包" >&2; return 1; }
    file="${line##* }"; tag="${file#edith-}"
    curl -fsSL --retry 3 "$FROM/download/${tag%%-*}/$file" -o "$DIR/$file" || return
    (cd "$DIR" && $SUM -c - <<< "$line") || return
  done
}
mkdir -p "$DIR"
# 正好在换新版：刚看到的那一版转眼就删了，等一会儿从头再取
for n in 1 2 3 4 5 6; do
  if fetch "$@"; then rm "$DIR/SUMS"; exit; fi
  [ "$n" -eq 6 ] || sleep 20
done
echo "取不到 edith 的包" >&2; exit 1
