//! ONNX Runtime detector via `ort` in `load-dynamic` mode.
//!
//! This backend is optional (`--features ort-dynamic`) and loads the shared
//! ONNX Runtime at runtime, so it never links the prebuilt static library that
//! fails on Debian 12. The Frigate container already ships
//! `sherpa_onnx/lib/libonnxruntime.so` (1.24.4), which matches the `api-24`
//! feature.
//!
//! See `architecture/adr-0009-ort-load-dynamic.md`.

use std::path::Path;

use ort::session::Session;
use ort::value::Tensor as OrtTensor;

use crate::detector::{Detection, Detector, DetectorError};
use crate::onnx::{parse_ssd6, parse_yolo, OutputFormat};
use crate::tensor::{InputSpec, Tensor, TensorData};

pub struct OrtDetector {
    _environment: ort::environment::Environment,
    session: Session,
    input_name: String,
    output_name: String,
    spec: InputSpec,
    labels: Vec<String>,
    confidence: f32,
    format: OutputFormat,
}

impl OrtDetector {
    /// Load a model. `lib_path` points to the shared ONNX Runtime
    /// (`.so`/`.dylib`/`.dll`); it is required in `load-dynamic` builds.
    pub fn new(
        model_path: impl AsRef<Path>,
        lib_path: impl AsRef<Path>,
        spec: InputSpec,
        labels: Vec<String>,
        confidence: f32,
        format: OutputFormat,
    ) -> Result<Self, DetectorError> {
        let environment = ort::init_from(lib_path.as_ref())
            .map_err(|error| DetectorError::Model(error.to_string()))?
            .with_name("nvr-core")
            .build()
            .map_err(|error| DetectorError::Model(error.to_string()))?;

        let session = Session::builder(&environment)
            .map_err(|error| DetectorError::Model(error.to_string()))?
            .with_intra_threads(2)
            .map_err(|error| DetectorError::Model(error.to_string()))?
            .commit_from_file(model_path)
            .map_err(|error| DetectorError::Model(error.to_string()))?;

        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .ok_or_else(|| DetectorError::Model("model has no inputs".into()))?;
        let output_name = session
            .outputs()
            .first()
            .map(|output| output.name().to_string())
            .ok_or_else(|| DetectorError::Model("model has no outputs".into()))?;

        Ok(Self {
            _environment: environment,
            session,
            input_name,
            output_name,
            spec,
            labels,
            confidence,
            format,
        })
    }

    pub fn label(&self, class_id: usize) -> String {
        self.labels
            .get(class_id)
            .cloned()
            .unwrap_or_else(|| format!("class_{class_id}"))
    }
}

impl Detector for OrtDetector {
    fn input_spec(&self) -> InputSpec {
        self.spec
    }

    fn detect(&mut self, input: &Tensor) -> Result<Vec<Detection>, DetectorError> {
        let expected = [1, self.spec.height as usize, self.spec.width as usize, 3];
        let transposed = [1, 3, self.spec.height as usize, self.spec.width as usize];

        if input.shape != expected && input.shape != transposed {
            return Err(DetectorError::Shape {
                expected,
                actual: input.shape,
            });
        }

        let outputs = match &input.data {
            TensorData::F32(data) => {
                let tensor = OrtTensor::from_array((input.shape, data.clone()))
                    .map_err(|error| DetectorError::Inference(error.to_string()))?;
                self.session
                    .run(ort::inputs![self.input_name.as_str() => tensor])
                    .map_err(|error| DetectorError::Inference(error.to_string()))?
            }
            TensorData::U8(data) => {
                let tensor = OrtTensor::from_array((input.shape, data.clone()))
                    .map_err(|error| DetectorError::Inference(error.to_string()))?;
                self.session
                    .run(ort::inputs![self.input_name.as_str() => tensor])
                    .map_err(|error| DetectorError::Inference(error.to_string()))?
            }
        };

        let output = outputs
            .get(self.output_name.as_str())
            .ok_or_else(|| DetectorError::Inference("output tensor not found".into()))?;

        let (shape, data) = output
            .try_extract_tensor::<f32>()
            .map_err(|error| DetectorError::Inference(error.to_string()))?;

        let dims: Vec<usize> = shape.iter().map(|value| *value as usize).collect();

        match self.format {
            OutputFormat::Yolo { class_count } => Ok(parse_yolo(
                data,
                &dims,
                self.spec.width,
                self.spec.height,
                class_count,
                self.confidence,
            )),
            OutputFormat::Ssd6 => Ok(parse_ssd6(
                data,
                &dims,
                self.spec.width,
                self.spec.height,
                self.confidence,
            )),
        }
    }
}
