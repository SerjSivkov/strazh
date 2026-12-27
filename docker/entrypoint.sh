#!/bin/sh
# Container entrypoint: translate STRAZH_* environment variables into CLI
# flags. Extra arguments (docker run ... -- --camera cam-1) are appended last.
set -eu

CONFIG="${STRAZH_CONFIG:-/config/config.yml}"
CACHE_DIR="${STRAZH_CACHE_DIR:-/media/frigate/strazh/cache}"
RECORDINGS_DIR="${STRAZH_RECORDINGS_DIR:-/media/frigate/recordings}"
DB_PATH="${STRAZH_DB_PATH:-/media/frigate/strazh/strazh.db}"
SNAPSHOT_DIR="${STRAZH_SNAPSHOT_DIR:-/media/frigate/strazh/snapshots}"
PREVIEW_DIR="${STRAZH_PREVIEW_DIR:-$CACHE_DIR/preview}"
VOD_DIR="${STRAZH_VOD_DIR:-$CACHE_DIR/vod}"
FACES_DIR="${STRAZH_FACES_DIR:-/media/frigate/strazh/faces}"
BIRDSEYE_DIR="${STRAZH_BIRDSEYE_DIR:-}"
API_ADDR="${STRAZH_API_ADDR:-127.0.0.1:5000}"
RETAIN_DAYS="${STRAZH_RETAIN_DAYS:-3}"
RECORD="${STRAZH_RECORD:-1}"
RECORD_CAMERAS="${STRAZH_RECORD_CAMERAS:-}"

# M17.3: YAML config is optional once imported into SQLite (`strazh config import`).
# If present, pass it for backwards compatibility; otherwise the runner loads
# the canonical config from $DB_PATH.
mkdir -p "$CACHE_DIR" "$PREVIEW_DIR" "$VOD_DIR" "$SNAPSHOT_DIR"

export STRAZH_TELEGRAM_TOKEN="${STRAZH_TELEGRAM_TOKEN:-}"

# Keep user-provided arguments (e.g. --duration 120) and append our flags.
USER_ARGS="$*"
set -- run
if [ -f "$CONFIG" ]; then
    set -- "$@" --config "$CONFIG"
fi
set -- "$@" \
    --ffmpeg "${STRAZH_FFMPEG:-ffmpeg}" \
    --api-addr "$API_ADDR" \
    --stats-interval "${STRAZH_STATS_INTERVAL:-10}" \
    --stall-timeout "${STRAZH_STALL_TIMEOUT:-20}"
# shellcheck disable=SC2086
set -- "$@" $USER_ARGS

if [ -n "${STRAZH_LIVE_URL:-}" ]; then
    set -- "$@" --live-url "$STRAZH_LIVE_URL"
fi

if [ "$RECORD" = "1" ]; then
    mkdir -p "$RECORDINGS_DIR" "$(dirname "$DB_PATH")"
    set -- "$@" \
        --record-dir "$CACHE_DIR" \
        --recordings-dir "$RECORDINGS_DIR" \
        --db-path "$DB_PATH" \
        --retain-days "$RETAIN_DAYS"
    # Optional comma-separated camera list; empty = all cameras.
    if [ -n "$RECORD_CAMERAS" ]; then
        old_ifs=$IFS
        IFS=','
        for camera in $RECORD_CAMERAS; do
            [ -n "$camera" ] && set -- "$@" --record-camera "$camera"
        done
        IFS=$old_ifs
    fi
fi

set -- "$@" \
    --snapshot-dir "$SNAPSHOT_DIR" \
    --preview-dir "$PREVIEW_DIR" \
    --vod-dir "$VOD_DIR"

if [ -n "$BIRDSEYE_DIR" ]; then
    mkdir -p "$BIRDSEYE_DIR"
    set -- "$@" --birdseye-dir "$BIRDSEYE_DIR"
fi

if [ -n "${STRAZH_CAMERAS:-}" ]; then
    old_ifs=$IFS
    IFS=','
    for camera in $STRAZH_CAMERAS; do
        if [ -n "$camera" ]; then
            set -- "$@" --camera "$camera"
        fi
    done
    IFS=$old_ifs
fi

case "${STRAZH_DETECTOR:-none}" in
    openvino)
        model="${STRAZH_MODEL:-/models/ssdlite_mobilenet_v2.xml}"
        model_bin="${STRAZH_MODEL_BIN:-/models/ssdlite_mobilenet_v2.bin}"
        if [ ! -f "$model" ] || [ ! -f "$model_bin" ]; then
            echo "strazh: OpenVINO model not found: $model / $model_bin" >&2
            exit 1
        fi
        set -- "$@" \
            --detector openvino \
            --model "$model" \
            --model-bin "$model_bin" \
            --openvino-device "${STRAZH_OPENVINO_DEVICE:-CPU}" \
            --confidence "${STRAZH_CONFIDENCE:-0.4}" \
            --max-regions "${STRAZH_MAX_REGIONS:-2}"
        ;;
    ort)
        model="${STRAZH_MODEL:-/models/yolov8n.onnx}"
        set -- "$@" \
            --detector ort \
            --model "$model" \
            --onnx-lib "${STRAZH_ONNX_LIB:-/opt/onnxruntime/libonnxruntime.so}" \
            --confidence "${STRAZH_CONFIDENCE:-0.25}" \
            --max-regions "${STRAZH_MAX_REGIONS:-2}"
        ;;
    onnx)
        set -- "$@" \
            --detector onnx \
            --model "${STRAZH_MODEL:-/models/yolov8n.onnx}" \
            --confidence "${STRAZH_CONFIDENCE:-0.25}" \
            --max-regions "${STRAZH_MAX_REGIONS:-2}"
        ;;
    none | "") ;;
    *)
        echo "strazh: unknown STRAZH_DETECTOR=${STRAZH_DETECTOR}" >&2
        exit 1
        ;;
esac

if [ "${STRAZH_FACES:-0}" = "1" ]; then
    face_model="${STRAZH_FACE_MODEL:-/models/facedet.onnx}"
    face_embedding="${STRAZH_FACE_EMBEDDING:-/models/facenet.onnx}"
    mkdir -p "$FACES_DIR"
    set -- "$@" \
        --faces-dir "$FACES_DIR" \
        --face-model "$face_model" \
        --face-embedding "$face_embedding" \
        --face-embedding-kind "${STRAZH_FACE_EMBEDDING_KIND:-facenet}" \
        --face-lib "${STRAZH_FACE_LIB:-/opt/onnxruntime/libonnxruntime.so}"
fi

exec strazh "$@"
