//! Retention and disk guard for recordings.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::db::{DbError, RecordDb, RecordingRow};

#[derive(Debug, Error)]
pub enum RetentionError {
    #[error("db error: {0}")]
    Db(#[from] DbError),
}

#[derive(Debug, Clone)]
pub struct RetentionConfig {
    /// Delete recordings older than this many days.
    pub days: u32,
    /// Optional cap for the total size of recordings.
    pub max_bytes: Option<u64>,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            days: 3,
            max_bytes: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CleanupStats {
    pub recordings: usize,
    pub bytes: u64,
}

pub fn cleanup(db: &RecordDb, config: &RetentionConfig) -> Result<CleanupStats, RetentionError> {
    cleanup_at(db, config, now())
}

pub fn cleanup_at(
    db: &RecordDb,
    config: &RetentionConfig,
    now: f64,
) -> Result<CleanupStats, RetentionError> {
    let cutoff = now - config.days as f64 * 86_400.0;
    let old = db.recordings_before(cutoff)?;
    let mut stats = remove_rows(db, &old)?;

    if let Some(max_bytes) = config.max_bytes {
        let rows = db.all_recordings()?;
        // P1.10: read each file size once and reuse it in the eviction pass.
        let sizes: Vec<(RecordingRow, u64)> = rows
            .into_iter()
            .map(|row| {
                let size = std::fs::metadata(&row.path)
                    .map(|meta| meta.len())
                    .unwrap_or(0);
                (row, size)
            })
            .collect();
        let mut total: u64 = sizes.iter().map(|(_, size)| *size).sum();

        let mut to_delete = Vec::new();

        for (row, size) in &sizes {
            if total <= max_bytes {
                break;
            }

            total = total.saturating_sub(*size);
            to_delete.push(row.clone());
        }

        let extra = remove_rows(db, &to_delete)?;
        stats.recordings += extra.recordings;
        stats.bytes += extra.bytes;
    }

    Ok(stats)
}

/// Cleanup with per-camera retention overrides (M13.14). Cameras not present
/// in `per_camera` use `default_days`.
pub fn cleanup_per_camera(
    db: &RecordDb,
    default_days: u32,
    per_camera: &BTreeMap<String, u32>,
) -> Result<CleanupStats, RetentionError> {
    cleanup_per_camera_at(db, default_days, per_camera, now())
}

pub fn cleanup_per_camera_at(
    db: &RecordDb,
    default_days: u32,
    per_camera: &BTreeMap<String, u32>,
    now: f64,
) -> Result<CleanupStats, RetentionError> {
    let rows = db.all_recordings()?;
    let mut to_delete = Vec::new();
    for row in rows {
        let days = per_camera.get(&row.camera).copied().unwrap_or(default_days);
        let cutoff = now - days as f64 * 86_400.0;
        if row.start_time < cutoff {
            to_delete.push(row);
        }
    }
    remove_rows(db, &to_delete)
}

fn remove_rows(db: &RecordDb, rows: &[RecordingRow]) -> Result<CleanupStats, RetentionError> {
    let mut stats = CleanupStats::default();

    for row in rows {
        if let Ok(meta) = std::fs::metadata(&row.path) {
            stats.bytes += meta.len();
        }

        match std::fs::remove_file(&row.path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(
                path = %row.path,
                error = %error,
                "failed to delete recording"
            ),
        }
    }

    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    db.delete_recordings(&ids)?;
    stats.recordings = rows.len();

    Ok(stats)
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
    use crate::db::NewRecording;

    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn setup() -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let seq = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "strazh-retention-{}-{}-{}",
            std::process::id(),
            unique,
            seq
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn insert(db: &RecordDb, root: &std::path::Path, name: &str, start: f64) -> String {
        let path = root.join(name);
        std::fs::write(&path, vec![0u8; 100]).unwrap();
        let path_string = path.to_string_lossy().to_string();

        db.insert_recording(&NewRecording {
            camera: "cam".into(),
            path: path_string.clone(),
            start_time: start,
            end_time: start + 10.0,
            duration: 10.0,
            motion: 0,
            objects: 0,
            stream_type: "main".into(),
            local_date: "2026-12-05".into(),
            local_hour: "03".into(),
        })
        .unwrap();

        path_string
    }

    #[test]
    fn removes_old_recordings() {
        let root = setup();
        let db = RecordDb::in_memory().unwrap();
        let now = now();
        let old = insert(&db, &root, "old.mp4", now - 2.0 * 86_400.0);
        let fresh = insert(&db, &root, "fresh.mp4", now - 60.0);

        let stats = cleanup_at(
            &db,
            &RetentionConfig {
                days: 1,
                max_bytes: None,
            },
            now,
        )
        .unwrap();

        assert_eq!(stats.recordings, 1);
        assert!(!std::path::Path::new(&old).exists());
        assert!(std::path::Path::new(&fresh).exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn enforces_max_bytes() {
        let root = setup();
        let db = RecordDb::in_memory().unwrap();
        let now = now();
        let oldest = insert(&db, &root, "a.mp4", now - 300.0);
        let newest = insert(&db, &root, "b.mp4", now - 200.0);

        // Each file is 100 bytes; keep at most 150.
        let stats = cleanup_at(
            &db,
            &RetentionConfig {
                days: 30,
                max_bytes: Some(150),
            },
            now,
        )
        .unwrap();

        assert_eq!(stats.recordings, 1);
        assert!(!std::path::Path::new(&oldest).exists());
        assert!(std::path::Path::new(&newest).exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
