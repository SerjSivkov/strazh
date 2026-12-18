//! LPR pipeline: YOLOv9 plate box → OCR → normalized plate string.

use std::path::{Path, PathBuf};

use ort::environment::Environment;
use thiserror::Error;

use strazh_core::LprConfig;

use crate::image::PlateBox;
use crate::ocr::OcrRecognizer;
use crate::plate_detector::PlateDetector;

#[derive(Debug, Error)]
pub enum LprError {
    #[error("model error: {0}")]
    Model(String),
    #[error("inference failed: {0}")]
    Inference(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<crate::plate_detector::PlateDetectorError> for LprError {
    fn from(error: crate::plate_detector::PlateDetectorError) -> Self {
        match error {
            crate::plate_detector::PlateDetectorError::Model(message) => Self::Model(message),
            crate::plate_detector::PlateDetectorError::Inference(message) => {
                Self::Inference(message)
            }
        }
    }
}

impl From<crate::ocr::OcrError> for LprError {
    fn from(error: crate::ocr::OcrError) -> Self {
        match error {
            crate::ocr::OcrError::Model(message) => Self::Model(message),
            crate::ocr::OcrError::Inference(message) => Self::Inference(message),
            crate::ocr::OcrError::Io(error) => Self::Io(error),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Recognition {
    pub plate: String,
    pub confidence: f32,
    pub box_: PlateBox,
}

pub struct LprRuntime {
    detector: PlateDetector,
    ocr: OcrRecognizer,
    config: LprConfig,
}

impl LprRuntime {
    /// Load the four LPR models. Paths come from `lpr:` config, with defaults
    /// matching the paths in the production image (`/models/lpr/...`).
    pub fn new(environment: &Environment, config: &LprConfig) -> Result<Self, LprError> {
        let dir = Path::new("/models/lpr");
        let detector_path = config
            .detector_model
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join("yolov9-256-license-plates.onnx"));
        let ocr_detection = config
            .ocr_detection_model
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join("detection_v5-small.onnx"));
        let ocr_recognition = config
            .ocr_recognition_model
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join("recognition_v4.onnx"));
        let ocr_labels = config
            .ocr_labels
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join("ppocr_keys_v1.txt"));

        // The text-detection model is downloaded and kept for parity with
        // Frigate but not used: the plate box is fed directly to recognition.
        if !ocr_detection.exists() {
            tracing::warn!(path = %ocr_detection.display(), "LPR text-detection model not found");
        }

        let detector = PlateDetector::new(environment, &detector_path)?;
        let ocr = OcrRecognizer::new(environment, &ocr_recognition, &ocr_labels)?;
        Ok(Self {
            detector,
            ocr,
            config: config.clone(),
        })
    }

    /// Recognize a plate in an RGB vehicle crop.
    pub fn recognize(
        &mut self,
        rgb: &[u8],
        width: usize,
        height: usize,
    ) -> Result<Option<Recognition>, LprError> {
        let Some(box_) = self.detector.detect(
            rgb,
            width,
            height,
            self.config.detection_threshold,
            self.config.min_area as f32,
        )?
        else {
            return Ok(None);
        };

        let x1 = (box_.x1 as usize).min(width.saturating_sub(1));
        let y1 = (box_.y1 as usize).min(height.saturating_sub(1));
        let x2 = (box_.x2 as usize).min(width).max(x1 + 1);
        let y2 = (box_.y2 as usize).min(height).max(y1 + 1);
        let crop_w = x2 - x1;
        let crop_h = y2 - y1;
        let mut crop = vec![0u8; crop_w * crop_h * 3];
        for y in 0..crop_h {
            let src = ((y1 + y) * width + x1) * 3;
            let dst = y * crop_w * 3;
            crop[dst..dst + crop_w * 3].copy_from_slice(&rgb[src..src + crop_w * 3]);
        }

        let (plate, confidence) = self.ocr.recognize(&crop, crop_w, crop_h)?;
        let plate = normalize_plate(&plate);
        if plate.len() < self.config.min_length || confidence < self.config.recognition_threshold {
            return Ok(None);
        }

        Ok(Some(Recognition {
            plate,
            confidence,
            box_,
        }))
    }

    /// Map a recognized plate to a known sub-label (with optional edit distance).
    pub fn known_label(&self, plate: &str) -> Option<&str> {
        let mut best: Option<(&str, usize)> = None;
        for (label, plates) in &self.config.known_plates {
            for known in plates {
                let distance = edit_distance(plate, known);
                if distance <= self.config.match_distance
                    && best.map(|(_, d)| distance < d).unwrap_or(true)
                {
                    best = Some((label.as_str(), distance));
                }
            }
        }
        // Legacy `known` map: plate → label.
        if let Some(label) = self.config.known.get(plate) {
            if best.map(|(_, d)| d > 0).unwrap_or(true) {
                return Some(label.as_str());
            }
        }
        best.map(|(label, _)| label)
    }
}

/// Uppercase and strip whitespace/noise characters, like Frigate's defaults.
pub fn normalize_plate(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '%' | '#' | '*' | '?'))
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Levenshtein distance (used for fuzzy known-plate matching).
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut current = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            current[j + 1] = (current[j] + 1)
                .min(previous[j + 1] + 1)
                .min(previous[j] + cost);
        }
        previous = current;
    }
    previous[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_plate() {
        assert_eq!(normalize_plate(" a123bc#77 "), "A123BC77");
    }

    #[test]
    fn edit_distance_handles_substitution() {
        assert_eq!(edit_distance("ABCDE", "ABCBE"), 1);
        assert_eq!(edit_distance("ABCD", "ABCD"), 0);
        assert_eq!(edit_distance("AB", "ABCD"), 2);
    }
}
