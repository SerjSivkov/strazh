# Changelog

Формат основан на [Keep a Changelog](https://keepachangelog.com/ru/1.1.0/).
Проект следует [Semantic Versioning](https://semver.org/lang/ru/):
`0.1.x` — прототип, API и БД могут меняться без миграции.

## [Unreleased]

## [0.4.33] — 2026-12-23

### Исправления
- `GET/PUT /api/settings/camera-names` отдаёт поле `all` с эффективными
  именами всех настроенных камер (включая удалённые). На странице «Система»
  списки записи и хранения архивов теперь показывают «Название (код)»
  для всех 57 камер.


## [0.4.32] — 2026-12-23

### Изменения
- На странице «Система» камеры отображаются как «Название (код)»
  в таблице статистики, выборе записи и настройках хранения архивов.


## [0.4.31] — 2026-12-23

### Исправления
- Убран заголовок `WWW-Authenticate: Basic` из ответов 401: браузеры больше
  не показывают системное окно Basic-авторизации вместо формы входа.
  SPA при получении 401 открывает форму логина.


## [0.4.30] — 2026-12-23

### Исправления
- Статические ресурсы UI (`/assets/`, `/sw.js`, `/manifest.webmanifest`)
  отдаются без авторизации, чтобы форма входа загружалась до логина.
  Все API, кроме `/*api/version`, `/*api/auth/session` и `/*api/auth/login`,
  остаются защищёнными.


## [0.4.29] — 2026-12-23

### Добавлено
- Вместо браузерного Basic-окна — форма входа на странице с полями «Логин»
  и «Пароль», cookie-сессией (HttpOnly, SameSite=Lax, 12 ч) и кнопкой «Выйти».
  API: `POST /api/auth/login`, `POST /api/auth/logout`, `GET /api/auth/session`.
  Basic/Bearer и публичные healthcheck-эндпоинты сохранены для совместимости.


## [0.4.28] — 2026-12-23

### Исправления
- Назначение камеры в группу больше не возвращает 400: `orderedGroupNames()`
  всегда читает текущий список групп, а не закешированную пустую функцию.


## [0.4.27] — 2026-12-23

### Исправления
- Сохранение после перетаскивания групп больше не возвращает 400:
  панель групп перерисовывается без потери текущего порядка, а порядок групп
  берётся из актуального DOM.


## [0.4.26] — 2026-12-23

### Добавлено
- Порядок групп камер можно менять перетаскиванием в режиме редактирования:
  за заголовки секций на странице «Камеры» или за элементы в панели групп.
  Порядок сохраняется в `/api/settings/camera-groups` и применяется при
  отображении (вместо сортировки по алфавиту).


## [0.4.25] — 2026-12-23

### Добавлено
- Заглушка «Нет изображения с камеры» (`/assets/no-signal.svg`) для всех
  мест вывода изображений и видео камер: превью на дашборде, кадр по запросу,
  страница камеры и редактор масок, birdseye, события, персоны, мультивью,
  плеер записей. При ошибке загрузки изображение подменяется заглушкой,
  для видео используется `poster`.


## [0.4.24] — 2026-12-23

### Добавлено
- Группы камер: `GET/PUT /api/settings/camera-groups` (список групп и
  соответствие камера → группа в SQLite). На странице «Камеры» в режиме
  редактирования можно создавать/удалять группы и выбирать группу для каждой
  камеры; включённые камеры отображаются отдельными секциями по группам,
  камеры без группы — в секции «Без группы».


## [0.4.23] — 2026-12-23

### Исправления
- Сохранение порядка камер: `orderedNames()` теперь включает карточки выключенных
  камер из отдельного блока, а не только видимые и отсутствующие в DOM.


## [0.4.22] — 2026-12-22

### Исправления
- Сохранение порядка камер в UI больше не возвращает 400: `GET /api/settings/camera-order`
  отдаёт список всех настроенных камер в поле `all` (включая выключенные и удалённые),
  а UI дополняет им порядок видимых карточек перед `PUT`.

## [0.4.7] — 2026-12-21

### Безопасность и исправления (аудит, релиз 0.4.6–0.4.7)
- `/api/config` теперь вырезает секреты (пароли/токены) из YAML.
- Исправлен редактор конфига в UI: путь конфига передаётся в обычный runner.
- HTTP Range `bytes=-n` теперь отдаёт последние n байт (RFC 7233).
- Watchdog не убивает чужой процесс при переиспользовании PID.
- Конфиг-запись сериализуется мьютексом, уникальные backup/temp имена.
- Удаление события каскадно чистит review и эмбеддинги.
- Constant-time сравнение учётных данных в auth.

### Производительность
- Log/persons API: один SQL-запрос вместо N×M / N+1.
- `embed_text` и sidecar-ответы: spawn_blocking и лимит 1 MiB.
- Параметр `height` для ffmpeg ограничен; ffmpeg-процессы имеют таймаут.
- Инициализация схемы БД защищена от гонки concurrent open.

### Добавлено
- Кнопка «Перезапустить Strazh» на странице «Система»: `POST /api/system/restart`
  через Docker Engine API (opt-in, `STRAZH_RESTART_SOCK`), позволяет применять
  включение/выключение камер, записи и распознавания без SSH.
- M14.9: выключение/включение и удаление камер в режиме редактирования;
  выключенные показываются отдельным блоком, состояние в SQLite, Runner
  пропускает отключённые/удалённые камеры.
- M14.8: редактирование камер на вкладке «Камеры» — drag&drop и переименование
  в одном режиме по кнопке «Редактировать камеры», сохранение через
  `/api/settings/camera-order` и `/api/settings/camera-names`.
  Кнопка темы и версия прижаты к правому краю хедера.
- M14.7: галерея персон — крупная обложка, фильтр known/unknown и по числу
  силуэтов, массовое подтверждение/удаление выбранных персон.
- M14.3: PWA — web manifest и service worker с офлайн-оболочкой UI
  (API и медиа всегда live), установка как standalone-приложения.
- M14.4: переключатель светлой/тёмной темы в topbar, выбор сохраняется
  в localStorage; переменные светлой темы и адаптация текстовых панелей.
- M13.5: Telegram-уведомления о персоне включают GenAI-описание события
  из `data.genai` (HTML-экранирование, graceful fallback без описания).
- M13.6: конфиг-редактор — `PUT /api/config` валидирует YAML, пишет бэкап
  `<config>.bak-<ts>` и сохраняет atomically; textarea на странице «Система».
  Изменения применяются после перезапуска.
- M13.4: транскрипция аудио — `transcription:` HTTP-сайдкар (Whisper/
  sherpa-onnx), PCM завершённого аудиособытия → `events.data.transcript`,
  отображение в UI и индексация текста в семантическом поиске (docs/73).
- M13.1: встроенная аутентификация API — `auth:` (basic auth и Bearer-токен),
  по умолчанию выключена. Тесты: disabled/basic/token/wrong-password.
- M13.2: HTTP Range для `clip.mp4` (206/416, `Accept-Ranges`, `Content-Range`);
  аудио сохраняется при remuxe `-c copy`, если есть в сегментах.
- M13.9: страница «Мультивью» — до 9 камер одновременно (Live или архив за
  период), синхронное play/pause/seek, ZIP-скачивание клипов
  (`GET /api/vod/download`), docs/71.
- Индивидуальный срок хранения архива по камерам: API
  `GET/PUT /api/settings/retention/cameras`, поля в UI «Хранение архивов»,
  clean-up учитывает переопределения (пусто = общий срок).
- M13.3: Birdseye — мозаика кадров всех камер (1 fps), API
  `/api/birdseye/latest.jpg` и `/api/birdseye/info`, панель на дашборде с
  переключателем и автообновлением (`--birdseye-dir`, `STRAZH_BIRDSEYE_DIR`).
- Хранение архивов в UI: срок хранения (дни) и оценка размера архива
  за день по выбранным камерам, `GET/PUT /api/settings/retention`, приоритет
  над env, clean-up раз в час с учётом days/max_bytes.
- Настройки записи в UI: выбор камер для записи на странице «Система»,
  API `GET/PUT /api/settings/record-cameras` (приоритет над env, применяется
  при перезапуске камер).
- Системная страница: CPU/RAM/диск с архивами в `/api/stats.system`,
  обновляется только блок «Ресурсы хоста» каждые 5 с — поля настроек больше
  не сбрасываются при автообновлении. Добавлен разбор потребления по контейнерам
  (CPU/RAM из cgroup хоста, имена из `config.v2.json`); требует read-only
  монтов `/sys/fs/cgroup` и `/var/lib/docker/containers`.
- Запись только по выбранным камерам: `--record-camera` / `STRAZH_RECORD_CAMERAS`
  (пусто — все). Позволяет избежать аномального расхода диска на motion-камерах.

## [0.2.1] — 2026-12-19

- Multiarch-образы (linux/amd64 + linux/arm64) публикуются автоматически по
  каждому тегу `v*` в GHCR (`ghcr.io/serjsivkov/strazh`) и Docker Hub
  (`serjsivkov/strazh`). Нативные сборки через `ubuntu-24.04-arm`.
  Секреты Docker Hub передаются через GitHub Actions Secrets.

## [0.2.0] — 2026-12-19

Первый публичный релиз на GitHub/GHCR: весь M11 (LPR, аудио, GenAI,
семантический поиск, motion tuner), FaceNet вместо ArcFace, обновлённые README
и инструкции по запуску готового образа.

### Исправлено
- Фото персон открываются в модалке события (как на странице камеры), а не
  в новой вкладке; карточки событий показывают снапшот целиком (`contain`);
  подсказка для поля `model:value`. Обновлённый UI задеплоен на
  https://strazh.example.com/ 2026-12-19.

### Изменено
- Прод переключён с ArcFace R50 (512-d, 167 МБ) на FaceNet small ONNX
  (128-d, 88 МБ): latency эмбеддинга 2431 мс → 343 мс (**7.1×**) при том же
  качестве разделения лиц (docs/48). Изменены только env образа, код уже
  поддерживал `EmbeddingSpec::facenet()`.

### Добавлено
- M11.5: motion tuner — ползунки threshold/contour_area/frame_height/frame_alpha
  и редактор масок (полигоны) на странице камеры; оверрайды хранятся в SQLite
  (`motion_config`), API `GET/PATCH/DELETE /api/cameras/{cam}/motion`, применяются
  при старте камеры.
- M11.7: семантический поиск — `semantic_search:` HTTP-сайдкар для эмбеддингов,
  таблица `event_embeddings` в SQLite, `GET /api/events/search?q=...` с косинусным
  ранжированием, строка поиска и бейдж similarity на странице «События».
- M11.6: кластеризация LPR по кадрам события (лучший/наиболее частый номер),
  фильтр `lpr.format` regex, аудио-классификация через `audio.classifier_url`
  (HTTP-сайдкар), GenAI-обогащение через `genai.url` (описание в `data.genai`).
- LPR, этап 2 (ADR-0015): `strazh-lpr` — инференс YOLOv9 детектора номеров +
  PaddleOCR recognition (ORT load-dynamic), `lpr:` параметры Frigate
  (`min_area`, `detection_threshold`, `recognition_threshold`, `known_plates`,
  `match_distance`), подключение к events при детекции машин → `recognized_license_plate`
  и `sub_label` для известных номеров. Модели скачиваются в `/models/lpr` (не в git).
- Аудиодетекция, этап 1 (ADR-0016): crate `strazh-audio`, FFmpeg PCM (16 кГц,
  s16le), RMS/dBFS и gating по громкости, `audio:` конфиг (глобальный и
  per-camera), events `sound` в Events/MQTT/WS/UI с полями rms/dbfs. Классы
  (bark/speech) — после появления ONNX-совместимой модели.
- LPR, этап 1 (ADR-0015): конфиг `lpr:`, колонка `recognized_license_plate`
  в events, поле в Events API/MQTT/UI, `PATCH /api/events/{id}/plate` и фильтр
  `GET /api/events?plate=...`. Инференс (детектор+OCR) — после появления моделей.
- Custom classification: атрибуты событий через `PATCH /api/events/{id}/attributes`.
- Галерея фото персон и пояснение группировки по силуэту.
- Telegram-уведомления по выбранным персонам (ADR-0014, `telegram:` + `STRAZH_TELEGRAM_TOKEN`).
- Текстовый лог обнаружений (`/api/log`, `/#/log`): кто/камера/время,
  фильтры по персоне и камере кликом по строке.
- Review status (`PATCH /api/events/{id}/review`) и таймлайн (`GET /api/timeline`).
- Per-camera detector selection (`camera.detect.detector`, ADR-0013).
- Person identity: автосоздание персон для неизвестных лиц, слияние
  событий по эмбеддингу, подтверждение/переименование, ручное
  добавление/удаление событий, отдельный раздел «Персоны» в UI (ADR-0012).
- Массовые операции над событиями: `PATCH /api/events/bulk/false_positive`,
  `POST /api/events/bulk/delete`; чекбоксы и панель действий в UI.
- Пагинация событий (`limit`/`offset`) на страницах «События» и камеры.
- Фильтр событий по периоду: 24 часа / 7 дней / 30 дней / свой диапазон
  (поля «с» и «по”); параметры `after`/`before` применяются и к списку,
  и к сводке.
- `/api/events/summary` — сводка по дням и лейблам.
- Иконка Strazh (favicon) во вкладке браузера и в шапке.
- Защита от пустых сегментов записи (копирование только завершённых).

## [0.1.0] — 2026-12-18

Первая публичная версия: ядро NVR на Rust, совместимое с конфигом и
раскладкой записей Frigate.

### Добавлено

**Захват и детекция**
- FFmpeg-захват: режимы `full` / `keyframe` (`-skip_frame nokey`),
  supervisor с backoff и watchdog, hwaccel (VAAPI/QSV/NVDEC/VideoToolbox).
- Motion: downscale, SIMD diff/threshold/dilation, маски, калибровка,
  lightning guard, debug dump (PGM+JSON).
- Детекция: регионы Frigate с 8×8 grid (фикс удвоения размера из 0.19),
  tensor prep YUV→RGB, NMS/фильтры, бэкенды tract, ONNX Runtime
  (load-dynamic), OpenVINO, sidecar для Coral/Hailo/DeepX.
- Отдельная частота инференса `detect.detect_fps` (capture остаётся 5 fps).

**Трекинг и события**
- IOU-трекер + velocity prediction, стационарные объекты, зоны,
  inertia/loitering.
- Жизненный цикл событий, merge window, JPEG-снапшоты, MQTT
  (`strazh/...`, настраиваемый `topic_prefix`).
- SQLite-индекс событий, удаление одного и нескольких событий.

**Запись и воспроизведение**
- Сегменты в раскладке Frigate, SQLite-индекс, retention/disk guard.
- clip.mp4, VOD/HLS (hls.js), preview-кадры 1 fps.
- Массовая отметка «ложное» и массовое удаление.

**API и интерфейс**
- axum: version/config/stats, cameras, recordings summary/snapshot,
  preview, events, VOD, WebSocket `/ws`.
- SPA без сборщика: камеры, события, записи, система; тёмная тема,
  live через go2rtc/HLS.

**Инфраструктура**
- Docker-образ (Rust + OpenVINO + ONNX Runtime + ffmpeg), compose.
- HTTPS через k3s Traefik + Let's Encrypt, basic auth.
- CI: fmt/clippy/test; ADR в `architecture/`, документация в `docs/`.
- Двуязычный README: `README.md` (RU, по умолчанию), `README.en.md` (EN).

### Изменено
- MQTT-префикс по умолчанию — `strazh` (для совместимости с Frigate
  достаточно `topic_prefix: frigate`).
- Проект переименован из `nvr-core` в **Strazh**; каталог —
  `<project-root>`.

### Производительность (тестовый хост, 6 vCPU)
- 3 motion-only камеры: 100.6% → 19.2% CPU (**5.24× меньше**).
- Motion 180p: 3.1 → 1.5 мс/кадр (**~2× быстрее**).
- 4 detect-камеры: 187% → 80% CPU с `detect_fps: 2` (**2.3× меньше**).
- Лица: ArcFace R50 ~4.1 с против FaceNet small ~0.65 с — ограничение,
  зафиксированное в `docs/48-face-bench.md`.

[Unreleased]: https://github.com/serjsivkov/strazh/compare/v0.4.7...HEAD
[0.4.7]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.7
[0.2.1]: https://github.com/serjsivkov/strazh/releases/tag/v0.2.1
[0.2.0]: https://github.com/serjsivkov/strazh/releases/tag/v0.2.0
[0.1.0]: https://github.com/serjsivkov/strazh/releases/tag/v0.1.0
