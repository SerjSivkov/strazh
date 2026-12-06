# 20. NMS, консолидация и фильтры (M4.6)

Порт `reduce_detections` из Frigate (`frigate/util/object.py`) и
`FilterConfig` (`frigate/config/camera/objects.py`).

## Вход

```rust
ScoredDetection {
    label: String,
    score: f32,
    rect: Rect,    // пиксели кадра
    region: Rect,  // регион, из которого пришла детекция
}
```

`region` нужен, чтобы определить «обрезанные» боксы.

## NMS

Для каждого label отдельно:

1. Если бокс касается границы региона, а регион не на границе кадра —
   score ограничивается 0.6 (как в Frigate).
2. Сортировка по score по убыванию.
3. Жадный NMS: бокс отбрасывается, если IoU с уже оставленным больше
   порога.

Пороги:

| Label | NMS |
| --- | ---: |
| car | 0.6 |
| остальные | 0.4 |

## Консолидация

После NMS боксы сортируются по площади. Маленький бокс отбрасывается, если
больше 90% его площади (для car — 80%, face — 50%) попадает в больший бокс
того же label. Пары с отношением площадей <5% не сравниваются — это не даёт
большой машине «съесть» маленькую вдали.

## Фильтры объектов

```rust
ObjectFilter {
    min_area, max_area, min_ratio, max_ratio, min_score,
}
```

Defaults (как у Frigate):

| Поле | Default |
| --- | ---: |
| min_area | 0 |
| max_area | 24_000_000 |
| min_ratio | 0 |
| max_ratio | 24_000_000 |
| min_score | 0.5 |

`min_area`/`max_area` ≤ 1.0 трактуются как доля площади кадра (Frigate
поддерживает проценты). `track` — список label; пустой означает «все».

`is_object_filtered` возвращает `true`, если детекцию нужно выбросить:
label не в `track`, площадь/ratio/score вне границ.

## Тесты

7 тестов:

- NMS подавляет пересекающиеся боксы одного label;
- разные label не подавляют друг друга;
- порог car (0.6) отличается от default (0.4);
- консолидация убирает маленький бокс внутри большого;
- фильтр по `track`;
- фильтр по площади/score/ratio;
- edge-clipped score → 0.6.

## Отличия от Frigate

- IoU считается по `w*h` без `+1` (Frigate использует inclusive-пиксели).
  На практике разница в сотые доли; пороги те же.
- Нет масок фильтров (`filter.mask`) — добавим вместе с зонами (M5.2).
- Нет `threshold` (средний score по треку) — это уровень трекера (M5.1).

## Ссылки

- Frigate: `frigate/util/object.py` (`reduce_detections`,
  `is_object_filtered`), `frigate/const.py` (`LABEL_NMS_MAP`,
  `LABEL_CONSOLIDATION_MAP`).
- `crates/strazh-detect/src/nms.rs`.
