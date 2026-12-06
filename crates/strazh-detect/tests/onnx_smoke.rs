//! Smoke test for the ONNX backend.
//!
//! Requires `models/yolov8n.onnx` (see `scripts/download-model.sh`). The model
//! is gitignored; without it the test is a no-op so CI stays green.

use std::path::Path;

use strazh_detect::{
    DType, Detector, InputSpec, Layout, ModelPixelFormat, OnnxDetector, OutputFormat, Tensor,
    TensorData,
};

fn coco_labels() -> Vec<String> {
    let mut labels = vec!["person".to_string()];
    for index in 1..80 {
        labels.push(format!("class_{index}"));
    }
    labels
}

#[test]
fn yolov8n_smoke() {
    let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/yolov8n.onnx");
    if !model.exists() {
        eprintln!("skipping ONNX smoke test: {} not found", model.display());
        return;
    }

    let spec = InputSpec {
        width: 640,
        height: 640,
        layout: Layout::Nchw,
        pixel_format: ModelPixelFormat::Rgb,
        dtype: DType::F32Normalized,
    };

    let mut detector = OnnxDetector::new(
        &model,
        spec,
        coco_labels(),
        0.25,
        OutputFormat::Yolo { class_count: 80 },
    )
    .expect("load yolov8n");

    // Uniform gray image; we only care that inference runs and the output is
    // parsed without panicking.
    let tensor = Tensor {
        shape: [1, 3, 640, 640],
        layout: Layout::Nchw,
        data: TensorData::F32(vec![0.5; 3 * 640 * 640]),
    };

    let detections = detector.detect(&tensor).expect("inference");
    eprintln!("yolov8n detections on gray image: {}", detections.len());

    for detection in &detections {
        assert!((0.0..=1.0).contains(&detection.score));
        assert!(detection.xmax >= detection.xmin);
        assert!(detection.ymax >= detection.ymin);
    }
}
