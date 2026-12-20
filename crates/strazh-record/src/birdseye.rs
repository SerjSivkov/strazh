//! Birdseye mosaic: a low-fps overview of all cameras in one JPEG.
//!
//! Frigate renders a top-down mosaic; Strazh keeps it simple: a grid of
//! downscaled per-camera frames. Each camera feeds its own tile, the mosaic is
//! rendered on demand and cached as a JPEG. Only the latest frame per camera
//! is kept — no extra history and no re-encoding of video.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;

#[derive(Debug, Error)]
pub enum BirdseyeError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("encode error: {0}")]
    Encode(String),
}

use thiserror::Error;

#[derive(Debug, Clone, Serialize)]
pub struct BirdseyeInfo {
    pub cameras: Vec<String>,
    pub width: u32,
    pub height: u32,
}

/// Shared state: one tile (RGB bytes + size) per camera.
pub struct Birdseye {
    inner: Mutex<Inner>,
    tile_width: u32,
    tile_height: u32,
    columns: u32,
    out_dir: PathBuf,
}

#[derive(Default)]
struct Inner {
    tiles: BTreeMap<String, (Vec<u8>, u32, u32)>,
}

impl Birdseye {
    pub fn new(out_dir: impl Into<PathBuf>, tile_width: u32, columns: u32) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            tile_width,
            tile_height: tile_width * 9 / 16,
            columns: columns.max(1),
            out_dir: out_dir.into(),
        }
    }

    /// Replace a camera's tile with a downscaled RGB frame.
    pub fn update(&self, camera: &str, rgb: &[u8], width: u32, height: u32) {
        if width == 0 || height == 0 || rgb.is_empty() {
            return;
        }
        let tile =
            super::preview::resize_rgb(rgb, width, height, self.tile_width, self.tile_height);
        if let Ok(mut inner) = self.inner.lock() {
            inner.tiles.insert(
                camera.to_string(),
                (tile, self.tile_width, self.tile_height),
            );
        }
    }

    pub fn info(&self) -> BirdseyeInfo {
        let cameras = self
            .inner
            .lock()
            .map(|inner| inner.tiles.keys().cloned().collect())
            .unwrap_or_default();
        BirdseyeInfo {
            cameras,
            width: self.tile_width * self.columns,
            height: self.tile_height * self.columns,
        }
    }

    /// Render the mosaic to a JPEG file and return its path.
    pub fn render(&self) -> Result<PathBuf, BirdseyeError> {
        let (cameras, tiles) = {
            let inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            let cameras: Vec<String> = inner.tiles.keys().cloned().collect();
            (cameras, inner.tiles.clone())
        };
        if tiles.is_empty() {
            return Err(BirdseyeError::Encode("no camera frames".into()));
        }

        let rows = cameras.len().div_ceil(self.columns as usize) as u32;
        let width = self.tile_width * self.columns;
        let height = self.tile_height * rows;
        let mut canvas = vec![0u8; (width * height * 3) as usize];

        for (index, camera) in cameras.iter().enumerate() {
            let Some((tile, tile_w, tile_h)) = tiles.get(camera) else {
                continue;
            };
            let col = (index as u32) % self.columns;
            let row = (index as u32) / self.columns;
            for y in 0..*tile_h {
                let dst_y = row * self.tile_height + y;
                for x in 0..*tile_w {
                    let dst_x = col * self.tile_width + x;
                    let src = ((y * tile_w + x) * 3) as usize;
                    let dst = ((dst_y * width + dst_x) * 3) as usize;
                    if src + 3 <= tile.len() && dst + 3 <= canvas.len() {
                        canvas[dst..dst + 3].copy_from_slice(&tile[src..src + 3]);
                    }
                }
            }
        }

        let mut bytes = Vec::new();
        jpeg_encoder::Encoder::new(&mut bytes, 80)
            .encode(
                &canvas,
                width as u16,
                height as u16,
                jpeg_encoder::ColorType::Rgb,
            )
            .map_err(|error| BirdseyeError::Encode(format!("{error:?}")))?;

        std::fs::create_dir_all(&self.out_dir)?;
        let path = self.out_dir.join("birdseye.jpg");
        let tmp = self.out_dir.join("birdseye.jpg.tmp");
        std::fs::write(&tmp, &bytes)?;
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }

    pub fn jpeg_path(&self) -> PathBuf {
        self.out_dir.join("birdseye.jpg")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mosaic_renders_all_cameras() {
        let dir = std::env::temp_dir().join(format!("strazh-birdseye-test-{}", std::process::id()));
        let birdseye = Birdseye::new(&dir, 32, 2);
        let tile = vec![128u8; 32 * 18 * 3];
        birdseye.update("cam1", &tile, 32, 18);
        birdseye.update("cam2", &tile, 32, 18);
        let path = birdseye.render().unwrap();
        assert!(path.exists());
        assert!(std::fs::metadata(path).unwrap().len() > 0);
        let info = birdseye.info();
        assert_eq!(info.cameras, vec!["cam1", "cam2"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
