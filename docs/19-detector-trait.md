# 19. Detector trait (M4.3)

Абстракция детектора, чтобы ONNX/TFLite/Coral/sidecar подключались без
изменения пайплайна.

## Формат детекции

Как у Frigate: нормализованные координаты **относительно региона**,
порядок `(ymin, xmin, ymax, xmax)`:

```rust
Detection {
    class_id: usize,
    score: f32,
    ymin: f32, xmin: f32, ymax: f32, xmax: f32,
}
```

`detection_to_rect` переводит их в пиксели кадра:

```
x_min = xmin * region.w + region.x
y_min = ymin * region.w + region.y   // регион квадратный
x_max = min(xmax * region.w + region.x, frame_w - 1)
y_max = min(ymax * region.w + region.y, frame_h - 1)
```

Боксы вне кадра или нулевой площади отбрасываются.

## Trait

```rust
pub trait Detector: Send {
    fn input_spec(&self) -> InputSpec;
    fn detect(&mut self, input: &Tensor) -> Result<Vec<Detection>, DetectorError>;

    // по умолчанию — цикл; ONNX/TFLite могут переопределить батчем
    fn detect_batch(&mut self, inputs: &[Tensor])
        -> Result<Vec<Vec<Detection>>, DetectorError> { ... }
}
```

`InputSpec` — размер/layout/формат/dtype, которые бэкенд ожидает.

## MockDetector

Детерминированный бэкенд для проводки пайплайна и тестов:

```rust
let mut detector = MockDetector::new(spec, vec![
    Detection::new(0, 0.9, 0.1, 0.1, 0.2, 0.2),
]);
let detections = detector.detect(&tensor)?;
```

Считает вызовы (`calls()`), чтобы проверять батчинг и частоту.

## Тесты

- `detection_maps_to_frame_pixels` — регион (100,50,320), бокс в середине →
  (180,130,160,160).
- `detection_outside_frame_is_dropped`.
- `zero_area_detection_is_dropped`.
- `mock_detector_returns_detections_and_counts_calls`.
- `batch_default_calls_detect_per_input`.

## Ограничения

- NMS/фильтры — M4.6.
- Реальный бэкенд — M4.4 (ONNX) / M4.5 (TFLite).
- Нет батчинга по камерам (только по регионам одного кадра).
- Нет порогов по классам; это будет в NMS/фильтрах.

## Ссылки

- Frigate: `frigate/video/detect.py` (`detect`), `frigate/object_detection/base.py`.
- `crates/strazh-detect/src/detector.rs`.
- `docs/18-tensor-prep.md`, `docs/17-detection-regions.md`.
