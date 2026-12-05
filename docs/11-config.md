# 11. Конфиг: Frigate-совместимое подмножество

`nvr-core` читает тот же YAML, что и Frigate, чтобы не переписывать
`smarthome/nvr/scripts/render_config.py` и не ломать существующее
развёртывание. Неизвестные ключи игнорируются, а не вызывают ошибку.

## Что поддерживается

| Секция | Поля | Статус |
| --- | --- | --- |
| `auth` | `enabled` | парсится |
| `mqtt` | `enabled`, `host`, `user`, `password` | парсится, секреты не логируются |
| `detectors` | произвольные ключи | парсится как `Value` |
| `objects` | `track`, `filters` | `track` используется, `filters` — позже |
| `record` | `enabled`, `continuous.days`, `motion.days`, `alerts`, `detections`, legacy `retain.days/mode`, `events` | используется |
| `snapshots` | `enabled`, `clean_copy`, `retain.default` | парсится |
| `birdseye` | `enabled` | default `true` (как Frigate) |
| `face_recognition` | `enabled`, `model_size`, `save_attempts`, `min_area`, `blur_confidence_filter` | парсится |
| `live` | `height`, `quality` | парсится |
| `go2rtc` | произвольный объект | парсится как `Value` |
| `cameras.<name>` | `friendly_name`, `enabled`, `ui.order`, `input` (legacy) | используется |
| `cameras.<name>.ffmpeg` | `inputs[]` (`path`, `roles`, `input_args`, `hwaccel_args`, `global_args`), глобальные `input_args`/`hwaccel_args` | используется |
| `cameras.<name>.detect` | `enabled`, `fps`, `width`, `height`, `min_initialized`, `stationary` | используется |
| `cameras.<name>.motion` | `enabled`, `threshold`, `contour_area`, `frame_height`, `frame_alpha`, `improve_contrast`, `lightning_threshold`, `mask` | используется |
| `cameras.<name>.record` | как глобальный `record` | используется |
| `cameras.<name>.objects` | `track` | используется |
| `cameras.<name>.zones` | произвольные ключи | парсится как `Value` |
| `cameras.<name>.birdseye`, `snapshots`, `face_recognition` | как глобальные | парсится |

## Важные defaults

- `ffmpeg.inputs[].roles` по умолчанию `[detect, record]` — как в реальном
  конфиге, где роли не указаны.
- `birdseye.enabled` по умолчанию `true` — как в Frigate; для экономии CPU
  его нужно выключить явно.
- `record.enabled` по умолчанию `false`; глобальный конфиг выставляет `true`.
- `detect.fps` — 5, `width`/`height` — 1280×720.
- `motion.threshold` — 30, `contour_area` — 10, `frame_height` — 180,
  `frame_alpha` — 0.05.

## Формы, которые нужно поддерживать

### `input_args` — строка или список

```yaml
input_args: -use_wallclock_as_timestamps 1 -fflags +genpts -reconnect 1
```

```yaml
input_args: ["-use_wallclock_as_timestamps", "1", "-fflags", "+genpts"]
```

Обе формы нормализуются в `Vec<String>`.

### `record` — новый и legacy

Новый (Frigate 0.18/0.19, ваш сервер):

```yaml
record:
  enabled: true
  continuous:
    days: 3
  motion:
    days: 0
```

Legacy:

```yaml
record:
  enabled: true
  retain:
    days: 3
    mode: all
```

`continuous_days()` и `motion_days()` понимают оба варианта.

### `motion.mask` — строка или координаты

```yaml
motion:
  mask:
    - "0,0,100,0,100,100"
    - [0, 10, 50, 10, 50, 60]
```

Пока только парсится; растеризация в bitmap — M3.1.

## Выбор режима capture

Пока правило простое:

- `detect.enabled: true` → `full` (декодируем все кадры, 5 fps);
- `detect.enabled: false` → `keyframe` (`-skip_frame nokey`, 1 fps).

Это соответствует ADR-0004 и реальному конфигу: 4 приоритетные камеры —
full, 9 motion-only — keyframe.

## Проверка реального конфига

```bash
# локально
cargo run --bin nvr-core -- validate --config /tmp/nvr-config.yml

# или на сервере (после сборки)
./target/release/nvr-core validate --config /opt/nvr/config/config.yml
```

Вывод на реальном конфиге (2026-12-05):

```
cameras:   13
birdseye:  enabled=true
mqtt:      enabled=false
auth:      enabled=false
objects:   ["person"]

camera                   detect  fps      size record             capture   input
gcom_00000034                on    5 1280x720  all:3d motion:0d   full      https://…
gcom_00000040                on    5 1280x720  all:3d motion:0d   full      https://…
gcom_00000044                on    5 1280x720  all:3d motion:0d   full      https://…
gcom_00000092                on    5 1280x720  all:3d motion:0d   full      https://…
gcom_00000080               off    1 1280x720  all:0d motion:1d   keyframe  https://…
…
```

## Ограничения текущей версии

- `zones`, `filters`, `detectors`, `go2rtc` парсятся как `Value` и пока не
  используются.
- `motion.mask` не применяется (M3.1).
- `record` пока только описывает план; запись реализуется в M2.3/M6.
- Нет hot reload; конфиг читается при старте.
- Секреты (`mqtt.password`) не логируются, но хранятся в памяти.

## Ссылки

- ADR-0005: совместимость конфига/хранения/API.
- `docs/10-server-baseline.md`: реальные значения CPU и keyframe-замеры.
