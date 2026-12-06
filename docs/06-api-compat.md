# 06. Совместимость API, БД и MQTT

Цель: приложение (Flutter) и, по возможности, веб-UI Frigate должны работать
с strazh без изменений. Поэтому в MVP реализуется ровно тот срез API,
который использует ваше приложение (описание камер в вашем деплое), плюс
MQTT для Home Assistant.

## 1. Эндпоинты, которые использует приложение

| Метод и путь | Что отдаёт | Приоритет |
| --- | --- | --- |
| `GET /api/config` | конфиг: камеры, `friendly_name`, настройки | MVP |
| `GET /api/version` | версия/сборка | MVP |
| `GET /api/stats` | fps, dropped, CPU, процессы | MVP |
| `GET /api/{cam}/recordings/summary` | часовые интервалы записи | MVP |
| `GET /api/preview/{cam}/start/{s}/end/{e}/frames` | имена кадров превью | MVP |
| `GET /api/{cam}/recordings/{ts}/snapshot.jpg` | JPEG-кадр записи | MVP |
| `GET /api/vod/{cam}/start/{s}/end/{e}` | HLS-манифест VOD | MVP |
| `GET /api/{cam}/start/{s}/end/{e}/clip.mp4` | mp4-клип | Phase 3 |
| `GET /api/events?label=person` | события person (+ `sub_label`) | MVP |
| `GET /api/events/{id}/snapshot.jpg` | снапшот события | Phase 2 |
| `GET /api/events/{id}/clip.mp4` | клип события | Phase 3 |
| `GET /api/labels` | список меток | Phase 2 |
| `GET /api/sub_labels` | имена лиц | Phase 2 |
| go2rtc `:1984/api/stream.m3u8?src={cam}` | live HLS | MVP (sidecar) |

## 2. Форматы ответов

### `GET /api/config`

Frigate отдаёт большой объект; приложению нужны `cameras` и
`friendly_name`. Минимально совместимый ответ:

```json
{
  "cameras": {
    "gcom_00000034": {
      "name": "gcom_00000034",
      "friendly_name": "3 подъезд. Вход со стилобата",
      "enabled": true,
      "detect": {"enabled": true, "fps": 5, "width": 1280, "height": 720},
      "record": {"enabled": true, "retain": {"days": 3, "mode": "all"}}
    }
  },
  "birdseye": {"enabled": false},
  "mqtt": {"enabled": false}
}
```

Совет: отдавать те же ключи, что Frigate, даже если часть из них — заглушки.
UI/приложение редко валидирует строго, но лучше не ломать ожидания.

### `GET /api/{cam}/recordings/summary`

Ответ — массив дней (в Frigate 0.19 — `list(days.values())`), отсортированный
по убыванию:

```json
[
  {
    "day": "2026-12-05",
    "events": 12,
    "hours": [
      {"hour": "14", "duration": 3512, "motion": 120, "objects": 8, "events": 3},
      {"hour": "13", "duration": 3600, "motion": 40, "objects": 2, "events": 1}
    ]
  }
]
```

Поля `duration`, `motion`, `objects` — секунды/счётчики; `sub_only` — опционально.
Важно: `hour` — строка `"HH"`, `day` — `"YYYY-MM-DD"`, сортировка по убыванию.

### `GET /api/preview/{cam}/start/{s}/end/{e}/frames`

Ответ — массив имён файлов (не URL), отсортированный по возрастанию:

```json
["preview_gcom_00000034-1764931200.0.webp", "preview_gcom_00000034-1764931201.0.webp"]
```

Клиент сам строит URL (`/api/preview/.../frames` → файл в кэше) или использует
`/api/preview/{cam}/{filename}` (проверить в вашей версии приложения).
В strazh проще отдавать сразу URL-ы, но для совместимости — имена файлов.

### `GET /api/events?label=person`

Frigate `EventResponse`:

```json
[
  {
    "id": "1764931200.123456-abcdef",
    "label": "person",
    "sub_label": "Иван",
    "camera": "gcom_00000034",
    "start_time": 1764931200.123,
    "end_time": 1764931215.456,
    "false_positive": false,
    "zones": ["вход"],
    "thumbnail": "/9j/4AAQSkZJRg...",
    "has_clip": true,
    "has_snapshot": true,
    "plus_id": null,
    "model_hash": null,
    "detector_type": "onnx",
    "model_type": "ssd",
    "data": {
      "box": [0.1, 0.2, 0.3, 0.4],
      "region": [0.0, 0.1, 0.5, 0.6],
      "score": 0.87,
      "top_score": 0.91,
      "attributes": []
    }
  }
]
```

`thumbnail` в Frigate — base64 JPEG (может быть `null`). Приложение «Лица»
использует `sub_label` и снапшот события.

### `GET /api/{cam}/recordings/{ts}/snapshot.jpg`

JPEG полного разрешения (detect или record — в зависимости от настройки).
Для синхронного скраббинга всех камер важно, чтобы `ts` был общим
(unix-время), а кадр — ближайший к нему.

### `GET /api/vod/{cam}/start/{s}/end/{e}`

HLS-манифест. В Frigate клиент добавляет `/master.m3u8` или `/index.m3u8`.
strazh может генерировать статический плейлист по сегментам из SQLite.
Для простоты в MVP можно проксировать/генерировать `index.m3u8` с
`EXT-X-DISCONTINUITY` на границах сегментов.

### `GET /api/{cam}/start/{s}/end/{e}/clip.mp4`

MP4, склеенный из сегментов. Если кодек один — без перекодирования
(libavformat remux). Если кодек/параметры разные — перекодировать только
несовместимые части (или отдавать HLS, как рекомендует Frigate для iOS).

## 3. База данных

Frigate использует SQLite (peewee). Для совместимости достаточно повторить
таблицы, которые читает приложение/UI:

- `recordings` (`id, camera, path, start_time, end_time, duration, motion, objects, stream_type, ...`)
- `events` (`id, label, sub_label, camera, start_time, end_time, false_positive, zones, thumbnail, has_clip, has_snapshot, data, ...`)
- `timeline`
- `previews`
- `regions` (grid для startup-регионов)
- `recordings` индексы по `(camera, start_time)`.

Схему можно взять из `frigate/models.py` и миграций. Начать с `recordings` и
`events`; остальное — по мере необходимости.

## 4. MQTT

Топики, которые ожидает Home Assistant / ваши автоматизации:

```
<prefix>/available
<prefix>/<camera>/state
<prefix>/<camera>/motion
<prefix>/<camera>/person
<prefix>/<camera>/<label>/...
<prefix>/events
<prefix>/reviews
<prefix>/stats

`prefix` = `mqtt.topic_prefix` (default `strazh`); при `topic_prefix:
frigate` совпадает с Frigate.
```

Формат `<prefix>/events` — JSON с `before`/`after` (как у Frigate). Если MQTT
не критичен для первого cutover, можно включить позже; но у вас он уже
используется (Mosquitto на Pi), поэтому лучше сделать в Phase 1–2.

## 5. Live через go2rtc

Не переписывать. strazh:

- отдаёт go2rtc URL-ы камер (или сам пушит поток в go2rtc через API);
- приложение ходит на `:1984/api/stream.m3u8?src={cam}`;
- TLS/прокси — как сейчас (nginx/traefik).

Важно: go2rtc не должен транскодировать. Для H.264-камер — только proxy.

## 6. Аутентификация

У вас `auth.enabled: false`, доступ ограничен сетью/прокси. В strazh:

- по умолчанию `auth.enabled: false`;
- опционально — JWT/логин, как в Frigate, если понадобится;
- TLS — на reverse proxy, не в приложении.

## 7. Стратегия совместимости

1. Реализовать эндпоинты с теми же путями и полями.
2. Прогнать контрактные тесты: записать ответы Frigate на вашем инстансе и
   сравнить с strazh (схема/типы/сортировка).
3. Подключить реальное Flutter-приложение к тестовому strazh.
4. Для UI Frigate — проверить `/api/config`, `/api/stats`, `/api/events`,
   `/api/recordings/summary`, `/api/vod`, `/api/preview`.
5. Если UI требует слишком много — не блокироваться: приложение важнее,
   UI можно оставить на Frigate до Phase 4.

## 8. Контрактные тесты (план)

- Сохранить JSON-ответы Frigate для каждого эндпоинта (фикстуры).
- В strazh — integration-тесты, сравнивающие структуру (не значения).
- Отдельно — тест сортировки `summary` и `events`.
- Отдельно — тест диапазона `preview frames`.
- Отдельно — тест `snapshot.jpg` (валидный JPEG, размер, ts).
- Отдельно — тест `vod` (валидный m3u8, сегменты существуют).
