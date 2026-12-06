#!/usr/bin/env python3
"""Measure OpenCV FaceDetectorYN (the detector Frigate uses) on test images.

Run inside the Frigate container. Uses the same facedet.onnx and the same
640×640 letterbox as strazh-face.
"""

import sys
import time

import cv2
import numpy as np

MODEL = "/tmp/face-bench/models/facedet.onnx"
SIZE = 640
RUNS = 20


def letterbox(path: str):
    image = cv2.imread(path)
    height, width = image.shape[:2]
    scale = min(SIZE / width, SIZE / height)
    new_width = max(1, round(width * scale))
    new_height = max(1, round(height * scale))
    resized = cv2.resize(image, (new_width, new_height))
    canvas = np.zeros((SIZE, SIZE, 3), np.uint8)
    pad_x = (SIZE - new_width) // 2
    pad_y = (SIZE - new_height) // 2
    canvas[pad_y : pad_y + new_height, pad_x : pad_x + new_width] = resized
    return canvas


def main() -> int:
    detector = cv2.FaceDetectorYN.create(MODEL, "", (SIZE, SIZE), 0.7, 0.3, 5000)
    detector.setInputSize((SIZE, SIZE))

    for path in sys.argv[1:]:
        canvas = letterbox(path)
        _, faces = detector.detect(canvas)

        start = time.perf_counter()
        for _ in range(RUNS):
            _, faces = detector.detect(canvas)
        milliseconds = (time.perf_counter() - start) / RUNS * 1000.0

        count = 0 if faces is None else len(faces)
        print(f"{path}: faces={count} avg={milliseconds:.2f} ms")
        if faces is not None:
            for face in faces[:3]:
                print(
                    "  score={:.3f} box=({:.0f},{:.0f},{:.0f},{:.0f})".format(
                        face[-1], face[0], face[1], face[2], face[3]
                    )
                )

    return 0


if __name__ == "__main__":
    sys.exit(main())
