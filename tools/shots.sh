#!/bin/zsh
# 一次开几个窗口截图（先起好假模型、造好 data/）。用法：tools/shots.sh 名字 参数… [-- 名字 参数…]…
cd "${0:h}/.." && export EDITH_NO_CLIPBOARD=1
base=(--edith "$PWD/../edith/target/release/edith" --home "$PWD/data/edith-home" --config data/config)
pids=()
while (( $# )); do
  name=$1; shift; args=()
  while (( $# )) && [[ $1 != -- ]]; do args+=("$1"); shift; done
  (( $# )) && shift
  target/release/edith-desktop data/work $base $args --shot out/$name.png > out/$name.log 2>&1 && sips -Z 1300 out/$name.png --out out/s_$name.png > /dev/null &
  pids+=($!)
  sleep 0.3
done
wait $pids
