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

/// Built-in lightweight audio classifier (M20.13). Uses Goertzel energy in
/// low/mid/high bands to distinguish `bark`, `speech` and `yell` without an
/// external model or sidecar. Activated with `audio.classifier_url: builtin`.
#[derive(Debug, Default)]
pub struct BandClassifier;

fn goertzel_energy(samples: &[f32], sample_rate: u32, freq: f32) -> f32 {
    let omega = 2.0 * std::f32::consts::PI * freq / sample_rate as f32;
    let coeff = 2.0 * omega.cos();
    let mut s0 = 0.0f32;
    let mut s1 = 0.0f32;
    let mut s2 = 0.0f32;
    for &x in samples {
        s0 = x + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0) / samples.len().max(1) as f32
}

impl Classifier for BandClassifier {
    fn classify(&mut self, waveform: &[f32], _config: &AudioConfig) -> Vec<AudioDetection> {
        if waveform.len() < 256 {
            return Vec::new();
        }
        let sr = crate::SAMPLE_RATE;
        let low = goertzel_energy(waveform, sr, 250.0);
        let mid = goertzel_energy(waveform, sr, 1000.0);
        let high = goertzel_energy(waveform, sr, 3000.0);
        let total = (low + mid + high).max(1e-6);
        let loud = waveform.iter().map(|x| x.abs()).sum::<f32>() / waveform.len() as f32;
        let mut out = Vec::new();
        if low / total > 0.5 && mid / total > 0.15 {
            out.push(AudioDetection {
                label: "bark".into(),
                score: (low / total).min(1.0),
            });
        } else if mid / total > 0.45 && high / total > 0.1 && loud > 0.02 {
            out.push(AudioDetection {
                label: "yell".into(),
                score: (mid / total).min(1.0),
            });
        } else if mid / total > 0.25 {
            out.push(AudioDetection {
                label: "speech".into(),
                score: (mid / total).min(1.0),
            });
        }
        out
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
