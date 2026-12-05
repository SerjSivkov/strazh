# 02. Куда уходит CPU и что делать

## 1. Что говорит сам Frigate

Документация Frigate прямо называет приоритеты
(`docs/docs/troubleshooting/cpu.md`):

1. **Hardware acceleration for video decoding — Critical.**
   «Video decoding is one of the most CPU-intensive tasks in Frigate. While an
   AI accelerator handles object detection, it does not assist with decoding
   video streams.»
2. **Detector selection — Critical.** Но детектор ускоряет инференс, а не
   подготовку тензора: «Detector CPU Usage measures the CPU spent converting
   frames into the tensor format … It does not include inference.»
3. **Reducing detector CPU** — меньше fps, модель 320×320, integer input,
   не подгонять detect-разрешение под модель.

То есть Frigate сам подтверждает: **декод — главный расход, и он не лечится
детектором**.

## 2. Ваша инсталляция

Из `smarthome/docs/cameras.md` и `nvr/scripts/render_config.py`:

| Параметр | Значение |
| --- | --- |
| Камер | 13 активных (4 приоритетных + 9 motion-only) |
| Источник | HLS GCOM, H.264, 1080p / 1280×960 / 2560×1440 |
| Detect | 1280×720, 5 fps на 4 приоритетных, 1 fps на остальных |
| Детектор | `type: cpu` (TFLite, `num_threads: 3`) |
| Лица | FaceNet small, CPU, `save_attempts: 500` |
| Запись | 4 камеры — `mode: all`, 3 дня; 9 — `mode: motion`, 1 день |
| Birdseye | **не задан в конфиге → default `enabled: true`** |
| Preview | включён (нужен приложению для скраббинга) |
| Хост | VM, 6 vCPU, без GPU |
| Факт | `frigate ~535%`, load ~19 |

`535%` в терминах Frigate — это 5.35 ядра из 6. Load 19 означает, что
процессы постоянно стоят в очереди: CPU не просто занят, его не хватает.

## 3. Оценка по компонентам

Оценки — на основе кода, документации Frigate и типичных цифр software-декода;
их нужно подтвердить замерами (раздел 4). Сумма сходится к ~535%.

| Компонент | Доля | Почему |
| --- | --- | --- |
| **Декод H.264, 13 ffmpeg** | **55–70%** | каждый ffmpeg декодирует все входные ~25 fps, затем `fps=1..5` выбрасывает кадры; 1080p H.264 software-декод ≈ 0.25–0.5 ядра на поток |
| CPU-детектор TFLite | 8–15% | 4 камеры × 5 fps × 1–3 региона; инференс 320×320 на 3 потоках |
| Motion (numpy/OpenCV/SciPy) | 5–10% | resize + percentile + `gaussian_filter` + `absdiff` + `threshold` + `dilate` + `findContours` на кадр |
| Tensor prep | 5–10% | кроп YUV → RGB → resize → transpose → float/normalize → копия в SHM, на каждый регион |
| Распознавание лиц | 3–8% | FaceNet small на CPU поверх детекций person |
| Трекер + main-loop | 5–10% | Norfair + `TrackedObjectProcessor` в одном Python-потоке (GIL) |
| Output (preview/birdseye) | 5–10% | WebP/ffmpeg-сегменты превью + композит birdseye + mpeg1 |
| API/БД/UI/stats | 2–5% | FastAPI, SQLite, MQTT, stats |

### Почему декод такой дорогой

- H.264 — inter-frame кодек: чтобы получить кадр N, нужно декодировать
  I-кадр и все P/B-кадры до него. Пропуск кадров **после** декодера не
  экономит работу.
- 13 потоков × 25 fps = 325 декодируемых кадров/с. Даже 0.02–0.04 ядра на
  кадр-секунду даёт 4–6 ядер.
- `-threads 2` на каждый ffmpeg = до 26 потоков декода на 6 vCPU. Это
  оверсубскрипция: потоки конкурируют, latency растёт, load 19.
- Запись (`-c copy`) почти бесплатна, но занимает ещё 13 процессов и
  сетевых соединений.

### Почему Python-часть всё равно важна

Даже если декод — 60%, оставшиеся 40% (2.4 ядра) — это Python/numpy/OpenCV.
Их можно уменьшить в 3–10 раз:

- motion на Rust/SIMD: ~1.3 мс на кадр 720p против ~5–20 мс в Python;
- tensor prep без OpenCV и лишних копий: в 2–4 раза быстрее;
- трекер без Norfair: в 3–5 раз быстрее;
- отсутствие SHM/ZMQ/pipe-копий: минус 2–3 копии кадра на детекцию;
- отсутствие GIL: main-loop масштабируется по камерам.

## 4. Как измерить (обязательно до решений)

### 4.1 Per-process CPU

```bash
# Frigate отдаёт cpu/cpu_average по каждому процессу
curl -s http://127.0.0.1:5000/api/stats | jq '.processes'
```

Ищите `ffmpeg`, `capture`, `detect`, `detector`, `output`, `frigate`.

```bash
# Живой per-thread/per-process срез
pidstat -p $(pgrep -f 'frigate|ffmpeg' | tr '\n' ',' | sed 's/,$//') 1 30
```

### 4.2 Профиль Python

```bash
pip install py-spy
py-spy record -o /tmp/frigate-main.svg --pid <main_pid> --duration 60
py-spy record -o /tmp/frigate-detect.svg --pid <detect_pid> --duration 60
```

Смотрите, сколько в `improved_motion.detect`, `create_tensor_input`,
`norfair`, `object_processing`, `cv2.*`, `scipy.*`.

### 4.3 Отдельно декод

Для одной камеры, без Frigate:

```bash
# как сейчас: декодируем всё, отдаём 5 fps
/usr/bin/time -v ffmpeg -hide_banner -loglevel error \
  -i 'https://…/index.m3u8' -t 60 -an \
  -vf fps=5,scale=1280:720 -f null -

# keyframe-only: декодируем только I-кадры
/usr/bin/time -v ffmpeg -hide_banner -loglevel error \
  -skip_frame nokey -i 'https://…/index.m3u8' -t 60 -an \
  -vf fps=5,scale=1280:720 -f null -
```

Сравните `User time`/`System time`. Разница — потенциальная экономия.

### 4.4 Субпотоки GCOM

```bash
curl -s 'https://smart.10g-com.ru/hls/00000034/index.m3u8'
```

Если в master-playlist есть варианты (`RESOLUTION=640x360`, `BANDWIDTH=…`),
detect можно переключить на субпоток. Это уменьшает и декод, и motion.
Если вариантов нет — остаются keyframe-only и hwaccel.

### 4.5 Полный pipeline

```bash
/usr/bin/time -v docker exec frigate sh -c 'true'  # не то; лучше:
docker stats --no-stream frigate
# или на хосте:
pidstat -G ffmpeg 1 30
```

## 5. Быстрые победы (Phase 0)

Их можно сделать **до** переписывания; часть — в вашем
`render_config.py`, часть — в UI/конфиге.

### 5.1 Выключить birdseye

В конфиге birdseye не задан, а default — `enabled: true`
(`frigate/config/camera/birdseye.py`). Birdseye постоянно копирует кадры
камер, композит canvas и кодирует mpeg1, даже если никто не смотрит.

```yaml
birdseye:
  enabled: false
```

Ожидаемо: −10–30% общего CPU (зависит от активности).

### 5.2 Keyframe-only для motion-only камер

9 камер сейчас имеют `detect.enabled: false`, `fps: 1`, но декодируют все
25 fps. Добавьте input-аргумент:

```yaml
input_args: -skip_frame nokey -use_wallclock_as_timestamps 1 -fflags +genpts ...
```

`-skip_frame nokey` должен стоять **до** `-i`. Декодируются только I-кадры
(обычно 1 на 1–4 с). Motion будет проверяться реже, но для `mode: motion`
этого достаточно; запись всё равно идёт отдельным `-c copy`-потоком.

Ожидаемо: декод 9 камер падает в 10–25 раз; суммарно −25–40% CPU.
Обязательно проверить, что motion-запись не пропускает события.

### 5.3 Субпоток для detect

Если GCOM отдаёт несколько variant'ов — использовать младший для detect,
старший оставить для записи. Это лучший вариант: декод 640×360 вместо
1080p — в 4–9 раз меньше работы, и motion дешевле.

### 5.4 `-threads 1` для 1 fps камер

Сейчас глобально `-threads 2`. Для камер, которым нужен 1 кадр в секунду,
второй поток декодера бесполезен и только создаёт конкуренцию.

```yaml
ffmpeg:
  global_args: [-hide_banner, -loglevel, warning, -threads, 1]
```

Ожидаемо: −5–15%, плюс меньше jitter.

### 5.5 Hardware decode

Проверьте, есть ли у VM GPU/QSV:

```bash
ls -l /dev/dri
vainfo
```

Если есть — `hwaccel_args: preset-vaapi` (Intel) или `preset-nvidia-h264`.
Если нет — самый дешёвый большой выигрыш: перенести на mini-PC с Intel
N100/i3-1220P (QSV) или добавить GPU. Аппаратный декод 13 потоков для QSV —
рутина; CPU освобождается почти полностью.

### 5.6 Детектор

- Оставить модель 320×320 и integer input (TFLite уже int).
- Если есть USB-порт и возможность проброса — Coral USB (~$60) снимает
  инференс с CPU. На VM проброс USB может быть проблемой.
- Альтернатива: вынести детектор на отдельный хост/Raspberry Pi через
  ZMQ-прокси (Frigate это умеет для некоторых детекторов).
- OpenVINO на Intel iGPU/NPU — если появится Intel-хост.

### 5.7 Лица

- Оставить только на приоритетных камерах (уже так).
- `save_attempts: 500` — это про сохранение снимков, не про инференс.
- Если лица нужны не в реальном времени — обрабатывать асинхронно, с
  меньшей частотой, или на отдельном хосте.

### 5.8 Прочее

- `detect.fps` 5 → 4 или 3 на приоритетных (проверить качество).
- Preview: если приложение может жить с меньшим fps/качеством — снизить.
- Проверить, что go2rtc не транскодирует (`#video=h264` без `#hardware` —
  это proxy, не транскод; так и должно быть).
- Проверить `shm_size` и tmpfs: при нехватке SHM растут dropped frames и
  рестарты, что выглядит как CPU-проблема.

### Ожидаемый эффект Phase 0

| Сценарий | CPU |
| --- | --- |
| Сейчас | ~535% |
| Birdseye off + keyframe-only + threads 1 | ~250–350% |
| + субпоток detect | ~150–250% |
| + hwaccel (QSV/NVDEC) | ~80–150% |
| + rewrite (Rust) | ~50–100% |

Цифры — ориентиры; всё зависит от GOP, сцены и активности.

## 6. Что даст переписывание, а что нет

### Даст

- Убрать Python/numpy/OpenCV/SciPy с hot-path: motion, tensor prep, трекер,
  main-loop.
- Убрать лишние копии: pipe → SHM → ZMQ → SHM → numpy.
- Убрать GIL и 50+ процессов; один процесс с потоками/задачами.
- Предсказуемая latency и память; меньше рестартов и jitter.
- Возможность батчинга инференса и тонкой настройки под железо.
- Проще добавить hwaccel, keyframe-only, субпотоки, ROI-детекцию.

### Не даст

- Не ускорит сам H.264-декод. Это libavcodec/железо, а не язык.
- Не уберёт необходимость декодировать поток, если нужен motion.
- Не заменит аппаратный декодер и субпоток.
- Не сделает инференс быстрее, если детектор уже на Coral/NPU.

**Вывод:** rewrite — это про оставшиеся 30–40% и про архитектурную
устойчивость. Главные 60–70% лечатся конфигом и железом.

## 7. Приоритет действий

1. Замерить (раздел 4), зафиксировать baseline.
2. Сделать Phase 0 (раздел 5) и повторить замер.
3. Если после Phase 0 CPU всё ещё мешает — запускать MVP на Rust
   (Phase 1) для 4 приоритетных камер.
4. Если после Phase 0 CPU устраивает — rewrite можно отложить или сузить
   до motion/tensor/tracker-модулей.
