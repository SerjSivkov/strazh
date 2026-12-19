# Architecture Decision Records (ADR)

Здесь фиксируются архитектурные решения: контекст, решение, последствия и
рассмотренные альтернативы. Это не документация по реализации — она лежит в
[`docs/`](../docs). Правило: если решение меняет структуру, зависимости,
модель процессов, формат хранения или API — ему нужен ADR.

## Формат

```
# ADR-NNNN: Краткое название

- Status: proposed | accepted | superseded by ADR-XXXX | deprecated
- Date: YYYY-MM-DD
- Deciders: ...

## Context
Почему возник вопрос, какие ограничения.

## Decision
Что решили, в одном-двух абзацах.

## Consequences
Что становится проще, что сложнее, какие риски.

## Alternatives considered
Что ещё рассматривали и почему отвергли.
```

## Индекс

| ADR | Решение | Статус |
| --- | --- | --- |
| [0001](adr-0001-rust-only.md) | Только Rust для реализации | accepted |
| [0002](adr-0002-boundaries.md) | Границы: переписываем ядро, не FFmpeg/go2rtc | accepted |
| [0003](adr-0003-staged-capture.md) | Staged capture: ffmpeg-child → in-process libav | accepted |
| [0004](adr-0004-keyframe-mode.md) | Keyframe-only для motion-only камер | accepted |
| [0005](adr-0005-frigate-compat.md) | Совместимость конфига/хранения/API с Frigate | accepted |
| [0006](adr-0006-frame-pool.md) | Пул кадров и `Arc<Frame>` без копий | accepted |
| [0007](adr-0007-supervision.md) | Один процесс, per-camera задачи, restart/backoff | accepted |
| [0008](adr-0008-onnx-backend.md) | ONNX-бэкенд: tract-onnx вместо ort | accepted |
| [0009](adr-0009-ort-load-dynamic.md) | ort через load-dynamic + shared ONNX Runtime | accepted |
| [0010](adr-0010-openvino.md) | OpenVINO SSD 300 как быстрый CPU-бэкенд | accepted |
| [0011](adr-0011-detector-sidecar.md) | Sidecar-детектор (Coral/Hailo/DeepX) | accepted |
| [0012](adr-0012-person-identity.md) | Персоны: неизвестные ID, слияние по эмбеддингу | accepted |
| [0013](adr-0013-multiple-detectors.md) | Несколько детекторов, выбор по камере | accepted |
| [0014](adr-0014-telegram-notifications.md) | Уведомления в Telegram по персоне | accepted |
| [0015](adr-0015-lpr.md) | Распознавание номеров (YOLOv9 + PaddleOCR) | accepted |
| [0016](adr-0016-audio-detection.md) | Аудиодетекция и HTTP-классификатор | accepted |

## Когда обновлять

- Перед реализацией пункта TODO, который меняет архитектуру.
- При отклонении от ранее принятого ADR — новый ADR со статусом
  `supersedes ADR-XXXX`.
- При замерах, которые подтверждают/опровергают решение — ссылка на
  `docs/` с результатами.
