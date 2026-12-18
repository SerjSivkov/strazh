# 63. LPR — распознавание номеров (M11.6, этап 1)

См. `architecture/adr-0015-lpr.md` для обоснования и плана.

## Что реализовано

### Конфиг

```yaml
lpr:
  enabled: false
  # model: /models/license_plate_detector.onnx
  # labels: /models/plate_chars.txt
  min_score: 0.7
  min_length: 5
  # known:
  #   "A123BC777": "Семья"
```

`enabled: false` по умолчанию — нагрузка на сервер не меняется до явного
включения и появления моделей.

### Хранение

В таблице `events` добавлена колонка `recognized_license_plate TEXT`.
Для существующих БД при открытии выполняется миграция:

```sql
ALTER TABLE events ADD COLUMN recognized_license_plate TEXT;
```

Поле `Option<String>` добавлено в `EventData`, `EventRow`, JSON события MQTT
(`strazh/events`) и все Events API-ответы.

### API

| Метод | Путь | Описание |
| --- | --- | --- |
| `GET` | `/api/events?plate=A123BC777` | события с точным совпадением номера |
| `PATCH` | `/api/events/{id}/plate` | `{"plate":"A123BC777"}` — выставить номер |
| `PATCH` | `/api/events/{id}/plate` | `{"plate":null}` — очистить номер |

`GET /api/events/{id}` и `/api/log` также возвращают
`recognized_license_plate`.

### UI

- на карточке события — бейдж с номером;
- в модальном окне события — строка «Госномер» и поле ввода с кнопкой
  «Сохранить номер»;
- на странице «События» — поле фильтра «Госномер» (параметр `plate`).

## Что не реализовано (этап 2)

Нужны модели: детектор коробки номера (ONNX) и OCR по символам. На тестовом
сервере их сейчас нет. После появления:

1. инференс на кадре события → box номера;
2. OCR → строка, фильтры `min_score` / `min_length`;
3. маппинг `known` → `sub_label`;
4. запись через `set_license_plate()` при закрытии события.

Параллельно остаётся audio detection/transcription и GenAI-енричменты M11.6.
