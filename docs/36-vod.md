# 36. VOD, clip.mp4 и HLS (M6.4)

Экспорт произвольного интервала из сегментов записи.

## Почему concat + `-c copy`

Записи уже лежат готовыми MP4-сегментами. Перекодировать их при каждом
запросе дорого, поэтому клип собирается concat-демультиплексором FFmpeg с
`-c copy`, как в Frigate. Для первого и последнего сегмента пишутся
`inpoint`/`outpoint` — обрезка без перекодирования (по ключевым кадрам).

## Модуль

`crates/strazh-record/src/vod.rs`:

```rust
load_segments(&db, camera, start, end, Some("main")) -> Vec<VodSegment>
build_concat_list(&segments, start, end) -> String
clip_args(&list, output) -> Vec<OsString>
export_clip(ffmpeg, &segments, start, end, output, work_dir)
hls_args(&list, out_dir, segment_time)
export_hls(ffmpeg, &segments, out_dir, segment_time, work_dir)
```

### Concat-лист

```
file '/media/frigate/recordings/2026-12-05/03/cam/1764890000.000000.mp4'
inpoint 3
file '.../1764890010.000000.mp4'
outpoint 8
```

- `inpoint` — секунды от начала сегмента до `start`;
- `outpoint` — секунды от начала сегмента до `end`;
- одинарные кавычки в пути экранируются как `'\''`.

### clip.mp4

```bash
ffmpeg -hide_banner -y -protocol_whitelist pipe,file \
  -f concat -safe 0 -i list.txt \
  -c copy -movflags frag_keyframe+empty_moov -f mp4 out.mp4
```

`frag_keyframe+empty_moov` позволяет позже стримить клип в HTTP без
перезаписи (тот же набор аргументов, но `pipe:` вместо файла).

### HLS

```bash
ffmpeg ... -i list.txt -c copy -f hls \
  -hls_playlist_type vod -hls_segment_type fmp4 \
  -hls_fmp4_init_filename init.mp4 -hls_time 6 \
  -hls_segment_filename <out>/seg_%05d.m4s <out>/index.m3u8
```

- fMP4-сегменты играются браузерами без транскодинга;
- плейлист `VOD` (не live), сегменты нарезаются по ключевым кадрам;
- API будет отдавать `index.m3u8` по маршруту `.../master.m3u8`.

## CLI

```bash
strazh clip \
  --db /media/frigate/frigate.db \
  --camera gcom_00000040 \
  --start 1764890000 --end 1764890060 \
  --output /tmp/clip.mp4
```

`--stream sub` — если main-история уже удалена. `--work-dir` задаёт каталог
для временного списка (по умолчанию — каталог выходного файла).

## Тесты

6 тестов: in/out points, экранирование кавычек, аргументы clip/HLS,
фильтрация по камере/диапазону/типу потока, очистка списка при ошибке
запуска FFmpeg.

## Ограничения

- Точность обрезки — до ключевого кадра (без перекодирования).
- Нет nginx-vod JSON-маппинга (Frigate 0.19): HLS генерируется на лету
  целиком для запрошенного диапазона.
- HLS-сегменты не кешируются между запросами; кеш — задача API (M7.6).
- Аудио копируется как есть; при несовместимых кодеках нужен `-c:a aac`.

## Ссылки

- `crates/strazh-record/src/vod.rs`.
- `docs/33-recordings.md`, `docs/34-index.md`.
