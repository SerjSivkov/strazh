//! Pluggable audio classifiers (M11.6 stage 2).
//!
//! The default `SoundClassifier` reports activity only. `HttpClassifier`
//! forwards a PCM chunk to an external sidecar (e.g. a YAMNet service) and
//! returns its labels. This keeps heavy audio models out of the NVR binary.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use strazh_core::AudioConfig;

use crate::{AudioDetection, Classifier};

#[derive(Debug, Serialize)]
struct ClassifyRequest {
    waveform: Vec<f32>,
    sample_rate: u32,
}

#[derive(Debug, Deserialize)]
struct SidecarDetection {
    label: String,
    score: f32,
}

/// Classifier that calls an HTTP sidecar with the normalized waveform.
pub struct HttpClassifier {
    url: String,
    timeout: Duration,
}

impl HttpClassifier {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            timeout: Duration::from_secs(5),
        }
    }

    fn post(&self, waveform: &[f32]) -> Result<Vec<AudioDetection>, String> {
        let body = ClassifyRequest {
            waveform: waveform.to_vec(),
            sample_rate: crate::SAMPLE_RATE,
        };

        let response = ureq::post(&self.url)
            .timeout(self.timeout)
            .set("Content-Type", "application/json")
            .send_string(&serde_json::to_string(&body).map_err(|e| e.to_string())?)
            .map_err(|error| format!("sidecar request: {error}"))?;
        let value: Value = response
            .into_string()
            .and_then(|text| serde_json::from_str(&text).map_err(Into::into))
            .map_err(|error| format!("sidecar response: {error}"))?;

        let list = value
            .as_array()
            .ok_or_else(|| "sidecar must return a JSON array".to_string())?;
        list.iter()
            .map(|item| {
                let detection: SidecarDetection = serde_json::from_value(item.clone())
                    .map_err(|error| format!("sidecar detection: {error}"))?;
                Ok(AudioDetection {
                    label: detection.label,
                    score: detection.score,
                })
            })
            .collect()
    }
}

impl Classifier for HttpClassifier {
    fn classify(&mut self, waveform: &[f32], _config: &AudioConfig) -> Vec<AudioDetection> {
        match self.post(waveform) {
            Ok(detections) => detections,
            Err(error) => {
                tracing::warn!(error = %error, "audio classifier sidecar failed");
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sidecar_response() {
        let json = r#"[{"label":"bark","score":0.93},{"label":"speech","score":0.4}]"#;
        let value: Value = serde_json::from_str(json).unwrap();
        let detections: Vec<AudioDetection> = value
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                let d: SidecarDetection = serde_json::from_value(item.clone()).unwrap();
                AudioDetection {
                    label: d.label,
                    score: d.score,
                }
            })
            .collect();
        assert_eq!(detections.len(), 2);
        assert_eq!(detections[0].label, "bark");
        assert!((detections[0].score - 0.93).abs() < 1e-6);
    }
}
