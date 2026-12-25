//! Face detection, alignment and embeddings.
//!
//! The pipeline mirrors Frigate 0.19: a YuNet detector returns a face box and
//! five landmarks, the face is warped onto the ArcFace 5-point template, and
//! an embedding model (FaceNet 160×160 or ArcFace 112×112) produces a vector.
//! Matching compares L2-normalized embeddings by Euclidean distance.
//!
//! Model runners use ONNX Runtime in `load-dynamic` mode (`ort-dynamic`
//! feature), same as the object detector backend. The math (alignment,
//! preprocessing, parsing, distance) is model-independent and unit-tested.

pub mod align;
pub mod detect;
pub mod embedding;
pub mod library;
pub mod pipeline;

#[cfg(feature = "ort-dynamic")]
pub mod embed;
#[cfg(feature = "ort-dynamic")]
pub mod yunet;

pub use align::{align_face, warp_rgb, Similarity, FACE_TEMPLATE, TEMPLATE_SIZE};
pub use detect::{
    parse_yunet, prepare_yunet_input, FaceDetection, YunetHeads, YunetInput, YUNET_NMS_IOU,
    YUNET_SIZE,
};
pub use embedding::{
    distance, is_match, normalize_output, prepare_input, EmbeddingLayout, EmbeddingSpec,
};
pub use library::{sync_from_dir, FaceLibrary, FaceMatch, SyncStats};
pub use pipeline::{recognize_faces, FaceConfig, FaceDetector, FaceEmbedder, RecognizedFace};

#[cfg(feature = "ort-dynamic")]
pub use embed::OnnxEmbedder;
#[cfg(feature = "ort-dynamic")]
pub use yunet::YuNetDetector;

use std::path::Path;

use thiserror::Error;

/// Create the single ONNX Runtime environment for this process.
///
/// `ort` allows one environment per process; create it once and pass it to
/// every detector/embedder constructor.
/// Paths to the ONNX face models used for training and reprocessing.
#[cfg(feature = "ort-dynamic")]
#[derive(Debug, Clone)]
pub struct FaceModels {
    pub model: std::path::PathBuf,
    pub embedding: std::path::PathBuf,
    pub lib: std::path::PathBuf,
    pub arcface: bool,
}

#[cfg(feature = "ort-dynamic")]
pub fn init_environment(lib: impl AsRef<Path>) -> Result<ort::environment::Environment, FaceError> {
    ort::init_from(lib.as_ref())
        .map_err(|error| FaceError::Model(error.to_string()))?
        .with_name("strazh-face")
        .build()
        .map_err(|error| FaceError::Model(error.to_string()))
}

/// Decode an image file into tightly packed RGB24.
pub fn load_rgb(path: impl AsRef<Path>) -> Result<(Vec<u8>, u32, u32), FaceError> {
    let image = image::ImageReader::open(path)
        .map_err(|error| FaceError::Image(error.to_string()))?
        .decode()
        .map_err(|error| FaceError::Image(error.to_string()))?;
    let rgb = image.to_rgb8();
    let (width, height) = rgb.dimensions();
    Ok((rgb.into_raw(), width, height))
}

/// Write a tightly packed RGB24 image; format follows the file extension.
pub fn save_rgb(
    path: impl AsRef<Path>,
    rgb: &[u8],
    width: u32,
    height: u32,
) -> Result<(), FaceError> {
    let image =
        image::RgbImage::from_raw(width, height, rgb.to_vec()).ok_or(FaceError::InvalidImage)?;
    image
        .save(path)
        .map_err(|error| FaceError::Image(error.to_string()))
}

#[derive(Debug, Error)]
pub enum FaceError {
    #[error("model error: {0}")]
    Model(String),
    #[error("inference error: {0}")]
    Inference(String),
    #[error("database error: {0}")]
    Db(String),
    #[error("image error: {0}")]
    Image(String),
    #[error("invalid image")]
    InvalidImage,
    #[error("face alignment failed")]
    Alignment,
}
