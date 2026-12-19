# 48. Замеры лиц: ArcFace ONNX vs FaceNet (M8.3 / M11.9)

Замеры на тестовом хосте (6 vCPU, load average ~25–38, Frigate
300–450% CPU) внутри контейнера `frigate`, ONNX Runtime 1.24.4 из
`sherpa_onnx`. Абсолютные значения пессимистичны из-за нагрузки; важны
соотношения.

## Обновление 2026-12-19: FaceNet ONNX вместо ArcFace R50

Прод переключён с `arcface.onnx` (R50, 512-d, 167 МБ) на `facenet.onnx`
(FaceNet small, 128-d, 88 МБ, HuggingFace `astaileyyoung/facenet-onnx`).
`EmbeddingSpec::facenet()` уже поддерживал вход 160×160 NHWC `/127.5-1`.

Повторный замер `strazh-face-bench` (lena.jpg, 3 прогона, 1 поток ORT):

| Операция | ArcFace R50 ONNX | FaceNet small ONNX | Выигрыш |
| --- | --- | --- | --- |
| Детекция YuNet | 852 ms | 771 ms | ~1.1× |
| **Эмбеддинг** | **2431 ms** | **343 ms** | **7.1×** |
| Всё событие (avg) | 3283 ms | 1114 ms | **2.9×** |
| CPU user+sys | 2.21 s | 0.72 s | 3.1× |

Качество (different person, `lena` vs `messi5`, порог 0.9):

| Модель | distance | match |
| --- | --- | --- |
| ArcFace R50 (512-d) | 1.387 | false |
| FaceNet small (128-d) | 1.266 | false |

Обе модели уверенно разделяют разные лица. В `faces.db` на проде было
0 записей, поэтому смена размерности эмбеддинга (512 → 128) не потребовала
миграции; `FaceLibrary` в любом случае пропускает вектора другой длины.

Прод: `STRAZH_FACE_EMBEDDING=/models/facenet.onnx`,
`STRAZH_FACE_EMBEDDING_KIND=facenet`, контейнер healthy, все 13 камер
работают. CPU контейнера после перехода ~217–239% (хост был сильнее
нагружен: load 38.5 против 23.7 во время базового замера) — прямое
сравнение CPU некорректно, но latency эмбеддинга упала в 7 раз.

## Архивные замеры (M8.3)

## Модели

| Этап | Модель | Вход | Потоков |
| --- | --- | --- | --- |
| Детекция, strazh-face | `facedet.onnx` (YuNet, 12 голов) | 640×640 | 1–2 |
| Детекция, Frigate | тот же `facedet.onnx` через OpenCV DNN | 640×640 | OpenCV |
| Эмбеддинг, strazh-face | `arcface.onnx` (R50, 512-d) | 112×112 | 1–2 |
| Эмбеддинг, Frigate | `facenet.tflite` (FaceNet small, 512-d) | 160×160 | 2 |

## Латентность

Тест: `lena.jpg` 512×512, `messi5.jpg` 480×640, 1–5 прогонов после
прогрева. `strazh-face-bench` печатает детекцию и эмбеддинг отдельно.

| Операция | Время |
| --- | --- |
| YuNet, strazh-face (ort, 1 поток) | 0.17–0.66 с |
| YuNet, OpenCV (Frigate) | 0.43 с |
| ArcFace R50 ONNX, 1 поток | 2.45–5.34 с |
| ArcFace R50 ONNX, 2 потока | 3.75 с |
| ArcFace R50 ONNX, 4 потока | 4.19 с |
| FaceNet small TFLite, 2 потока | 0.56–0.75 с |

Итог на одно событие (детекция + эмбеддинг):

- strazh-face + ArcFace: **~2.6–5.7 с**;
- Frigate-путь (OpenCV YuNet + FaceNet small): **~1.0–1.2 с**.

ArcFace R50 в 5–8 раз тяжелее FaceNet small на этом CPU; 2 потока —
оптимум, 4 только тратят квант CPU (конкуренция с Frigate).

## Качество (sanity, не бенчмарк)

Одинаковое лицо: `lena.jpg` против горизонтально отражённой копии.
Разные люди: `lena` против `messi5`. Порог 0.9.

| Модель | same-person | different-person |
| --- | --- | --- |
| ArcFace R50 | **0.354** | **1.422** |
| FaceNet small | **0.315** | **1.404** |

Обе модели уверенно разделяют пару; выборки из двух лиц недостаточно для
сравнения точности. Для реальной оценки нужен набор пар (LFW-подобный).

## Детекция

YuNet после NMS (IoU 0.3) находит по одному лицу:

- `lena`: box (200,181,150,213), score 0.894;
- `messi5`: box (230,95,26,33), score 0.873.

До NMS было 9 и 8 перекрывающихся боксов — без NMS события дробились бы.

## Выводы

1. **Детекция** сравнима с OpenCV (тот же ONNX-граф), разница в пределах
   шума загруженного хоста.
2. **Эмбеддинг** — узкое место: ArcFace R50 слишком тяжёл для 6 vCPU под
   Frigate. Для продакшена нужен FaceNet small/MobileFaceNet в ONNX
   (`EmbeddingSpec` уже параметризован) либо OpenVINO/GPU.
3. **Распознавание вынесено в отдельный поток** (`start_face_worker`):
   камера только кладёт кроп в очередь и раз в кадр забирает результат,
   поэтому даже 5-секундный инференс не останавливает capture/detect.
4. Порог 0.9 и `min_faces` работают на обеих моделях.

## Воспроизведение

```bash
# на сервере
docker cp /tmp/strazh-face-target/release/strazh-face-bench frigate:/tmp/face-bench/
docker exec frigate env LD_LIBRARY_PATH=/usr/local/lib/python3.11/dist-packages/sherpa_onnx/lib \
  /tmp/face-bench/strazh-face-bench /tmp/face-bench/images/lena.jpg \
  /tmp/face-bench/models/facedet.onnx /tmp/face-bench/models/arcface.onnx arcface \
  /usr/local/lib/python3.11/dist-packages/sherpa_onnx/lib/libonnxruntime.so \
  3 /tmp/face-bench/images/messi5.jpg /tmp/face-bench/aligned/lena160.png 160

docker exec frigate python3 /tmp/face-bench/opencv_yunet.py /tmp/face-bench/images/lena.jpg
docker exec frigate python3 /tmp/face-bench/tflite_face.py /tmp/face-bench/aligned/*.png
```

Скрипты: `bench/opencv_yunet.py`, `bench/tflite_face.py`,
`bench/inspect_yunet.py`; бинарь — `crates/strazh-face/src/bin/face_bench.rs`.

## Ссылки

- `docs/46-faces.md`, `docs/47-face-library.md`.
- `crates/strazh-face/src/bin/face_bench.rs`.
