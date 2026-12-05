# 22. Детекция в runner (M4.8, интеграция)

`nvr-core run` теперь умеет: motion → регионы → tensor prep → ONNX →
фильтры → NMS.

## CLI

```bash
nvr-core run --config /config/config.yml \
  --camera gcom_00000034 \
  --duration 30 \
  --detector onnx \
  --model /tmp/yolov8n.onnx \
  --confidence 0.25 \
  --max-regions 2
```

| Опция | Значение |
| --- | --- |
| `--detector none\|onnx` | бэкенд; по умолчанию `none` |
| `--model <path>` | ONNX-модель (обязательна для onnx) |
| `--confidence <f32>` | порог детекций, default 0.25 |
| `--max-regions <N>` | сколько регионов на кадр, default 4 |

Детекция выполняется только для камер с `detect.enabled: true`.

## Поток кадра

```
motion boxes
   │ get_cluster_candidates + get_cluster_region
   ▼
регионы (не больше --max-regions, крупные первыми)
   │ prepare_tensor (YUV→RGB, resize 640×640, NCHW f32)
   ▼
OnnxDetector (YOLOv8n, COCO, class 0 = person)
   │ detection_to_rect + is_object_filtered
   ▼
ScoredDetection → reduce_detections (NMS + консолидация)
   ▼
detections_total в stats
```

- Детектор один на процесс, общий для камер через `Mutex` — инференс
  сериализуется, как у Frigate с одним CPU-детектором.
- `ObjectFilters.track` берётся из `objects.track` (ваш конфиг — `person`);
  остальные классы YOLO отбрасываются.
- NMS/консолидация — `docs/20`.
- Регионы квадратные, поэтому 640×640 без letterbox.

## Локальная проверка

```bash
./scripts/download-model.sh
nvr-core run --config /tmp/nvr-local.yml --camera testcam --duration 6 \
  --detector onnx --model models/yolov8n.onnx --max-regions 2
```

Результат на MacBook (тестовый паттерн, человека нет):

```
ONNX detector loaded model=models/yolov8n.onnx confidence=0.25 max_regions=2
stats camera=testcam frames=19 fps=4.44 motion_ms=16.12 boxes_total=12
      detections_total=0 calibrating=false
cpu summary cpu_self_s=5.246 cpu_children_s=0.154 cpu_total_s=5.401
            cpu_pct_one_core=87.2
```

Выводы:

- пайплайн работает, детекции парсятся и фильтруются (0 — корректно для
  паттерна);
- YOLOv8n 640×640 — тяжёлый: одна камера заняла ~87% одного ядра Mac;
- `motion_ms` вырос до 13–16 мс, потому что ONNX вытесняет поток motion
  (замер включает ожидание CPU).

## Сервер

`bench/remote-run.sh` с `DETECTOR=onnx`:

```bash
DETECTOR=onnx MAX_REGIONS=2 DURATION=30 \
  ./bench/remote-run.sh gcom_00000034
```

Скрипт копирует `models/yolov8n.onnx` в контейнер (`/tmp/yolov8n.onnx`),
собирает `nvr-core` на сервере и запускает с детектором.

Ожидания:

- на 6 vCPU сервера YOLOv8n может быть медленнее Mac;
- один общий детектор с 2 intra-threads сериализует 4 камеры;
- при 5 fps × 2 регионах нагрузка может оказаться выше, чем у Frigate
  CPU-детектора. Это нужно измерить (M4.8) и, возможно, перейти на
  320×320 модель, батчинг или sidecar.

## Ограничения

- Нет трекинга/событий — M5.
- Нет зон/фильтров по маскам — M5.2.
- Нет per-camera модели/размера входа — пока один YOLOv8n на все камеры.
- Нет батчинга регионов (по одному вызову на регион).
- Нет TFLite-бэкенда (M4.5) и sidecar (M4.7).
- YOLOv8n COCO: классы кроме person отбрасываются фильтром `track`.

## Следующие шаги

1. Замерить CPU/качество на сервере (M4.8).
2. Сравнить с Frigate CPU-детектором на тех же кадрах.
3. Решить: YOLOv8n 640, YOLOv8n 320, TFLite SSD (M4.5) или sidecar.
4. M5: трекинг и события.
