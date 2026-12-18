# 62. Выбор детектора на камеру (M11.2)

См. [ADR-0013](../architecture/adr-0013-multiple-detectors.md).

## Конфиг

```yaml
detectors:
  cpu0:
    type: cpu
  openvino0:
    type: openvino
    model: /models/ssdlite_mobilenet_v2.xml
    model_bin: /models/ssdlite_mobilenet_v2.bin
    device: CPU

cameras:
  camera-1:
    detect:
      enabled: true
      detector: openvino0
      fps: 5
```

Если `detector` не задан — используется глобальный `--detector` из CLI
(прежнее поведение). Неизвестное имя — ошибка запуска, а не молчаливый
fallback.

Сейчас из `detectors:` реализован тип `openvino`; остальные типы
предупреждают и используют глобальный детектор.

## API конфига

`NvrConfig::detector(name) -> Option<DetectorDef>` — типизированный доступ к
`serde_yaml::Value` из `detectors:`.

## Тесты

Запуск с `--features openvino,ort-dynamic` и без него: `cargo clippy
--all-targets -- -D warnings`, `cargo test` — зелёные.
