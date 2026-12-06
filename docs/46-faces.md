# 46. Лица: детекция и эмбеддинги (M8.1)

Новый crate `strazh-face` повторяет пайплайн Frigate 0.19: YuNet → 5 точек →
выравнивание по шаблону ArcFace → эмбеддинг → L2-нормализация.

## Модели

| Роль | Модель | Вход | Выход |
| --- | --- | --- | --- |
| Детектор | YuNet (`facedet.onnx`, OpenCV Zoo) | 640×640, BGR float, mean (104,117,123), NCHW | 12 выходов: `cls/obj/bbox/kps` для stride 8/16/32 |
| Эмбеддинг (small) | FaceNet | 160×160, RGB, `x/127.5-1`, NHWC | вектор |
| Эмбеддинг | ArcFace | 112×112, RGB, `x/127.5-1`, NCHW | 512-d вектор |

Модели не скачиваются автоматически: пути передаются в `YuNetDetector::new`
и `OnnxEmbedder::new`. Инференс — ONNX Runtime в `load-dynamic`
(`--features ort-dynamic`), тот же `libonnxruntime.so`, что у объектного
детектора.

## Пайплайн

```rust
let mut detector = YuNetDetector::new("facedet.onnx", lib, 0.7, 750)?;
let mut embedder = OnnxEmbedder::new("facenet.onnx", lib, EmbeddingSpec::facenet())?;
let faces = recognize_faces(&mut detector, &mut embedder, &rgb, w, h, &FaceConfig::default())?;
// faces[i] = { detection: { rect, score, landmarks }, embedding: Vec<f32> }
```

1. **Letterbox** до 640×640 с сохранением пропорций (padding нулями),
   перевод RGB→BGR, вычитание mean.
2. **Парсинг YuNet**: `score = sqrt(cls·obj)`, box `cx=(col+dx)·stride`,
   `w=exp(dw)·stride`; фильтр по `detection_threshold` и `min_area`, NMS
   (IoU 0.3, как в OpenCV), координаты возвращаются из letterbox в кадр.
3. **Порядок точек**: YuNet отдаёт (правый глаз, левый глаз, нос, правый
   угол рта, левый угол рта); пары сортируются по x, чтобы совпасть с
   шаблоном ArcFace (слева направо в координатах изображения).
4. **Выравнивание**: similarity-преобразование `dst = a·src + b` в
   комплексной плоскости (МНК по 5 точкам) — это те же scale+rotation+
   translation, что `estimateAffinePartial2D`. Warp с билинейной
   интерполяцией в `input_size × input_size`.
5. **Эмбеддинг** и L2-нормализация. Сравнение — евклидово расстояние
   (`distance`), порог `recognition_threshold` (0.9 по умолчанию).

## Конфиг

`FaceRecognitionConfig` теперь содержит пороги Frigate:

```yaml
face_recognition:
  enabled: true
  model_size: small
  min_area: 750
  detection_threshold: 0.7
  recognition_threshold: 0.9
  unknown_score: 0.8
  min_faces: 1
  blur_confidence_filter: true
```

`Default` совпадает с Frigate, а не с нулями serde.

## Тесты

17 тестов без моделей: восстановление similarity (identity, scale+
translation), warp, выравнивание сплошного изображения, letterbox и
mean-вычитание, декодирование голов YuNet, NMS, сортировка точек, нормализация
FaceNet/ArcFace, NCHW-плоскости, L2 и distance, фильтр маленьких лиц в
пайплайне.

## Ограничения

- Нет автоскачивания моделей и валидации на реальном видео — следующий шаг.
- YuNet жёстко 640×640; модели с другой фиксированной формой не подойдут.
- Только ONNX; Frigate использует TFLite FaceNet — конвертировать в ONNX.
- `blur_confidence_filter` пока только в конфиге, снижение уверенности не
  реализовано.
- Библиотека лиц, `sub_label` и API — M8.2.

## Ссылки

- `crates/strazh-face/src/`.
- `docs/27-zones.md`, `architecture/adr-0009-ort-load-dynamic.md`.
