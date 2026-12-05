//! ONNX Runtime detector.
//!
//! Supports two output layouts:
//!
//! * **YOLOv8/v11** — `[1, 4 + classes, anchors]` (or transposed
//!   `[1, anchors, 4 + classes]`), normalized boxes `(cx, cy, w, h)` plus
//!   per-class scores;
//! * **SSD6** — `[1, N, 6]` rows of `(x1, y1, x2, y2, score, class)`,
//!   normalized to the input.
//!
//! The model path is runtime configuration; `models/` is gitignored. Use
//! `models/download.sh` to fetch YOLOv8n for a smoke test.

use std::path::Path;

use ort::session::Session;
use ort::value::Tensor as OrtTensor;

use crate::detector::{Detection, Detector, DetectorError};
use crate::tensor::{DType, InputSpec, Tensor, TensorData};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    /// YOLO: `channels = 4 + class_count`.
    Yolo { class_count: usize },
    /// SSD rows: `x1, y1, x2, y2, score, class`.
    Ssd6,
}

pub struct OnnxDetector {
    _environment: ort::environment::Environment,
    session: Session,
    input_name: String,
    output_name: String,
    spec: InputSpec,
    labels: Vec<String>,
    confidence: f32,
    format: OutputFormat,
}

impl OnnxDetector {
    pub fn new(
        model_path: impl AsRef<Path>,
        spec: InputSpec,
        labels: Vec<String>,
        confidence: f32,
        format: OutputFormat,
    ) -> Result<Self, DetectorError> {
        let environment = ort::init()
            .with_name("nvr-core")
            .build()
            .map_err(|error| DetectorError::Model(error.to_string()))?;

        let session = Session::builder(&environment)
            .map_err(|error| DetectorError::Model(error.to_string()))?
            .with_intra_threads(2)
            .map_err(|error| DetectorError::Model(error.to_string()))?
            .commit_from_file(model_path)
            .map_err(|error| DetectorError::Model(error.to_string()))?;

        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .ok_or_else(|| DetectorError::Model("model has no inputs".into()))?;
        let output_name = session
            .outputs()
            .first()
            .map(|output| output.name().to_string())
            .ok_or_else(|| DetectorError::Model("model has no outputs".into()))?;

        Ok(Self {
            _environment: environment,
            session,
            input_name,
            output_name,
            spec,
            labels,
            confidence,
            format,
        })
    }

    pub fn label(&self, class_id: usize) -> String {
        self.labels
            .get(class_id)
            .cloned()
            .unwrap_or_else(|| format!("class_{class_id}"))
    }
}

impl Detector for OnnxDetector {
    fn input_spec(&self) -> InputSpec {
        self.spec
    }

    fn detect(&mut self, input: &Tensor) -> Result<Vec<Detection>, DetectorError> {
        if input.shape != [1, self.spec.height as usize, self.spec.width as usize, 3]
            && input.shape != [1, 3, self.spec.height as usize, self.spec.width as usize]
        {
            return Err(DetectorError::Shape {
                expected: [1, self.spec.height as usize, self.spec.width as usize, 3],
                actual: input.shape,
            });
        }

        let outputs = match &input.data {
            TensorData::F32(data) => {
                let tensor = OrtTensor::from_array((input.shape, data.clone()))
                    .map_err(|error| DetectorError::Inference(error.to_string()))?;
                self.session
                    .run(ort::inputs![self.input_name.as_str() => tensor])
                    .map_err(|error| DetectorError::Inference(error.to_string()))?
            }
            TensorData::U8(data) => {
                let tensor = OrtTensor::from_array((input.shape, data.clone()))
                    .map_err(|error| DetectorError::Inference(error.to_string()))?;
                self.session
                    .run(ort::inputs![self.input_name.as_str() => tensor])
                    .map_err(|error| DetectorError::Inference(error.to_string()))?
            }
        };

        let output = outputs
            .get(self.output_name.as_str())
            .ok_or_else(|| DetectorError::Inference("output tensor not found".into()))?;

        let (shape, data) = output
            .try_extract_tensor::<f32>()
            .map_err(|error| DetectorError::Inference(error.to_string()))?;

        let dims: Vec<usize> = shape.iter().map(|value| *value as usize).collect();

        match self.format {
            OutputFormat::Yolo { class_count } => Ok(parse_yolo(
                data,
                &dims,
                self.spec.width,
                self.spec.height,
                class_count,
                self.confidence,
            )),
            OutputFormat::Ssd6 => Ok(parse_ssd6(
                data,
                &dims,
                self.spec.width,
                self.spec.height,
                self.confidence,
            )),
        }
    }
}

/// Parse YOLOv8/v11 output into normalized detections.
pub fn parse_yolo(
    data: &[f32],
    dims: &[usize],
    input_width: u32,
    input_height: u32,
    class_count: usize,
    confidence: f32,
) -> Vec<Detection> {
    if dims.len() != 3 || dims[0] != 1 {
        return Vec::new();
    }

    let channels = 4 + class_count;
    let (rows, cols, transposed) = if dims[1] == channels {
        (dims[1], dims[2], false)
    } else if dims[2] == channels {
        (dims[2], dims[1], true)
    } else {
        return Vec::new();
    };

    if data.len() < rows * cols {
        return Vec::new();
    }

    let mut detections = Vec::new();

    for anchor in 0..cols {
        let get = |channel: usize| -> f32 {
            if transposed {
                data[anchor * rows + channel]
            } else {
                data[channel * cols + anchor]
            }
        };

        let cx = get(0);
        let cy = get(1);
        let width = get(2);
        let height = get(3);

        let mut best_class = 0;
        let mut best_score = 0.0f32;

        for class in 0..class_count {
            let score = get(4 + class);
            if score > best_score {
                best_score = score;
                best_class = class;
            }
        }

        if best_score < confidence {
            continue;
        }

        let x1 = ((cx - width / 2.0) / input_width as f32).clamp(0.0, 1.0);
        let y1 = ((cy - height / 2.0) / input_height as f32).clamp(0.0, 1.0);
        let x2 = ((cx + width / 2.0) / input_width as f32).clamp(0.0, 1.0);
        let y2 = ((cy + height / 2.0) / input_height as f32).clamp(0.0, 1.0);

        if x2 <= x1 || y2 <= y1 {
            continue;
        }

        detections.push(Detection::new(best_class, best_score, y1, x1, y2, x2));
    }

    detections
}

/// Parse `[1, N, 6]` SSD rows: `x1, y1, x2, y2, score, class`.
pub fn parse_ssd6(
    data: &[f32],
    dims: &[usize],
    _input_width: u32,
    _input_height: u32,
    confidence: f32,
) -> Vec<Detection> {
    let rows = match dims {
        [1, rows, 6] => *rows,
        [rows, 6] => *rows,
        _ => return Vec::new(),
    };

    if data.len() < rows * 6 {
        return Vec::new();
    }

    let mut detections = Vec::new();

    for row in 0..rows {
        let offset = row * 6;
        let x1 = data[offset];
        let y1 = data[offset + 1];
        let x2 = data[offset + 2];
        let y2 = data[offset + 3];
        let score = data[offset + 4];
        let class_id = data[offset + 5].max(0.0) as usize;

        if score < confidence || x2 <= x1 || y2 <= y1 {
            continue;
        }

        detections.push(Detection::new(class_id, score, y1, x1, y2, x2));
    }

    detections
}

/// Convert a prepared tensor to the dtype the model expects.
///
/// `prepare_tensor` already writes the requested dtype, so this is only a
/// guard for callers that pass `u8` to a float model.
pub fn tensor_matches_dtype(input: &Tensor, dtype: DType) -> bool {
    matches!(
        (&input.data, dtype),
        (TensorData::U8(_), DType::U8) | (TensorData::F32(_), DType::F32 | DType::F32Normalized)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yolo_output_is_parsed() {
        // 1 anchor, 2 classes: cx=320, cy=320, w=100, h=200, scores 0.1/0.9.
        let data = vec![320.0, 320.0, 100.0, 200.0, 0.1, 0.9];
        let dims = [1, 6, 1];
        let detections = parse_yolo(&data, &dims, 640, 640, 2, 0.5);
        assert_eq!(detections.len(), 1);

        let detection = detections[0];
        assert_eq!(detection.class_id, 1);
        assert!((detection.score - 0.9).abs() < 1e-6);
        assert!((detection.xmin - 0.421875).abs() < 1e-3);
        assert!((detection.ymin - 0.34375).abs() < 1e-3);
        assert!((detection.xmax - 0.578125).abs() < 1e-3);
        assert!((detection.ymax - 0.65625).abs() < 1e-3);
    }

    #[test]
    fn yolo_low_confidence_is_dropped() {
        let data = vec![320.0, 320.0, 100.0, 100.0, 0.1, 0.2];
        let dims = [1, 6, 1];
        assert!(parse_yolo(&data, &dims, 640, 640, 2, 0.5).is_empty());
    }

    #[test]
    fn yolo_transposed_output_is_parsed() {
        // [1, anchors, channels]
        let data = vec![320.0, 320.0, 100.0, 200.0, 0.1, 0.9];
        let dims = [1, 1, 6];
        let detections = parse_yolo(&data, &dims, 640, 640, 2, 0.5);
        assert_eq!(detections.len(), 1);
        assert_eq!(detections[0].class_id, 1);
    }

    #[test]
    fn ssd6_output_is_parsed() {
        let data = vec![0.1, 0.2, 0.5, 0.7, 0.8, 0.0];
        let dims = [1, 1, 6];
        let detections = parse_ssd6(&data, &dims, 300, 300, 0.5);
        assert_eq!(detections.len(), 1);
        assert!((detections[0].score - 0.8).abs() < 1e-6);
    }

    #[test]
    fn tensor_dtype_guard() {
        let tensor = Tensor {
            shape: [1, 1, 1, 3],
            layout: crate::tensor::Layout::Nhwc,
            data: TensorData::F32(vec![0.0; 3]),
        };
        assert!(tensor_matches_dtype(&tensor, DType::F32));
        assert!(!tensor_matches_dtype(&tensor, DType::U8));
    }
}
