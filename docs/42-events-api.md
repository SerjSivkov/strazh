# 42. События: персистентность и API (M7.5)

## Запись событий

Раньше события жили только в памяти `EventManager` и уходили в MQTT. Теперь
камера пишет их в SQLite (`events`) при каждом изменении:

| change | действие |
| --- | --- |
| `Started` | `INSERT` с `end_time = NULL` |
| `Updated` | `UPSERT` (зоны, score) |
| `Ended` | `UPSERT` с `end_time` |
| снапшот сохранён | `UPDATE has_snapshot=1, snapshot_path=...` |

- соединение открывается в потоке камеры (`RecordDb::open`), WAL допускает
  параллельные записи;
- путь индекса резолвится один раз в `run()`: `--db-path` или
  `<recordings_dir>/../frigate.db`;
- ошибки записи логируются, поток не останавливается.

`data` хранится как JSON:

```json
{"box": [x1, y1, x2, y2], "region": [...], "score": 0.91, "top_score": 0.93}
```

Координаты нормализованы (как в MQTT-сообщениях).

## API

```
GET /api/events?camera=cam&label=person&after=...&before=...&limit=100
GET /api/events/{id}
GET /api/events/{id}/snapshot.jpg
GET /api/events/{id}/thumbnail.jpg
```

Ответ:

```json
{
  "id": "…", "camera": "cam", "label": "person", "sub_label": null,
  "start_time": 1764890000.0, "end_time": 1764890010.0,
  "false_positive": null, "zones": ["yard"], "entered_zones": ["yard"],
  "has_clip": false, "has_snapshot": true,
  "snapshot_path": "/snapshots/cam-….jpg",
  "data": {"box": [...], "score": 0.91},
  "thumbnail": "/api/events/…/thumbnail.jpg",
  "snapshot": "/api/events/…/snapshot.jpg",
  "clip": "/api/events/…/clip.mp4"
}
```

- фильтры `camera`/`label`/`after`/`before`/`limit` (1–1000, по умолчанию
  100), сортировка по `start_time DESC`;
- неизвестная камера в фильтре → 404;
- нет БД → 503;
- snapshot/thumbnail читают файл из `snapshot_path`; нет файла → 404.

## Тесты

- БД: upsert/end/snapshot, фильтры по камере/лейблу/времени, лимит.
- HTTP: список с URL-ами, событие по id, выдача JPEG, 404.

## Ограничения

- `clip` URL пока отдаёт 404 — эндпоинт появится в M7.6.
- Нет `false_positive` PATCH, `sub_label` из распознавания лиц (M8).
- Нет ретеншена событий (в Frigate — по дням записей).
- `data.box` нормализован, а Frigate отдаёт пиксели; при необходимости
  пересчитаем по `detect.width/height` в API.

## Ссылки

- `crates/strazh-record/src/db.rs`.
- `docs/28-events.md`, `docs/30-mqtt.md`.
