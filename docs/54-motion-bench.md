# 54. Бенчмарк motion vs Frigate (M3.5)

Сравнение нашего motion-детектора с `ImprovedMotionDetector` Frigate 0.18.3
на одинаковых клипах и одинаковом железе.

## Методика

- Сервер `nvr-host`, контейнер `frigate`, load average ~25 (Frigate
  занимает ~600% CPU) — абсолютные числа пессимистичны, важны соотношения.
- Клипы 1280×720, 25 fps, 10 с, H.264: `static`, `moving` (квадрат
  движется), `flash` (вспышка на 5–5.2 с).
- Frigate: `bench/frigate_motion.py` — кадры декодируются OpenCV,
  конвертируются в YUV420p (формат камеры Frigate), замеряется только
  `detect()`.
- strazh: `strazh-bench --input clip --fps 5` — декод FFmpeg, замер только
  `MotionDetector::detect`; `--motion-height` и пороги те же.
- Параметры: `threshold=25`, `contour_area=20`, `frame_alpha=0.05`,
  `improve_contrast=false`.

## Результаты (moving, 3 прогона)

| motion height | strazh avg | Frigate avg | отношение |
| --- | --- | --- | --- |
| 180 (наш default) | 1.33–1.62 ms | 2.82–3.41 ms | **strazh ~2× быстрее** |
| 100 (default Frigate) | 2.16–2.75 ms | 1.67–1.80 ms | strazh ~1.3–1.5× медленнее |

p50 при 180: 0.70–0.80 ms против 1.31–1.60 ms; при 100: 1.17–1.78 против
0.84–0.86. p95/max шумят из-за конкуренции с Frigate.

## Что дало ускорение

Исходный вариант (SIMD diff + blur) на 180 показывал 8.8 ms — в 2.5 раза
медленнее Frigate. Изменения:

1. **Удалён 3×3 box blur**: area-average downscale 4×4 уже усредняет
   16 пикселей и подавляет шум; Frigate 0.18.3 blur не делает.
2. **Downscale factor 4 специализирован**: 4 сложения + сдвиг вместо
   float-умножения и обобщённого цикла.
3. **Dilation 3×3 векторизована** (`wide::u8x16`): OR девяти сдвинутых
   строк по 16 пикселей за итерацию.

Итог: 8.8 → 1.3–1.6 ms на 180.

## Почему 100 медленнее

При `frame_height=100` целочисленный factor = 7, и работает обобщённый
путь downscale (49 чтений на пиксель, float-деление). Frigate использует
`cv2.resize(INTER_AREA)` с произвольным масштабом. При 180 factor = 4 и
специализированный путь быстрее OpenCV.

Рекомендация: оставить `motion.frame_height: 180` (наш default) либо
оптимизировать factor 7 (integral image / u32-чтения).

## Стоимость на камеру

1.5 ms × 5 fps = 0.75% одного ядра; 13 камер ≈ 10% ядра — сравнимо с
прежними замерами, но без Python/scipy.

## Воспроизведение

```bash
# клипы
docker cp bench/make_motion_clips.sh frigate:/tmp/motion-bench/
docker exec frigate sh /tmp/motion-bench/make_motion_clips.sh

# Frigate
docker exec -e PYTHONPATH=/opt/frigate frigate \
  python3 /tmp/motion-bench/frigate_motion.py /tmp/motion-bench/moving.mp4 180

# strazh
docker exec frigate /tmp/strazh-bench --ffmpeg /usr/lib/ffmpeg/8.0/bin/ffmpeg \
  --input /tmp/motion-bench/moving.mp4 --duration 10 --fps 5 \
  --motion-height 180 --threshold 25 --min-area 20
```

## Ограничения

- Синтетические клипы; реальные сцены с шумом/ИК могут отличаться.
- Frigate-харнесс использует 0.18.3 из контейнера, не 0.19.
- Замер `detect()` без декода: декод сравнивался отдельно в M3.6.
- Load average ~25: абсолютные значения не переносятся на спокойный хост.

## Ссылки

- `bench/frigate_motion.py`, `bench/make_motion_clips.sh`.
- `docs/51-motion-simd.md`, `docs/10-server-baseline.md`.
