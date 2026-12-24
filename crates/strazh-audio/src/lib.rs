//! Audio chunk analysis for M11.6.
//!
//! Mirrors Frigate's audio preprocessor: 16 kHz mono signed 16-bit PCM in
//! 0.975 s chunks (15600 samples). We compute RMS and dBFS, gate on
//! `min_volume`, and emit labels. Without a classification model the only
//! label is `sound`; a model backend can be plugged in later via
//! [`Classifier`].

pub mod capture;
pub mod classifier;
pub mod events;
pub mod transcribe;

pub use capture::{AudioCapture, AudioCaptureConfig};
pub use classifier::{BandClassifier, HttpClassifier};
pub use events::{AudioEventChange, AudioEventTracker};
pub use transcribe::TranscriptBuffer;

use std::sync::atomic::{AtomicBool, Ordering};

use strazh_core::AudioConfig;

/// A completed/in-progress audio event, ready to be turned into a Strazh
/// `Event` by the CLI. `end_time` is `None` while the label is still heard.
#[derive(Debug, Clone)]
pub struct AudioEventData {
    pub event_id: String,
    pub camera: String,
    pub label: String,
    pub start_time: f64,
    pub end_time: Option<f64>,
    pub top_score: f32,
    pub rms: f32,
    pub dbfs: f32,
    /// Raw s16 PCM accumulated since the event started (for transcription).
    /// Empty on `Started`/`Updated`, filled on `Ended`.
    pub pcm: Vec<u8>,
}

/// Callback invoked for every audio event change. The CLI uses this to
/// persist to SQLite, publish to MQTT/WS and feed the event manager.
pub type AudioEventSink = dyn Fn(AudioEventData) + Send + Sync;

/// Read PCM chunks from `capture`, analyze them, and drive an event tracker.
/// Blocks until the capture ends or `stop` is set.
pub fn run_audio_loop(
    capture: &mut AudioCapture,
    config: &AudioConfig,
    camera: &str,
    stop: &AtomicBool,
    sink: &AudioEventSink,
    classifier: &mut dyn Classifier,
) -> anyhow::Result<()> {
    let mut tracker = AudioEventTracker::new(config.max_not_heard);
    // Per-label state used to fill stable ids/scores and end times.
    let mut states: std::collections::HashMap<String, (f64, f32)> =
        std::collections::HashMap::new();
    // PCM accumulated per active label, for transcription on event end.
    let mut pcm_buffers: std::collections::HashMap<String, Vec<u8>> =
        std::collections::HashMap::new();

    while !stop.load(Ordering::Relaxed) {
        let Some(chunk) = capture.next_chunk()? else {
            break;
        };
        let time = now_secs();
        let (levels, detections) = analyze_chunk(&chunk, config, classifier);
        // Append raw PCM to every label that is currently active, so the
        // buffer contains the whole utterance when the event ends.
        for label in tracker.active_labels() {
            pcm_buffers
                .entry(label.to_string())
                .or_default()
                .extend_from_slice(&chunk);
        }

        for detection in &detections {
            states
                .entry(detection.label.clone())
                .and_modify(|(_, score)| *score = score.max(detection.score))
                .or_insert((time, detection.score));
        }

        for change in tracker.update(time, &detections) {
            let label = change.label().to_string();
            let pcm = if change.is_end() {
                pcm_buffers.remove(&label).unwrap_or_default()
            } else {
                Vec::new()
            };
            emit_change(
                &change,
                time,
                levels.rms,
                levels.dbfs,
                camera,
                &mut states,
                pcm,
                sink,
            );
        }
    }

    // On EOF/shutdown, close any labels still active so no event is orphaned.
    let time = now_secs();
    for change in tracker.flush(time) {
        let label = change.label().to_string();
        let pcm = pcm_buffers.remove(&label).unwrap_or_default();
        emit_change(&change, time, 0.0, 0.0, camera, &mut states, pcm, sink);
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_change(
    change: &AudioEventChange,
    time: f64,
    rms: f32,
    dbfs: f32,
    camera: &str,
    states: &mut std::collections::HashMap<String, (f64, f32)>,
    pcm: Vec<u8>,
    sink: &AudioEventSink,
) {
    let label = change.label().to_string();
    let (start_time, top_score, end_time) = match change {
        AudioEventChange::Started { .. } => {
            let (start, score) = states.get(&label).copied().unwrap_or((time, 0.0));
            (start, score, None)
        }
        AudioEventChange::Updated { score, .. } => {
            let start = states.get(&label).map(|(start, _)| *start).unwrap_or(time);
            (start, *score, None)
        }
        AudioEventChange::Ended { .. } => {
            let (start, score) = states.remove(&label).unwrap_or((time, 0.0));
            (start, score, Some(time))
        }
    };

    sink(AudioEventData {
        event_id: format!("{:.6}-{}", start_time, label),
        camera: camera.to_string(),
        label,
        start_time,
        end_time,
        top_score,
        rms,
        dbfs,
        pcm,
    });
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

/// 0.975 s at 16 kHz — the chunk size Frigate feeds to its audio model.
pub const SAMPLE_RATE: u32 = 16_000;
pub const CHUNK_SECONDS: f64 = 0.975;
pub const CHUNK_SAMPLES: usize = 15_600;
pub const CHUNK_BYTES: usize = CHUNK_SAMPLES * 2;
/// Full-scale value for s16 PCM.
pub const MAX_BIT_RANGE: f32 = 32_768.0;

#[derive(Debug, Clone, PartialEq)]
pub struct AudioLevels {
    pub rms: f32,
    pub dbfs: f32,
}

/// One detected audio label with its confidence.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioDetection {
    pub label: String,
    pub score: f32,
}

/// Pluggable classifier. The RMS-only default classifies any chunk above
/// `min_volume` as `sound` with score 1.0.
pub trait Classifier: Send {
    fn classify(&mut self, waveform: &[f32], config: &AudioConfig) -> Vec<AudioDetection>;
}

/// Default classifier: no model, report activity only.
#[derive(Debug, Default)]
pub struct SoundClassifier;

impl Classifier for SoundClassifier {
    fn classify(&mut self, _waveform: &[f32], _config: &AudioConfig) -> Vec<AudioDetection> {
        vec![AudioDetection {
            label: "sound".into(),
            score: 1.0,
        }]
    }
}

/// Analyze one PCM chunk: decode s16 → f32, compute levels, gate on volume,
/// then classify. Returns `(levels, detections)`.
pub fn analyze_chunk(
    chunk: &[u8],
    config: &AudioConfig,
    classifier: &mut dyn Classifier,
) -> (AudioLevels, Vec<AudioDetection>) {
    let samples = decode_s16(chunk);
    let levels = levels(&samples);

    if levels.rms < config.min_volume || samples.len() != CHUNK_SAMPLES {
        return (levels, Vec::new());
    }

    let waveform: Vec<f32> = samples.iter().map(|value| *value / MAX_BIT_RANGE).collect();
    let detections = classifier
        .classify(&waveform, config)
        .into_iter()
        .filter(|detection| {
            let threshold = config.filters.get(&detection.label).copied().unwrap_or(0.8);
            config.listen.contains(&detection.label) && detection.score > threshold
        })
        .collect();

    (levels, detections)
}

/// Decode little-endian s16 PCM into f32 samples.
pub fn decode_s16(chunk: &[u8]) -> Vec<f32> {
    chunk
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32)
        .collect()
}

/// RMS amplitude and dBFS relative to full scale.
pub fn levels(samples: &[f32]) -> AudioLevels {
    if samples.is_empty() {
        return AudioLevels {
            rms: 0.0,
            dbfs: 0.0,
        };
    }

    let sum: f32 = samples.iter().map(|value| value * value).sum();
    let rms = (sum / samples.len() as f32).sqrt();
    let dbfs = if rms > 0.0 {
        20.0 * (rms / MAX_BIT_RANGE).abs().log10()
    } else {
        0.0
    };

    AudioLevels { rms, dbfs }
}

/// Build a synthetic PCM chunk (all samples `value`) for tests and benchmarks.
#[cfg(test)]
pub fn synthetic_chunk(value: i16) -> Vec<u8> {
    let mut chunk = Vec::with_capacity(CHUNK_BYTES);
    for _ in 0..CHUNK_SAMPLES {
        chunk.extend_from_slice(&value.to_le_bytes());
    }
    chunk
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_has_zero_levels_and_no_detections() {
        let config = AudioConfig {
            enabled: true,
            listen: vec!["sound".into()],
            ..AudioConfig::default()
        };
        let (levels, detections) =
            analyze_chunk(&synthetic_chunk(0), &config, &mut SoundClassifier);
        assert_eq!(levels.rms, 0.0);
        assert_eq!(levels.dbfs, 0.0);
        assert!(detections.is_empty());
    }

    #[test]
    fn loud_chunk_produces_sound_detection() {
        let config = AudioConfig {
            enabled: true,
            listen: vec!["sound".into()],
            min_volume: 500.0,
            ..AudioConfig::default()
        };
        let (levels, detections) =
            analyze_chunk(&synthetic_chunk(2000), &config, &mut SoundClassifier);
        assert!(levels.rms > 500.0);
        assert!(levels.dbfs < 0.0);
        assert_eq!(detections.len(), 1);
        assert_eq!(detections[0].label, "sound");
        assert_eq!(detections[0].score, 1.0);
    }

    #[test]
    fn below_threshold_is_gated() {
        let config = AudioConfig {
            enabled: true,
            listen: vec!["sound".into()],
            min_volume: 500.0,
            ..AudioConfig::default()
        };
        let (levels, detections) =
            analyze_chunk(&synthetic_chunk(10), &config, &mut SoundClassifier);
        assert!(levels.rms < 500.0);
        assert!(detections.is_empty());
    }

    #[test]
    fn short_chunk_is_ignored() {
        let config = AudioConfig {
            enabled: true,
            listen: vec!["sound".into()],
            min_volume: 0.0,
            ..AudioConfig::default()
        };
        let (_, detections) = analyze_chunk(&[0; 10], &config, &mut SoundClassifier);
        assert!(detections.is_empty());
    }

    #[test]
    fn filters_can_raise_threshold() {
        let config = AudioConfig {
            enabled: true,
            listen: vec!["sound".into()],
            min_volume: 0.0,
            filters: [("sound".into(), 0.9)].into_iter().collect(),
            ..AudioConfig::default()
        };
        struct Weak;
        impl Classifier for Weak {
            fn classify(&mut self, _: &[f32], _: &AudioConfig) -> Vec<AudioDetection> {
                vec![AudioDetection {
                    label: "sound".into(),
                    score: 0.5,
                }]
            }
        }
        let (_, detections) = analyze_chunk(&synthetic_chunk(0), &config, &mut Weak);
        assert!(detections.is_empty());
    }
}
