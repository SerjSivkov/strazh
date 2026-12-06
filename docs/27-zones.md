# 27. Зоны, inertia, loitering (M5.2)

Порт `ZoneConfig` и зонной логики Frigate
(`frigate/config/camera/zone.py`, `frigate/track/tracked_object.py`).

## Конфиг

```yaml
cameras:
  gcom_00000034:
    zones:
      entrance:
        coordinates: "0.1,0.2,0.4,0.2,0.4,0.8,0.1,0.8"
        objects: [person]
        inertia: 3
        loitering_time: 5
        filters:
          person:
            min_area: 5000
            min_score: 0.6
```

- `coordinates` — строка `"x,y,x,y,..."` или список строк/чисел.
  - относительные (0..1) по умолчанию;
  - если любая координата > 1.0 — абсолютные пиксели (legacy).
- `objects` — строка или список; пусто = все.
- `inertia` — сколько последовательных кадров объект должен быть в зоне
  (default 3).
- `loitering_time` — секунды до «loitering» (0 = выключено).
- `filters` — `min_area`/`max_area`/`min_ratio`/`max_ratio`/`min_score`
  на label.

## Логика

Точка объекта — **bottom center** бокса: `(x + w/2, y + h)`.

Для каждого трека и зоны:

1. `score = presence + 1`, если точка в полигоне.
2. Если `score >= inertia` — объект считается в зоне:
   - `loitering_score += 1`;
   - при `loitering_score >= loitering_time * fps` зона попадает в
     `current_zones` и `entered_zones` (один раз);
   - иначе `pending_loitering = true`.
3. Если точка вне зоны и `0 < score < inertia` — `presence -= 1`.

`ZoneTracker::update(&tracks)` возвращает `ZoneUpdate` на трек:

```rust
ZoneUpdate {
    track_id,
    current_zones,
    entered_zones,
    new_zone_entered,
    pending_loitering,
    loitering_zones,
}
```

## Интеграция в runner

```rust
let mut zone_tracker = ZoneTracker::from_config(
    &camera.zones, detect.width, detect.height, detect.fps,
);

let zone_updates = zone_tracker.update(&tracks);
zone_entries_total += ...new_zone_entered...;
loitering_total += ...loitering_zones непусты...;
```

В stats добавлены `zone_entries_total` и `loitering_total`.

## Тесты

8 тестов:

- point-in-polygon;
- relative/absolute координаты;
- inertia (entry после N кадров);
- loitering (0.4 с × 5 fps = 2 кадра);
- `objects: [car]` не пускает person;
- выход из зоны очищает `current_zones`;
- композиция трекера и зон.

## Ограничения

- Нет speed zones (`distances`, `speed_threshold`) — M5.2+.
- Нет `required_zones` для снапшотов/MQTT (M5.4/M5.5).
- Нет зонных масок в фильтрах (`filter.mask`).
- Зоны парсятся при старте камеры; hot reload — позже.
- `entered_zones` живёт в памяти и сбрасывается при рестарте.

## Ссылки

- `crates/strazh-track/src/zones.rs`.
- `docs/26-tracker.md`.
- Frigate: `frigate/config/camera/zone.py`,
  `frigate/track/tracked_object.py`.
