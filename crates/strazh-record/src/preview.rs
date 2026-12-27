//! Preview frames: one JPEG per second per camera for timeline scrubbing.
//!
//! Layout: `<root>/<camera>/<YYYY-MM-DD>/<unix_ts>.jpg`. Frames are written
//! from the detect stream at `fps` (default 1), optionally downscaled, and
//! pruned by age. Frigate uses WebP; JPEG keeps the dependency set small and
//! the API contract (a list of timestamps + image URLs) is the same.

use std::path::{Path, PathBuf};

use chrono::{Duration as ChronoDuration, Local, TimeZone};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PreviewError {
    #[error("jpeg encode failed: {0}")]
    Encode(String),
    #[error("invalid image size")]
    InvalidSize,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct PreviewConfig {
    /// Frames per second; 0 disables writing.
    pub fps: f32,
    /// Downscale width; 0 keeps the source size.
    pub width: u32,
    pub quality: u8,
    /// Delete frames older than this many hours.
    pub retention_hours: u32,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            fps: 1.0,
            width: 640,
            quality: 70,
            retention_hours: 24,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreviewFrame {
    pub time: f64,
    pub path: PathBuf,
}

pub struct PreviewWriter {
    root: PathBuf,
    camera: String,
    config: PreviewConfig,
    last_write: Option<f64>,
}

impl PreviewWriter {
    pub fn new(root: impl Into<PathBuf>, camera: impl Into<String>, config: PreviewConfig) -> Self {
        Self {
            root: root.into(),
            camera: sanitize_camera(&camera.into()),
            config,
            last_write: None,
        }
    }

    pub fn config(&self) -> &PreviewConfig {
        &self.config
    }

    /// True when a frame for `frame_time` should be written.
    pub fn is_due(&self, frame_time: f64) -> bool {
        if self.config.fps <= 0.0 {
            return false;
        }

        let interval = 1.0 / self.config.fps as f64;
        self.last_write
            .map(|last| frame_time - last >= interval)
            .unwrap_or(true)
    }

    /// Delete frames older than `retention_hours` for this camera.
    pub fn cleanup(&self, now: f64) -> Result<usize, PreviewError> {
        cleanup(&self.root, &self.camera, now, self.config.retention_hours)
    }

    /// Encode and write a frame if the configured interval has elapsed.
    ///
    /// `rgb` is tightly packed RGB24 of `width * height`.
    pub fn maybe_write(
        &mut self,
        frame_time: f64,
        rgb: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Option<PathBuf>, PreviewError> {
        if !self.is_due(frame_time) {
            return Ok(None);
        }

        let path = self.write_rgb(frame_time, rgb, width, height)?;
        self.last_write = Some(frame_time);
        Ok(Some(path))
    }

    /// Encode and write unconditionally.
    pub fn write_rgb(
        &self,
        frame_time: f64,
        rgb: &[u8],
        width: u32,
        height: u32,
    ) -> Result<PathBuf, PreviewError> {
        let (pixels, width, height) = downscale(rgb, width, height, self.config.width)?;

        let mut bytes = Vec::new();
        let encoder = jpeg_encoder::Encoder::new(&mut bytes, self.config.quality);
        encoder
            .encode(
                &pixels,
                width as u16,
                height as u16,
                jpeg_encoder::ColorType::Rgb,
            )
            .map_err(|error| PreviewError::Encode(format!("{error:?}")))?;

        let path =
            frame_path(&self.root, &self.camera, frame_time).ok_or(PreviewError::InvalidSize)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, bytes)?;

        Ok(path)
    }
}

/// Downscale to `target_width` keeping the aspect ratio; 0 keeps the source.
fn downscale(
    rgb: &[u8],
    width: u32,
    height: u32,
    target_width: u32,
) -> Result<(Vec<u8>, u32, u32), PreviewError> {
    if width == 0 || height == 0 || rgb.len() < (width * height * 3) as usize {
        return Err(PreviewError::InvalidSize);
    }

    if target_width == 0 || target_width >= width {
        return Ok((rgb[..(width * height * 3) as usize].to_vec(), width, height));
    }

    let target_height = ((height as u64 * target_width as u64) / width as u64).max(1) as u32;
    let pixels = resize_rgb(rgb, width, height, target_width, target_height);

    Ok((pixels, target_width, target_height))
}

/// Bilinear RGB24 resize.
pub fn resize_rgb(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dst_w * dst_h * 3) as usize];

    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return dst;
    }

    let x_ratio = src_w as f32 / dst_w as f32;
    let y_ratio = src_h as f32 / dst_h as f32;

    for dy in 0..dst_h {
        let sy = ((dy as f32 + 0.5) * y_ratio - 0.5).clamp(0.0, (src_h - 1) as f32);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = sy - y0 as f32;

        for dx in 0..dst_w {
            let sx = ((dx as f32 + 0.5) * x_ratio - 0.5).clamp(0.0, (src_w - 1) as f32);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = sx - x0 as f32;

            let offset = ((dy * dst_w + dx) * 3) as usize;

            for channel in 0..3 {
                let p00 = src[((y0 * src_w + x0) * 3) as usize + channel] as f32;
                let p10 = src[((y0 * src_w + x1) * 3) as usize + channel] as f32;
                let p01 = src[((y1 * src_w + x0) * 3) as usize + channel] as f32;
                let p11 = src[((y1 * src_w + x1) * 3) as usize + channel] as f32;

                let top = p00 + (p10 - p00) * fx;
                let bottom = p01 + (p11 - p01) * fx;
                dst[offset + channel] = (top + (bottom - top) * fy).round() as u8;
            }
        }
    }

    dst
}

/// Path for one frame: `<root>/<camera>/<YYYY-MM-DD>/<ts>.jpg`.
pub fn frame_path(root: &Path, camera: &str, frame_time: f64) -> Option<PathBuf> {
    let datetime = Local.timestamp_opt(frame_time.floor() as i64, 0).single()?;
    Some(
        root.join(sanitize_camera(camera))
            .join(datetime.format("%Y-%m-%d").to_string())
            .join(format!("{frame_time:.3}.jpg")),
    )
}

/// Frames for `[start, end]`, oldest first.
pub fn list_frames(
    root: &Path,
    camera: &str,
    start: f64,
    end: f64,
) -> Result<Vec<PreviewFrame>, PreviewError> {
    let camera_dir = root.join(sanitize_camera(camera));
    let mut frames = Vec::new();

    for day_dir in day_dirs(&camera_dir, start, end) {
        let Ok(entries) = std::fs::read_dir(&day_dir) else {
            continue;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("jpg") {
                continue;
            }

            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let Ok(time) = stem.parse::<f64>() else {
                continue;
            };

            if time >= start && time <= end {
                frames.push(PreviewFrame { time, path });
            }
        }
    }

    frames.sort_by(|a, b| {
        a.time
            .partial_cmp(&b.time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(frames)
}

/// Newest frame for `camera`, looking at today and yesterday.
pub fn latest_frame(root: &Path, camera: &str, now: f64) -> Option<PreviewFrame> {
    let camera_dir = root.join(sanitize_camera(camera));
    let mut best: Option<PreviewFrame> = None;

    for offset in 0..2 {
        let Some(datetime) = Local
            .timestamp_opt((now - offset as f64 * 86_400.0).floor() as i64, 0)
            .single()
        else {
            continue;
        };

        let day_dir = camera_dir.join(datetime.format("%Y-%m-%d").to_string());
        let Ok(entries) = std::fs::read_dir(&day_dir) else {
            continue;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("jpg") {
                continue;
            }

            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let Ok(time) = stem.parse::<f64>() else {
                continue;
            };

            if best.as_ref().map(|frame| time > frame.time).unwrap_or(true) {
                best = Some(PreviewFrame { time, path });
            }
        }
    }

    best
}

/// Delete frames older than `retention_hours`; returns the number removed.
pub fn cleanup(
    root: &Path,
    camera: &str,
    now: f64,
    retention_hours: u32,
) -> Result<usize, PreviewError> {
    if retention_hours == 0 {
        return Ok(0);
    }

    let cutoff = now - retention_hours as f64 * 3600.0;
    let camera_dir = root.join(sanitize_camera(camera));
    let Ok(entries) = std::fs::read_dir(&camera_dir) else {
        return Ok(0);
    };

    let mut removed = 0;

    for entry in entries.flatten() {
        let day_dir = entry.path();
        if !day_dir.is_dir() {
            continue;
        }

        let Ok(files) = std::fs::read_dir(&day_dir) else {
            continue;
        };

        for file in files.flatten() {
            let path = file.path();
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let Ok(time) = stem.parse::<f64>() else {
                continue;
            };

            if time < cutoff && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }

        // Remove the day directory when it became empty.
        let _ = std::fs::remove_dir(&day_dir);
    }

    Ok(removed)
}

fn day_dirs(camera_dir: &Path, start: f64, end: f64) -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    let Some(mut day) = Local.timestamp_opt(start.floor() as i64, 0).single() else {
        return dirs;
    };
    let Some(last) = Local.timestamp_opt(end.floor() as i64, 0).single() else {
        return dirs;
    };
    let last = last.date_naive();

    loop {
        let date = day.date_naive();
        dirs.push(camera_dir.join(date.format("%Y-%m-%d").to_string()));

        if date >= last {
            break;
        }

        let Some(next) = day.checked_add_signed(ChronoDuration::days(1)) else {
            break;
        };
        day = next;
    }

    dirs
}

/// Replace path separators and dot-segments so a camera name is safe as a directory.
/// M25.20: `.` and `..` would otherwise resolve outside the target directory.
pub fn sanitize_camera(camera: &str) -> String {
    let cleaned: String = camera
        .chars()
        .map(|character| match character {
            '/' | '\\' | ':' | '\0' => '_',
            other => other,
        })
        .collect();
    match cleaned.as_str() {
        "." | ".." => "_".to_string(),
        other => {
            if other.starts_with("..") {
                format!("_{}", other)
            } else {
                other.to_string()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("strazh-preview-{}-{}", std::process::id(), unique));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn now() -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(0.0)
    }

    #[test]
    fn writes_at_configured_rate() {
        let root = temp_root();
        let mut writer = PreviewWriter::new(
            &root,
            "cam",
            PreviewConfig {
                fps: 1.0,
                width: 2,
                quality: 80,
                retention_hours: 1,
            },
        );
        let rgb = vec![128u8; 4 * 2 * 3];

        let first = writer.maybe_write(1000.0, &rgb, 4, 2).unwrap();
        assert!(first.is_some());
        assert!(first.unwrap().exists());

        // Same second: not due.
        assert!(writer.maybe_write(1000.5, &rgb, 4, 2).unwrap().is_none());

        // Next second: due.
        assert!(writer.maybe_write(1001.0, &rgb, 4, 2).unwrap().is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn downscales_keeping_aspect_ratio() {
        let rgb = vec![0u8; 8 * 4 * 3];
        let (pixels, width, height) = downscale(&rgb, 8, 4, 4).unwrap();
        assert_eq!((width, height), (4, 2));
        assert_eq!(pixels.len(), 4 * 2 * 3);
    }

    #[test]
    fn resize_preserves_solid_color() {
        let src = vec![10u8, 20, 30, 10, 20, 30, 10, 20, 30, 10, 20, 30];
        let dst = resize_rgb(&src, 2, 2, 4, 4);
        assert_eq!(dst.len(), 4 * 4 * 3);
        for pixel in dst.chunks(3) {
            assert_eq!(pixel, &[10, 20, 30]);
        }
    }

    #[test]
    fn lists_frames_in_range_sorted() {
        let root = temp_root();
        let config = PreviewConfig {
            fps: 1.0,
            width: 0,
            quality: 80,
            retention_hours: 1,
        };
        let writer = PreviewWriter::new(&root, "cam", config);
        let rgb = vec![64u8; 2 * 2 * 3];

        writer.write_rgb(2000.0, &rgb, 2, 2).unwrap();
        writer.write_rgb(1000.0, &rgb, 2, 2).unwrap();

        let frames = list_frames(&root, "cam", 900.0, 2100.0).unwrap();
        assert_eq!(frames.len(), 2);
        assert!(frames[0].time < frames[1].time);
        assert_eq!(
            frames[0].path.file_stem().unwrap().to_str().unwrap(),
            "1000.000"
        );

        assert!(list_frames(&root, "cam", 1500.0, 2500.0).unwrap().len() == 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn latest_frame_picks_newest() {
        let root = temp_root();
        let config = PreviewConfig {
            fps: 1.0,
            width: 0,
            quality: 80,
            retention_hours: 24,
        };
        let writer = PreviewWriter::new(&root, "cam", config);
        let rgb = vec![64u8; 2 * 2 * 3];
        let now = now();

        writer.write_rgb(now - 10.0, &rgb, 2, 2).unwrap();
        let newest = writer.write_rgb(now, &rgb, 2, 2).unwrap();

        let frame = latest_frame(&root, "cam", now).unwrap();
        assert_eq!(frame.path, newest);
        assert!((frame.time - now).abs() < 0.01);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cleanup_removes_only_old_frames() {
        let root = temp_root();
        let config = PreviewConfig {
            fps: 1.0,
            width: 0,
            quality: 80,
            retention_hours: 1,
        };
        let writer = PreviewWriter::new(&root, "cam", config);
        let rgb = vec![64u8; 2 * 2 * 3];
        let now = now();

        let old = writer.write_rgb(now - 7200.0, &rgb, 2, 2).unwrap();
        let fresh = writer.write_rgb(now - 60.0, &rgb, 2, 2).unwrap();

        let removed = cleanup(&root, "cam", now, 1).unwrap();
        assert_eq!(removed, 1);
        assert!(!old.exists());
        assert!(fresh.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sanitizes_camera_names() {
        assert_eq!(sanitize_camera("a/b:c"), "a_b_c");
        assert_eq!(sanitize_camera("."), "_");
        assert_eq!(sanitize_camera(".."), "_");
        assert_eq!(sanitize_camera("..hidden"), "_..hidden");
    }
}
