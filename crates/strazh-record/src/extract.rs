//! Extract a still frame from a recording segment with FFmpeg.
//!
//! Used by `/api/{camera}/recordings/{ts}/snapshot.jpg`. Seeking happens
//! before `-i` so FFmpeg jumps to the nearest keyframe instead of decoding
//! the whole segment.

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ExtractError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ffmpeg failed: {0}")]
    Ffmpeg(String),
}

pub fn snapshot_args(path: &Path, offset: f64, height: Option<u32>) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-hide_banner", "-loglevel", "error", "-ss"]
        .iter()
        .map(OsString::from)
        .collect();

    args.push(OsString::from(format!("{offset:.3}")));
    args.push(OsString::from("-i"));
    args.push(path.as_os_str().to_owned());
    args.push(OsString::from("-frames:v"));
    args.push(OsString::from("1"));

    if let Some(height) = height {
        args.push(OsString::from("-vf"));
        args.push(OsString::from(format!("scale=-2:{height}")));
    }

    for arg in ["-f", "image2", "-c:v", "mjpeg", "-q:v", "3", "pipe:1"] {
        args.push(OsString::from(arg));
    }

    args
}

/// JPEG bytes for `offset` seconds into `path`.
pub fn snapshot_from_recording(
    ffmpeg: &Path,
    path: &Path,
    offset: f64,
    height: Option<u32>,
) -> Result<Vec<u8>, ExtractError> {
    // P1.6: never let a stuck ffmpeg pin the caller forever.
    let mut command = Command::new(ffmpeg);
    command.args(snapshot_args(path, offset, height));
    let output = crate::ffmpeg_timeout::output_with_timeout(
        &mut command,
        crate::ffmpeg_timeout::FFMPEG_TIMEOUT,
    )?;

    if !output.status.success() {
        return Err(ExtractError::Ffmpeg(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }

    if output.stdout.is_empty() {
        return Err(ExtractError::Ffmpeg("ffmpeg produced no frame".into()));
    }

    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_args_seek_before_input() {
        let args = snapshot_args(Path::new("/rec/a.mp4"), 3.5, Some(360));
        let args: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect();

        let ss = args.iter().position(|arg| arg == "-ss").unwrap();
        let input = args.iter().position(|arg| arg == "-i").unwrap();
        assert!(ss < input);
        assert_eq!(args[ss + 1], "3.500");
        assert!(args.contains(&"scale=-2:360".to_string()));
        assert_eq!(args.last().unwrap(), "pipe:1");
    }

    #[test]
    fn missing_ffmpeg_is_io_error() {
        let error = snapshot_from_recording(
            Path::new("/nonexistent/ffmpeg"),
            Path::new("/rec/a.mp4"),
            1.0,
            None,
        )
        .unwrap_err();

        assert!(matches!(error, ExtractError::Io(_)));
    }
}
