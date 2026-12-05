# 21. ONNX Runtime детектор (M4.4)

`nvr-detect::OnnxDetector` — бэкенд на `ort` (ONNX Runtime 1.31 через
`ort 2.0.0-rc.15`). ONNX Runtime линкуется **статически**
(`libonnxruntime.a`), поэтому бинарник самодостаточен: не нужно тащить
`.so`/`.dylib` в контейнер.

## Возможности

- загрузка модели из файла (`Session::builder(&env)?.commit_from_file`);
- вход `u8` или `f32` (NHWC/NCHW), имя входа/выхода берётся из модели;
- два формата выхода:
  - **YOLOv8/v11**: `[1, 4+classes, anchors]` или транспонированный
    `[1, anchors, 4+classes]`; боксы `(cx, cy, w, h)` + class scores;
  - **SSD6**: `[1, N, 6]` = `(x1, y1, x2, y2, score, class)`, нормализовано.
- confidence-порог, нормализация в `[0,1]`;
- `Detector::input_spec()` и `Detector::detect()` — совместимы с пайплайном.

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

`crates/nvr-detect/tests/onnx_smoke.rs`:

```bash
cargo test -p nvr-detect --test onnx_smoke -- --nocapture
```

Результат на MacBook (M-серия):

```
yolov8n detections on gray image: 0
test result: ok. 1 passed; finished in 0.12s
```

Серое изображение не даёт детекций — ожидаемо; тест проверяет загрузку
модели, инференс и парсинг выхода.

## Ограничения

- Берётся первый output модели; многовыходные модели (face YOLO с
  cls/obj/bbox/kps) не поддерживаются.
- Фиксированный input shape (как в экспортированной модели).
- Только CPU (ONNX Runtime CPU EP); CUDA/OpenVINO EP — позже.
- Нет letterbox (регионы квадратные).
- Модель не коммитится; CI пропускает smoke test без `models/yolov8n.onnx`.
- Интеграция в `nvr-core run` и сравнение CPU/качества — M4.8.

## Почему `ort`, а не tract

`tract-onnx` — pure Rust и проще в сборке, но заметно медленнее на CPU.
Для 4 камер × 5 fps нужен ONNX Runtime. Статическая линковка снимает
проблему деплоя.

## Ссылки

- `crates/nvr-detect/src/onnx.rs`.
- `crates/nvr-detect/tests/onnx_smoke.rs`.
- `scripts/download-model.sh`.
- `docs/18-tensor-prep.md`, `docs/19-detector-trait.md`.
