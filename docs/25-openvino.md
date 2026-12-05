# 25. OpenVINO SSD 300 (M4.10)

Лёгкий CPU-бэкенд для сервера: OpenVINO + SSDLite MobileNetV2 300×300.
Подробности решения — [ADR-0010](../architecture/adr-0010-openvino.md).

## Модель

В контейнере Frigate:

```
/openvino-model/ssdlite_mobilenet_v2.xml
/openvino-model/ssdlite_mobilenet_v2.bin
/openvino-model/coco_91cl_bkgr.txt
```

```
input:  image_tensor:0 [1,300,300,3] uint8 NHWC (BGR)
output: detection_out  [1,1,100,7] float32
        (image_id, class_id, score, xmin, ymin, xmax, ymax)
```

Классы: 0 = background, 1 = person (COCO 91).

## Сборка

```bash
cargo build --release --bin nvr-core --features openvino
```

Крейт `openvino 0.11` собран с `runtime-linking`: на этапе сборки
OpenVINO не линкуется.

## Запуск

```bash
nvr-core run --config /config/config.yml \
  --camera gcom_00000034 \
  --duration 30 \
  --detector openvino \
  --model /openvino-model/ssdlite_mobilenet_v2.xml \
  --model-bin /openvino-model/ssdlite_mobilenet_v2.bin \
  --openvino-device CPU \
  --confidence 0.25 \
  --max-regions 2
```

С `LD_LIBRARY_PATH`:

```bash
LD_LIBRARY_PATH=/usr/local/lib/python3.11/dist-packages/openvino/libs \
  nvr-core run ...
```

Или через скрипт:

```bash
DETECTOR=openvino MAX_REGIONS=2 DURATION=30 \
  ./bench/remote-run.sh gcom_00000034
```

Скрипт добавляет `-e LD_LIBRARY_PATH=...` в `docker exec` и передаёт пути
модели из контейнера.

## Tensor prep

```rust
InputSpec {
    width: 300, height: 300,
    layout: Layout::Nhwc,
    pixel_format: ModelPixelFormat::Bgr,
    dtype: DType::U8,
}
```

Регионы Frigate квадратные, поэтому ресайз 300×300 не искажает пропорции.

## Результат серверного замера

Заполняется после прогона `DETECTOR=openvino` на камере 34 (см.
`docs/22`, `docs/24`).

## Ограничения

- Модель-specific: только SSD7-выход.
- Нужен `LD_LIBRARY_PATH` (и, возможно, `OPENVINO_PLUGINS_XML`).
- Качество SSD 300 ниже YOLOv8n 640 — компромисс ради скорости.
- `openvino-sys` `runtime-linking` зависит от раскладки библиотек
  OpenVINO; при обновлении образа путь может измениться.
- CPU-only на этом сервере; GPU/NPU — через `--openvino-device`.

## Бэкенды

| `--detector` | Модель | Сборка | Ожидание |
| --- | --- | --- | --- |
| `onnx` | YOLOv8n 640 (tract) | по умолчанию | медленно (0.36 fps) |
| `ort` | YOLOv8n 640 (ONNX Runtime) | `--features ort-dynamic` | 0.49 fps |
| `openvino` | SSD 300 (OpenVINO) | `--features openvino` | цель: ≥5 fps |
| `none` | — | по умолчанию | только motion/запись |
