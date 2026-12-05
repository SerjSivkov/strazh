# 01. Как устроен Frigate

Изучалась версия из `/Users/serjsivkov/pythonway/frigate`: Makefile
`VERSION = 0.19.0`, commit `55ef0b396`, 484 Python-файла, ~6.3 МБ Python-кода
и ~25 МБ фронтенда. Ваша продовая инсталляция — 0.18.3 (см.
`smarthome/nvr/docker-compose.yml`), архитектура в этих версиях одна и та же.

## 1. Процессная модель

Frigate — это набор Python-процессов, которые общаются через
`multiprocessing.Queue`, разделяемую память (SHM) и ZeroMQ.

| Процесс | Код | Что делает |
| --- | --- | --- |
| main | `frigate/app.py` | FastAPI/uvicorn, конфиг, stats, MQTT, `TrackedObjectProcessor`, события, timeline, review, record/storage maintainer, embeddings |
| `CameraCapture` (на камеру) | `frigate/video/ffmpeg.py:765` | watchdog + поток чтения stdout ffmpeg в SHM-кольцо |
| `CameraTracker` (на камеру) | `frigate/video/detect.py:57` | motion, регионы, tensor prep, трекер Norfair |
| `DetectorRunner` (на детектор) | `frigate/object_detection/base.py:133` | инференс tflite/onnx/openvino/coral/… |
| `OutputProcess` | `frigate/output/output.py:89` | preview, birdseye, jsmpeg, WebSocket |
| `RecordProcess` | `frigate/record/record.py:17` | ffmpeg-процессы записи (`-c copy`), сегменты, индекс |
| review / audio / PTZ / embeddings | `frigate/review`, `frigate/events/audio.py`, `frigate/ptz`, `frigate/embeddings` | дополнительные ветки |

На 13 камер это ориентировочно: 1 main + 13 capture + 13 tracker + 1–2
detector + 1 output + 13 record + 13 ffmpeg-записей + сервисные процессы.
Итого **50+ процессов** и сотни потоков на 6 vCPU.

### Почему так сделано

- Изоляция падений: зависший ffmpeg или детектор не роняет всё приложение.
- GIL: Python-потоки не дают параллелизма для CPU-bound кода, поэтому
  per-camera обработка вынесена в процессы.
- Детекторы — сторонние C/C++ SDK (Coral, Hailo, DeepX, MemryX), их удобно
  держать в отдельном процессе.

### Цена

- Каждый кадр проходит несколько границ процессов: pipe → SHM → ZMQ → SHM.
- Python-объекты и numpy-массивы создаются/копируются на каждом кадре.
- Планировщик ОС видит 50+ процессов; на 6 vCPU это оверсубскрипция.
- `TrackedObjectProcessor` в main-процессе обрабатывает кадры **всех** камер
  в одном Python-потоке (GIL) — известное узкое место, Frigate сам пишет об
  этом в `docs/docs/troubleshooting/cpu.md:116`.

## 2. Путь кадра

```mermaid
flowchart LR
    CAM[Камера / HLS] --> FF[ffmpeg: demux + decode H.264]
    FF -->|rawvideo yuv420p, scale + fps| PIPE[stdout pipe]
    PIPE --> CAP[capture thread]
    CAP -->|readinto| SHM[(SHM ring)]
    SHM --> TRK[CameraTracker]
    TRK --> MOT[motion: cv2 + numpy + scipy]
    MOT --> REG[регионы]
    SHM --> REG
    REG --> TENSOR[crop YUV → RGB → resize → transpose]
    TENSOR -->|copy в SHM + ZMQ| DET[DetectorRunner]
    DET -->|SHM + ZMQ| TRK2[NMS + Norfair tracker]
    TRK2 -->|Queue| MAIN[TrackedObjectProcessor]
    MAIN --> EV[события, зоны, снапшоты, MQTT, review]
    SHM --> OUT[OutputProcess: preview, birdseye, jsmpeg]
    FF -.->|второй ffmpeg, -c copy| REC[RecordProcess: mp4-сегменты]
```

Ключевые места в коде:

| Шаг | Файл:строка |
| --- | --- |
| Сборка команды ffmpeg | `frigate/config/camera/camera.py:289` |
| Чтение rawvideo из pipe | `frigate/video/ffmpeg.py:49` |
| Основной цикл трекера | `frigate/video/detect.py:183` |
| Motion detection | `frigate/motion/improved_motion.py:55` |
| Кроп региона + конвертация в RGB + resize | `frigate/util/object.py:288` |
| Отправка в детектор через SHM/ZMQ | `frigate/object_detection/base.py:410` |
| Инференс | `frigate/detectors/plugins/*.py` |
| Трекинг | `frigate/track/norfair_tracker.py` |
| Обработка объектов в main | `frigate/track/object_processing.py:58` |
| Preview / birdseye / jsmpeg | `frigate/output/output.py:122` |
| Запись | `frigate/record/record.py:17` |

### Команда detect-ffmpeg

Для вашего конфига (detect 1280×720, 5 fps) Frigate собирает примерно такое:

```
ffmpeg -hide_banner -loglevel warning -threads 2 \
  -use_wallclock_as_timestamps 1 -fflags +genpts ... \
  -i https://…/index.m3u8 \
  -r 5 -vf fps=5,scale=1280:720 \
  -f rawvideo -pix_fmt yuv420p pipe:
```

Важно: `-r 5`/`fps=5` стоят **после** декодера. FFmpeg всё равно декодирует
каждый входной кадр (обычно 25 fps), а потом выбрасывает 4 из 5. Именно это —
главный расход CPU. `-skip_frame nokey` **до** `-i` меняет ситуацию: декодер
пропускает неключевые кадры и декодирует только I-кадры (см.
`docs/02-cpu-hotspots.md`).

Запись использует отдельный ffmpeg с `-c copy` (без декодирования) — она
почти не ест CPU, но занимает процесс и сеть.

## 3. Функциональная поверхность

Frigate 0.19 умеет:

- несколько детекторов: CPU (tflite), EdgeTPU, OpenVINO, ONNX, TensorRT,
  ROCm, Hailo, MemryX, DeepX, RKNN, Synaptics, AXEngine, Apple Silicon;
- hwaccel-пресеты: VAAPI, QSV, NVIDIA, Vulkan, AMF, Rockchip, RPi, Apple;
- запись: непрерывно / по движению / по объектам, ретеншн, экспорт, timelapse;
- превью, birdseye, live через go2rtc (HLS/WebRTC/RTSP);
- зоны, маски, фильтры объектов, stationary objects, loitering;
- распознавание лиц (FaceNet/ArcFace), LPR, аудио-детекция, классификация;
- review items, уведомления, MQTT, Home Assistant, Prometheus;
- semantic search, GenAI, PTZ autotracking, ONVIF;
- веб-UI (React) и REST API.

Полный паритет — это большой продукт. Для вашего приложения нужна лишь часть
(см. `docs/06-api-compat.md`): камеры, запись, превью, VOD, события person,
лица, live через go2rtc, MQTT.

## 4. Что переиспользовать, а что переписывать

### Переиспользовать

- **FFmpeg/libav*** — декод, демуксинг, масштабирование, муксинг. Это C,
  быстрый и проверенный; переписывать кодек на Rust не нужно.
- **go2rtc** — live/restream (HLS, WebRTC, RTSP). Написан на Go, зрелый,
  уже стоит у вас. Оставить как sidecar.
- **SQLite** — проверенная БД; схему можно сделать совместимой.
- **Формат хранения** — `/media/frigate/recordings/...`, снапшоты, превью;
  совместимость упрощает миграцию и откат.
- **Идеи и алгоритмы Frigate** — motion, регионы, NMS, трекер. MIT-лицензия
  позволяет переиспользовать с указанием источника.

### Переписать

- capture/tracker/detector-конвейер: убрать Python, SHM, ZMQ, лишние копии.
- motion detection: SIMD/целочисленные операции вместо numpy/OpenCV/SciPy.
- tensor prep: кроп/конвертация/resize без OpenCV и без копий.
- трекер: компактная реализация (Kalman/IOU) вместо Norfair.
- main-loop обработки объектов: без GIL, с параллельностью по камерам.
- output: preview/birdseye без Python-оверхеда (по возможности — на GPU).
- API: axum + те же пути/форматы, чтобы приложение и UI не переделывать.

### Не переписывать в первой версии

- веб-UI (можно оставить Frigate UI, если API совместим, или сделать позже);
- экзотические детекторы (Hailo/DeepX/MemryX) — через sidecar/FFI;
- GenAI/semantic search/audio — после MVP.

## 5. Размер и сложность

| Компонент | Оценка |
| --- | --- |
| Python-код Frigate | ~484 файла, ~6.3 МБ |
| Фронтенд | ~25 МБ исходников |
| Процессов на 13 камер | 50+ |
| Внешние зависимости | ~80 Python-пакетов, ffmpeg, go2rtc, SQLite |
| Строк в hot-path (capture → track) | ~3–4 тыс. Python |

Полный rewrite «в лоб» — 12–18 месяцев для команды. Поэтому в
`docs/05-roadmap.md` предлагается strangler-подход: MVP для вашего сценария,
затем расширение.
