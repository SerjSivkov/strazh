# 39. API: summary записей (M7.2)

`GET /api/{camera}/recordings/summary` — почасовая сводка для таймлайна.

## Ответ

```json
[
  {
    "day": "2026-12-05",
    "events": 0,
    "hours": [
      {"hour": "04", "duration": 10, "motion": 0, "objects": 0, "events": 0},
      {"hour": "03", "duration": 20, "motion": 2, "objects": 0, "events": 0}
    ]
  }
]
```

- дни и часы — по локальному времени, записанному в `recordings.local_date`
  / `local_hour` при переносе сегмента;
- `duration` — суммарная длительность записей в секундах;
- `events` пока 0: события в БД ещё не пишутся (M7.5).

## Реализация

`RecordDb::summary(camera)` уже группирует по `local_date`/`local_hour`;
`DaySummary`/`HourSummary` теперь `Serialize`.

Обработчик:

1. проверяет камеру в конфиге → 404;
2. требует `db_path` → 503, если API запущен без индекса;
3. открывает SQLite на запрос в `spawn_blocking` (WAL позволяет читать
   параллельно с записью);
4. ошибки БД → 500 `{"success": false, "message": ...}`.

## Тесты

- `recordings_summary_groups_hours`: три записи → 1 день, 2 часа,
  `duration=20` для часа `03`.
- `recordings_summary_validates_camera_and_db`: неизвестная камера → 404,
  без БД → 503.

## Ограничения

- Нет параметра `timezone` (Frigate принимает IANA-зону); используем
  локальное время, сохранённое в индексе.
- Нет разделения main/sub (в индексе есть `stream_type`, но summary
  агрегирует всё).
- Открытие соединения на каждый запрос — осознанный компромисс; при
  необходимости добавим пул.

## Ссылки

- `crates/strazh-api/src/lib.rs`.
- `docs/34-index.md`.
