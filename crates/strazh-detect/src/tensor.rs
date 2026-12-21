//! Tensor preparation for object detectors.
//!
//! Crops a region from a YUV420p frame, converts it to RGB/BGR, resizes to the
//! model input size and writes NHWC/NCHW `u8` or `f32` data. No OpenCV.
//!
//! M4.2 scope: RGB/BGR, bilinear resize, NHWC/NCHW, `u8`/`f32`
//! (normalized or not). YUV input models and SIMD are later.

use strazh_core::{Frame, PixelFormat, Rect};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `[1, H, W, 3]`
    Nhwc,
    /// `[1, 3, H, W]`
    Nchw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelPixelFormat {
    Rgb,
    Bgr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DType {
    /// `u8` 0..255.
    U8,
    /// `f32` 0.0..1.0 (Frigate `input_dtype: float`).
    F32Normalized,
    /// `f32` 0.0..255.0 (Frigate `input_dtype: float_denorm`).
    F32,
}

/// What the detector expects.
#[derive(Debug, Clone, Copy)]
pub struct InputSpec {
    pub width: u32,
    pub height: u32,
    pub layout: Layout,
    pub pixel_format: ModelPixelFormat,
    pub dtype: DType,
}

impl InputSpec {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            layout: Layout::Nhwc,
            pixel_format: ModelPixelFormat::Rgb,
            dtype: DType::U8,
        }
    }
}

#[derive(Debug, Clone)]
pub enum TensorData {
    U8(Vec<u8>),
    F32(Vec<f32>),
}

#[derive(Debug, Clone)]
pub struct Tensor {
    pub shape: [usize; 4],
    pub layout: Layout,
    pub data: TensorData,
}

impl Tensor {
    pub fn len(&self) -> usize {
        match &self.data {
            TensorData::U8(data) => data.len(),
            TensorData::F32(data) => data.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Debug, Error)]
pub enum TensorError {
    #[error("unsupported frame format: {0:?}")]
    UnsupportedFormat(PixelFormat),
    #[error("empty region after clamping to the frame")]
    EmptyRegion,
    #[error("invalid input size: {width}x{height}")]
    InvalidSize { width: u32, height: u32 },
}

/// Crop, convert, resize and pack one region into a model tensor.
pub fn prepare_tensor(
    frame: &Frame,
    region: Rect,
    spec: &InputSpec,
) -> Result<Tensor, TensorError> {
    if frame.format != PixelFormat::Yuv420p {
        return Err(TensorError::UnsupportedFormat(frame.format));
    }

    if spec.width == 0 || spec.height == 0 {
        return Err(TensorError::InvalidSize {
            width: spec.width,
            height: spec.height,
        });
    }

    let (rgb, crop_width, crop_height) = crop_yuv_to_rgb(frame, region)?;
    let resized = resize_rgb(
        &rgb,
        crop_width,
        crop_height,
        spec.width as usize,
        spec.height as usize,
    );

    Ok(pack_tensor(&resized, spec))
}

/// Crop a YUV420p region and convert it to packed RGB (BT.601 limited range).
pub fn crop_yuv_to_rgb(
    frame: &Frame,
    region: Rect,
) -> Result<(Vec<u8>, usize, usize), TensorError> {
    let frame_width = frame.width as usize;
    let frame_height = frame.height as usize;

    let x0 = (region.x as usize).min(frame_width.saturating_sub(1));
    let y0 = (region.y as usize).min(frame_height.saturating_sub(1));
    let x1 = ((region.x + region.w) as usize).min(frame_width);
    let y1 = ((region.y + region.h) as usize).min(frame_height);

    if x1 <= x0 || y1 <= y0 {
        return Err(TensorError::EmptyRegion);
    }

    let crop_width = x1 - x0;
    let crop_height = y1 - y0;

    let luma = frame.luma();
    let chroma = frame.chroma();
    let chroma_width = frame_width / 2;
    let chroma_height = frame_height / 2;
    let u_plane = &chroma[..chroma_width * chroma_height];
    let v_plane = &chroma[chroma_width * chroma_height..];

    let mut rgb = vec![0u8; crop_width * crop_height * 3];

    for y in 0..crop_height {
        let source_y = y0 + y;
        let chroma_y = source_y / 2;

        for x in 0..crop_width {
            let source_x = x0 + x;
            let chroma_x = source_x / 2;

            let y_value = luma[source_y * frame_width + source_x] as i32;
            let u_value = u_plane[chroma_y * chroma_width + chroma_x] as i32;
            let v_value = v_plane[chroma_y * chroma_width + chroma_x] as i32;

            let c = y_value - 16;
            let d = u_value - 128;
            let e = v_value - 128;

            let r = ((298 * c + 409 * e + 128) >> 8).clamp(0, 255) as u8;
            let g = ((298 * c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8;
            let b = ((298 * c + 516 * d + 128) >> 8).clamp(0, 255) as u8;

            let offset = (y * crop_width + x) * 3;
            rgb[offset] = r;
            rgb[offset + 1] = g;
            rgb[offset + 2] = b;
        }
    }

    Ok((rgb, crop_width, crop_height))
}

/// Bilinear resize of packed RGB.
fn resize_rgb(
    src: &[u8],
    src_width: usize,
    src_height: usize,
    dst_width: usize,
    dst_height: usize,
) -> Vec<u8> {
    let mut dst = vec![0u8; dst_width * dst_height * 3];

    if src_width == dst_width && src_height == dst_height {
        dst.copy_from_slice(src);
        return dst;
    }

    let x_scale = src_width as f32 / dst_width as f32;
    let y_scale = src_height as f32 / dst_height as f32;

    for dy in 0..dst_height {
        let sy = (dy as f32 + 0.5) * y_scale - 0.5;
        let y0 = sy.floor().max(0.0) as usize;
        let y1 = (y0 + 1).min(src_height - 1);
        let fy = (sy - y0 as f32).clamp(0.0, 1.0);

        for dx in 0..dst_width {
            let sx = (dx as f32 + 0.5) * x_scale - 0.5;
            let x0 = sx.floor().max(0.0) as usize;
            let x1 = (x0 + 1).min(src_width - 1);
            let fx = (sx - x0 as f32).clamp(0.0, 1.0);

            let top_left = (y0 * src_width + x0) * 3;
            let top_right = (y0 * src_width + x1) * 3;
            let bottom_left = (y1 * src_width + x0) * 3;
            let bottom_right = (y1 * src_width + x1) * 3;

            let dst_offset = (dy * dst_width + dx) * 3;

            for channel in 0..3 {
                let top = src[top_left + channel] as f32 * (1.0 - fx)
                    + src[top_right + channel] as f32 * fx;
                let bottom = src[bottom_left + channel] as f32 * (1.0 - fx)
                    + src[bottom_right + channel] as f32 * fx;
                let value = top * (1.0 - fy) + bottom * fy;
                dst[dst_offset + channel] = value.round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    dst
}

/// Pack RGB into NHWC/NCHW and `u8`/`f32`.
fn pack_tensor(rgb: &[u8], spec: &InputSpec) -> Tensor {
    let width = spec.width as usize;
    let height = spec.height as usize;
    let pixels = width * height;

    let shape = match spec.layout {
        Layout::Nhwc => [1, height, width, 3],
        Layout::Nchw => [1, 3, height, width],
    };

    // P1.6: allocate only the requested dtype. Previously both a u8 and an
    // f32 buffer were allocated for every region/frame and one was discarded.
    enum Packed {
        U8(Vec<u8>),
        F32(Vec<f32>),
    }
    let mut packed = match spec.dtype {
        DType::U8 => Packed::U8(vec![0u8; pixels * 3]),
        DType::F32Normalized | DType::F32 => Packed::F32(vec![0.0f32; pixels * 3]),
    };

    for y in 0..height {
        for x in 0..width {
            let src = (y * width + x) * 3;
            let (r, g, b) = match spec.pixel_format {
                ModelPixelFormat::Rgb => (rgb[src], rgb[src + 1], rgb[src + 2]),
                ModelPixelFormat::Bgr => (rgb[src + 2], rgb[src + 1], rgb[src]),
            };

            let channels = [r, g, b];

            for (channel, value) in channels.iter().enumerate() {
                let index = match spec.layout {
                    Layout::Nhwc => (y * width + x) * 3 + channel,
                    Layout::Nchw => channel * pixels + y * width + x,
                };

                match &mut packed {
                    Packed::U8(data) => data[index] = *value,
                    Packed::F32(data) => match spec.dtype {
                        DType::F32Normalized => data[index] = *value as f32 / 255.0,
                        DType::F32 => data[index] = *value as f32,
                        DType::U8 => unreachable!(),
                    },
                }
            }
        }
    }

    let data = match packed {
        Packed::U8(data) => TensorData::U8(data),
        Packed::F32(data) => TensorData::F32(data),
    };

    Tensor {
        shape,
        layout: spec.layout,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray_frame(width: u32, height: u32, y_value: u8) -> Frame {
        let pixels = (width * height) as usize;
        let mut data = vec![128u8; pixels * 3 / 2];
        data[..pixels].fill(y_value);
        Frame::new(width, height, PixelFormat::Yuv420p, 0, data).unwrap()
    }

    fn u8_data(tensor: &Tensor) -> &[u8] {
        match &tensor.data {
            TensorData::U8(data) => data,
            TensorData::F32(_) => panic!("expected u8 tensor"),
        }
    }

    fn f32_data(tensor: &Tensor) -> &[f32] {
        match &tensor.data {
            TensorData::F32(data) => data,
            TensorData::U8(_) => panic!("expected f32 tensor"),
        }
    }

    #[test]
    fn gray_frame_stays_gray() {
        let frame = gray_frame(64, 64, 128);
        let spec = InputSpec::new(32, 32);
        let tensor = prepare_tensor(&frame, Rect::new(0, 0, 64, 64), &spec).unwrap();

        assert_eq!(tensor.shape, [1, 32, 32, 3]);
        assert_eq!(u8_data(&tensor).len(), 32 * 32 * 3);
        for pixel in u8_data(&tensor).chunks_exact(3) {
            assert!((pixel[0] as i32 - 128).abs() <= 2);
            assert!((pixel[1] as i32 - 128).abs() <= 2);
            assert!((pixel[2] as i32 - 128).abs() <= 2);
        }
    }

    #[test]
    fn half_black_half_white() {
        let width = 64u32;
        let height = 64u32;
        let pixels = (width * height) as usize;
        let mut data = vec![128u8; pixels * 3 / 2];
        for y in 0..height as usize {
            for x in 0..width as usize {
                data[y * width as usize + x] = if x < 32 { 16 } else { 235 };
            }
        }
        let frame = Frame::new(width, height, PixelFormat::Yuv420p, 0, data).unwrap();

        let spec = InputSpec::new(64, 64);
        let tensor = prepare_tensor(&frame, Rect::new(0, 0, 64, 64), &spec).unwrap();
        let data = u8_data(&tensor);

        let left = data[(32 * 64 + 10) * 3];
        let right = data[(32 * 64 + 50) * 3];
        assert!(left < 40, "left={left}");
        assert!(right > 200, "right={right}");
    }

    #[test]
    fn nchw_layout_has_three_planes() {
        let frame = gray_frame(32, 32, 128);
        let mut spec = InputSpec::new(16, 16);
        spec.layout = Layout::Nchw;
        let tensor = prepare_tensor(&frame, Rect::new(0, 0, 32, 32), &spec).unwrap();

        assert_eq!(tensor.shape, [1, 3, 16, 16]);
        let data = u8_data(&tensor);
        assert_eq!(data.len(), 3 * 16 * 16);
        // All planes are gray, so the first pixel of each plane is equal.
        assert_eq!(data[0], data[256]);
        assert_eq!(data[0], data[512]);
    }

    #[test]
    fn bgr_swaps_red_and_blue() {
        // BT.601 red: Y=82, U=90, V=240.
        let width = 16u32;
        let height = 16u32;
        let pixels = (width * height) as usize;
        let mut data = vec![128u8; pixels * 3 / 2];
        data[..pixels].fill(82);
        let chroma = pixels;
        let plane = pixels / 4;
        data[chroma..chroma + plane].fill(90); // U
        data[chroma + plane..].fill(240); // V
        let frame = Frame::new(width, height, PixelFormat::Yuv420p, 0, data).unwrap();

        let spec = InputSpec {
            width: 16,
            height: 16,
            layout: Layout::Nhwc,
            pixel_format: ModelPixelFormat::Rgb,
            dtype: DType::U8,
        };
        let rgb = prepare_tensor(&frame, Rect::new(0, 0, 16, 16), &spec).unwrap();
        let rgb_pixel = &u8_data(&rgb)[..3];
        assert!(rgb_pixel[0] > 240, "r={}", rgb_pixel[0]);
        assert!(rgb_pixel[2] < 10, "b={}", rgb_pixel[2]);

        let bgr_spec = InputSpec {
            pixel_format: ModelPixelFormat::Bgr,
            ..spec
        };
        let bgr = prepare_tensor(&frame, Rect::new(0, 0, 16, 16), &bgr_spec).unwrap();
        let bgr_pixel = &u8_data(&bgr)[..3];
        assert!(bgr_pixel[0] < 10, "b={}", bgr_pixel[0]);
        assert!(bgr_pixel[2] > 240, "r={}", bgr_pixel[2]);
    }

    #[test]
    fn f32_normalized_is_zero_to_one() {
        let frame = gray_frame(16, 16, 235);
        let mut spec = InputSpec::new(8, 8);
        spec.dtype = DType::F32Normalized;
        let tensor = prepare_tensor(&frame, Rect::new(0, 0, 16, 16), &spec).unwrap();
        let data = f32_data(&tensor);
        assert!(data.iter().all(|value| (0.0..=1.0).contains(value)));
        assert!(data[0] > 0.99, "value={}", data[0]);
    }

    #[test]
    fn region_is_clamped_to_frame() {
        let frame = gray_frame(64, 64, 128);
        let spec = InputSpec::new(16, 16);
        let tensor = prepare_tensor(&frame, Rect::new(60, 60, 20, 20), &spec).unwrap();
        assert_eq!(u8_data(&tensor).len(), 16 * 16 * 3);
    }
}
