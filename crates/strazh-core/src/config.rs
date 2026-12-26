//! Frigate-compatible configuration.
//!
//! A deployment may generate YAML with an external renderer; this module
//! follows Frigate 0.18/0.19 semantics. This module models the subset needed by the
//! Rust core and ignores unknown keys so the same file can be loaded without
//! editing. Both the legacy `record.retain.days/mode` and the newer
//! `record.continuous.days` / `record.motion.days` forms are supported.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse config: {0}")]
    Parse(#[from] serde_yaml::Error),
    #[error("failed to parse config JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid config: {0}")]
    Invalid(String),
}

/// FFmpeg argument list that accepts either a shell-like string or a YAML list.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgList {
    String(String),
    List(Vec<String>),
}

impl Default for ArgList {
    fn default() -> Self {
        ArgList::List(Vec::new())
    }
}

impl ArgList {
    pub fn is_empty(&self) -> bool {
        match self {
            ArgList::String(s) => s.trim().is_empty(),
            ArgList::List(v) => v.is_empty(),
        }
    }

    pub fn to_vec(&self) -> Vec<String> {
        match self {
            ArgList::String(s) => s.split_whitespace().map(ToString::to_string).collect(),
            ArgList::List(v) => v.clone(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_fps() -> u32 {
    5
}

fn default_detect_width() -> u32 {
    1280
}

fn default_detect_height() -> u32 {
    720
}

fn default_motion_frame_height() -> u32 {
    180
}

fn default_threshold() -> u8 {
    30
}

fn default_contour_area() -> u32 {
    10
}

fn default_frame_alpha() -> f32 {
    0.05
}

fn default_calibration_frames() -> u32 {
    10
}

fn default_lightning_threshold() -> f32 {
    0.8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraRole {
    Detect,
    Record,
    RecordSub,
    Audio,
}

/// One FFmpeg input. `roles` defaults to `[detect, record]` when omitted, which
/// is what the generated config relies on.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FfmpegInput {
    pub path: String,
    pub roles: Vec<CameraRole>,
    pub input_args: ArgList,
    pub hwaccel_args: ArgList,
    pub global_args: ArgList,
}

impl FfmpegInput {
    pub fn effective_roles(&self) -> Vec<CameraRole> {
        if self.roles.is_empty() {
            vec![CameraRole::Detect, CameraRole::Record]
        } else {
            self.roles.clone()
        }
    }

    pub fn has_role(&self, role: CameraRole) -> bool {
        self.effective_roles().contains(&role)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FfmpegConfig {
    pub inputs: Vec<FfmpegInput>,
    pub global_args: ArgList,
    pub hwaccel_args: ArgList,
    pub input_args: ArgList,
}

impl FfmpegConfig {
    /// First input with the `detect` role, else the first input.
    pub fn detect_input(&self) -> Option<&FfmpegInput> {
        self.inputs
            .iter()
            .find(|input| input.has_role(CameraRole::Detect))
            .or_else(|| self.inputs.first())
    }

    /// All distinct inputs with the `detect` role (M22.2). Falls back to the
    /// first input when no explicit `detect` role is present.
    pub fn detect_inputs(&self) -> Vec<&FfmpegInput> {
        let explicit: Vec<&FfmpegInput> = self
            .inputs
            .iter()
            .filter(|input| input.has_role(CameraRole::Detect) && !input.path.is_empty())
            .collect();
        if !explicit.is_empty() {
            return explicit;
        }
        self.inputs.iter().take(1).collect()
    }

    /// First input with the `record` role (M20.2), if distinct from detect.
    pub fn record_input(&self) -> Option<&FfmpegInput> {
        let detect = self.detect_input();
        self.inputs.iter().find(|input| {
            input.has_role(CameraRole::Record)
                && detect.map(|d| d.path.as_str()) != Some(input.path.as_str())
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StationaryConfig {
    pub interval: u32,
    pub threshold: u32,
    pub max_frames: u32,
}

impl Default for StationaryConfig {
    fn default() -> Self {
        Self {
            interval: 50,
            threshold: 50,
            max_frames: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DetectConfig {
    pub enabled: bool,
    /// Name of the detector in `NvrConfig.detectors`; `None` uses the global
    /// `--detector` backend.
    pub detector: Option<String>,
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// Inference rate. `0` or equal to `fps` means every frame; lower values
    /// skip detection on intermediate frames while tracking keeps running.
    #[serde(default)]
    pub detect_fps: u32,
    #[serde(default = "default_detect_width")]
    pub width: u32,
    #[serde(default = "default_detect_height")]
    pub height: u32,
    pub min_initialized: u32,
    pub stationary: StationaryConfig,
}

impl Default for DetectConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            detector: None,
            fps: default_fps(),
            detect_fps: 0,
            width: default_detect_width(),
            height: default_detect_height(),
            min_initialized: 0,
            stationary: StationaryConfig::default(),
        }
    }
}

/// A mask entry: `"x,y,x,y,..."` or `[x, y, x, y, ...]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MaskEntry {
    String(String),
    Coords(Vec<f64>),
}

impl MaskEntry {
    pub fn coords(&self) -> Vec<(f64, f64)> {
        let values: Vec<f64> = match self {
            MaskEntry::String(s) => s
                .split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect(),
            MaskEntry::Coords(v) => v.clone(),
        };

        values
            .chunks_exact(2)
            .map(|pair| (pair[0], pair[1]))
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionConfig {
    pub enabled: bool,
    #[serde(default = "default_threshold")]
    pub threshold: u8,
    #[serde(default = "default_contour_area")]
    pub contour_area: u32,
    #[serde(default = "default_motion_frame_height")]
    pub frame_height: u32,
    #[serde(default = "default_frame_alpha")]
    pub frame_alpha: f32,
    pub improve_contrast: bool,
    #[serde(default = "default_lightning_threshold")]
    pub lightning_threshold: f32,
    /// Quiet frames required before leaving the calibration phase.
    #[serde(default = "default_calibration_frames")]
    pub calibration_frames: u32,
    pub mask: Vec<MaskEntry>,
}

impl Default for MotionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold: default_threshold(),
            contour_area: default_contour_area(),
            frame_height: default_motion_frame_height(),
            frame_alpha: default_frame_alpha(),
            improve_contrast: false,
            lightning_threshold: default_lightning_threshold(),
            calibration_frames: default_calibration_frames(),
            mask: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordMode {
    #[default]
    All,
    Motion,
    ActiveObjects,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RetainDays {
    pub days: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LegacyRetain {
    pub days: u32,
    pub mode: Option<RecordMode>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EventRetain {
    pub pre_capture: u32,
    pub post_capture: u32,
    pub retain: LegacyRetain,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordConfig {
    pub enabled: bool,
    pub continuous: RetainDays,
    pub motion: RetainDays,
    pub alerts: RetainDays,
    pub detections: RetainDays,
    pub retain: LegacyRetain,
    pub events: EventRetain,
}

impl RecordConfig {
    pub fn continuous_days(&self) -> u32 {
        if self.continuous.days > 0 {
            return self.continuous.days;
        }

        match self.retain.mode {
            Some(RecordMode::All) => self.retain.days,
            _ => 0,
        }
    }

    pub fn motion_days(&self) -> u32 {
        if self.motion.days > 0 {
            return self.motion.days;
        }

        match self.retain.mode {
            Some(RecordMode::Motion) | Some(RecordMode::ActiveObjects) => self.retain.days,
            _ => 0,
        }
    }

    pub fn has_recordings(&self) -> bool {
        self.enabled && (self.continuous_days() > 0 || self.motion_days() > 0)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SnapshotsConfig {
    pub enabled: bool,
    pub clean_copy: bool,
    pub retain: RetainDays,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ObjectsConfig {
    pub track: Vec<String>,
    pub filters: BTreeMap<String, serde_yaml::Value>,
}

/// Audio detection settings (M11.6).
///
/// Mirrors the useful subset of Frigate's `audio:` config. Detection runs on
/// PCM chunks captured from an FFmpeg input with the `audio` role.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    pub enabled: bool,
    /// Seconds without a detected label before an audio event ends.
    pub max_not_heard: u32,
    /// Minimum RMS amplitude required to run classification.
    pub min_volume: f32,
    /// Labels to report (e.g. bark, fire_alarm, speech, yell).
    pub listen: Vec<String>,
    /// Per-label score thresholds (merged with defaults).
    pub filters: BTreeMap<String, f32>,
    /// Optional model for classification. Without a model only RMS/dBFS
    /// activity events (`sound`) are produced.
    pub model: Option<String>,
    /// Optional labels file for the model.
    pub labels: Option<String>,
    /// Optional HTTP sidecar for class detection (bark/speech/yell). When set,
    /// PCM chunks are POSTed as JSON and the returned labels are used.
    pub classifier_url: Option<String>,
    /// Number of FFmpeg decoder threads.
    pub num_threads: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_not_heard: 30,
            min_volume: 500.0,
            listen: vec![
                "bark".into(),
                "fire_alarm".into(),
                "speech".into(),
                "yell".into(),
            ],
            filters: BTreeMap::new(),
            model: None,
            labels: None,
            classifier_url: None,
            num_threads: 2,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub order: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MqttConfig {
    pub enabled: bool,
    pub host: String,
    pub user: String,
    pub password: String,
    /// Topic prefix: `strazh` by default; set `frigate` for Frigate clients.
    pub topic_prefix: String,
}

impl Default for MqttConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            user: String::new(),
            password: String::new(),
            topic_prefix: default_topic_prefix(),
        }
    }
}

fn default_topic_prefix() -> String {
    "strazh".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BirdseyeConfig {
    pub enabled: bool,
}

impl Default for BirdseyeConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FaceRecognitionConfig {
    pub enabled: bool,
    pub model_size: String,
    pub save_attempts: u32,
    pub min_area: u32,
    pub blur_confidence_filter: bool,
    /// Distance above which a face is treated as unknown.
    pub unknown_score: f32,
    /// Minimum YuNet detection score.
    pub detection_threshold: f32,
    /// Embedding distance at or below which faces match.
    pub recognition_threshold: f32,
    /// Minimum recognized faces before applying a sub-label.
    pub min_faces: u32,
}

impl Default for FaceRecognitionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            model_size: "small".into(),
            save_attempts: 200,
            min_area: 750,
            blur_confidence_filter: true,
            unknown_score: 0.8,
            detection_threshold: 0.7,
            recognition_threshold: 0.9,
            min_faces: 1,
        }
    }
}

/// License plate recognition settings (M11.6).
///
/// Defaults follow Frigate 0.19. `model`/`labels` are kept for compatibility
/// with the stage-1 config; the real pipeline uses the four model paths below.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LprConfig {
    pub enabled: bool,
    /// Deprecated single model field (kept for config compatibility).
    pub model: Option<String>,
    /// OCR labels file (one label per line).
    pub labels: Option<String>,
    /// Minimum recognition confidence to store a plate.
    pub min_score: f32,
    /// Minimum plate length to accept.
    pub min_length: usize,
    /// Known plates mapped to sub-labels.
    pub known: BTreeMap<String, String>,

    /// YOLOv9 license-plate detector ONNX (default path in the image).
    pub detector_model: Option<String>,
    /// PaddleOCR text-detection ONNX.
    pub ocr_detection_model: Option<String>,
    /// PaddleOCR text-recognition ONNX.
    pub ocr_recognition_model: Option<String>,
    /// PaddleOCR character labels (`ppocr_keys_v1.txt`).
    pub ocr_labels: Option<String>,
    /// PaddleOCR classification ONNX (orientation).
    pub ocr_classification_model: Option<String>,
    /// Plate-box detection confidence (Frigate: 0.7).
    pub detection_threshold: f32,
    /// Minimum plate area in pixels (Frigate: 1000).
    pub min_area: u32,
    /// Recognition confidence (Frigate: 0.9).
    pub recognition_threshold: f32,
    /// Optional regex the plate must match.
    pub format: Option<String>,
    /// Known plates grouped by sub-label (Frigate `known_plates`).
    pub known_plates: BTreeMap<String, Vec<String>>,
    /// Allowed edit distance when matching a known plate.
    pub match_distance: usize,
    /// Image enhancement level 0..10.
    pub enhancement: u8,
}

impl Default for LprConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            model: None,
            labels: None,
            min_score: 0.7,
            min_length: 5,
            known: BTreeMap::new(),
            detector_model: None,
            ocr_detection_model: None,
            ocr_recognition_model: None,
            ocr_labels: None,
            ocr_classification_model: None,
            detection_threshold: 0.7,
            min_area: 1000,
            recognition_threshold: 0.9,
            format: None,
            known_plates: BTreeMap::new(),
            match_distance: 0,
            enhancement: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramConfig {
    pub enabled: bool,
    /// Bot token. Keep secrets out of git (env or untracked config).
    pub bot_token: String,
    /// Chat id (channel/group/user numeric id).
    pub chat_id: String,
    /// Person names that trigger a notification.
    pub persons: Vec<String>,
    /// Public base URL for snapshot links.
    pub public_url: Option<String>,
}

/// Outbound webhooks for events (M20.4).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WebhooksConfig {
    pub enabled: bool,
    /// Endpoint accepting POST JSON.
    pub url: String,
    /// Optional shared secret sent as `X-Strazh-Secret` header.
    pub secret: String,
    /// Only send these event types (empty = all), e.g. [person, car, sound].
    pub labels: Vec<String>,
    /// Only send for started events (false = started + ended).
    pub started_only: bool,
    /// Timeout in seconds.
    pub timeout_secs: u64,
}

/// GenAI enrichment settings (M11.6). Optional HTTP sidecar that produces a
/// text description for an event; stored in `events.data.genai`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GenAiConfig {
    pub enabled: bool,
    /// POST JSON {camera, label, event_id, snapshot_url} → {description, ...}.
    pub url: String,
    /// Only enrich these labels; empty means all.
    pub labels: Vec<String>,
    pub timeout_secs: u64,
}

impl Default for GenAiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            labels: Vec::new(),
            timeout_secs: 10,
        }
    }
}

/// Semantic (embedding-based) search settings (M11.7).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SemanticSearchConfig {
    pub enabled: bool,
    /// POST JSON {text} or {image_url} → {"embedding":[f32...]} or bare array.
    pub url: String,
    /// Minimum cosine similarity for a result to be returned.
    pub min_score: f32,
    pub timeout_secs: u64,
}

impl Default for SemanticSearchConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            min_score: 0.5,
            timeout_secs: 10,
        }
    }
}

/// Audio transcription settings (M13.4). Optional HTTP sidecar (Whisper,
/// sherpa-onnx, faster-whisper, ...) that turns audio event PCM into text.
/// The text is stored in `events.data.transcript` and embedded for semantic
/// search when `semantic_search` is enabled.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TranscriptionConfig {
    pub enabled: bool,
    /// POST JSON {audio_base64, sample_rate, language, event_id, camera} →
    /// {"text": "..."} or a bare {"transcript": "..."}.
    pub url: String,
    /// Language hint passed to the sidecar (empty = auto-detect).
    pub language: String,
    /// Only transcribe events with these labels; empty = all labels.
    pub labels: Vec<String>,
    pub timeout_secs: u64,
}

impl Default for TranscriptionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            language: String::new(),
            labels: Vec::new(),
            timeout_secs: 30,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthConfig {
    pub enabled: bool,
    /// Basic-auth user.
    pub user: String,
    /// Basic-auth password. Keep it out of git.
    pub password: String,
    /// Optional bearer token. When set, `Authorization: Bearer <token>` is
    /// accepted as an alternative to basic auth. Keep it out of git.
    pub token: String,
}

impl AuthConfig {
    pub fn configured(&self) -> bool {
        self.enabled
            && (!self.token.is_empty() || (!self.user.is_empty() && !self.password.is_empty()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveConfig {
    pub height: u32,
    pub quality: u32,
}

impl Default for LiveConfig {
    fn default() -> Self {
        Self {
            height: 720,
            quality: 8,
        }
    }
}

/// One camera. The map key in [`NvrConfig::cameras`] is the camera name.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraConfig {
    /// Filled from the map key by [`NvrConfig::from_yaml_str`].
    #[serde(skip)]
    pub name: String,
    pub friendly_name: String,
    /// Group name (M16.3); YAML fallback when SQLite has no override.
    #[serde(default)]
    pub group: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub ui: UiConfig,
    /// Convenience for simple configs; `ffmpeg.inputs` is the canonical form.
    pub input: Option<String>,
    pub ffmpeg: FfmpegConfig,
    pub detect: DetectConfig,
    pub motion: MotionConfig,
    pub record: RecordConfig,
    pub snapshots: SnapshotsConfig,
    pub objects: ObjectsConfig,
    pub zones: BTreeMap<String, serde_yaml::Value>,
    pub birdseye: BirdseyeConfig,
    pub face_recognition: FaceRecognitionConfig,
    /// Per-camera audio override; `None` means use the global `audio:` config.
    pub audio: Option<AudioConfig>,
}

impl CameraConfig {
    pub fn detect_input(&self) -> Option<&FfmpegInput> {
        self.ffmpeg.detect_input()
    }

    /// All detect inputs for this camera (M22.2).
    pub fn detect_inputs(&self) -> Vec<&FfmpegInput> {
        self.ffmpeg.detect_inputs()
    }

    /// Input URL: `ffmpeg.inputs[detect].path`, else the first input, else the
    /// legacy `input` field.
    /// Separate recording input URL when configured (M20.2).
    pub fn record_input_path(&self) -> Option<&str> {
        self.ffmpeg
            .record_input()
            .map(|input| input.path.as_str())
            .filter(|path| !path.is_empty())
    }

    pub fn input_path(&self) -> Option<&str> {
        self.detect_input()
            .map(|input| input.path.as_str())
            .filter(|path| !path.is_empty())
            .or(self.input.as_deref())
    }

    pub fn input_args(&self) -> Vec<String> {
        let Some(input) = self.detect_input() else {
            return self.ffmpeg.input_args.to_vec();
        };

        if input.input_args.is_empty() {
            self.ffmpeg.input_args.to_vec()
        } else {
            input.input_args.to_vec()
        }
    }

    pub fn hwaccel_args(&self) -> Vec<String> {
        let Some(input) = self.detect_input() else {
            return self.ffmpeg.hwaccel_args.to_vec();
        };

        if input.hwaccel_args.is_empty() {
            self.ffmpeg.hwaccel_args.to_vec()
        } else {
            input.hwaccel_args.to_vec()
        }
    }

    /// Per-camera labels, falling back to the global `objects.track`.
    pub fn track_labels<'a>(&'a self, global: &'a ObjectsConfig) -> &'a [String] {
        if self.objects.track.is_empty() {
            &global.track
        } else {
            &self.objects.track
        }
    }

    pub fn record_enabled(&self, global: &RecordConfig) -> bool {
        let record = if self.record.enabled {
            &self.record
        } else {
            global
        };
        record.has_recordings()
    }
}

/// One typed detector definition from the `detectors:` map.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DetectorDef {
    pub kind: String,
    pub model: Option<String>,
    pub model_bin: Option<String>,
    pub device: Option<String>,
    pub input: Option<String>,
}

impl NvrConfig {
    /// Typed view of a detector definition. Unknown keys are ignored.
    pub fn detector(&self, name: &str) -> Option<DetectorDef> {
        let value = self.detectors.get(name)?;
        serde_yaml::from_value(value.clone()).ok()
    }
}

/// Top-level `camera_groups:` section (M16.3).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraGroupsConfig {
    pub groups: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NvrConfig {
    pub auth: AuthConfig,
    pub mqtt: MqttConfig,
    pub telegram: TelegramConfig,
    pub webhooks: WebhooksConfig,
    pub detectors: BTreeMap<String, serde_yaml::Value>,
    pub objects: ObjectsConfig,
    pub record: RecordConfig,
    pub snapshots: SnapshotsConfig,
    pub birdseye: BirdseyeConfig,
    pub face_recognition: FaceRecognitionConfig,
    pub lpr: LprConfig,
    pub audio: AudioConfig,
    pub transcription: TranscriptionConfig,
    pub genai: GenAiConfig,
    pub semantic_search: SemanticSearchConfig,
    pub live: LiveConfig,
    pub go2rtc: serde_yaml::Value,
    /// Ordered camera group names (M16.3); YAML fallback for SQLite `camera_groups`.
    pub camera_groups: CameraGroupsConfig,
    pub cameras: BTreeMap<String, CameraConfig>,
}

/// Replace `!env VAR` YAML tags with the environment variable's value (M17.4).
/// Quotes the result as a YAML scalar so special characters are safe.
fn resolve_env_tags(yaml: &str) -> Result<String, ConfigError> {
    if !yaml.contains("!env") {
        return Ok(yaml.to_string());
    }
    let mut out = String::with_capacity(yaml.len());
    for line in yaml.lines() {
        if let Some(pos) = line.find("!env") {
            let before = &line[..pos];
            let rest = line[pos + 4..].trim();
            let var = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches('"')
                .trim_matches('\'');
            if var.is_empty() {
                return Err(ConfigError::Invalid("!env requires a variable name".into()));
            }
            let value = std::env::var(var)
                .map_err(|_| ConfigError::Invalid(format!("!env variable {var} is not set")))?;
            let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
            out.push_str(before);
            out.push('"');
            out.push_str(&escaped);
            out.push('"');
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    Ok(out)
}

impl NvrConfig {
    /// Parse YAML and attach map keys as camera names. Supports `!env VAR`
    /// tags for secret values (M17.4). Env overrides are applied only for
    /// runtime; `to_json_string()` restores `!env` markers so secrets never
    /// land in the canonical SQLite config (M25.4).
    pub fn from_yaml_str(yaml: &str) -> Result<Self, ConfigError> {
        let yaml = resolve_env_tags(yaml)?;
        let mut config: NvrConfig = serde_yaml::from_str(&yaml)?;
        config.attach_names();
        config.apply_env_secrets();
        config.validate()?;
        Ok(config)
    }

    /// Parse canonical JSON stored in SQLite (M17). YAML `Value` fields are
    /// converted through JSON so both representations stay equivalent.
    pub fn from_json_str(json: &str) -> Result<Self, ConfigError> {
        let mut config: NvrConfig = serde_json::from_str(json)?;
        config.attach_names();
        config.apply_env_secrets();
        config.validate()?;
        Ok(config)
    }

    /// Serialize to canonical JSON for SQLite, replacing secrets supplied via
    /// environment with `!env VAR` markers (M25.4).
    pub fn to_canonical_json_string(&self) -> Result<String, ConfigError> {
        let mut value: serde_json::Value = serde_json::to_value(self)?;
        if let Some(obj) = value.as_object_mut() {
            if let Some(auth) = obj.get_mut("auth").and_then(|v| v.as_object_mut()) {
                if std::env::var("STRAZH_ADMIN_PASSWORD").is_ok() {
                    auth.insert("password".into(), "!env STRAZH_ADMIN_PASSWORD".into());
                }
                if std::env::var("STRAZH_ADMIN_USER").is_ok() {
                    auth.insert("user".into(), "!env STRAZH_ADMIN_USER".into());
                }
            }
            if let Some(mqtt) = obj.get_mut("mqtt").and_then(|v| v.as_object_mut()) {
                if std::env::var("STRAZH_MQTT_PASSWORD").is_ok() {
                    mqtt.insert("password".into(), "!env STRAZH_MQTT_PASSWORD".into());
                }
            }
            if let Some(tg) = obj.get_mut("telegram").and_then(|v| v.as_object_mut()) {
                if std::env::var("STRAZH_TELEGRAM_TOKEN").is_ok() {
                    tg.insert("bot_token".into(), "!env STRAZH_TELEGRAM_TOKEN".into());
                }
            }
        }
        Ok(serde_json::to_string(&value)?)
    }

    /// Environment overrides for secrets (M17.4). Never overwrite an env
    /// value into the canonical JSON blob — secrets stay out of SQLite.
    pub fn apply_env_secrets(&mut self) {
        if let Ok(value) = std::env::var("STRAZH_ADMIN_PASSWORD") {
            if !value.is_empty() {
                self.auth.password = value;
            }
        }
        if let Ok(value) = std::env::var("STRAZH_ADMIN_USER") {
            if !value.is_empty() {
                self.auth.user = value;
            }
        }
        if let Ok(value) = std::env::var("STRAZH_TELEGRAM_TOKEN") {
            if !value.is_empty() {
                self.telegram.bot_token = value;
            }
        }
        if let Ok(value) = std::env::var("STRAZH_MQTT_PASSWORD") {
            if !value.is_empty() {
                self.mqtt.password = value;
            }
        }
    }

    /// Serialize to canonical JSON for SQLite (M17).
    pub fn to_json_string(&self) -> Result<String, ConfigError> {
        Ok(serde_json::to_string(self)?)
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let yaml = std::fs::read_to_string(path)?;
        Self::from_yaml_str(&yaml)
    }

    pub fn camera(&self, name: &str) -> Option<&CameraConfig> {
        self.cameras.get(name)
    }

    pub fn enabled_cameras(&self) -> impl Iterator<Item = &CameraConfig> {
        self.cameras.values().filter(|camera| camera.enabled)
    }

    fn attach_names(&mut self) {
        for (name, camera) in self.cameras.iter_mut() {
            camera.name = name.clone();
            if camera.friendly_name.is_empty() {
                camera.friendly_name = name.clone();
            }
        }
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.cameras.is_empty() {
            return Err(ConfigError::Invalid("no cameras configured".into()));
        }

        for (name, camera) in &self.cameras {
            if camera.enabled && camera.input_path().is_none() {
                return Err(ConfigError::Invalid(format!(
                    "camera {name}: no ffmpeg input or input path"
                )));
            }

            if let Some(input) = camera.detect_input() {
                if camera.enabled && input.path.is_empty() {
                    return Err(ConfigError::Invalid(format!(
                        "camera {name}: detect input path is empty"
                    )));
                }
            }

            if camera.detect.enabled {
                if camera.detect.fps == 0 {
                    return Err(ConfigError::Invalid(format!(
                        "camera {name}: detect.fps must be > 0"
                    )));
                }
                if camera.detect.width == 0 || camera.detect.height == 0 {
                    return Err(ConfigError::Invalid(format!(
                        "camera {name}: detect width/height must be > 0"
                    )));
                }
            }
        }

        // P0.3: enabled auth with no usable credentials would silently leave
        // the API wide open on 0.0.0.0. Refuse to start in that state.
        if self.auth.enabled && !self.auth.configured() {
            return Err(ConfigError::Invalid(
                "auth.enabled=true but no bearer token or user/password pair is configured".into(),
            ));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn env_tag_and_env_overrides_for_secrets() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("STRAZH_TEST_SECRET", "p@ss:word");
        let yaml = "auth:\n  enabled: true\n  user: admin\n  password: !env STRAZH_TEST_SECRET\ncameras:\n  cam:\n    input: /tmp/x.mp4\n";
        let cfg = NvrConfig::from_yaml_str(yaml).unwrap();
        assert_eq!(cfg.auth.password, "p@ss:word");

        std::env::set_var("STRAZH_ADMIN_PASSWORD", "from-env");
        std::env::set_var("STRAZH_TELEGRAM_TOKEN", "123:token");
        let cfg = NvrConfig::from_yaml_str(yaml).unwrap();
        assert_eq!(cfg.auth.password, "from-env");
        assert_eq!(cfg.telegram.bot_token, "123:token");
        std::env::remove_var("STRAZH_ADMIN_PASSWORD");
        std::env::remove_var("STRAZH_TELEGRAM_TOKEN");
        std::env::remove_var("STRAZH_TEST_SECRET");
    }

    const REAL_WORLD: &str = r#"
auth:
  enabled: false

mqtt:
  enabled: false

detectors:
  cpu0:
    type: cpu

objects:
  track:
    - person

record:
  enabled: true
  continuous:
    days: 3
  motion:
    days: 3

snapshots:
  enabled: true
  retain:
    default: 14

birdseye:
  enabled: false

cameras:
  front:
    friendly_name: 3 подъезд. Вход со стилобата
    enabled: true
    ui:
      order: 0
    ffmpeg:
      inputs:
        - path: https://example.invalid/hls/front/index.m3u8
          input_args: -use_wallclock_as_timestamps 1 -fflags +genpts
            -reconnect 1 -reconnect_streamed 1
    detect:
      enabled: true
      fps: 5
      width: 1280
      height: 720
    record:
      enabled: true
      continuous:
        days: 3
      motion:
        days: 0
  yard:
    enabled: true
    ffmpeg:
      inputs:
        - path: rtsp://example.invalid/yard
          roles: [detect]
    detect:
      enabled: false
      fps: 1
    record:
      enabled: true
      continuous:
        days: 0
      motion:
        days: 1
"#;

    #[test]
    fn parses_real_world_config() {
        let config = NvrConfig::from_yaml_str(REAL_WORLD).unwrap();
        assert_eq!(config.cameras.len(), 2);

        let front = config.camera("front").unwrap();
        assert_eq!(front.name, "front");
        assert_eq!(front.detect.fps, 5);
        assert_eq!(front.record.continuous_days(), 3);
        assert_eq!(front.record.motion_days(), 0);
        assert!(front.record.has_recordings());
        assert_eq!(
            front.input_path(),
            Some("https://example.invalid/hls/front/index.m3u8")
        );
        assert_eq!(
            front.input_args(),
            vec![
                "-use_wallclock_as_timestamps",
                "1",
                "-fflags",
                "+genpts",
                "-reconnect",
                "1",
                "-reconnect_streamed",
                "1"
            ]
        );

        let yard = config.camera("yard").unwrap();
        assert!(!yard.detect.enabled);
        assert_eq!(yard.detect.fps, 1);
        assert_eq!(yard.record.continuous_days(), 0);
        assert_eq!(yard.record.motion_days(), 1);
        assert!(yard.record.has_recordings());
        assert_eq!(yard.track_labels(&config.objects), vec!["person"]);
        assert!(!config.birdseye.enabled);
    }

    #[test]
    fn defaults_roles_to_detect_and_record() {
        let input = FfmpegInput {
            path: "rtsp://example.invalid/cam".into(),
            ..FfmpegInput::default()
        };
        assert!(input.has_role(CameraRole::Detect));
        assert!(input.has_role(CameraRole::Record));
    }

    #[test]
    fn legacy_retain_is_supported() {
        let yaml = r#"
cameras:
  cam:
    input: rtsp://example.invalid/cam
    record:
      enabled: true
      retain:
        days: 2
        mode: motion
"#;
        let config = NvrConfig::from_yaml_str(yaml).unwrap();
        let cam = config.camera("cam").unwrap();
        assert_eq!(cam.record.motion_days(), 2);
        assert_eq!(cam.record.continuous_days(), 0);
    }

    #[test]
    fn arg_list_accepts_string_and_list() {
        let string: ArgList = serde_yaml::from_str("-a 1 -b 2").unwrap();
        assert_eq!(string.to_vec(), vec!["-a", "1", "-b", "2"]);

        let list: ArgList = serde_yaml::from_str("[-a, '1']").unwrap();
        assert_eq!(list.to_vec(), vec!["-a", "1"]);
    }

    #[test]
    fn mask_accepts_string_and_coords() {
        let yaml = r#"
cameras:
  cam:
    input: rtsp://example.invalid/cam
    motion:
      mask:
        - "0,0,100,0,100,100"
        - [0, 10, 50, 10, 50, 60]
"#;
        let config = NvrConfig::from_yaml_str(yaml).unwrap();
        let mask = &config.camera("cam").unwrap().motion.mask;
        assert_eq!(mask.len(), 2);
        assert_eq!(
            mask[0].coords(),
            vec![(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)]
        );
        assert_eq!(
            mask[1].coords(),
            vec![(0.0, 10.0), (50.0, 10.0), (50.0, 60.0)]
        );
    }

    #[test]
    fn rejects_camera_without_input() {
        let yaml = r#"
cameras:
  cam:
    enabled: true
"#;
        let err = NvrConfig::from_yaml_str(yaml).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(_)));
    }

    #[test]
    fn auth_enabled_without_credentials_is_rejected() {
        let yaml = r#"
auth:
  enabled: true
cameras:
  cam:
    input: rtsp://example.invalid/cam
"#;
        let err = NvrConfig::from_yaml_str(yaml).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(_)));
        assert!(err.to_string().contains("auth"));
    }

    #[test]
    fn auth_enabled_with_token_is_accepted() {
        let yaml = r#"
auth:
  enabled: true
  token: secret-token
cameras:
  cam:
    input: rtsp://example.invalid/cam
"#;
        assert!(NvrConfig::from_yaml_str(yaml).is_ok());
    }

    #[test]
    fn audio_config_defaults_and_overrides() {
        let yaml = r#"
audio:
  enabled: true
  min_volume: 200
  listen: [bark, speech]
  filters:
    bark: 0.9
cameras:
  cam:
    input: rtsp://example.invalid/cam
    audio:
      enabled: false
"#;
        let config = NvrConfig::from_yaml_str(yaml).unwrap();
        assert!(config.audio.enabled);
        assert_eq!(config.audio.min_volume, 200.0);
        assert_eq!(config.audio.listen, vec!["bark", "speech"]);
        assert_eq!(config.audio.filters.get("bark"), Some(&0.9));
        assert_eq!(config.audio.max_not_heard, 30);
        let cam = config.camera("cam").unwrap();
        let audio = cam.audio.as_ref().unwrap();
        assert!(!audio.enabled);
        assert_eq!(audio.min_volume, 500.0);
    }
    #[test]
    fn env_secrets_are_not_written_to_canonical_json() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("STRAZH_ADMIN_PASSWORD", "super-secret-from-env");
        let cfg =
            NvrConfig::from_yaml_str("cameras:\n  cam:\n    input: rtsp://example.invalid/cam\n")
                .unwrap();
        assert_eq!(cfg.auth.password, "super-secret-from-env");
        let json = cfg.to_canonical_json_string().unwrap();
        assert!(
            !json.contains("super-secret-from-env"),
            "env secret leaked into canonical JSON"
        );
        assert!(json.contains("!env STRAZH_ADMIN_PASSWORD"));
        std::env::remove_var("STRAZH_ADMIN_PASSWORD");
    }
}
