//! Detector sidecar over a Unix socket (Coral/Hailo/DeepX, or any process).
//!
//! Wire format (little-endian):
//!
//! ```text
//! request:  "NVRD" | version u8 | header_len u32 | header JSON | tensor bytes
//! response: status u8 (0 ok, 1 error) | body_len u32 | body JSON
//! ```
//!
//! Header describes the tensor (`width`, `height`, `layout`, `pixel_format`,
//! `dtype`, `shape`); detections come back normalized `(ymin, xmin, ymax,
//! xmax)` — the same convention as [`Detection`].

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::detector::{Detection, Detector, DetectorError};
use crate::tensor::{DType, InputSpec, Layout, ModelPixelFormat, Tensor, TensorData};

const MAGIC: &[u8; 4] = b"NVRD";
const VERSION: u8 = 1;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// P0.3: cap untrusted length fields from the sidecar at 1 MiB so a faulty or
/// hostile sidecar cannot force a multi-gigabyte allocation and process abort.
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// P0.3: validate a wire length before allocating a buffer for it.
fn checked_len(length: u32) -> Result<usize, DetectorError> {
    let length = length as usize;
    if length > MAX_MESSAGE_BYTES {
        Err(DetectorError::Inference(format!(
            "sidecar message too large: {length} bytes (max {MAX_MESSAGE_BYTES})"
        )))
    } else {
        Ok(length)
    }
}

pub struct SidecarDetector {
    socket: PathBuf,
    spec: InputSpec,
    confidence: f32,
    timeout: Duration,
    /// P1.7: keep one connection across requests; reconnect on any I/O error.
    stream: Option<UnixStream>,
}

#[derive(Debug, Serialize)]
struct RequestHeader<'a> {
    version: u8,
    width: u32,
    height: u32,
    layout: &'a str,
    pixel_format: &'a str,
    dtype: &'a str,
    shape: [usize; 4],
    bytes: usize,
}

#[derive(Debug, Deserialize)]
struct ResponseBody {
    #[serde(default)]
    detections: Vec<SidecarDetection>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SidecarDetection {
    class_id: usize,
    score: f32,
    ymin: f32,
    xmin: f32,
    ymax: f32,
    xmax: f32,
}

impl SidecarDetector {
    pub fn new(socket: impl Into<PathBuf>, spec: InputSpec, confidence: f32) -> Self {
        Self {
            socket: socket.into(),
            spec,
            confidence,
            timeout: DEFAULT_TIMEOUT,
            stream: None,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// P1.7: reuse the open connection, reconnecting when needed.
    fn ensure_stream(&mut self) -> Result<&mut UnixStream, DetectorError> {
        if self.stream.is_none() {
            let stream = UnixStream::connect(Path::new(&self.socket)).map_err(|error| {
                DetectorError::Inference(format!(
                    "sidecar connect {}: {error}",
                    self.socket.display()
                ))
            })?;
            stream
                .set_read_timeout(Some(self.timeout))
                .and_then(|()| stream.set_write_timeout(Some(self.timeout)))
                .map_err(|error| DetectorError::Inference(error.to_string()))?;
            self.stream = Some(stream);
        }
        self.stream
            .as_mut()
            .ok_or_else(|| DetectorError::Inference("sidecar stream closed".into()))
    }

    fn drop_stream(&mut self) {
        self.stream.take();
    }

    fn request(&self, tensor: &Tensor) -> Result<(RequestHeader<'static>, Vec<u8>), DetectorError> {
        let (layout, pixel_format, dtype) = spec_strings(self.spec);

        let payload = match &tensor.data {
            TensorData::U8(data) => data.clone(),
            TensorData::F32(data) => data.iter().flat_map(|value| value.to_le_bytes()).collect(),
        };

        let header = RequestHeader {
            version: VERSION,
            width: self.spec.width,
            height: self.spec.height,
            layout,
            pixel_format,
            dtype,
            shape: tensor.shape,
            bytes: payload.len(),
        };

        Ok((header, payload))
    }
}

fn spec_strings(spec: InputSpec) -> (&'static str, &'static str, &'static str) {
    let layout = match spec.layout {
        Layout::Nhwc => "nhwc",
        Layout::Nchw => "nchw",
    };
    let pixel_format = match spec.pixel_format {
        ModelPixelFormat::Rgb => "rgb",
        ModelPixelFormat::Bgr => "bgr",
    };
    let dtype = match spec.dtype {
        DType::U8 => "u8",
        DType::F32Normalized => "f32_normalized",
        DType::F32 => "f32",
    };
    (layout, pixel_format, dtype)
}

impl Detector for SidecarDetector {
    fn input_spec(&self) -> InputSpec {
        self.spec
    }

    fn detect(&mut self, input: &Tensor) -> Result<Vec<Detection>, DetectorError> {
        let expected = [1, self.spec.height as usize, self.spec.width as usize, 3];
        let transposed = [1, 3, self.spec.height as usize, self.spec.width as usize];

        if input.shape != expected && input.shape != transposed {
            return Err(DetectorError::Shape {
                expected,
                actual: input.shape,
            });
        }

        let (header, payload) = self.request(input)?;
        let header_bytes = serde_json::to_vec(&header)
            .map_err(|error| DetectorError::Inference(error.to_string()))?;

        // P1.7: reuse the connection; drop it on any I/O error so the next
        // request reconnects. A short-lived sidecar closing the socket is
        // handled transparently.
        let roundtrip = |stream: &mut UnixStream| -> Result<(u8, Vec<u8>), DetectorError> {
            stream
                .write_all(MAGIC)
                .and_then(|()| stream.write_all(&[VERSION]))
                .and_then(|()| stream.write_all(&(header_bytes.len() as u32).to_le_bytes()))
                .and_then(|()| stream.write_all(&header_bytes))
                .and_then(|()| stream.write_all(&payload))
                .map_err(|error| DetectorError::Inference(format!("sidecar write: {error}")))?;
            let status = read_array::<1>(stream)
                .map_err(|error| DetectorError::Inference(format!("sidecar read: {error}")))?[0];
            let length = checked_len(u32::from_le_bytes(
                read_array::<4>(stream)
                    .map_err(|error| DetectorError::Inference(format!("sidecar read: {error}")))?,
            ))?;
            let mut body = vec![0u8; length];
            stream
                .read_exact(&mut body)
                .map_err(|error| DetectorError::Inference(format!("sidecar read: {error}")))?;
            Ok((status, body))
        };

        // Try once on the existing connection; on any failure reconnect and
        // retry once. This keeps a persistent stream in the common case while
        // tolerating a sidecar that closes the socket after each response.
        let (status, body) = match roundtrip(self.ensure_stream()?) {
            Ok(result) => result,
            Err(_) => {
                self.drop_stream();
                roundtrip(self.ensure_stream()?)?
            }
        };

        let response: ResponseBody = serde_json::from_slice(&body)
            .map_err(|error| DetectorError::Inference(format!("sidecar json: {error}")))?;

        if status != 0 {
            return Err(DetectorError::Inference(
                response
                    .error
                    .unwrap_or_else(|| "sidecar returned an error".into()),
            ));
        }

        Ok(response
            .detections
            .into_iter()
            .filter(|detection| detection.score >= self.confidence)
            .map(|detection| Detection {
                class_id: detection.class_id,
                score: detection.score,
                ymin: detection.ymin,
                xmin: detection.xmin,
                ymax: detection.ymax,
                xmax: detection.xmax,
            })
            .collect())
    }
}

fn read_array<const N: usize>(stream: &mut UnixStream) -> std::io::Result<[u8; N]> {
    let mut buffer = [0u8; N];
    stream.read_exact(&mut buffer)?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn checked_len_accepts_bounded_and_rejects_huge() {
        assert_eq!(checked_len(0).unwrap(), 0);
        assert_eq!(checked_len(4096).unwrap(), 4096);
        assert_eq!(
            checked_len(MAX_MESSAGE_BYTES as u32).unwrap(),
            MAX_MESSAGE_BYTES
        );
        assert!(checked_len(MAX_MESSAGE_BYTES as u32 + 1).is_err());
        assert!(checked_len(u32::MAX).is_err());
    }

    fn spec() -> InputSpec {
        InputSpec {
            width: 640,
            height: 640,
            layout: Layout::Nhwc,
            pixel_format: ModelPixelFormat::Rgb,
            dtype: DType::U8,
        }
    }

    fn tensor() -> Tensor {
        Tensor {
            shape: [1, 640, 640, 3],
            layout: Layout::Nhwc,
            data: TensorData::U8(vec![0; 640 * 640 * 3]),
        }
    }

    fn temp_socket() -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "strazh-sidecar-{}-{}.sock",
            std::process::id(),
            unique
        ))
    }

    fn read_request(stream: &mut UnixStream) -> serde_json::Value {
        let magic = read_array::<4>(stream).unwrap();
        assert_eq!(&magic, MAGIC);

        let version = read_array::<1>(stream).unwrap()[0];
        assert_eq!(version, VERSION);

        let length = u32::from_le_bytes(read_array::<4>(stream).unwrap()) as usize;
        let mut header = vec![0u8; length];
        stream.read_exact(&mut header).unwrap();
        let header: serde_json::Value = serde_json::from_slice(&header).unwrap();

        let mut payload = vec![0u8; header["bytes"].as_u64().unwrap() as usize];
        stream.read_exact(&mut payload).unwrap();

        header
    }

    fn respond(stream: &mut UnixStream, status: u8, body: &str) {
        stream.write_all(&[status]).unwrap();
        stream
            .write_all(&(body.len() as u32).to_le_bytes())
            .unwrap();
        stream.write_all(body.as_bytes()).unwrap();
    }

    #[test]
    fn sends_tensor_and_parses_detections() {
        let socket = temp_socket();
        let listener = UnixListener::bind(&socket).unwrap();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let header = read_request(&mut stream);
            assert_eq!(header["width"], 640);
            assert_eq!(header["layout"], "nhwc");
            assert_eq!(header["shape"][0], 1);

            respond(
                &mut stream,
                0,
                r#"{"detections":[
                    {"class_id":0,"score":0.9,"ymin":0.1,"xmin":0.2,"ymax":0.5,"xmax":0.6},
                    {"class_id":0,"score":0.1,"ymin":0.0,"xmin":0.0,"ymax":0.1,"xmax":0.1}
                ]}"#,
            );
        });

        let mut detector = SidecarDetector::new(&socket, spec(), 0.25);
        let detections = detector.detect(&tensor()).unwrap();

        server.join().unwrap();
        let _ = std::fs::remove_file(&socket);

        assert_eq!(detections.len(), 1);
        assert_eq!(detections[0].class_id, 0);
        assert!((detections[0].score - 0.9).abs() < 1e-6);
        assert!((detections[0].ymin - 0.1).abs() < 1e-6);
    }

    #[test]
    fn reuses_connection_for_multiple_requests() {
        let socket = temp_socket();
        let listener = UnixListener::bind(&socket).unwrap();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // Serve two requests on the SAME connection (keep-alive).
            for _ in 0..2 {
                let _ = read_request(&mut stream);
                respond(&mut stream, 0, r#"{"detections":[]}"#);
            }
        });

        let mut detector = SidecarDetector::new(&socket, spec(), 0.25);
        assert!(detector.detect(&tensor()).unwrap().is_empty());
        assert!(detector.detect(&tensor()).unwrap().is_empty());
        server.join().unwrap();
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn reports_sidecar_errors() {
        let socket = temp_socket();
        let listener = UnixListener::bind(&socket).unwrap();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_request(&mut stream);
            respond(&mut stream, 1, r#"{"error":"accelerator busy"}"#);
        });

        let mut detector = SidecarDetector::new(&socket, spec(), 0.25);
        let error = detector.detect(&tensor()).unwrap_err();

        server.join().unwrap();
        let _ = std::fs::remove_file(&socket);

        assert!(error.to_string().contains("accelerator busy"));
    }

    #[test]
    fn rejects_wrong_shape() {
        let mut detector = SidecarDetector::new("/nonexistent.sock", spec(), 0.25);
        let mut input = tensor();
        input.shape = [1, 320, 320, 3];

        assert!(matches!(
            detector.detect(&input),
            Err(DetectorError::Shape { .. })
        ));
    }
}
