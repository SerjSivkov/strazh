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
```

Выводы:

- пайплайн работает, детекции парсятся и фильтруются (0 — корректно для
  паттерна);
- `detections_total` считается и попадает в stats;
- `motion_ms` вырос до 13–16 мс, потому что инференс вытесняет поток motion
  (замер включает ожидание CPU).

Первый прогон этого пайплайна был на `ort` (87% одного ядра Mac); после
перехода на `tract-onnx` (ADR-0008) инференс медленнее, поэтому цифры
нагрузки нужно смотреть на сервере, а не на Mac.

## Сервер

`bench/remote-run.sh` с `DETECTOR=onnx`:

```bash
DETECTOR=onnx MAX_REGIONS=2 DURATION=30 \
  ./bench/remote-run.sh gcom_00000034
```

Скрипт копирует `models/yolov8n.onnx` в контейнер (`/tmp/yolov8n.onnx`),
собирает `nvr-core` на сервере и запускает с детектором.

Ожидания:

- `tract-onnx` на 6 vCPU сервера может быть медленнее Mac (150–400 мс на
  регион);
- один общий детектор с `Mutex` сериализует 4 камеры;
- при 5 fps × 2 регионах нагрузка может оказаться выше, чем у Frigate
  CPU-детектора. Это нужно измерить (M4.8) и, возможно, перейти на
  320×320 модель, батчинг, `ort` с shared-библиотекой или sidecar.

## Серверный замер (2026-12-05)

Сборка на сервере (`nice -n 19`, 2 job): **11m 36s**, бинарник 26 МБ.
Запуск: камера 34, 20 с, YOLOv8n 640×640, `max_regions=2`.

```
ONNX detector loaded model=/tmp/yolov8n.onnx confidence=0.25 max_regions=2
stats camera=gcom_00000034 frames=4  fps=0.56 motion_ms=4.00 boxes_total=14
      detections_total=0 calibrating=true
stats camera=gcom_00000034 frames=6  fps=0.36 motion_ms=4.72 boxes_total=41
      detections_total=0 calibrating=true
cpu summary wall_s=21.28 cpu_self_s=4.14 cpu_children_s=0.97
            cpu_total_s=5.12 cpu_pct_one_core=24.05
```

Вывод: **`tract-onnx` не успевает** — 0.36 fps вместо 5 fps. Даже с учётом
загруженного хоста (load ~27) это ~0.85 с CPU на кадр. Причины:

- YOLOv8n 640×640 на pure-Rust tract, один поток;
- до 2 регионов на кадр;
- сервер слабее Mac и перегружен.

Frigate на тех же камерах использует TFLite SSD 320×320 и укладывается в
58.9% CPU на 4 камеры × 5 fps. Tract-путь в текущем виде для real-time
непригоден.

### Что это значит

- Пайплайн (регионы → tensor → детектор → NMS) работает и протестирован.
- Блокер — **скорость бэкенда**, а не архитектура.
- 4 приоритетные камеры пока нельзя переводить на nvr-core; 9 motion-only
  камер можно (keyframe, без детекции, 5.24×).

### ort load-dynamic

Второй замер — `--detector ort` с shared ONNX Runtime 1.24.4 из контейнера
(`sherpa_onnx/lib/libonnxruntime.so`), 20 с, `max_regions=2`:

```
frames=9 за 20.9 с → 0.49 fps
detections_total=2/4/6 (person)
cpu_total=8.66 с / 20.9 с = 41.46% одного ядра
```

`ort` быстрее tract и уже находит людей, но 640×640 YOLOv8n всё ещё не
успевает за 5 fps. Нужен лёгкий SSD 300×300 (OpenVINO) или снижение
частоты/регионов. Подробности — `docs/24-ort.md`.

### OpenVINO SSD 300

Третий замер — `--detector openvino` с моделью
`/openvino-model/ssdlite_mobilenet_v2.xml` (300×300, Intel CPU), 20 с:

| Регионов/кадр | FPS | CPU (1 ядро) | Детекции |
| ---: | ---: | ---: | ---: |
| 2 | 2.35 | 78.5% | 0 (нет person в окне) |
| **1** | **4.30** | **70.2%** | **4 (person)** |

OpenVINO — рабочий вариант: 1 регион на кадр даёт почти 5 fps и находит
людей. 2 региона режут fps вдвое. Подробности — `docs/25-openvino.md`.

### Варианты ускорения

1. **`ort` + shared ONNX Runtime** (`load-dynamic`): в контейнере Frigate
   есть `sherpa_onnx/lib/libonnxruntime.so` (1.18) и Python onnxruntime
   1.18.1. Нужна совместимая версия с `ort` (1.20/1.31) или адаптация
   старого `ort`; зато инференс в 3–10 раз быстрее tract.
2. **TFLite C API + SSD 320×320**: лёгкая модель, но в контейнере нет
   `libtensorflowlite_c.so`; нужно скачать библиотеку.
3. **Модель 320×320 ONNX**: tract станет ~4× быстрее, но всё равно может
   не хватить для 5 fps × 4 камеры.
4. **Python sidecar** с onnxruntime 1.18.1 (M4.7): быстро и без новых
   библиотек, но это не Rust-only; временный мост.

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
