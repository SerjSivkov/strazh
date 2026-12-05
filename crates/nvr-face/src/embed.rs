//! Face embedding model via ONNX Runtime (`load-dynamic`).

use std::path::Path;

use ort::session::Session;
use ort::value::Tensor as OrtTensor;

use crate::embedding::{normalize_output, prepare_input, EmbeddingLayout, EmbeddingSpec};
use crate::pipeline::FaceEmbedder;
use crate::FaceError;

pub struct OnnxEmbedder {
    _environment: ort::environment::Environment,
    session: Session,
    input_name: String,
    output_name: String,
    spec: EmbeddingSpec,
}

impl OnnxEmbedder {
    pub fn new(
        model_path: impl AsRef<Path>,
        lib_path: impl AsRef<Path>,
        spec: EmbeddingSpec,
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
            .ok_or_else(|| FaceError::Model("embedding model has no inputs".into()))?;
        let output_name = session
            .outputs()
            .first()
            .map(|output| output.name().to_string())
            .ok_or_else(|| FaceError::Model("embedding model has no outputs".into()))?;

        Ok(Self {
            _environment: environment,
            session,
            input_name,
            output_name,
            spec,
        })
    }
}

impl FaceEmbedder for OnnxEmbedder {
    fn input_size(&self) -> u32 {
        self.spec.size
    }

    fn embed(&mut self, rgb: &[u8]) -> Result<Vec<f32>, FaceError> {
        let size = self.spec.size as usize;

        if rgb.len() < size * size * 3 {
            return Err(FaceError::InvalidImage);
        }

        let data = prepare_input(rgb, &self.spec);
        let shape = match self.spec.layout {
            EmbeddingLayout::Nhwc => [1usize, size, size, 3],
            EmbeddingLayout::Nchw => [1usize, 3, size, size],
        };

        let tensor = OrtTensor::from_array((shape, data))
            .map_err(|error| FaceError::Inference(error.to_string()))?;

        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => tensor])
            .map_err(|error| FaceError::Inference(error.to_string()))?;

        let output = outputs
            .get(self.output_name.as_str())
            .ok_or_else(|| FaceError::Inference("output tensor not found".into()))?;

        let (_shape, data) = output
            .try_extract_tensor::<f32>()
            .map_err(|error| FaceError::Inference(error.to_string()))?;

        Ok(normalize_output(data))
    }
}
