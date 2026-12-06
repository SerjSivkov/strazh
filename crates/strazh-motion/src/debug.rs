//! Debug dumps for comparing motion with Frigate.
//!
//! Writes the blurred motion luma plane as PGM (P5) plus a JSON sidecar with
//! `motion_pct`, calibration state and boxes. PGM needs no encoder and diffs
//! cleanly; boxes can be overlaid by any image tool.

use std::path::PathBuf;

use crate::MotionResult;

pub struct DebugDump {
    root: PathBuf,
    camera: String,
    /// Dump every N frames; 0 means "only frames with boxes or calibration".
    every: u64,
    /// Stop after this many dumps; 0 means unlimited.
    max: u64,
    seen: u64,
    written: u64,
}

impl DebugDump {
    pub fn new(root: impl Into<PathBuf>, camera: impl Into<String>, every: u64, max: u64) -> Self {
        Self {
            root: root.into(),
            camera: sanitize(&camera.into()),
            every,
            max,
            seen: 0,
            written: 0,
        }
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    /// Write a dump when the trigger matches. Returns the PGM path.
    pub fn maybe_dump(
        &mut self,
        luma: &[u8],
        width: usize,
        height: usize,
        result: &MotionResult,
        frame_time: f64,
    ) -> Option<PathBuf> {
        self.seen += 1;

        if self.max > 0 && self.written >= self.max {
            return None;
        }

        let triggered = if self.every == 0 {
            !result.boxes.is_empty() || result.calibrating
        } else {
            (self.seen - 1) % self.every == 0
        };

        if !triggered {
            return None;
        }

        let dir = self.root.join(&self.camera);
        std::fs::create_dir_all(&dir).ok()?;

        let stem = format!("{frame_time:.3}-{:05}", self.written);
        let pgm_path = dir.join(format!("{stem}.pgm"));
        let json_path = dir.join(format!("{stem}.json"));

        let mut pgm = Vec::with_capacity(luma.len() + 32);
        pgm.extend_from_slice(format!("P5\n{width} {height}\n255\n").as_bytes());
        pgm.extend_from_slice(&luma[..(width * height).min(luma.len())]);

        std::fs::write(&pgm_path, pgm).ok()?;

        let boxes: Vec<serde_json::Value> = result
            .boxes
            .iter()
            .map(|rect| {
                serde_json::json!({
                    "x": rect.x,
                    "y": rect.y,
                    "w": rect.w,
                    "h": rect.h,
                })
            })
            .collect();

        let meta = serde_json::json!({
            "frame_time": frame_time,
            "motion_pct": result.motion_pct,
            "calibrating": result.calibrating,
            "width": width,
            "height": height,
            "boxes": boxes,
        });

        std::fs::write(&json_path, meta.to_string()).ok()?;
        self.written += 1;

        Some(pgm_path)
    }
}

fn sanitize(camera: &str) -> String {
    camera
        .chars()
        .map(|character| match character {
            '/' | '\\' | ':' | '\0' => '_',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use strazh_core::Rect;

    fn temp_root() -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "strazh-motion-debug-{}-{}",
            std::process::id(),
            unique
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn result(boxes: Vec<Rect>) -> MotionResult {
        MotionResult {
            boxes,
            motion_pct: 0.1,
            calibrating: false,
        }
    }

    #[test]
    fn writes_pgm_and_meta_for_motion_frames() {
        let root = temp_root();
        let mut dump = DebugDump::new(&root, "cam", 0, 10);
        let luma = vec![42u8; 4 * 3];

        assert!(dump
            .maybe_dump(&luma, 4, 3, &result(Vec::new()), 100.0)
            .is_none());

        let path = dump
            .maybe_dump(&luma, 4, 3, &result(vec![Rect::new(1, 2, 3, 4)]), 101.0)
            .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"P5\n4 3\n255\n"));
        assert_eq!(bytes.len(), b"P5\n4 3\n255\n".len() + 12);

        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path.with_extension("json")).unwrap())
                .unwrap();
        assert!((json["motion_pct"].as_f64().unwrap() - 0.1).abs() < 1e-5);
        assert_eq!(json["boxes"][0]["w"], 3);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn respects_every_and_max() {
        let root = temp_root();
        let mut dump = DebugDump::new(&root, "cam", 2, 1);
        let luma = vec![0u8; 4];
        let idle = result(Vec::new());

        assert!(dump.maybe_dump(&luma, 2, 2, &idle, 1.0).is_some());
        assert!(dump.maybe_dump(&luma, 2, 2, &idle, 2.0).is_none());
        assert!(dump.maybe_dump(&luma, 2, 2, &idle, 3.0).is_none());
        assert_eq!(dump.written(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sanitizes_camera_name() {
        assert_eq!(sanitize("a/b:c"), "a_b_c");
        let dump = DebugDump::new(Path::new("/tmp"), "a/b", 0, 0);
        assert_eq!(dump.camera, "a_b");
    }
}
