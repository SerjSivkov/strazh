# ADR-0003: Staged capture — ffmpeg-child, затем in-process libav

- Status: accepted
- Date: 2026-12-05
- Deciders: Sergey Sivkov

## Context

Цель — убрать Python-оверхед, копии и, в перспективе, pipe между декодером и
потребителями. Но:

- сборка `ffmpeg-next`/`rsmpeg` требует libav*-dev и усложняет деплой;
- на сервере уже есть рабочий FFmpeg 8.1 в контейнере Frigate;
- нужно как можно раньше получить end-to-end пайплайн и замеры на сервере.

## Decision

Ввести абстракцию `CaptureSource` и реализовать её в два этапа:

1. **Сейчас:** `FfmpegSource` — дочерний ffmpeg, rawvideo `yuv420p` в stdout.
   Это тот же механизм, что у Frigate, поэтому замеры честные.
2. **Позже:** `LibavSource` — demux/decode/scale в процессе через
   `ffmpeg-next`/`rsmpeg`, за feature flag. Он убирает pipe и позволяет
   hwaccel/zero-copy.

Оба источника отдают `Frame` из общего пула; остальной пайплайн не знает,
откуда кадр.

## Consequences

Плюсы:

- Быстрый старт и ранние замеры.
- Можно сравнить child-process и in-process на одном хосте.
- Легко откатиться, если libav-сборка проблемна.

Минусы:

- На старте декод всё ещё в отдельном процессе (pipe + копия).
- Два пути поддержки, пока LibavSource не станет основным.
- Нужны тесты на оба источника.

## Alternatives considered

- Сразу in-process libav — больше времени до первого результата, риск
  сборки на сервере.
- Оставить только ffmpeg-child навсегда — не убирает pipe и ограничивает
  hwaccel/zero-copy.
