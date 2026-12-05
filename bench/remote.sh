#!/usr/bin/env bash
# Сборка nvr-bench под Linux x86_64 и запуск на сервере с Frigate.
#
# Использование:
#   ./bench/remote.sh                                  # full decode, 30 s
#   MODE=keyframe ./bench/remote.sh                    # -skip_frame nokey
#   STREAM='https://…/index.m3u8' DURATION=60 ./bench/remote.sh
#   JSON=1 ./bench/remote.sh                           # JSON-вывод
#   BUILD=server ./bench/remote.sh                     # собрать на сервере
#
# По умолчанию: если локальный Docker доступен — кросс-сборка в
# rust:1.96-bookworm; иначе — сборка на сервере (`nice -n 19`, 2 job).
# Запуск всегда на сервере, как просил заказчик: все проверки нагрузки на
# хосте с Frigate.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HOST="${NVR_HOST:-root@95.167.243.47}"
KEY="${NVR_KEY:-$HOME/.ssh/nvr_vps}"
STREAM="${1:-https://smart.10g-com.ru/hls/00000034/index.m3u8}"
DURATION="${DURATION:-30}"
FPS="${FPS:-5}"
WIDTH="${WIDTH:-1280}"
HEIGHT="${HEIGHT:-720}"
MODE="${MODE:-full}"
FFMPEG="${NVR_FFMPEG:-/usr/lib/ffmpeg/8.0/bin/ffmpeg}"
SSH_OPTS=(-i "$KEY" -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new)

EXTRA=()
if [[ "$MODE" == "keyframe" ]]; then
  EXTRA+=(--input-arg=-skip_frame --input-arg=nokey)
fi
if [[ "${JSON:-0}" == "1" ]]; then
  EXTRA+=(--json)
fi

BUILD="${BUILD:-auto}"
if [[ "$BUILD" == "auto" ]]; then
  if docker info >/dev/null 2>&1; then
    BUILD=local
  else
    BUILD=server
  fi
fi

if [[ "$BUILD" == "local" ]]; then
  echo "==> building linux/amd64 (Docker)"
  docker run --rm \
    -v "$ROOT":/src \
    -w /src \
    -e CARGO_TARGET_DIR=/src/target-linux \
    rust:1.96-bookworm \
    cargo build --release --bin nvr-bench

  BIN="$ROOT/target-linux/release/nvr-bench"
  if [[ ! -x "$BIN" ]]; then
    echo "build failed: $BIN not found" >&2
    exit 1
  fi

  echo "==> copying to $HOST:/tmp/nvr-bench"
  scp -q "${SSH_OPTS[@]}" "$BIN" "$HOST:/tmp/nvr-bench"
  REMOTE_BIN=/tmp/nvr-bench
else
  echo "==> building on server with cargo (nice -n 19, 2 jobs)"
  rsync -a --delete \
    --exclude target \
    --exclude target-linux \
    --exclude .git \
    "$ROOT/" "$HOST:/tmp/nvr-core/"

  ssh "${SSH_OPTS[@]}" "$HOST" \
    "cd /tmp/nvr-core && CARGO_BUILD_JOBS=2 nice -n 19 cargo build --release --bin nvr-bench"

  REMOTE_BIN=/tmp/nvr-core/target/release/nvr-bench
fi

REMOTE="docker cp $REMOTE_BIN frigate:/tmp/nvr-bench && \
docker exec frigate /tmp/nvr-bench \
  --ffmpeg $FFMPEG \
  --input '$STREAM' \
  --duration $DURATION \
  --fps $FPS \
  --width $WIDTH \
  --height $HEIGHT \
  ${EXTRA[*]}"

echo "==> running on server (mode=$MODE, ${DURATION}s, build=$BUILD)"
ssh "${SSH_OPTS[@]}" "$HOST" "$REMOTE"
