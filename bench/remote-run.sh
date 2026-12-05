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
SNAPSHOT_DIR="${SNAPSHOT_DIR:-}"
FFMPEG="${NVR_FFMPEG:-/usr/lib/ffmpeg/8.0/bin/ffmpeg}"
DETECTOR="${DETECTOR:-none}"
CONFIDENCE="${CONFIDENCE:-0.25}"
MAX_REGIONS="${MAX_REGIONS:-2}"
ONNX_LIB="${ONNX_LIB:-/usr/local/lib/python3.11/dist-packages/sherpa_onnx/lib/libonnxruntime.so}"
OPENVINO_MODEL="${OPENVINO_MODEL:-/openvino-model/ssdlite_mobilenet_v2.xml}"
OPENVINO_BIN="${OPENVINO_BIN:-/openvino-model/ssdlite_mobilenet_v2.bin}"
OPENVINO_LIBS="${OPENVINO_LIBS:-/usr/local/lib/python3.11/dist-packages/openvino/libs}"
FEATURES="${FEATURES:-}"
SSH_OPTS=(-i "$KEY" -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new)

DET_ARGS=()
DOCKER_ENV=()
if [[ "$DETECTOR" == "onnx" || "$DETECTOR" == "ort" ]]; then
  if [[ ! -f "$ROOT/models/yolov8n.onnx" ]]; then
    echo "missing $ROOT/models/yolov8n.onnx — run ./scripts/download-model.sh" >&2
    exit 1
  fi
fi

if [[ "$DETECTOR" == "onnx" ]]; then
  DET_ARGS+=(--detector onnx --model /tmp/yolov8n.onnx
    --confidence "$CONFIDENCE" --max-regions "$MAX_REGIONS")
elif [[ "$DETECTOR" == "ort" ]]; then
  FEATURES="${FEATURES:-ort-dynamic}"
  DET_ARGS+=(--detector ort --model /tmp/yolov8n.onnx --onnx-lib "$ONNX_LIB"
    --confidence "$CONFIDENCE" --max-regions "$MAX_REGIONS")
elif [[ "$DETECTOR" == "openvino" ]]; then
  FEATURES="${FEATURES:-openvino}"
  DOCKER_ENV+=(-e "LD_LIBRARY_PATH=/tmp/ovlibs:$OPENVINO_LIBS")
  DET_ARGS+=(--detector openvino --model "$OPENVINO_MODEL"
    --model-bin "$OPENVINO_BIN" --openvino-device CPU
    --confidence "$CONFIDENCE" --max-regions "$MAX_REGIONS")
fi

BUILD_FEATURES=""
if [[ -n "$FEATURES" ]]; then
  BUILD_FEATURES="--features $FEATURES"
fi

SNAP_ARGS=()
if [[ -n "$SNAPSHOT_DIR" ]]; then
  SNAP_ARGS+=(--snapshot-dir "$SNAPSHOT_DIR")
fi

echo "==> syncing source to $HOST:/tmp/nvr-core"
rsync -a --delete \
  --exclude target \
  --exclude target-linux \
  --exclude .git \
  "$ROOT/" "$HOST:/tmp/nvr-core/"

echo "==> building nvr-core on server (nice -n 19, 2 jobs, features='$FEATURES')"
ssh "${SSH_OPTS[@]}" "$HOST" \
  "cd /tmp/nvr-core && CARGO_BUILD_JOBS=2 nice -n 19 cargo build --release --bin nvr-core $BUILD_FEATURES"

echo "==> running ${CAMERAS[*]} for ${DURATION}s inside frigate container (detector=$DETECTOR)"
if [[ "$DETECTOR" == "openvino" ]]; then
  # openvino-finder looks for unversioned libopenvino_c.so; the container ships
  # only versioned files. Create a small symlink dir for the loader.
  ssh "${SSH_OPTS[@]}" "$HOST" \
    "docker exec frigate sh -c 'mkdir -p /tmp/ovlibs; \
      for f in $OPENVINO_LIBS/libopenvino_c.so.*; do ln -sf \"\$f\" /tmp/ovlibs/libopenvino_c.so; done; \
      for f in $OPENVINO_LIBS/libopenvino.so.*; do ln -sf \"\$f\" /tmp/ovlibs/libopenvino.so; done'"
fi
ssh "${SSH_OPTS[@]}" "$HOST" \
  "docker cp /tmp/nvr-core/target/release/nvr-core frigate:/tmp/nvr-core && \
   if [ -f /tmp/nvr-core/models/yolov8n.onnx ]; then docker cp /tmp/nvr-core/models/yolov8n.onnx frigate:/tmp/yolov8n.onnx; fi && \
   docker exec ${DOCKER_ENV[*]} frigate /tmp/nvr-core run \
     --config /config/config.yml \
     --ffmpeg $FFMPEG \
     ${CAM_ARGS[*]} \
     --duration $DURATION \
     --record-dir '$RECORD_DIR' \
     --stats-interval 5 \
     ${SNAP_ARGS[*]} \
     ${DET_ARGS[*]}"

echo "==> segments"
ssh "${SSH_OPTS[@]}" "$HOST" \
  "docker exec frigate sh -c 'ls -lh $RECORD_DIR 2>/dev/null | tail -5 || true'"

if [[ -n "$SNAPSHOT_DIR" ]]; then
  echo "==> snapshots"
  ssh "${SSH_OPTS[@]}" "$HOST" \
    "docker exec frigate sh -c 'ls -lh $SNAPSHOT_DIR 2>/dev/null | tail -10 || true'"
fi
