# 34. SQLite-индекс записей (M6.2)

`strazh-record::RecordDb` — совместимое подмножество схемы Frigate.

## Таблицы

```sql
recordings (
  id, camera, path, start_time, end_time, duration,
  motion, objects, stream_type,
  local_date, local_hour
)

events (
  id, camera, label, sub_label, start_time, end_time,
  false_positive, zones, entered_zones,
  has_clip, has_snapshot, snapshot_path, data
)
```

- WAL + `synchronous=NORMAL`: API может читать во время записи.
- Индексы `(camera, start_time)` на обеих таблицах.
- `local_date`/`local_hour` берутся из имени сегмента, а не из TZ
  процесса — summary совпадает с путём на диске.

## Вставка

`RecordManager` при переносе сегмента пишет строку:

```rust
NewRecording {
    camera, path, start_time, end_time, duration,
    motion: 0, objects: 0, stream_type: "main",
    local_date, local_hour,
}
```

## Выборки

- `recordings_between(camera, start, end)` — сегменты для VOD/clip;
- `recordings_before(cutoff)` — для retention;
- `delete_recordings(ids)`;
- `summary(camera)` — дни и часы:

```rust
DaySummary {
    day: "2026-12-05",
    events: 0,
    hours: [
        HourSummary { hour: "04", duration: 3600, motion: 1, objects: 2, events: 0 },
        ...
    ]
}
```

`events` пока 0: таблица событий создана, но запись событий в БД —
M7 (после API-контракта).

## Интеграция в runner

```bash
strazh run --config … \
  --record-dir /tmp/strazh-cache \
  --recordings-dir /media/frigate/recordings \
  --db-path /media/frigate/frigate.db
```

- `RecordManager` крутится в отдельном потоке каждые 5 секунд;
- переносит завершённые сегменты и индексирует их;
- при ошибке БД камеры продолжают работать, менеджер логирует warning.

## Тесты

10 тестов в `strazh-record`:

- вставка/чтение записи;
- summary по локальным дате/часу;
- выборка и удаление старых записей;
- перенос + индексация;
- парсинг/перенос сегментов (M6.1).

## Ограничения

- `motion`/`objects` в recordings пока 0; счётчики появятся вместе с
  событиями/MQTT.
- Схема неполная относительно Frigate (нет `recordings` sub-потоков,
  `previews`, `timeline`, `regions`).
- Нет миграций; `CREATE TABLE IF NOT EXISTS`.
- API-запросы — M7.

## Ссылки

- `crates/strazh-record/src/db.rs`, `manager.rs`.
- `docs/33-recordings.md`.
