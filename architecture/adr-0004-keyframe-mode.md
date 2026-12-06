# ADR-0004: Keyframe-only для motion-only камер

- Status: accepted
- Date: 2026-12-05
- Deciders: Sergey Sivkov

## Context

9 из 13 камер имеют `detect.enabled: false` и `detect.fps: 1`, но ffmpeg
декодирует все входные ~25 fps, а затем `fps=1` выбрасывает кадры. Это
основной расход CPU на этих камерах.

Замер на сервере (камера 34, 1920×1080, 15 с):

| Режим | CPU (user+sys) | Экономия |
| --- | ---: | ---: |
| full, 5 fps | 1.883 s | — |
| keyframe, 5 fps | 0.797 s | 2.36× |
| full, 1 fps | 1.548 s | — |
| keyframe, 1 fps | 0.555 s | 2.79× |

У камер нет субпотоков (master playlist — только 1920×1080), поэтому
keyframe-only — главный доступный рычаг.

## Decision

Ввести режим capture:

- `Full` — декодировать все кадры (приоритетные камеры, 5 fps);
- `Keyframe` — `-skip_frame nokey` до `-i` (motion-only камеры, 1 fps);
- `Passthrough` — без декода (только remux записи).

Режим выбирается из конфига: `detect.enabled == false` → `Keyframe` по
умолчанию, с возможностью переопределить.

## Consequences

Плюсы:

- Ожидаемое снижение CPU на 9 камерах в ~2.5×.
- Меньше декодируемых кадров — меньше motion/tensor работы.
- Настройка per-camera, можно откатить.

Минусы:

- Motion проверяется реже (частота I-кадров, обычно ~1/s).
- Возможны пропуски коротких событий; для `mode: motion` это приемлемо,
  но нужно проверить на 24–72 ч.
- Приоритетные камеры не трогаем — там full decode.

## Alternatives considered

- Оставить full decode везде — не решает CPU.
- Уменьшить fps выхода — не помогает: декодер всё равно декодирует все
  кадры.
- Субпоток — недоступен у камер.
- HWaccel — на VM нет проброшенного GPU; keyframe-only работает без железа.
