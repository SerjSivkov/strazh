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

## Инференс (этап 2, реализовано)

Модели Frigate 0.19 скачиваются один раз с GitHub и кэшируются в
`/models/lpr` на сервере (не коммитятся в git):

| Модель | Файл | Размер |
| --- | --- | --- |
| YOLOv9 детектор номеров | `yolov9-256-license-plates.onnx` | 7.4 MB |
| PaddleOCR detection | `detection_v5-small.onnx` | 4.6 MB |
| PaddleOCR recognition | `recognition_v4.onnx` | 11 MB |
| PaddleOCR labels | `ppocr_keys_v1.txt` | 26 KB |
| PaddleOCR classification | `classification.onnx` | 560 KB |

Пайплайн (`strazh-lpr`, `ort-dynamic`):

1. При старте события с лейблом `car`/`motorcycle`/`bus`/`truck`/... берётся
   crop кадра по box объекта (сmargin 5%).
2. YOLOv9 (вход 256×256, letterbox) находит box номера, score ≥
   `detection_threshold`, площадь ≥ `min_area`; box расширяется на 5%.
3. Crop номера ресайзится до высоты 48 (ширина динамическая, паддинг до 320),
   подаётся в PaddleOCR recognition; CTC best-path decode с `ppocr_keys_v1.txt`.
4. Строка нормализуется (uppercase, уборка шумовых символов), фильтруется по
   `min_length` и `recognition_threshold`.
5. Известный номер (по `known_plates` с `match_distance`, или legacy `known`)
   дополнительно выставляет `sub_label`. Результат пишется в БД через
   `set_license_plate()` и уходит в MQTT/WS.

Упрощение против Frigate: text-detection модель скачана для паритета, но не
используется — crop номерного знака сразу подаётся в recognition (одна строка,
без портретной многострочной вёрстки). Для российских/европейских номеров
этого достаточно. Модель классификации ориентации тоже пока не применяется.

## Ограничения

- Опциональный `format:` (regex) задаётся в конфиге, но фильтрация по нему пока
  не применяется — можно добавить следующим шагом.
- Пока нет кластеризации нескольких распознаваний по одному событию — берётся
  первый успешный результат на старте события. Frigate уточняет результат
  последовательно по кадрам, выбирая наиболее уверенный.
- GenAI-енричменты M11.6 остаются отдельным шагом.

## Проверка на сервере (2026-12-18)

- Образ `strazh/strazh:lpr` (767 МБ) собран нативно на x86_64, лог
  `LPR runtime loaded` — загрузка всех моделей через ORT load-dynamic работает.
- Модели скачаны с GitHub в `/opt/nvr/models/lpr` (23 МБ) и скопированы в
  смонтированный каталог `/models/lpr` (`/tmp/strazh-docker/models/lpr`).
- Найден и исправлен баг: `ppocr_keys_v1.txt` содержит пустую строку, которая
  является валидным классом; фильтрация пустых строк давала 6624 метки вместо
  6625 и падала с `OCR output has 6625 classes but only 6624 labels`. После
  исправления OCR отдаёт осмысленный результат (`("川州", 0.36)` на синтетике).
- Детектор на синтетическом drawtext-номере даёт score ~0.001 — модель
  обучена на реальных фото номеров, поэтому для end-to-end проверки нужен
  настоящий кадр с номером (в продовых HLS-потоках камер номера крупно не
  видны, как и аудио). Логика детектора проверена отдельно: сырой выход
  `[idx,x1,y1,x2,y2,class,score]` разбирается корректно (score 0.11 на
  прямоугольнике, 0.001 на drawtext — оба ниже порога, т.е. `None` ожидаемо).
- Нагрузочный эффект при выключенном `lpr.enabled`: нулевой (модели не
  загружаются). При включении — два дополнительных ORT-сеанса (YOLOv9 + OCR)
  с `intra_threads=1` на кадр старта события.
