//! `nvr-core` — the NVR binary.
//!
//! M2 scope: config-driven capture + motion + optional segment recording with
//! a per-camera supervisor. Object detection, tracking and the API come later.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use nvr_capture::{CaptureConfig, CaptureMode, FfmpegSource, RecordOutput};
use nvr_core::{CameraConfig, NvrConfig};
use nvr_motion::MotionDetector;

static STOP: AtomicBool = AtomicBool::new(false);

#[derive(Parser, Debug)]
#[command(
    name = "nvr-core",
    version,
    about = "Rust NVR core (Frigate-compatible)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Parse a config and print the effective per-camera plan.
    Validate {
        /// Path to a Frigate-compatible YAML config.
        #[arg(long, short)]
        config: String,
    },

    /// Run capture + motion (+ optional recording) until stopped.
    Run {
        /// Path to a Frigate-compatible YAML config.
        #[arg(long, short)]
        config: String,

        /// Run duration in seconds; 0 means until Ctrl-C.
        #[arg(long, default_value_t = 0)]
        duration: u64,

        /// FFmpeg binary.
        #[arg(long, default_value = "ffmpeg")]
        ffmpeg: String,

        /// Directory for segment recording. Omit to disable recording.
        #[arg(long)]
        record_dir: Option<String>,

        /// Only these cameras (repeatable). Empty means all enabled cameras.
        #[arg(long = "camera")]
        cameras: Vec<String>,

        /// Stats log interval in seconds.
        #[arg(long, default_value_t = 5)]
        stats_interval: u64,

        /// Restart a camera when no frame arrives for this many seconds.
        #[arg(long, default_value_t = 20)]
        stall_timeout: u64,
    },
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();

    match cli.command {
        Command::Validate { config } => validate(&config),
        Command::Run {
            config,
            duration,
            ffmpeg,
            record_dir,
            cameras,
            stats_interval,
            stall_timeout,
        } => run(
            &config,
            duration,
            RunOptions {
                ffmpeg,
                record_dir,
                stats_interval: Duration::from_secs(stats_interval.max(1)),
                stall_timeout: Duration::from_secs(stall_timeout.max(1)),
            },
            cameras,
        ),
    }
}

fn validate(path: &str) -> Result<()> {
    let config = NvrConfig::load(path).with_context(|| format!("failed to load config {path}"))?;

    println!("config:    {path}");
    println!("cameras:   {}", config.cameras.len());
    println!("birdseye:  enabled={}", config.birdseye.enabled);
    println!("mqtt:      enabled={}", config.mqtt.enabled);
    println!("auth:      enabled={}", config.auth.enabled);
    println!("objects:   {:?}", config.objects.track);
    println!();
    println!(
        "{:<24} {:>6} {:>4} {:>9} {:<18} {:<9} input",
        "camera", "detect", "fps", "size", "record", "capture"
    );

    for camera in config.cameras.values() {
        let capture = if camera.detect.enabled {
            "full"
        } else {
            "keyframe"
        };

        let record = if camera.record.enabled {
            &camera.record
        } else {
            &config.record
        };

        let record_summary = if record.has_recordings() {
            format!(
                "all:{}d motion:{}d",
                record.continuous_days(),
                record.motion_days()
            )
        } else {
            "off".to_string()
        };

        println!(
            "{:<24} {:>6} {:>4} {:>4}x{:<4} {:<18} {:<9} {}",
            camera.name,
            if camera.detect.enabled { "on" } else { "off" },
            camera.detect.fps,
            camera.detect.width,
            camera.detect.height,
            record_summary,
            capture,
            camera.input_path().unwrap_or("<none>"),
        );
    }

    Ok(())
}

#[derive(Debug, Clone)]
struct RunOptions {
    ffmpeg: String,
    record_dir: Option<String>,
    stats_interval: Duration,
    stall_timeout: Duration,
}

fn run(config_path: &str, duration: u64, options: RunOptions, only: Vec<String>) -> Result<()> {
    let config = Arc::new(
        NvrConfig::load(config_path)
            .with_context(|| format!("failed to load config {config_path}"))?,
    );

    install_sigint();

    let wall_start = Instant::now();
    let cpu_start = cpu_times_self();

    if duration > 0 {
        let duration = Duration::from_secs(duration);
        std::thread::spawn(move || {
            let end = Instant::now() + duration;
            while Instant::now() < end && !STOP.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
            }
            STOP.store(true, Ordering::SeqCst);
        });
    }

    let mut handles = Vec::new();

    for camera in config.cameras.values() {
        if !camera.enabled {
            continue;
        }
        if !only.is_empty() && !only.contains(&camera.name) {
            continue;
        }

        let camera = camera.clone();
        let config = Arc::clone(&config);
        let options = options.clone();
        handles.push(std::thread::spawn(move || {
            run_camera(camera, config, options);
        }));
    }

    if handles.is_empty() {
        anyhow::bail!("no cameras selected");
    }

    tracing::info!(
        cameras = handles.len(),
        duration_s = duration,
        record_dir = ?options.record_dir,
        "nvr-core started"
    );

    for handle in handles {
        let _ = handle.join();
    }

    let wall = wall_start.elapsed().as_secs_f64().max(0.001);
    let (self_user, self_sys) = cpu_times_self();
    let (child_user, child_sys) = cpu_times_children();
    let cpu_self = (self_user - cpu_start.0).max(0.0) + (self_sys - cpu_start.1).max(0.0);
    let cpu_children = child_user + child_sys;
    let cpu_total = cpu_self + cpu_children;

    tracing::info!(
        wall_s = wall,
        cpu_self_s = cpu_self,
        cpu_children_s = cpu_children,
        cpu_total_s = cpu_total,
        cpu_pct_one_core = cpu_total / wall * 100.0,
        "cpu summary"
    );
    tracing::info!("nvr-core stopped");
    Ok(())
}

fn run_camera(camera: CameraConfig, config: Arc<NvrConfig>, options: RunOptions) {
    let mut backoff = 1u64;

    while !STOP.load(Ordering::Relaxed) {
        let started = Instant::now();

        match run_camera_once(&camera, &config, &options) {
            Ok(()) => tracing::info!(camera = %camera.name, "source ended"),
            Err(err) => tracing::warn!(camera = %camera.name, error = %err, "camera error"),
        }

        if STOP.load(Ordering::Relaxed) {
            break;
        }

        // A long healthy run resets the backoff.
        if started.elapsed() >= Duration::from_secs(60) {
            backoff = 1;
        }

        tracing::warn!(
            camera = %camera.name,
            backoff_s = backoff,
            "restarting capture"
        );
        sleep_interruptible(Duration::from_secs(backoff));
        backoff = (backoff * 2).min(30);
    }
}

struct StallWatchdog {
    done: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl StallWatchdog {
    fn spawn(pid: u32, start: Instant, timeout: Duration, last_frame: Arc<AtomicU64>) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&done);

        let handle = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) && !STOP.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));

                let elapsed_ms = start.elapsed().as_millis() as u64;
                let last = last_frame.load(Ordering::Relaxed);
                if elapsed_ms.saturating_sub(last) >= timeout.as_millis() as u64 {
                    tracing::warn!(
                        pid,
                        timeout_s = timeout.as_secs(),
                        "no frames; terminating ffmpeg"
                    );

                    #[cfg(unix)]
                    unsafe {
                        libc::kill(pid as i32, libc::SIGTERM);
                    }

                    break;
                }
            }
        });

        Self {
            done,
            handle: Some(handle),
        }
    }
}

impl Drop for StallWatchdog {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn run_camera_once(camera: &CameraConfig, config: &NvrConfig, options: &RunOptions) -> Result<()> {
    let input = camera
        .input_path()
        .with_context(|| format!("camera {} has no input", camera.name))?
        .to_string();
    let realtime = !input.contains("://");

    let mode = if camera.detect.enabled {
        CaptureMode::Full
    } else {
        CaptureMode::Keyframe
    };

    let record = if camera.record_enabled(&config.record) {
        options.record_dir.as_ref().map(|directory| RecordOutput {
            directory: directory.clone(),
            filename_pattern: format!("{}@%Y%m%d%H%M%S%z.mp4", camera.name),
            segment_time: 10,
            copy_audio: false,
        })
    } else {
        None
    };

    let capture = CaptureConfig {
        input,
        width: camera.detect.width,
        height: camera.detect.height,
        fps: camera.detect.fps,
        mode,
        record,
        ffmpeg_path: options.ffmpeg.clone(),
        hwaccel: None,
        input_args: camera.input_args(),
        realtime,
        loop_input: false,
    };

    let mut source = FfmpegSource::spawn(&capture)?;
    tracing::info!(
        camera = %camera.name,
        mode = ?mode,
        fps = camera.detect.fps,
        ffmpeg_pid = source.pid(),
        "capture started"
    );

    let mut detector = MotionDetector::new(
        camera.detect.width,
        camera.detect.height,
        camera.motion.clone(),
    );
    detector.set_mask_from_config(
        &camera.motion.mask,
        camera.detect.width,
        camera.detect.height,
    );

    let started = Instant::now();
    let last_frame_ms = Arc::new(AtomicU64::new(0));
    let _watchdog = StallWatchdog::spawn(
        source.pid(),
        started,
        options.stall_timeout,
        Arc::clone(&last_frame_ms),
    );

    let mut last_report = Instant::now();
    let mut frames = 0u64;
    let mut boxes_total = 0u64;
    let mut motion_avg = 0.0f64;

    while !STOP.load(Ordering::Relaxed) {
        let Some(frame) = source.next_frame()? else {
            break;
        };
        last_frame_ms.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);

        let t0 = Instant::now();
        let result = detector.detect(&frame);
        let motion_ms = t0.elapsed().as_secs_f64() * 1000.0;

        motion_avg = motion_avg * 0.95 + motion_ms * 0.05;
        frames += 1;
        boxes_total += result.boxes.len() as u64;

        if last_report.elapsed() >= options.stats_interval {
            let elapsed = started.elapsed().as_secs_f64().max(0.001);
            tracing::info!(
                camera = %camera.name,
                frames,
                fps = frames as f64 / elapsed,
                motion_ms = motion_avg,
                boxes_total,
                calibrating = result.calibrating,
                "stats"
            );
            last_report = Instant::now();
        }
    }

    Ok(())
}

fn sleep_interruptible(duration: Duration) {
    let end = Instant::now() + duration;
    while Instant::now() < end && !STOP.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(unix)]
fn cpu_times_self() -> (f64, f64) {
    read_rusage(libc::RUSAGE_SELF)
}

#[cfg(unix)]
fn cpu_times_children() -> (f64, f64) {
    read_rusage(libc::RUSAGE_CHILDREN)
}

#[cfg(unix)]
fn read_rusage(who: libc::c_int) -> (f64, f64) {
    // SAFETY: `getrusage` fills a zeroed `rusage`; the return value is checked.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(who, &mut usage) == 0 {
            let user = usage.ru_utime.tv_sec as f64 + usage.ru_utime.tv_usec as f64 / 1_000_000.0;
            let sys = usage.ru_stime.tv_sec as f64 + usage.ru_stime.tv_usec as f64 / 1_000_000.0;
            return (user, sys);
        }
    }

    (0.0, 0.0)
}

#[cfg(not(unix))]
fn cpu_times_self() -> (f64, f64) {
    (0.0, 0.0)
}

#[cfg(not(unix))]
fn cpu_times_children() -> (f64, f64) {
    (0.0, 0.0)
}

#[cfg(unix)]
fn install_sigint() {
    // SAFETY: installing a handler that only stores into an atomic.
    unsafe {
        libc::signal(
            libc::SIGINT,
            handle_sigint as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_sigint as *const () as libc::sighandler_t,
        );
    }
}

#[cfg(unix)]
extern "C" fn handle_sigint(_signal: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

#[cfg(not(unix))]
fn install_sigint() {}
