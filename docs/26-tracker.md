# 26. Трекер (M5.1)

`strazh-track` — IOU-трекер с предсказанием скорости, coasting'ом и
stationary-счётчиком.

## Алгоритм

На каждый кадр:

1. Для каждого трека берётся `estimate` — прошлый бокс, сдвинутый на
   скорость (`velocity`).
2. Считается IoU с детекциями того же label; пары сортируются по IoU.
3. Жадное сопоставление: лучший IoU выше `iou_threshold` → матч.
4. Матч обновляет трек:
   - `velocity = 0.5*velocity + 0.5*delta_center`;
   - `score = 0.7*score + 0.3*detection.score`;
   - `motionless_count += 1`, если центр сдвинулся ≤2 px, иначе 0;
   - `estimate = box + velocity`;
   - история позиций (по умолчанию 10).
5. Несопоставленные треки: `disappeared += 1`, `estimate` двигается по
   скорости. Трек удаляется после `max_disappeared` (10 кадров).
6. Несопоставленные детекции создают новые треки с новым `id`.

## Конфиг

```rust
TrackConfig {
    iou_threshold: 0.3,
    max_disappeared: 10,
    stationary_threshold: 50,
    history: 10,
    stationary_distance: 2.0,
}
```

## `TrackedObject`

```rust
TrackedObject {
    id, label, score,
    rect,       // последний бокс
    estimate,   // предсказание для следующего кадра
    region,
    velocity,
    motionless_count,
    disappeared,
    frame_time, start_time,
    positions,  // [(time, rect)]
}
```

`is_stationary(threshold)` — `motionless_count >= threshold`.

## Интеграция в runner

После `detect_frame`:

```rust
let tracks = tracker.update(unix_time(), detections);
tracks_total += tracks.len();
stationary_total += tracks.iter()
    .filter(|t| t.is_stationary(tracker.config().stationary_threshold))
    .count();
```

В stats добавлены `tracks_total` и `stationary_total`.

## Тесты

8 тестов в `crates/strazh-track`:

- перекрывающиеся детекции сохраняют id;
- далёкая детекция → новый id;
- разные label не матчатся;
- трек живёт `max_disappeared` кадров, затем исчезает;
- stationary-счётчик растёт без движения и сбрасывается при движении;
- velocity помогает сопоставить движущийся объект;
- история ограничена.

## Ограничения

- Простое предсказание (constant velocity), не полноценный Kalman.
- Нет зон/loitering — M5.2.
- Нет событий — M5.3.
- `id` сбрасывается при рестарте камеры (трекер создаётся в
  `run_camera_once`); для стабильных id между рестартами нужен глобальный
  трекер/БД.
- Нет `sub_label`/атрибутов (лица) — M8.

## Ссылки

- `crates/strazh-track/src/tracker.rs`.
- `docs/20-nms-filters.md` (детекции на входе).
- Frigate: `frigate/track/norfair_tracker.py`.
