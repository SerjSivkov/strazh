//! YOLOv9 license-plate detector via ONNX Runtime (`load-dynamic`).
//!
//! Model: `yolov9-256-license-plates.onnx`, input `[1,3,256,256]` CHW f32,
//! output `[1,7]` = `[batch_index, x1, y1, x2, y2, class, score]`.
//! Mirrors Frigate's `_detect_license_plate`: letterbox to 256², pick the
//! best score >= `detection_threshold`, map back with 5% expansion.

use std::path::Path;

use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor as OrtTensor;
use thiserror::Error;

use crate::image::{letterbox_rgb, PlateBox};
use crate::DET_SIZE;

#[derive(Debug, Error)]
pub enum PlateDetectorError {
    #[error("model error: {0}")]
    Model(String),
    #[error("inference failed: {0}")]
    Inference(String),
}

pub struct PlateDetector {
    session: Session,
    input_name: String,
    output_name: String,
}

impl PlateDetector {
    /// Load the model. `environment` must be initialized with the shared
    /// ONNX Runtime library (`ort::init_from(...)`).
    pub fn new(
        environment: &Environment,
        model_path: impl AsRef<Path>,
    ) -> Result<Self, PlateDetectorError> {
        let session = Session::builder(environment)
            .map_err(|error| PlateDetectorError::Model(error.to_string()))?
            .with_intra_threads(1)
            .map_err(|error| PlateDetectorError::Model(error.to_string()))?
            .commit_from_file(model_path)
            .map_err(|error| PlateDetectorError::Model(error.to_string()))?;

        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .ok_or_else(|| PlateDetectorError::Model("plate model has no inputs".into()))?;
        let output_name = session
            .outputs()
            .first()
            .map(|output| output.name().to_string())
            .ok_or_else(|| PlateDetectorError::Model("plate model has no outputs".into()))?;

        Ok(Self {
            session,
            input_name,
            output_name,
        })
    }

    /// Detect the best plate in an RGB image (interleaved RGB bytes).
    /// Returns `None` when no plate exceeds `min_score`.
    pub fn detect(
        &mut self,
        rgb: &[u8],
        src_w: usize,
        src_h: usize,
        min_score: f32,
        min_area: f32,
    ) -> Result<Option<PlateBox>, PlateDetectorError> {
        if rgb.len() < src_w * src_h * 3 {
            return Err(PlateDetectorError::Inference(
                "image buffer too small".into(),
            ));
        }

        let (tensor, geometry) = letterbox_rgb(rgb, src_w, src_h, DET_SIZE);
        let shape = [1usize, 3, DET_SIZE, DET_SIZE];
        let input = OrtTensor::from_array((shape, tensor))
            .map_err(|error| PlateDetectorError::Inference(error.to_string()))?;

        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => input])
            .map_err(|error| PlateDetectorError::Inference(error.to_string()))?;

        let output = outputs
            .get(self.output_name.as_str())
            .ok_or_else(|| PlateDetectorError::Inference("output tensor not found".into()))?;
        let (_shape, data) = output
            .try_extract_tensor::<f32>()
            .map_err(|error| PlateDetectorError::Inference(error.to_string()))?;

        // Output is [1, 7] — one detection: [idx, x1, y1, x2, y2, class, score].
        // Some exports emit a zero row (no detection): score == 0.
        if data.len() < 7 {
            return Ok(None);
        }
        let score = data[6];
        if !score.is_finite() || score < min_score {
            return Ok(None);
        }

        let box_ = geometry.map_box(data[1], data[2], data[3], data[4], score);
        if box_.area() < min_area {
            return Ok(None);
        }
        Ok(Some(box_))
    }
}
