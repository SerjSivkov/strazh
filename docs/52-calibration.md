# 52. Калибровка, lightning guard, stationary (M3.3)

## Калибровка

`MotionConfig.calibration_frames` (по умолчанию 10) — сколько тихих
кадров нужно, прежде чем выйти из режима калибровки.

Логика `MotionDetector::detect`:

1. пока `calibrating`, счётчик `calibration_frames_seen` растёт;
2. выйти можно только при `seen >= calibration_frames`, `motion_pct <
   0.05` и `boxes <= 4`;
3. при lightning-событии счётчик сбрасывается — после вспышки модель
   учится заново.

Фон во время калибровки обновляется с `alpha = 0.2` (быстро), после —
с `frame_alpha` (по умолчанию 0.05). При устойчивом движении
(`motion_frames >= 10`) фон тоже обновляется, чтобы «залипший» объект не
считался движением вечно.

## Lightning guard

Если `motion_pct > lightning_threshold` (по умолчанию 0.8):

- детектор возвращает пустой список боксов;
- `calibrating = true`, счётчик калибровки сбрасывается;
- фон обновляется с `alpha = 0.2`, чтобы быстро принять новую яркость.

Это защищает от сотен боксов при переключении IR-фильтра, вспышке или
смене освещения.

## Stationary-логика

«Стоящий» объект — это трекинг, а не motion: `Tracker` помечает трек
стационарным после `stationary_threshold` кадров без смещения
(`TrackedObject::is_stationary`), события продолжают жить, но новые
боксы motion не появляются, потому что фон обновился. Тесты — в
`crates/strazh-track` (M5.1).

## Тесты

- `calibration_needs_minimum_frames` — 2 тихих кадра ещё калибровка,
  3-й (при `calibration_frames=3`) — уже нет;
- `lightning_guard_recalibrates_and_drops_boxes` — 90% кадра изменилось:
  `calibrating=true`, боксов нет, `motion_pct > 0.8`;
- существующие: статика после калибровки, движущийся квадрат, маска.

## Ограничения

- Калибровка не percentile-based, как в Frigate: фон — скользящее
  среднее, а не медиана/перцентиль. Для сцен с редким движением этого
  достаточно, для сложных — следующий шаг.
- `improve_contrast` в конфиге принимается, но CLAHE не применяется.
- Нет отдельного счётчика «lightning events» в метриках.

## Ссылки

- `crates/strazh-motion/src/lib.rs`.
- `crates/strazh-core/src/config.rs`, `docs/26-tracker.md`.
