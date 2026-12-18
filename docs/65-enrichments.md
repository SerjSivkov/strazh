# 65. GenAI-обогащение событий (M11.6)

Небольшой HTTP-сайдкар, который добавляет к событию текстовое описание.
Сохраняется в `events.data.genai` и попадает в Events API / MQTT / WS.

## Конфиг

```yaml
genai:
  enabled: false
  # url: http://127.0.0.1:8095/describe
  # labels: [person, car]   # пусто = все лейблы
  timeout_secs: 10
```

## Протокол

Запрос `POST JSON`:

```json
{
  "camera": "gcom_00000034",
  "label": "person",
  "event_id": "1797601816.864035-gcom_00000040-57",
  "snapshot_url": "file:///media/frigate/strazh/snapshots/...jpg",
  "start_time": 1797601816.864035
}
```

Ответ — любой JSON объект (например `{"description":"Человек у подъезда"}`),
который целиком пишется в `data.genai`. При ошибке или невалидном JSON
обогащение пропускается, событие не блокируется.

## Связь с другими расширениями

- Аудиоклассы идут через `audio.classifier_url` (docs/64).
- Номера — встроенный инференс `strazh-lpr` (docs/63).
- GenAI — отдельный сайдкар, включается только при `genai.enabled: true`.

Все три расширения по умолчанию выключены и не влияют на нагрузку.
