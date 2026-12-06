# 12. Кадры и capture: пул, режимы, замеры

## 1. FramePool

Раньше `FfmpegSource` читал кадр в `Vec<u8>` и делал `clone()` на каждый кадр
(1.38 МБ для 1280×720 YUV420p). Теперь буферы переиспользуются.

```
FramePool (на камеру, 8 буферов)
   │ acquire()
   ▼
FrameBuffer (Vec<u8> из пула)
   │ read_exact()
   ▼
Frame { Arc<FrameBuffer> }  ──► motion
   │                        ──► detect
   │                        ──► preview
   ▼ drop последнего Arc
FrameBuffer возвращается в пул (Condvar::notify_one)
```

- `FramePool::new(frame_size, capacity)` предвыделяет буферы.
- `acquire()` блокируется, если все буферы заняты: это backpressure, а не
  рост памяти.
- `Frame` неизменяем; потребители делят его через `Arc` без копий.
- Для тестов остался `Frame::new(Vec<u8>)` — непуловый буфер.

Файлы: `crates/strazh-core/src/frame.rs`, ADR-0006.

### Замер (локальный, throughput)

До пула (10 с, 1280×720, 5 fps, файл):

```
frames: 5881, cpu (self): 9.066 s → 1.54 ms/кадр
```

После пула:

```
frames: 5993, cpu (self): 8.779 s → 1.46 ms/кадр
```

Экономия ~5% на кадр; на реальном потоке 5 fps это ~0.4% ядра на камеру.
Главное — нет аллокаций и копий на кадр, что важно при fan-out.

## 2. Режимы capture

`CaptureMode`:

| Режим | FFmpeg | Когда |
| --- | --- | --- |
| `Full` | декодирует все кадры, `fps`/`scale` после декодера | приоритетные камеры, 5 fps |
| `Keyframe` | `-skip_frame nokey` до `-i` | motion-only, ~1 fps |

`Keyframe` добавлен в `FfmpegSource::spawn`: аргумент ставится перед `-i`,
после `input_args` и hwaccel.

### Замер на сервере (камера 34, 15 с)

| Режим | CPU | Экономия |
| --- | ---: | ---: |
| full, 5 fps | 1.883 s | — |
| keyframe, 5 fps | 0.797 s | 2.36× |
| full, 1 fps | 1.548 s | — |
| keyframe, 1 fps | 0.555 s | 2.79× |

Подробности — `docs/10-server-baseline.md`, ADR-0004.

## 3. Record output

`RecordOutput` добавляет в тот же ffmpeg-процесс второй output:

```bash
-f segment -segment_time 10 -segment_format mp4 -reset_timestamps 1 \
  -strftime 1 -c:v copy -c:a aac /cache/cam@%Y%m%d%H%M%S%z.mp4
```

- видео не перекодируется (`-c:v copy`) — CPU почти не тратится;
- аудио: `-c:a aac` или `-an`;
- detect-output (`rawvideo pipe:`) идёт после record-output, как в Frigate.

Проверка локально:

```bash
strazh-bench --input /tmp/strazh-test.mp4 --duration 6 \
  --record-dir /tmp/strazh-rec --camera test
ls -lh /tmp/strazh-rec
ffprobe -v error -show_entries format=duration,size \
  -of default=nw=1 /tmp/strazh-rec/test@*.mp4
```

На сервере сегменты пишутся в `/tmp/cache` (tmpfs) или в указанный каталог;
перенос в `/media/frigate/recordings` и индекс SQLite — M6.

## 4. Как запустить

```bash
# full decode
strazh-bench --input 'https://…/index.m3u8' --duration 30 --fps 5

# keyframe-only
strazh-bench --input 'https://…/index.m3u8' --duration 30 --fps 1 --mode keyframe

# на сервере (кросс-сборка/сборка на сервере)
MODE=keyframe DURATION=30 ./bench/remote.sh
```

`strazh-bench` печатает:
- `decode+read` — время блокирующего чтения кадра;
- `motion` — время детектора;
- `cpu (self)` — Rust-процесс;
- `cpu (ffmpeg)` — дочерний ffmpeg (через `RUSAGE_CHILDREN` после `wait`);
- `cpu (total)` — сумма.

## 5. Текущие ограничения

- Пул фиксированного размера 8; при долгом удержании кадра декодер
  блокируется. Это осознанный backpressure.
- `Frame` пока YUV420p; NV12/RGB24 — типы есть, но пайплайн их не создаёт.
- Декод всё ещё в дочернем ffmpeg (ADR-0003). In-process libav уберёт pipe и
  позволит hwaccel/zero-copy.
- Нет метрик `pool.available()` в stats; добавим в M2.7.

## 6. Следующие шаги

- M2.3: запись сегментов в том же ffmpeg-процессе (`-f segment`, `-c:v copy`).
- M2.4: supervisor с restart/backoff.
- M2.5: `LibavSource` за feature flag.
