#!/usr/bin/env bash
# Download public models used by Strazh. Models are NOT committed to git.
#
# Usage:
#   scripts/download-models.sh detector   # OpenVINO SSD (XML+BIN) for object detection
#   scripts/download-models.sh yolo       # YOLOv8n ONNX (tract/ORT detector)
#   scripts/download-models.sh face       # YuNet detector + FaceNet embedding
#   scripts/download-models.sh lpr        # YOLOv9 plate detector + PaddleOCR
#   scripts/download-models.sh all        # everything above
#
# Destination defaults to ./models (override with STRAZH_MODELS_DIR).

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="${STRAZH_MODELS_DIR:-$ROOT/models}"
mkdir -p "$DEST"

fetch() {
  local url="$1" file="$2"
  if [[ -f "$DEST/$file" ]]; then
    echo "==> already exists: $DEST/$file"
    return
  fi
  echo "==> downloading $file"
  curl -fL --retry 3 -o "$DEST/$file.part" "$url"
  mv "$DEST/$file.part" "$DEST/$file"
  ls -lh "$DEST/$file"
}

detector() {
  local base="https://storage.openvinotoolkit.org/repositories/open_model_zoo/2023.0/models_bin/1/ssd-mobilenet-v2/FP32"
  fetch "$base/ssd-mobilenet-v2.xml" ssdlite_mobilenet_v2.xml
  fetch "$base/ssd-mobilenet-v2.bin" ssdlite_mobilenet_v2.bin
}

yolo() {
  fetch "https://github.com/ultralytics/assets/releases/download/v8.4.0/yolov8n.onnx" yolov8n.onnx
}

face() {
  fetch "https://github.com/opencv/opencv_zoo/raw/main/models/face_detection_yunet/face_detection_yunet_2023mar.onnx" facedet.onnx
  fetch "https://huggingface.co/astaileyyoung/facenet-onnx/resolve/main/facenet.onnx" facenet.onnx
}

lpr() {
  local dir="$DEST/lpr"
  mkdir -p "$dir"
  local old="$DEST"
  DEST="$dir"
  fetch "https://github.com/hawkeye217/yolov9-license-plates/raw/refs/heads/master/models/yolov9-256-license-plates.onnx" yolov9-256-license-plates.onnx
  fetch "https://github.com/hawkeye217/paddleocr-onnx/raw/refs/heads/master/models/v5/detection_v5-small.onnx" detection_v5-small.onnx
  fetch "https://github.com/hawkeye217/paddleocr-onnx/raw/refs/heads/master/models/v4/recognition_v4.onnx" recognition_v4.onnx
  fetch "https://github.com/hawkeye217/paddleocr-onnx/raw/refs/heads/master/models/v4/ppocr_keys_v1.txt" ppocr_keys_v1.txt
  DEST="$old"
}

case "${1:-all}" in
  detector) detector ;;
  yolo) yolo ;;
  face) face ;;
  lpr) lpr ;;
  all) detector; yolo; face; lpr ;;
  *) echo "usage: $0 {detector|yolo|face|lpr|all}" >&2; exit 2 ;;
esac

echo "==> models in $DEST"
ls -lh "$DEST"
