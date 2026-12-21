//! Recording management: segment moving, SQLite index, retention, previews
//! and clip building.

pub mod birdseye;
pub mod db;
pub mod extract;
pub mod ffmpeg_timeout;
pub mod manager;
pub mod persons;
pub mod preview;
pub mod retention;
pub mod segment;
pub mod vod;

pub use birdseye::{Birdseye, BirdseyeError, BirdseyeInfo};
pub use db::{
    DaySummary, DbError, EventRow, EventSummaryDay, EventSummaryLabel, EventsQuery, HourSummary,
    NewRecording, RecordDb, RecordingRow,
};
pub use extract::{snapshot_args, snapshot_from_recording, ExtractError};
pub use manager::{MovedSegment, RecordError, RecordManager};
pub use persons::{Person, PersonError, PersonStore};
pub use preview::{
    cleanup as cleanup_previews, frame_path, latest_frame, list_frames, resize_rgb,
    sanitize_camera, PreviewConfig, PreviewError, PreviewFrame, PreviewWriter,
};
pub use retention::{
    cleanup, cleanup_at, cleanup_per_camera, cleanup_per_camera_at, CleanupStats, RetentionConfig,
    RetentionError,
};
pub use segment::{move_segment, parse_segment_name, scan_cache, target_path, Segment};
pub use vod::{
    build_concat_list, clip_args, export_clip, export_hls, hls_args, load_segments, remux_clip,
    VodError, VodSegment,
};
