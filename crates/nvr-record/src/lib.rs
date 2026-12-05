//! Recording management: segment moving, SQLite index, retention, previews
//! and clip building.

pub mod db;
pub mod manager;
pub mod retention;
pub mod segment;

pub use db::{DaySummary, DbError, HourSummary, NewRecording, RecordDb, RecordingRow};
pub use manager::{MovedSegment, RecordError, RecordManager};
pub use retention::{cleanup, cleanup_at, CleanupStats, RetentionConfig, RetentionError};
pub use segment::{move_segment, parse_segment_name, scan_cache, target_path, Segment};
