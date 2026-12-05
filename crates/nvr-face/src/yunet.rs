//! YuNet face detector via ONNX Runtime (`load-dynamic`).

use std::path::Path;

use ort::session::Session;
use ort::value::Tensor as OrtTensor;

use crate::detect::{parse_yunet, prepare_yunet_input, FaceDetection, YUNET_SIZE};
use crate::pipeline::FaceDetector;
use crate::FaceError;

pub struct YuNetDetector {
    _environment: ort::environment::Environment,
    session: Session,
    input_name: String,
    output_name: String,
    threshold: f32,
    min_area: u32,
}

impl YuNetDetector {
    pub fn new(
        model_path: impl AsRef<Path>,
        lib_path: impl AsRef<Path>,
        threshold: f32,
        min_area: u32,
    ) -> Result<Self, FaceError> {
        let environment = ort::init_from(lib_path.as_ref())
            .map_err(|error| FaceError::Model(error.to_string()))?
            .with_name("nvr-face")
            .build()
            .map_err(|error| FaceError::Model(error.to_string()))?;

        let session = Session::builder(&environment)
            .map_err(|error| FaceError::Model(error.to_string()))?
            .with_intra_threads(1)
            .map_err(|error| FaceError::Model(error.to_string()))?
            .commit_from_file(model_path)
            .map_err(|error| FaceError::Model(error.to_string()))?;

        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .ok_or_else(|| FaceError::Model("face model has no inputs".into()))?;
        let output_name = session
            .outputs()
            .first()
            .map(|output| output.name().to_string())
            .ok_or_else(|| FaceError::Model("face model has no outputs".into()))?;

        Ok(Self {
            _environment: environment,
            session,
            input_name,
            output_name,
            threshold,
            min_area,
        })
    }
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

        let output = outputs
            .get(self.output_name.as_str())
            .ok_or_else(|| FaceError::Inference("output tensor not found".into()))?;

        let (shape, data) = output
            .try_extract_tensor::<f32>()
            .map_err(|error| FaceError::Inference(error.to_string()))?;

        let elements: usize = shape.iter().map(|value| *value as usize).product();
        let rows = elements / 15;

        Ok(parse_yunet(
            data,
            rows,
            input.scale,
            input.pad_x,
            input.pad_y,
            self.threshold,
            self.min_area,
            width,
            height,
        ))
    }
}
