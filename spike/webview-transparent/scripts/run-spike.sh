#!/usr/bin/env bash
# 跑完整 spike 矩阵：编译 → 拷到 Windows 本地盘 → 逐个 case 跑 → 打印报告。
# 为什么拷到 Windows 本地盘：从 \\wsl.localhost\... 直接跑 exe 时，
# WebView2/工作目录容易踩 UNC 路径的坑；拷到 %LOCALAPPDATA%\Temp 最稳。
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WT="${RECOUP_SPIKE_DIR:-/mnt/c/Users/$USER/AppData/Local/Temp/recoup-spike}"
OUT_WIN="${RECOUP_SPIKE_WIN_OUT:-C:\Users\%USERNAME%\AppData\Local\Temp\recoup-spike\out}"
CASES="${CASES:-baseonly veil veil_ct disc disc_nolayered opaque opaque_ct layer_lwa ring_region anim anim_nolayered secondary}"

cd "$HERE"
cargo xwin build --target x86_64-pc-windows-msvc --offline
mkdir -p "$WT/out"
cp "target/x86_64-pc-windows-msvc/debug/recoup-spike-webview.exe" "$WT/"
rm -f "$WT"/out/report-*.json "$WT"/out/*.bmp

cd "$WT"
for c in $CASES; do
  printf '  run %-16s ... ' "$c"
  if timeout 120 ./recoup-spike-webview.exe --case "$c" --out "$OUT_WIN" >/dev/null 2>&1; then
    echo ok
  else
    echo "exit=$?"
  fi
  sleep 0.4
done

python3 "$HERE/scripts/analyze.py" "$WT/out"
