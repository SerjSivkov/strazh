# 53. Debug dump motion (M3.4)

Сравнение с Frigate на уровне кадров: motion-luma + боксы + состояние
калибровки.

## Запуск

```bash
strazh run --config … \
  --debug-dir /tmp/motion-debug \
  --debug-every 0 \
  --debug-max 200
```

- `--debug-every N` — писать каждый N-й кадр; `0` — только кадры с
  боксами или калибровкой;
- `--debug-max` — предел файлов на камеру (0 = без предела).

## Формат

```
<debug-dir>/<camera>/<frame_time>-<index>.pgm   # P5, blurred luma
<debug-dir>/<camera>/<frame_time>-<index>.json  # метаданные
```

JSON:

```json
{
  "frame_time": 1764890000.123,
  "motion_pct": 0.012,
  "calibrating": false,
  "width": 320,
  "height": 180,
  "boxes": [{"x": 120, "y": 64, "w": 80, "h": 96}]
}
```

- `width`/`height` — разрешение motion-кадра (не исходного);
- боксы — в координатах исходного кадра (после масштабирования), как в
  событиях;
- PGM — размытая luma, по которой считается разница (то же, что видит
  порог).

## Просмотр

```bash
ffmpeg -i 1764890000.123-00000.pgm frame.png
# или
convert 1764890000.123-00000.pgm frame.png
```

Боксы можно наложить любым инструментом по JSON (или сравнить списки
боксов с Frigate `/api/{camera}/events`/debug-выводом).

## Тесты

- `writes_pgm_and_meta_for_motion_frames` — PGM-заголовок и размер,
  JSON с `motion_pct`/боксами;
- `respects_every_and_max` — интервал и лимит;
- `sanitizes_camera_name`.

## Ограничения

- Пишется только motion-luma, не полноразмерный кадр: для визуального
  сравнения «как выглядит сцена» нужен отдельный дамп кадра.
- Нет наложения боксов на изображение — только JSON.
- Дубликаты `frame_time` возможны при файловом источнике без `-re`
  (время системное).

## Ссылки

- `crates/strazh-motion/src/debug.rs`.
- `docs/14-motion-masks.md`, `docs/52-calibration.md`.
