# 24. `ort` с load-dynamic (M4.9)

Быстрый ONNX Runtime без статической линковки. Подробности решения —
[ADR-0009](../architecture/adr-0009-ort-load-dynamic.md).

## Зачем

`tract-onnx` на сервере дал **0.36 fps** на YOLOv8n 640×640 — не хватает для
5 fps. Статический `ort` не линкуется на Debian 12. В контейнере Frigate уже
есть shared ONNX Runtime:

```
/usr/local/lib/python3.11/dist-packages/sherpa_onnx/lib/libonnxruntime.so
version 1.24.4
```

## Сборка

```bash
cargo build --release --bin nvr-core --features ort-dynamic
```

`ort` собирается с `default-features = false`,
`features = ["std", "load-dynamic", "api-24"]`. `ort-sys` не линкует
`libonnxruntime.a`; библиотека загружается в рантайме.

## Запуск

```bash
nvr-core run --config /config/config.yml \
  --camera gcom_00000034 \
  --duration 30 \
  --detector ort \
  --model /tmp/yolov8n.onnx \
  --onnx-lib /usr/local/lib/python3.11/dist-packages/sherpa_onnx/lib/libonnxruntime.so \
  --confidence 0.25 \
  --max-regions 2
```

Или через серверный скрипт:

```bash
DETECTOR=ort MAX_REGIONS=2 DURATION=30 \
  ./bench/remote-run.sh gcom_00000034
```

Скрипт собирает с `--features ort-dynamic`, копирует модель в контейнер и
передаёт `--onnx-lib` с путём из контейнера.

## Бэкенды

| `--detector` | Рантайм | Сборка | Скорость |
| --- | --- | --- | --- |
| `onnx` | tract-onnx (pure Rust) | по умолчанию | медленно (0.36 fps на сервере) |
| `ort` | shared ONNX Runtime 1.24.4 | `--features ort-dynamic` | должна быть в разы выше |
| `none` | — | по умолчанию | только motion/запись |

`tract` остаётся fallback'ом: он собирается везде и не требует библиотеки.

## Ограничения

- `api-24` должен соответствовать версии shared-библиотеки. Для 1.24.4 —
  ок; для другой версии нужно менять feature.
- На macOS для локального запуска `--detector ort` нужна
  `libonnxruntime.dylib`; по умолчанию локальные тесты идут через tract.
- Бинарник с `ort-dynamic` зависит от `libloading` и тяжелее.
- Путь к библиотеке — конфигурация; в контейнере Frigate он стабилен, но
  при обновлении образа может измениться.

## Результат серверного замера

Заполняется после прогона `DETECTOR=ort` на камере 34 (см. `docs/22`).
