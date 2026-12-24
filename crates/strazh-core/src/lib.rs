//! Core types shared by the strazh pipeline.
//!
//! The crate deliberately has no knowledge of FFmpeg, HTTP or a database. It
//! only defines frames, rectangles, configuration and errors so the capture,
//! motion, detection and recording crates can be tested independently.

pub mod config;
pub mod frame;

pub use config::{
    ArgList, AudioConfig, CameraConfig, CameraRole, ConfigError, DetectConfig, FfmpegConfig,
    FfmpegInput, GenAiConfig, LprConfig, MaskEntry, MotionConfig, MqttConfig, NvrConfig,
    ObjectsConfig, RecordConfig, RecordMode, SemanticSearchConfig, TelegramConfig,
    TranscriptionConfig, WebhooksConfig,
};
pub use frame::{Frame, FrameBuffer, FrameError, FramePool, PixelFormat, PoolStats, Rect};
