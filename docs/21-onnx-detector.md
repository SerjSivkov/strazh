# 21. ONNX-детектор (tract-onnx)

`strazh-detect::OnnxDetector` — ONNX-бэкенд на **`tract-onnx` 0.23**
(pure Rust). Нативные библиотеки не нужны: бинарник собирается на Debian 12
и macOS одинаково.

> Почему не `ort`: prebuilt статический ONNX Runtime не линкуется на
> Debian 12 (`std::to_chars` из более нового libstdc++). Подробно —
> [ADR-0008](../architecture/adr-0008-onnx-backend.md).

## Возможности

- загрузка модели из файла:
  `model_for_path → into_optimized → into_runnable`;
- вход `u8` или `f32` (NHWC/NCHW), форма из `InputSpec`;
- два формата выхода:
  - **YOLOv8/v11**: `[1, 4+classes, anchors]` или транспонированный
    `[1, anchors, 4+classes]`; боксы `(cx, cy, w, h)` + class scores;
  - **SSD6**: `[1, N, 6]` = `(x1, y1, x2, y2, score, class)`, нормализовано;
- confidence-порог, нормализация в `[0,1]`;
- `Detector::input_spec()` / `Detector::detect()` — совместимы с пайплайном.

## Модель

YOLOv8n (COCO, class 0 = person):

```bash
./scripts/download-model.sh
# → models/yolov8n.onnx (~12 МБ, gitignored)
```

Параметры:

```rust
InputSpec {
    width: 640, height: 640,
    layout: Layout::Nchw,
    pixel_format: ModelPixelFormat::Rgb,
    dtype: DType::F32Normalized,
}
OutputFormat::Yolo { class_count: 80 }
confidence = 0.25
```

Регионы Frigate квадратные, поэтому ресайз в 640×640 не искажает
пропорции — letterbox не нужен.

## Smoke test

```bash
cargo test -p strazh-detect --test onnx_smoke -- --nocapture
```

Результат:

```
yolov8n detections on gray image: 0
test result: ok. 1 passed; finished in 2.80s
```

Отдельный release-замер `tract-onnx` на MacBook (M-серия):

```
load+optimize: 160 ms
run:            94 ms   (YOLOv8n 640×640)
```

Серое изображение не даёт детекций — ожидаемо; тест проверяет загрузку
модели, инференс и парсинг выхода.

## Ограничения

- Tract медленнее ONNX Runtime: ~94 мс на Mac, на сервере может быть
  150–400 мс. Для 4 камер × 5 fps нужен лимит регионов или модель 320×320.
- Берётся первый output модели; многовыходные модели (face YOLO с
  cls/obj/bbox/kps) не поддерживаются.
- Фиксированный input shape (как в экспортированной модели).
- Только CPU; CUDA/OpenVINO EP — позже.
- Модель не коммитится; CI пропускает smoke test без
  `models/yolov8n.onnx`.
- Интеграция в runner — `docs/22`; серверный замер — M4.8.

## Будущее ускорение

Вернуть `ort` можно через `load-dynamic` + shared `libonnxruntime.so`
(совместимая версия в контейнере). Это отдельное решение: нужна
библиотека и подбор версии, зато инференс в 2–4 раза быстрее tract.

## Ссылки

- `crates/strazh-detect/src/onnx.rs`.
- `crates/strazh-detect/tests/onnx_smoke.rs`.
- `scripts/download-model.sh`.
- [ADR-0008](../architecture/adr-0008-onnx-backend.md).
