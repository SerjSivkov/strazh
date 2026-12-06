#!/usr/bin/env python3
"""Benchmark Frigate's FaceNet TFLite model on aligned face crops.

Run inside the Frigate container (it has `tflite_runtime` and Pillow):

    python3 /tmp/face-bench/tflite_face.py /tmp/face-bench/aligned/lena.png ...

Prints embedding size, average inference time over 20 runs, and pairwise
L2 distances between normalized embeddings (same metric as strazh-face).
"""

import sys
import time

import numpy as np
from PIL import Image
from tflite_runtime.interpreter import Interpreter

MODEL = "/tmp/face-bench/models/facenet.tflite"
SIZE = 160
RUNS = 20


def preprocess(path: str) -> np.ndarray:
    image = Image.open(path).convert("RGB").resize((SIZE, SIZE))
    pixels = np.asarray(image).astype(np.float32) / 127.5 - 1.0
    return np.expand_dims(pixels, 0)


def main() -> int:
    paths = sys.argv[1:]
    if not paths:
        print(__doc__)
        return 1

    interpreter = Interpreter(model_path=MODEL, num_threads=2)
    interpreter.allocate_tensors()
    input_index = interpreter.get_input_details()[0]["index"]
    output_index = interpreter.get_output_details()[0]["index"]

    embeddings: dict[str, np.ndarray] = {}

    for path in paths:
        batch = preprocess(path)
        interpreter.set_tensor(input_index, batch)
        interpreter.invoke()

        start = time.perf_counter()
        for _ in range(RUNS):
            interpreter.set_tensor(input_index, batch)
            interpreter.invoke()
        milliseconds = (time.perf_counter() - start) / RUNS * 1000.0

        embedding = interpreter.get_tensor(output_index).reshape(-1).astype(np.float32)
        embedding /= np.linalg.norm(embedding) + 1e-9
        embeddings[path] = embedding

        print(f"{path}: dim={embedding.shape[0]} avg={milliseconds:.2f} ms")

    names = list(embeddings)
    for left in range(len(names)):
        for right in range(left + 1, len(names)):
            distance = float(
                np.linalg.norm(embeddings[names[left]] - embeddings[names[right]])
            )
            print(f"distance {names[left]} vs {names[right]} = {distance:.4f}")

    return 0


if __name__ == "__main__":
    sys.exit(main())
