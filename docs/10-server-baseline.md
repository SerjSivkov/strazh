# 10. Baseline на сервере с Frigate (2026-12-05)

Замеры сделаны на сервере `95.167.243.47` (hostname `k8s`), где работает
продовый Frigate 0.18.3. Ничего в конфиге/контейнере не менялось.

## Хост и контейнер

| Параметр | Значение |
| --- | --- |
| vCPU | 6 |
| RAM | 23 GiB (использовано ~14 GiB) |
| Load average | 13.96 / 13.29 / 13.01 |
| Frigate | `ghcr.io/blakeblackshear/frigate:0.18.3`, up 19 min |
| CPU контейнера | **438.5%** |
| RSS контейнера | 3.3 GiB |
| Камер | 13 |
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
- GCOM master playlist: только один вариант **1920×1080**, субпотоков нет.
- `/dev/dri/card0` есть, но в контейнер не проброшен; VAAPI не проверен.
- USB-ускорителей (Coral/Hailo) нет.

## Keyframe-only на одной камере

Команда внутри контейнера Frigate:

```bash
FF=/usr/lib/ffmpeg/8.0/bin/ffmpeg
URL=https://smart.10g-com.ru/hls/00000034/index.m3u8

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
GOP у GCOM короткий, и декодер всё равно тратит время на I-кадры и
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
- Поэтому nvr-core должен:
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
