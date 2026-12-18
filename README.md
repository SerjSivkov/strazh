# Strazh

[English](README.en.md) | **Русский**

[История изменений](CHANGELOG.md)

NVR-ядро на Rust: захват → декодирование → motion → детекция → трекинг →
запись → API → веб-интерфейс. Совместимо с конфигом и раскладкой записей
Frigate, но не зависит от его кода и процессов.

> **Статус:** рабочий прототип. Реализованы захват, motion, детекция
> (tract / ONNX Runtime / OpenVINO / sidecar), трекинг, зоны, события,
> снапшоты, MQTT, запись с SQLite-индексом и retention, VOD/HLS,
> preview-кадры, HTTP API, WebSocket, лица (YuNet + ArcFace/FaceNet),
> Docker-образ, HTTPS через Traefik и веб-интерфейс.

## Сравнение с Frigate

Замеры на одном хосте (6 vCPU), Frigate 0.18.3 и Strazh работают рядом.
Абсолютные значения зависят от нагрузки; важны соотношения.

### Motion-only камеры: keyframe-only

![CPU: 3 motion-only cameras](docs/assets/cpu-motion-only.svg)

Три motion-only камеры (detect выключен, 1 fps): Frigate декодирует все
кадры — **100.6% CPU**, Strazh использует `-skip_frame nokey` — **19.2%
CPU**, то есть **в 5.24 раза меньше** на том же железе.

### Скорость motion-детектора

![Motion latency](docs/assets/motion-latency.svg)

На разрешении 180p Strazh примерно **в 2 раза быстрее** OpenCV-пути
Frigate (1.5 против 3.1 мс на кадр 720p). На 100p — примерно **в 1.4 раза
медленнее**: целочисленный downscale с factor 7 уступает
`cv2.resize(INTER_AREA)`.

### Детектор и лица: честные ограничения

- 4 detect-камеры после cutover (M9.2): Frigate освободил ~174% CPU,
  Strazh занял ~187% — **паритет**, пока OpenVINO-детектор работает на
  5 fps. Выигрыш даёт keyframe на motion-only камерах и тюнинг детектора.
- Лица: ArcFace R50 в Strazh **примерно в 6 раз медленнее** FaceNet small
  из Frigate. Для продакшена нужна лёгкая ONNX-модель (FaceNet/
  MobileFaceNet) или GPU.

![Face embedding latency](docs/assets/face-latency.svg)

| Сценарий | Frigate | Strazh | Итог |
| --- | ---: | ---: | --- |
| 3 motion-only камеры, CPU | 100.6% | 19.2% | **5.24× меньше** |
| Motion, 180p | 3.1 мс | 1.5 мс | **~2× быстрее** |
| Motion, 100p | 1.7 мс | 2.4 мс | ~1.4× медленнее |
| 4 detect-камеры (cutover) | 550% → 376% (13 → 9 камер) | +187% → **80%** (`detect_fps: 2`) | **2.3× лучше** |
| Face embedding | 0.65 с | 4.1 с | ~6× медленнее |

Подробные методики: [docs/54-motion-bench.md](docs/54-motion-bench.md),
[docs/48-face-bench.md](docs/48-face-bench.md),
[docs/10-server-baseline.md](docs/10-server-baseline.md).

## Возможности

- Frigate-совместимый YAML-конфиг (камеры, detect, motion, record, zones,
  objects, MQTT, faces); неизвестные ключи игнорируются.
- Захват через дочерний FFmpeg: full decode или keyframe-only, hwaccel
  (VAAPI/QSV/NVDEC/VideoToolbox), watchdog и backoff.
- Motion: downscale, SIMD diff/threshold, dilation, компоненты, маски,
  калибровка и lightning guard.
- Детекция: регионы Frigate, NMS/фильтры, бэкенды tract, ONNX Runtime
  (load-dynamic), OpenVINO, Unix-socket sidecar.
- Трекинг IOU + velocity, стационарные объекты, зоны, loitering.
- События: жизненный цикл, снапшоты JPEG, MQTT (`strazh/...`,
  настраиваемый префикс), SQLite.
- Запись: сегменты в раскладке Frigate, SQLite-индекс, retention,
  clip.mp4, VOD/HLS, preview-кадры 1 fps.
- API: version/config/stats, камеры, summary и snapshot записей,
  события + false positive, preview, VOD, WebSocket `/ws`.
- Веб-интерфейс: камеры, события, записи, система.
- Docker-образ и HTTPS через Traefik с basic auth.

## Быстрый старт

### Docker (рекомендуется)

```bash
cp config/config.example.yml config/config.yml
mkdir -p models media

# модель OpenVINO можно один раз скопировать из существующего Frigate
docker cp frigate:/openvino-model/. ./models/

docker compose up -d --build
```

Открыть `http://localhost:5000` (или домен, настроенный через Traefik).
Модель не обязательна: без неё запускается motion-only.

### Локально

```bash
cargo build --release --features openvino,ort-dynamic
./target/release/strazh validate --config config/config.example.yml
./target/release/strazh run --config config/config.example.yml \
  --record-dir /tmp/cache --recordings-dir /tmp/recordings \
  --api-addr 127.0.0.1:5000
```

## Интерфейс

- **Камеры** — сетка с preview (1 fps), статусами, fps и событиями.
- **События** — фильтры по камере/label/времени, галерея, карточка со
  снапшотом и клипом, отметка «ложное срабатывание».
- **Записи** — сводка по дням и часам, HLS-плеер.
- **Система** — версия, uptime, таблица метрик камер.

Внешний доступ закрывается basic auth на ingress (см.
[docs/58-traefik.md](docs/58-traefik.md)). API без встроенной
аутентификации — не публикуйте порт напрямую.

## Архитектура

| Crate | Назначение |
| --- | --- |
| `strazh-core` | конфиг, кадры, пул буферов |
| `strazh-capture` | FFmpeg → rawvideo, keyframe, hwaccel, запись |
| `strazh-motion` | motion-детектор, маски, debug dump |
| `strazh-detect` | регионы, tensor prep, NMS, tract/ORT/OpenVINO/sidecar |
| `strazh-track` | трекер, зоны, loitering |
| `strazh-events` | события, снапшоты, MQTT |
| `strazh-record` | сегменты, SQLite, retention, VOD, preview |
| `strazh-api` | axum API, WebSocket, SPA |
| `strazh-face` | YuNet, выравнивание, эмбеддинги |
| `strazh-cli` | бинари `strazh`, `strazh-bench` |

Подробнее: [docs/04-architecture.md](docs/04-architecture.md).

## Документация

- [docs/05-roadmap.md](docs/05-roadmap.md) — этапы и статус.
- [docs/10-server-baseline.md](docs/10-server-baseline.md) — baseline Frigate.
- [docs/54-motion-bench.md](docs/54-motion-bench.md) — motion vs Frigate.
- [docs/57-docker.md](docs/57-docker.md) — Docker-образ.
- [docs/58-traefik.md](docs/58-traefik.md) — HTTPS и basic auth.
- [docs/59-ui.md](docs/59-ui.md) — интерфейс.
- [docs/56-migration.md](docs/56-migration.md) — runbook миграции.
- [architecture/](architecture/) — ADR.

## Лицензия

MIT. Frigate тоже MIT; идеи и алгоритмы переиспользованы с указанием
источника. «Frigate» — товарный знак Frigate, Inc.; проект называется
Strazh и не аффилирован с ним.
