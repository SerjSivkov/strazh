# 57. Docker-образ (M9)

Production-образ Strazh, устроенный по аналогии с Frigate: конфиг в
`/config`, медиа в `/media/frigate`, API на `:5000`, healthcheck.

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
docker run -d --name strazh \
  --restart unless-stopped \
  -p 5000:5000 \
  -v "$PWD/config/config.yml:/config/config.yml:ro" \
  -v "$PWD/media:/media/frigate" \
  -v "$PWD/models:/models:ro" \
  -e STRAZH_DETECTOR=openvino \
  -e STRAZH_MODEL=/models/ssdlite_mobilenet_v2.xml \
  -e STRAZH_MODEL_BIN=/models/ssdlite_mobilenet_v2.bin \
  strazh/strazh:dev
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

## Ссылки

- `docker/Dockerfile`, `docker/entrypoint.sh`, `docker-compose.yml`.
- `docs/56-migration.md`.
