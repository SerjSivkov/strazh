# 45. Контрактные тесты на фикстурах Frigate (M7.8)

## Идея

Фикстуры — реальные формы ответов Frigate 0.18.3, снятые с моделей
`frigate/api/defs/response/*.py`. Тесты проверяют, что клиент, написанный
под Frigate, найдёт в наших ответах те же поля и типы.

```
crates/strazh-api/tests/
  contract.rs
  fixtures/
    frigate_version.json
    frigate_events.json
    frigate_recordings_summary.json
    frigate_stats.json
```

## Что проверяется

| Тест | Контракт |
| --- | --- |
| `version_matches_frigate_shape` | `version` — строка |
| `events_match_frigate_shape` | `id`, `camera`, `label`, `sub_label`, `start_time`, `end_time`, `false_positive`, `zones`, `has_clip`, `has_snapshot`, `thumbnail`, `data` присутствуют в ответе и в фикстуре; `data.box` — массив, `data.score` — число |
| `recordings_summary_matches_frigate_shape` | день: `day`, `hours`; час: `hour`, `duration`, `events`, `motion`, `objects` |
| `stats_match_frigate_shape` | `cameras` — объект, счётчики камеры — числа |

Тесты идут через настоящий `router()` и SQLite-базу во временном каталоге
(без сети), поэтому проверяют сериализацию, а не только структуры.

## Отличия от Frigate 0.18.3

Наш `EventResponse` добавляет:

- `entered_zones` — зоны, которые объект посетил;
- `snapshot`, `clip` — готовые URL (Frigate отдаёт только `thumbnail`,
  остальные URL строит UI).

Пока не отдаём поля платной/модельной информации: `plus_id`, `model_hash`,
`detector_type`, `model_type`, `retain_indefinitely`. Они не нужны текущему
UI; при необходимости добавятся в `EventRow`.

`/api/stats` — упрощённая схема: `service`, `version`, `uptime_seconds`,
`cameras`. Нет `cpu_usages`, `detectors`, `bandwidth_usages`; контракт
проверяет только `cameras`.

## Запуск

```bash
cargo test -p strazh-api --test contract
```

## Ссылки

- `crates/strazh-api/tests/contract.rs`.
- `docs/42-events-api.md`, `docs/38-api.md`.
