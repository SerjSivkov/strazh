# ADR-0009: `ort` через `load-dynamic` + shared ONNX Runtime

- Status: accepted
- Date: 2026-12-05
- Deciders: Sergey Sivkov

## Context

`tract-onnx` (ADR-0008) собирается везде, но на сервере оказался слишком
медленным: YOLOv8n 640×640 — **0.36 fps** вместо 5 fps (6 кадров за 20 с).
Frigate с TFLite SSD 320×320 укладывается в 58.9% CPU на 4 камеры × 5 fps.

Статический `ort` (`download-binaries`) не линкуется на Debian 12:
prebuilt `libonnxruntime.a` использует `std::to_chars` из более нового
libstdc++. Нужен быстрый бэкенд без статической линковки.

В контейнере Frigate уже есть shared ONNX Runtime:

```
/usr/local/lib/python3.11/dist-packages/sherpa_onnx/lib/libonnxruntime.so
version: 1.24.4
```

## Decision

Добавить **опциональный** бэкенд `ort` в режиме `load-dynamic`:

- feature `ort-dynamic` в `strazh-detect` и `strazh-cli`;
- `ort` с `default-features = false`, `features = ["std", "load-dynamic", "api-24"]`;
- библиотека загружается в рантайме через `ort::init_from(path)`;
- путь задаётся `--onnx-lib` (по умолчанию в скрипте — путь из контейнера);
- `tract-onnx` остаётся бэкендом по умолчанию (`--detector onnx`), `ort` —
  `--detector ort`.

## Consequences

Плюсы:

- Быстрый ONNX Runtime (1.24.4) без статической линковки и без скачивания.
- Не ломает сборку на Debian 12: `ort-sys` с `disable-linking` не тянет
  `libonnxruntime.a`.
- Rust-only: библиотека — C API ONNX Runtime, не Python.
- Можно сравнить tract и ort на одном пайплайне.

Минусы:

- Нужна shared-библиотека в окружении; путь/версия — конфигурация.
- `api-24` должен соответствовать версии библиотеки (1.24.4).
- Бинарник с feature тяжелее и зависит от `libloading`.
- На macOS для локального запуска нужна своя `libonnxruntime.dylib`;
  по умолчанию тесты идут через tract.

## Alternatives considered

- **ort static** — не линкуется на Debian 12.
- **tract** — работает, но 0.36 fps; не real-time.
- **TFLite C API** — в контейнере нет `libtensorflowlite_c.so`; нужна
  отдельная библиотека и парсер 4 выходов.
- **Python sidecar** — быстро, но не Rust-only.

## Ссылки

- `crates/strazh-detect/src/ort_detector.rs`.
- `docs/24-ort.md`.
- ADR-0008 (tract как переносимый fallback).
