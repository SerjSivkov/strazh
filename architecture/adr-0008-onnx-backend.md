# ADR-0008: ONNX-бэкенд — tract-onnx вместо ort

- Status: accepted
- Date: 2026-12-05
- Deciders: Sergey Sivkov

## Context

Для детекции нужен ONNX-бэкенд. Первый выбор был `ort`
(ONNX Runtime 1.31, `download-binaries` + статическая линковка). На macOS он
работает, но сборка на целевом сервере (Debian 12) упала на линковке:

```
rust-lld: undefined symbol: std::to_chars(char*, char*, long double, ...)
  referenced by logging.cc in libort_sys-*.rlib
```

Prebuilt `libonnxruntime.a` собран с более новым libstdc++ (C++23
`std::to_chars` для `long double`), чем на сервере. Это не ошибка нашего
кода, а несовместимость бинарника. Пересборка ONNX Runtime из исходников на
сервере слишком тяжёлая.

## Decision

Использовать **`tract-onnx` 0.23** — pure-Rust ONNX-инференс:

- нет нативных зависимостей и проблем линковки;
- один статический бинарник, собирается на Debian 12;
- API: `model_for_path → into_optimized → into_runnable → run`;
- YOLOv8n загружается и работает (smoke test).

`ort` остаётся возможным будущим ускорением: его можно вернуть через
`load-dynamic` + shared `libonnxruntime.so`, но это отдельное решение
(доп. библиотека в контейнере, подбор версии).

## Consequences

Плюсы:

- Сборка на сервере проходит без C++/libstdc++ сюрпризов.
- Нет внешних `.so`/`.dylib`; проще деплой.
- Кроссплатформенность (Linux/macOS/Windows).

Минусы:

- Tract медленнее ONNX Runtime: на Mac YOLOv8n 640×640 — ~94 мс/инференс
  (ort был ~20–30 мс). На сервере может быть 150–400 мс.
- Придётся ограничивать регионы/частоту или использовать модель меньше
  (320×320), пока не вернём быстрый рантайм.
- Tract может не поддерживать экзотические ONNX-операторы; для YOLOv8
  проверено.

## Alternatives considered

- **ort static** — не линкуется на Debian 12.
- **ort load-dynamic + shared ONNX Runtime** — быстрее, но нужна
  совместимая `.so` в контейнере и версия API; отложено.
- **OpenVINO** — в контейнере Frigate есть runtime и модель SSD, но
  Rust-биндинги/сборка сложнее; отложено.
- **TFLite C API** — в контейнере нет `libtensorflowlite_c.so`, только
  Python-обёртка; отложено.
- **Python-детектор как sidecar** — не rewrite; только как временный мост.

## Ссылки

- `crates/strazh-detect/src/onnx.rs`.
- `crates/strazh-detect/tests/onnx_smoke.rs`.
- `docs/21-onnx-detector.md`.
