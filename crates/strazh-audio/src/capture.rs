//! FFmpeg PCM capture for audio detection (M11.6).
//!
//! Mirrors Frigate's `get_ffmpeg_command`: disable video (`-vn`), decode one
//! audio channel at 16 kHz as s16le and pipe raw chunks to stdout. Frigate
//! reads 0.975 s chunks (31200 bytes); we read the same size.

use std::io::Read;
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result};
use strazh_core::FfmpegInput;

use crate::CHUNK_BYTES;

/// Where to get the audio stream.
#[derive(Debug, Clone)]
pub struct AudioCaptureConfig {
    pub input: String,
    pub ffmpeg_path: String,
    pub input_args: Vec<String>,
    pub global_args: Vec<String>,
    pub num_threads: u32,
    pub realtime: bool,
}

impl AudioCaptureConfig {
    pub fn from_input(input: &FfmpegInput, ffmpeg_path: &str) -> Self {
        Self {
            input: input.path.clone(),
            ffmpeg_path: ffmpeg_path.to_string(),
            input_args: input.input_args.to_vec(),
            global_args: input.global_args.to_vec(),
            num_threads: 2,
            realtime: !input.path.contains("://"),
        }
    }
}

/// A running FFmpeg process that yields raw s16le PCM chunks.
pub struct AudioCapture {
    child: Child,
    stdout: std::io::BufReader<std::process::ChildStdout>,
    bytes: u64,
}

impl AudioCapture {
    /// Spawn FFmpeg with `-vn -f s16le -ar 16000 -ac 1 pipe:1`.
    pub fn spawn(config: &AudioCaptureConfig) -> Result<Self> {
        if config.input.is_empty() {
            anyhow::bail!("audio capture input is empty");
        }

        let mut cmd = Command::new(&config.ffmpeg_path);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-vn"]);
        cmd.args(["-threads", "1"]);
        cmd.args(&config.global_args);
        cmd.args(&config.input_args);
        if config.realtime {
            cmd.arg("-re");
        }
        cmd.args(["-i", &config.input]);
        cmd.args([
            "-threads",
            &config.num_threads.to_string(),
            "-f",
            "s16le",
            "-ar",
            "16000",
            "-ac",
            "1",
            "-y",
            "pipe:1",
        ]);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn audio ffmpeg for {}", config.input))?;
        let stdout = child
            .stdout
            .take()
            .context("audio ffmpeg stdout was not captured")?;

        Ok(Self {
            child,
            stdout: std::io::BufReader::with_capacity(CHUNK_BYTES * 2, stdout),
            bytes: 0,
        })
    }

    /// Read exactly one 0.975 s chunk. Returns `Ok(None)` on clean EOF.
    pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>> {
        let mut chunk = vec![0u8; CHUNK_BYTES];
        let mut filled = 0usize;

        while filled < chunk.len() {
            let read = self.stdout.read(&mut chunk[filled..])?;
            if read == 0 {
                if filled == 0 {
                    return Ok(None);
                }
                // Partial trailing chunk: pad with silence so the analyzer
                // still sees the standard chunk length.
                for value in &mut chunk[filled..] {
                    *value = 0;
                }
                break;
            }
            filled += read;
        }

        self.bytes += chunk.len() as u64;
        Ok(Some(chunk))
    }

    pub fn bytes_read(&self) -> u64 {
        self.bytes
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_config_from_input_keeps_args() {
        let input = FfmpegInput {
            path: "rtsp://example.invalid/cam".into(),
            input_args: strazh_core::ArgList::List(vec!["-rtsp_transport".into(), "tcp".into()]),
            global_args: strazh_core::ArgList::List(vec!["-hwaccel".into(), "vaapi".into()]),
            ..FfmpegInput::default()
        };
        let config = AudioCaptureConfig::from_input(&input, "ffmpeg");
        assert_eq!(config.input, input.path);
        assert_eq!(config.input_args, input.input_args.to_vec());
        assert_eq!(config.global_args, input.global_args.to_vec());
        assert!(!config.realtime);
    }
}
