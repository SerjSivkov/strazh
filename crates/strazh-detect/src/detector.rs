//! Detector abstraction.
//!
//! Detector output follows Frigate's convention: normalized coordinates in
//! `[0, 1]` relative to the region, ordered `(ymin, xmin, ymax, xmax)`.
//! [`detection_to_rect`] converts them to frame pixels.

use strazh_core::Rect;
use thiserror::Error;

use crate::tensor::{InputSpec, Tensor};

/// One raw detector output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detection {
    pub class_id: usize,
    pub score: f32,
    /// Normalized to the region: `0.0..=1.0`.
    pub ymin: f32,
    pub xmin: f32,
    pub ymax: f32,
    pub xmax: f32,
}

impl Detection {
    pub const fn new(
        class_id: usize,
        score: f32,
        ymin: f32,
        xmin: f32,
        ymax: f32,
        xmax: f32,
    ) -> Self {
        Self {
            class_id,
            score,
            ymin,
            xmin,
            ymax,
            xmax,
        }
    }
}

#[derive(Debug, Error)]
pub enum DetectorError {
    #[error("model error: {0}")]
    Model(String),
    #[error("tensor shape mismatch: expected {expected:?}, got {actual:?}")]
    Shape {
        expected: [usize; 4],
        actual: [usize; 4],
    },
    #[error("inference failed: {0}")]
    Inference(String),
}

/// A detector backend.
pub trait Detector: Send {
    /// Tensor shape/format the backend expects.
    fn input_spec(&self) -> InputSpec;

    /// Run inference on one prepared tensor.
    fn detect(&mut self, input: &Tensor) -> Result<Vec<Detection>, DetectorError>;

    /// Run a batch. The default implementation loops; real backends (ONNX,
    /// TFLite) can override it with a single batched call.
    fn detect_batch(&mut self, inputs: &[Tensor]) -> Result<Vec<Vec<Detection>>, DetectorError> {
        inputs.iter().map(|input| self.detect(input)).collect()
    }
}

/// Convert a normalized detection to frame pixels, clipping to the frame.
///
/// Mirrors Frigate's `detect()` conversion in `frigate/video/detect.py`.
/// Returns `None` for boxes outside the frame or with zero area.
pub fn detection_to_rect(
    detection: &Detection,
    region: Rect,
    frame_width: u32,
    frame_height: u32,
) -> Option<Rect> {
    let size = region.w as f32;

    let x_min = (detection.xmin * size + region.x as f32).max(0.0);
    let y_min = (detection.ymin * size + region.y as f32).max(0.0);
    let x_max = (detection.xmax * size + region.x as f32).min(frame_width as f32 - 1.0);
    let y_max = (detection.ymax * size + region.y as f32).min(frame_height as f32 - 1.0);

    if x_min >= frame_width as f32 - 1.0 || y_min >= frame_height as f32 - 1.0 {
        return None;
    }

    let width = (x_max - x_min).max(0.0) as u32;
    let height = (y_max - y_min).max(0.0) as u32;

    if width == 0 || height == 0 {
        return None;
    }

    Some(Rect::new(x_min as u32, y_min as u32, width, height))
}

/// Deterministic detector for pipeline wiring and tests.
#[derive(Debug, Clone)]
pub struct MockDetector {
    spec: InputSpec,
    detections: Vec<Detection>,
    calls: usize,
}

impl MockDetector {
    pub fn new(spec: InputSpec, detections: Vec<Detection>) -> Self {
        Self {
            spec,
            detections,
            calls: 0,
        }
    }

    pub fn calls(&self) -> usize {
        self.calls
    }
}

impl Detector for MockDetector {
    fn input_spec(&self) -> InputSpec {
        self.spec
    }

    fn detect(&mut self, _input: &Tensor) -> Result<Vec<Detection>, DetectorError> {
        self.calls += 1;
        Ok(self.detections.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tensor::{DType, Layout, ModelPixelFormat};

    fn spec() -> InputSpec {
        InputSpec {
            width: 320,
            height: 320,
            layout: Layout::Nhwc,
            pixel_format: ModelPixelFormat::Rgb,
            dtype: DType::U8,
        }
    }

    fn tensor() -> Tensor {
        Tensor {
            shape: [1, 320, 320, 3],
            layout: Layout::Nhwc,
            data: crate::tensor::TensorData::U8(vec![0; 320 * 320 * 3]),
        }
    }

    #[test]
    fn detection_maps_to_frame_pixels() {
        // Region at (100, 50), size 320. Detection covers the middle half.
        let detection = Detection::new(0, 0.9, 0.25, 0.25, 0.75, 0.75);
        let rect = detection_to_rect(&detection, Rect::new(100, 50, 320, 320), 1280, 720)
            .expect("box inside frame");

        assert_eq!(rect, Rect::new(180, 130, 160, 160));
    }

    #[test]
    fn detection_outside_frame_is_dropped() {
        let detection = Detection::new(0, 0.9, 1.0, 1.0, 1.0, 1.0);
        assert!(detection_to_rect(&detection, Rect::new(0, 0, 320, 320), 320, 320).is_none());
    }

    #[test]
    fn zero_area_detection_is_dropped() {
        let detection = Detection::new(0, 0.9, 0.5, 0.5, 0.5, 0.5);
        assert!(detection_to_rect(&detection, Rect::new(0, 0, 320, 320), 1280, 720).is_none());
    }

    #[test]
    fn mock_detector_returns_detections_and_counts_calls() {
        let detection = Detection::new(2, 0.8, 0.1, 0.1, 0.2, 0.2);
        let mut detector = MockDetector::new(spec(), vec![detection]);

        assert_eq!(detector.input_spec().width, 320);
        let result = detector.detect(&tensor()).unwrap();
        assert_eq!(result, vec![detection]);
        assert_eq!(detector.calls(), 1);
    }

    #[test]
    fn batch_default_calls_detect_per_input() {
        let detection = Detection::new(0, 0.7, 0.1, 0.1, 0.2, 0.2);
        let mut detector = MockDetector::new(spec(), vec![detection]);
        let inputs = vec![tensor(), tensor(), tensor()];

        let results = detector.detect_batch(&inputs).unwrap();
        assert_eq!(results.len(), 3);
        assert_eq!(detector.calls(), 3);
    }
}
