//! Detection → alignment → embedding pipeline.

use crate::align::align_face;
use crate::detect::FaceDetection;
use crate::FaceError;

#[derive(Debug, Clone)]
pub struct FaceConfig {
    /// Minimum YuNet score.
    pub detection_threshold: f32,
    /// Minimum face box area in pixels.
    pub min_area: u32,
    /// Matches below this distance are considered the same person.
    pub recognition_threshold: f32,
    /// Distance above which a face is "unknown" in the UI.
    pub unknown_score: f32,
    /// Minimum faces before applying a recognized sub-label.
    pub min_faces: usize,
    /// Reduce confidence for blurry crops.
    pub blur_confidence_filter: bool,
}

impl Default for FaceConfig {
    fn default() -> Self {
        Self {
            detection_threshold: 0.7,
            min_area: 750,
            recognition_threshold: 0.9,
            unknown_score: 0.8,
            min_faces: 1,
            blur_confidence_filter: true,
        }
    }
}

pub trait FaceDetector: Send {
    fn detect(
        &mut self,
        rgb: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Vec<FaceDetection>, FaceError>;
}

pub trait FaceEmbedder: Send {
    fn input_size(&self) -> u32;

    /// Embed an aligned `input_size × input_size` RGB crop.
    fn embed(&mut self, rgb: &[u8]) -> Result<Vec<f32>, FaceError>;
}

#[derive(Debug, Clone)]
pub struct RecognizedFace {
    pub detection: FaceDetection,
    pub embedding: Vec<f32>,
}

/// Detect faces, align each one and compute its embedding.
pub fn recognize_faces(
    detector: &mut dyn FaceDetector,
    embedder: &mut dyn FaceEmbedder,
    rgb: &[u8],
    width: u32,
    height: u32,
    config: &FaceConfig,
) -> Result<Vec<RecognizedFace>, FaceError> {
    let detections = detector.detect(rgb, width, height)?;
    let input_size = embedder.input_size();
    let mut faces = Vec::new();

    for detection in detections {
        if detection.rect.area() < config.min_area as u64 {
            continue;
        }

        let aligned = align_face(rgb, width, height, &detection.landmarks, input_size)?;
        // M20.9: reject blurry face crops using a Laplacian variance proxy
        // when `blur_confidence_filter` is enabled (Frigate-compatible).
        if config.blur_confidence_filter && laplacian_variance(&aligned, input_size as usize) < 12.0
        {
            continue;
        }
        let embedding = embedder.embed(&aligned)?;

        faces.push(RecognizedFace {
            detection,
            embedding,
        });
    }

    Ok(faces)
}

/// Variance of the discrete Laplacian on the luminance channel of an RGB crop.
fn laplacian_variance(rgb: &[u8], size: usize) -> f32 {
    if size < 3 || rgb.len() < size * size * 3 {
        return 100.0;
    }
    let lum = |x: usize, y: usize| -> f32 {
        let i = (y * size + x) * 3;
        rgb[i] as f32 * 0.299 + rgb[i + 1] as f32 * 0.587 + rgb[i + 2] as f32 * 0.114
    };
    let mut sum = 0.0f32;
    let mut sum_sq = 0.0f32;
    let mut count = 0usize;
    for y in 1..size - 1 {
        for x in 1..size - 1 {
            let v = 4.0 * lum(x, y) - lum(x - 1, y) - lum(x + 1, y) - lum(x, y - 1) - lum(x, y + 1);
            sum += v;
            sum_sq += v * v;
            count += 1;
        }
    }
    if count == 0 {
        return 100.0;
    }
    let mean = sum / count as f32;
    (sum_sq / count as f32 - mean * mean).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use strazh_core::Rect;

    struct FixedDetector(Vec<FaceDetection>);
    struct FixedEmbedder(Vec<f32>);

    impl FaceDetector for FixedDetector {
        fn detect(
            &mut self,
            _rgb: &[u8],
            _width: u32,
            _height: u32,
        ) -> Result<Vec<FaceDetection>, FaceError> {
            Ok(self.0.clone())
        }
    }

    impl FaceEmbedder for FixedEmbedder {
        fn input_size(&self) -> u32 {
            8
        }

        fn embed(&mut self, rgb: &[u8]) -> Result<Vec<f32>, FaceError> {
            assert_eq!(rgb.len(), 8 * 8 * 3);
            Ok(self.0.clone())
        }
    }

    fn detection(area_rect: Rect) -> FaceDetection {
        FaceDetection {
            rect: area_rect,
            score: 0.9,
            landmarks: crate::align::FACE_TEMPLATE,
        }
    }

    #[test]
    fn filters_small_faces_and_embeds_the_rest() {
        let mut rgb = vec![128u8; 64 * 64 * 3];
        // High-frequency texture so the aligned crop is not blurry.
        for y in 0..64 {
            for x in 0..64 {
                let i = (y * 64 + x) * 3;
                let v = if (x + y) % 2 == 0 { 40 } else { 220 };
                rgb[i] = v;
                rgb[i + 1] = v;
                rgb[i + 2] = v;
            }
        }
        let mut detector = FixedDetector(vec![
            detection(Rect::new(0, 0, 20, 20)),
            detection(Rect::new(10, 10, 40, 40)),
        ]);
        let mut embedder = FixedEmbedder(vec![0.5, 0.5]);
        let faces = recognize_faces(
            &mut detector,
            &mut embedder,
            &rgb,
            64,
            64,
            &FaceConfig::default(),
        )
        .unwrap();
        assert_eq!(faces.len(), 1);
        assert_eq!(faces[0].detection.rect, Rect::new(10, 10, 40, 40));
        assert_eq!(faces[0].embedding, vec![0.5, 0.5]);

        // Blurry uniform gray is rejected by the blur filter.
        let gray = vec![128u8; 64 * 64 * 3];
        let mut detector = FixedDetector(vec![detection(Rect::new(10, 10, 40, 40))]);
        let faces = recognize_faces(
            &mut detector,
            &mut embedder,
            &gray,
            64,
            64,
            &FaceConfig::default(),
        )
        .unwrap();
        assert_eq!(faces.len(), 0);

        // ...and accepted when the filter is disabled.
        let cfg = FaceConfig {
            blur_confidence_filter: false,
            ..Default::default()
        };
        let mut detector = FixedDetector(vec![detection(Rect::new(10, 10, 40, 40))]);
        let faces = recognize_faces(&mut detector, &mut embedder, &gray, 64, 64, &cfg).unwrap();
        assert_eq!(faces.len(), 1);
    }
}
