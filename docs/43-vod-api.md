# 43. API: clip.mp4 и VOD/HLS (M7.6)

## Клип по диапазону

```
GET /api/{camera}/start/{start}/end/{end}/clip.mp4
```

- сегменты `main`, при пустом результате — `sub` (как в Frigate);
- `remux_clip` пишет concat-лист во временный каталог и запускает FFmpeg
  с `-c copy` в `pipe:`;
- ответ `video/mp4`, `Cache-Control: no-store`;
- нет записей → 404, `end <= start` → 400.

## Клип события

```
GET /api/events/{event_id}/clip.mp4
```

Диапазон: `[start_time, end_time]`; для незавершённого события —
`start + 10 с` (минимум `start + 0.5`). Дальше тот же `build_clip`.

## VOD/HLS

```
GET /api/vod/{camera}/start/{start}/end/{end}/master.m3u8
GET /api/vod/{camera}/start/{start}/end/{end}/index.m3u8
GET /api/vod/{camera}/start/{start}/end/{end}/init.mp4
GET /api/vod/{camera}/start/{start}/end/{end}/seg_00001.m4s
```

- при первом запросе `master.m3u8` генерируется fMP4-HLS (`export_hls`,
  сегменты по 6 с) в `<vod_dir>/<camera>/<start>-<end>/`;
- повторный запрос отдаёт закешированный `index.m3u8`;
- `master.m3u8` — алиас `index.m3u8` (одна дорожка, без variant-плейлиста);
- имена файлов ограничены белым списком (`master/index.m3u8`, `init.mp4`,
  `seg_<digits>.m4s`) — path traversal невозможен;
- `vod_dir` по умолчанию `$TMPDIR/strazh-vod`, задаётся `--vod-dir`.

## Тесты

- `is_safe_vod_file` — разрешённые и запрещённые имена;
- клип/событие/VOD без записей → 404 (FFmpeg не запускается);
- `remux_clip` чистит список при отсутствии FFmpeg;
- аргументы `clip_args`/`hls_args` (M6.4).

## Ограничения

- Клип буферизуется в памяти; для длинных диапазонов нужен streaming-body.
- HLS-кеш не чистится и не ограничен по размеру.
- Нет HTTP Range и `HEAD`.
- Нет nginx-vod JSON-маппинга Frigate 0.19; клиенты должны использовать
  `master.m3u8` или `clip.mp4`.
- Аудио копируется как есть.

## Ссылки

- `crates/strazh-record/src/vod.rs`.
- `docs/36-vod.md`, `docs/42-events-api.md`.
