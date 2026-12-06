# 30. MQTT (M5.5)

Публикация событий в MQTT для Home Assistant и автоматизаций.

## Конфиг

```yaml
mqtt:
  enabled: true
  host: 192.168.1.10:1883
  user: strazh
  password: secret
```

- `enabled: false` → `MqttPublisher::new` возвращает `None`, раннер не
  создаёт соединение.
- `host` может быть `host` или `host:port`; по умолчанию порт 1883.
- Если `user` пустой — без авторизации.

## Топики

| Топик | Payload |
| --- | --- |
| `<prefix>/events` | JSON `{"type":"new\|update\|end","before":...,"after":...}` |
| `<prefix>/<camera>/<label>` | `ON` / `OFF` |
| `<prefix>/available` | `online` / `offline` (retained) |

`prefix` задаётся в `mqtt.topic_prefix` (по умолчанию `strazh`). Для
совместимости с существующими потребителями Frigate:

```yaml
mqtt:
  topic_prefix: frigate
```

`after`:

```json
{
  "id": "10.000000-cam-1",
  "camera": "cam",
  "label": "person",
  "sub_label": null,
  "start_time": 10.0,
  "end_time": 11.0,
  "false_positive": null,
  "zones": ["entrance"],
  "entered_zones": ["entrance"],
  "has_clip": false,
  "has_snapshot": true,
  "data": {
    "box": [0.1, 0.2, 0.3, 0.4],
    "region": [0.0, 0.1, 0.5, 0.6],
    "score": 0.9,
    "top_score": 0.9
  }
}
```

- `type: new` → `before: {}`;
- `type: update`/`end` → `before` = текущее событие (упрощение; Frigate
  присылает предыдущее состояние).
- Per-camera топик: `ON` при start/update, `OFF` при end.

## Интеграция

Один `MqttPublisher` на процесс (`rumqttc::Client` клонируется в камеры).
`Connection::iter()` крутится в отдельном потоке и логирует ошибки, не
останавливая камеры.

```rust
let mqtt = MqttPublisher::new(&config.mqtt, "strazh").map(Arc::new);
mqtt.publish_availability(true);

// на каждое изменение события:
mqtt.publish_event(change.kind, &change.event);

mqtt.publish_availability(false);
```

## Тесты

4 теста:

- JSON содержит id/camera/label/zones/data.box/has_snapshot;
- `kind_str`: `new`/`update`/`end`;
- `enabled: false` → `None`;
- парсинг `host` / `host:port` / пустого host.

## Ограничения

- Только plain TCP: `rumqttc` собран с `default-features = false` (без TLS).
  Для TLS-брокера нужно включить `use-rustls`/`use-native-tls`.
- Нет MQTT 5.
- Нет `<prefix>/reviews`, `<prefix>/stats`, `<prefix>/<camera>/motion`,
  Home Assistant discovery.
- `before` для update/end — упрощён.
- Нет `required_zones` для MQTT.
- В текущем конфиге MQTT выключен (`mqtt.enabled: false`), поэтому
  публикатор не создаётся.

## Ссылки

- `crates/strazh-events/src/mqtt.rs`.
- `docs/28-events.md`.
- Frigate: `frigate/comms/mqtt.py`.
