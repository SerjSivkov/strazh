# Frigate → Strazh: feature coverage

Сравнение возможностей Frigate 0.19 (репозиторий обновлён 2026-12-18,
`aa063a28d`) и Strazh **0.7.1** (2026-12-26). Таблица — **рабочий чеклист**:
отмечайте `да` после реализации и коммита, `часть` для частичной поддержки,
`нет` для отсутствия, `n/a` — архитектурное отличие. Ссылки ведут в
документацию/код Strazh и [TODO.md](../TODO.md).

## Ядро и захват

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| FFmpeg capture + Roles (detect/record) | да | `strazh-capture`, `docs/12-frame-pipeline.md` |
| Keyframe-only (`-skip_frame nokey`) | да | `CaptureMode::Keyframe`, **5.24× CPU** (docs/10) |
| HWaccel VAAPI/QSV/NVDEC/VideoToolbox | часть | `strazh-capture/src/hwaccel.rs` (docs/55); на GPU не проверено |
| In-process libav decode | нет | M21.4: нет libav-dev в образе, ADR-0002 |
| fps/reconnect/stall watchdog | да | supervisor + stall timeout, `docs/13-runner.md` |
| Metrics fps/skipped/decode/queue/drops | да | `skipped`, `decode_ms`, `queue`, `drops` в `/api/stats` и таблице «Система» (M20.3) |
| Multiple ffmpeg inputs per camera | да | отдельный `record`-вход (M20.2) и несколько `detect`-входов (M22.2) в своих FFmpeg-процессах |
| PTZ/autotracking | нет | M22.6, отдельный ADR, нужны PTZ-камеры для теста |

## Детекция

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| Motion detection (improved) | да | SIMD diff/threshold, калибровка, lightning guard (docs/51, 52) |
| Motion masks | да | полигоны → bitmap (`docs/14-motion-masks.md`), оверрайды в SQLite |
| Motion tuning UI | да | ползунки + маски на странице камеры (M11.5); drag&drop вершин — M19.2 |
| Regions + 8×8 learned grid | да | порт `get_region_from_grid` с фиксом 0.19 (`docs/17`); оверрайд `detect_fps` в UI — M20.7 |
| Tensor prep YUV→RGB/resize | да | `strazh-detect/src/tensor.rs` |
| NMS/consolidation/object filters | да | `nms.rs` |
| ONNX (ORT) detector | да | `ort-dynamic`, load-dynamic (docs/24) |
| OpenVINO SSD detector | да | `docs/25-openvino.md`, прод на 4 камерах |
| TFLite detector | часть | `tract-tflite` не грузит квант; основной путь ONNX (M21.5) |
| Coral / Hailo / DeepX | часть | sidecar-протокол, но без реального железа (docs/49) |
| TensorRT / CUDA blocking sync (2026-12-18) | нет | нет GPU для разработки и smoke-теста (M22.7) |
| Multiple detectors / detector selection | да | `detectors:` + `camera.detect.detector` (ADR-0013, docs/62) |
| Stationary objects | да | `track.rs`, `is_stationary` (docs/26) |

## Трекинг / события

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| Tracker IoU + velocity + id | да | `strazh-track` |
| Zones + inertia + loitering | да | `zones.rs` |
| Event lifecycle / false positive | да | `strazh-events`, `docs/28`, bulk-операции в UI |
| Event merge window | да | `docs/32` |
| JPEG snapshots + thumbnails | да | `docs/29`, галерея персон с обложками |
| MQTT events/availability | да | `strazh/...`, `docs/30` |
| SQLite events index | да | `strazh-record/src/db.rs` |
| Delete event | да | `DELETE /api/events/{id}` + bulk delete |
| Review status / timeline | да | `/api/timeline` + UI (2026-12-18) |
| Semantic search | да | `semantic_search:` HTTP-сайдкар, `event_embeddings`, `GET /api/events/search` (M11.7) |
| Object classification (custom) | да | `PATCH /api/events/{id}/attributes`, `GET/PUT /api/classes`, `PATCH /api/events/bulk/classify`, редактор словаря в UI (M22.1) |
| LPR | да | `strazh-lpr` (YOLOv9 + PaddleOCR), `recognized_license_plate`, `PATCH /api/events/{id}/plate`, `known_plates`, `format:` regex (ADR-0015, docs/63) |
| Audio detection / transcription | да | `strazh-audio`, PCM/RMS/dBFS, `transcription:` sidecar (`events.data.transcript`, docs/73), встроенный `classifier_url: builtin` для bark/speech/yell (M20.13) или внешний sidecar |

## Лица и энричменты

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| Face detection (YuNet) | да | 12 голов + NMS (docs/46) |
| Face alignment (5-point) | да | similarity transform |
| Face embeddings (FaceNet/ArcFace) | да | ONNX Runtime, прод на FaceNet small ONNX (docs/48) |
| Face library + sub_label | да | SQLite + `/api/faces`, `/api/sub_labels` (docs/47) |
| Face training UI + reprocess | да | `POST /api/persons/:id/train`, `POST /api/persons/reprocess`, кнопки в «Персонах» (M22.4) |
| Blur confidence filter | да | Лапласиан на выровненном лице, `face_recognition.blur_confidence_filter` (M20.9) |
| GenAI / notifications | да | `genai:` HTTP-сайдкар → `data.genai`, GenAI-описание в Telegram-уведомлениях (ADR-0014, M13.5) |
| Telegram-уведомления по персонам | да | `telegram:` конфиг, `STRAZH_TELEGRAM_TOKEN` читается из env (M17.4) |

## Запись и воспроизведение

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| Segment recording (`-c copy`) | да | `docs/33` |
| Frigate layout + SQLite index | да | `docs/34` |
| Retention / disk guard | да | `docs/35`, общий и индивидуальный срок по камерам в UI |
| UI-управление записью по камерам | да | «Настройки записи на диск» на странице «Система» + кнопка на странице камеры, `/api/settings/record-cameras`, `record_disabled`; бейдж `record` отражает итоговое состояние |
| Preview frames (1 fps) | да | JPEG (docs/37) |
| Preview clips export | да | `GET /api/preview/:camera/start/:s/end/:e/clip.mp4` (M20.6) |
| clip.mp4 / VOD HLS | да | `docs/36`, `docs/43` |
| Multiview + ZIP-выгрузка клипов | да | `#/multiview`, до 9 камер, `GET /api/vod/download` (docs/71) |
| nginx-vod manifest / bootstrap ladder | нет | упрощённый HLS (M22.8) |
| HTTP Range для clip.mp4 | да | 206/416, `Accept-Ranges`, `Content-Range` (M13.2); аудио сохраняется при `-c copy`, аудио-анализ на обрезку — нет |
| Object clipping/export UI | да | `GET /api/events/:id/crop.jpg` по `box_norm`, превью и скачивание в карточке события (M22.3) |
| Timeline/review UI | да | разделы «Таймлайн» и «События», review-кнопки |
| Cloud storage / SMB shares | нет | M22.9 |

## API / интеграции

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| `/api/version`, `/api/config`, `/api/stats` | да | `docs/38`, `/api/config` с redaction секретов |
| `/api/events` + filters + delete | да | `docs/42`, фильтр по периоду, массовые операции |
| `/api/events/summary` | да | дни + лейблы (M11.4) |
| `/api/{cam}/recordings/summary` | да | `docs/39` |
| `/api/{cam}/recordings/{ts}/snapshot.jpg` | да | `docs/40` |
| `/api/preview/.../frames` | да | `docs/41` |
| `/api/vod/...`, clip.mp4 | да | `docs/43` |
| On-demand frame /api/cameras/{cam}/frame | да | кадр по запросу для выключенных камер |
| Per-camera restart `/api/cameras/{cam}/restart` | да | индикатор здоровья + кнопка «↻» на «Система» (M23.2) |
| OpenAPI 3.0 / v2 status | да | `/api/openapi.json`, `/api/v2/openapi.json`, `/api/v2/status` (M23.9) |
| Prometheus `/metrics` + JSON-логи | да | fps, decode_ms, SQLITE_BUSY, disk_hours_left, `STRAZH_LOG_FORMAT=json` (M23.10/M23.12/M23.13) |
| Settings export/import, manual purge | да | `/api/settings/export|import`, `/api/events/purge`, `/api/recordings/purge|count` |
| WebSocket `/ws` | да | `docs/44` |
| Auth / roles / users (API) | да | форма входа, cookie-сессия, роли `admin`/`viewer`, PBKDF2, `X-CSRF-Token` + Origin, rate limit, `auth_log`, Basic/Bearer для API (M18.1/M18.2) |
| Self-restart `/api/system/restart` | да | opt-in через `STRAZH_RESTART_SOCK`, admin-only, кнопка на странице «Система» |
| Webhooks / notifications | да | MQTT, Telegram, `webhooks:` POST JSON, `X-Strazh-Secret`; UI + hot-apply (M20.4, M22.5) |
| Home Assistant integration | часть | MQTT-совместимость (topic prefix) |
| Frigate++, Plus model upload | нет | n/a для локального NVR |

## Интерфейс

| Frigate UI | Статус | Strazh UI |
| --- | --- | --- |
| Live view (go2rtc/HLS) | да | `--live-url`, вкладка «Live» (HLS, не WebRTC); отдельный плеер в мультивью |
| Events gallery + filters | да | `#/events`, пагинация, фильтры по камере/лейблу/номеру/периоду |
| Event detail + snapshot + clip | да | модальное окно + заглушка «нет изображения» |
| False positive / delete event | да | кнопки в карточке + bulk-выделение |
| Recordings calendar + player | да | `#/recordings`, HLS |
| Camera detail page | да | `#/camera/<name>`, переименование, запись, распознавание, кадр по запросу |
| System metrics page | да | `#/system`, CPU/RAM/диск + по контейнерам, спарклайны, restart |
| Motion tuner / masks editor | да | ползунки и редактор полигонов, оверрайды в SQLite (M11.5) |
| Region grid settings | часть | fixed 8×8 learned grid + UI-оверрайд `detect_fps` в motion tuner (M20.7) |
| Config editor UI | да | textarea на странице «Система», `GET/PUT /api/config` с merge секретов, бэкап; YAML опционален с M17 |
| Settings (auth/users/roles/profiles) | да | запись, retention, камеры/группы/порядок/имена, пользователи/роли, добавление камеры, экспорт/импорт JSON в UI (M18.1, M19.3) |
| Search / Explore / Review | да | review-кнопки, таймлайн, семантический поиск (M11.7) |
| Classification training UI | да | словарь классов + массовая классификация (M22.1); дообучение детектора — отдельная задача |
| PWA / i18n / themes | да | PWA (manifest + service worker), dark/light тема, локализация RU/EN (M23.5, M24.10), drag&drop вершин масок (M19.2) |
| Timeline / review workflow | да | раздел «Таймлайн», статусы review |
| Camera groups + drag&drop ordering | да | группы и порядок камер/групп в SQLite, отдельные секции на `#/` (M14.8, M14.9, 0.4.24–0.4.28) |
| «Нет изображения» placeholder | да | `/assets/no-signal.svg` для всех img/video камер (0.4.25) |

## Инфраструктура

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| Docker image | да | `docker/Dockerfile`, multiarch amd64+arm64, non-root `USER strazh`, read-only rootfs (M21.1/M21.2) |
| Docker Compose | да | `docker-compose.yml` |
| k3s Traefik ingress + TLS | да | `docs/58-traefik.md` |
| Authentication | да | форма логина в UI (cookie-сессия), Basic/Bearer для API; **не** basic auth на ingress — он ломает форму входа |
| CI fmt/clippy/test | да | `.github/workflows/ci.yml`, `check-docs.sh`, Playwright UI smoke (`.github/workflows/ui-smoke.yml`) |
| GHCR + Docker Hub publish | да | `.github/workflows/publish.yml`, `serjsivkov/strazh` (M12.7–M12.8) |
| Config generator | да | UI «Добавить камеру» + `strazh config import` (M19.3) |
| Config as single source (SQLite) | да | ADR-0017: канонический runtime-config в SQLite (`config` table), YAML — только импорт/экспорт (M17/M23.6/M23.7) |
| Migrations / backup | да | `schema_version` v3, `strazh db backup/restore`, `scripts/backup-db.sh` + cron, docs/76 |
| Healthcheck | да | `strazh health` (GET `/api/version` с таймаутом 3 с, M21.2) |

## Как править эту таблицу

1. После реализации фичи поменять статус на `да` и указать путь/коммит или номер пункта TODO.
2. Для частичной поддержки — `часть` и что именно не сделано.
3. Новые фичи Frigate добавлять с датой коммита, например
   `TensorRT/CUDA blocking sync (2026-12-18)`.

## Приоритетные пробелы (актуально на 0.8.1)

Выполненные этапы M16–M20 и M21/M23 (кроме отложенных) закрыты — см.
[CHANGELOG.md](../CHANGELOG.md) и [TODO.md](../TODO.md). Осталось:

1. **M26.1–M26.5** — dummy-PBKDF2, `/metrics` gate, строгая схема import,
   унификация ролей и security headers (часть закрыта в 0.8.0).
2. **M26.6–M26.10** — YAML-экспорт, ZIP из «Записей», Telegram digest,
   пресеты фильтров, health-дашборд.
3. **M26.11–M26.14** — покрытие и Playwright (часть закрыта в 0.8.0),
   JSON-логи с correlation id, реестр таймеров/HLS.
4. **M21.3 / M21.4 / M21.5 / M22.6–M22.9** — отложено до появления
   ARM-хоста, libav-dev, PTZ-камер, GPU и внешнего хранилища.

## Ссылки

- [TODO.md](../TODO.md) — актуальный план (M21, M26, M27).
- [CHANGELOG.md](../CHANGELOG.md) — история релизов 0.1–0.8.1.
- [docs/54-motion-bench.md](54-motion-bench.md)
- [docs/48-face-bench.md](48-face-bench.md)
- [docs/56-migration.md](56-migration.md)
- [docs/59-ui.md](59-ui.md)
- [docs/71-multi-view.md](71-multi-view.md)
- [docs/73-transcription.md](73-transcription.md)
