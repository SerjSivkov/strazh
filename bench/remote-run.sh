#!/usr/bin/env bash
# Сборка nvr-core на сервере и запуск одной камеры внутри контейнера Frigate.
#
# Использование:
#   ./bench/remote-run.sh gcom_00000080
#   DURATION=60 RECORD_DIR=/tmp/nvr-cache ./bench/remote-run.sh gcom_00000080
#
# Сборка идёт на сервере (`nice -n 19`, 2 job), запуск — в контейнере
# frigate, где есть ffmpeg 8.1 и смонтирован /config. Все проверки нагрузки —
# на хосте с Frigate, как просил заказчик.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HOST="${NVR_HOST:-root@95.167.243.47}"
KEY="${NVR_KEY:-$HOME/.ssh/nvr_vps}"
CAMERAS=("$@")
if [[ ${#CAMERAS[@]} -eq 0 ]]; then
  CAMERAS=(gcom_00000080)
fi
CAM_ARGS=()
for camera in "${CAMERAS[@]}"; do
  CAM_ARGS+=(--camera "$camera")
done
DURATION="${DURATION:-30}"
RECORD_DIR="${RECORD_DIR:-/tmp/nvr-cache}"
FFMPEG="${NVR_FFMPEG:-/usr/lib/ffmpeg/8.0/bin/ffmpeg}"
SSH_OPTS=(-i "$KEY" -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new)

echo "==> syncing source to $HOST:/tmp/nvr-core"
rsync -a --delete \
  --exclude target \
  --exclude target-linux \
  --exclude .git \
  "$ROOT/" "$HOST:/tmp/nvr-core/"

echo "==> building nvr-core on server (nice -n 19, 2 jobs)"
ssh "${SSH_OPTS[@]}" "$HOST" \
  "cd /tmp/nvr-core && CARGO_BUILD_JOBS=2 nice -n 19 cargo build --release --bin nvr-core"

echo "==> running ${CAMERAS[*]} for ${DURATION}s inside frigate container"
ssh "${SSH_OPTS[@]}" "$HOST" \
  "docker cp /tmp/nvr-core/target/release/nvr-core frigate:/tmp/nvr-core && \
   docker exec frigate /tmp/nvr-core run \
     --config /config/config.yml \
     --ffmpeg $FFMPEG \
     ${CAM_ARGS[*]} \
     --duration $DURATION \
     --record-dir '$RECORD_DIR' \
     --stats-interval 5"

echo "==> segments"
ssh "${SSH_OPTS[@]}" "$HOST" \
  "docker exec frigate sh -c 'ls -lh $RECORD_DIR 2>/dev/null | tail -5 || true'"
