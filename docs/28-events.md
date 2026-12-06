# 28. События (M5.3)

`strazh-events` — жизненный цикл событий: start / update / end.

## Состояния

```
track впервые появился (score >= min_score)
        │
        ▼
     Started ──► Updated (пока track.disappeared == 0)
        │
        │ нет детекций post_capture секунд
        ▼
      Ended
```

- Событие создаётся на трек, а не на детекцию — один человек = одно событие.
- `id = "{start_time:.6}-{camera}-{track_id}"`.
- `start_time` — `track.start_time`, `end_time` обновляется, пока объект
  виден.
- `post_capture` (default 5 с) — сколько ждать после последней детекции.
- `min_score` (default 0.5) — порог для создания события.

## `Event`

```rust
Event {
    id, camera, label, sub_label: Option<String>,
    start_time, end_time: Option<f64>,
    false_positive: Option<bool>,
    zones, entered_zones,
    has_clip, has_snapshot,
    data: EventData {
        box_norm, region_norm,   // [x1,y1,x2,y2] 0..1
        score, top_score,
        rect, region,            // пиксели для снапшотов
    },
}
```

Зоны берутся из `ZoneUpdate` (union `current_zones` и `entered_zones`).

## Интеграция в runner

```rust
let mut event_manager = EventManager::new(
    EventConfig::default(), camera.name, detect.width, detect.height,
);

let changes = event_manager.update(frame_time, &tracks, &zone_updates);
for change in changes {
    match change.kind {
        Started => log "event started",
        Ended => log "event ended",
        Updated => {}
    }
}
```

В stats: `events_started_total`, `events_ended_total`, `active_events`.

## Тесты

8 тестов:

- старт события по треку;
- низкий score игнорируется;
- update активного события;
- end через `post_capture`;
- end, когда трек удалён трекером;
- зоны копируются в событие;
- два трека → два события;
- `mark_false_positive`.

## Ограничения

- Нет снапшотов/клипов — M5.4/M6.
- Нет БД — события только в памяти (последние 1000).
- Нет MQTT — M5.5.
- `sub_label` (лица) — M8.
- `has_clip`/`has_snapshot` пока `false`.
- Активные события теряются при рестарте камеры.
- `false_positive` можно выставить только через API-метод менеджера,
  UI/API появятся в M7.

## Ссылки

- `crates/strazh-events/src/event.rs`.
- `docs/26-tracker.md`, `docs/27-zones.md`.
- Frigate: `frigate/track/object_processing.py` (event lifecycle).
