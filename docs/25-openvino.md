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

## Результат серверного замера (2026-12-05)

Камера 34, 20 с, OpenVINO SSD 300, `--openvino-device CPU`, сервер под
нагрузкой (~load 27).

### `max_regions=2`

```
frames≈48 за 20.4 с → 2.35 fps
cpu_total=15.99 с / 20.36 с = 78.5% одного ядра
detections_total=0 (в окне не было person на этой камере)
```

### `max_regions=1`

```
frames=88 за 20.6 с → 4.30 fps
motion_ms=8.8–11.6
cpu_total=14.46 с / 20.6 с = 70.2% одного ядра
detections_total=4 (person)
```

Вывод:

- OpenVINO SSD 300 в 5–9 раз быстрее tract/ort на YOLOv8n 640;
- **1 регион на кадр** даёт ~4.3 fps — почти целевые 5 fps;
- 2 региона режут fps вдвое;
- детекции person работают (4 за прогон), class 1 в 91-классовом labelmap;
- CPU на камеру ~70% на загруженном хосте; на незагруженном будет лучше.

Оценка на 4 приоритетные камеры: ~4 × 70% ≈ **2.8 ядра**, плюс 9
motion-only ~0.6 ядра — ~3.4 из 6. Влезает, но запас небольшой. Для
сравнения, Frigate на 4 камерах тратит ~145% (ffmpeg+detector+motion), то
есть nvr-core пока **не экономнее** на приоритетных камерах; основной
выигрыш остаётся на 9 motion-only (keyframe, 5.24×).

### Камера 40 (person-rich)

Для проверки качества взяли камеру 40, где недавно были person-события.
20 с, 1 регион:

```
frames=64 за 20.2 с → 3.17 fps (на 15-й секунде 4.17 fps)
cpu_total=15.14 с / 20.2 с = 74.96% одного ядра
detections_total=10 (person)
```

Детекции работают: 10 person за прогон, class 1 в 91-классовом labelmap.
Покадровое сравнение с Frigate (те же события/боксы) — следующий шаг.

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
