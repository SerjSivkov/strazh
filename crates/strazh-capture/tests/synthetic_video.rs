//! Integration tests with synthetic FFmpeg-generated video (M21.6).
//! Skipped automatically when `ffmpeg` is unavailable.

use std::path::PathBuf;
use std::process::Command;
use strazh_capture::{CaptureConfig, CaptureMode, FfmpegSource, RecordOutput};

fn ffmpeg() -> Option<String> {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|_| "ffmpeg".to_string())
}

fn synthetic_mp4(dir: &std::path::Path) -> PathBuf {
    let out = dir.join("synthetic.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=5",
            "-t",
            "2",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            "libx264",
            "-g",
            "5",
            "-keyint_min",
            "5",
            "-sc_threshold",
            "0",
            out.to_string_lossy().as_ref(),
        ])
        .status()
        .expect("ffmpeg lavfi");
    assert!(status.success(), "failed to generate synthetic mp4");
    out
}

fn config(input: String, mode: CaptureMode, record: Option<RecordOutput>) -> CaptureConfig {
    CaptureConfig {
        input,
        width: 160,
        height: 120,
        fps: 5,
        mode,
        record,
        ffmpeg_path: "ffmpeg".into(),
        hwaccel: None,
        hwaccel_args: vec![],
        hwaccel_filter: None,
        input_args: vec![],
        realtime: false,
        loop_input: false,
    }
}

#[test]
fn captures_full_and_keyframe_from_synthetic_mp4() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let dir = std::env::temp_dir().join(format!("strazh-capture-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mp4 = synthetic_mp4(&dir);

    for mode in [CaptureMode::Full, CaptureMode::Keyframe] {
        let mut cfg = config(mp4.to_string_lossy().to_string(), mode, None);
        cfg.ffmpeg_path = ffmpeg.clone();
        let mut source = FfmpegSource::spawn(&cfg).unwrap();
        let mut frames = 0;
        while source.next_frame().unwrap().is_some() {
            frames += 1;
        }
        assert!(frames >= 2, "mode {mode:?}: got only {frames} frames");
        assert!(source.metrics().frames >= 2);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn separate_record_only_writes_segments() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let dir = std::env::temp_dir().join(format!("strazh-record-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mp4 = synthetic_mp4(&dir);
    let segments = dir.join("segments");
    let output = RecordOutput {
        directory: segments.to_string_lossy().to_string(),
        filename_pattern: "cam@%Y%m%d%H%M%S%z.mp4".into(),
        segment_time: 1,
        copy_audio: false,
    };
    let mut child = strazh_capture::spawn_record_only(
        &mp4.to_string_lossy().to_string(),
        &output,
        &ffmpeg,
        &[],
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let _ = child.kill();
    let _ = child.wait();
    let count = std::fs::read_dir(&segments).unwrap().count();
    assert!(count >= 1, "no segments written");
    let _ = std::fs::remove_dir_all(&dir);
}
