//! Detection pipeline: region selection, tensor preparation, detectors and NMS.
//!
//! M4.1 implements the region math ported from Frigate's
//! `frigate/util/object.py` / `frigate/util/image.py`:
//!
//! * [`calculate_region`] — square region around a box, at least `min_region`,
//!   clamped to the frame;
//! * [`get_cluster_candidates`] / [`get_cluster_region`] — merge nearby boxes
//!   so the detector sees one region instead of many;
//! * [`get_startup_regions`] — the most popular learned grid cells.

pub mod detector;
pub mod nms;
pub mod onnx;
#[cfg(feature = "openvino")]
pub mod openvino_detector;
#[cfg(feature = "ort-dynamic")]
pub mod ort_detector;
pub mod region;
#[cfg(unix)]
pub mod sidecar;
pub mod tensor;

pub use detector::{detection_to_rect, Detection, Detector, DetectorError, MockDetector};
pub use nms::{
    intersection_over_union, is_object_filtered, reduce_detections, NmsConfig, ObjectFilter,
    ObjectFilters, ScoredDetection,
};
pub use onnx::{parse_ssd6, parse_ssd7, parse_yolo, OnnxDetector, OutputFormat};
#[cfg(feature = "openvino")]
pub use openvino_detector::OpenVinoDetector;
#[cfg(feature = "ort-dynamic")]
pub use ort_detector::OrtDetector;
pub use region::{
    calculate_region, get_cluster_candidates, get_cluster_region, get_cluster_region_with_grid,
    get_min_region_size, get_startup_regions, RegionCell, RegionGrid, GRID_SIZE,
};
#[cfg(unix)]
pub use sidecar::SidecarDetector;
pub use tensor::{
    crop_yuv_to_rgb, prepare_tensor, DType, InputSpec, Layout, ModelPixelFormat, Tensor,
    TensorData, TensorError,
};

/// L2 distance between two embeddings, used by person identity matching.
pub fn person_distance(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(left, right)| (left - right) * (left - right))
        .sum::<f32>()
        .sqrt()
}
