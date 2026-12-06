#!/usr/bin/env bash
# Локальный бенчмарк strazh: синтетика + файл + (опционально) реальный поток.
#
# Использование:
#   ./bench/run.sh                     # синтетика + файл
#   ./bench/run.sh 'https://…/index.m3u8'  # + реальный поток, 30 с
#
# Для честного сравнения с Frigate запускайте на том же хосте и с теми же
# detect-параметрами (1280x720, 5 fps).

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

BIN="$ROOT/target/release/strazh-bench"
VIDEO="${TMPDIR:-/tmp}/strazh-test.mp4"
STREAM="${1:-}"

if [[ ! -x "$BIN" ]]; then
  echo "==> building release"
  cargo build --release --bin strazh-bench
fi

if [[ ! -f "$VIDEO" ]]; then
  echo "==> generating $VIDEO"
  ffmpeg -hide_banner -loglevel error -y \
    -f lavfi -i "color=c=gray:s=1280x720:r=25:d=20" \
    -vf "drawbox=x='mod(t*120\,1200)':y=300:w=120:h=120:color=white:t=fill" \
    -c:v libx264 -preset ultrafast -pix_fmt yuv420p "$VIDEO"
fi

echo
echo "==> self-test (motion only, no FFmpeg)"
"$BIN" --self-test

echo
echo "==> throughput on local file (10 s)"
"$BIN" --input "$VIDEO" --duration 10 --fps 5 --width 1280 --height 720

if [[ -n "$STREAM" ]]; then
  echo
  echo "==> real stream, 30 s: $STREAM"
  "$BIN" --input "$STREAM" --duration 30 --fps 5 --width 1280 --height 720
fi

cat <<'EOF'

==> Frigate baseline (на хосте с Frigate)

  curl -s http://127.0.0.1:5000/api/stats | jq '.processes'
  pidstat -p $(pgrep -f 'frigate|ffmpeg' | paste -sd, -) 1 30

==> Изолированный декод одной камеры

  /usr/bin/time -v ffmpeg -hide_banner -loglevel error \
    -i 'https://…/index.m3u8' -t 60 -an \
    -vf fps=5,scale=1280:720 -f null -

  /usr/bin/time -v ffmpeg -hide_banner -loglevel error \
    -skip_frame nokey -i 'https://…/index.m3u8' -t 60 -an \
    -vf fps=5,scale=1280:720 -f null -

Сравнивайте User time / System time и Maximum resident set size.
EOF
