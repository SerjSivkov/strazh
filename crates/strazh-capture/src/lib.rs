//! Frame acquisition.
//!
//! Phase 0/1 uses an FFmpeg child process that emits raw `yuv420p` frames on
//! stdout. That is exactly the mechanism Frigate uses, which makes the
//! benchmark a fair comparison: the only difference is the consumer (Rust vs
//! Python) and the motion/tensor code.
//!
//! The production path in `docs/04-architecture.md` replaces the pipe with
//! in-process libav* (demux + decode + scale) so frames never cross a process
//! boundary. This module is intentionally isolated behind `FfmpegSource` so
//! that swap is local.

pub mod hwaccel;

pub use hwaccel::HwAccel;

use std::io::{BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use anyhow::{Context, Result};
use strazh_core::{Frame, FramePool, PixelFormat};

/// How many frames the decoder should decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptureMode {
    /// Decode every input frame and let the `fps` filter drop extras.
    #[default]
    Full,
    /// Decode only keyframes (`-skip_frame nokey`). Useful for motion-only
    /// cameras at ~1 fps; measured 2.4–2.8x lower decode CPU on the NVR host.
    Keyframe,
}

/// Segment recording written by the same FFmpeg process that decodes the
/// detect stream. This mirrors Frigate's `-f segment ... -c:v copy` output and
/// costs almost no CPU because the video is remuxed, not re-encoded.
#[derive(Debug, Clone)]
pub struct RecordOutput {
    pub directory: String,
    /// `strftime` pattern, e.g. `cam@%Y%m%d%H%M%S%z.mp4`.
    pub filename_pattern: String,
    pub segment_time: u32,
    /// `true` → `-c:a aac`, `false` → `-an` for the record output.
    pub copy_audio: bool,
}

/// How to acquire frames from one camera.
#[derive(Debug, Clone)]
pub struct CaptureConfig {
    pub input: String,
    pub width: u32,
    pub height: u32,
    /// Frames per second written to the pipe.
    pub fps: u32,
    /// Decode mode. See [`CaptureMode`].
    pub mode: CaptureMode,
    /// Optional recording output written by the same process.
    pub record: Option<RecordOutput>,
    /// FFmpeg binary. Frigate's container keeps it at
    /// `/usr/lib/ffmpeg/8.0/bin/ffmpeg` instead of `$PATH`.
    pub ffmpeg_path: String,
    /// Optional FFmpeg hwaccel name: `videotoolbox`, `vaapi`, `cuda`, `qsv`, ...
    pub hwaccel: Option<String>,
    /// Full hardware input args (takes precedence over `hwaccel`).
    pub hwaccel_args: Vec<String>,
    /// Filter prefix that downloads GPU frames, e.g. `hwdownload,format=nv12`.
    pub hwaccel_filter: Option<String>,
    /// Extra input arguments placed before `-i` (e.g. HLS reconnect flags).
    pub input_args: Vec<String>,
    /// Read the input at native frame rate (`-re`). Useful for local files;
    /// live HLS/RTSP already arrives in real time.
    pub realtime: bool,
    /// Loop local files forever, useful for benchmarks.
    pub loop_input: bool,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            input: String::new(),
            width: 1280,
            height: 720,
            fps: 5,
            mode: CaptureMode::Full,
            record: None,
            ffmpeg_path: "ffmpeg".to_string(),
            hwaccel: None,
            hwaccel_args: Vec::new(),
            hwaccel_filter: None,
            input_args: Vec::new(),
            realtime: false,
            loop_input: false,
        }
    }
}

/// A running FFmpeg process producing raw YUV420p frames.
pub struct FfmpegSource {
    child: Child,
    stdout: BufReader<std::process::ChildStdout>,
    pool: FramePool,
    width: u32,
    height: u32,
    fps: u32,
    frames: u64,
    bytes: u64,
    read_total_ms: f64,
    read_max_ms: f64,
}

/// Capture metrics since the source was spawned.
#[derive(Debug, Clone, Copy, Default)]
pub struct CaptureMetrics {
    pub frames: u64,
    pub bytes: u64,
    /// Time blocked in `next_frame` (decode + pipe + pacing).
    pub read_total_ms: f64,
    pub read_max_ms: f64,
    pub pool_available: usize,
    pub pool_capacity: usize,
}

impl CaptureMetrics {
    pub fn read_max_ms(&self) -> f64 {
        self.read_max_ms
    }

    pub fn avg_read_ms(&self) -> f64 {
        if self.frames == 0 {
            0.0
        } else {
            self.read_total_ms / self.frames as f64
        }
    }
}

impl FfmpegSource {
    pub fn spawn(cfg: &CaptureConfig) -> Result<Self> {
        if cfg.input.is_empty() {
            anyhow::bail!("capture input is empty");
        }

        let mut cmd = Command::new(&cfg.ffmpeg_path);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);

        if cfg.loop_input {
            cmd.args(["-stream_loop", "-1"]);
        }

        if cfg.realtime {
            cmd.arg("-re");
        }

        if let Some(hwaccel) = &cfg.hwaccel {
            cmd.args(["-hwaccel", hwaccel]);
        }
        cmd.args(&cfg.hwaccel_args);

        cmd.args(&cfg.input_args);
        if cfg.mode == CaptureMode::Keyframe {
            cmd.args(["-skip_frame", "nokey"]);
        }
        cmd.args(["-i", &cfg.input]);

        if let Some(record) = &cfg.record {
            std::fs::create_dir_all(&record.directory).with_context(|| {
                format!("failed to create record directory {}", record.directory)
            })?;

            let pattern = format!(
                "{}/{}",
                record.directory.trim_end_matches('/'),
                record.filename_pattern
            );

            cmd.args([
                "-f",
                "segment",
                "-segment_time",
                &record.segment_time.to_string(),
                "-segment_format",
                "mp4",
                "-reset_timestamps",
                "1",
                "-strftime",
                "1",
                "-c:v",
                "copy",
            ]);

            if record.copy_audio {
                cmd.args(["-c:a", "aac"]);
            } else {
                cmd.arg("-an");
            }

            cmd.arg(pattern);
        }

        let base_filter = format!(
            "fps={},scale={}:{}:flags=fast_bilinear",
            cfg.fps, cfg.width, cfg.height
        );
        let filter = match &cfg.hwaccel_filter {
            Some(prefix) if !prefix.is_empty() => format!("{prefix},{base_filter}"),
            _ => base_filter,
        };
        cmd.args(["-an", "-sn", "-dn", "-vf", &filter]);
        cmd.args(["-f", "rawvideo", "-pix_fmt", "yuv420p", "pipe:1"]);

        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn ffmpeg for {}", cfg.input))?;

        let stdout = child
            .stdout
            .take()
            .context("ffmpeg stdout was not captured")?;

        let frame_size = PixelFormat::Yuv420p.frame_size(cfg.width, cfg.height);
        let pool = FramePool::new(frame_size, 8);

        Ok(Self {
            child,
            stdout: BufReader::with_capacity(1 << 20, stdout),
            pool,
            width: cfg.width,
            height: cfg.height,
            fps: cfg.fps.max(1),
            frames: 0,
            bytes: 0,
            read_total_ms: 0.0,
            read_max_ms: 0.0,
        })
    }

    /// Block until the next complete frame is available.
    ///
    /// Returns `Ok(None)` on a clean end of stream.
    pub fn next_frame(&mut self) -> Result<Option<Frame>> {
        // P0.5: never block forever if a frame is leaked downstream.
        let Some(mut buffer) = self.pool.acquire_timeout(std::time::Duration::from_secs(5)) else {
            anyhow::bail!("frame pool exhausted: no buffer available for 5s");
        };
        let read_started = Instant::now();

        match self.stdout.read_exact(buffer.as_mut_slice()) {
            Ok(()) => {
                let read_ms = read_started.elapsed().as_secs_f64() * 1000.0;
                self.read_total_ms += read_ms;
                self.read_max_ms = self.read_max_ms.max(read_ms);
                self.frames += 1;
                self.bytes += buffer.len() as u64;
                let pts_us = (self.frames * 1_000_000 / self.fps as u64) as i64;
                let frame = Frame::from_pooled(
                    self.width,
                    self.height,
                    PixelFormat::Yuv420p,
                    pts_us,
                    buffer,
                )?;
                Ok(Some(frame))
            }
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
            Err(err) => Err(err).context("failed to read frame from ffmpeg"),
        }
    }

    /// PID of the child, useful for `pidstat` / `perf` during benchmarks.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn frames_read(&self) -> u64 {
        self.frames
    }

    pub fn metrics(&self) -> CaptureMetrics {
        let pool = self.pool.stats();

        CaptureMetrics {
            frames: self.frames,
            bytes: self.bytes,
            read_total_ms: self.read_total_ms,
            read_max_ms: self.read_max_ms,
            pool_available: pool.available,
            pool_capacity: pool.capacity,
        }
    }

    pub fn frame_size(&self) -> usize {
        self.pool.frame_size()
    }
}

impl Drop for FfmpegSource {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Spawn a dedicated FFmpeg process that copies a separate recording input
/// into timed MP4 segments (M20.2). Returns the child handle; kill it when the
/// camera loop stops.
pub fn spawn_record_only(
    input: &str,
    record: &RecordOutput,
    ffmpeg_path: &str,
    input_args: &[String],
) -> Result<std::process::Child> {
    std::fs::create_dir_all(&record.directory)?;
    let pattern = std::path::Path::new(&record.directory).join(&record.filename_pattern);
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-re"])
        .args(input_args)
        .args(["-i", input])
        .args([
            "-map",
            "0:v:0",
            "-c:v",
            "copy",
            "-f",
            "segment",
            "-segment_time",
            &record.segment_time.to_string(),
            "-segment_format",
            "mp4",
            "-reset_timestamps",
            "1",
            "-strftime",
            "1",
        ]);
    if record.copy_audio {
        cmd.args(["-map", "0:a:0?", "-c:a", "copy"]);
    } else {
        cmd.arg("-an");
    }
    cmd.arg(pattern.to_string_lossy().to_string());
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    cmd.spawn().map_err(Into::into)
}
