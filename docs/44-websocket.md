# 44. WebSocket `/ws` и MQTT (M7.7)

## WebSocket

```
ws://host:5000/ws
```

Сервер пушит каждое изменение события:

```json
{
  "type": "event",
  "kind": "new",
  "event": {
    "id": "…", "camera": "cam", "label": "person",
    "start_time": 1764890000.0, "end_time": null,
    "zones": ["yard"], "entered_zones": [],
    "has_clip": false, "has_snapshot": true,
    "data": {"box": [...], "region": [...], "score": 0.9, "top_score": 0.92}
  }
}
```

- `kind` — `new` / `update` / `end` (как в MQTT);
- `event` — тот же JSON, что уходит в `<prefix>/events`;
- подписка оформляется до завершения handshake, поэтому первое событие
  после подключения не теряется;
- медленный клиент: `broadcast` вмещает 256 сообщений, при переполнении
  клиент получает `Lagged`, сервер пишет `warn` и продолжает;
- ping отвечается pong; close/EOF завершает задачу.

`EventBus` (`broadcast::Sender<String>`) создаётся в `run()` и передаётся
и в `ApiState`, и в потоки камер — публикация не блокирует детекцию.

## MQTT

MQTT-совместимость реализована в M5.5 и не менялась:

| Топик | Сообщение |
| --- | --- |
| `<prefix>/events` | `{"type":"new|update|end","before":…,"after":…}` |
| `<prefix>/<camera>/<label>` | `ON` / `OFF` |
| `<prefix>/available` | `online` / `offline` |

Префикс — `mqtt.topic_prefix`, по умолчанию `strazh`; `frigate` включает
совместимость с существующими клиентами Frigate.

WS и MQTT используют один и тот же `event_json`, поэтому поля совпадают.

## Тесты

- `event_bus_fans_out` — два подписчика получают сообщение;
- `websocket_broadcasts_events` — реальный TCP-сервер на `127.0.0.1:0`,
  `tokio-tungstenite` подключается к `/ws` и получает опубликованное
  сообщение.

## Ограничения

- Нет аутентификации и авторизации по камерам.
- Нет подписки на конкретные камеры/лейблы (клиент фильтрует сам).
- Нет heartbeat-таймаута: мёртвое соединение закрывается только при
  ошибке записи.

## Ссылки

- `crates/strazh-api/src/lib.rs`.
- `docs/30-mqtt.md`.
