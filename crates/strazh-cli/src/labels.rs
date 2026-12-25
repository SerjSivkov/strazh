//! COCO label maps for ONNX / OpenVINO detectors (M23.8).

pub(crate) fn coco_labels() -> Vec<String> {
    // YOLOv8n is COCO-trained: class 0 is person. Other classes are kept as
    // placeholders; the camera's `objects.track` filter drops them.
    let mut labels = vec!["person".to_string()];
    for index in 1..80 {
        labels.push(format!("class_{index}"));
    }
    labels
}

#[cfg(feature = "openvino")]
#[cfg(feature = "openvino")]
pub(crate) fn coco91_labels() -> Vec<String> {
    // OpenVINO SSDLite uses the 91-class COCO labelmap: 0 = background,
    // 1 = person. Other classes are placeholders.
    let mut labels = vec!["background".to_string(), "person".to_string()];
    for index in 2..91 {
        labels.push(format!("class_{index}"));
    }
    labels
}
