//! Pure-Rust image helpers for LPR (letterbox, resize, box mapping).

/// Detected plate box in source-image pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlateBox {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub score: f32,
}

impl PlateBox {
    pub fn width(&self) -> f32 {
        self.x2 - self.x1
    }

    pub fn height(&self) -> f32 {
        self.y2 - self.y1
    }

    pub fn area(&self) -> f32 {
        self.width().max(0.0) * self.height().max(0.0)
    }
}

/// Bilinear resize of an interleaved RGB image.
pub fn resize_rgb(src: &[u8], src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> Vec<u8> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Vec::new();
    }
    let mut dst = vec![0u8; dst_w * dst_h * 3];
    let x_scale = src_w as f32 / dst_w as f32;
    let y_scale = src_h as f32 / dst_h as f32;

    for y in 0..dst_h {
        let sy = ((y as f32 + 0.5) * y_scale - 0.5).max(0.0);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = sy - y0 as f32;

        for x in 0..dst_w {
            let sx = ((x as f32 + 0.5) * x_scale - 0.5).max(0.0);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = sx - x0 as f32;

            for channel in 0..3 {
                let p00 = src[(y0 * src_w + x0) * 3 + channel] as f32;
                let p01 = src[(y0 * src_w + x1) * 3 + channel] as f32;
                let p10 = src[(y1 * src_w + x0) * 3 + channel] as f32;
                let p11 = src[(y1 * src_w + x1) * 3 + channel] as f32;
                let top = p00 * (1.0 - wx) + p01 * wx;
                let bottom = p10 * (1.0 - wx) + p11 * wx;
                dst[(y * dst_w + x) * 3 + channel] =
                    (top * (1.0 - wy) + bottom * wy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

/// Letterbox an RGB image into a square `size × size` canvas, preserving
/// aspect ratio (the same preprocessing Frigate uses for the YOLOv9 plate
/// detector). Returns the normalized CHW float tensor and the geometry needed
/// to map boxes back to source pixels.
pub fn letterbox_rgb(src: &[u8], src_w: usize, src_h: usize, size: usize) -> (Vec<f32>, Letterbox) {
    let geometry = Letterbox::new(src_w, src_h, size);
    let resized = resize_rgb(src, src_w, src_h, geometry.resized_w, geometry.resized_h);

    let mut tensor = vec![0.0f32; size * size * 3];
    for y in 0..geometry.resized_h {
        for x in 0..geometry.resized_w {
            let src_idx = (y * geometry.resized_w + x) * 3;
            let dst_x = x + geometry.offset_x;
            let dst_y = y + geometry.offset_y;
            let dst_idx = (dst_y * size + dst_x) * 3;
            for channel in 0..3 {
                tensor[dst_idx + channel] = resized[src_idx + channel] as f32 / 255.0;
            }
        }
    }
    (tensor, geometry)
}

/// Geometry of the letterbox transform. Mirrors Frigate's
/// `_detect_license_plate` (scale/offset and 5% box expansion).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Letterbox {
    pub src_w: usize,
    pub src_h: usize,
    pub size: usize,
    pub resized_w: usize,
    pub resized_h: usize,
    pub offset_x: usize,
    pub offset_y: usize,
}

impl Letterbox {
    pub fn new(src_w: usize, src_h: usize, size: usize) -> Self {
        let (resized_w, resized_h) = if src_w > src_h {
            let h = ((src_h as f32 / src_w as f32 * size as f32) as usize / 4) * 4;
            (size, h.max(4))
        } else {
            let w = ((src_w as f32 / src_h as f32 * size as f32) as usize / 4) * 4;
            (w.max(4), size)
        };
        Self {
            src_w,
            src_h,
            size,
            resized_w,
            resized_h,
            offset_x: (size - resized_w) / 2,
            offset_y: (size - resized_h) / 2,
        }
    }

    /// Map a detector box (in letterbox pixel coordinates) back to the source
    /// image and expand it by 5%, like Frigate.
    pub fn map_box(&self, x1: f32, y1: f32, x2: f32, y2: f32, score: f32) -> PlateBox {
        let scale_x = self.src_w as f32 / self.resized_w as f32;
        let scale_y = self.src_h as f32 / self.resized_h as f32;
        let mut box_ = PlateBox {
            x1: (x1 - self.offset_x as f32) * scale_x,
            y1: (y1 - self.offset_y as f32) * scale_y,
            x2: (x2 - self.offset_x as f32) * scale_x,
            y2: (y2 - self.offset_y as f32) * scale_y,
            score,
        };
        let expansion_x = box_.width() * 0.05;
        let expansion_y = box_.height() * 0.05;
        box_.x1 = (box_.x1 - expansion_x).max(0.0);
        box_.y1 = (box_.y1 - expansion_y).max(0.0);
        box_.x2 = (box_.x2 + expansion_x).min(self.src_w as f32);
        box_.y2 = (box_.y2 + expansion_y).min(self.src_h as f32);
        box_
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox_square_keeps_geometry() {
        let g = Letterbox::new(640, 480, 256);
        assert_eq!(g.resized_w, 256);
        assert_eq!(g.resized_h, 192);
        assert_eq!(g.offset_x, 0);
        assert_eq!(g.offset_y, 32);
    }

    #[test]
    fn letterbox_wide_rounds_to_multiple_of_four() {
        let g = Letterbox::new(1280, 720, 256);
        assert_eq!(g.resized_w, 256);
        assert_eq!(g.resized_h, 144); // 720/1280*256 = 144
        assert_eq!(g.offset_y, 56);
    }

    #[test]
    fn map_box_scales_and_expands() {
        let g = Letterbox::new(640, 480, 256);
        let box_ = g.map_box(100.0, 80.0, 200.0, 120.0, 0.9);
        // scale = 2.5; expansion 5% of box
        assert!((box_.x1 - 237.5).abs() < 0.01);
        assert!((box_.x2 - 512.5).abs() < 0.01);
        assert!(box_.score == 0.9);
    }

    #[test]
    fn resize_keeps_channel_count() {
        let src = vec![255u8; 4 * 4 * 3];
        let dst = resize_rgb(&src, 4, 4, 8, 8);
        assert_eq!(dst.len(), 8 * 8 * 3);
        assert!(dst.iter().all(|v| *v == 255));
    }
}
