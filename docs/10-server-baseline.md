# 10. Baseline на тестовом хосте с Frigate (2026-12-05)

Замеры сделаны на тестовом хосте с референсной инсталляцией Frigate 0.18.3.
Ничего в конфиге/контейнере не менялось.

## Хост и контейнер

| Параметр | Значение |
| --- | --- |
| vCPU | 6 |
| RAM | 23 GiB (использовано ~14 GiB) |
| Load average | 13.96 / 13.29 / 13.01 |
| Frigate | `ghcr.io/blakeblackshear/frigate:0.18.3`, up 19 min |
| CPU контейнера | **438.5%** |
| RSS контейнера | 3.3 GiB |
| Камер | 13 (HLS, H.264 1920×1080) |
| ffmpeg-процессов | 27–28 |

## Распределение CPU

| Компонент | CPU | Доля |
| --- | ---: | ---: |
| 13 detect+record ffmpeg | **374.8%** | 85% |
| CPU-детектор TFLite (`frigate.detecto`) | 58.9% | 13% |
| recording | 18.5% | 4% |
| capture (Python) | 11.9% | 3% |
| detect (motion/track, Python) | 10.9% | 2% |
| output (preview/birdseye/jsmpeg) | 9.0% | 2% |
| go2rtc | 0.0% | 0% |

Сумма `ffmpeg_cpu` по камерам из `/api/stats` — 374.8%. Это главный факт:
**декод+remux доминирует, Python-часть мала**.

### Почему 27–28 ffmpeg

- 13 процессов делают **и запись, и detect** в одном ffmpeg:
  `-f segment ... -c:v copy` + `-vf fps=5,scale=1280:720 ... rawvideo pipe:`.
- 15 процессов — mpeg1-энкодеры jsmpeg (13 камер + birdseye + служебный).
  Они почти не едят CPU, пока нет клиентов, но занимают процессы.

## Конфиг

- 13 камер, 4 приоритетные (34/40/44/92) с `detect.enabled: true`, 5 fps.
- 9 motion-only: `detect.enabled: false`, `fps: 1`, запись `motion.days: 1`.
- `record.continuous.days: 3` для приоритетных.
- `birdseye` в конфиге **не задан** → default `enabled: true`.
- `motion`/`mask`/`zones` в конфиге не заданы (дефолты).
- Master playlist камер: только один вариант **1920×1080**, субпотоков нет.
- `/dev/dri/card0` есть, но в контейнер не проброшен; VAAPI не проверен.
- USB-ускорителей (Coral/Hailo) нет.

## Keyframe-only на одной камере

Команда внутри контейнера Frigate:

```bash
FF=/usr/lib/ffmpeg/8.0/bin/ffmpeg
URL=https://example.com/hls/camera-1/index.m3u8

docker exec frigate $FF -hide_banner -benchmark -t 15 -i "$URL" \
  -an -vf fps=5,scale=1280:720 -f null -

docker exec frigate $FF -hide_banner -benchmark -skip_frame nokey -t 15 \
  -i "$URL" -an -vf fps=5,scale=1280:720 -f null -
```

| Режим | utime | stime | CPU за 15 с | Экономия |
| --- | ---: | ---: | ---: | ---: |
| full, 5 fps | 1.686 | 0.197 | 1.883 s | — |
| keyframe, 5 fps | 0.701 | 0.096 | 0.797 s | **2.36×** |
| full, 1 fps | 1.337 | 0.211 | 1.548 s | — |
| keyframe, 1 fps | 0.477 | 0.078 | 0.555 s | **2.79×** |

Вывод: keyframe-only даёт ~2.4–2.8× на декоде, но **не** 10–25×, потому что
GOP камер короткий, и декодер всё равно тратит время на I-кадры и
демуксинг. Для 9 motion-only камер этого достаточно.

## Ожидаемый эффект Phase 0

Если применить keyframe-only к 9 motion-only камерам (их ffmpeg ≈ 304% из
374.8%):

```
374.8% → 4 приоритетные (70.5%) + 9 motion-only (304.3% / 2.5 ≈ 122%)
       ≈ 192.5% ffmpeg
438.5% → ≈ 256% total
```

Плюс `birdseye.enabled: false` и `-threads 1` могут дать ещё немного.
Итог: **~250–300%** без переписывания. Это подтверждает план: сначала
Phase 0, затем Rust-ядро для оставшейся части.

## Что это значит для rewrite

- Декод/remux — 85%; Rust-ядро не ускорит libavcodec. Главный рычаг —
  keyframe-only и (если появится GPU) hwaccel.
- Python motion/track — всего ~11%, capture — ~12%, output — ~9%. Rust
  уберёт эти ~30% и копии, но не 85%.
- CPU-детектор — 59%; его можно снять с CPU только аппаратным детектором
  (Coral/OpenVINO/GPU) или более эффективной моделью/батчингом.
- Поэтому strazh должен:
  1. поддержать keyframe-only per-camera;
  2. убрать pipe/SHM/лишние процессы;
  3. дать возможность hwaccel, когда появится GPU;
  4. оптимизировать motion/tensor, но не ждать от них 10×.

## Воспроизводимость

```bash
# CPU по процессам
curl -s http://127.0.0.1:8500/api/stats | python3 -m json.tool | head -100
ps -eo pid,comm,%cpu --sort=-%cpu | head -25
docker stats --no-stream frigate

# Классификация ffmpeg
ps -eo args | grep '[f]fmpeg' | grep -c mpeg1video
ps -eo args | grep '[f]fmpeg' | grep -c 'rawvideo.*pipe:'

# Keyframe-бенчмарк — см. выше
```

Оговорка: замеры точечные, сервер уже загружен (load 14), поэтому абсолютные
цифры шумные. Для решений важны соотношения (85% ffmpeg, 2.4–2.8×
keyframe), а не третий знак.

## Первый замер strazh-bench на сервере (2026-12-05)

Собрано на сервере (`cargo 1.98.1`, `nice -n 19`, 2 job), запущено внутри
контейнера `frigate` с `--ffmpeg /usr/lib/ffmpeg/8.0/bin/ffmpeg`, камера 34,
20 секунд:

```json
{
  "input": "https://example.com/hls/camera-1/index.m3u8",
  "frames": 106,
  "wall_s": 20.356,
  "fps": 5.21,
  "decode_ms": {"avg": 166.524, "p50": 24.960, "p95": 880.691, "max": 955.515},
  "motion_ms": {"avg": 23.462, "p50": 22.790, "p95": 45.866, "max": 59.743},
  "boxes": {"avg": 15.59, "max": 61, "total": 1653},
  "cpu_user_s": 0.667,
  "cpu_sys_s": 0.340,
  "cpu_children_user_s": 2.286,
  "cpu_children_sys_s": 0.411,
  "cpu_pct_one_core": 5.0,
  "cpu_total_pct_one_core": 18.2
}
```

Интерпретация:

- **106 кадров за 20.36 с = 5.21 fps** — поток реального времени, без
  отставания.
- **motion p50 22.8 мс** — на загруженном хосте (load 14) и сцене с 15.6
  боксами в среднем. На локальном Mac тот же детектор даёт ~1.2 мс на
  статичной сцене; разница — очередь CPU и сложность сцены. Это ещё не
  оптимизированный motion (M3.2).
- **CPU strazh-bench 5.0% + ffmpeg 13.2% = 18.2% одного ядра** на камеру.
  Frigate на этой же камере: `ffmpeg_cpu` 11.3% + `capture_cpu` 2.1% +
  `detect_cpu` 1.8% ≈ 15.2% (без общего CPU-детектора). То есть strazh-bench
  уже сопоставим, но пока не выигрывает — ожидаемо, пока декод остаётся в
  дочернем ffmpeg.
- **`decode_ms` p95 880 мс** — это не декод, а ожидание кадра/CPU на
  перегруженном хосте; throughput 5.2 fps подтверждает, что поток успевает.
- **`boxes avg 15.6`** — сцена входа с людьми. Для сравнения с Frigate
  нужно прогнать тот же клип и сравнить боксы/события (M3.5).

Вывод: инфраструктура замера работает, strazh-bench запускается на сервере
внутри контейнера Frigate и меряет CPU вместе с ffmpeg-ребёнком. Следующий
шаг — keyframe-режим на 9 камерах и сравнение суммарного CPU.

## Keyframe на motion-only камере (камера 80)

Отдельный прогон `strazh run --camera gcom_00000080` (keyframe + запись
сегментов) дал **6.04% одного ядра** против **32.8%** у Frigate на той же
камере — **5.4×** меньше. Три камеры параллельно — **19.2%** против
**100.6%** (**5.24×**). Подробности и оговорки:
[15-keyframe-validation.md](15-keyframe-validation.md).

