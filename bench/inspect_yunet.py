#!/usr/bin/env python3
"""Decode YuNet multi-head outputs to validate the Rust parser.

OpenCV's FaceDetectorYN model (facedet.onnx) has 12 outputs:
cls/obj/bbox/kps for strides 8, 16, 32.
"""

import sys

import numpy as np
import onnxruntime as ort
from PIL import Image

MODEL = "/tmp/face-bench/models/facedet.onnx"
SIZE = 640
MEAN = np.array([104.0, 117.0, 123.0], dtype=np.float32)


def letterbox(path: str):
    image = Image.open(path).convert("RGB")
    width, height = image.size
    scale = min(SIZE / width, SIZE / height)
    new_width = max(1, round(width * scale))
    new_height = max(1, round(height * scale))
    resized = image.resize((new_width, new_height))
    canvas = Image.new("RGB", (SIZE, SIZE), (0, 0, 0))
    pad_x = (SIZE - new_width) // 2
    pad_y = (SIZE - new_height) // 2
    canvas.paste(resized, (pad_x, pad_y))
    bgr = np.asarray(canvas)[:, :, ::-1].astype(np.float32) - MEAN
    tensor = np.transpose(bgr, (2, 0, 1))[None]
    return np.ascontiguousarray(tensor), scale, pad_x, pad_y


def decode(outputs: dict, scale: float, pad_x: int, pad_y: int, threshold: float):
    faces = []
    for stride in (8, 16, 32):
        cls = outputs[f"cls_{stride}"][0]
        obj = outputs[f"obj_{stride}"][0]
        bbox = outputs[f"bbox_{stride}"][0]
        kps = outputs[f"kps_{stride}"][0]
        cols = SIZE // stride
        for index in range(cls.shape[0]):
            score = float(np.sqrt(cls[index][0] * obj[index][0]))
            if score < threshold:
                continue
            row, col = divmod(index, cols)
            cx = (col + bbox[index][0]) * stride
            cy = (row + bbox[index][1]) * stride
            w = float(np.exp(bbox[index][2]) * stride)
            h = float(np.exp(bbox[index][3]) * stride)
            x = (cx - w / 2 - pad_x) / scale
            y = (cy - h / 2 - pad_y) / scale
            w = w / scale
            h = h / scale
            landmarks = []
            for point in range(5):
                lx = (col + kps[index][point * 2]) * stride
                ly = (row + kps[index][point * 2 + 1]) * stride
                landmarks.append(((lx - pad_x) / scale, (ly - pad_y) / scale))
            faces.append((score, (x, y, w, h), landmarks))
    faces.sort(key=lambda face: face[0], reverse=True)
    return faces


def main() -> int:
    session = ort.InferenceSession(MODEL, providers=["CPUExecutionProvider"])
    for path in sys.argv[1:]:
        tensor, scale, pad_x, pad_y = letterbox(path)
        outputs = session.run(None, {session.get_inputs()[0].name: tensor})
        named = {output.name: value for output, value in zip(session.get_outputs(), outputs)}
        faces = decode(named, scale, pad_x, pad_y, 0.5)
        print(f"{path}: scale={scale:.4f} pad=({pad_x},{pad_y}) faces={len(faces)}")
        for score, box, landmarks in faces[:3]:
            print(f"  score={score:.3f} box=({box[0]:.0f},{box[1]:.0f},{box[2]:.0f},{box[3]:.0f})")
            print("   landmarks=" + ", ".join(f"({x:.0f},{y:.0f})" for x, y in landmarks))
    return 0


if __name__ == "__main__":
    sys.exit(main())
