//! `strazh-bench` measures the two costs the rewrite can influence directly:
//! how long it takes to get a decoded frame, and how long motion detection
//! takes. It deliberately uses the same FFmpeg rawvideo pipe as Frigate so the
//! numbers are comparable on the same host and the same stream.

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};
use strazh_capture::{CaptureConfig, CaptureMode, FfmpegSource, HwAccel, RecordOutput};
use strazh_core::{Frame, MotionConfig, PixelFormat};
use strazh_motion::MotionDetector;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ModeArg {
    Full,
    Keyframe,
}

#[derive(Parser, Debug)]
#[command(
    name = "strazh-bench",
    about = "Benchmark capture + motion detection for the strazh rewrite",
    version
)]
struct Args {
    /// Input file or URL. Required unless --self-test is used.
    #[arg(long)]
    input: Option<String>,

    /// Detect frame width written by FFmpeg.
    #[arg(long, default_value_t = 1280)]
    width: u32,

    /// Detect frame height written by FFmpeg.
    #[arg(long, default_value_t = 720)]
    height: u32,

    /// Detect frame rate.
    #[arg(long, default_value_t = 5)]
    fps: u32,

    /// Decode mode: `full` decodes every frame; `keyframe` uses
    /// `-skip_frame nokey` (motion-only cameras).
    #[arg(long, value_enum, default_value_t = ModeArg::Full)]
    mode: ModeArg,

    /// Optional directory for segment recording (`-c:v copy` remux).
    #[arg(long)]
    record_dir: Option<String>,

    /// Camera name used in segment filenames.
    #[arg(long, default_value = "bench")]
    camera: String,

    /// Read the input at native frame rate (`-re`). Useful for local files.
    #[arg(long)]
    realtime: bool,

    /// How long to run, in seconds.
    #[arg(long, default_value_t = 30)]
    duration: u64,

    /// Target height of the motion analysis frame (Frigate default: 180).
    #[arg(long, default_value_t = 180)]
    motion_height: u32,

    /// Motion pixel threshold.
    #[arg(long, default_value_t = 30)]
    threshold: u8,

    /// Minimum motion component area at motion resolution.
    #[arg(long, default_value_t = 10)]
    min_area: u32,

    /// Emit one JSON object instead of a human-readable report.
    #[arg(long)]
    json: bool,

    /// Run a synthetic benchmark without FFmpeg.
    #[arg(long)]
    self_test: bool,

    /// Optional FFmpeg hwaccel (`videotoolbox`, `vaapi`, `cuda`, `qsv`, ...).
    #[arg(long)]
    hwaccel: Option<String>,

    /// FFmpeg binary. Frigate's container keeps it outside `$PATH`.
    #[arg(long, default_value = "ffmpeg")]
    ffmpeg: String,

    /// Extra FFmpeg input arguments, e.g. `-skip_frame nokey` for motion-only
    /// cameras. Repeat the flag for multiple arguments.
    #[arg(long = "input-arg")]
    input_args: Vec<String>,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let args = Args::parse();

    if args.self_test {
        self_test(&args)
    } else {
        bench(&args)
    }
}

fn motion_config(args: &Args) -> MotionConfig {
    MotionConfig {
        enabled: true,
        threshold: args.threshold,
        contour_area: args.min_area,
        frame_height: args.motion_height,
        frame_alpha: 0.05,
        improve_contrast: false,
        ..MotionConfig::default()
    }
}

fn bench(args: &Args) -> Result<()> {
    let input = args
        .input
        .clone()
        .context("--input is required unless --self-test is used")?;

    let loop_input = !input.contains("://");
    let hwaccel = args
        .hwaccel
        .as_deref()
        .and_then(|value| HwAccel::parse(value, None));

    let capture = CaptureConfig {
        input: input.clone(),
        width: args.width,
        height: args.height,
        fps: args.fps,
        mode: match args.mode {
            ModeArg::Full => CaptureMode::Full,
            ModeArg::Keyframe => CaptureMode::Keyframe,
        },
        record: args.record_dir.as_ref().map(|directory| RecordOutput {
            directory: directory.clone(),
            filename_pattern: format!("{}@%Y%m%d%H%M%S%z.mp4", args.camera),
            segment_time: 10,
            copy_audio: false,
        }),
        ffmpeg_path: args.ffmpeg.clone(),
        hwaccel: None,
        hwaccel_args: hwaccel
            .as_ref()
            .map(HwAccel::input_args)
            .unwrap_or_default(),
        hwaccel_filter: hwaccel
            .as_ref()
            .and_then(HwAccel::filter_prefix)
            .map(str::to_string),
        input_args: args.input_args.clone(),
        realtime: args.realtime,
        loop_input,
    };

    let mut source = FfmpegSource::spawn(&capture)?;
    let ffmpeg_pid = source.pid();
    tracing::info!(ffmpeg_pid, "ffmpeg started");

    let mut detector = MotionDetector::new(args.width, args.height, motion_config(args));

    let started = Instant::now();
    let cpu_before = cpu_times_self();

    let mut decode_ms = Vec::new();
    let mut motion_ms = Vec::new();
    let mut box_counts = Vec::new();
    let mut frames = 0u64;
    let mut total_boxes = 0u64;

    while started.elapsed() < Duration::from_secs(args.duration) {
        let t0 = Instant::now();
        let Some(frame) = source.next_frame()? else {
            break;
        };
        let t1 = Instant::now();

        let result = detector.detect(&frame);
        let t2 = Instant::now();

        decode_ms.push(t1.duration_since(t0).as_secs_f64() * 1000.0);
        motion_ms.push(t2.duration_since(t1).as_secs_f64() * 1000.0);
        box_counts.push(result.boxes.len() as u64);
        total_boxes += result.boxes.len() as u64;
        frames += 1;
    }

    let wall = started.elapsed().as_secs_f64();
    let (user, sys) = cpu_times_self();
    let cpu_user = (user - cpu_before.0).max(0.0);
    let cpu_sys = (sys - cpu_before.1).max(0.0);

    // Drop kills and reaps ffmpeg; RUSAGE_CHILDREN then accounts for its CPU.
    drop(source);
    let (child_user, child_sys) = cpu_times_children();

    let decode = summarize(decode_ms);
    let motion = summarize(motion_ms);
    let boxes = summarize(box_counts.iter().map(|v| *v as f64).collect());

    if args.json {
        println!(
            concat!(
                "{{",
                "\"input\":\"{}\",",
                "\"frames\":{},",
                "\"wall_s\":{:.3},",
                "\"fps\":{:.2},",
                "\"decode_ms\":{{\"avg\":{:.3},\"p50\":{:.3},\"p95\":{:.3},\"max\":{:.3}}},",
                "\"motion_ms\":{{\"avg\":{:.3},\"p50\":{:.3},\"p95\":{:.3},\"max\":{:.3}}},",
                "\"boxes\":{{\"avg\":{:.2},\"max\":{:.0},\"total\":{}}},",
                "\"ffmpeg_pid\":{},",
                "\"cpu_user_s\":{:.3},",
                "\"cpu_sys_s\":{:.3},",
                "\"cpu_children_user_s\":{:.3},",
                "\"cpu_children_sys_s\":{:.3},",
                "\"cpu_pct_one_core\":{:.1},",
                "\"cpu_total_pct_one_core\":{:.1}",
                "}}"
            ),
            input.replace('"', "\\\""),
            frames,
            wall,
            if wall > 0.0 {
                frames as f64 / wall
            } else {
                0.0
            },
            decode.avg,
            decode.p50,
            decode.p95,
            decode.max,
            motion.avg,
            motion.p50,
            motion.p95,
            motion.max,
            boxes.avg,
            boxes.max,
            total_boxes,
            ffmpeg_pid,
            cpu_user,
            cpu_sys,
            child_user,
            child_sys,
            if wall > 0.0 {
                (cpu_user + cpu_sys) / wall * 100.0
            } else {
                0.0
            },
            if wall > 0.0 {
                (cpu_user + cpu_sys + child_user + child_sys) / wall * 100.0
            } else {
                0.0
            }
        );
        return Ok(());
    }

    println!("=== strazh-bench ===");
    println!("input:        {input}");
    println!(
        "capture:      {}x{} @ {} fps{}",
        args.width,
        args.height,
        args.fps,
        match &args.hwaccel {
            Some(h) => format!(" (hwaccel: {h})"),
            None => String::new(),
        }
    );
    println!(
        "motion:       {}x{} (factor {}) threshold {} min_area {}",
        detector.mw, detector.mh, detector.factor, args.threshold, args.min_area
    );
    println!(
        "frames:       {} in {:.2} s ({:.2} fps)",
        frames,
        wall,
        if wall > 0.0 {
            frames as f64 / wall
        } else {
            0.0
        }
    );
    println!(
        "decode+read:  avg {:.2} ms  p50 {:.2}  p95 {:.2}  max {:.2}",
        decode.avg, decode.p50, decode.p95, decode.max
    );
    println!(
        "motion:       avg {:.2} ms  p50 {:.2}  p95 {:.2}  max {:.2}",
        motion.avg, motion.p50, motion.p95, motion.max
    );
    println!(
        "motion boxes: avg {:.2}  max {:.0}  total {}",
        boxes.avg, boxes.max, total_boxes
    );
    println!(
        "cpu (self):   user {:.3} s + sys {:.3} s = {:.3} s ({:.1}% of one core)",
        cpu_user,
        cpu_sys,
        cpu_user + cpu_sys,
        if wall > 0.0 {
            (cpu_user + cpu_sys) / wall * 100.0
        } else {
            0.0
        }
    );
    println!(
        "cpu (ffmpeg): user {:.3} s + sys {:.3} s = {:.3} s ({:.1}% of one core)",
        child_user,
        child_sys,
        child_user + child_sys,
        if wall > 0.0 {
            (child_user + child_sys) / wall * 100.0
        } else {
            0.0
        }
    );
    println!(
        "cpu (total):  {:.3} s ({:.1}% of one core)",
        cpu_user + cpu_sys + child_user + child_sys,
        if wall > 0.0 {
            (cpu_user + cpu_sys + child_user + child_sys) / wall * 100.0
        } else {
            0.0
        }
    );
    println!();
    println!(
        "note: ffmpeg pid was {ffmpeg_pid}; its CPU is included above via \
         RUSAGE_CHILDREN after the child is reaped."
    );

    Ok(())
}

fn self_test(args: &Args) -> Result<()> {
    let width = 1280u32;
    let height = 720u32;
    let mut detector = MotionDetector::new(width, height, motion_config(args));

    let mut motion_ms = Vec::new();
    let mut frames = 0u64;
    let mut detected_after_move = 0u64;

    for i in 0..120u32 {
        // Static scene for the first 60 frames, then a square moving right.
        let square = if i >= 60 {
            let x = 100 + (i - 60) * 8;
            Some((x, 300, 120, 120))
        } else {
            None
        };

        let frame = synthetic_frame(width, height, square, i as i64 * 200_000)?;
        let t0 = Instant::now();
        let result = detector.detect(&frame);
        let elapsed = t0.elapsed().as_secs_f64() * 1000.0;

        if i >= 60 && !result.boxes.is_empty() {
            detected_after_move += 1;
        }

        motion_ms.push(elapsed);
        frames += 1;
    }

    let stats = summarize(motion_ms);
    println!("=== strazh-bench self-test ===");
    println!("frames:       {} synthetic {}x{}", frames, width, height);
    println!(
        "motion:       avg {:.2} ms  p50 {:.2}  p95 {:.2}  max {:.2}",
        stats.avg, stats.p50, stats.p95, stats.max
    );
    println!(
        "detections:   {} / 60 frames after the square started moving",
        detected_after_move
    );

    if detected_after_move < 50 {
        anyhow::bail!(
            "self-test failed: motion was detected in only {detected_after_move}/60 frames"
        );
    }

    println!("result:       OK");
    Ok(())
}

fn synthetic_frame(
    width: u32,
    height: u32,
    square: Option<(u32, u32, u32, u32)>,
    pts: i64,
) -> Result<Frame> {
    let pixels = (width * height) as usize;
    let mut data = vec![128u8; pixels * 3 / 2];
    data[..pixels].fill(50);

    if let Some((x0, y0, w, h)) = square {
        for y in y0..(y0 + h).min(height) {
            for x in x0..(x0 + w).min(width) {
                data[(y * width + x) as usize] = 220;
            }
        }
    }

    Ok(Frame::new(width, height, PixelFormat::Yuv420p, pts, data)?)
}

#[derive(Debug, Default)]
struct Summary {
    avg: f64,
    p50: f64,
    p95: f64,
    max: f64,
}

fn summarize(mut values: Vec<f64>) -> Summary {
    if values.is_empty() {
        return Summary::default();
    }

    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let sum: f64 = values.iter().sum();
    let n = values.len();

    Summary {
        avg: sum / n as f64,
        p50: values[((n - 1) as f64 * 0.50).round() as usize],
        p95: values[((n - 1) as f64 * 0.95).round() as usize],
        max: values[n - 1],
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
