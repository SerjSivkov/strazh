//! Frame and geometry primitives.
//!
//! Frames are reference counted (`Arc<FrameBuffer>`) so one decoded frame can
//! be shared by motion, detection, preview and recording without copying. The
//! buffer comes from a [`FramePool`] and is returned to it when the last
//! `Arc` is dropped. See `architecture/adr-0006-frame-pool.md`.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum FrameError {
    #[error("invalid frame size: expected {expected} bytes, got {actual}")]
    InvalidSize { expected: usize, actual: usize },
    #[error("invalid frame dimensions: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("frame buffer is not available")]
    BufferUnavailable,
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

struct PoolInner {
    free: Mutex<Vec<Vec<u8>>>,
    available: Condvar,
    frame_size: usize,
    capacity: usize,
    /// P0.5: number of times acquire timed out with an exhausted pool.
    exhaustions: AtomicU64,
}

/// Snapshot of pool usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolStats {
    pub capacity: usize,
    pub available: usize,
    /// Cumulative count of acquisition timeouts (pool exhaustion).
    pub exhausted: u64,
}

/// Fixed-size buffer pool shared by one capture source.
#[derive(Clone)]
pub struct FramePool {
    inner: Arc<PoolInner>,
}

impl FramePool {
    /// Preallocate `capacity` buffers of `frame_size` bytes.
    pub fn new(frame_size: usize, capacity: usize) -> Self {
        let mut free = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            free.push(vec![0u8; frame_size]);
        }

        Self {
            inner: Arc::new(PoolInner {
                free: Mutex::new(free),
                available: Condvar::new(),
                frame_size,
                capacity,
                exhaustions: AtomicU64::new(0),
            }),
        }
    }

    /// Buffers currently free and total capacity.
    pub fn stats(&self) -> PoolStats {
        let free = self.inner.free.lock().expect("frame pool mutex poisoned");

        PoolStats {
            capacity: self.inner.capacity,
            available: free.len(),
            exhausted: self.inner.exhaustions.load(Ordering::Relaxed),
        }
    }

    /// Take a buffer, blocking while the pool is exhausted.
    pub fn acquire(&self) -> FrameBuffer {
        let mut free = self.inner.free.lock().expect("frame pool mutex poisoned");

        loop {
            if let Some(data) = free.pop() {
                return FrameBuffer {
                    inner: Some(Arc::clone(&self.inner)),
                    data: Some(data),
                };
            }

            free = self
                .inner
                .available
                .wait(free)
                .expect("frame pool mutex poisoned");
        }
    }

    /// P0.5: take a buffer with a bounded wait. Returns `None` (and records an
    /// exhaustion) when no buffer becomes available within `timeout`, so a
    /// leaked frame degrades to a dropped frame instead of hanging the camera.
    pub fn acquire_timeout(&self, timeout: Duration) -> Option<FrameBuffer> {
        let mut free = self.inner.free.lock().expect("frame pool mutex poisoned");
        let deadline = std::time::Instant::now() + timeout;

        loop {
            if let Some(data) = free.pop() {
                return Some(FrameBuffer {
                    inner: Some(Arc::clone(&self.inner)),
                    data: Some(data),
                });
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                self.inner.exhaustions.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            let (guard, wait_result) = self
                .inner
                .available
                .wait_timeout(free, remaining)
                .expect("frame pool mutex poisoned");
            free = guard;
            if wait_result.timed_out() {
                self.inner.exhaustions.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        }
    }

    pub fn frame_size(&self) -> usize {
        self.inner.frame_size
    }

    pub fn capacity(&self) -> usize {
        self.inner.capacity
    }

    /// Number of buffers currently available (for metrics/tests).
    pub fn available(&self) -> usize {
        self.inner
            .free
            .lock()
            .expect("frame pool mutex poisoned")
            .len()
    }
}

/// A pooled buffer. Returns itself to the pool on drop.
pub struct FrameBuffer {
    inner: Option<Arc<PoolInner>>,
    data: Option<Vec<u8>>,
}

impl FrameBuffer {
    pub fn as_slice(&self) -> &[u8] {
        self.data.as_deref().unwrap_or(&[])
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        self.data.as_deref_mut().unwrap_or(&mut [])
    }

    pub fn len(&self) -> usize {
        self.data.as_ref().map_or(0, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Drop for FrameBuffer {
    fn drop(&mut self) {
        if let (Some(inner), Some(data)) = (self.inner.take(), self.data.take()) {
            let mut free = inner.free.lock().expect("frame pool mutex poisoned");
            free.push(data);
            inner.available.notify_one();
        }
    }
}

impl fmt::Debug for FrameBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameBuffer")
            .field("len", &self.len())
            .finish()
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
    buffer: Arc<FrameBuffer>,
}

impl Frame {
    /// Build a frame from owned bytes, validating the expected size.
    ///
    /// This allocates a non-pooled buffer and is intended for tests and
    /// utilities. The hot path uses [`Frame::from_pooled`].
    pub fn new(
        width: u32,
        height: u32,
        format: PixelFormat,
        pts_us: i64,
        data: Vec<u8>,
    ) -> Result<Self, FrameError> {
        let buffer = FrameBuffer {
            inner: None,
            data: Some(data),
        };
        Self::from_pooled(width, height, format, pts_us, buffer)
    }

    /// Build a frame from a pooled buffer without copying.
    pub fn from_pooled(
        width: u32,
        height: u32,
        format: PixelFormat,
        pts_us: i64,
        buffer: FrameBuffer,
    ) -> Result<Self, FrameError> {
        if width == 0 || height == 0 {
            return Err(FrameError::InvalidDimensions { width, height });
        }

        let expected = format.frame_size(width, height);
        if buffer.len() != expected {
            return Err(FrameError::InvalidSize {
                expected,
                actual: buffer.len(),
            });
        }

        Ok(Self {
            width,
            height,
            format,
            pts_us,
            buffer: Arc::new(buffer),
        })
    }

    pub fn data(&self) -> &[u8] {
        self.buffer.as_slice()
    }

    /// Luma plane (Y). For YUV420p this is the first `width * height` bytes.
    pub fn luma(&self) -> &[u8] {
        &self.buffer.as_slice()[..self.format.luma_size(self.width, self.height)]
    }

    /// Chroma planes. Only meaningful for planar formats.
    pub fn chroma(&self) -> &[u8] {
        let luma = self.format.luma_size(self.width, self.height);
        &self.buffer.as_slice()[luma..]
    }

    pub fn frame_size(&self) -> usize {
        self.buffer.len()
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
    fn pool_reuses_buffers() {
        let pool = FramePool::new(16, 1);
        assert_eq!(pool.available(), 1);

        let buffer = pool.acquire();
        assert_eq!(pool.available(), 0);
        assert_eq!(buffer.len(), 16);

        drop(buffer);
        assert_eq!(pool.available(), 1);
    }

    #[test]
    fn frame_from_pool_returns_buffer_on_drop() {
        let pool = FramePool::new(4 * 4 * 3 / 2, 1);
        let buffer = pool.acquire();
        let frame = Frame::from_pooled(4, 4, PixelFormat::Yuv420p, 0, buffer).unwrap();
        assert_eq!(pool.available(), 0);

        drop(frame);
        assert_eq!(pool.available(), 1);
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
    fn pool_reports_usage() {
        let pool = FramePool::new(4, 2);
        assert_eq!(
            pool.stats(),
            PoolStats {
                capacity: 2,
                available: 2,
                exhausted: 0,
            }
        );

        let buffer = pool.acquire();
        assert_eq!(pool.stats().available, 1);
        assert_eq!(pool.capacity(), 2);

        drop(buffer);
        assert_eq!(pool.stats().available, 2);
    }

    #[test]
    fn acquire_timeout_reports_exhaustion_and_recovers() {
        let pool = FramePool::new(4, 1);
        let held = pool.acquire();
        assert!(pool
            .acquire_timeout(std::time::Duration::from_millis(30))
            .is_none());
        assert_eq!(pool.stats().exhausted, 1);
        drop(held);
        assert!(pool
            .acquire_timeout(std::time::Duration::from_secs(1))
            .is_some());
    }

    #[test]
    fn expand_is_clamped_to_frame() {
        let r = Rect::new(0, 0, 10, 10);
        assert_eq!(r.expand(5, 100, 100), Rect::new(0, 0, 15, 15));
    }
}
