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
- **Расширения:** аудиодетекция, транскрипция речи (Whisper/sherpa-onnx) с
  поиском по разговорам, GenAI-описания и семантический поиск через
  опциональные HTTP-сайдкары.
- **UI:** камеры (включая Live через go2rtc), события, записи, мультивью
  (до 9 камер одновременно + ZIP-скачивание), персоны, таймлайн, логи,
  система, motion tuner с редактором масок.
- **Docker:** образ на базе Debian, API на `:5000`, healthcheck, пример
  docker-compose и k3s/Traefik-манифесты.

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
`docker-compose.yml` со таким содержимым:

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
Путь к моделям меняется через `STRAZH_MODELS_DIR`.

### Локальная сборка

```bash
cargo build --release --features openvino,ort-dynamic
./target/release/strazh validate --config config/config.yml
./target/release/strazh run --config config/config.yml \
  --record-dir /tmp/cache --recordings-dir /tmp/recordings \
  --api-addr 127.0.0.1:5000
```

## Безопасность

С versions 0.2.1 в API есть **встроенная аутентификация** (basic auth и/или
Bearer-токен). По умолчанию выключена для обратной совместимости. Включите её
в `config.yml`:

```yaml
auth:
  enabled: true
  user: admin
  password: change-me
  # token: change-me-too   # или Authorization: Bearer <token>
```

Если аутентификация выключена — не публикуйте порт 5000 наружу, закройте его
reverse proxy с basic auth или firewall (пример: [docs/58-traefik.md](docs/58-traefik.md)).
Секреты (MQTT-пароль, Telegram token) не коммитьте: держите `config.yml` вне git
или используйте переменные окружения. `!env`-тег в YAML **не поддерживается**.

## Устранение неполадок

| Симптом | Что проверить |
| --- | --- |
| `OpenVINO model not found` в логах | запустите `./scripts/download-models.sh detector` или верните `STRAZH_DETECTOR=none` |
| Камера не подключается | URL из конфига доступен с хоста? `docker logs strazh`, `ffmpeg -i <url>` |
| Нет событий | детектор выключен или ночь/нет движения; проверьте `/api/stats` |
| Порт 5000 занят | измените mapping в `docker-compose.yml` |
| Нет записи | проверьте `--record-dir`/`STRAZH_RECORD` и свободное место |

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

- **Камеры** — сетка с preview 1 fps, Live (go2rtc), motion tuner и маски.
- **События** — фильтры (камера/label/номер/период), массовые операции,
  семантический поиск, карточка со снапшотом и клипом.
- **Записи** — сводка по дням/часам, HLS-плеер.
- **Персоны** — известные/неизвестные лица, фото, ручная корректировка.
- **Таймлайн / Логи / Система** — review-статусы, текстовые сводки, метрики.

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

- [docs/](docs/) — 68 документов: бенчмарки, API, конфиг, деплой, UI.
- [docs/57-docker.md](docs/57-docker.md) — Docker.
- [docs/58-traefik.md](docs/58-traefik.md) — HTTPS и basic auth.
- [docs/60-frigate-parity.md](docs/60-frigate-parity.md) — что реализовано.
- [TODO.md](TODO.md) — план и статус этапов.

## Лицензия

MIT. Идеи и алгоритмы Frigate переиспользованы с указанием источника.
«Frigate» — товарный знак Frigate, Inc.; Strazh с ним не аффилирован.
