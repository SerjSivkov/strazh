//! YuNet face detector via ONNX Runtime (`load-dynamic`).
//!
//! The model has 12 outputs (cls/obj/bbox/kps for strides 8/16/32), matching
//! OpenCV's `FaceDetectorYN` and Frigate's `facedet.onnx`.

use std::path::Path;

use ort::environment::Environment;
use ort::session::{Session, SessionOutputs};
use ort::value::Tensor as OrtTensor;

use crate::detect::{
    parse_yunet, prepare_yunet_input, FaceDetection, YunetHeads, YUNET_NMS_IOU, YUNET_SIZE,
};
use crate::pipeline::FaceDetector;
use crate::FaceError;

pub struct YuNetDetector {
    session: Session,
    input_name: String,
    threshold: f32,
    min_area: u32,
}

impl YuNetDetector {
    pub fn new(
        environment: &Environment,
        model_path: impl AsRef<Path>,
        threshold: f32,
        min_area: u32,
    ) -> Result<Self, FaceError> {
        let intra_threads = std::env::var("STRAZH_FACE_THREADS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1)
            .max(1);

        let session = Session::builder(environment)
            .map_err(|error| FaceError::Model(error.to_string()))?
            .with_intra_threads(intra_threads)
            .map_err(|error| FaceError::Model(error.to_string()))?
            .commit_from_file(model_path)
            .map_err(|error| FaceError::Model(error.to_string()))?;

        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .ok_or_else(|| FaceError::Model("face model has no inputs".into()))?;

        Ok(Self {
            session,
            input_name,
            threshold,
            min_area,
        })
    }
}

fn extract<'a>(outputs: &'a SessionOutputs<'_>, name: &str) -> Result<&'a [f32], FaceError> {
    let value = outputs
        .get(name)
        .ok_or_else(|| FaceError::Model(format!("face model is missing output {name}")))?;

    let (_shape, data) = value
        .try_extract_tensor::<f32>()
        .map_err(|error| FaceError::Inference(error.to_string()))?;

    Ok(data)
}

impl FaceDetector for YuNetDetector {
    fn detect(
        &mut self,
        rgb: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Vec<FaceDetection>, FaceError> {
        let input = prepare_yunet_input(rgb, width, height);
        let shape = [1usize, 3, YUNET_SIZE as usize, YUNET_SIZE as usize];

        let tensor = OrtTensor::from_array((shape, input.data))
            .map_err(|error| FaceError::Inference(error.to_string()))?;

        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => tensor])
            .map_err(|error| FaceError::Inference(error.to_string()))?;

        let heads = YunetHeads {
            cls: [
                extract(&outputs, "cls_8")?,
                extract(&outputs, "cls_16")?,
                extract(&outputs, "cls_32")?,
            ],
            obj: [
                extract(&outputs, "obj_8")?,
                extract(&outputs, "obj_16")?,
                extract(&outputs, "obj_32")?,
            ],
            bbox: [
                extract(&outputs, "bbox_8")?,
                extract(&outputs, "bbox_16")?,
                extract(&outputs, "bbox_32")?,
            ],
            kps: [
                extract(&outputs, "kps_8")?,
                extract(&outputs, "kps_16")?,
                extract(&outputs, "kps_32")?,
            ],
        };

        Ok(parse_yunet(
            &heads,
            input.scale,
            input.pad_x,
            input.pad_y,
            self.threshold,
            self.min_area,
            width,
            height,
            YUNET_NMS_IOU,
        ))
    }
}
