# 57. Docker-образ (M9)

> Раздел «M9.1: параллельный запуск» ниже — исторический протокол
> сравнения с Frigate; текущий прод работает только на Strazh.


Production-образ Strazh, устроенный по аналогии с Frigate: конфиг в
`/config`, медиа в `/media/frigate`, API на `:5000`, healthcheck.

## Быстрый старт (без моделей)

Motion-детекция работает без моделей — достаточно камер:

```bash
cp config/config.example.yml config/config.yml   # обязательно поправьте камеры
mkdir -p models media
docker compose up -d --build
```

По умолчанию `STRAZH_DETECTOR=none` — объекты не распознаются, но движение
детектируется, запись и события работают. Откройте `http://localhost:5000`.

### Включение детекции объектов

Модели не лежат в репозитории (`models/` в `.gitignore`). Загрузите публичную
модель и включите детектор:

```bash
./scripts/download-models.sh detector      # OpenVINO SSD XML+BIN
STRAZH_DETECTOR=openvino docker compose up -d
```

Варианты: `detector` (OpenVINO SSD), `yolo` (YOLOv8n ONNX), `face`
(YuNet + FaceNet), `lpr` (YOLOv9 + PaddleOCR), `all`. Путь меняется через
`STRAZH_MODELS_DIR`.

## Сборка

```bash
docker build -f docker/Dockerfile -t strazh/strazh:dev .
```

Или через compose (см. `docker-compose.yml`):

```bash
mkdir -p models media
cp config/config.example.yml config/config.yml
docker compose up -d --build
```

Аргументы сборки:

| Аргумент | По умолчанию | Назначение |
| --- | --- | --- |
| `RUST_VERSION` | `1.96` | базовый образ сборки |
| `STRAZH_FEATURES` | `openvino,ort-dynamic` | cargo features |
| `CARGO_BUILD_JOBS` | `2` | параллелизм сборки |
| `OPENVINO_VERSION` | `2025.4.1` | версия wheel для runtime-библиотек |
| `ONNXRUNTIME_VERSION` | `1.24.4` | версия ONNX Runtime |

Образ собирается в два слоя зависимостей: Rust-бинарь и runtime-библиотеки
OpenVINO/ONNX Runtime из PyPI (бинарник использует `runtime-linking`, ему
нужны только `.so`). `ffmpeg` ставится из Debian bookworm.

## Запуск

```bash
# Motion-only (no models required)
docker run -d --name strazh \
  --restart unless-stopped \
  -p 5000:5000 \
  -v "$PWD/config/config.yml:/config/config.yml:ro" \
  -v "$PWD/media:/media/frigate" \
  -v "$PWD/models:/models:ro" \
  strazh/strazh:dev

# With object detection (after ./scripts/download-models.sh detector):
# add -e STRAZH_DETECTOR=openvino -e STRAZH_MODEL=/models/ssdlite_mobilenet_v2.xml \
#      -e STRAZH_MODEL_BIN=/models/ssdlite_mobilenet_v2.bin
```

Проверка:

```bash
curl -s http://127.0.0.1:5000/api/version
curl -s http://127.0.0.1:5000/api/stats
```

## Переменные окружения

| Переменная | По умолчанию | Назначение |
| --- | --- | --- |
| `STRAZH_CONFIG` | `/config/config.yml` | путь к конфигу |
| `STRAZH_CAMERAS` | все | список камер через запятую |
| `STRAZH_DETECTOR` | `none` | `openvino`, `ort`, `onnx`, `none` |
| `STRAZH_MODEL` | `/models/ssdlite_mobilenet_v2.xml` | модель детектора |
| `STRAZH_MODEL_BIN` | `/models/ssdlite_mobilenet_v2.bin` | веса OpenVINO |
| `STRAZH_OPENVINO_DEVICE` | `CPU` | `CPU`/`GPU`/`NPU` |
| `STRAZH_CONFIDENCE` | `0.4` | порог детектора |
| `STRAZH_MAX_REGIONS` | `2` | регионов на кадр |
| `STRAZH_RECORD` | `1` | `0` — без записи (параллельный запуск) |
| `STRAZH_RECORD_CAMERAS` | `""` | камеры через запятую, которые записываются; пусто — все |
| `STRAZH_RETAIN_DAYS` | `3` | retention записей |
| `STRAZH_API_ADDR` | `0.0.0.0:5000` | адрес API |
| `STRAZH_FACES` | `0` | `1` — включить лица |
| `STRAZH_FACE_MODEL` | `/models/facedet.onnx` | YuNet |
| `STRAZH_FACE_EMBEDDING` | `/models/facenet.onnx` | эмбеддинг |
| `TZ` | `UTC` | локальное время в индексе записей |

Дополнительные флаги можно передать после образа:

```bash
docker run ... strazh/strazh:dev --camera camera-1 --duration 300
```

## Ограничение записи по камерам

По умолчанию записываются **все** камеры — на наборе из 13 камер это дало
аномальный расход (~715 ГБ/сутки) и DiskPressure у k3s. Чтобы записывать только
нужные камеры, задайте `STRAZH_RECORD_CAMERAS` (список через запятую):

```bash
STRAZH_RECORD_CAMERAS="camera-1,camera-2" docker compose up -d
```

Или через CLI (флаг повторяемый):

```bash
strazh run --config config.yml --record-dir /tmp/cache \
  --record-camera camera-1 --record-camera camera-2
```

Пустой список = все камеры (обратная совместимость). Камеры не из списка
продолжают детектировать событие и отдавать live/preview, но сегменты не
пишут. Полностью отключить запись можно `STRAZH_RECORD=0`.

## Каталоги

| Путь | Содержимое |
| --- | --- |
| `/config` | `config.yml` (ro) |
| `/media/frigate/recordings` | сегменты в раскладке Frigate |
| `/media/frigate/strazh/strazh.db` | SQLite-индекс |
| `/media/frigate/strazh/snapshots` | JPEG событий |
| `/media/frigate/strazh/faces` | обучающие фото + `faces.db` |
| `/tmp/cache` | сегменты до переноса, preview, VOD |

## Модель детектора

OpenVINO-модель не входит в образ (лицензии/размер). Один раз скопировать
из существующего Frigate:

```bash
docker cp frigate:/openvino-model/. ./models/
```

Без модели запускается motion-only (`STRAZH_DETECTOR=none`). Для
`STRAZH_DETECTOR=ort` нужен `yolov8n.onnx` в `/models` (лицензия
Ultralytics — AGPL, проверьте совместимость).

## Отличия от Frigate-образа

- Нет встроенного go2rtc/nginx/UI: только ядро и API.
- Нет `shm`-кольца: кадры идут через pipe дочернего ffmpeg.
- Модель OpenVINO монтируется, а не собирается в образе.
- `ffmpeg` — Debian 5.1; для hwaccel нужен проброс `/dev/dri` (docs/55).
- Образ `linux/amd64`; на arm64 проверяйте наличие wheel OpenVINO.

## Порты

- внутри контейнера API слушает `5000` (`STRAZH_API_ADDR`);
- на хосте в production-запуске опубликован **5001** (`-p 5001:5000`).

Для `https://strazh.example.com/` нужен reverse proxy с TLS (в образе
TLS нет): nginx/Traefik должен проксировать на `http://<host>:5001`.
DNS A-запись указывает либо на этот хост (тогда прокси ставится здесь),
либо на существующий ingress, который проксирует на `203.0.113.10:5001`.
Включите `auth:` в конфиге (форма входа, cookie-сессия + CSRF, роли
`admin`/`viewer`) или закройте порт reverse proxy/firewall; не вешайте
`basicAuth` на ingress Traefik (docs/58).

## M9.1: параллельный запуск

```bash
docker run --rm --name strazh-parallel \
  -p 5001:5000 \
  -v "$PWD/config/config.yml:/config/config.yml:ro" \
  -v "$PWD/media:/media/frigate" \
  -v "$PWD/models:/models:ro" \
  -e STRAZH_CAMERAS=camera-1,camera-2 \
  -e STRAZH_RECORD=0 \
  -e STRAZH_DETECTOR=openvino \
  strazh/strazh:dev --duration 900
```

Frigate продолжает работать; Strazh читает те же HLS-потоки, ничего не
пишет. Сравнить `/api/stats`, события и CPU (`docker stats`).

## Проверка M9.1 (параллельный запуск)

Образ `strazh/strazh:dev` собран на тестовом хосте и запущен рядом
с Frigate на двух камерах: `gcom_00000034` (detect, 5 fps) и
`gcom_00000080` (motion-only, keyframe 1 fps), `STRAZH_RECORD=0`,
OpenVINO, `max_regions=1`.

Прогон ~7 минут (остановлен после проверки):

- контейнер `healthy`, `restarts=0`, exit code 0;
- `/api/version` → `{"service":"strazh","version":"0.4.49"}`;
- камера 34: 2153 кадра, 282 детекции, 13 событий, 13 снапшотов;
- камера 80: `capture_fps≈0.96`, keyframe-режим;
- CPU контейнера **74–97%** (2 камеры), RSS 285–296 MiB;
- Frigate для тех же камер: `ffmpeg_cpu` 12.1% + 31.0% (без детектора).

Повторный прогон с `--duration 120` завершился сам: `exited 0`,
`restarts=0` (дополнительные аргументы после образа передаются в `strazh`).

Инфраструктура и API работают. Основная стоимость — OpenVINO-инференс на
5 fps; перед cutover нужен тюнинг (частота детекции, регионы, модель) или
сравнение с CPU-детектором Frigate. Cutover (M9.2) — только после этого.

## Ссылки

- `docker/Dockerfile`, `docker/entrypoint.sh`, `docker-compose.yml`.
- `docs/56-migration.md`.

## M21.1 — Не-root контейнер и read-only rootfs

Образ запускается от пользователя `strazh` (`uid:gid = 1000:1000`),
`rootfs` монтируется только на чтение; для временных файлов (`/tmp`, `/run`)
выделены `tmpfs`, заданы `no-new-privileges:true`, `pids_limit: 512`,
`mem_limit: 4g`, `shm_size: 64mb`.

Для bind-монтов на хосте выставьте владельца `1000:1000`:

```bash
sudo chown -R 1000:1000 /opt/strazh/media /opt/nvr/media /tmp/strazh-docker/models
```

Если конфиг смонтирован `:ro`, редактор конфига через UI (`PUT /api/config`)
не сможет записать его — используйте канонический конфиг в SQLite
(`/api/config/canonical`) и уберите монт YAML.

## M21.2 — Меньше runtime-слой

Из runtime-образа удалён `curl`: healthcheck использует встроенную команду
`strazh health` (GET `/api/version` с таймаутом 3 с). `ca-certificates`
оставлен — он нужен для TLS в webhooks, Telegram, GenAI и semantic search.
