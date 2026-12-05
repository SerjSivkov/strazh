# 15. Keyframe validation на сервере (камера 80)

Проверка главной гипотезы: keyframe-only декод для motion-only камеры даёт
кратно меньше CPU, чем Frigate с full decode.

## Стенд

- Сервер `95.167.243.47` (6 vCPU, load ~14), Frigate 0.18.3 работает.
- Камера `gcom_00000080` — motion-only: `detect.enabled: false`, `fps: 1`,
  запись `motion.days: 1`, GCOM HLS 1920×1080.
- `nvr-core` собран на сервере (`nice -n 19`, 2 job) и запущен внутри
  контейнера `frigate`:
  ```bash
  docker exec frigate /tmp/nvr-core run \
    --config /config/config.yml \
    --ffmpeg /usr/lib/ffmpeg/8.0/bin/ffmpeg \
    --camera gcom_00000080 \
    --duration 30 \
    --record-dir /tmp/nvr-cache \
    --stats-interval 5
  ```
- Режим выбран автоматически: `detect.enabled: false` → `Keyframe`
  (`-skip_frame nokey`).

## Frigate на этой камере

Из `/api/stats` до запуска:

```json
{"ffmpeg_cpu": "31.9", "capture_cpu": "0.5", "detect_cpu": "0.4",
 "camera_fps": 1.1, "detection_fps": 0.0, "connection_quality": "fair"}
```

Итого ~**32.8% одного ядра** (ffmpeg + capture + detect), без общего
CPU-детектора (он на этой камере не работает, detection выключена).

## nvr-core

Лог:

```
capture started camera=gcom_00000080 mode=Keyframe fps=1 ffmpeg_pid=83159
stats camera=gcom_00000080 frames=4  fps=0.60 motion_ms=2.48  boxes_total=8
stats camera=gcom_00000080 frames=10 fps=0.76 motion_ms=7.45  boxes_total=46
stats camera=gcom_00000080 frames=17 fps=0.87 motion_ms=11.09 boxes_total=130
stats camera=gcom_00000080 frames=23 fps=0.88 motion_ms=11.33 boxes_total=218
source ended camera=gcom_00000080
cpu summary wall_s=30.787 cpu_self_s=0.225 cpu_children_s=1.636
            cpu_total_s=1.860 cpu_pct_one_core=6.04
```

| Метрика | Frigate | nvr-core |
| --- | ---: | ---: |
| CPU на камеру | **32.8%** | **6.04%** |
| FPS обработки | 1.1 | 0.88 |
| motion latency | — | 11.3 мс |
| Запись | 10-с сегменты | 10-с сегменты |

**Экономия: 5.4×** на этой камере.

Сегменты записи (17 МБ за 30 с):

```
gcom_00000080@20261205034142+0300.mp4  7.0M
gcom_00000080@20261205034152+0300.mp4  5.0M
gcom_00000080@20261205034203+0300.mp4  3.9M
gcom_00000080@20261205034212+0300.mp4  513K
```

## Три камеры параллельно

Чтобы проверить масштабирование, запустили три motion-only камеры
одновременно (`gcom_00000080`, `83`, `84`), 30 секунд, keyframe + запись.

Frigate на тех же камерах (из `/api/stats`):

| Камера | ffmpeg_cpu | capture | detect | Итого |
| --- | ---: | ---: | ---: | ---: |
| 80 | 31.8 | 0.5 | 0.4 | 32.7 |
| 83 | 33.2 | 0.5 | 0.3 | 34.0 |
| 84 | 33.0 | 0.5 | 0.4 | 33.9 |
| **Сумма** | | | | **100.6%** |

nvr-core:

```
cpu summary wall_s=31.518 cpu_self_s=0.615 cpu_children_s=5.437
            cpu_total_s=6.052 cpu_pct_one_core=19.20
```

| Метрика | Frigate | nvr-core |
| --- | ---: | ---: |
| CPU на 3 камеры | **100.6%** | **19.2%** |
| CPU на камеру | ~33.5% | ~6.4% |
| FPS обработки | 1.0–1.1 | 0.79 |
| motion latency | — | 3.3–5.2 мс |
| Запись | есть | есть (сегменты 10 с) |

**Экономия: 5.24×** на трёх камерах. Результат совпадает с одиночным
прогоном (5.4×), то есть масштабируется линейно.

### Экстраполяция на 9 motion-only камер

- Frigate: ~9 × 33.5% ≈ **302%**.
- nvr-core: ~9 × 6.4% ≈ **58%**.
- Экономия ≈ **244%**.

При baseline 438.5% это ~**195%** суммарно (плюс 4 приоритетные камеры на
full decode и CPU-детектор).

### Важное ограничение

Keyframe-only даёт ~0.8 fps, а не 1.0: частота равна частоте I-кадров
(GOP ~1.2 с у этих камер). Для motion-записи это приемлемо, но короткие
события между keyframe можно пропустить. Если это критично — есть
компромисс `-skip_frame nonref` (декодировать I+P, пропускать B) или
full decode на камерах с высоким риском. Это нужно проверить на 24–72 ч.

## Что именно дало экономию

1. **Keyframe-only**: декодируются только I-кадры (~0.88 fps вместо всех
   25 fps). На этой камере Frigate тратит 31.9% на full decode.
2. **Нет Python-процессов** capture/detect и их копий через SHM/ZMQ.
3. **Rust motion** вместо numpy/OpenCV/SciPy: 11 мс на кадр при ~0.9 fps —
   меньше 1% ядра.
4. **Запись в том же ffmpeg** (`-c:v copy`), без отдельного процесса.

## Чего в сравнении нет

nvr-core пока **не делает**:
- preview-сегменты (Frigate `output` ~9% на все камеры);
- birdseye;
- события/review/БД/MQTT;
- детектор объектов (на камере 80 он и у Frigate выключен).

То есть сравнение честное для среза «capture + motion + record», но не для
полного продукта. Эти части добавятся в M4–M7 и будут стоить дополнительно.

## Экстраполяция на 9 motion-only камер

- Frigate: 9 × ~32.8% ≈ **295%**.
- nvr-core: 9 × ~6.0% ≈ **54%**.
- Экономия ≈ **240%**.

При baseline 438.5% это даёт ~**200%** суммарно (плюс 4 приоритетные камеры
на full decode и CPU-детектор). Совпадает с оценкой Phase 0 (250–300%).

## Оговорки

- Один 30-секундный сэмпл на загруженном хосте; цифры шумные.
- `calibrating=true` на камере 80: уличная сцена с постоянным движением,
  motion-боксов много (218 за 23 кадра). Качество motion ещё не сравнивалось
  с Frigate (M3.5).
- Сегменты пишутся в `/tmp/nvr-cache` и не индексируются/не переносятся
  (M6).
- Нет масок для камеры 80 (в конфиге их нет).

## Следующие проверки

1. Запустить 2–3 motion-only камеры параллельно и сверить суммарный CPU.
2. Сравнить motion-боксы с Frigate на одном клипе.
3. Запустить приоритетную камеру в full-режиме и сравнить с Frigate.
4. После M4 — сравнить CPU с учётом детектора.
