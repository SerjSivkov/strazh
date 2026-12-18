# 33. Запись: раскладка сегментов (M6.1)

FFmpeg уже пишет сегменты в cache (`-f segment -segment_format mp4`,
`-c:v copy`). `strazh-record` переносит завершённые сегменты в раскладку
Frigate.

## Имена сегментов

FFmpeg:

```
<camera>@%Y%m%d%H%M%S%z.mp4
gcom_00000080@20261205034142+0300.mp4
```

`parse_segment_name` разбирает:

- `camera`;
- unix `start_time` (из локального времени + offset);
- `local_date` (`2026-12-05`) и `local_hour` (`03`) — для пути.

## Путь

```
<recordings>/YYYY-MM-DD/HH/<camera>/<start_time:.6>.mp4
/media/frigate/recordings/2026-12-05/03/gcom_00000080/1796425302.000000.mp4
```

`move_segment` создаёт каталоги и делает `rename`; если cache и recordings
на разных ФС (EXDEV), копирует и удаляет исходник.

## RecordManager

```rust
let manager = RecordManager::new(cache_dir, recordings_dir, 10.0);
let moved = manager.process()?; // только завершённые сегменты
```

- `process()` сканирует cache;
- пропускает самый свежий сегмент, пока он пишется: `now - mtime <
  segment_time + 2s`;
- переносит остальные, возвращает `MovedSegment { segment, target }`;
- ошибки переноса логируются и не останавливают остальные файлы.

`process_at(now)` — версия с явными часами для тестов.

## Тесты

6 тестов:

- парсинг имени (камера, timestamp, дата/час);
- отказ на невалидных именах;
- target path;
- перенос файла;
- перенос завершённого сегмента;
- пропуск свежего сегмента.

## Ограничения

- Индекс SQLite — M6.2.
- Retention — M6.3.
- Preview — M6.4.
- Clip/VOD — M6.5/M7.
- `process()` вызывается вручную/из раннера (интеграция — M6.2).
- Формат сегментов — MP4, как у Frigate; fMP4-муксинг через libav —
  будущая оптимизация (сейчас ffmpeg `-c copy`).

## Ссылки

- `crates/strazh-record/src/segment.rs`, `manager.rs`.
- `crates/strazh-capture` (`RecordOutput`).
- `docs/12-frame-pipeline.md`.


## Защита от пустых сегментов (2026-12-18)

FFmpeg создаёт файл следующего сегмента **до** записи кадров. Если
поток GCOM обрывается (404/таймаут), файл остаётся нулевым, а старый
код переносил его в `recordings` — в сводке часа появлялась «минута
видео» вместо нормальной записи.

Исправление:

- `scan_cache`/`process_at` пропускают файлы `len() == 0`;
- grace period увеличен с `segment_time + 2` до `segment_time + 5`
  (файл должен быть неактивным как минимум 15 с при 10-секундных
  сегментах);
- `move_segment` дополнительно отклоняет пустые файлы;
- тесты `skips_empty_segment`, `move_segment_rejects_empty_file`.

Очистка уже скопированных пустых файлов на хосте:

```bash
find /media/frigate/recordings -name '*.mp4' -size 0 -delete
```
