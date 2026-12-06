#!/usr/bin/env bash
# Download a YOLOv8n ONNX model for the ONNX smoke test and local benchmarks.
#
# The model is not committed (models/ is gitignored). YOLOv8n is COCO-trained;
# class 0 is "person".

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="${1:-$ROOT/models/yolov8n.onnx}"
URL="${STRAZH_MODEL_URL:-https://github.com/ultralytics/assets/releases/download/v8.4.0/yolov8n.onnx}"

mkdir -p "$(dirname "$DEST")"

if [[ -f "$DEST" ]]; then
  echo "model already exists: $DEST"
  exit 0
fi

echo "==> downloading $URL"
curl -fL --retry 3 -o "$DEST" "$URL"
ls -lh "$DEST"
