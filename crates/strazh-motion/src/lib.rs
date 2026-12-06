//! Motion detection on the luma plane.
//!
//! This is the first hot-path component rewritten without OpenCV/SciPy. The
//! algorithm mirrors Frigate's `ImprovedMotionDetector` closely enough to
//! produce comparable boxes, but every step is allocation-free after
//! construction:
//!
//! 1. area-average downscale of the luma plane to ~320x180 (the 4x4 average
//!    also smooths noise, so the old 3x3 blur was removed),
//! 2. optional mask,
//! 3. absolute difference against a running background average (SIMD),
//! 4. threshold + 3x3 dilation (SIMD),
//! 5. 8-connected component labelling with an explicit stack,
//! 6. component area filter and box scaling back to full resolution.
//!
//! Motion runs at 1.3-2.8 ms per 720p frame on the NVR host (see
//! `docs/54-motion-bench.md`), comparable to Frigate's OpenCV path.

pub mod debug;

pub use debug::DebugDump;

use strazh_core::{Frame, MaskEntry, MotionConfig, Rect};
use wide::{f32x8, u8x16, CmpGt};

/// Result of one motion detection pass.
#[derive(Debug, Clone)]
pub struct MotionResult {
    /// Motion boxes in full-resolution frame coordinates.
    pub boxes: Vec<Rect>,
    /// Fraction of the motion frame that changed, in `0.0..=1.0`.
    pub motion_pct: f32,
    /// True while the background model is still learning the scene.
    pub calibrating: bool,
}

pub struct MotionDetector {
    cfg: MotionConfig,
    /// Motion frame width (pixels).
    pub mw: usize,
    /// Motion frame height (pixels).
    pub mh: usize,
    /// Integer downscale factor applied to the luma plane.
    pub factor: usize,
    avg: Vec<f32>,
    cur: Vec<u8>,
    blurred: Vec<u8>,
    binary: Vec<u8>,
    dilated: Vec<u8>,
    visited: Vec<u8>,
    stack: Vec<usize>,
    /// `true` means the pixel is ignored (Frigate masks set masked pixels to 0).
    mask: Option<Vec<bool>>,
    motion_frames: u32,
    frames: u64,
    calibrating: bool,
    calibration_frames_seen: u32,
    /// Set `STRAZH_MOTION_SCALAR=1` to A/B against the scalar diff loop.
    simd: bool,
}

impl MotionDetector {
    pub fn new(frame_width: u32, frame_height: u32, cfg: MotionConfig) -> Self {
        let target = cfg.frame_height.max(1).min(frame_height.max(1));
        let factor = (frame_height / target).max(1) as usize;
        let mh = (frame_height as usize / factor).max(1);
        let mw = (frame_width as usize / factor).max(1);
        let pixels = mw * mh;

        Self {
            cfg,
            mw,
            mh,
            factor,
            avg: vec![0.0; pixels],
            cur: vec![0; pixels],
            blurred: vec![0; pixels],
            binary: vec![0; pixels],
            dilated: vec![0; pixels],
            visited: vec![0; pixels],
            stack: Vec::with_capacity(1024),
            mask: None,
            motion_frames: 0,
            frames: 0,
            calibrating: true,
            calibration_frames_seen: 0,
            simd: std::env::var("STRAZH_MOTION_SCALAR")
                .map(|value| value != "1")
                .unwrap_or(true),
        }
    }

    /// Install a mask at motion resolution. `true` pixels are ignored.
    ///
    /// The mask is built once from the camera's polygon config, resized to
    /// `mw x mh` by the config layer. Resetting the mask also resets the
    /// background model so the detector recalibrates immediately.
    pub fn set_mask(&mut self, mask: Vec<bool>) {
        assert_eq!(mask.len(), self.mw * self.mh, "mask size mismatch");
        self.mask = Some(mask);
        self.reset_background();
    }

    pub fn clear_mask(&mut self) {
        self.mask = None;
        self.reset_background();
    }

    /// Build a mask from Frigate polygon entries and install it.
    ///
    /// Coordinates are in the detect frame (e.g. 1280x720) and are scaled to
    /// the motion frame. An empty list clears the mask.
    pub fn set_mask_from_config(
        &mut self,
        entries: &[MaskEntry],
        frame_width: u32,
        frame_height: u32,
    ) {
        if entries.is_empty() {
            self.clear_mask();
            return;
        }

        let mask = build_mask(entries, frame_width, frame_height, self.mw, self.mh);
        self.set_mask(mask);
    }

    pub fn reset_background(&mut self) {
        self.avg.fill(0.0);
        self.motion_frames = 0;
        self.calibrating = true;
    }

    pub fn is_calibrating(&self) -> bool {
        self.calibrating
    }

    /// Blurred motion luma plane for debug dumps.
    pub fn debug_luma(&self) -> (&[u8], usize, usize) {
        (&self.blurred, self.mw, self.mh)
    }

    pub fn frames_processed(&self) -> u64 {
        self.frames
    }

    pub fn detect(&mut self, frame: &Frame) -> MotionResult {
        if !self.cfg.enabled {
            return MotionResult {
                boxes: Vec::new(),
                motion_pct: 0.0,
                calibrating: self.calibrating,
            };
        }

        self.frames += 1;
        let w = self.mw;
        let h = self.mh;
        let n = w * h;

        // 1. Downscale luma. Field-level borrows keep this allocation-free.
        downscale_luma(
            frame.luma(),
            frame.width as usize,
            self.factor,
            w,
            h,
            &mut self.cur,
        );

        // 2. Apply the mask before the background comparison.
        if let Some(mask) = &self.mask {
            for (i, masked) in mask.iter().enumerate() {
                if *masked {
                    self.cur[i] = 0;
                }
            }
        }

        // 3. The area-average downscale already smooths 4x4 blocks, so the
        // old 3x3 box blur was redundant; keep the masked frame as-is.
        std::mem::swap(&mut self.cur, &mut self.blurred);

        // 4. Absolute difference against the running background (SIMD).
        let changed = if self.simd {
            diff_threshold(
                &self.blurred,
                &self.avg,
                &mut self.binary,
                self.cfg.threshold as f32,
            )
        } else {
            diff_threshold_scalar(
                &self.blurred,
                &self.avg,
                &mut self.binary,
                self.cfg.threshold as f32,
            )
        };

        // 5. Dilate to close small holes, then label 8-connected components.
        dilate_3x3(&self.binary, &mut self.dilated, w, h);
        let mut boxes = self.find_components();

        let motion_pct = changed as f32 / n as f32;

        // 6. Scene-change guard: a lighting storm / IR switch should not
        // produce hundreds of boxes or poison the background model.
        if motion_pct > self.cfg.lightning_threshold {
            self.calibrating = true;
            self.motion_frames = 0;
            self.calibration_frames_seen = 0;
            update_average(&mut self.avg, &self.blurred, 0.2);
            return MotionResult {
                boxes: Vec::new(),
                motion_pct,
                calibrating: true,
            };
        }

        if self.calibrating {
            self.calibration_frames_seen += 1;
        }

        if self.calibrating
            && self.calibration_frames_seen >= self.cfg.calibration_frames
            && motion_pct < 0.05
            && boxes.len() <= 4
        {
            self.calibrating = false;
        }

        // 7. Background update: learn quickly while calibrating, slowly when
        // the scene is stable, and only after 10 frames of sustained motion.
        let alpha = if self.calibrating {
            0.2
        } else {
            self.cfg.frame_alpha
        };
        if boxes.is_empty() {
            self.motion_frames = 0;
            update_average(&mut self.avg, &self.blurred, alpha);
        } else {
            self.motion_frames += 1;
            if self.motion_frames >= 10 {
                update_average(&mut self.avg, &self.blurred, alpha);
                self.motion_frames = 0;
            }
        }

        // 8. Scale boxes back to full resolution.
        let sx = frame.width as f32 / w as f32;
        let sy = frame.height as f32 / h as f32;
        for b in &mut boxes {
            b.x = (b.x as f32 * sx) as u32;
            b.y = (b.y as f32 * sy) as u32;
            b.w = ((b.w as f32 * sx) as u32).max(1);
            b.h = ((b.h as f32 * sy) as u32).max(1);
        }

        MotionResult {
            boxes,
            motion_pct,
            calibrating: self.calibrating,
        }
    }

    fn find_components(&mut self) -> Vec<Rect> {
        let w = self.mw;
        let h = self.mh;
        let min_area = self.cfg.contour_area;
        self.visited.fill(0);
        let mut out = Vec::new();

        for start in 0..w * h {
            if self.dilated[start] == 0 || self.visited[start] != 0 {
                continue;
            }

            self.stack.clear();
            self.stack.push(start);
            self.visited[start] = 1;

            let mut area = 0u32;
            let mut min_x = w;
            let mut min_y = h;
            let mut max_x = 0usize;
            let mut max_y = 0usize;

            while let Some(idx) = self.stack.pop() {
                let x = idx % w;
                let y = idx / w;
                area += 1;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);

                let y0 = y.saturating_sub(1);
                let y1 = (y + 1).min(h - 1);
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(w - 1);

                for ny in y0..=y1 {
                    let row = ny * w;
                    for nx in x0..=x1 {
                        let ni = row + nx;
                        if self.dilated[ni] != 0 && self.visited[ni] == 0 {
                            self.visited[ni] = 1;
                            self.stack.push(ni);
                        }
                    }
                }
            }

            if area >= min_area {
                out.push(Rect::new(
                    min_x as u32,
                    min_y as u32,
                    (max_x - min_x + 1) as u32,
                    (max_y - min_y + 1) as u32,
                ));
            }
        }

        out
    }
}

/// Rasterize Frigate motion-mask polygons at motion resolution.
///
/// `true` means the pixel is ignored (Frigate masks set masked pixels to 0
/// before the background comparison). Coordinates are in the detect frame and
/// are scaled to `mw x mh`.
pub fn build_mask(
    entries: &[MaskEntry],
    frame_width: u32,
    frame_height: u32,
    mw: usize,
    mh: usize,
) -> Vec<bool> {
    let mut mask = vec![false; mw * mh];

    if entries.is_empty() || frame_width == 0 || frame_height == 0 || mw == 0 || mh == 0 {
        return mask;
    }

    let sx = mw as f64 / frame_width as f64;
    let sy = mh as f64 / frame_height as f64;
    let mut points = Vec::new();

    for entry in entries {
        points.clear();
        points.extend(entry.coords().into_iter().map(|(x, y)| (x * sx, y * sy)));
        rasterize_polygon(&points, mw, mh, &mut mask);
    }

    mask
}

/// Scanline fill with the even-odd rule.
fn rasterize_polygon(points: &[(f64, f64)], mw: usize, mh: usize, mask: &mut [bool]) {
    if points.len() < 3 {
        return;
    }

    let mut xs = Vec::new();

    for y in 0..mh {
        let yc = y as f64 + 0.5;
        xs.clear();

        for i in 0..points.len() {
            let (x1, y1) = points[i];
            let (x2, y2) = points[(i + 1) % points.len()];

            if (y1 <= yc && y2 > yc) || (y2 <= yc && y1 > yc) {
                let t = (yc - y1) / (y2 - y1);
                xs.push(x1 + t * (x2 - x1));
            }
        }

        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

        for pair in xs.chunks_exact(2) {
            if pair[1] < 0.0 || pair[0] > (mw - 1) as f64 {
                continue;
            }

            let start = pair[0].max(0.0).ceil() as usize;
            let end = pair[1].min((mw - 1) as f64).floor() as usize;

            if start > end || start >= mw {
                continue;
            }

            let row = y * mw;
            for pixel in mask.iter_mut().skip(row + start).take(end - start + 1) {
                *pixel = true;
            }
        }
    }
}

/// Area-average downscale of the luma plane by an integer factor.
///
/// The caller guarantees `mw * factor <= src_w` and `mh * factor <= src_h`
/// because both dimensions are derived by integer division.
fn downscale_luma(src: &[u8], src_w: usize, factor: usize, mw: usize, mh: usize, dst: &mut [u8]) {
    let inv = 1.0f32 / (factor * factor) as f32;

    for my in 0..mh {
        let sy = my * factor;
        let dst_row = my * mw;

        for mx in 0..mw {
            let sx = mx * factor;
            let mut sum = 0u32;

            if factor == 4 {
                // Common case (1080p/720p -> 180p): unroll and divide by 16
                // with a shift instead of float multiplication.
                for y in 0..4 {
                    let start = (sy + y) * src_w + sx;
                    let row = &src[start..start + 4];
                    sum += row[0] as u32 + row[1] as u32 + row[2] as u32 + row[3] as u32;
                }
                dst[dst_row + mx] = (sum >> 4) as u8;
            } else {
                for y in 0..factor {
                    let start = (sy + y) * src_w + sx;
                    let row = &src[start..start + factor];
                    sum += row.iter().map(|&value| value as u32).sum::<u32>();
                }
                dst[dst_row + mx] = (sum as f32 * inv) as u8;
            }
        }
    }
}

/// 3x3 dilation. Values are 0/1, so max is a bitwise OR.
fn dilate_3x3(src: &[u8], dst: &mut [u8], w: usize, h: usize) {
    if w == 0 || h == 0 {
        return;
    }

    for y in 0..h {
        let y0 = y.saturating_sub(1);
        let y1 = (y + 1).min(h - 1);
        let r0 = &src[y0 * w..y0 * w + w];
        let r1 = &src[y * w..y * w + w];
        let r2 = &src[y1 * w..y1 * w + w];
        let out = &mut dst[y * w..y * w + w];

        if w == 1 {
            out[0] = r0[0] | r1[0] | r2[0];
            continue;
        }

        out[0] = dilate_pixel(r0, r1, r2, 0, w);
        out[w - 1] = dilate_pixel(r0, r1, r2, w - 1, w);

        let mut x = 1;
        while x + 16 < w {
            let value = load16(&r0[x - 1..])
                | load16(&r0[x..])
                | load16(&r0[x + 1..])
                | load16(&r1[x - 1..])
                | load16(&r1[x..])
                | load16(&r1[x + 1..])
                | load16(&r2[x - 1..])
                | load16(&r2[x..])
                | load16(&r2[x + 1..]);
            out[x..x + 16].copy_from_slice(&value.to_array());
            x += 16;
        }

        while x < w - 1 {
            out[x] = dilate_pixel(r0, r1, r2, x, w);
            x += 1;
        }
    }
}

fn dilate_pixel(row0: &[u8], row1: &[u8], row2: &[u8], x: usize, w: usize) -> u8 {
    let x0 = x.saturating_sub(1);
    let x1 = (x + 1).min(w - 1);

    row0[x0] | row0[x] | row0[x1] | row1[x0] | row1[x] | row1[x1] | row2[x0] | row2[x] | row2[x1]
}

fn load16(slice: &[u8]) -> u8x16 {
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&slice[..16]);
    u8x16::new(bytes)
}

/// Scalar reference for [`dilate_3x3`] (tests / small frames).
#[cfg(test)]
fn dilate_3x3_scalar(src: &[u8], dst: &mut [u8], w: usize, h: usize) {
    for y in 0..h {
        let y0 = y.saturating_sub(1);
        let y1 = (y + 1).min(h - 1);

        for x in 0..w {
            let x0 = x.saturating_sub(1);
            let x1 = (x + 1).min(w - 1);
            let mut value = 0u8;

            for yy in y0..=y1 {
                for xx in x0..=x1 {
                    value |= src[yy * w + xx];
                }
            }

            dst[y * w + x] = value;
        }
    }
}

/// Absolute difference + threshold, eight pixels per iteration.
fn diff_threshold(blurred: &[u8], avg: &[f32], binary: &mut [u8], threshold: f32) -> u32 {
    let n = blurred.len().min(avg.len()).min(binary.len());
    let threshold_value = threshold;
    let threshold = f32x8::splat(threshold);
    let mut changed = 0u32;
    let mut i = 0;

    while i + 8 <= n {
        let mut pixels = [0.0f32; 8];
        for (offset, value) in pixels.iter_mut().enumerate() {
            *value = blurred[i + offset] as f32;
        }

        let current = f32x8::from(pixels);
        let background = f32x8::from(<[f32; 8]>::try_from(&avg[i..i + 8]).expect("8 values"));
        let hits = (current - background).abs().cmp_gt(threshold).move_mask();

        for offset in 0..8 {
            let hit = ((hits >> offset) & 1) as u8;
            binary[i + offset] = hit;
            changed += hit as u32;
        }

        i += 8;
    }

    while i < n {
        let hit = ((blurred[i] as f32 - avg[i]).abs() > threshold_value) as u8;
        binary[i] = hit;
        changed += hit as u32;
        i += 1;
    }

    changed
}

/// Scalar reference for [`diff_threshold`] (benchmark A/B).
fn diff_threshold_scalar(blurred: &[u8], avg: &[f32], binary: &mut [u8], threshold: f32) -> u32 {
    let mut changed = 0u32;

    for i in 0..blurred.len().min(avg.len()).min(binary.len()) {
        let hit = ((blurred[i] as f32 - avg[i]).abs() > threshold) as u8;
        binary[i] = hit;
        changed += hit as u32;
    }

    changed
}

/// `avg = avg * (1 - alpha) + cur * alpha` (SIMD).
fn update_average(avg: &mut [f32], cur: &[u8], alpha: f32) {
    let n = avg.len().min(cur.len());
    let alpha_vector = f32x8::splat(alpha);
    let beta_vector = f32x8::splat(1.0 - alpha);
    let mut i = 0;

    while i + 8 <= n {
        let mut pixels = [0.0f32; 8];
        for (offset, value) in pixels.iter_mut().enumerate() {
            *value = cur[i + offset] as f32;
        }

        let background = f32x8::from(<[f32; 8]>::try_from(&avg[i..i + 8]).expect("8 values"));
        let updated = background * beta_vector + f32x8::from(pixels) * alpha_vector;
        avg[i..i + 8].copy_from_slice(&updated.to_array());
        i += 8;
    }

    while i < n {
        avg[i] = avg[i] * (1.0 - alpha) + cur[i] as f32 * alpha;
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strazh_core::PixelFormat;

    fn frame_with_square(
        width: u32,
        height: u32,
        square: Option<(u32, u32, u32, u32)>,
        pts: i64,
    ) -> Frame {
        let pixels = (width * height) as usize;
        let mut data = vec![128u8; pixels * 3 / 2];
        data[..pixels].fill(50);

        if let Some((x0, y0, w, h)) = square {
            for y in y0..(y0 + h).min(height) {
                for x in x0..(x0 + w).min(width) {
                    data[(y * width + x) as usize] = 220;
                }
            }
        }

        Frame::new(width, height, PixelFormat::Yuv420p, pts, data).unwrap()
    }

    fn detector() -> MotionDetector {
        MotionDetector::new(
            320,
            240,
            MotionConfig {
                threshold: 25,
                contour_area: 20,
                frame_height: 60, // factor 4 -> 80x60 motion frame
                frame_alpha: 0.05,
                ..MotionConfig::default()
            },
        )
    }

    #[test]
    fn calibration_needs_minimum_frames() {
        let mut d = MotionDetector::new(
            320,
            240,
            MotionConfig {
                frame_height: 60,
                calibration_frames: 3,
                ..MotionConfig::default()
            },
        );

        let black = || {
            let pixels = (320 * 240) as usize;
            Frame::new(320, 240, PixelFormat::Yuv420p, 0, vec![0u8; pixels * 3 / 2]).unwrap()
        };

        assert!(d.detect(&black()).calibrating);
        assert!(d.detect(&black()).calibrating);
        assert!(!d.detect(&black()).calibrating);
    }

    #[test]
    fn lightning_guard_recalibrates_and_drops_boxes() {
        let mut d = detector();
        for pts in 0..20 {
            d.detect(&frame_with_square(320, 240, None, pts));
        }
        assert!(!d.is_calibrating());

        // 90% of the frame changes at once: lighting switch / IR cut.
        let result = d.detect(&frame_with_square(320, 240, Some((0, 0, 320, 216)), 21));

        assert!(result.calibrating);
        assert!(result.boxes.is_empty());
        assert!(result.motion_pct > 0.8);
    }

    #[test]
    fn dilate_matches_scalar() {
        let width = 21;
        let height = 7;
        let mut src = vec![0u8; width * height];
        for (index, value) in src.iter_mut().enumerate() {
            if index % 5 == 0 || index % 11 == 0 {
                *value = 1;
            }
        }

        let mut fast = vec![0u8; width * height];
        let mut slow = vec![0u8; width * height];
        dilate_3x3(&src, &mut fast, width, height);
        dilate_3x3_scalar(&src, &mut slow, width, height);

        assert_eq!(fast, slow);
    }

    #[test]
    fn downscale_uses_integer_factor() {
        let d = detector();
        assert_eq!(d.factor, 4);
        assert_eq!((d.mw, d.mh), (80, 60));
    }

    #[test]
    fn downscale_matches_reference() {
        let src: Vec<u8> = (0..8 * 8).map(|value| (value * 3) as u8).collect();
        let mut dst = vec![0u8; 4 * 4];
        downscale_luma(&src, 8, 2, 4, 4, &mut dst);

        for my in 0..4 {
            for mx in 0..4 {
                let mut sum = 0u32;
                for y in 0..2 {
                    for x in 0..2 {
                        sum += src[(my * 2 + y) * 8 + mx * 2 + x] as u32;
                    }
                }
                assert_eq!(dst[my * 4 + mx], (sum / 4) as u8);
            }
        }
    }

    #[test]
    fn diff_threshold_matches_scalar() {
        let blurred: Vec<u8> = (0..19).map(|value| (value * 7) as u8).collect();
        let avg: Vec<f32> = (0..19).map(|value| (value * 6) as f32).collect();
        let mut binary = vec![0u8; 19];

        let changed = diff_threshold(&blurred, &avg, &mut binary, 10.0);

        let mut expected = vec![0u8; 19];
        let mut expected_changed = 0u32;
        for i in 0..19 {
            let hit = ((blurred[i] as f32 - avg[i]).abs() > 10.0) as u8;
            expected[i] = hit;
            expected_changed += hit as u32;
        }

        assert_eq!(binary, expected);
        assert_eq!(changed, expected_changed);

        let mut scalar_binary = vec![0u8; 19];
        let scalar_changed = diff_threshold_scalar(&blurred, &avg, &mut scalar_binary, 10.0);
        assert_eq!(binary, scalar_binary);
        assert_eq!(changed, scalar_changed);
    }

    #[test]
    fn average_update_matches_scalar() {
        let mut avg: Vec<f32> = (0..19).map(|value| value as f32).collect();
        let current: Vec<u8> = (0..19).map(|value| (value * 5) as u8).collect();
        let mut expected = avg.clone();

        update_average(&mut avg, &current, 0.2);

        for i in 0..19 {
            expected[i] = expected[i] * 0.8 + current[i] as f32 * 0.2;
        }

        for (actual, want) in avg.iter().zip(&expected) {
            assert!((actual - want).abs() < 1e-4, "{actual} != {want}");
        }
    }

    #[test]
    fn static_scene_has_no_motion_after_calibration() {
        let mut d = detector();
        for i in 0..40 {
            let f = frame_with_square(320, 240, None, i);
            d.detect(&f);
        }
        assert!(!d.is_calibrating());

        let f = frame_with_square(320, 240, None, 41);
        let result = d.detect(&f);
        assert!(result.boxes.is_empty(), "boxes: {:?}", result.boxes);
    }

    #[test]
    fn moving_square_is_detected() {
        let mut d = detector();
        for i in 0..40 {
            let f = frame_with_square(320, 240, None, i);
            d.detect(&f);
        }

        let f = frame_with_square(320, 240, Some((120, 80, 40, 40)), 41);
        let result = d.detect(&f);
        assert!(!result.boxes.is_empty(), "expected a motion box");
        let b = result.boxes[0];
        assert!(b.w >= 20 && b.h >= 20, "box too small: {:?}", b);
        assert!(b.x >= 80 && b.x <= 160, "unexpected x: {}", b.x);
        assert!(b.y >= 40 && b.y <= 120, "unexpected y: {}", b.y);
    }

    #[test]
    fn masked_region_is_ignored() {
        let mut d = detector();
        // Ignore the whole left half at motion resolution (40x60 pixels).
        let mut mask = vec![false; d.mw * d.mh];
        for y in 0..d.mh {
            for x in 0..d.mw / 2 {
                mask[y * d.mw + x] = true;
            }
        }
        d.set_mask(mask);

        for i in 0..40 {
            let f = frame_with_square(320, 240, None, i);
            d.detect(&f);
        }

        // Square at full-res x=20..60 maps to motion x=5..15, inside the mask.
        let f = frame_with_square(320, 240, Some((20, 80, 40, 40)), 41);
        let result = d.detect(&f);
        assert!(result.boxes.is_empty(), "masked box: {:?}", result.boxes);
    }

    #[test]
    fn mask_scales_and_fills_left_half() {
        let entry = MaskEntry::String("0,0,640,0,640,720,0,720".into());
        let mask = build_mask(&[entry], 1280, 720, 320, 180);

        assert_eq!(mask.len(), 320 * 180);
        assert!(mask[0], "top-left should be masked");
        assert!(mask[90 * 320 + 100], "left half should be masked");
        assert!(!mask[90 * 320 + 200], "right half should not be masked");
    }

    #[test]
    fn full_frame_mask_covers_everything() {
        let entry = MaskEntry::Coords(vec![0.0, 0.0, 1280.0, 0.0, 1280.0, 720.0, 0.0, 720.0]);
        let mask = build_mask(&[entry], 1280, 720, 320, 180);
        assert!(mask.iter().all(|value| *value));
    }

    #[test]
    fn empty_mask_is_empty() {
        let mask = build_mask(&[], 1280, 720, 320, 180);
        assert!(mask.iter().all(|value| !*value));
    }

    #[test]
    fn set_mask_from_config_ignores_region() {
        let mut d = detector();
        // Left half of the 320x240 detect frame, scaled to the 80x60 motion frame.
        d.set_mask_from_config(
            &[MaskEntry::String("0,0,160,0,160,240,0,240".into())],
            320,
            240,
        );

        for i in 0..40 {
            let f = frame_with_square(320, 240, None, i);
            d.detect(&f);
        }

        let f = frame_with_square(320, 240, Some((20, 80, 40, 40)), 41);
        let result = d.detect(&f);
        assert!(result.boxes.is_empty(), "masked box: {:?}", result.boxes);
    }
}
