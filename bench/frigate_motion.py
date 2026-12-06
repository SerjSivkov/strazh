#!/usr/bin/env python3
"""Benchmark Frigate's ImprovedMotionDetector on a video clip.

Run inside the Frigate container (it has cv2 and the frigate package):

    python3 /tmp/motion-bench/frigate_motion.py /tmp/motion-bench/moving.mp4

Frames are converted to YUV420p (the format Frigate's camera process
passes to the detector), and only `detect()` time is measured.
"""

import sys
import time

import cv2
import numpy as np
from frigate.config.config import RuntimeMotionConfig
from frigate.motion.improved_motion import ImprovedMotionDetector


def percentile(values: list[float], fraction: float) -> float:
    ordered = sorted(values)
    index = min(len(ordered) - 1, int(len(ordered) * fraction))
    return ordered[index]


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__)
        return 1

    path = sys.argv[1]
    frame_height = int(sys.argv[2]) if len(sys.argv) > 2 else 180
    capture = cv2.VideoCapture(path)
    ok, frame = capture.read()
    if not ok:
        print(f"cannot read {path}")
        return 1

    height, width = frame.shape[:2]
    config = RuntimeMotionConfig(
        threshold=25,
        contour_area=20,
        frame_height=frame_height,
        frame_alpha=0.05,
        improve_contrast=False,
        lightning_threshold=0.8,
        rasterized_mask=np.zeros((height, width), dtype=bool),
    )
    detector = ImprovedMotionDetector((height, width, 3), config, fps=5)

    timings: list[float] = []
    boxes_total = 0
    frames = 0

    while ok:
        yuv = cv2.cvtColor(frame, cv2.COLOR_BGR2YUV_I420)
        started = time.perf_counter()
        boxes = detector.detect(yuv)
        timings.append((time.perf_counter() - started) * 1000.0)
        boxes_total += len(boxes)
        frames += 1
        ok, frame = capture.read()

    print(
        f"clip:      {path} ({width}x{height}, {frames} frames, "
        f"motion_height={frame_height})"
    )
    print(
        "motion:    avg {:.2f} ms  p50 {:.2f}  p95 {:.2f}  max {:.2f}".format(
            sum(timings) / len(timings),
            percentile(timings, 0.50),
            percentile(timings, 0.95),
            max(timings),
        )
    )
    print(f"boxes:     {boxes_total}")
    print(f"calibrating: {detector.calibrating}")

    return 0


if __name__ == "__main__":
    sys.exit(main())
