//! VOD: concat playlists, clip export and HLS.
//!
//! Recordings are stored as independent MP4 segments. A clip is produced by
//! FFmpeg's concat demuxer with `-c copy`, exactly like Frigate: the segment
//! list carries `inpoint`/`outpoint` for the first and last segment so the
//! range is trimmed without re-encoding (cuts land on keyframes).
//!
//! HLS is generated on demand from the same list with `-hls_segment_type
//! fmp4`, which browsers can play without transcoding.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::db::{DbError, RecordDb, RecordingRow};

#[derive(Debug, Error)]
pub enum VodError {
    #[error("no recordings in range")]
    NoRecordings,
    #[error("invalid time range")]
    InvalidRange,
    #[error("db error: {0}")]
    Db(#[from] DbError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ffmpeg failed: {0}")]
    Ffmpeg(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct VodSegment {
    pub path: PathBuf,
    pub start_time: f64,
    pub end_time: f64,
}

impl VodSegment {
    pub fn from_row(row: &RecordingRow) -> Self {
        Self {
            path: PathBuf::from(&row.path),
            start_time: row.start_time,
            end_time: row.end_time,
        }
    }

    pub fn duration(&self) -> f64 {
        (self.end_time - self.start_time).max(0.0)
    }
}

/// Recordings overlapping `[start, end)`, optionally filtered by stream type.
pub fn load_segments(
    db: &RecordDb,
    camera: &str,
    start: f64,
    end: f64,
    stream_type: Option<&str>,
) -> Result<Vec<VodSegment>, VodError> {
    if end <= start {
        return Err(VodError::InvalidRange);
    }

    let rows = db.recordings_between(camera, start, end)?;
    Ok(rows
        .iter()
        .filter(|row| stream_type.map_or(true, |kind| row.stream_type == kind))
        .filter(|row| row.end_time > start && row.start_time < end)
        .map(VodSegment::from_row)
        .collect())
}

/// FFmpeg concat demuxer list, Frigate-compatible.
pub fn build_concat_list(segments: &[VodSegment], start: f64, end: f64) -> String {
    let mut list = String::new();

    for segment in segments {
        list.push_str(&format!("file '{}'\n", escape_concat_path(&segment.path)));

        if segment.start_time < start {
            let inpoint = (start - segment.start_time).floor().max(0.0) as i64;
            list.push_str(&format!("inpoint {inpoint}\n"));
        }

        if segment.end_time > end {
            let outpoint = (end - segment.start_time).floor().max(0.0) as i64;
            list.push_str(&format!("outpoint {outpoint}\n"));
        }
    }

    list
}

/// Single quotes in a concat-demuxer path are escaped as `'\''`.
fn escape_concat_path(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "'\\''")
}

/// `ffmpeg` arguments that remux the list into a fragmented MP4.
///
/// `output = None` writes to stdout (`pipe:`), which lets the API stream a
/// clip without a temporary file. `-c copy` copies **all** streams, including
/// audio, when the recorded segments carry an audio track (M13.2).
pub fn clip_args(list: &Path, output: Option<&Path>) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-hide_banner",
        "-y",
        "-protocol_whitelist",
        "pipe,file",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
    ]
    .iter()
    .map(OsString::from)
    .collect();

    args.push(list.as_os_str().to_owned());

    for arg in [
        "-c",
        "copy",
        "-movflags",
        "frag_keyframe+empty_moov",
        "-f",
        "mp4",
    ] {
        args.push(OsString::from(arg));
    }

    args.push(
        output
            .map(|path| path.as_os_str().to_owned())
            .unwrap_or_else(|| OsString::from("pipe:")),
    );

    args
}

/// Remux `[start, end]` of the given segments into `output`.
pub fn export_clip(
    ffmpeg: &Path,
    segments: &[VodSegment],
    start: f64,
    end: f64,
    output: &Path,
    work_dir: &Path,
) -> Result<(), VodError> {
    if segments.is_empty() {
        return Err(VodError::NoRecordings);
    }

    std::fs::create_dir_all(work_dir)?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let list_path = work_dir.join(format!("clip-{}.txt", unique_suffix()));
    std::fs::write(&list_path, build_concat_list(segments, start, end))?;

    // P1.10: CLI export must obey the same ffmpeg timeout as other paths.
    let mut command = Command::new(ffmpeg);
    command.args(clip_args(&list_path, Some(output)));
    let result = crate::ffmpeg_timeout::output_with_timeout(
        &mut command,
        crate::ffmpeg_timeout::FFMPEG_TIMEOUT,
    );

    let _ = std::fs::remove_file(&list_path);

    match result {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(VodError::Ffmpeg(format!("exit status {}", output.status))),
        Err(error) => Err(VodError::Io(error)),
    }
}

/// Remux `[start, end]` into memory as a fragmented MP4 (for HTTP responses).
pub fn remux_clip(
    ffmpeg: &Path,
    segments: &[VodSegment],
    start: f64,
    end: f64,
    work_dir: &Path,
) -> Result<Vec<u8>, VodError> {
    if segments.is_empty() {
        return Err(VodError::NoRecordings);
    }

    std::fs::create_dir_all(work_dir)?;

    let list_path = work_dir.join(format!("clip-{}.txt", unique_suffix()));
    std::fs::write(&list_path, build_concat_list(segments, start, end))?;

    // P1.6: bound the remux so a stuck ffmpeg cannot hang the request.
    let mut command = Command::new(ffmpeg);
    command.args(clip_args(&list_path, None));
    let output = crate::ffmpeg_timeout::output_with_timeout(
        &mut command,
        crate::ffmpeg_timeout::FFMPEG_TIMEOUT,
    );

    let _ = std::fs::remove_file(&list_path);

    let output = output?;

    if !output.status.success() {
        return Err(VodError::Ffmpeg(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }

    if output.stdout.is_empty() {
        return Err(VodError::Ffmpeg("ffmpeg produced no output".into()));
    }

    Ok(output.stdout)
}

/// `ffmpeg` arguments for an fMP4 HLS playlist with `-c copy`.
pub fn hls_args(list: &Path, out_dir: &Path, segment_time: f64) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-hide_banner",
        "-y",
        "-protocol_whitelist",
        "pipe,file",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
    ]
    .iter()
    .map(OsString::from)
    .collect();

    args.push(list.as_os_str().to_owned());

    for arg in [
        "-c",
        "copy",
        "-f",
        "hls",
        "-hls_playlist_type",
        "vod",
        "-hls_segment_type",
        "fmp4",
        "-hls_fmp4_init_filename",
        "init.mp4",
    ] {
        args.push(OsString::from(arg));
    }

    args.push(OsString::from("-hls_time"));
    args.push(OsString::from(segment_time.to_string()));
    args.push(OsString::from("-hls_segment_filename"));
    args.push(out_dir.join("seg_%05d.m4s").into_os_string());
    args.push(out_dir.join("index.m3u8").into_os_string());

    args
}

/// Generate `index.m3u8` + fMP4 segments for the whole list.
///
/// Returns the path to the playlist.
pub fn export_hls(
    ffmpeg: &Path,
    segments: &[VodSegment],
    out_dir: &Path,
    segment_time: f64,
    work_dir: &Path,
) -> Result<PathBuf, VodError> {
    if segments.is_empty() {
        return Err(VodError::NoRecordings);
    }

    std::fs::create_dir_all(out_dir)?;
    std::fs::create_dir_all(work_dir)?;

    let list_path = work_dir.join(format!("hls-{}.txt", unique_suffix()));
    let list = segments
        .iter()
        .map(|segment| format!("file '{}'\n", escape_concat_path(&segment.path)))
        .collect::<String>();
    std::fs::write(&list_path, list)?;

    // P1.6: bound the HLS export as well.
    let mut command = Command::new(ffmpeg);
    command.args(hls_args(&list_path, out_dir, segment_time));
    let output = crate::ffmpeg_timeout::output_with_timeout(
        &mut command,
        crate::ffmpeg_timeout::FFMPEG_TIMEOUT,
    );

    let _ = std::fs::remove_file(&list_path);

    match output {
        Ok(output) if output.status.success() => Ok(out_dir.join("index.m3u8")),
        Ok(output) => Err(VodError::Ffmpeg(format!("exit status {}", output.status))),
        Err(error) => Err(VodError::Io(error)),
    }
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{}", std::process::id(), nanos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewRecording;

    fn segment(path: &str, start: f64, end: f64) -> VodSegment {
        VodSegment {
            path: PathBuf::from(path),
            start_time: start,
            end_time: end,
        }
    }

    fn insert(db: &RecordDb, path: &str, start: f64, stream_type: &str) {
        db.insert_recording(&NewRecording {
            camera: "cam".into(),
            path: path.into(),
            start_time: start,
            end_time: start + 10.0,
            duration: 10.0,
            motion: 0,
            objects: 0,
            stream_type: stream_type.into(),
            local_date: "2026-12-05".into(),
            local_hour: "03".into(),
        })
        .unwrap();
    }

    #[test]
    fn builds_concat_list_with_in_and_out_points() {
        let segments = [
            segment("/rec/a.mp4", 100.0, 110.0),
            segment("/rec/b.mp4", 110.0, 120.0),
        ];

        let list = build_concat_list(&segments, 103.0, 118.0);

        assert_eq!(
            list,
            "file '/rec/a.mp4'\ninpoint 3\nfile '/rec/b.mp4'\noutpoint 8\n"
        );
    }

    #[test]
    fn escapes_single_quotes_in_paths() {
        let segments = [segment("/rec/it's.mp4", 100.0, 110.0)];
        let list = build_concat_list(&segments, 100.0, 110.0);
        assert_eq!(list, "file '/rec/it'\\''s.mp4'\n");
    }

    #[test]
    fn clip_args_remux_without_reencoding() {
        let args = clip_args(Path::new("/tmp/list.txt"), None);
        let args: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect();

        assert!(args.contains(&"concat".to_string()));
        assert!(args.contains(&"copy".to_string()));
        // Audio must not be disabled: -c copy keeps any audio stream (M13.2).
        assert!(!args.iter().any(|arg| arg == "-an"));
        assert_eq!(args.last().unwrap(), "pipe:");
    }

    #[test]
    fn hls_args_use_fmp4_vod_playlist() {
        let args = hls_args(Path::new("/tmp/list.txt"), Path::new("/tmp/out"), 6.0);
        let args: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect();

        assert!(args.contains(&"vod".to_string()));
        assert!(args.contains(&"fmp4".to_string()));
        assert!(args.contains(&"/tmp/out/seg_%05d.m4s".to_string()));
        assert_eq!(args.last().unwrap(), "/tmp/out/index.m3u8");
    }

    #[test]
    fn loads_only_matching_stream_and_range() {
        let db = RecordDb::in_memory().unwrap();
        insert(&db, "/rec/main-a.mp4", 100.0, "main");
        insert(&db, "/rec/sub-a.mp4", 100.0, "sub");
        insert(&db, "/rec/main-b.mp4", 300.0, "main");

        let main = load_segments(&db, "cam", 95.0, 115.0, Some("main")).unwrap();
        assert_eq!(main.len(), 1);
        assert_eq!(main[0].path, PathBuf::from("/rec/main-a.mp4"));

        let sub = load_segments(&db, "cam", 95.0, 115.0, Some("sub")).unwrap();
        assert_eq!(sub.len(), 1);
        assert_eq!(sub[0].path, PathBuf::from("/rec/sub-a.mp4"));

        assert!(load_segments(&db, "cam", 115.0, 95.0, None).is_err());
    }

    #[test]
    fn export_clip_cleans_list_when_ffmpeg_is_missing() {
        let root = std::env::temp_dir().join(format!(
            "strazh-vod-{}-{}",
            std::process::id(),
            unique_suffix()
        ));
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();

        let segments = [segment("/rec/a.mp4", 100.0, 110.0)];
        let result = export_clip(
            Path::new("/nonexistent/ffmpeg"),
            &segments,
            100.0,
            110.0,
            &root.join("out.mp4"),
            &work,
        );

        assert!(matches!(result, Err(VodError::Io(_))));
        assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remux_clip_cleans_list_when_ffmpeg_is_missing() {
        let root = std::env::temp_dir().join(format!(
            "strazh-vod-remux-{}-{}",
            std::process::id(),
            unique_suffix()
        ));
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();

        let segments = [segment("/rec/a.mp4", 100.0, 110.0)];
        let result = remux_clip(
            Path::new("/nonexistent/ffmpeg"),
            &segments,
            100.0,
            110.0,
            &work,
        );

        assert!(matches!(result, Err(VodError::Io(_))));
        assert_eq!(std::fs::read_dir(&work).unwrap().count(), 0);

        let _ = std::fs::remove_dir_all(&root);
    }
}
