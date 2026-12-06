# Strazh

NVR-ядро на Rust: захват → декодирование → motion → детекция → трекинг →
запись → API. Совместимо с конфигом и раскладкой записей Frigate, но не
зависит от его кода и процессов.

> **Статус:** рабочий прототип (M0–M8). Реализованы конфиг, захват,
> motion, детекция (tract/ort/OpenVINO), трекинг, зоны, события,
> снапшоты, MQTT, запись с индексом и retention, VOD/HLS, preview-кадры и
> HTTP API с WebSocket, лица (YuNet, ArcFace/FaceNet, библиотека,
> `sub_label`, sidecar-детектор для ускорителей). Не реализованы миграция
> (M9) и UI.

## Зачем

1. **В типичном Frigate-развёртывании CPU уходит не на Python, а на
   программное декодирование H.264.** FFmpeg декодирует все входные кадры
   (обычно 25 fps), даже если detect настроен на 1–5 fps. На тестовом хосте
   это давало ~85% CPU контейнера.
2. **Переписывание на Rust само по себе не убирает декод.** Оно убирает
   Python-оверхед, копии кадров и IPC, но декод остаётся, пока не включены
   keyframe-only, hwaccel или субпоток.
3. **Язык: Rust.** Лучшая связка libav*/ONNX/SIMD и предсказуемая память.
   Go — приемлемый fallback (go2rtc/mediamtx), Crystal — нет. Elixir —
   отличный control plane (OTP, Phoenix), но hot-path всё равно уедет в
   Rust/NIF; это гибрид, а не замена (см.
   [09-elixir-option.md](docs/09-elixir-option.md)).
4. **Сначала дешёвые победы без переписывания:** keyframe-only для
   motion-only камер, hwaccel, отключение birdseye, `-threads 1`. Это
   снижает нагрузку сразу.
5. **Затем Strazh:** MVP на нескольких камерах параллельно с Frigate,
   постепенный cutover. Приложение — ~4–6 месяцев на 1–2 разработчиков;
   полный паритет с Frigate — 12–18 месяцев.

## Быстрый старт

Docker (production-подобный запуск):

```bash
cp config/config.example.yml config/config.yml
mkdir -p models media
docker compose up -d --build
```

Локальная сборка:

```bash
cargo test
cargo build --release

# Синтетический тест motion-детектора (без камеры)
./target/release/strazh-bench --self-test

# Бенчмарк на локальном файле (генерирует 20-секундный тест)
ffmpeg -hide_banner -loglevel error -y \
  -f lavfi -i color=c=gray:s=1280x720:r=25:d=20 \
  -vf "drawbox=x='mod(t*120\,1200)':y=300:w=120:h=120:color=white:t=fill" \
  -c:v libx264 -preset ultrafast -pix_fmt yuv420p /tmp/strazh-test.mp4
./target/release/strazh-bench --input /tmp/strazh-test.mp4 --duration 10 --fps 5

# Бенчмарк на реальном потоке
./target/release/strazh-bench --input 'https://example/hls/34/index.m3u8' \
  --duration 30 --fps 5 --width 1280 --height 720
```

Пример вывода на MacBook (M-серия, 8 ядер):

```
frames:       5881 in 10.00 s (588.08 fps)
decode+read:  avg 0.43 ms  p50 0.38  p95 0.64  max 36.87
motion:       avg 1.26 ms  p50 1.21  p95 1.58  max 8.68
cpu (self):   user 8.173 s + sys 0.893 s = 9.066 s (90.7% of one core)
```

Это throughput-тест: файл декодируется быстрее реального времени. В реальном
времени на 5 fps один канал стоит ~1.6 мс CPU на кадр (motion + чтение) —
порядка **0.8% одного ядра на камеру**; 13 камер ≈ 10% ядра. Для сравнения,
Frigate на том же хосте тратит на motion/tensor prep в разы больше.

## Структура

```
TODO.md          план по этапам и статус (один пункт = один коммит)
architecture/    ADR: архитектурные решения (контекст, решение, последствия)
docs/            реализация, замеры, API, baseline
crates/
  strazh-core/      типы: Frame, Rect, PixelFormat, конфиг, ошибки
  strazh-capture/   FFmpeg → rawvideo yuv420p → Frame
  strazh-motion/    motion detection: downscale → diff → threshold →
                 dilate → connected components → boxes
  strazh-record/    сегменты, SQLite-индекс, retention, VOD, preview
  strazh-api/       axum: version/config/stats
  strazh-face/      YuNet, выравнивание, эмбеддинги FaceNet/ArcFace
  strazh-cli/       strazh, strazh-bench
docs/
  01-frigate-analysis.md   как устроен Frigate и где проходит поток кадров  02-cpu-hotspots.md       куда уходит CPU в типичной инсталляции + быстрые победы
  03-language-choice.md    Go vs Rust vs Crystal, матрица и решение
  04-architecture.md       целевая архитектура Strazh
  05-roadmap.md            этапы, оценки, критерии выхода
  06-api-compat.md         API/БД/MQTT, нужные вашему приложению
  07-risks.md              риски и их снятие
  08-benchmarks.md         методика замеров и сравнение с Frigate
  09-elixir-option.md      Elixir/OTP: что даёт, чего не даёт, гибрид
  10-server-baseline.md    baseline Frigate + keyframe-замеры на сервере
  11-config.md             Frigate-совместимый конфиг
  12-frame-pipeline.md     пул кадров и режимы capture
  13-runner.md             capture + motion + record, supervisor
  14-motion-masks.md       маски motion из полигонов
  15-keyframe-validation.md  проверка keyframe на сервере (5.4×)
  16-hwaccel.md            проверка аппаратного декода на сервере
  17-detection-regions.md  регионы детектора (M4.1)
  18-tensor-prep.md        tensor prep без OpenCV (M4.2)
  19-detector-trait.md     trait детектора и MockDetector (M4.3)
  20-nms-filters.md        NMS, консолидация, фильтры (M4.6)
  21-onnx-detector.md      ONNX Runtime детектор (M4.4)
  22-runner-detection.md   детекция в runner (M4.8)
  23-tflite.md             проверка TFLite-бэкенда (M4.5)
  24-ort.md                ort load-dynamic + shared ONNX Runtime
  25-openvino.md           OpenVINO SSD 300 backend
  26-tracker.md            IOU-трекер (M5.1)
  27-zones.md              зоны, inertia, loitering (M5.2)
  28-events.md             жизненный цикл событий (M5.3)
  29-snapshots.md          JPEG-снапшоты событий (M5.4)
  30-mqtt.md               MQTT-публикация событий (M5.5)
  31-m5-validation.md      M5 end-to-end на реальном клипе
  32-tracking-tuning.md    настройка трекинга/событий (M5.7)
  33-recordings.md         раскладка сегментов записи (M6.1)
  34-index.md              SQLite-индекс записей (M6.2)
  35-retention.md          retention и disk guard (M6.3)
  36-vod.md                VOD, clip.mp4 и HLS (M6.4)
  37-preview.md            preview-кадры 1 fps (M6.5)
  38-api.md                HTTP API: version/config/stats (M7.1)
  39-recordings-api.md     API: summary записей (M7.2)
  40-recording-snapshot.md API: snapshot из записи (M7.3)
  41-preview-api.md        API: preview frames (M7.4)
  42-events-api.md         события в SQLite и API (M7.5)
  43-vod-api.md            API: clip.mp4 и VOD/HLS (M7.6)
  44-websocket.md          WebSocket /ws и MQTT (M7.7)
  45-contract-tests.md     контрактные тесты на фикстурах Frigate (M7.8)
  46-faces.md              лица: детекция и эмбеддинги (M8.1)
  47-face-library.md       библиотека лиц и sub_label (M8.2)
  48-face-bench.md         замеры лиц: ArcFace vs FaceNet (M8.3)
  49-sidecar.md            sidecar-детектор через Unix socket (M4.7)
  50-metrics.md            метрики захвата (M2.7)
  51-motion-simd.md        SIMD в motion (M3.2)
  52-calibration.md        калибровка и lightning guard (M3.3)
  53-debug-dump.md         debug dump motion (M3.4)
  54-motion-bench.md       motion vs Frigate на клипах (M3.5)
  55-hwaccel.md            HWaccel-путь (M2.6b)
  56-migration.md          runbook миграции (M9)
  57-docker.md             production Docker-образ (M9)
  58-traefik.md            HTTPS и basic auth через Traefik (k3s)
  59-ui.md                 каркас интерфейса (M10.1)
config/config.example.yml  пример конфига (подмножество Frigate)
docker/                    Dockerfile
deploy/k8s/                Service/Endpoints/Ingress + ACME webroot
```

## Что уже работает

- Парсинг Frigate-совместимого YAML-подмножества (камеры, detect, motion,
  record, objects), неизвестные ключи игнорируются.
- Захват кадров из файла/URL через FFmpeg, режимы full/keyframe,
  супервизор с backoff и watchdog.
- Motion detection на luma-плоскости: downscale, blur, адаптивный фон,
  threshold, dilation, 8-связные компоненты, маски зон.
- Детекция: регионы Frigate, tensor prep, NMS/фильтры, бэкенды tract,
  ort load-dynamic и OpenVINO (SSD 300).
- Трекинг IOU + velocity, зоны с inertia/loitering, события, JPEG-снапшоты,
  MQTT.
- Запись: сегменты в раскладке Frigate, SQLite-индекс, retention,
  VOD/clip.mp4/HLS, preview-кадры 1 fps.
- HTTP API: version/config/stats, summary и snapshot записей, preview
  frames, events, clip.mp4, VOD HLS, WebSocket `/ws`.

## Чего ещё нет

- Декодирование внутри процесса через libav* (сейчас — дочерний ffmpeg).
- LPR, аудио, birdseye, PTZ, UI.
- Лёгкая ONNX-модель эмбеддинга (сейчас ArcFace R50 тяжеловат для 6 vCPU).
- Auth/TLS, полноценный `/api/stats` Frigate, миграция (M9).

См. [roadmap](docs/05-roadmap.md).

См. [roadmap](docs/05-roadmap.md).

## Лицензия

MIT. Frigate тоже MIT; идеи и алгоритмы можно переиспользовать с указанием
источника. Название «Frigate» и логотипы — товарные знаки Frigate, Inc.,
поэтому проект называется `strazh`.
