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
pub use detect::{parse_yunet, prepare_yunet_input, FaceDetection, YunetInput, YUNET_SIZE};
pub use embedding::{
    distance, is_match, normalize_output, prepare_input, EmbeddingLayout, EmbeddingSpec,
};
pub use library::{sync_from_dir, FaceLibrary, FaceMatch, SyncStats};
pub use pipeline::{recognize_faces, FaceConfig, FaceDetector, FaceEmbedder, RecognizedFace};

#[cfg(feature = "ort-dynamic")]
pub use embed::OnnxEmbedder;
#[cfg(feature = "ort-dynamic")]
pub use yunet::YuNetDetector;

use thiserror::Error;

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
