# 37. Preview frames (M6.5)

Кадры для таймлайна и превью событий: 1 кадр/с на камеру.

## Раскладка

```
<preview_dir>/<camera>/<YYYY-MM-DD>/<unix_ts>.jpg
```

Например:

```
/tmp/preview/gcom_00000040/2026-12-05/1764890000.000.jpg
```

Плоское имя с Unix-временем позволяет API находить кадр по диапазону без
БД, а разбиение по дням не создаёт 86 400 файлов в одном каталоге.

## Конфиг

```rust
PreviewConfig {
    fps: 1.0,           // 0 — выключено
    width: 640,         // 0 — без масштабирования
    quality: 70,        // JPEG
    retention_hours: 24,
}
```

- кадр пишется не чаще, чем `1/fps` секунд (`PreviewWriter::is_due`);
- при `width < исходной` — bilinear downscale с сохранением пропорций;
- JPEG вместо WebP Frigate: без лишней зависимости, контракт API тот же
  (список `{time, path}` + URL на файл).

## Runner

```bash
strazh run --config … \
  --preview-dir /tmp/preview \
  --preview-fps 1
```

- конвертация YUV→RGB выполняется только когда кадр «due», т.е. раз в
  секунду, а не на каждом кадре;
- раз в час `PreviewWriter::cleanup` удаляет кадры старше
  `retention_hours` и пустые дневные каталоги;
- при ошибке записи/конвертации — `warn`, поток не останавливается.

## API (M7.4)

`/api/preview/{camera}/start/{s}/end/{e}/frames` использует
`list_frames(root, camera, start, end)`:

```json
[
  {"time": 1764890000.0, "frame": "/api/preview/cam/1764890000.000.jpg"}
]
```

## Оценка места

640×360 JPEG q70 ≈ 20–30 КБ. При 1 fps и 24 часах хранения:
~2 ГБ/камеру/сутки, 13 камер ≈ 26 ГБ. `width=480` и `quality=60` дают
примерно вдвое меньше.

## Тесты

6 тестов: частота записи, downscale с сохранением пропорций, bilinear
resize, список по диапазону, retention, санитизация имени камеры.

## Ограничения

- Нет WebP и нет нарезки preview-видео (Frigate 0.19 хранит preview-клипы).
- Кадры не индексируются в SQLite — поиск по каталогам.
- `frame_time` — системное время; для файлового источника с `loop` оно не
  совпадает с PTS.

## Ссылки

- `crates/strazh-record/src/preview.rs`.
- `docs/29-snapshots.md`.
