//! License plate recognition (M11.6, stage 2), Frigate-compatible pipeline.
//!
//! 1. YOLOv9 detector finds a plate box in a vehicle crop.
//! 2. PaddleOCR detection/recognition reads the characters.
//! 3. Known plates are mapped to a `sub_label`; unknown plates are stored in
//!    `recognized_license_plate`.
//!
//! The inference backend uses ONNX Runtime in `load-dynamic` mode (already
//! present in the production image). Without the `ort-dynamic` feature this
//! crate still exposes the pure-Rust preprocessing helpers and tests.

pub mod image;
#[cfg(feature = "ort-dynamic")]
pub mod ocr;
#[cfg(feature = "ort-dynamic")]
pub mod pipeline;
#[cfg(feature = "ort-dynamic")]
pub mod plate_detector;

pub use image::{letterbox_rgb, resize_rgb, PlateBox};
#[cfg(feature = "ort-dynamic")]
pub use ocr::{OcrError, OcrRecognizer};
#[cfg(feature = "ort-dynamic")]
pub use pipeline::{
    edit_distance, normalize_plate, LprError, LprRuntime, PlateCluster, Recognition,
};
#[cfg(feature = "ort-dynamic")]
pub use plate_detector::{PlateDetector, PlateDetectorError};

/// 256×256 input of the YOLOv9 license-plate detector.
pub const DET_SIZE: usize = 256;
