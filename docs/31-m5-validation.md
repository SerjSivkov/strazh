# 31. M5 end-to-end на реальном клипе

Проверка всей цепочки M5: детекция → трекинг → зоны → события →
снапшоты → MQTT (MQTT выключен в конфиге).

## Стенд

- Клип реального person-события из Frigate:
  `GET /api/events/1796493605.819078-gznw5a/clip.mp4` (29 МБ).
- Локальный конфиг `testperson`, input `/tmp/person.mp4`, detect 1280×720
  5 fps, без записи.
- `strazh run --detector openvino --max-regions 1 --duration 15
  --snapshot-dir /tmp/strazh-snapshots` внутри контейнера Frigate.
- MQTT в конфиге выключен, поэтому публикатор не создавался.

## Результат

```
event started  event_id=1796494739.776324-testperson-1 label=person
snapshot saved event_id=...-1 path=/tmp/strazh-snapshots/testperson-...-1.jpg
stats frames=12 fps=2.33 detections_total=1 tracks_total=7
      events_started_total=1 snapshots_total=1 active_events=1
stats frames=34 fps=3.27 detections_total=8 tracks_total=24
      events_started_total=2 events_ended_total=1 snapshots_total=2
...
cpu summary wall_s=15.60 cpu_total_s=13.38 cpu_pct_one_core=85.78
```

Итог за 15 секунд:

| Метрика | Значение |
| --- | ---: |
| Детекции person | 8 |
| Треки | 24 |
| События стартовали | 4 |
| События завершились | 1+ |
| JPEG-снапшоты | 4 |
| CPU | 85.8% одного ядра |

Файлы снапшотов (1.1–23 КБ):

```
testperson-1796494739.776324-testperson-1.jpg
testperson-1796494743.837846-testperson-2.jpg
testperson-1796494748.673998-testperson-3.jpg
testperson-1796494751.721030-testperson-4.jpg
```

## Вывод

M5 работает end-to-end:

- детектор OpenVINO находит person;
- трекер создаёт объекты;
- event manager стартует/завершает события;
- JPEG-снапшоты пишутся на диск;
- stats содержит `tracks_total`, `events_started_total`,
  `snapshots_total`, `active_events`.

## Проблема: события дробятся

На одном человеке получилось **4 события и 24 трека**. Причины:

- `max_regions=1` — в кадр детектора попадает только самый большой
  motion-регион, бокс «прыгает»;
- IoU-порог 0.3 и простое предсказание скорости не удерживают трек при
  быстром движении/смене региона;
- клип снят с камеры 92 (лифт), человек быстро входит/выходит.

Что делать (M5.7):

- снизить `iou_threshold` до 0.15–0.2 или добавить матчинг по центру;
- увеличить `max_regions` до 2 на приоритетных камерах;
- добавить «мягкое» завершение события: не стартовать новое событие тем
  же label, если предыдущее завершилось < N секунд назад;
- сравнить с Frigate: там один person = одно событие.

## Ограничения теста

- MQTT не проверялся live (в конфиге `enabled: false`); unit-тесты
  покрывают payload.
- Зоны в тестовом конфиге не заданы; зонная логика покрыта unit-тестами.
- Сервер под нагрузкой (~load 26), поэтому fps 2.3–3.3, а не 5.
- Клип короткий (15 с) и с одной камеры.

## Ссылки

- `docs/26-tracker.md`, `docs/27-zones.md`, `docs/28-events.md`,
  `docs/29-snapshots.md`, `docs/30-mqtt.md`.
