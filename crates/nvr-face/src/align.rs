//! Similarity alignment of a face onto the ArcFace 5-point template.
//!
//! `Similarity::estimate` solves `dst = a * src + b` in the complex plane,
//! which is exactly a uniform scale + rotation + translation — the transform
//! OpenCV's `estimateAffinePartial2D` returns for the same five points.

use crate::FaceError;

/// 5-point template used by ArcFace models, defined for a 112×112 crop.
pub const FACE_TEMPLATE: [(f32, f32); 5] = [
    (38.2946, 51.6963),
    (73.5318, 51.5014),
    (56.0252, 71.7366),
    (41.5493, 92.3655),
    (70.7299, 92.2041),
];

pub const TEMPLATE_SIZE: f32 = 112.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Similarity {
    /// Real part of the complex scale/rotation factor.
    pub a_re: f32,
    /// Imaginary part of the complex scale/rotation factor.
    pub a_im: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Similarity {
    /// Least-squares similarity transform mapping `src` onto `dst`.
    pub fn estimate(src: &[(f32, f32); 5], dst: &[(f32, f32); 5]) -> Option<Self> {
        let (src_mean_x, src_mean_y) = mean(src);
        let (dst_mean_x, dst_mean_y) = mean(dst);

        let mut numerator_re = 0.0;
        let mut numerator_im = 0.0;
        let mut denominator = 0.0;

        for ((src_x, src_y), (dst_x, dst_y)) in src.iter().zip(dst.iter()) {
            let src_x = src_x - src_mean_x;
            let src_y = src_y - src_mean_y;
            let dst_x = dst_x - dst_mean_x;
            let dst_y = dst_y - dst_mean_y;

            // dst * conj(src) = (dx + i dy)(sx - i sy)
            numerator_re += dst_x * src_x + dst_y * src_y;
            numerator_im += dst_y * src_x - dst_x * src_y;
            denominator += src_x * src_x + src_y * src_y;
        }

        if denominator < 1e-6 {
            return None;
        }

        let a_re = numerator_re / denominator;
        let a_im = numerator_im / denominator;

        if a_re.abs() < 1e-6 && a_im.abs() < 1e-6 {
            return None;
        }

        // b = mean(dst) - a * mean(src)
        let tx = dst_mean_x - (a_re * src_mean_x - a_im * src_mean_y);
        let ty = dst_mean_y - (a_im * src_mean_x + a_re * src_mean_y);

        Some(Self { a_re, a_im, tx, ty })
    }

    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a_re * x - self.a_im * y + self.tx,
            self.a_im * x + self.a_re * y + self.ty,
        )
    }

    fn invert(&self) -> Option<Self> {
        let determinant = self.a_re * self.a_re + self.a_im * self.a_im;
        if determinant < 1e-9 {
            return None;
        }

        let inv_re = self.a_re / determinant;
        let inv_im = -self.a_im / determinant;

        // src = A⁻¹(dst - t)
        let tx = -(inv_re * self.tx - inv_im * self.ty);
        let ty = -(inv_im * self.tx + inv_re * self.ty);

        Some(Self {
            a_re: inv_re,
            a_im: inv_im,
            tx,
            ty,
        })
    }
}

fn mean(points: &[(f32, f32); 5]) -> (f32, f32) {
    let count = points.len() as f32;
    let sum_x: f32 = points.iter().map(|(x, _)| x).sum();
    let sum_y: f32 = points.iter().map(|(_, y)| y).sum();
    (sum_x / count, sum_y / count)
}

/// Warp `src` (RGB24) into `dst_w × dst_h` using `transform` (src → dst).
pub fn warp_rgb(
    src: &[u8],
    src_width: u32,
    src_height: u32,
    transform: &Similarity,
    dst_width: u32,
    dst_height: u32,
) -> Vec<u8> {
    let mut dst = vec![0u8; (dst_width * dst_height * 3) as usize];

    if src_width == 0 || src_height == 0 || dst_width == 0 || dst_height == 0 {
        return dst;
    }

    let Some(inverse) = transform.invert() else {
        return dst;
    };

    for dy in 0..dst_height {
        for dx in 0..dst_width {
            // Pixel centers are at +0.5; bilinear sampling works on integer
            // pixel indices, so shift by half a pixel.
            let (sx, sy) = inverse.apply(dx as f32 + 0.5, dy as f32 + 0.5);
            let sample = bilinear(src, src_width, src_height, sx - 0.5, sy - 0.5);
            let offset = ((dy * dst_width + dx) * 3) as usize;
            dst[offset..offset + 3].copy_from_slice(&sample);
        }
    }

    dst
}

fn bilinear(src: &[u8], width: u32, height: u32, x: f32, y: f32) -> [u8; 3] {
    let x = x.clamp(0.0, (width - 1) as f32);
    let y = y.clamp(0.0, (height - 1) as f32);

    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;

    let mut pixel = [0u8; 3];

    for channel in 0..3 {
        let p00 = src[((y0 * width + x0) * 3) as usize + channel] as f32;
        let p10 = src[((y0 * width + x1) * 3) as usize + channel] as f32;
        let p01 = src[((y1 * width + x0) * 3) as usize + channel] as f32;
        let p11 = src[((y1 * width + x1) * 3) as usize + channel] as f32;

        let top = p00 + (p10 - p00) * fx;
        let bottom = p01 + (p11 - p01) * fx;
        pixel[channel] = (top + (bottom - top) * fy).round() as u8;
    }

    pixel
}

/// Align the face described by `landmarks` to a square `out_size` crop.
pub fn align_face(
    rgb: &[u8],
    width: u32,
    height: u32,
    landmarks: &[(f32, f32); 5],
    out_size: u32,
) -> Result<Vec<u8>, FaceError> {
    if width == 0 || height == 0 || out_size == 0 {
        return Err(FaceError::InvalidImage);
    }
    if rgb.len() < (width * height * 3) as usize {
        return Err(FaceError::InvalidImage);
    }

    let scale = out_size as f32 / TEMPLATE_SIZE;
    let target = FACE_TEMPLATE.map(|(x, y)| (x * scale, y * scale));

    let transform = Similarity::estimate(landmarks, &target).ok_or(FaceError::Alignment)?;

    Ok(warp_rgb(rgb, width, height, &transform, out_size, out_size))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    #[test]
    fn template_maps_to_itself() {
        let transform = Similarity::estimate(&FACE_TEMPLATE, &FACE_TEMPLATE).unwrap();
        assert!((transform.a_re - 1.0).abs() < 1e-5);
        assert!(transform.a_im.abs() < 1e-5);
        assert!(transform.tx.abs() < 1e-4);
        assert!(transform.ty.abs() < 1e-4);
    }

    #[test]
    fn recovers_scale_and_translation() {
        let src = FACE_TEMPLATE.map(|(x, y)| (x * 2.0 + 10.0, y * 2.0 + 20.0));
        let transform = Similarity::estimate(&src, &FACE_TEMPLATE).unwrap();

        for (point, expected) in src.iter().zip(FACE_TEMPLATE.iter()) {
            let mapped = transform.apply(point.0, point.1);
            assert!(close(mapped, *expected), "{mapped:?} != {expected:?}");
        }
    }

    #[test]
    fn identity_warp_copies_pixels() {
        let src: Vec<u8> = (0..2 * 2 * 3).map(|value| value as u8).collect();
        let transform = Similarity {
            a_re: 1.0,
            a_im: 0.0,
            tx: 0.0,
            ty: 0.0,
        };

        let dst = warp_rgb(&src, 2, 2, &transform, 2, 2);
        assert_eq!(dst, src);
    }

    #[test]
    fn align_solid_image_keeps_color() {
        let rgb = [10u8, 20, 30].repeat(100 * 100);
        let landmarks = FACE_TEMPLATE;

        let aligned = align_face(&rgb, 100, 100, &landmarks, 112).unwrap();
        assert_eq!(aligned.len(), 112 * 112 * 3);
        for pixel in aligned.chunks(3) {
            assert_eq!(pixel, &[10, 20, 30]);
        }
    }

    #[test]
    fn rejects_degenerate_landmarks() {
        let landmarks = [(5.0, 5.0); 5];
        assert!(Similarity::estimate(&landmarks, &FACE_TEMPLATE).is_none());
        assert!(matches!(
            align_face(&[0u8; 12], 2, 2, &landmarks, 112),
            Err(FaceError::Alignment)
        ));
    }
}
