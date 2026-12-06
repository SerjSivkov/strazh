# ADR-0010: OpenVINO SSD 300 как быстрый CPU-бэкенд

- Status: accepted
- Date: 2026-12-05
- Deciders: Sergey Sivkov

## Context

`ort` с YOLOv8n 640×640 дал **0.49 fps** на сервере (6 vCPU, Intel
Broadwell, load ~27) — детекции работают, но 5 fps не достигаются.
Нужна лёгкая модель, оптимизированная под Intel CPU.

В контейнере Frigate уже есть:

- OpenVINO runtime: `libopenvino_c.so.2541` (2025.4) в
  `/usr/local/lib/python3.11/dist-packages/openvino/libs`;
- модель `ssdlite_mobilenet_v2.xml` + `.bin` в `/openvino-model/`;
- CPU: Intel Broadwell с AVX2.

Модель:

```
input:  image_tensor:0 [1,300,300,3] uint8 NHWC (BGR)
output: detection_out  [1,1,100,7] float32
        (image_id, class_id, score, xmin, ymin, xmax, ymax)
```

Это тот же SSD-формат, который парсит Frigate.

## Decision

Добавить **опциональный** OpenVINO-бэкенд:

- feature `openvino` в `strazh-detect`/`strazh-cli`;
- крейт `openvino 0.11` с `runtime-linking` (C API через `libloading`,
  без линковки на этапе сборки);
- `OpenVinoDetector` для SSD 300, парсер `parse_ssd7`;
- CLI: `--detector openvino --model <xml> --model-bin <bin>
  --openvino-device CPU`;
- в контейнере библиотеки находятся через `LD_LIBRARY_PATH`
  (`.../openvino/libs`), модель уже в `/openvino-model`.

`tract` и `ort` остаются: tract — переносимый fallback, ort — ONNX-путь.

## Consequences

Плюсы:

- Лёгкая SSD 300×300, оптимизированная под Intel CPU; ожидаемо кратно
  быстрее YOLOv8n 640.
- Не нужно тащить новые библиотеки: OpenVINO уже в контейнере Frigate.
- Rust-only: C API OpenVINO, не Python.
- Тот же класс person (COCO 91, class 1).

Минусы:

- Модель-specific: парсер SSD7, вход 300×300 NHWC BGR.
- Нужны `LD_LIBRARY_PATH` и, возможно, `OPENVINO_PLUGINS_XML` для
  plugin discovery.
- `openvino-sys` `runtime-linking` зависит от версии/раскладки библиотек.
- Качество SSD 300 ниже YOLOv8n 640; для NVR это компромисс.

## Alternatives considered

- **ort + YOLOv8n 640** — 0.49 fps, не хватает.
- **TFLite C API + SSD 320** — в контейнере нет `libtensorflowlite_c.so`.
- **tract-tflite** — не грузит квантованную модель.
- **Python sidecar OpenVINO** — быстро, но не Rust-only.

## Ссылки

- `crates/strazh-detect/src/openvino_detector.rs`.
- `docs/25-openvino.md`.
- ADR-0008 (tract), ADR-0009 (ort).
