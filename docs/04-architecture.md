# 04. Целевая архитектура strazh

## 1. Принципы

1. **Один процесс, много потоков/задач.** Нет Python-процессов на камеру,
   SHM и ZMQ на каждом кадре. Изоляция — только для чужих SDK (детекторы).
2. **Zero-copy кадры.** Декодер пишет в буфер из пула; дальше кадр ходит
   как `Arc<Frame>` без копирования.
3. **Блокирующий декод — в выделенном потоке.** Tokio не должен блокироваться
   на `avcodec_receive_frame`/чтении сети.
4. **Bounded-очереди и backpressure.** Камера не может занять память всего
   процесса; при переполнении кадры дропаются, как в Frigate.
5. **Совместимость хранения и API.** Пути, форматы и эндпоинты — как у
   Frigate, чтобы приложение и откат работали.
6. **Ничего не переписывать без выигрыша.** go2rtc, libav*, SQLite — готовые
   компоненты.

## 2. Топология

```mermaid
flowchart TD
    subgraph strazh[Один Rust-процесс]
        SUP[Supervisor: камеры, рестарты, health]
        API[axum API + WebSocket + MQTT]
        DB[(SQLite WAL)]
        EV[Events / zones / snapshots / review]
        REC[Record writer + retention]
        OUT[Preview / birdseye / snapshots]
        TRK[Tracker]
        DETC[Detect coordinator: regions, batching]
        MOT[Motion per camera]
        CAP[Capture/decode per camera]
        POOL[(Frame pool)]
    end

    CAM[Камеры HLS/RTSP] --> CAP
    CAP --> POOL
    CAP -->|Arc Frame| MOT
    CAP -->|Arc Frame| OUT
    CAP -->|remux, no decode| REC
    MOT -->|motion boxes| DETC
    CAP -->|Arc Frame| DETC
    DETC -->|tensor| DET[Detector: ONNX/TFLite/OpenVINO]
    DET -->|detections| TRK
    TRK --> EV
    EV --> DB
    EV --> API
    REC --> DB
    API --> APP[Flutter app / HA / UI]
    G2R[go2rtc sidecar] --> APP
    CAP -.->|restream| G2R
```

### Потоки

На камеру:

- `decode-<cam>`: блокирующий цикл demux → decode → scale → `Arc<Frame>`.
- `motion-<cam>`: получает кадры, считает motion boxes.
- `detect-<cam>` (или общий координатор): выбирает регионы, готовит тензоры.
- `track-<cam>`: обновляет трекер.

Глобально:

- `record-writer`: муксинг сегментов (можно по потоку на камеру).
- `output`: preview, birdseye, снапшоты.
- `events`: зоны, жизненный цикл объектов, MQTT.
- `api`: axum (tokio runtime).
- `supervisor`: health, рестарты, конфиг.

Детектор:

- в процессе (ONNX/TFLite CPU) или отдельный процесс/sidecar (Coral/Hailo,
  вендорские SDK), общение через Unix socket + SHM/`bytes`.

## 3. Кадры и память

```rust
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub pts_us: i64,
    data: Arc<FrameBuffer>, // из пула, возвращается при drop
}

pub struct FrameBuffer {
    // выровненный буфер под YUV420p/NV12; capacity фиксирована
    storage: Box<[u8]>,
}
```

- Пул на камеру: 4–8 буферов (ring). Декодер берёт свободный, заполняет,
  отдаёт `Arc`. Когда все потребители отпустили — буфер возвращается в пул.
- Никаких `Vec<u8>` на кадр в hot-path.
- Для детектора — отдельный входной тензор-буфер (320×320×3), тоже из пула.
- Для записи — libavformat получает `AVPacket` (без декода) и муксит.

## 4. Capture / decode

### 4.1 In-process libav*

- `libavformat`: открыть HLS/RTSP, таймауты, reconnect, `use_wallclock_as_timestamps`.
- `libavcodec`: декодер H.264/H.265; hwaccel:
  - Linux/Intel: VAAPI/QSV;
  - NVIDIA: CUDA/NVDEC;
  - macOS: VideoToolbox;
  - fallback: software.
- `libswscale`: scale to detect size (или GPU-scale для hwaccel).
- `libavfilter`: `fps`, `scale` — по возможности заменить на ручной пропуск
  кадров и scale, чтобы не тащить filter graph.
- Кадры: `AVFrame` → в пул; для hwaccel — `hwdownload`/`map` или GPU-путь.

### 4.2 Режимы декода

| Режим | Когда | Что делает |
| --- | --- | --- |
| `full` | detect 5 fps, активные камеры | декодирует все кадры, отдаёт N fps |
| `keyframe` | motion-only, 1 fps | `skip_frame=nokey`, декодирует I-кадры |
| `passthrough` | запись | не декодирует, remux `-c copy` |

`keyframe` — главный рычаг для 9 камер без детекции: декод падает в 10–25 раз.

### 4.3 Reconnect

- Таймауты на открытие/чтение; exponential backoff с jitter.
- Watchdog: нет кадров N секунд → переоткрыть; нет сегментов записи →
  перезапустить remux.
- Для HLS-камер: `-use_wallclock_as_timestamps`, `genpts`, `reconnect`,
  `rw_timeout` — как в текущем конфиге.

## 5. Motion

Алгоритм (уже реализован в `crates/strazh-motion`):

1. luma plane, целочисленный area-downscale до ~320×180;
2. маска (полигоны → bitmap);
3. 3×3 box blur;
4. `|cur - avg| > threshold`;
5. 3×3 dilation;
6. 8-связные компоненты (explicit stack);
7. фильтр по площади, масштаб боксов обратно;
8. обновление фона (`avg = avg*(1-α) + cur*α`), калибровка, lightning guard.

Оптимизации дальше:

- `std::simd`/`wide` для downscale/diff/threshold;
- row-sum downscale вместо 16 чтений на пиксель;
- маска как bitset;
- пропуск кадра, если сцена статична N кадров (адаптивный fps motion);
- ROI: motion только в зонах интереса, если заданы.

Ожидаемо: 1–2 мс на кадр 720p (сейчас в прототипе 1.3 мс).

## 6. Детекция

### 6.1 Регионы

- Кандидаты: motion boxes + tracked objects + startup regions (grid).
- Кластеризация и `calculate_region` — как в Frigate
  (`frigate/util/object.py`), но на Rust.
- Ограничение: не больше N регионов на кадр, приоритет — tracked objects.

### 6.2 Tensor prep

- Кроп YUV-региона → RGB (или YUV, если модель это принимает) → resize
  в input модели (320×320).
- Без OpenCV: `fast_image_resize` + ручная конвертация YUV→RGB (SIMD).
- Если модель int8 — не конвертировать в float.
- Батчинг: собирать несколько регионов с разных камер в один батч, если
  детектор это поддерживает (ONNX/TFLite).

### 6.3 Детекторы

```rust
pub trait Detector: Send {
    fn detect(&mut self, batch: &[TensorRef]) -> Result<Vec<Vec<Detection>>>;
    fn input_shape(&self) -> (u32, u32, u32);
}
```

Реализации:

| Детектор | Как |
| --- | --- |
| ONNX Runtime | `ort`, CPU/CUDA/CoreML/DirectML |
| TFLite | `tflitec`/`tract`, CPU |
| OpenVINO | `openvino` crate, CPU/iGPU/NPU |
| Coral EdgeTPU | C API/FFI или sidecar |
| Hailo/DeepX/MemryX | вендорский C SDK → sidecar (отдельный процесс) |
| Remote ZMQ | совместимость с Frigate-детекторами |

Sidecar-протокол: Unix socket + `bytes`/SHM; запрос `{id, tensor}`, ответ
`{id, detections}`. Это изолирует падения SDK и позволяет держать Python
только для экзотики.

## 7. Трекинг

- Вход: детекции (label, score, box) + motion.
- Выход: tracked objects с id, траекторией, stationary-состоянием.
- Алгоритм: IOU + Kalman (как Norfair, но проще) или `mot-rs`.
- Стационарные объекты: счётчик motionless, interval, обновление раз в N
  кадров — как в Frigate.
- Зоны/фильтры: применяются на уровне событий, не трекера.

## 8. Запись

- **Remux, не transcode**: libavformat читает вход, пишет fMP4-сегменты
  (`-c copy`). Это дёшево по CPU.
- Сегменты: 10 с (настраиваемо), путь как у Frigate:
  `/media/frigate/recordings/YYYY-MM-DD/HH/<camera>/<timestamp>.mp4`.
- Индекс: SQLite (`recordings`), WAL, batched insert.
- Ретеншн: удаление по возрасту/режиму, отдельная задача.
- `mode: all | motion | active_objects`: для motion — сегмент сохраняется,
  если в нём было движение/объект; буфер сегментов в памяти/tmpfs.
- Экспорт/clip: склейка сегментов через libavformat (без перекодирования,
  если кодек совместим).

## 9. Output

- **Preview**: 1–2 fps, 180p, WebP/JPEG + fMP4-сегменты; API
  `/api/preview/{cam}/start/{s}/end/{e}/frames`.
- **Snapshots**: JPEG из detect-кадра в момент события; API
  `/api/{cam}/recordings/{ts}/snapshot.jpg`.
- **Birdseye**: опционально; композит в canvas, mpeg1/HLS. По умолчанию
  выключен (в отличие от Frigate), включается явно.
- **Live**: go2rtc sidecar (HLS/WebRTC/RTSP); strazh отдаёт ему поток
  или сам restream'ит через go2rtc API.

## 10. API / MQTT

- `axum` + `tokio`; JSON через `serde`.
- Пути — совместимые с Frigate (см. `docs/06-api-compat.md`).
- WebSocket `/ws` для событий/статов.
- MQTT: `rumqttc`; топики `<prefix>/<camera>/...`, `<prefix>/events`,
  `<prefix>/available`; префикс задаётся `mqtt.topic_prefix` (default `strazh`).
- Auth: выключен по умолчанию (как у вас), включается конфигом; TLS — на
  reverse proxy.
- Stats: `/api/stats` с per-camera/per-process метриками.

## 11. Конфиг

- YAML, подмножество Frigate: `cameras`, `detect`, `motion`, `record`,
  `objects`, `zones`, `face_recognition`, `mqtt`, `go2rtc`, `birdseye`.
- `serde_yaml` + строгая валидация; неизвестные ключи — warning, не ошибка
  (чтобы конфиг из `render_config.py` грузился).
- Hot reload: file watcher/SIGHUP; камеру можно включить/выключить без
  рестарта процесса.
- Генератор конфига камер можно оставить на Python — это не hot-path.

## 12. Хранилище

```
/media/frigate/
  recordings/YYYY-MM-DD/HH/<camera>/<ts>.mp4
  clips/
  snapshots/<camera>/<ts>.jpg
  cache/
  preview/
  exports/
  frigate.db          # SQLite WAL
```

Совместимость с Frigate позволяет:
- приложению не меняться;
- откатиться на Frigate;
- сравнивать записи бок о бок.

## 13. Наблюдаемость

- `tracing` (JSON/pretty) + `tracing-subscriber`.
- Prometheus `/metrics`: fps, dropped, motion_pct, detect_latency,
  decode_latency, queue_depth, segment_lag, rss.
- `/api/stats`: per-camera fps, skipped_fps, detection_fps, process CPU.
- Health: `/api/version`, `/api/stats`, watchdog-нотисы.

## 14. Отказоустойчивость

- Supervisor перезапускает упавшую камеру/детектор с backoff.
- Watchdog: нет кадров / нет сегментов / fps overflow → restart.
- Bounded queues: при переполнении дропаем кадры, не память.
- Detector sidecar изолирован: падение не роняет ядро.
- SQLite WAL + retry на `busy`.
- Диск: при заполнении — удалять старейшие сегменты, не падать.

## 15. Деплой

- Один бинарник `strazh` + системные libav* (или статическая сборка).
- Docker: `debian-slim` + ffmpeg libs; без Python.
- go2rtc — отдельный контейнер/бинарь.
- Конфиг и медиа — volume.
- Ресурсы: 2–4 vCPU достаточно для 13 камер при hwaccel; без hwaccel —
  столько же, сколько сейчас, но с меньшим оверхедом.

## 16. Миграция (strangler)

1. Запустить strazh на 1–2 камерах параллельно с Frigate (отдельные
   порты/каталоги), сравнить CPU, latency, записи.
2. Переключить приложение на strazh для этих камер (или на тестовый
   инстанс).
3. Расширять на все приоритетные, затем на motion-only.
4. Оставить Frigate как fallback на 1–2 недели.
5. Отключить Frigate, сохранить каталог/БД для отката.

## 17. Карта крейтов

```
crates/
  strazh/       Frame, Rect, PixelFormat, конфиг, ошибки
  strazh-capture/    libav* demux/decode/scale (сейчас — ffmpeg child)
  strazh-motion/     motion detector
  strazh-detect/     регионы, tensor prep, trait Detector, ONNX/TFLite
  strazh-track/      трекер
  strazh-record/     remux, сегменты, ретеншн, SQLite
  strazh-output/     preview, snapshots, birdseye
  strazh-api/        axum, MQTT, WebSocket, stats
  strazh-cli/        strazh binary, strazh-bench
```

## 18. Ключевые зависимости (план)

| Задача | Крейт |
| --- | --- |
| libav* | `ffmpeg-next` / `rsmpeg` |
| ONNX | `ort` |
| TFLite | `tflitec` / `tract` |
| OpenVINO | `openvino` |
| HTTP/WS | `axum`, `tokio`, `tower-http` |
| MQTT | `rumqttc` |
| SQLite | `sqlx` или `rusqlite` |
| YAML | `serde_yaml` / `serde_yml` |
| Изображения | `image`, `fast_image_resize`, `zune-jpeg`, `webp` |
| Логи | `tracing`, `tracing-subscriber` |
| Метрики | `prometheus` |
| Ошибки | `thiserror`, `anyhow` |
| CLI | `clap` |

## 19. Что остаётся за скобками MVP

- Веб-UI (можно использовать Frigate UI через API-совместимость).
- GenAI, semantic search, audio transcription, LPR, custom classification.
- PTZ/ONVIF autotracking.
- Экзотические детекторы (через sidecar — позже).
- Multi-instance/cluster.

Эти функции не влияют на CPU-проблему и не нужны для первого cutover.
