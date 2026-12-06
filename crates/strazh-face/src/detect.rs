//! YuNet face detector input/output handling.
//!
//! The model used by OpenCV `FaceDetectorYN` (and Frigate) has 12 outputs:
//! `cls`, `obj`, `bbox` and `kps` for strides 8, 16 and 32 on a 640×640
//! letterboxed BGR tensor with mean `(104, 117, 123)`.
//!
//! Each cell has one anchor. Decoding follows OpenCV:
//! `score = sqrt(cls * obj)`, `cx = (col + dx) * stride`,
//! `w = exp(dw) * stride`.

use strazh_core::Rect;

pub const YUNET_SIZE: u32 = 640;
/// OpenCV's NMS threshold for YuNet.
pub const YUNET_NMS_IOU: f32 = 0.3;

/// Mean subtracted by OpenCV's `blobFromImage` for YuNet, in BGR order.
const YUNET_MEAN: [f32; 3] = [104.0, 117.0, 123.0];
const STRIDES: [u32; 3] = [8, 16, 32];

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

/// The 12 model outputs, one slice per stride in `STRIDES` order.
#[derive(Debug, Clone, Copy)]
pub struct YunetHeads<'a> {
    pub cls: [&'a [f32]; 3],
    pub obj: [&'a [f32]; 3],
    pub bbox: [&'a [f32]; 3],
    pub kps: [&'a [f32]; 3],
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

/// Decode YuNet heads into image-space detections and apply NMS.
#[allow(clippy::too_many_arguments)]
pub fn parse_yunet(
    heads: &YunetHeads<'_>,
    scale: f32,
    pad_x: u32,
    pad_y: u32,
    threshold: f32,
    min_area: u32,
    image_width: u32,
    image_height: u32,
    nms_iou: f32,
) -> Vec<FaceDetection> {
    let mut detections = Vec::new();

    if scale <= 0.0 {
        return detections;
    }

    for (head, stride) in STRIDES.iter().enumerate() {
        let stride = *stride;
        let columns = (YUNET_SIZE / stride) as usize;
        let count = columns * columns;

        if heads.cls[head].len() < count
            || heads.obj[head].len() < count
            || heads.bbox[head].len() < count * 4
            || heads.kps[head].len() < count * 10
        {
            continue;
        }

        for index in 0..count {
            let class_score = heads.cls[head][index];
            let object_score = heads.obj[head][index];
            let score = (class_score * object_score).max(0.0).sqrt();

            if !score.is_finite() || score < threshold {
                continue;
            }

            let row = (index / columns) as f32;
            let column = (index % columns) as f32;
            let offset = index * 4;

            let cx = (column + heads.bbox[head][offset]) * stride as f32;
            let cy = (row + heads.bbox[head][offset + 1]) * stride as f32;
            let box_width = heads.bbox[head][offset + 2].exp() * stride as f32;
            let box_height = heads.bbox[head][offset + 3].exp() * stride as f32;

            let x = (cx - box_width / 2.0 - pad_x as f32) / scale;
            let y = (cy - box_height / 2.0 - pad_y as f32) / scale;
            let w = box_width / scale;
            let h = box_height / scale;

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

            let landmark_offset = index * 10;
            let mut raw = [(0.0f32, 0.0f32); 5];

            for (point, landmark) in raw.iter_mut().enumerate() {
                let lx = (column + heads.kps[head][landmark_offset + point * 2]) * stride as f32;
                let ly = (row + heads.kps[head][landmark_offset + point * 2 + 1]) * stride as f32;
                *landmark = (
                    ((lx - pad_x as f32) / scale).clamp(0.0, image_width as f32),
                    ((ly - pad_y as f32) / scale).clamp(0.0, image_height as f32),
                );
            }

            // YuNet returns (right eye, left eye, nose, right mouth, left
            // mouth); the ArcFace template wants pairs ordered left-to-right
            // in image coordinates.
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

            detections.push(FaceDetection {
                rect,
                score,
                landmarks: [eye_a, eye_b, raw[2], mouth_a, mouth_b],
            });
        }
    }

    nms(&mut detections, nms_iou);
    detections
}

fn nms(detections: &mut Vec<FaceDetection>, iou_threshold: f32) {
    detections.sort_by(|left, right| right.score.total_cmp(&left.score));

    let mut kept: Vec<FaceDetection> = Vec::with_capacity(detections.len());

    for detection in detections.drain(..) {
        if kept
            .iter()
            .all(|other| iou(&other.rect, &detection.rect) <= iou_threshold)
        {
            kept.push(detection);
        }
    }

    *detections = kept;
}

fn iou(left: &Rect, right: &Rect) -> f32 {
    let x1 = left.x.max(right.x);
    let y1 = left.y.max(right.y);
    let x2 = left.right().min(right.right());
    let y2 = left.bottom().min(right.bottom());

    if x2 <= x1 || y2 <= y1 {
        return 0.0;
    }

    let intersection = ((x2 - x1) as u64 * (y2 - y1) as u64) as f32;
    let union = left.area() as f32 + right.area() as f32 - intersection;

    if union <= 0.0 {
        0.0
    } else {
        intersection / union
    }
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

    fn zeros(len: usize) -> Vec<f32> {
        vec![0.0; len]
    }

    fn heads<'a>(
        cls: &'a [f32],
        obj: &'a [f32],
        bbox: &'a [f32],
        kps: &'a [f32],
        empty: &'a [Vec<f32>; 8],
    ) -> YunetHeads<'a> {
        YunetHeads {
            cls: [cls, &empty[0], &empty[1]],
            obj: [obj, &empty[2], &empty[3]],
            bbox: [bbox, &empty[4], &empty[5]],
            kps: [kps, &empty[6], &empty[7]],
        }
    }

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
    fn decodes_one_cell_and_filters_small_faces() {
        let mut cls = zeros(6400);
        let mut obj = zeros(6400);
        let mut bbox = zeros(6400 * 4);
        let kps = zeros(6400 * 10);

        // Cell (row 5, col 5), stride 8: center (40,40), 80×80 box.
        let index = 5 * 80 + 5;
        cls[index] = 0.81;
        obj[index] = 0.81;
        bbox[index * 4..index * 4 + 4].copy_from_slice(&[0.0, 0.0, 10.0f32.ln(), 10.0f32.ln()]);

        // Second detection below min_area (8×8).
        let small = index + 1;
        cls[small] = 0.81;
        obj[small] = 0.81;
        bbox[small * 4..small * 4 + 4].copy_from_slice(&[0.0, 0.0, 0.0, 0.0]);

        let empty = [
            zeros(1600),
            zeros(400),
            zeros(1600),
            zeros(400),
            zeros(1600 * 4),
            zeros(400 * 4),
            zeros(1600 * 10),
            zeros(400 * 10),
        ];
        let heads = heads(&cls, &obj, &bbox, &kps, &empty);

        let detections = parse_yunet(&heads, 1.0, 0, 0, 0.7, 750, 640, 640, YUNET_NMS_IOU);

        assert_eq!(detections.len(), 1);
        assert_eq!(detections[0].rect, Rect::new(0, 0, 80, 80));
        assert!((detections[0].score - 0.81).abs() < 1e-5);
    }

    #[test]
    fn suppresses_overlapping_boxes() {
        let mut cls = zeros(6400);
        let mut obj = zeros(6400);
        let mut bbox = zeros(6400 * 4);
        let kps = zeros(6400 * 10);

        let first = 5 * 80 + 5;
        let second = 5 * 80 + 6;

        for index in [first, second] {
            cls[index] = 0.81;
            obj[index] = 0.81;
            bbox[index * 4..index * 4 + 4].copy_from_slice(&[0.0, 0.0, 10.0f32.ln(), 10.0f32.ln()]);
        }
        cls[second] = 0.64;

        let empty = [
            zeros(1600),
            zeros(400),
            zeros(1600),
            zeros(400),
            zeros(1600 * 4),
            zeros(400 * 4),
            zeros(1600 * 10),
            zeros(400 * 10),
        ];
        let heads = heads(&cls, &obj, &bbox, &kps, &empty);

        let detections = parse_yunet(&heads, 1.0, 0, 0, 0.7, 750, 640, 640, YUNET_NMS_IOU);

        assert_eq!(detections.len(), 1);
        assert!((detections[0].score - 0.81).abs() < 1e-5);
    }

    #[test]
    fn maps_padded_coordinates_back() {
        let mut cls = zeros(6400);
        let mut obj = zeros(6400);
        let mut bbox = zeros(6400 * 4);
        let kps = zeros(6400 * 10);

        // stride 8, cell (row 30, col 12): center x=100, y=240 in input.
        let index = 30 * 80 + 12;
        cls[index] = 0.81;
        obj[index] = 0.81;
        bbox[index * 4..index * 4 + 4].copy_from_slice(&[
            (200.0 / 8.0) - 12.0,
            (340.0 / 8.0) - 30.0,
            (200.0f32 / 8.0).ln(),
            (200.0f32 / 8.0).ln(),
        ]);

        let empty = [
            zeros(1600),
            zeros(400),
            zeros(1600),
            zeros(400),
            zeros(1600 * 4),
            zeros(400 * 4),
            zeros(1600 * 10),
            zeros(400 * 10),
        ];
        let heads = heads(&cls, &obj, &bbox, &kps, &empty);

        // scale 0.5, pad_y 140: input (100,240) → image (200,200).
        let detections = parse_yunet(&heads, 0.5, 0, 140, 0.5, 750, 1280, 720, YUNET_NMS_IOU);

        assert_eq!(detections.len(), 1);
        assert_eq!(detections[0].rect, Rect::new(200, 200, 400, 400));
    }

    #[test]
    fn sorts_landmark_pairs_left_to_right() {
        let mut cls = zeros(6400);
        let mut obj = zeros(6400);
        let bbox = zeros(6400 * 4);
        let mut kps = zeros(6400 * 10);

        let index = 5 * 80 + 5;
        cls[index] = 0.81;
        obj[index] = 0.81;
        // Offsets relative to cell: eyes at x 70/30, mouth at 80/40.
        kps[index * 10..index * 10 + 10]
            .copy_from_slice(&[70.0, 20.0, 30.0, 20.0, 50.0, 50.0, 80.0, 80.0, 40.0, 80.0]);

        let empty = [
            zeros(1600),
            zeros(400),
            zeros(1600),
            zeros(400),
            zeros(1600 * 4),
            zeros(400 * 4),
            zeros(1600 * 10),
            zeros(400 * 10),
        ];
        let heads = heads(&cls, &obj, &bbox, &kps, &empty);

        let detections = parse_yunet(&heads, 1.0, 0, 0, 0.7, 0, 640, 640, YUNET_NMS_IOU);
        let landmarks = detections[0].landmarks;

        assert!(landmarks[0].0 < landmarks[1].0);
        assert!(landmarks[3].0 < landmarks[4].0);
        assert_eq!(landmarks[2], ((5.0 + 50.0) * 8.0, (5.0 + 50.0) * 8.0));
    }
}
