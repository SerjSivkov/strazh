//! Moves completed cache segments into the recordings layout.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::db::{NewRecording, RecordDb};
use crate::segment::{move_segment, scan_cache, Segment};

#[derive(Debug, Error)]
pub enum RecordError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct MovedSegment {
    pub segment: Segment,
    pub target: PathBuf,
}

pub struct RecordManager {
    cache_dir: PathBuf,
    recordings_dir: PathBuf,
    segment_time: f64,
    db: Option<RecordDb>,
}

impl RecordManager {
    pub fn new(
        cache_dir: impl Into<PathBuf>,
        recordings_dir: impl Into<PathBuf>,
        segment_time: f64,
    ) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            recordings_dir: recordings_dir.into(),
            segment_time,
            db: None,
        }
    }

    /// Attach the SQLite index; moved segments are inserted into it.
    pub fn with_db(mut self, db: RecordDb) -> Self {
        self.db = Some(db);
        self
    }

    /// Run retention/disk guard when a database is attached.
    pub fn cleanup(
        &self,
        config: &crate::retention::RetentionConfig,
    ) -> Option<Result<crate::retention::CleanupStats, crate::retention::RetentionError>> {
        self.db
            .as_ref()
            .map(|db| crate::retention::cleanup(db, config))
    }

    /// Run retention with per-camera overrides when a database is attached.
    pub fn cleanup_per_camera(
        &self,
        default_days: u32,
        per_camera: &std::collections::BTreeMap<String, u32>,
    ) -> Option<Result<crate::retention::CleanupStats, crate::retention::RetentionError>> {
        self.db
            .as_ref()
            .map(|db| crate::retention::cleanup_per_camera(db, default_days, per_camera))
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn recordings_dir(&self) -> &Path {
        &self.recordings_dir
    }

    /// Move all segments that are no longer being written.
    pub fn process(&self) -> Result<Vec<MovedSegment>, RecordError> {
        self.process_at(now())
    }

    /// Same as [`process`](Self::process) with an explicit clock for tests.
    pub fn process_at(&self, now: f64) -> Result<Vec<MovedSegment>, RecordError> {
        let segments = scan_cache(&self.cache_dir, self.segment_time);
        let mut moved = Vec::new();

        for segment in segments {
            let Ok(metadata) = std::fs::metadata(&segment.path) else {
                continue;
            };
            // FFmpeg creates the next segment file immediately, before any
            // bytes are written. Never move an empty or still-open file.
            if metadata.len() == 0 {
                continue;
            }
            let Ok(modified) = metadata.modified() else {
                continue;
            };
            let modified = modified
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(0.0);

            // The newest segment is still open in FFmpeg. Wait until it has
            // been quiet for a full segment plus a small grace period.
            if now - modified < self.segment_time + 5.0 {
                continue;
            }

            match move_segment(&self.recordings_dir, &segment) {
                Ok(target) => {
                    if let Some(db) = &self.db {
                        let record = NewRecording {
                            camera: segment.camera.clone(),
                            path: target.to_string_lossy().to_string(),
                            start_time: segment.start_time,
                            end_time: segment.end_time,
                            duration: segment.end_time - segment.start_time,
                            motion: 0,
                            objects: 0,
                            stream_type: "main".to_string(),
                            local_date: segment.local_date.clone(),
                            local_hour: segment.local_hour.clone(),
                        };

                        if let Err(error) = db.insert_recording(&record) {
                            tracing::warn!(
                                path = %target.display(),
                                error = %error,
                                "failed to index recording"
                            );
                        }
                    }

                    moved.push(MovedSegment { segment, target });
                }
                Err(error) => tracing::warn!(
                    path = %segment.path.display(),
                    error = %error,
                    "failed to move recording segment"
                ),
            }
        }

        Ok(moved)
    }
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn setup() -> (PathBuf, PathBuf, PathBuf) {
        // Tests run in parallel; the system clock can return the same
        // nanosecond for two calls, so add a process-local sequence number.
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let seq = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "strazh-record-manager-{}-{}-{}",
            std::process::id(),
            unique,
            seq
        ));
        let cache = root.join("cache");
        let recordings = root.join("recordings");
        std::fs::create_dir_all(&cache).unwrap();
        (root, cache, recordings)
    }

    #[test]
    fn moves_completed_segment() {
        let (root, cache, recordings) = setup();
        let source = cache.join("cam@20261205034142+0300.mp4");
        std::fs::write(&source, b"data").unwrap();

        let manager = RecordManager::new(&cache, &recordings, 10.0);
        let moved = manager.process_at(now() + 120.0).unwrap();

        assert_eq!(moved.len(), 1);
        assert!(moved[0].target.exists());
        assert!(!source.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skips_empty_segment() {
        let (root, cache, recordings) = setup();
        let source = cache.join("cam@20261205034142+0300.mp4");
        std::fs::write(&source, b"").unwrap();

        let manager = RecordManager::new(&cache, &recordings, 10.0);
        let moved = manager.process_at(now() + 120.0).unwrap();

        assert!(moved.is_empty());
        assert!(source.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skips_fresh_segment() {
        let (root, cache, recordings) = setup();
        let source = cache.join("cam@20261205034142+0300.mp4");
        std::fs::write(&source, b"data").unwrap();

        let manager = RecordManager::new(&cache, &recordings, 10.0);
        let moved = manager.process().unwrap();

        assert!(moved.is_empty());
        assert!(source.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn indexes_moved_segment() {
        let (root, cache, recordings) = setup();
        let source = cache.join("cam@20261205034142+0300.mp4");
        std::fs::write(&source, b"data").unwrap();

        let db_path = root.join("frigate.db");
        let db = crate::db::RecordDb::open(&db_path).unwrap();
        let manager = RecordManager::new(&cache, &recordings, 10.0).with_db(db);
        let moved = manager.process_at(now() + 120.0).unwrap();
        assert_eq!(moved.len(), 1);

        let reader = crate::db::RecordDb::open(&db_path).unwrap();
        let rows = reader
            .recordings_between("cam", 0.0, 4_000_000_000.0)
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].camera, "cam");
        assert!(rows[0].path.ends_with(".mp4"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
