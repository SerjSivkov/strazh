# 51. SIMD в motion (M3.2)

Векторизованы два самых горячих цикла motion-детектора; downscale
переписан так, чтобы LLVM мог его векторизовать.

## Что изменено

- **diff + threshold**: 8 пикселей за итерацию через `wide::f32x8`:
  `|blurred - avg| > threshold`, маска → `move_mask()`, счётчик
  изменившихся пикселей. Хвост — скалярный.
- **обновление фона**: `avg = avg·(1-α) + cur·α` через `f32x8`.
- **downscale**: внутренняя сумма по строке блока заменена на срез
  `&src[start..start+factor]` с `iter().sum()`, чтобы убрать проверки
  границ и дать LLVM авто-векторизацию.

`wide` — стабильный портируемый SIMD (SSE2/AVX/NEON), без nightly
`std::simd`.

## A/B

`STRAZH_MOTION_SCALAR=1` переключает diff/threshold на скалярный цикл
(поле `MotionDetector::simd`), остальное без изменений:

```bash
docker exec frigate /tmp/strazh-bench --self-test
docker exec -e STRAZH_MOTION_SCALAR=1 frigate /tmp/strazh-bench --self-test
```

## Замер (сервер, 120 синтетических кадров 1280×720, load ~25)

| Вариант | avg | p50 | p95 | max |
| --- | --- | --- | --- | --- |
| SIMD | **17.37 ms** | **15.68** | 37.98 | 51.17 |
| scalar | 19.29 ms | 17.13 | 44.48 | 71.74 |

Выигрыш ~10% по avg и ~9% по p50; p95/max шумят из-за конкуренции с
Frigate. Абсолютные значения на этом хосте высокие (загрузка ~25 на
6 vCPU), важна разница.

## Тесты

- `diff_threshold_matches_scalar` — SIMD и скалярный вариант дают
  одинаковые маски и счётчик (включая хвост, не кратный 8);
- `average_update_matches_scalar` — расхождение < 1e-4;
- `downscale_matches_reference` — средние по блокам 2×2;
- существующие тесты детектора (статика, движущийся объект, маска)
  проходят без изменений.

## Ограничения

- `box_blur_3x3` и `dilate_3x3` остались скалярными: strided-доступ и
  зависимости по соседям, выигрыш от SIMD меньше, чем сложность.
- Замер только self-test; на реальных клипах — M3.5.
- Нагрузка сервера делает абсолютные числа шумными; для точных цифр
  нужен отдельный хост без Frigate.

## Ссылки

- `crates/strazh-motion/src/lib.rs`.
- `docs/08-benchmarks.md`, `docs/10-server-baseline.md`.
