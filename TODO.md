# TODO — Strazh (Rust)

План переписывания Frigate на Rust. Один пункт = один коммит. Отмечать `[x]`
только после того, как код собран, протестирован и (для пунктов с нагрузкой)
проверен на сервере.

Легенда: `[ ]` — todo, `[x]` — done, `[~]` — in progress.

## Известные факты (baseline, 2026-12-05)

Референсный тестовый хост: 6 vCPU, 23 GiB RAM, load ~14.
Frigate 0.18.3 в Docker, 13 HLS-камер (H.264 1920×1080).

| Метрика | Значение |
| --- | --- |
| CPU контейнера Frigate | **438.5%** |
| 13 detect+record ffmpeg | **374.8%** (85%) |
| CPU-детектор TFLite | 58.9% |
| recording | 18.5% |
| capture (Python) | 11.9% |
| detect (motion/track, Python) | 10.9% |
| output (preview/birdseye/jsmpeg) | 9.0% |
| go2rtc | 0.0% |

- Декод и remux записи идут **в одном ffmpeg-процессе** на камеру
  (`-f segment ... -c:v copy` + `rawvideo pipe:`).
- У камер нет субпотоков: master playlist содержит только `1920x1080`.
- `birdseye` в конфиге не задан → default `enabled: true`.
- `/dev/dri/card0` есть, но в контейнер не проброшен; VAAPI не проверен.
- USB-ускорителей (Coral/Hailo) нет.
- Keyframe-only (`-skip_frame nokey`) на одной камере:
  - 5 fps: 1.883 s → 0.797 s CPU за 15 s (**2.36×**);
  - 1 fps: 1.548 s → 0.555 s CPU за 15 s (**2.79×**).
- 9 motion-only камер (detect disabled, fps 1) — главный кандидат на
  keyframe-only. 4 приоритетные (fps 5) оставить на full decode.

## M0. Инфраструктура

- [x] **M0.1** `git init`, CI (fmt/clippy/test), базовый scaffold.
- [x] **M0.2** TODO.md с этапами и baseline-фактами.
- [x] **M0.3** `docs/10-server-baseline.md` + `bench/remote.sh`
      (кросс-сборка Linux x86_64, запуск на сервере внутри контейнера).
- [x] **M0.4** `strazh validate-config` на реальном конфиге (13 камер,
      без секретов).

## M1. Конфиг (Frigate-совместимый)

- [x] **M1.1** Config model: `ffmpeg.inputs[]` (`path`, `input_args`,
      `roles` default `[detect, record]`, `hwaccel_args`, `global_args`),
      `record` (`continuous.days`/`motion.days` + legacy `retain`),
      `detect` (+`stationary`), `motion` (+`mask`), глобальные `objects`,
      `mqtt`, `birdseye`, `detectors`, `face_recognition`, `auth`, `live`,
      `go2rtc`; валидация и тесты.
- [x] **M1.2** `strazh validate --config` + проверка реального
      13-камерного конфига (4 full + 9 keyframe).

## M2. Capture / decode

- [x] **M2.1** `FramePool`: пул буферов, `Arc<Frame>` без копии на кадр.
- [x] **M2.2** `FfmpegSource`: режимы `full` / `keyframe` (`-skip_frame nokey`).
- [x] **M2.3** Record в том же ffmpeg-процессе (`-f segment`, `-c:v copy`).
- [x] **M2.4** Supervisor: per-camera task, restart/backoff, watchdog
      (нет кадров N секунд → SIGTERM ffmpeg → restart).
- [ ] **M2.5** In-process libav* decode (`ffmpeg-next`/`rsmpeg`) за feature
      flag; fallback на ffmpeg child.
      Отложено: в контейнере Frigate нет libav*-dev и shared libav
      (ffmpeg статический), Linux-feature негде собрать и проверить;
      ADR-0002 фиксирует staged capture. Дочерний ffmpeg уже даёт
      keyframe 5.24× и сравним с Frigate по CPU.
- [x] **M2.6a** Проверка hwaccel на сервере: Cirrus Logic GD 5446,
      VAAPI/QSV/NVDEC недоступны, `/dev/dri` не проброшен. Keyframe-only —
      единственный рычаг на этом хосте (`docs/16-hwaccel.md`).
- [x] **M2.6b** HWaccel-путь для будущего хоста с QSV/NVDEC/VAAPI
      (`HwAccel`, `--hwaccel auto`, `docs/55`; на GPU не проверялся).
- [x] **M2.7** Метрики: fps, read wait, pool depth (`CaptureMetrics`,
      `docs/50`).

## M3. Motion

- [x] **M3.1** Маски из конфига: полигоны → bitmap на motion-разрешении.
- [x] **M3.2** SIMD downscale/diff/threshold (`wide::f32x8`, ~10% на
      self-test, `docs/51`).
- [x] **M3.3** Калибровка, lightning guard, stationary-логика
      (`calibration_frames`, тесты, `docs/52`).
- [x] **M3.4** Debug dump (кадры/боксы) для сравнения с Frigate
      (`--debug-dir`, PGM+JSON, `docs/53`).
- [x] **M3.5** Бенчмарк motion vs Frigate на контрольных клипах
      (180p: ~2× быстрее, 100p: ~1.4× медленнее, `docs/54`).
- [x] **M3.6** Keyframe validation на сервере: камера 80 — 6.04% против
      32.8% у Frigate (**5.4×**), запись сегментов работает.
- [x] **M3.6b** Три motion-only камеры параллельно: 19.2% против 100.6%
      у Frigate (**5.24×**), линейное масштабирование.

## M4. Детекция

- [x] **M4.1** Регионы: cluster candidates, `calculate_region`, startup grid
      (`crates/strazh-detect`, 9 тестов, `docs/17`).
- [x] **M4.2** Tensor prep: YUV→RGB, resize, NHWC/NCHW, u8/f32
      (`crates/strazh-detect/src/tensor.rs`, 6 тестов, `docs/18`).
- [x] **M4.3** Trait `Detector`, `Detection`, `MockDetector`, батчинг
      (`crates/strazh-detect/src/detector.rs`, `docs/19`).
- [x] **M4.4** ONNX-детектор на `tract-onnx` (pure Rust), YOLOv8/SSD6,
      smoke test на yolov8n (`crates/strazh-detect/src/onnx.rs`, ADR-0008,
      `docs/21`). `ort` не линкуется на Debian 12 — отложен.
- [~] **M4.5** TFLite detector (совместимость с текущей моделью).
      `tract-tflite` не грузит квантованную SSD-модель (ADD/pot),
      `libtensorflowlite_c.so` в контейнере нет. Отложено, основной путь —
      ONNX/tract (`docs/23`).
- [x] **M4.6** NMS, консолидация, фильтры объектов, порог
      (`crates/strazh-detect/src/nms.rs`, 7 тестов, `docs/20`).
- [x] **M4.7** Sidecar-протокол для Coral/Hailo/DeepX
      (`crates/strazh-detect/src/sidecar.rs`, ADR-0011, `docs/49`).
- [x] **M4.8** Сравнение CPU/качества с CPU-детектором Frigate.
      OpenVINO SSD 300: 1 регион — **4.3 fps / 70.2% CPU / 4 person**;
      2 региона — 2.35 fps / 78.5%. Ort YOLOv8n 640 — 0.49 fps.
      Основной выигрыш остаётся на 9 motion-only (keyframe 5.24×).
- [x] **M4.11** Проверить качество детекции OpenVINO на камере 40/92.
      Камера 40: 64 кадра за 20.2 с (3.17 fps), 75% CPU, **10 person** —
      детекции работают. Покадровое сравнение с Frigate — позже.

## M5. Tracking / events

- [x] **M5.1** Трекер IOU + velocity prediction, stationary, id
      (`crates/strazh-track`, 8 тестов, `docs/26`).
- [x] **M5.2** Зоны, фильтры зон, inertia, loitering
      (`crates/strazh-track/src/zones.rs`, 8 тестов, `docs/27`).
- [x] **M5.3** Event lifecycle (start/update/end), `false_positive`
      (`crates/strazh-events`, 8 тестов, `docs/28`).
- [x] **M5.4** Снапшоты JPEG, thumbnails
      (`crates/strazh-events/src/snapshot.rs`, `--snapshot-dir`, `docs/29`).
- [x] **M5.5** MQTT: `<prefix>/events`, `<prefix>/<cam>/<label>`,
      `<prefix>/available` (`topic_prefix`, default `strazh`, `docs/30`).
- [x] **M5.6** End-to-end на реальном person-клипе: 8 детекций, 4 события,
      4 снапшота, CPU 85.8% (`docs/31`).
- [x] **M5.7** Уменьшить дробление событий: center-distance fallback,
      merge window 3 с (`docs/32`).

## M6. Record

- [x] **M6.1** Раскладка сегментов: парсинг имени, перенос в
      `recordings/YYYY-MM-DD/HH/<cam>/<ts>.mp4` (`crates/strazh-record`,
      6 тестов, `docs/33`).
- [x] **M6.2** SQLite-индекс (`recordings`, `events`), WAL, вставка при
      переносе, `summary` (`crates/strazh-record/src/db.rs`, `docs/34`).
- [x] **M6.3** Retention/cleanup, disk guard
      (`crates/strazh-record/src/retention.rs`, `--retain-days`, `docs/35`).
- [x] **M6.4** VOD/HLS, clip.mp4, export
      (`crates/strazh-record/src/vod.rs`, `strazh clip`, `docs/36`).
- [x] **M6.5** Preview frames (1–2 fps, WebP/JPEG)
      (`crates/strazh-record/src/preview.rs`, `--preview-dir`, `docs/37`).

## M7. API

- [x] **M7.1** axum: `/api/version`, `/api/config`, `/api/stats`
      (`crates/strazh-api`, `strazh serve`, `--api-addr`, `docs/38`).
- [x] **M7.2** `/api/{cam}/recordings/summary` (`docs/39`).
- [x] **M7.3** `/api/{cam}/recordings/{ts}/snapshot.jpg` (`docs/40`).
- [x] **M7.4** `/api/preview/{cam}/start/{s}/end/{e}/frames` (`docs/41`).
- [x] **M7.5** `/api/events?label=person`, `/api/events/{id}/...`
      (SQLite-персистентность, `docs/42`).
- [x] **M7.6** `/api/vod/...`, `/api/{cam}/start/{s}/end/{e}/clip.mp4`
      (клипы событий, `--vod-dir`, `docs/43`).
- [x] **M7.7** WebSocket `/ws`, MQTT-совместимость
      (`EventBus`, `docs/44`).
- [x] **M7.8** Контрактные тесты на фикстурах Frigate
      (`crates/strazh-api/tests/contract.rs`, `docs/45`).

## M8. Лица

- [x] **M8.1** Face detection + embedding (ONNX FaceNet/ArcFace)
      (`crates/strazh-face`, YuNet + alignment, `docs/46`).
- [x] **M8.2** Face library, `sub_label`, API `/api/sub_labels`
      (SQLite-эмбеддинги, `/api/faces`, `docs/47`).
- [x] **M8.3** Сравнение качества/CPU с FaceNet small Frigate
      (ArcFace 2.6–5.7 с vs FaceNet 1.0–1.2 с под нагрузкой, `docs/48`;
      распознавание вынесено в отдельный поток).

## M9. Миграция

Требует явного решения: продовый Frigate не меняем без согласования.
Runbook — `docs/56-migration.md`.

- [x] **M9.1** Параллельный запуск Strazh и Frigate на 1–2 камерах
      (Docker-образ, 2 камеры, healthy, `docs/57`; CPU детектора требует
      тюнинга перед cutover).
- [x] **M9.2** Cutover 4 detect-камер
      (Frigate: 4 камеры disabled, бэкап конфига; Strazh в Docker на :5001,
      запись/API работают, CPU ~паритет; `docs/56`).
- [x] **M9.3** Cutover 9 motion-only камер (keyframe-only). Все 13 камер
      идут через Strazh; запись по 5 выбранным, события по 4 detect-камерам.
- [~] **M9.4** Frigate остановлен 2026-12-20 (CPU хоста 43%, load 2.96);
      наблюдение 2 недель до 2027-01-03.
- [x] **M9.5** Откат подготовлен: конфиг+бэкапы, frigate.db 113 МБ, архив и
      образ 0.18.3 сохранены; Strazh пишет в отдельный strazh.db.

## M11. Догоняем Frigate (по docs/60-frigate-parity.md)

- [x] **M11.1** Отдельная частота детекции `detect.detect_fps` (`docs/61`).
- [x] **M11.2** Per-camera detector selection (`camera.detect.detector`, `docs/62`).
- [x] **M11.3** Live view через go2rtc/HLS (`--live-url`, UI-вкладка).
- [x] **M11.4** Events summary API (`/api/events/summary`, days+labels).
- [x] **M11.5** Motion tuner / masks editor UI: ползунки threshold/contour_area/
  frame_height/frame_alpha, редактор полигонов масок на странице камеры,
  оверрайды в SQLite (`motion_config`) и API `GET/PATCH/DELETE
  /api/cameras/{cam}/motion`, применение при старте камеры.
- [x] **M11.6** Custom classification attributes (API/UI); LPR — этапы 1–2 готово
  (ADR-0015: конфиг `lpr:`, колонка `recognized_license_plate`, поле в
  Events/MQTT/UI, `PATCH /api/events/{id}/plate`, фильтр `?plate=`; инференс
  `strazh-lpr` — YOLOv9 + PaddleOCR, known_plates → sub_label; кластеризация по
  кадрам и `format:` regex). Аудиодетекция — этап 1 готово (ADR-0016:
  `strazh-audio`, FFmpeg PCM, RMS/dBFS, `audio:` конфиг, события `sound` в
  Events/MQTT/UI); классы (bark/speech/yell) — через `audio.classifier_url`
  (HTTP-сайдкар). GenAI — `genai:` HTTP-сайдкар, описание в `data.genai`.
- [x] **M11.7** Review status + timeline API/UI; семантический поиск
  (`semantic_search:` HTTP-сайдкар, эмбеддинги в SQLite, `GET /api/events/search`,
  строка поиска на странице «События»).

## M10. Интерфейс (ЛК)

Лёгкий SPA без сборщика: HTML/CSS/JS встраиваются в бинарь, API — тот же
axum. Аналог Frigate UI: камеры, события, записи, система.

- [x] **M10.1** API для UI: `/api/cameras`, `/api/{cam}/latest.jpg`,
      статика SPA (`/`, `/assets/*`, `docs/59`).
- [x] **M10.2** Дашборд: сетка камер, preview 1 fps, статусы, метрики.
- [x] **M10.3** События: фильтры, галерея, карточка, снапшот/клип,
      `false_positive`.
- [x] **M10.4** Записи: сводка по дням/часам, плеер HLS/клип.
- [x] **M10.5** Страница камеры: preview, зоны, последние события.
- [x] **M10.6** Система: stats, config, версия, retention.
- [x] **M10.7** Live через go2rtc/HLS (опционально).
- [x] **M10.8** Полировка — выполнена как M14.1 (адаптивность/скелетоны)
      и M14.4 (светлая/тёмная тема).

## M12. Публикация на GitHub и Docker (2026-12-19)

Ревизия перед выкладыванием в публичный репозиторий и образ для сторонних серверов.

- [x] **M12.1** Quickstart без моделей: `docker-compose.yml` по умолчанию
      `STRAZH_DETECTOR=none`, скрипт `scripts/download-models.sh`
      (detector/yolo/face/lpr/all), docs/57 обновлён. Раньше compose падал
      без OpenVINO-модели, которой нет в репозитории.
- [x] **M12.2** Убраны продовые/личные идентификаторы из tracked-файлов
      (домены → `example.com`, IP → documentation ranges, локальный путь
      → `<project-root>`); токен удалён из URL git remote. Секретов в git нет.
- [x] **M12.3** README RU/EN переписаны: статус, требования, quickstart,
      включение детекции, безопасность (API без auth), troubleshooting,
      актуальные бенчмарки (ArcFace → FaceNet 7.1×, 13 камер 2.4× vs Frigate).
- [x] **M12.4** Governance: CONTRIBUTING.md, SECURITY.md, CODE_OF_CONDUCT.md,
      issue/PR templates, индекс ADR-0011…0016.
- [x] **M12.5** CI: clippy с `openvino,ort-dynamic`, smoke-тест ONNX с
      реальной моделью (скачивается в CI), сборка Docker-образа через buildx.
- [x] **M12.6** Ревизия и обновление плана: добавлены разделы M12–M15 с
      приоритетами по функционалу, UI и инфраструктуре.
- [x] **M12.7** Репозиторий на GitHub, workflow публикации в GHCR и Docker Hub
      по тегу, multiarch (amd64+arm64), версия 0.2.0, docs/69 с инструкциями.
- [x] **M12.8** Docker Hub: репозиторий `serjsivkov/strazh`, GitHub Secrets
      `DOCKERHUB_USERNAME`/`DOCKERHUB_TOKEN`, автопубликация multiarch по тегу.
      Проверено: `serjsivkov/strazh:0.2.1` содержит linux/amd64 + linux/arm64,
      теги `0.2`, `latest`. GHCR — тот же набор.

## M13. Функционал: следующие приоритеты

Идеи из ревизии и таблицы соответствия и пользовательского опыта.

- [x] **M13.1** Встроенная аутентификация API: middleware в axum, `auth:`
      (basic auth и/или Bearer-токен), по умолчанию выключена. Тесты на
      disabled/basic/token/неверный пароль; README/SECURITY обновлены.
- [x] **M13.2** HTTP Range для clip.mp4 (206/416, Accept-Ranges, Content-Range);
      аудио сохраняется при `-c copy`, если есть в сегментах. Тесты range.
- [x] **M13.9** Мультивью: страница `#/multiview` с выбором до 9 камер,
      Live (go2rtc) или архив за период, синхронное play/pause/seek,
      ZIP-скачивание через `/api/vod/download` (docs/71).
- [x] **M13.10** Выбор камер для записи: `--record-camera` /
      `STRAZH_RECORD_CAMERAS` (пусто — все). Камеры вне списка не пишут
      сегменты, что предотвращает аномальный расход диска.
- [x] **M13.11** Системные метрики в UI: CPU/RAM/диск (место под архивы)
      в `/api/stats.system` и на странице «Система», автообновление.
- [x] **M13.12** UI-настройка камер для записи: чекбоксы на странице «Система»,
      API `/api/settings/record-cameras`, приоритет над env.
- [x] **M13.13** Хранение архивов в UI: срок хранения и оценка размера
      за день по выбранным камерам, API `/api/settings/retention`, clean-up
      по days/max_bytes.
- [x] **M13.14** Разный срок хранения архива по камерам: API
      `/api/settings/retention/cameras`, поля в UI, clean-up по камерам
      (пусто = общий срок).
- [x] **M13.3** Birdseye: мозаика кадров камер (1 fps), API и панель
      на дашборде с переключателем.
- [x] **M13.4** Транскрипция аудио: `transcription:` HTTP-сайдкар (Whisper/
      sherpa-onnx), PCM аудиособытия → `events.data.transcript`, текст в UI и
      индекс в семантическом поиске (поиск по разговорам, docs/73).
- [x] **M13.5** GenAI-уведомления: описание события из `data.genai` добавляется
      в Telegram-сообщение о распознанной персоне (экранируется HTML).
- [x] **M13.6** Конфиг-редактор в UI: `PUT /api/config` валидирует YAML,
      создаёт бэкап и сохраняет atomically; textarea с загрузкой/сохранением
      на странице «Система». Изменения применяются после перезапуска.
- [ ] **M13.7** Classes/training UI: дообучение classification-моделей
      (сейчас есть только ручные атрибуты через API).
- [ ] **M13.8** PTZ/autotracking — для камер с PTZ, отдельный ADR.

## M14. Интерфейс и UX

- [x] **M14.1** Адаптивность: topbar с горизонтальной прокруткой навигации,
      таблицы в `.table-scroll`, скелетоны загрузки и единые error-state
      (`loadingHtml`/`errorHtml`). Проверено на 390 px: без переполнения.
- [ ] **M14.2** Локализация (i18n): сейчас RU-тексты захардкожены в app.js,
      нужен словарь и переключатель RU/EN.
- [x] **M14.3** PWA: `manifest.webmanifest` + service worker, офлайн-оболочка
      UI (API/медиа не кэшируются), установка как standalone-приложения.
- [x] **M14.4** Dark/light тема: переключатель в topbar, светлые переменные
      через `[data-theme="light"]`, выбор сохраняется в localStorage.
- [ ] **M14.5** drag&drop вершин масок в motion tuner (сейчас только
      добавление/отмена точки).
- [x] **M14.6** Графики метрик CPU/RAM/диск на странице «Система» — встроенные
      SVG-спарклайны (последние 40 точек, обновляются вместе с блоком
      «Ресурсы хоста»).
- [x] **M14.7** Галерея персон: крупная обложка (первый снапшот), фильтр
      known/unknown и по числу силуэтов, bulk-подтверждение/удаление.
- [x] **M14.8** Порядок и названия камер: кнопка «Редактировать камеры» под
      Birdseye на вкладке «Камеры», drag&drop и редактирование названий,
      сохранение через `GET/PUT /api/settings/camera-order` и
      `/api/settings/camera-names` (SQLite settings).
- [x] **M14.9** Включение/выключение и удаление камер в режиме редактирования:
      выключенные камеры в отдельном блоке, удалённые исчезают; состояние в
      `/api/settings/camera-state`, runner пропускает disabled/deleted.

## M15. Инфраструктура и качество

- [ ] **M15.1** Non-root пользователь в Docker (`USER strazh`) и read-only
      корневая ФС где возможно; resource limits в compose.
- [ ] **M15.2** arm64-образ (buildx multiarch) и проверка на ARM-хосте.
- [ ] **M15.3** Уменьшение образа (сейчас 768 МБ): multi-stage без
      Python-wheel-прослойки, отдельный runtime-слой, distroless-вариант.
- [ ] **M15.4** In-process libav decode (M2.5) — вернуться при появлении
      libav-dev в базовом образе; ADR-0002.
- [ ] **M15.5** TFLite-детектор (M4.5) — если появится совместимая модель
      без квантования или libtensorflowlite_c.so.
- [ ] **M15.6** Тесты capture/ffmpeg (сейчас только hwaccel), integration
      тесты с синтетическим видео, coverage-отчёт.
- [ ] **M15.7** Документация: свести roadmap (docs/05 Phases 0–4) к единой
      нумерации M0–M15; обновить устаревшие статусы в docs/60.

## Правила

- Каждый пункт — отдельный коммит с осмысленным сообщением.
- Перед коммитом: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`.
- Документация по реализации/замерам — в `docs/`.
- Архитектурные решения — в `architecture/` (ADR: контекст, решение,
  последствия, альтернативы). Если пункт меняет структуру, зависимости,
  модель процессов, формат хранения или API — сначала ADR.
- Замеры нагрузки — только на тестовом сервере с Frigate (`STRAZH_HOST`).
- Не коммитить секреты (`.env`, MQTT-пароли).
- Не менять продовый Frigate без явного решения; сначала параллельный
  запуск. Frigate остановлен через `docker compose -p nvr stop frigate`
  (`docker stop` insufficient — compose поднимает обратно).

### Релиз и публикация (проверено на практике)

- Версия в `Cargo.toml` обязательно равна тегу: перед `git tag vX.Y.Z`
  поднять workspace version и запушить Cargo.lock. `/api/version` берётся
  из `CARGO_PKG_VERSION`.
- GitHub Actions НЕ пересобирает образ при повторном push уже существующего
  тега (force-push тега тоже не запускает workflow). Если нужно переопубликовать
  — создавать новый тег (vX.Y.Z+1), не перезаписывать старый.
- Перед коммитом проверять диск: `cargo build` создаёт ~8 ГБ в `target/`;
  при ENOSPC удалять `target/` (не коммитится, `.gitignore`).
- Продовый конфиг `/config/config.yml` смонтирован bind-монтом файла:
  `rename()` поверх него даёт EBUSY. Конфиг-редактор пишет in-place с бэкапом.
- Прод и стенд — один хост: прод = Docker-контейнер `strazh`, стенд =
  `/opt/strazh-build` (синхронизируется rsync) + бинари в
  `/tmp/strazh/target/release/` и `/tmp/strazh-bench`.
- Перед релизом: `cargo fmt --check`, `cargo test --workspace`,
  `cargo clippy --workspace --all-targets -- -D warnings` и отдельно
  `cargo clippy -p strazh-cli --features ort-dynamic -- -D warnings`.
- После деплоя проверять: `/api/version`, что секреты не отдаёт `/api/config`,
  `PUT /api/config` (с бэкапом), 13 камер, Frigate остановлен, load average.
