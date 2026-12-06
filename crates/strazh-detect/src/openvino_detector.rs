//! OpenVINO detector for the SSDLite 300×300 model shipped with Frigate.
//!
//! Optional (`--features openvino`). Uses the OpenVINO C API via
//! `openvino`/`openvino-sys` in `runtime-linking` mode: no link-time
//! dependency, the shared library is loaded at runtime.
//!
//! Model:
//! * input  `[1, 300, 300, 3]` uint8 NHWC (BGR, as Frigate configures it);
//! * output `[1, 1, 100, 7]` float32 rows
//!   `(image_id, class_id, score, xmin, ymin, xmax, ymax)`.
//!
//! See `architecture/adr-0010-openvino.md`.

use std::borrow::Cow;
use std::path::Path;

use openvino::{
    CompiledModel, Core, DeviceType, ElementType, InferRequest, Shape, Tensor as OvTensor,
};

use crate::detector::{Detection, Detector, DetectorError};
use crate::onnx::parse_ssd7;
use crate::tensor::{InputSpec, Tensor, TensorData};

pub struct OpenVinoDetector {
    _core: Core,
    _compiled: CompiledModel,
    request: InferRequest,
    spec: InputSpec,
    labels: Vec<String>,
    confidence: f32,
}

impl OpenVinoDetector {
    pub fn new(
        model_xml: impl AsRef<Path>,
        model_bin: impl AsRef<Path>,
        device: &str,
        spec: InputSpec,
        labels: Vec<String>,
        confidence: f32,
    ) -> Result<Self, DetectorError> {
        let xml = model_xml
            .as_ref()
            .to_str()
            .ok_or_else(|| DetectorError::Model("model XML path is not UTF-8".into()))?;
        let bin = model_bin
            .as_ref()
            .to_str()
            .ok_or_else(|| DetectorError::Model("model BIN path is not UTF-8".into()))?;

        let mut core = Core::new().map_err(|error| DetectorError::Model(error.to_string()))?;
        let model = core
            .read_model_from_file(xml, bin)
            .map_err(|error| DetectorError::Model(error.to_string()))?;
        let compiled = core
            .compile_model(&model, device_type(device))
            .map_err(|error| DetectorError::Model(error.to_string()))?;
        let request = compiled
            .create_infer_request()
            .map_err(|error| DetectorError::Model(error.to_string()))?;

        Ok(Self {
            _core: core,
            _compiled: compiled,
            request,
            spec,
            labels,
            confidence,
        })
    }

    pub fn label(&self, class_id: usize) -> String {
        self.labels
            .get(class_id)
            .cloned()
            .unwrap_or_else(|| format!("class_{class_id}"))
    }
}

fn device_type(device: &str) -> DeviceType<'static> {
    match device.to_ascii_uppercase().as_str() {
        "CPU" => DeviceType::CPU,
        "GPU" => DeviceType::GPU,
        "NPU" => DeviceType::NPU,
        other => DeviceType::Other(Cow::Owned(other.to_string())),
    }
}

impl Detector for OpenVinoDetector {
    fn input_spec(&self) -> InputSpec {
        self.spec
    }

    fn detect(&mut self, input: &Tensor) -> Result<Vec<Detection>, DetectorError> {
        let dimensions: Vec<i64> = input.shape.iter().map(|value| *value as i64).collect();
        let shape =
            Shape::new(&dimensions).map_err(|error| DetectorError::Inference(error.to_string()))?;

        match &input.data {
            TensorData::U8(data) => {
                let mut tensor = OvTensor::new(ElementType::U8, &shape)
                    .map_err(|error| DetectorError::Inference(error.to_string()))?;
                tensor
                    .get_data_mut::<u8>()
                    .map_err(|error| DetectorError::Inference(error.to_string()))?
                    .copy_from_slice(data);
                self.request
                    .set_input_tensor(&tensor)
                    .map_err(|error| DetectorError::Inference(error.to_string()))?;
            }
            TensorData::F32(data) => {
                let mut tensor = OvTensor::new(ElementType::F32, &shape)
                    .map_err(|error| DetectorError::Inference(error.to_string()))?;
                tensor
                    .get_data_mut::<f32>()
                    .map_err(|error| DetectorError::Inference(error.to_string()))?
                    .copy_from_slice(data);
                self.request
                    .set_input_tensor(&tensor)
                    .map_err(|error| DetectorError::Inference(error.to_string()))?;
            }
        }

        self.request
            .infer()
            .map_err(|error| DetectorError::Inference(error.to_string()))?;

        let output = self
            .request
            .get_output_tensor()
            .map_err(|error| DetectorError::Inference(error.to_string()))?;
        let data = output
            .get_data::<f32>()
            .map_err(|error| DetectorError::Inference(error.to_string()))?;
        let dims: Vec<usize> = output
            .get_shape()
            .map_err(|error| DetectorError::Inference(error.to_string()))?
            .get_dimensions()
            .iter()
            .map(|value| *value as usize)
            .collect();

        Ok(parse_ssd7(data, &dims, self.confidence))
    }
}
