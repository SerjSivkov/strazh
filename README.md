# Strazh

[English](README.en.md) | **Русский**

[История изменений](CHANGELOG.md) · [План](TODO.md) · [Сравнение с Frigate](docs/60-frigate-parity.md)

NVR-сервер на Rust: захват с камер → motion → детекция → трекинг → события →
запись → REST API → веб-интерфейс. Читает конфиг и пишет записи в раскладке
Frigate, но не использует его код или процессы. Изначально создавался как
альтернатива Frigate с меньшим потреблением CPU.

> **Статус:** рабочий продукт, готов к установке на свой сервер. Большинство
> возможностей Frigate реализовано (см. [таблицу](docs/60-frigate-parity.md)).
> Модели в репозиторий не входят — скачиваются отдельно; без моделей работает
> motion-детекция и запись.

## Что умеет

- **Захват:** FFmpeg, режимы `full` и `keyframe-only` (`-skip_frame nokey`),
  hwaccel (VAAPI/QSV/NVDEC/VideoToolbox), watchdog и перезапуск.
- **Motion:** SIMD-детекция, маски-полигоны, калибровка, lightning guard.
- **Детекция:** регионы как у Frigate, NMS/фильтры, бэкенды tract-onnx,
  ONNX Runtime, OpenVINO, sidecar (Coral/Hailo/DeepX).
- **События:** трекинг IoU+velocity, зоны, stationary/loitering, снапшоты,
  review-статусы, MQTT (`strazh/...`, префикс настраивается), bulk-операции.
- **Запись:** сегменты в раскладке Frigate, SQLite-индекс, retention, clip.mp4
  с HTTP Range (перемотка) и сохранением аудиодорожки, VOD/HLS, preview-кадры 1 fps.
- **Лица и номера:** YuNet + FaceNet/ArcFace, персоны с ID и галереей фото;
  LPR (YOLOv9 + PaddleOCR) с известными номерами.
- **Расширения:** webhooks (настройка в UI, hot-apply), словарь классов и
  массовая классификация, вырезка объекта по bounding box, обучение персон по
  фото и reprocess эмбеддингов, встроенный аудиоклассификатор (bark/speech/yell), транскрипция речи (Whisper/sherpa-onnx) с
  поиском по разговорам, GenAI-описания и семантический поиск через
  опциональные HTTP-сайдкары.
- **UI:** камеры (включая Live через go2rtc, несколько `detect`-входов), события, записи, мультивью
  (до 9 камер одновременно + ZIP-скачивание), персоны, таймлайн, логи,
  система, motion tuner с редактором масок и `detect_fps`; форма входа (логин/пароль,
  cookie-сессия, роли admin/viewer), группы камер, переименование, настройка
  записи и хранения архивов, ручная очистка логов и записей, заглушка
  «нет изображения», полная локализация RU/EN.
- **Наблюдаемость и интеграции:** Prometheus `/metrics` (включая
  `strazh_sqlite_busy_total`, прогноз заполнения диска), structured JSON-логи
  (`STRAZH_LOG_FORMAT=json`, `X-Request-Id` correlation id), OpenAPI 3.0 (`/api/openapi.json`,
  `/api/v2/openapi.json`, `/api/v2/status`), webhooks (`webhooks:`,
  `X-Strazh-Secret`, фильтр `labels`), MQTT, Telegram.
- **Надёжность:** онлайн-бэкап SQLite (`strazh db backup/restore`,
  `scripts/backup-db.sh` + cron, docs/76), идемпотентный деплой
  (`scripts/redeploy_strazh.sh`), CI: fmt/clippy/test, `check-docs.sh`,
  Playwright UI smoke.
- **Docker:** multiarch amd64/arm64 образ на базе Debian, non-root (`USER strazh`),
  `read_only: true`, healthcheck через `strazh health`, пример docker-compose
  и k3s/Traefik-манифесты.

## Требования

- Linux x86_64 с Docker Engine 24+ и Compose v2 (образ содержит нативные
  библиотеки OpenVINO/ONNX Runtime; arm64 не проверялся).
- Камеры с RTSP или HLS-потоком (H.264), доступные с хоста.
- Для object detection / лиц / LPR — модель (скачивается отдельно, см. ниже).
- 4 ГБ RAM и 2+ CPU на 4–8 камер; точные цифры зависят от потока и детектора.

Модели **не лежат в git** (`models/` в `.gitignore`) и не включаются в образ.

## Быстрый старт (Docker)

Самый быстрый путь — готовый образ из GitHub Container Registry (сборка не
нужна):

```bash
mkdir -p strazh && cd strazh && mkdir -p config models media
curl -sLO https://raw.githubusercontent.com/SerjSivkov/strazh/master/config/config.example.yml
mv config.example.yml config/config.yml   # обязательно укажите свои камеры
docker run -d --name strazh --restart unless-stopped \
  -p 5000:5000 \
  -v "$PWD/config/config.yml:/config/config.yml:ro" \
  -v "$PWD/media:/media/frigate" \
  -v "$PWD/models:/models:ro" \
  serjsivkov/strazh:latest
```

Или собрать из исходников:

```bash
git clone https://github.com/SerjSivkov/strazh.git
cd strazh
cp config/config.example.yml config/config.yml   # обязательно укажите свои камеры
mkdir -p models media
docker compose up -d --build
```

### Готовый `docker-compose.yml`

Если хотите запускать через compose с готовым образом (без сборки), создайте
`docker-compose.yml` с таким содержимым:

```yaml
services:
  strazh:
    image: serjsivkov/strazh:latest        # или ghcr.io/serjsivkov/strazh:latest
    container_name: strazh
    restart: unless-stopped
    ports:
      - "5000:5000"
    volumes:
      - ./config/config.yml:/config/config.yml:ro
      - ./media:/media/frigate
      - ./models:/models:ro
    environment:
      TZ: ${TZ:-UTC}
      STRAZH_DETECTOR: ${STRAZH_DETECTOR:-none}   # none = motion без моделей
      STRAZH_RECORD: "1"
      STRAZH_RETAIN_DAYS: "3"
    shm_size: "64mb"
```

Запуск:

```bash
mkdir -p strazh && cd strazh && mkdir -p config models media
curl -sLO https://raw.githubusercontent.com/SerjSivkov/strazh/master/config/config.example.yml
mv config.example.yml config/config.yml   # обязательно укажите свои камеры
# положите docker-compose.yml из блока выше в эту папку
docker compose up -d
docker logs strazh
```

Откройте `http://localhost:5000`. Без моделей работает motion + запись —
детекция объектов выключена (`STRAZH_DETECTOR=none`).

Проверка:

```bash
curl http://localhost:5000/api/version
docker logs strazh
```

### Включить детекцию объектов

```bash
./scripts/download-models.sh detector            # OpenVINO SSD (XML+BIN)
STRAZH_DETECTOR=openvino docker compose up -d
```

Другие варианты: `yolo`, `face`, `lpr`, `all` — см. `./scripts/download-models.sh`.
`STRAZH_MODELS_DIR` задаёт каталог загрузки для `download-models.sh`; контейнер читает модели из `/models` (при необходимости смонтируйте его отдельно).

### Локальная сборка

```bash
cargo build --release --features openvino,ort-dynamic
./target/release/strazh validate --config config/config.yml
./target/release/strazh run --config config/config.yml \
  --record-dir /tmp/cache --recordings-dir /tmp/recordings \
  --api-addr 127.0.0.1:5000
```

## Конфигурация: что в YAML, что в БД

С `0.4.44` **канонический источник правды — SQLite** (`config` table в
`strazh.db`, [ADR-0017](architecture/adr-0017-sqlite-runtime-config.md)):
камеры, группы, имена, порядок, флаги и пороги хранятся в БД и применяются
без рестарта процесса. YAML `/config/config.yml` **опционален** — используется
для первичного импорта (`strazh config import`) и как резервный адаптер
(`docker/entrypoint.sh` передаёт `--config` только если файл существует).
В нём задаются базовые вещи:

- `cameras:` — список камер, URL streams (`input:` или `ffmpeg.inputs:`),
  `detect` (fps, width/height, detector), `motion`, `record`, `objects`, `zones`;
- `auth:` — логин/пароль для входа в UI;
- `detectors:`, `mqtt:`, `telegram:`, `genai:`, `semantic_search:`, `lpr:`,
  `audio:`, `transcription:`, `face_recognition:` — опциональные интеграции.

Через UI в канонический конфиг SQLite сохраняются: добавление/удаление
камер, названия и группы, порядок отображения, включение/выключение,
запись на диск и распознавание, срок хранения архивов (общий и по камерам),
motion-маски и пороги. Экспорт/импорт настроек — `/api/settings/export|import`.
Секреты (`auth.password`, `mqtt.password`, `telegram.bot_token`) задаются
через env (`STRAZH_ADMIN_PASSWORD`, `STRAZH_MQTT_PASSWORD`,
`STRAZH_TELEGRAM_TOKEN`) или `!env VAR` и не попадают в канонический JSON.

Минимальный пример `/config/config.yml` (полный — в
[config/config.example.yml](config/config.example.yml)):

```yaml
auth:
  enabled: true
  user: admin
  password: change-me          # не коммитьте в git

mqtt:
  enabled: false

cameras:
  cam_1:
    friendly_name: "Подъезд 1"
    enabled: true
    input: "rtsp://user:password@192.168.1.10:554/stream"
    detect:
      enabled: false           # без моделей работает motion + запись
      fps: 5
      width: 1280
      height: 720
    record:
      enabled: true
```

> Важно: флаги в `config.yml` (`enabled: true`, `record.enabled: true`) задают
> *возможность* записи, а реальная запись на диск дополнительно управляется
> флагами в UI («Настройки записи на диск» на странице «Система» или кнопка
> «Включить запись» на странице камеры) и списком `/api/settings/record-cameras`.
> Бейдж `record` на карточке камеры показывает итоговое состояние.

## Безопасность

С `0.4.29` в веб-интерфейсе **форма входа**: поля «Логин» и «Пароль» на
странице, HttpOnly cookie-сессия (`SameSite=Lax`, 12 часов), кнопка «Выйти».
С `0.4.37` — пользователи с ролями `admin`/`viewer` (PBKDF2-HMAC-SHA256 в
SQLite), `X-CSRF-Token` на мутации из cookie, проверка `Origin`, rate limit
логина (10 попыток / 5 мин) и журнал `auth_log`. Пользователи и смена пароля
управляются на вкладке «Пользователи» страницы «Система»; перезапуск сервиса
и управление пользователями доступны только `admin`. Включите auth:

```yaml
auth:
  enabled: true
  user: admin
  password: change-me          # держите вне git
  # token: change-me-too       # опционально: Authorization: Bearer <token> для API
```

По умолчанию `auth.enabled: false` (обратная совместимость). Если аутентификация
выключена, **не публикуйте порт 5000 напрямую** — закройте его reverse proxy
или firewall. Для API-клиентов по-прежнему принимаются `Authorization: Bearer`
и HTTP Basic, но браузеру `WWW-Authenticate: Basic` не отправляется, поэтому
нативное окно логина не всплывает.

Секреты (`auth.password`, `auth.token`, `mqtt.password`, `telegram.bot_token`)
не коммитьте: держите `config.yml` вне git с правами `600` или задавайте их
через переменные окружения на reverse proxy. Поддерживаются `!env VAR` в YAML и переменные окружения
`STRAZH_ADMIN_PASSWORD`, `STRAZH_ADMIN_USER`, `STRAZH_TELEGRAM_TOKEN`,
`STRAZH_MQTT_PASSWORD` (имеют приоритет над файлом и не попадают в БД).
`POST /api/system/restart` по умолчанию выключен и включается только при
`STRAZH_RESTART_SOCK` (монт `docker.sock`) и `STRAZH_CONTAINER_NAME`;
`STRAZH_RESTART_ENABLED=0` принудительно отключает его. С `0.9.0` метрики
доступны и по `/api/status/metrics` под авторизацией; `STRAZH_METRICS_AUTH=1`
закрывает публичный `/metrics` (рекомендуется при включённом auth). С `0.8.0` все ответы
содержат security headers (CSP, `X-Content-Type-Options`, `X-Frame-Options`,
`Referrer-Policy`), лимит тела запроса 16 МиБ и защиту путей камер от `.`/`..`;admin-кнопки скрыты для роли `viewer`.
Если Traefik стоит перед Strazh, не вешайте на ingress `basicAuth` middleware —
он перехватывает запросы раньше формы входа (пример настройки:
[docs/58-traefik.md](docs/58-traefik.md)).

## Устранение неполадок

| Симптом | Что проверить |
| --- | --- |
| `OpenVINO model not found` в логах | запустите `./scripts/download-models.sh detector` или верните `STRAZH_DETECTOR=none` |
| Камера не подключается | URL из конфига доступен с хоста? `docker logs strazh`, `ffmpeg -i <url>` |
| Нет событий | детектор выключен или ночь/нет движения; проверьте `/api/stats` |
| Порт 5000 занят | измените mapping в `docker-compose.yml` |
| Нет записи | проверьте `--record-dir`/`STRAZH_RECORD`, свободное место и флаги записи на странице «Система» / камеры |

Для отладки движения: `--debug-dir` (PGM+JSON кадры), см. docs/53.

## Сравнение с Frigate

Замеры на одном хосте (6 vCPU), Frigate 0.18.3 и Strazh рядом. Абсолютные
значения зависят от нагрузки; важны отношения.

| Сценарий | Frigate | Strazh | Итог |
| --- | ---: | ---: | --- |
| 3 motion-only камеры, CPU | 100.6% | 19.2% | **5.24× меньше** |
| Motion, 180p | 3.1 мс | 1.5 мс | ~2× быстрее |
| 13 камер, CPU контейнера | ~405% (9 активных) | ~168% (13 активных) | **~2.4× меньше** |
| Эмбеддинг лица | 0.65 с (FaceNet small) | 0.34 с (FaceNet ONNX) | сопоставимо |

Раньше Strazh использовал ArcFace R50 (2.4 с на эмбеддинг); сейчас прод
переведён на FaceNet small ONNX — **7.1× быстрее** при том же качестве
(подробности: [docs/48-face-bench.md](docs/48-face-bench.md)).

Подробные методики: [docs/54](docs/54-motion-bench.md),
[docs/68](docs/68-load-all-cameras.md), [docs/10](docs/10-server-baseline.md).

## Интерфейс

- **Камеры** — сетка по группам с preview 1 fps, Live (go2rtc), motion tuner и
  маски; drag&drop порядка камер и групп, переименование, кадр по запросу,
  заглушка «нет изображения», кнопки записи/распознавания/включения.
- **События** — фильтры (камера/label/номер/период), быстрые фильтры
  «Сегодня» / «7 дней», экспорт CSV, пресеты фильтров, массовые операции, семантический поиск,
  карточка со снапшотом и клипом.
- **Записи** — сводка по дням/часам, HLS-плеер, ручная очистка за период, ZIP-экспорт клипов,
  Telegram digest, экспорт preview timelapse MP4.
- **Мультивью** — до 9 камер (Live/архив), синхронное управление, ZIP-выгрузка.
- **Персоны** — известные/неизвестные лица, фото, ручная корректировка.
- **Таймлайн / Логи / Система** — review-статусы, текстовые сводки, метрики
  хоста и контейнеров, прогноз заполнения диска, вкладки «Обзор / Запись /
  Архив / Пользователи / API и конфиг», индикатор здоровья камер и перезапуск
  отдельной камеры, мастер первого запуска, добавление камеры из UI,
  экспорт/импорт настроек, экспорт YAML, график активности камер за 24 ч, редактор конфига, кнопка перезапуска Strazh.

## Архитектура

| Crate | Назначение |
| --- | --- |
| `strazh-core` | конфиг, кадры, пул буферов |
| `strazh-capture` | FFmpeg → rawvideo, keyframe, hwaccel, запись |
| `strazh-motion` | motion-детектор, маски, debug dump |
| `strazh-detect` | регионы, tensor prep, NMS, tract/ORT/OpenVINO/sidecar |
| `strazh-track` | трекер, зоны, loitering |
| `strazh-events` | события, снапшоты, MQTT, GenAI, семантика |
| `strazh-record` | сегменты, SQLite, retention, VOD, preview |
| `strazh-api` | axum API, WebSocket, SPA |
| `strazh-face` / `strazh-lpr` / `strazh-audio` | лица, номера, звук |
| `strazh-cli` | бинари `strazh`, `strazh-bench` |

Решения: [architecture/](architecture/), обзор — [docs/04-architecture.md](docs/04-architecture.md).

## Документация

- [docs/](docs/) — 76 документов: бенчмарки, API, конфиг, деплой, UI, бэкап ([docs/76](docs/76-backup-restore.md)).
- [docs/57-docker.md](docs/57-docker.md) — Docker.
- [docs/58-traefik.md](docs/58-traefik.md) — HTTPS через Traefik.
- [docs/60-frigate-parity.md](docs/60-frigate-parity.md) — что реализовано.
- [TODO.md](TODO.md) — план и статус этапов.

## Лицензия

MIT. Идеи и алгоритмы Frigate переиспользованы с указанием источника.
«Frigate» — товарный знак Frigate, Inc.; Strazh с ним не аффилирован.
