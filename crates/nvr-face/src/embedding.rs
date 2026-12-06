//! Embedding preprocessing and matching.
//!
//! FaceNet expects 160×160 NHWC RGB normalized as `x / 127.5 - 1`; ArcFace
//! expects 112×112 NCHW RGB normalized as `x / 127.5 - 1`. Both produce a
//! vector that is L2-normalized before comparison.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddingLayout {
    /// `[1, height, width, 3]` (FaceNet).
    Nhwc,
    /// `[1, 3, height, width]` (ArcFace).
    Nchw,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmbeddingSpec {
    pub size: u32,
    pub layout: EmbeddingLayout,
    pub mean: f32,
    pub std: f32,
}

impl EmbeddingSpec {
    /// FaceNet small: 160×160, NHWC, `x/127.5 - 1`.
    pub const fn facenet() -> Self {
        Self {
            size: 160,
            layout: EmbeddingLayout::Nhwc,
            mean: 127.5,
            std: 127.5,
        }
    }

    /// ArcFace: 112×112, NCHW, `x/127.5 - 1` (same as Frigate).
    pub const fn arcface() -> Self {
        Self {
            size: 112,
            layout: EmbeddingLayout::Nchw,
            mean: 127.5,
            std: 127.5,
        }
    }
}

/// Convert a square RGB24 crop into the model input tensor.
pub fn prepare_input(rgb: &[u8], spec: &EmbeddingSpec) -> Vec<f32> {
    let size = spec.size as usize;
    let pixels = size * size;
    let mut data = vec![0.0f32; pixels * 3];

    if rgb.len() < pixels * 3 {
        return data;
    }

    match spec.layout {
        EmbeddingLayout::Nhwc => {
            for index in 0..pixels {
                for channel in 0..3 {
                    data[index * 3 + channel] =
                        (rgb[index * 3 + channel] as f32 - spec.mean) / spec.std;
                }
            }
        }
        EmbeddingLayout::Nchw => {
            for index in 0..pixels {
                for channel in 0..3 {
                    data[channel * pixels + index] =
                        (rgb[index * 3 + channel] as f32 - spec.mean) / spec.std;
                }
            }
        }
    }

    data
}

/// Copy the model output and L2-normalize it.
pub fn normalize_output(data: &[f32]) -> Vec<f32> {
    let mut embedding = data.to_vec();
    let norm = embedding
        .iter()
        .map(|value| value * value)
        .sum::<f32>()
        .sqrt();

    if norm > 1e-6 {
        for value in &mut embedding {
            *value /= norm;
        }
    }

    embedding
}

/// Euclidean distance between two embeddings (Frigate's `face_distance`).
pub fn distance(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(left, right)| (left - right) * (left - right))
        .sum::<f32>()
        .sqrt()
}

/// A pair is a match when the distance is at or below the threshold.
pub fn is_match(distance: f32, threshold: f32) -> bool {
    distance <= threshold
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facenet_normalizes_white_and_black() {
        let spec = EmbeddingSpec {
            size: 1,
            layout: EmbeddingLayout::Nhwc,
            mean: 127.5,
            std: 127.5,
        };
        let white = vec![255u8; 3];
        let black = vec![0u8; 3];

        assert_eq!(prepare_input(&white, &spec), vec![1.0, 1.0, 1.0]);
        assert_eq!(prepare_input(&black, &spec), vec![-1.0, -1.0, -1.0]);
    }

    #[test]
    fn arcface_uses_nchw_planes() {
        let spec = EmbeddingSpec {
            size: 2,
            layout: EmbeddingLayout::Nchw,
            mean: 127.5,
            std: 127.5,
        };
        // 2×2 pixels: red, green, blue, white.
        let rgb = [255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let data = prepare_input(&rgb, &spec);
        let high = (255.0f32 - 127.5) / 127.5;
        let low = (0.0f32 - 127.5) / 127.5;

        // NCHW: red plane, green plane, blue plane.
        assert_eq!(&data[0..4], &[high, low, low, high]);
        assert_eq!(&data[4..8], &[low, high, low, high]);
        assert_eq!(&data[8..12], &[low, low, high, high]);
    }

    #[test]
    fn output_is_unit_length() {
        let embedding = normalize_output(&[3.0, 4.0]);
        assert!((embedding[0] - 0.6).abs() < 1e-6);
        assert!((embedding[1] - 0.8).abs() < 1e-6);
        assert!((distance(&embedding, &embedding)).abs() < 1e-6);
    }

    #[test]
    fn distance_and_match() {
        let a = normalize_output(&[1.0, 0.0]);
        let b = normalize_output(&[0.0, 1.0]);

        assert!((distance(&a, &b) - 2.0f32.sqrt()).abs() < 1e-6);
        assert!(is_match(0.3, 0.5));
        assert!(!is_match(0.9, 0.5));
    }
}
