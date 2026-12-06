# 40. API: snapshot из записи (M7.3)

`GET /api/{camera}/recordings/{ts}/snapshot.jpg?height=360` — кадр из
записи на момент `ts` (Unix-секунды, допускается дробное).

## Как выбирается запись

`RecordDb::recording_at(camera, ts)`:

```sql
SELECT ... FROM recordings
WHERE camera = ?1 AND start_time <= ?2 AND end_time >= ?2
ORDER BY stream_type ASC, start_time DESC
LIMIT 1
```

- `stream_type ASC` — `main` раньше `sub` (как в Frigate);
- при нескольких перекрывающихся сегментах берётся самый поздний.

## Извлечение кадра

`strazh-record::snapshot_from_recording`:

```bash
ffmpeg -hide_banner -loglevel error \
  -ss <ts - start_time> -i <segment> \
  -frames:v 1 [-vf scale=-2:360] \
  -f image2 -c:v mjpeg -q:v 3 pipe:1
```

- `-ss` до `-i` — seek по ключевому кадру, без декодирования всего сегмента;
- JPEG отдаётся из памяти, без временных файлов;
- `height` опционален, ширина сохраняет пропорции.

Обработчик выполняет всё в `spawn_blocking`, чтобы FFmpeg не блокировал
tokio-runtime.

## Ответы

| Ситуация | Код |
| --- | --- |
| кадр получен | 200, `image/jpeg`, `Cache-Control: no-store` |
| камера не в конфиге | 404 |
| записи на этот момент нет | 404 |
| API без `db_path` | 503 |
| FFmpeg/БД упали | 500 |

## Тесты

- `snapshot_args_seek_before_input` — `-ss` раньше `-i`, масштаб, `pipe:1`;
- `missing_ffmpeg_is_io_error`;
- `recording_at` предпочитает `main`;
- HTTP: нет записи → 404.

## Ограничения

- Только JPEG (Frigate также отдаёт PNG).
- Нет кеша кадров: повторный запрос снова запускает FFmpeg.
- Нет проверки `height` на разумные границы (0 → ошибка FFmpeg).

## Ссылки

- `crates/strazh-record/src/extract.rs`.
- `docs/39-recordings-api.md`.
