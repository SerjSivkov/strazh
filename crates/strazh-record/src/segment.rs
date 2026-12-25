//! Segment parsing and moving into Frigate's recordings layout.
//!
//! FFmpeg writes `<camera>@%Y%m%d%H%M%S%z.mp4` into the cache. The manager
//! parses the timestamp and moves the file to
//! `<recordings>/YYYY-MM-DD/HH/<camera>/<start_time>.mp4`, matching Frigate.

use std::path::{Path, PathBuf};

use chrono::{FixedOffset, NaiveDateTime, TimeZone};

#[derive(Debug, Clone)]
pub struct Segment {
    pub camera: String,
    pub path: PathBuf,
    pub start_time: f64,
    pub end_time: f64,
    /// Local date from the filename, e.g. `2026-12-05`.
    pub local_date: String,
    /// Local hour from the filename, e.g. `03`.
    pub local_hour: String,
}

/// Parse `camera@YYYYMMDDHHMMSS+HHMM.mp4`.
pub fn parse_segment_name(name: &str) -> Option<(String, f64, String, String)> {
    let stem = name.strip_suffix(".mp4")?;
    let (camera, timestamp) = stem.split_once('@')?;

    if timestamp.len() < 15 {
        return None;
    }

    let (naive_part, offset_part) = timestamp.split_at(14);
    let naive = NaiveDateTime::parse_from_str(naive_part, "%Y%m%d%H%M%S").ok()?;
    let offset = parse_offset(offset_part)?;
    let datetime = offset.from_local_datetime(&naive).single()?;

    Some((
        camera.to_string(),
        datetime.timestamp() as f64,
        naive.format("%Y-%m-%d").to_string(),
        naive.format("%H").to_string(),
    ))
}

/// Current local calendar date in `YYYY-MM-DD` (used for full-day estimates).
pub fn local_date_now() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn parse_offset(offset: &str) -> Option<FixedOffset> {
    if offset == "Z" {
        return FixedOffset::east_opt(0);
    }

    if offset.len() != 5 {
        return None;
    }

    let sign = match &offset[..1] {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };

    let hours: i32 = offset[1..3].parse().ok()?;
    let minutes: i32 = offset[3..5].parse().ok()?;

    FixedOffset::east_opt(sign * (hours * 3600 + minutes * 60))
}

/// Scan the cache directory for finished segments, oldest first.
pub fn scan_cache(cache_dir: &Path, segment_time: f64) -> Vec<Segment> {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return Vec::new();
    };

    let mut segments = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("mp4") {
            continue;
        }

        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };

        let Some((camera, start_time, local_date, local_hour)) = parse_segment_name(name) else {
            continue;
        };

        segments.push(Segment {
            camera,
            path,
            start_time,
            end_time: start_time + segment_time,
            local_date,
            local_hour,
        });
    }

    segments.sort_by(|a, b| {
        a.start_time
            .partial_cmp(&b.start_time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    segments
}

/// Target path under `recordings_dir` for a segment.
pub fn target_path(recordings_dir: &Path, segment: &Segment) -> PathBuf {
    recordings_dir
        .join(&segment.local_date)
        .join(&segment.local_hour)
        .join(&segment.camera)
        .join(format!("{:.6}.mp4", segment.start_time))
}

/// Move a segment into the recordings layout, creating directories.
pub fn move_segment(recordings_dir: &Path, segment: &Segment) -> std::io::Result<PathBuf> {
    // FFmpeg creates the next segment file eagerly; an empty file is not a
    // recording and must never be indexed or moved.
    if std::fs::metadata(&segment.path)?.len() == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "segment file is empty",
        ));
    }

    let target = target_path(recordings_dir, segment);

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }

    match std::fs::rename(&segment.path, &target) {
        Ok(()) => Ok(target),
        // EXDEV: cache and recordings are on different filesystems.
        Err(error) if error.raw_os_error() == Some(18) => {
            std::fs::copy(&segment.path, &target)?;
            std::fs::remove_file(&segment.path)?;
            Ok(target)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_segment_rejects_empty_file() {
        let root = std::env::temp_dir().join(format!(
            "strazh-segment-empty-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("cam@20261205034142+0300.mp4");
        std::fs::write(&source, b"").unwrap();

        let segment = Segment {
            camera: "cam".into(),
            path: source.clone(),
            start_time: 0.0,
            end_time: 10.0,
            local_date: "2026-12-05".into(),
            local_hour: "03".into(),
        };

        assert!(move_segment(&root.join("recordings"), &segment).is_err());
        assert!(source.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_segment_name() {
        let parsed = parse_segment_name("gcom_00000080@20261205034142+0300.mp4").unwrap();
        assert_eq!(parsed.0, "gcom_00000080");
        assert_eq!(parsed.2, "2026-12-05");
        assert_eq!(parsed.3, "03");

        // 03:41:42 +0300 == 00:41:42 UTC
        let expected = chrono::Utc
            .with_ymd_and_hms(2026, 12, 5, 0, 41, 42)
            .unwrap()
            .timestamp() as f64;
        assert_eq!(parsed.1, expected);
    }

    #[test]
    fn rejects_invalid_names() {
        assert!(parse_segment_name("nope.mp4").is_none());
        assert!(parse_segment_name("cam@bad.mp4").is_none());
    }

    #[test]
    fn target_path_uses_local_date_and_hour() {
        let segment = Segment {
            camera: "cam".into(),
            path: PathBuf::from("/tmp/cam@20261205034142+0300.mp4"),
            start_time: 0.0,
            end_time: 10.0,
            local_date: "2026-12-05".into(),
            local_hour: "03".into(),
        };

        let path = target_path(Path::new("/media/frigate/recordings"), &segment);
        assert!(path.ends_with("2026-12-05/03/cam/0.000000.mp4"));
    }

    #[test]
    fn moves_file_to_target() {
        let root = std::env::temp_dir().join(format!("strazh-segment-test-{}", std::process::id()));
        let cache = root.join("cache");
        let recordings = root.join("recordings");
        std::fs::create_dir_all(&cache).unwrap();
        let source = cache.join("cam@20261205034142+0300.mp4");
        std::fs::write(&source, b"data").unwrap();

        let segment = Segment {
            camera: "cam".into(),
            path: source.clone(),
            start_time: 0.0,
            end_time: 10.0,
            local_date: "2026-12-05".into(),
            local_hour: "03".into(),
        };

        let target = move_segment(&recordings, &segment).unwrap();
        assert!(target.exists());
        assert!(!source.exists());
        assert_eq!(std::fs::read(&target).unwrap(), b"data");

        let _ = std::fs::remove_dir_all(&root);
    }
}
