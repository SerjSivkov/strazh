# Frigate → Strazh: feature coverage

Сравнение возможностей Frigate 0.19 (репозиторий обновлён 2026-12-18,
`aa063a28d`) и Strazh. Таблица — **рабочий чеклист**: отмечайте `[x]` после
реализации и коммита, `[~]` для частичной поддержки, `[ ]` для отсутствия.
Ссылки ведут в документацию/код Strazh.

Обозначения: **да** — реализовано, **часть** — частично/упрощённо,
**нет** — отсутствует, **n/a** — не планируется (архитектурное отличие).

## Ядро и захват

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| FFmpeg capture + Roles (detect/record) | да | `strazh-capture`, `docs/12-frame-pipeline.md` |
| Keyframe-only (`-skip_frame nokey`) | да | `CaptureMode::Keyframe`, **5.24× CPU** (docs/10) |
| HWaccel VAAPI/QSV/NVDEC/VideoToolbox | часть | `strazh-capture/src/hwaccel.rs` (docs/55); на GPU не проверено |
| In-process libav decode | нет | M2.5 отложен: нет libav-dev в образе |
| fps/reconnect/stall watchdog | да | supervisor + stall timeout, `docs/13-runner.md` |
| Metrics fps/skipped/decode/queue/drops | часть | fps, read wait, pool depth (`docs/50`); skipped/drops нет |
| Multiple ffmpeg inputs per camera | нет | только первый detect-вход |
| PTZ/autotracking | нет | — |

## Детекция

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| Motion detection (improved) | да | SIMD diff/threshold, калибровка, lightning guard (docs/51, 52) |
| Motion masks | да | полигоны → bitmap (`docs/14-motion-masks.md`) |
| Motion tuning UI | нет | реализовано в конфиге, UI только M10.6 |
| Regions + 8×8 learned grid | да | порт `get_region_from_grid` с фиксом 0.19 (`docs/17`) |
| Tensor prep YUV→RGB/resize | да | `strazh-detect/src/tensor.rs` |
| NMS/consolidation/object filters | да | `nms.rs` |
| ONNX (ORT) detector | да | `ort-dynamic`, load-dynamic (docs/24) |
| OpenVINO SSD detector | да | `docs/25-openvino.md`, прод на 4 камерах |
| TFLite detector | часть | `tract-tflite` не грузит квант; основной путь ONNX |
| Coral / Hailo / DeepX | часть | sidecar-протокол, но без реального железа (docs/49) |
| TensorRT / CUDA blocking sync (новое 12-18) | нет | CUDA-бэкенд не реализован;smoke-тест нет GPU |
| Multiple detectors / detector selection | да | `detectors:` + `camera.detect.detector` (ADR-0013, docs/62) |
|Stationary objects | да | `track.rs`, `is_stationary` (docs/26) |

## Трекинг / события

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| Tracker IoU + velocity + id | да | `strazh-track` |
| Zones + inertia + loitering | да | `zones.rs` |
| Event lifecycle / false positive | да | `strazh-events`, `docs/28` |
| Event merge window | да | `docs/32` |
| JPEG snapshots + thumbnails | да | `docs/29` |
| MQTT events/availability | да | `strazh/...`, `docs/30` |
| SQLite events index | да | `strazh-record/src/db.rs` |
| Delete event | да | `DELETE /api/events/{id}` (2026-12-18) |
| Review status / timeline | да | `/api/timeline` + UI (2026-12-18) |
| Semantic search | да | `semantic_search:` HTTP-сайдкар, `event_embeddings`, `GET /api/events/search` (M11.7) |
| Object classification (custom) | да | `PATCH /api/events/{id}/attributes` |
| LPR | да | этап 1+2: `recognized_license_plate`, `PATCH /api/events/{id}/plate`, инференс `strazh-lpr` (YOLOv9 + PaddleOCR), `known_plates` → sub_label, кластеризация по кадрам, `format:` regex (ADR-0015, docs/63) |
| Audio detection / transcription | часть | `strazh-audio`, PCM/RMS/dBFS, события `sound`; классы (bark/speech/yell) через `audio.classifier_url` HTTP-сайдкар (ADR-0016); транскрипция — позже |

## Лица и энричменты

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| Face detection (YuNet) | да | 12 голов + NMS (docs/46) |
| Face alignment (5-point) | да | similarity transform |
| Face embeddings (FaceNet/ArcFace) | да | ONNX Runtime (docs/46) |
| Face library + sub_label | да | SQLite + `/api/faces`, `/api/sub_labels` (docs/47) |
| Face training UI + reprocess | нет | синхронизация из каталога + рестарт |
| Blur confidence filter | нет | параметр в конфиге, эффект не применяется |
| GenAI / notifications | часть | `genai:` HTTP-сайдкар → `data.genai`; Telegram — ADR-0014 |

## Запись и воспроизведение

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| Segment recording (`-c copy`) | да | `docs/33` |
| Frigate layout + SQLite index | да | `docs/34` |
| Retention / disk guard | да | `docs/35` |
| Preview frames (1 fps) | да | JPEG (docs/37) |
| Preview clips export | нет | только кадры |
| clip.mp4 / VOD HLS | да | `docs/36`, `docs/43` |
| nginx-vod manifest / bootstrap ladder | нет | упрощённый HLS |
| HTTP Range / audio cut-short fix (новое 12-17) | нет | нет аудио-анализа |
| Object clipping/export UI | часть | event clip через API/UI |
| Timeline/review UI | да | разделы «Таймлайн» и кнопки review в «Событиях» |
| Cloud storage / SMB shares | нет | — |

## API / интеграции

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| `/api/version`, `/api/config`, `/api/stats` | да | `docs/38` |
| `/api/events` + filters + delete | да | `docs/42` |
| `/api/events/summary` | да | дни + лейблы (M11.4) |
| `/api/{cam}/recordings/summary` | да | `docs/39` |
| `/api/{cam}/recordings/{ts}/snapshot.jpg` | да | `docs/40` |
| `/api/preview/.../frames` | да | `docs/41` |
| `/api/vod/...`, clip.mp4 | да | `docs/43` |
| WebSocket `/ws` | да | `docs/44` |
| Auth / roles / users (API) | часть | basic auth на ingress, нет ролей в API |
| Webhooks / notifications | нет | — |
| Home Assistant integration | часть | MQTT-совместимость (topic prefix) |
| Frigate++, Plus model upload | нет | — |

## Интерфейс

| Frigate UI | Статус | Strazh UI | 
| --- | --- | --- |
| Live view (go2rtc/HLS) | да | `--live-url`, вкладка «Live» (HLS, не WebRTC) |
| Events gallery + filters | да | `#/events` |
| Event detail + snapshot + clip | да | модальное окно |
| False positive / delete event | да | кнопки в карточке |
| Recordings calendar + player | да | `#/recordings`, HLS |
| Camera detail page | да | `#/camera/<name>` |
| System metrics page | да | `#/system` |
| Motion tuner / masks editor | часть | текущие параметры видны на странице камеры; правка только в YAML |
| Region grid settings | нет | только YAML |
| Config editor UI | нет | `/api/config` (YAML) |
| Settings (auth/users/roles/profiles) | нет | — |
| Search / Explore / Review | да | review-кнопки, таймлайн, семантический поиск (M11.7) |
| Classification training UI | нет | атрибуты через API, training UI — позже |
| PWA / i18n / themes | часть | тёмная тема, адаптив; нет PWA/i18n |
| Timeline / review workflow | да | раздел «Таймлайн», статусы review |

## Инфраструктура

| Frigate | Статус | Strazh / комментарий |
| --- | --- | --- |
| Docker image | да | `docker/Dockerfile`, 764 МБ |
| Docker Compose | да | `docker-compose.yml` |
| k3s Traefik ingress + TLS | да | `docs/58-traefik.md` |
| Basic auth | да | Traefik middleware |
| CI fmt/clippy/test | да | `.github/workflows/ci.yml` |
| Config generator | нет | внешний (как у Frigate) |
| Migrations / backup | часть | runbook `docs/56-migration.md` |
| Healthcheck | да | `/api/version` |

## Как править эту таблицу

1. После реализации фичи поменять статус на `[x]`/`да` и указать путь/коммит.
2. Для частичной поддержки — `часть` и что именно не сделано.
3. Новые фичи Frigate добавлять с датой коммита, например
   `TensorRT/CUDA blocking sync (2026-12-18)`.

## Приоритетные пробелы (по влиянию)

1. **Detect-частота отдельно от capture fps** — сейчас OpenVINO ~187% на
   4 камеры (паритет с Frigate); нужно 1–2 fps детекции + region tuning.
2. **Live view через go2rtc/HLS** (M10.7) — самый заметный пробел UI.
3. **Motion/regions UI** — пока только YAML.
4. **LEP/аудио/classification** — большие блоки, планируются отдельно.
5. **Face embedding модель** — заменить ArcFace R50 на FaceNet ONNX (~6×
   быстрее, docs/48).

## Ссылки

- [docs/54-motion-bench.md](54-motion-bench.md)
- [docs/48-face-bench.md](48-face-bench.md)
- [docs/56-migration.md](56-migration.md)
- [docs/59-ui.md](59-ui.md)
