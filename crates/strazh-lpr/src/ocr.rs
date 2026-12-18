//! PaddleOCR text recognition (M11.6 stage 2).
//!
//! We feed the expanded license-plate box directly to the recognition model
//! (height 48, dynamic width padded to 320) — this avoids porting OpenCV
//! contour-based text detection and works well for license plates, which are
//! single-line text. CTC best-path decoding with `ppocr_keys_v1.txt`.

use std::path::Path;

use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor as OrtTensor;
use thiserror::Error;

pub const OCR_HEIGHT: usize = 48;
pub const OCR_WIDTH: usize = 320;

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("model error: {0}")]
    Model(String),
    #[error("inference failed: {0}")]
    Inference(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// PaddleOCR recognition model wrapper.
pub struct OcrRecognizer {
    session: Session,
    input_name: String,
    output_name: String,
    characters: Vec<String>,
}

impl OcrRecognizer {
    pub fn new(
        environment: &Environment,
        model_path: impl AsRef<Path>,
        labels_path: impl AsRef<Path>,
    ) -> Result<Self, OcrError> {
        let session = Session::builder(environment)
            .map_err(|error| OcrError::Model(error.to_string()))?
            .with_intra_threads(1)
            .map_err(|error| OcrError::Model(error.to_string()))?
            .commit_from_file(model_path)
            .map_err(|error| OcrError::Model(error.to_string()))?;

        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .ok_or_else(|| OcrError::Model("OCR model has no inputs".into()))?;
        let output_name = session
            .outputs()
            .first()
            .map(|output| output.name().to_string())
            .ok_or_else(|| OcrError::Model("OCR model has no outputs".into()))?;

        // Frigate's load_labels keeps every line (including empty ones) as a
        // class; an empty line is a valid label. Do not skip them or the class
        // count diverges from the model output (6625 classes).
        let mut characters = vec!["blank".to_string()];
        for line in std::fs::read_to_string(labels_path)?.lines() {
            characters.push(line.trim_end().to_string());
        }
        characters.push(" ".to_string());

        Ok(Self {
            session,
            input_name,
            output_name,
            characters,
        })
    }

    /// Recognize text in an RGB plate crop. Returns `(text, mean_confidence)`.
    pub fn recognize(
        &mut self,
        rgb: &[u8],
        src_w: usize,
        src_h: usize,
    ) -> Result<(String, f32), OcrError> {
        if rgb.len() < src_w * src_h * 3 || src_w == 0 || src_h == 0 {
            return Err(OcrError::Inference("image buffer too small".into()));
        }

        // Convert to grayscale (the model is trained on gray, replicated to 3ch).
        let mut gray = Vec::with_capacity(src_w * src_h);
        for pixel in rgb.chunks_exact(3) {
            gray.push(
                (pixel[0] as f32 * 0.299 + pixel[1] as f32 * 0.587 + pixel[2] as f32 * 0.114)
                    .round()
                    .clamp(0.0, 255.0) as u8,
            );
        }

        let resized_w = (OCR_HEIGHT as f32 * src_w as f32 / src_h as f32)
            .ceil()
            .min(OCR_WIDTH as f32) as usize;
        // Bilinear resample the 1-channel plane to height 48, dynamic width.
        let plane = resize_gray(&gray, src_w, src_h, resized_w.max(1), OCR_HEIGHT);

        // Normalize (x/255 - 0.5)/0.5 and pad with the mean value to 320.
        let mut tensor = vec![0.0f32; 3 * OCR_HEIGHT * OCR_WIDTH];
        let mut mean = 0.0f32;
        for value in &plane {
            mean += (*value as f32 / 255.0 - 0.5) / 0.5;
        }
        mean /= plane.len().max(1) as f32;
        for channel in 0..3 {
            let base = channel * OCR_HEIGHT * OCR_WIDTH;
            for y in 0..OCR_HEIGHT {
                for x in 0..OCR_WIDTH {
                    let value = if x < resized_w {
                        let idx = y * resized_w + x;
                        (plane[idx] as f32 / 255.0 - 0.5) / 0.5
                    } else {
                        mean
                    };
                    tensor[base + y * OCR_WIDTH + x] = value;
                }
            }
        }

        let shape = [1usize, 3, OCR_HEIGHT, OCR_WIDTH];
        let input = OrtTensor::from_array((shape, tensor))
            .map_err(|error| OcrError::Inference(error.to_string()))?;
        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => input])
            .map_err(|error| OcrError::Inference(error.to_string()))?;
        let output = outputs
            .get(self.output_name.as_str())
            .ok_or_else(|| OcrError::Inference("OCR output tensor not found".into()))?;
        let (shape, data) = output
            .try_extract_tensor::<f32>()
            .map_err(|error| OcrError::Inference(error.to_string()))?;

        let dims: Vec<usize> = shape.iter().map(|value| *value as usize).collect();
        let (steps, classes) = if dims.len() == 3 {
            (dims[1], dims[2])
        } else {
            return Err(OcrError::Inference(format!(
                "unexpected OCR output shape: {dims:?}"
            )));
        };
        if classes > self.characters.len() {
            return Err(OcrError::Inference(format!(
                "OCR output has {classes} classes but only {} labels",
                self.characters.len()
            )));
        }

        // CTC best-path decode: argmax per step, merge repeats, skip blank(0).
        let mut text = String::new();
        let mut confidences = Vec::new();
        let mut previous = usize::MAX;
        for step in 0..steps {
            let offset = step * classes;
            let mut best = 0usize;
            let mut best_value = f32::NEG_INFINITY;
            for class in 0..classes {
                let value = data[offset + class];
                if value > best_value {
                    best_value = value;
                    best = class;
                }
            }
            if best != 0 && best != previous {
                text.push_str(&self.characters[best]);
                confidences.push(best_value);
            }
            previous = best;
        }
        let confidence = if confidences.is_empty() {
            0.0
        } else {
            confidences.iter().sum::<f32>() / confidences.len() as f32
        };
        Ok((text, confidence))
    }
}

/// Bilinear resize of a single-channel plane.
fn resize_gray(src: &[u8], src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> Vec<u8> {
    let mut dst = vec![0u8; dst_w * dst_h];
    let x_scale = src_w as f32 / dst_w as f32;
    let y_scale = src_h as f32 / dst_h as f32;
    for y in 0..dst_h {
        let sy = ((y as f32 + 0.5) * y_scale - 0.5).max(0.0);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = sy - y0 as f32;
        for x in 0..dst_w {
            let sx = ((x as f32 + 0.5) * x_scale - 0.5).max(0.0);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = sx - x0 as f32;
            let top = src[y0 * src_w + x0] as f32 * (1.0 - wx) + src[y0 * src_w + x1] as f32 * wx;
            let bottom =
                src[y1 * src_w + x0] as f32 * (1.0 - wx) + src[y1 * src_w + x1] as f32 * wx;
            dst[y * dst_w + x] = (top * (1.0 - wy) + bottom * wy).round().clamp(0.0, 255.0) as u8;
        }
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_gray_keeps_size() {
        let src = vec![128u8; 10 * 20];
        assert_eq!(resize_gray(&src, 10, 20, 30, 48).len(), 30 * 48);
    }
}
