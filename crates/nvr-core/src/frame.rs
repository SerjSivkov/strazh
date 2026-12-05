//! Frame and geometry primitives.
//!
//! Frames are reference counted (`Arc<[u8]>`) so a single decoded frame can be
//! shared by motion detection, object detection, preview and recording without
//! copying. The production pipeline replaces the per-frame allocation with a
//! pool of pre-allocated buffers; see `docs/04-architecture.md`.

use std::sync::Arc;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum FrameError {
    #[error("invalid frame size: expected {expected} bytes, got {actual}")]
    InvalidSize { expected: usize, actual: usize },
    #[error("invalid frame dimensions: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },
}

/// Planar and packed pixel formats the pipeline understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Full-range or limited-range YUV 4:2:0, three planes (Y, U, V).
    Yuv420p,
    /// YUV 4:2:0 with interleaved UV plane.
    Nv12,
    /// Packed 8-bit RGB.
    Rgb24,
}

impl PixelFormat {
    /// Number of bytes required for one frame.
    pub const fn frame_size(self, width: u32, height: u32) -> usize {
        let w = width as usize;
        let h = height as usize;
        match self {
            PixelFormat::Yuv420p | PixelFormat::Nv12 => w * h * 3 / 2,
            PixelFormat::Rgb24 => w * h * 3,
        }
    }

    /// Number of bytes in the luma (Y) plane.
    pub const fn luma_size(self, width: u32, height: u32) -> usize {
        width as usize * height as usize
    }
}

/// Axis-aligned rectangle in pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn area(&self) -> u64 {
        self.w as u64 * self.h as u64
    }

    pub const fn right(&self) -> u32 {
        self.x + self.w
    }

    pub const fn bottom(&self) -> u32 {
        self.y + self.h
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    /// True when `other` is fully inside `self`.
    pub fn contains(&self, other: &Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    /// Smallest rectangle covering both inputs.
    pub fn union(&self, other: &Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Rect::new(x, y, right - x, bottom - y)
    }

    /// Expand by `margin` pixels on every side, clamped to the frame.
    pub fn expand(&self, margin: u32, frame_width: u32, frame_height: u32) -> Rect {
        let x = self.x.saturating_sub(margin);
        let y = self.y.saturating_sub(margin);
        let right = (self.right() + margin).min(frame_width);
        let bottom = (self.bottom() + margin).min(frame_height);
        Rect::new(x, y, right - x, bottom - y)
    }
}

/// One decoded video frame.
#[derive(Debug, Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    /// Presentation timestamp in microseconds. For raw pipes the value is
    /// derived from the frame index; the production pipeline uses the decoder
    /// PTS instead.
    pub pts_us: i64,
    data: Arc<[u8]>,
}

impl Frame {
    /// Build a frame from owned bytes, validating the expected size.
    pub fn new(
        width: u32,
        height: u32,
        format: PixelFormat,
        pts_us: i64,
        data: Vec<u8>,
    ) -> Result<Self, FrameError> {
        if width == 0 || height == 0 {
            return Err(FrameError::InvalidDimensions { width, height });
        }

        let expected = format.frame_size(width, height);
        if data.len() != expected {
            return Err(FrameError::InvalidSize {
                expected,
                actual: data.len(),
            });
        }

        Ok(Self {
            width,
            height,
            format,
            pts_us,
            data: data.into(),
        })
    }

    /// Build a frame from bytes that are already reference counted.
    pub fn from_arc(
        width: u32,
        height: u32,
        format: PixelFormat,
        pts_us: i64,
        data: Arc<[u8]>,
    ) -> Result<Self, FrameError> {
        if width == 0 || height == 0 {
            return Err(FrameError::InvalidDimensions { width, height });
        }

        let expected = format.frame_size(width, height);
        if data.len() != expected {
            return Err(FrameError::InvalidSize {
                expected,
                actual: data.len(),
            });
        }

        Ok(Self {
            width,
            height,
            format,
            pts_us,
            data,
        })
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Luma plane (Y). For YUV420p this is the first `width * height` bytes.
    pub fn luma(&self) -> &[u8] {
        &self.data[..self.format.luma_size(self.width, self.height)]
    }

    /// Chroma planes. Only meaningful for planar formats.
    pub fn chroma(&self) -> &[u8] {
        let luma = self.format.luma_size(self.width, self.height);
        &self.data[luma..]
    }

    pub fn frame_size(&self) -> usize {
        self.data.len()
    }

    pub fn into_arc(self) -> Arc<[u8]> {
        self.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yuv420p_size_is_1_5_bytes_per_pixel() {
        assert_eq!(
            PixelFormat::Yuv420p.frame_size(1280, 720),
            1280 * 720 * 3 / 2
        );
        assert_eq!(PixelFormat::Yuv420p.luma_size(1280, 720), 1280 * 720);
    }

    #[test]
    fn frame_rejects_wrong_size() {
        let err = Frame::new(4, 4, PixelFormat::Yuv420p, 0, vec![0; 10]).unwrap_err();
        assert!(matches!(err, FrameError::InvalidSize { .. }));
    }

    #[test]
    fn rect_union_and_contains() {
        let a = Rect::new(10, 10, 20, 20);
        let b = Rect::new(25, 25, 10, 10);
        let u = a.union(&b);
        assert_eq!(u, Rect::new(10, 10, 25, 25));
        assert!(u.contains(&a));
        assert!(u.contains(&b));
        assert!(a.intersects(&b));
    }

    #[test]
    fn expand_is_clamped_to_frame() {
        let r = Rect::new(0, 0, 10, 10);
        assert_eq!(r.expand(5, 100, 100), Rect::new(0, 0, 15, 15));
    }
}
