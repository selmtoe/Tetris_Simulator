#!/usr/bin/env bash
# 1本ずつ: 360p を RAM ディスクへ取得 → 学習データ作成（GPU）→ 動画を削除
cd "$(dirname "$0")"
ROOT="/c/Users/hirom/Documents/tetris ai"
Y="$ROOT/tools/video-recovery-runtime/tools/yt-dlp/yt-dlp.exe"
D=$(cygpath -w "$ROOT/tools/video-recovery-runtime/tools/deno/deno.exe")
OUT="$ROOT/scratch/pixel-data"
mkdir -p R:/est/dl "$OUT"
for id in "$@"; do
  if [ -f "$OUT/$id.npz" ]; then echo "skip $id"; continue; fi
  B=$(ls -d "$ROOT/tools/video-recovery-runtime/data/batches/"*"[$id]"* 2>/dev/null | head -1)
  if [ -z "$B" ]; then echo "no batch for $id"; continue; fi
  echo "== $id $(date +%T) download"
  "$Y" --cookies "C:/Users/hirom/secrets/youtube-cookies.txt" --js-runtimes "deno:$D" \
       -f "bv*[height<=360][vcodec^=avc1]" -o "R:/est/dl/$id.%(ext)s" --no-part -q "https://www.youtube.com/watch?v=$id" || { echo "download failed $id"; sleep 60; continue; }
  V=$(ls R:/est/dl/$id.* | head -1)
  echo "== $id $(date +%T) build"
  py -3.11 build_pixel_data.py "$V" "$(cygpath -w "$B")" "$(cygpath -w "$OUT/$id.npz")" 0.3 2>&1 | tail -3
  rm -f R:/est/dl/$id.*
done
echo "== done $(date +%T)"
