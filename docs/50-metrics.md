# 50. Метрики захвата (M2.7)

`FfmpegSource::metrics()` отдаёт снимок счётчиков, runner пишет их в лог
раз в `--stats-interval` и в `/api/stats`.

## CaptureMetrics

```rust
CaptureMetrics {
    frames: u64,
    bytes: u64,
    read_total_ms: f64,
    read_max_ms: f64,
    pool_available: usize,
    pool_capacity: usize,
}
```

- `frames`/`bytes` — прочитано с момента запуска;
- `read_total_ms`/`read_max_ms` — время, проведённое в `next_frame`
  (блокирующее чтение из pipe: декод + pipe + пейсинг ffmpeg);
- `avg_read_ms()` — `read_total_ms / frames`;
- `pool_available`/`pool_capacity` — свободные буферы `FramePool`
  (capacity 8).

## Почему не «чистая» latency декода

С дочерним ffmpeg декод и пейсинг не разделить: `read_exact` ждёт кадр,
который ffmpeg декодирует и отдаёт в реальном времени. Для realtime-потока
`avg_read_ms ≈ 1000/fps`; для файла без `-re` — фактическое время декода.
Метрика честно называется «read wait», а не decode latency.

## Лог

```text
camera=gcom_00000040 frames=312 fps=5.0 read_ms=198.4 read_max_ms=241.7
bytes=123456789 pool_available=7 pool_capacity=8 motion_ms=1.9 …
```

`fps` теперь считается за интервал, а не за всё время работы (раньше
усреднялся с момента старта).

## API

`/api/stats` → `cameras.<cam>`:

```json
{"frames": 312, "capture_fps": 5.0, "read_wait_ms": 198.4,
 "pool_available": 7, "pool_capacity": 8}
```

## Ограничения

- `skipped` в keyframe-режиме не виден: ffmpeg отбрасывает кадры до
  записи в pipe, счётчика нет.
- `queue depth` = свободные буферы пула; отдельной очереди кадров нет
  (чтение блокирующее).
- `drops` не считаются: при занятом пуле `acquire()` блокируется, а не
  теряет кадр.
- Для точной latency декода нужен in-process libav* (M2.5) с
  `AVFrame`-таймстампами.

## Тесты

`pool_reports_usage` — capacity/available до/после `acquire`/`drop`;
`CaptureMetrics::avg_read_ms` покрыт косвенно через конструктор.

## Ссылки

- `crates/strazh-capture/src/lib.rs`.
- `crates/strazh-core/src/frame.rs`, `docs/38-api.md`.
