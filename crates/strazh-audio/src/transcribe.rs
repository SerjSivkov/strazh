//! Audio transcription sidecar client (M13.4).
//!
//! Sends accumulated PCM from a finished audio event to an optional HTTP
//! sidecar (Whisper / sherpa-onnx / faster-whisper) and returns the recognised
//! text. The CLI stores it in `events.data.transcript` and, when semantic
//! search is enabled, embeds it so conversations can be found by text query.

use std::io::Read;
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};
use strazh_core::TranscriptionConfig;

/// P1.6: cap transcription sidecar responses (same as GenAI/semantic, 1 MiB).
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;

/// Accumulates s16 PCM samples for the lifetime of one audio event.
#[derive(Debug, Default)]
pub struct TranscriptBuffer {
    pcm: Vec<u8>,
}

impl TranscriptBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a raw s16 little-endian PCM chunk (from [`AudioCapture`]).
    pub fn push(&mut self, chunk: &[u8]) {
        self.pcm.extend_from_slice(chunk);
    }

    pub fn is_empty(&self) -> bool {
        self.pcm.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.pcm.len()
    }

    pub fn clear(&mut self) {
        self.pcm.clear();
    }

    /// Transcribe all buffered PCM via the sidecar. Returns `None` when
    /// disabled, empty or on any error — transcription never blocks events.
    pub fn transcribe(
        &self,
        config: &TranscriptionConfig,
        camera: &str,
        label: &str,
        event_id: &str,
    ) -> Option<String> {
        if !config.enabled || config.url.trim().is_empty() || self.pcm.is_empty() {
            return None;
        }
        if !config.labels.is_empty() && !config.labels.iter().any(|l| l == label) {
            return None;
        }

        let body = json!({
            "audio_base64": base64::engine::general_purpose::STANDARD.encode(&self.pcm),
            "sample_rate": crate::SAMPLE_RATE,
            "language": config.language,
            "camera": camera,
            "label": label,
            "event_id": event_id,
        });
        let response = ureq::post(&config.url)
            .timeout(Duration::from_secs(config.timeout_secs.max(1)))
            .set("Content-Type", "application/json")
            .send_string(&body.to_string());

        let value: Value = match response {
            Ok(response) => {
                let mut bytes = Vec::new();
                let mut reader = response.into_reader().take(MAX_RESPONSE_BYTES + 1);
                if reader.read_to_end(&mut bytes).is_err()
                    || bytes.len() as u64 > MAX_RESPONSE_BYTES
                {
                    tracing::warn!("transcription response too large or unreadable");
                    return None;
                }
                match serde_json::from_slice(&bytes) {
                    Ok(value) => value,
                    Err(error) => {
                        tracing::warn!(error = %error, "transcription invalid JSON");
                        return None;
                    }
                }
            }
            Err(error) => {
                tracing::warn!(error = %error, "transcription request failed");
                return None;
            }
        };

        value
            .get("text")
            .or_else(|| value.get("transcript"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_config_returns_none() {
        let mut buffer = TranscriptBuffer::new();
        buffer.push(&[1, 2, 3, 4]);
        assert!(buffer
            .transcribe(&TranscriptionConfig::default(), "cam", "speech", "e1")
            .is_none());
    }

    #[test]
    fn empty_buffer_returns_none() {
        let config = TranscriptionConfig {
            enabled: true,
            url: "http://127.0.0.1:1/transcribe".into(),
            ..TranscriptionConfig::default()
        };
        assert!(TranscriptBuffer::new()
            .transcribe(&config, "cam", "speech", "e1")
            .is_none());
    }

    #[test]
    fn label_filter_applies_before_network() {
        let config = TranscriptionConfig {
            enabled: true,
            url: "http://127.0.0.1:1/transcribe".into(),
            labels: vec!["speech".into()],
            ..TranscriptionConfig::default()
        };
        let mut buffer = TranscriptBuffer::new();
        buffer.push(&[1, 2, 3, 4]);
        // bark is filtered out — no network call is attempted.
        assert!(buffer.transcribe(&config, "cam", "bark", "e1").is_none());
    }

    #[test]
    fn buffer_tracks_bytes_and_clear() {
        let mut buffer = TranscriptBuffer::new();
        assert!(buffer.is_empty());
        buffer.push(&[0; 16]);
        buffer.push(&[0; 8]);
        assert_eq!(buffer.bytes(), 24);
        buffer.clear();
        assert!(buffer.is_empty());
    }
}
