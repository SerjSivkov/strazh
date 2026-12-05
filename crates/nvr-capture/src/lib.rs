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

use std::io::{BufReader, Read};
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result};
use nvr_core::{Frame, PixelFormat};

/// How to acquire frames from one camera.
#[derive(Debug, Clone)]
pub struct CaptureConfig {
    pub input: String,
    pub width: u32,
    pub height: u32,
    /// Frames per second written to the pipe. The decoder still sees every
    /// input frame unless `input_args` contains `-skip_frame`.
    pub fps: u32,
    /// FFmpeg binary. Frigate's container keeps it at
    /// `/usr/lib/ffmpeg/8.0/bin/ffmpeg` instead of `$PATH`.
    pub ffmpeg_path: String,
    /// Optional FFmpeg hwaccel name: `videotoolbox`, `vaapi`, `cuda`, `qsv`, ...
    pub hwaccel: Option<String>,
    /// Extra input arguments placed before `-i` (e.g. HLS reconnect flags).
    pub input_args: Vec<String>,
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
            ffmpeg_path: "ffmpeg".to_string(),
            hwaccel: None,
            input_args: Vec::new(),
            loop_input: false,
        }
    }
}

/// A running FFmpeg process producing raw YUV420p frames.
pub struct FfmpegSource {
    child: Child,
    stdout: BufReader<std::process::ChildStdout>,
    frame_size: usize,
    buf: Vec<u8>,
    width: u32,
    height: u32,
    fps: u32,
    frames: u64,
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

        if let Some(hwaccel) = &cfg.hwaccel {
            cmd.args(["-hwaccel", hwaccel]);
        }

        cmd.args(&cfg.input_args);
        cmd.args(["-i", &cfg.input, "-an", "-sn", "-dn"]);

        let filter = format!(
            "fps={},scale={}:{}:flags=fast_bilinear",
            cfg.fps, cfg.width, cfg.height
        );
        cmd.args(["-vf", &filter]);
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

        Ok(Self {
            child,
            stdout: BufReader::with_capacity(1 << 20, stdout),
            frame_size,
            buf: vec![0; frame_size],
            width: cfg.width,
            height: cfg.height,
            fps: cfg.fps.max(1),
            frames: 0,
        })
    }

    /// Block until the next complete frame is available.
    ///
    /// Returns `Ok(None)` on a clean end of stream.
    pub fn next_frame(&mut self) -> Result<Option<Frame>> {
        match self.stdout.read_exact(&mut self.buf) {
            Ok(()) => {
                self.frames += 1;
                let pts_us = (self.frames * 1_000_000 / self.fps as u64) as i64;
                let data = self.buf.clone();
                let frame =
                    Frame::new(self.width, self.height, PixelFormat::Yuv420p, pts_us, data)?;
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

    pub fn frame_size(&self) -> usize {
        self.frame_size
    }
}

impl Drop for FfmpegSource {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
