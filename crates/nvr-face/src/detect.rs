//! YuNet face detector input/output handling.
//!
//! YuNet (OpenCV `FaceDetectorYN`) takes a letterboxed BGR float tensor with
//! mean `(104, 117, 123)` and returns one row per candidate:
//! `x, y, w, h, 5 × (x, y), score`.

use nvr_core::Rect;

pub const YUNET_SIZE: u32 = 640;

/// Mean subtracted by OpenCV's `blobFromImage` for YuNet, in BGR order.
const YUNET_MEAN: [f32; 3] = [104.0, 117.0, 123.0];

#[derive(Debug, Clone, PartialEq)]
pub struct FaceDetection {
    pub rect: Rect,
    pub score: f32,
    /// Eyes, nose tip and mouth corners in image coordinates.
    pub landmarks: [(f32, f32); 5],
}

#[derive(Debug, Clone)]
pub struct YunetInput {
    /// NCHW `1 × 3 × 640 × 640` float tensor.
    pub data: Vec<f32>,
    /// Scale applied to the source image before padding.
    pub scale: f32,
    pub pad_x: u32,
    pub pad_y: u32,
}

/// Letterbox `rgb` to 640×640 and convert to the YuNet input tensor.
pub fn prepare_yunet_input(rgb: &[u8], width: u32, height: u32) -> YunetInput {
    let mut data = vec![0.0f32; (3 * YUNET_SIZE * YUNET_SIZE) as usize];

    if width == 0 || height == 0 || rgb.len() < (width * height * 3) as usize {
        return YunetInput {
            data,
            scale: 1.0,
            pad_x: 0,
            pad_y: 0,
        };
    }

    let scale = (YUNET_SIZE as f32 / width as f32).min(YUNET_SIZE as f32 / height as f32);
    let resized_width = ((width as f32 * scale).round() as u32).max(1);
    let resized_height = ((height as f32 * scale).round() as u32).max(1);
    let pad_x = (YUNET_SIZE - resized_width) / 2;
    let pad_y = (YUNET_SIZE - resized_height) / 2;

    let resized = resize_rgb(rgb, width, height, resized_width, resized_height);
    let plane = (YUNET_SIZE * YUNET_SIZE) as usize;

    for y in 0..resized_height {
        for x in 0..resized_width {
            let source = ((y * resized_width + x) * 3) as usize;
            let target = ((y + pad_y) * YUNET_SIZE + (x + pad_x)) as usize;

            // RGB source → BGR tensor, mean subtraction per channel.
            let blue = resized[source + 2] as f32 - YUNET_MEAN[0];
            let green = resized[source + 1] as f32 - YUNET_MEAN[1];
            let red = resized[source] as f32 - YUNET_MEAN[2];

            data[target] = blue;
            data[plane + target] = green;
            data[2 * plane + target] = red;
        }
    }

    YunetInput {
        data,
        scale,
        pad_x,
        pad_y,
    }
}

/// Parse YuNet rows back into image coordinates.
#[allow(clippy::too_many_arguments)]
pub fn parse_yunet(
    data: &[f32],
    rows: usize,
    scale: f32,
    pad_x: u32,
    pad_y: u32,
    threshold: f32,
    min_area: u32,
    image_width: u32,
    image_height: u32,
) -> Vec<FaceDetection> {
    const STRIDE: usize = 15;
    let mut detections = Vec::new();

    if scale <= 0.0 {
        return detections;
    }

    for row in 0..rows {
        let offset = row * STRIDE;
        if offset + STRIDE > data.len() {
            break;
        }

        let score = data[offset + 14];
        if !score.is_finite() || score < threshold {
            continue;
        }

        let x = (data[offset] - pad_x as f32) / scale;
        let y = (data[offset + 1] - pad_y as f32) / scale;
        let w = data[offset + 2] / scale;
        let h = data[offset + 3] / scale;

        if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) {
            continue;
        }
        if w < 1.0 || h < 1.0 {
            continue;
        }

        let x1 = x.clamp(0.0, image_width as f32);
        let y1 = y.clamp(0.0, image_height as f32);
        let x2 = (x + w).clamp(0.0, image_width as f32);
        let y2 = (y + h).clamp(0.0, image_height as f32);

        let rect = Rect::new(
            x1.round() as u32,
            y1.round() as u32,
            (x2 - x1).max(1.0).round() as u32,
            (y2 - y1).max(1.0).round() as u32,
        );

        if rect.area() < min_area as u64 {
            continue;
        }

        let mut raw = [(0.0f32, 0.0f32); 5];
        for (index, landmark) in raw.iter_mut().enumerate() {
            let lx = (data[offset + 4 + index * 2] - pad_x as f32) / scale;
            let ly = (data[offset + 5 + index * 2] - pad_y as f32) / scale;
            *landmark = (
                lx.clamp(0.0, image_width as f32),
                ly.clamp(0.0, image_height as f32),
            );
        }

        // YuNet returns (right eye, left eye, nose, right mouth, left mouth);
        // the ArcFace template expects pairs ordered left-to-right in image
        // coordinates, so sort each pair by x.
        let (eye_a, eye_b) = if raw[0].0 <= raw[1].0 {
            (raw[0], raw[1])
        } else {
            (raw[1], raw[0])
        };
        let (mouth_a, mouth_b) = if raw[3].0 <= raw[4].0 {
            (raw[3], raw[4])
        } else {
            (raw[4], raw[3])
        };
        let landmarks = [eye_a, eye_b, raw[2], mouth_a, mouth_b];

        detections.push(FaceDetection {
            rect,
            score,
            landmarks,
        });
    }

    detections
}

fn resize_rgb(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterboxes_wide_image() {
        let rgb = vec![255u8; 1280 * 720 * 3];
        let input = prepare_yunet_input(&rgb, 1280, 720);

        assert_eq!(input.data.len(), 3 * 640 * 640);
        assert!((input.scale - 0.5).abs() < 1e-6);
        assert_eq!(input.pad_x, 0);
        assert_eq!(input.pad_y, 140);

        // White pixel: B=255-104, G=255-117, R=255-123.
        let plane = 640 * 640;
        let center = (320 * 640 + 320) as usize;
        assert_eq!(input.data[center], 151.0);
        assert_eq!(input.data[plane + center], 138.0);
        assert_eq!(input.data[2 * plane + center], 132.0);
    }

    #[test]
    fn parses_and_filters_detections() {
        let mut data = vec![0.0f32; 15 * 3];
        // Kept: x=100, y=100, w=100, h=100, score 0.9.
        data[0..4].copy_from_slice(&[100.0, 100.0, 100.0, 100.0]);
        data[14] = 0.9;
        // Dropped: low score.
        data[15..19].copy_from_slice(&[10.0, 10.0, 100.0, 100.0]);
        data[29] = 0.1;
        // Dropped: too small.
        data[30..34].copy_from_slice(&[10.0, 10.0, 10.0, 10.0]);
        data[44] = 0.95;

        let detections = parse_yunet(&data, 3, 1.0, 0, 0, 0.7, 750, 640, 640);

        assert_eq!(detections.len(), 1);
        assert_eq!(detections[0].rect, Rect::new(100, 100, 100, 100));
        assert!((detections[0].score - 0.9).abs() < 1e-6);
    }

    #[test]
    fn sorts_landmark_pairs_left_to_right() {
        let mut data = vec![0.0f32; 15];
        data[0..4].copy_from_slice(&[0.0, 0.0, 100.0, 100.0]);
        // Right eye at x=70, left eye at x=30; right mouth 80, left mouth 40.
        data[4..14].copy_from_slice(&[70.0, 20.0, 30.0, 20.0, 50.0, 50.0, 80.0, 80.0, 40.0, 80.0]);
        data[14] = 0.9;

        let detections = parse_yunet(&data, 1, 1.0, 0, 0, 0.7, 750, 640, 640);
        let landmarks = detections[0].landmarks;

        assert_eq!(landmarks[0].0, 30.0);
        assert_eq!(landmarks[1].0, 70.0);
        assert_eq!(landmarks[2], (50.0, 50.0));
        assert_eq!(landmarks[3].0, 40.0);
        assert_eq!(landmarks[4].0, 80.0);
    }

    #[test]
    fn maps_padded_coordinates_back() {
        let mut data = vec![0.0f32; 15];
        // Input coords: x=100, y=240, w=200, h=200; scale 0.5, pad_y 140.
        data[0..4].copy_from_slice(&[100.0, 240.0, 200.0, 200.0]);
        data[14] = 0.8;

        let detections = parse_yunet(&data, 1, 0.5, 0, 140, 0.5, 750, 1280, 720);

        assert_eq!(detections.len(), 1);
        assert_eq!(detections[0].rect, Rect::new(200, 200, 400, 400));
    }
}
