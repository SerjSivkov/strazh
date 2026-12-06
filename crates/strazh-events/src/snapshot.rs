//! JPEG snapshots for events.
//!
//! Crops the object box (with a margin) from a YUV420p frame, converts to RGB
//! and writes a JPEG. The same file doubles as the event thumbnail.

use std::path::{Path, PathBuf};

use strazh_core::{Frame, Rect};
use strazh_detect::crop_yuv_to_rgb;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("crop failed: {0}")]
    Crop(String),
    #[error("jpeg encode failed: {0}")]
    Encode(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct SnapshotConfig {
    pub directory: PathBuf,
    pub quality: u8,
    /// Extra margin as a fraction of the longest box edge.
    pub margin: f32,
}

impl SnapshotConfig {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            quality: 85,
            margin: 0.1,
        }
    }
}

/// Save a JPEG for `rect` and return its path.
pub fn save_snapshot(
    frame: &Frame,
    rect: Rect,
    event_id: &str,
    camera: &str,
    config: &SnapshotConfig,
) -> Result<PathBuf, SnapshotError> {
    let margin = (rect.w.max(rect.h) as f32 * config.margin) as u32;
    let region = rect.expand(margin, frame.width, frame.height);

    let (rgb, width, height) =
        crop_yuv_to_rgb(frame, region).map_err(|error| SnapshotError::Crop(error.to_string()))?;

    let mut bytes = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut bytes, config.quality);
    encoder
        .encode(
            &rgb,
            width as u16,
            height as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|error| SnapshotError::Encode(format!("{error:?}")))?;

    std::fs::create_dir_all(&config.directory)?;
    let path = config.directory.join(format!("{camera}-{event_id}.jpg"));
    std::fs::write(&path, bytes)?;

    Ok(path)
}

/// Convenience for callers that only need to know whether a path exists.
pub fn snapshot_exists(path: impl AsRef<Path>) -> bool {
    path.as_ref().is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use strazh_core::PixelFormat;

    fn gray_frame(width: u32, height: u32) -> Frame {
        let pixels = (width * height) as usize;
        let mut data = vec![128u8; pixels * 3 / 2];
        data[..pixels].fill(128);
        Frame::new(width, height, PixelFormat::Yuv420p, 0, data).unwrap()
    }

    #[test]
    fn writes_jpeg_with_magic_bytes() {
        let frame = gray_frame(64, 64);
        let dir = std::env::temp_dir().join(format!("strazh-snapshot-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let config = SnapshotConfig::new(&dir);
        let path =
            save_snapshot(&frame, Rect::new(10, 10, 20, 20), "event-1", "cam", &config).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.len() > 4);
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        assert!(snapshot_exists(&path));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn margin_is_clamped_to_frame() {
        let frame = gray_frame(32, 32);
        let dir =
            std::env::temp_dir().join(format!("strazh-snapshot-clamp-{}", std::process::id()));
        let config = SnapshotConfig::new(&dir);
        let path = save_snapshot(&frame, Rect::new(0, 0, 32, 32), "e", "c", &config).unwrap();
        assert!(snapshot_exists(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
