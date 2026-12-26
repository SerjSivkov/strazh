//! `strazh` — the NVR binary.
//!
//! M2 scope: config-driven capture + motion + optional segment recording with
//! a per-camera supervisor. Object detection, tracking and the API come later.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use strazh_api::{ApiState, EventBus, Stats};
use strazh_capture::{CaptureConfig, CaptureMode, FfmpegSource, HwAccel, RecordOutput};
use strazh_core::{CameraConfig, NvrConfig, Rect};
#[cfg(feature = "openvino")]
use strazh_detect::OpenVinoDetector;
#[cfg(feature = "ort-dynamic")]
use strazh_detect::OrtDetector;
#[cfg(unix)]
use strazh_detect::SidecarDetector;
use strazh_detect::{
    crop_yuv_to_rgb, detection_to_rect, get_cluster_candidates, get_cluster_region_with_grid,
    get_min_region_size, is_object_filtered, prepare_tensor, reduce_detections, DType, Detector,
    InputSpec, Layout, ModelPixelFormat, NmsConfig, ObjectFilters, OnnxDetector, OutputFormat,
    ScoredDetection,
};
use strazh_events::{
    event_json, kind_str, save_snapshot, EventChangeKind, EventConfig, EventManager, MqttPublisher,
    SnapshotConfig,
};
#[cfg(feature = "ort-dynamic")]
use strazh_face::{
    align_face, distance, init_environment, load_rgb, recognize_faces, save_rgb, EmbeddingSpec,
    FaceConfig, FaceEmbedder, OnnxEmbedder, RecognizedFace, YuNetDetector,
};
use strazh_motion::{DebugDump, MotionDetector};
use strazh_record::{
    export_clip, load_segments, PreviewConfig, PreviewWriter, RecordDb, RecordManager,
    RetentionConfig,
};
use strazh_track::{TrackConfig, Tracker, ZoneTracker};

#[path = "../face.rs"]
mod face;
#[cfg(feature = "ort-dynamic")]
use face::{apply_face_results, build_face_runtime, queue_face_job, start_face_worker, FaceShared};
use face::{FaceEmbeddingArg, FaceOptions};

#[path = "../labels.rs"]
mod labels;
#[cfg(feature = "openvino")]
use labels::coco91_labels;
use labels::coco_labels;

#[path = "../enrichment_mod.rs"]
mod enrichment;
use enrichment::{EnrichmentJob, EnrichmentWorker};

#[cfg(feature = "ort-dynamic")]
#[path = "../telegram_mod.rs"]
mod telegram;
#[cfg(feature = "ort-dynamic")]
use telegram::TelegramNotifier;

static STOP: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum DetectorArg {
    None,
    Onnx,
    Ort,
    Openvino,
    Sidecar,
}

#[derive(Parser, Debug)]
#[command(name = "strazh", version, about = "Rust NVR core (Frigate-compatible)")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
#[allow(clippy::large_enum_variant)]
enum Command {
    /// Parse a config and print the effective per-camera plan.
    Validate {
        /// Path to a Frigate-compatible YAML config (optional when imported into SQLite).
        #[arg(long, short)]
        config: Option<String>,
    },

    /// Run capture + motion (+ optional recording) until stopped.
    Run {
        /// Path to a Frigate-compatible YAML config (optional when imported into SQLite).
        #[arg(long, short)]
        config: Option<String>,

        /// Run duration in seconds; 0 means until Ctrl-C.
        #[arg(long, default_value_t = 0)]
        duration: u64,

        /// FFmpeg binary.
        #[arg(long, default_value = "ffmpeg")]
        ffmpeg: String,

        /// Hardware decode: auto, none, vaapi, qsv, cuda, videotoolbox.
        #[arg(long, default_value = "auto")]
        hwaccel: String,

        /// VAAPI render node (default /dev/dri/renderD128).
        #[arg(long)]
        hwaccel_device: Option<String>,

        /// Directory for segment recording. Omit to disable recording.
        #[arg(long)]
        record_dir: Option<String>,

        /// Only record these cameras (repeatable). Empty = all cameras.
        /// Use to avoid recording low-value cameras and filling the disk.
        #[arg(long = "record-camera")]
        record_cameras: Vec<String>,

        /// Frigate-style recordings directory
        /// (`recordings/YYYY-MM-DD/HH/<cam>/<ts>.mp4`). Requires `--record-dir`.
        #[arg(long)]
        recordings_dir: Option<String>,

        /// SQLite index path (default: `<recordings_dir>/../frigate.db`).
        #[arg(long)]
        db_path: Option<String>,

        /// Delete recordings older than this many days.
        #[arg(long, default_value_t = 3)]
        retain_days: u32,

        /// Directory for event JPEG snapshots. Omit to disable snapshots.
        #[arg(long)]
        snapshot_dir: Option<String>,

        /// Directory for preview frames (JPEG, 1 fps). Omit to disable.
        #[arg(long)]
        preview_dir: Option<String>,

        /// Directory for birdseye mosaic JPEG. Omit to disable.
        #[arg(long)]
        birdseye_dir: Option<String>,

        /// Preview frames per second.
        #[arg(long, default_value_t = 1.0)]
        preview_fps: f32,

        /// Dump motion frames/boxes (PGM + JSON) for debugging.
        #[arg(long)]
        debug_dir: Option<String>,

        /// Dump every N frames; 0 means only frames with motion/calibration.
        #[arg(long, default_value_t = 0)]
        debug_every: u64,

        /// Maximum dumps per camera; 0 means unlimited.
        #[arg(long, default_value_t = 200)]
        debug_max: u64,

        /// Cache directory for generated HLS playlists (default: temp dir).
        #[arg(long)]
        vod_dir: Option<String>,

        /// Face training images and faces.db. Enables face recognition.
        #[arg(long)]
        faces_dir: Option<String>,

        /// YuNet face detector ONNX model.
        #[arg(long)]
        face_model: Option<String>,

        /// Face embedding ONNX model (FaceNet or ArcFace).
        #[arg(long)]
        face_embedding: Option<String>,

        /// Embedding model kind.
        #[arg(long, value_enum, default_value_t = FaceEmbeddingArg::Facenet)]
        face_embedding_kind: FaceEmbeddingArg,

        /// Shared ONNX Runtime for face models (defaults to --onnx-lib).
        #[arg(long)]
        face_lib: Option<String>,

        /// Only these cameras (repeatable). Empty means all enabled cameras.
        #[arg(long = "camera")]
        cameras: Vec<String>,

        /// Stats log interval in seconds.
        #[arg(long, default_value_t = 5)]
        stats_interval: u64,

        /// Restart a camera when no frame arrives for this many seconds.
        #[arg(long, default_value_t = 20)]
        stall_timeout: u64,

        /// Detection backend.
        #[arg(long, value_enum, default_value_t = DetectorArg::None)]
        detector: DetectorArg,

        /// ONNX model path (required with `--detector onnx` or `ort`),
        /// or OpenVINO IR `.xml` with `--detector openvino`.
        #[arg(long)]
        model: Option<String>,

        /// OpenVINO IR `.bin` weights (required with `--detector openvino`).
        #[arg(long)]
        model_bin: Option<String>,

        /// Shared ONNX Runtime library for `--detector ort`
        /// (e.g. `sherpa_onnx/lib/libonnxruntime.so`).
        #[arg(long)]
        onnx_lib: Option<String>,

        /// Unix socket of the detector sidecar (Coral/Hailo/DeepX).
        #[arg(long)]
        sidecar_socket: Option<String>,

        /// OpenVINO device (`CPU`, `GPU`, `NPU`).
        #[arg(long, default_value = "CPU")]
        openvino_device: String,

        /// Detector confidence threshold.
        #[arg(long, default_value_t = 0.25)]
        confidence: f32,

        /// Maximum detector regions per frame.
        #[arg(long, default_value_t = 4)]
        max_regions: usize,

        /// Serve the HTTP API while running (e.g. `127.0.0.1:5000`).
        #[arg(long)]
        api_addr: Option<String>,

        /// go2rtc base URL for live HLS (e.g. https://nvr.example.com:1984).
        #[arg(long)]
        live_url: Option<String>,
    },

    /// Serve only the HTTP API (version, config, stats).
    Serve {
        /// Path to a Frigate-compatible YAML config (optional when imported into SQLite).
        #[arg(long, short)]
        config: Option<String>,

        /// Listen address.
        #[arg(long, default_value = "127.0.0.1:5000")]
        addr: String,

        /// SQLite recordings index.
        #[arg(long)]
        db_path: Option<String>,

        /// Preview frames directory.
        #[arg(long)]
        preview_dir: Option<String>,

        /// Birdseye mosaic directory.
        #[arg(long)]
        birdseye_dir: Option<String>,

        /// Event snapshots directory.
        #[arg(long)]
        snapshot_dir: Option<String>,

        /// Cache directory for generated HLS playlists (default: temp dir).
        #[arg(long)]
        vod_dir: Option<String>,

        /// Face training images and faces.db.
        #[arg(long)]
        faces_dir: Option<String>,

        /// FFmpeg binary for frame extraction.
        #[arg(long, default_value = "ffmpeg")]
        ffmpeg: String,

        /// go2rtc base URL for live HLS.
        #[arg(long)]
        live_url: Option<String>,
    },

    /// Export a time range from indexed recordings into one MP4.
    Clip {
        /// SQLite index path (`frigate.db`).
        #[arg(long)]
        db: String,

        /// Camera name as stored in the index.
        #[arg(long)]
        camera: String,

        /// Range start, Unix seconds.
        #[arg(long)]
        start: f64,

        /// Range end, Unix seconds.
        #[arg(long)]
        end: f64,

        /// Output MP4 path.
        #[arg(long)]
        output: String,

        /// Stream type to use (`main` or `sub`).
        #[arg(long, default_value = "main")]
        stream: String,

        /// FFmpeg binary.
        #[arg(long, default_value = "ffmpeg")]
        ffmpeg: String,

        /// Directory for the temporary concat list (default: output parent).
        #[arg(long)]
        work_dir: Option<String>,
    },

    /// Benchmark face detection and embeddings on an image.
    Face {
        /// Image file (JPEG/PNG/WebP).
        #[arg(long)]
        image: String,

        /// YuNet detector ONNX model.
        #[arg(long)]
        model: String,

        /// Embedding ONNX model (FaceNet or ArcFace).
        #[arg(long)]
        embedding: String,

        /// Embedding model kind.
        #[arg(long, value_enum, default_value_t = FaceEmbeddingArg::Arcface)]
        embedding_kind: FaceEmbeddingArg,

        /// Shared ONNX Runtime library.
        #[arg(long)]
        lib: String,

        /// Timed runs (after one warm-up).
        #[arg(long, default_value_t = 3)]
        repeat: u32,

        /// Second image; prints embedding distance between the largest faces.
        #[arg(long)]
        compare: Option<String>,

        /// Save the aligned crop of the first face (PNG/JPEG).
        #[arg(long)]
        save_aligned: Option<String>,

        /// Aligned crop size; 0 uses the embedder input size.
        #[arg(long, default_value_t = 0)]
        aligned_size: u32,
    },

    /// Lightweight health probe for Docker HEALTHCHECK (M21.2).
    Health {
        /// Base URL, default http://127.0.0.1:5000.
        #[arg(long, default_value = "http://127.0.0.1:5000")]
        url: String,
    },

    /// Online SQLite backup / restore (M16.1).
    Db {
        #[command(subcommand)]
        action: DbAction,
    },

    /// Import YAML config + SQLite settings into the canonical config blob (M17.1).
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
}

#[derive(Debug, clap::Subcommand)]
enum ConfigAction {
    /// Import YAML config and existing settings keys into `config.json` in SQLite.
    Import {
        /// Source YAML config.
        #[arg(long)]
        config: String,
        /// Target SQLite database.
        #[arg(long)]
        db: String,
    },
}

#[derive(Debug, clap::Subcommand)]
enum DbAction {
    /// Create a consistent online backup of a live WAL database.
    Backup {
        /// Source SQLite database (e.g. /media/frigate/strazh/strazh.db).
        #[arg(long)]
        db: String,
        /// Destination backup file.
        #[arg(long)]
        output: String,
    },
    /// Restore a backup over a stopped database (atomic rename).
    Restore {
        /// Backup file created by `db backup`.
        #[arg(long)]
        backup: String,
        /// Destination SQLite database (Strazh must be stopped).
        #[arg(long)]
        db: String,
    },
}

/// Merge existing SQLite settings overrides into the parsed config (M17.1).
fn import_config(config_path: &str, db_path: &str) -> Result<()> {
    let mut config =
        NvrConfig::load(config_path).with_context(|| format!("failed to load {config_path}"))?;
    let mut db = RecordDb::open(db_path).context("open recordings database")?;

    if let Some(json) = db.get_setting("camera_names")? {
        if let Ok(names) = serde_json::from_str::<std::collections::BTreeMap<String, String>>(&json)
        {
            for (name, friendly) in names {
                if let Some(cam) = config.cameras.get_mut(&name) {
                    cam.friendly_name = friendly;
                }
            }
        }
    }
    if let Some(json) = db.get_setting("camera_groups")? {
        if let Ok(groups) = serde_json::from_str::<strazh_api::CameraGroups>(&json) {
            config.camera_groups.groups = groups.groups.clone();
            for (name, group) in groups.camera_groups {
                if let Some(cam) = config.cameras.get_mut(&name) {
                    cam.group = group;
                }
            }
        }
    }
    if let Some(json) = db.get_setting("camera_order")? {
        if let Ok(order) = serde_json::from_str::<Vec<String>>(&json) {
            let mut cameras = std::collections::BTreeMap::new();
            for name in order {
                if let Some(cam) = config.cameras.remove(&name) {
                    cameras.insert(name.clone(), cam);
                }
            }
            // Cameras missing from the stored order keep config order at the end.
            for (name, cam) in config.cameras {
                cameras.entry(name.clone()).or_insert(cam);
            }
            config.cameras = cameras;
        }
    }
    if let Some(json) = db.get_setting("camera_state")? {
        if let Ok(state) = serde_json::from_str::<strazh_api::CameraState>(&json) {
            for name in state.disabled {
                if let Some(cam) = config.cameras.get_mut(&name) {
                    cam.enabled = false;
                }
            }
            // Deleted cameras are removed from config.cameras (irreversible).
            for name in state.deleted {
                config.cameras.remove(&name);
            }
        }
    }
    if let Some(json) = db.get_setting("record_cameras")? {
        if let Ok(allowed) = serde_json::from_str::<Vec<String>>(&json) {
            if !allowed.is_empty() {
                for (name, cam) in config.cameras.iter_mut() {
                    cam.record.enabled = cam.record.enabled && allowed.contains(name);
                }
            }
        }
    }
    if let Some(json) = db.get_setting("retention")? {
        if let Ok(ret) = serde_json::from_str::<serde_json::Value>(&json) {
            if let Some(days) = ret.get("days").and_then(|v| v.as_u64()) {
                config.record.retain.days = days as u32;
            }
        }
    }

    let json = config.to_canonical_json_string()?;
    let version = db.set_config(&json)?;
    println!(
        "config imported: {} cameras, canonical version {version} -> {db_path}",
        config.cameras.len()
    );
    Ok(())
}

fn main() -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    if std::env::var("STRAZH_LOG_FORMAT").ok().as_deref() == Some("json") {
        tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            .init();
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(false)
            .init();
    }

    let cli = Cli::parse();

    match cli.command {
        Command::Validate { config } => validate(
            config
                .as_deref()
                .context("--config is required for validate")?,
        ),
        Command::Run {
            config,
            duration,
            ffmpeg,
            hwaccel,
            hwaccel_device,
            record_dir,
            record_cameras,
            recordings_dir,
            db_path,
            retain_days,
            snapshot_dir,
            preview_dir,
            birdseye_dir,
            preview_fps,
            debug_dir,
            debug_every,
            debug_max,
            vod_dir,
            faces_dir,
            face_model,
            face_embedding,
            face_embedding_kind,
            face_lib,
            cameras,
            stats_interval,
            stall_timeout,
            detector,
            model,
            model_bin,
            onnx_lib,
            sidecar_socket,
            openvino_device,
            confidence,
            max_regions,
            api_addr,
            live_url,
        } => {
            let face_options = FaceOptions {
                faces_dir: faces_dir.map(PathBuf::from),
                model: face_model.map(PathBuf::from),
                embedding: face_embedding.map(PathBuf::from),
                lib: face_lib.or_else(|| onnx_lib.clone()).map(PathBuf::from),
                kind: face_embedding_kind,
            };

            let detector = match detector {
                DetectorArg::None => DetectorOptions::None,
                DetectorArg::Onnx => DetectorOptions::Onnx {
                    model: PathBuf::from(
                        model.context("--model is required with --detector onnx")?,
                    ),
                    confidence,
                    max_regions,
                },
                DetectorArg::Ort => DetectorOptions::Ort {
                    model: PathBuf::from(model.context("--model is required with --detector ort")?),
                    lib: PathBuf::from(
                        onnx_lib.context("--onnx-lib is required with --detector ort")?,
                    ),
                    confidence,
                    max_regions,
                },
                DetectorArg::Openvino => DetectorOptions::OpenVino {
                    model: PathBuf::from(
                        model.context("--model is required with --detector openvino")?,
                    ),
                    model_bin: PathBuf::from(
                        model_bin.context("--model-bin is required with --detector openvino")?,
                    ),
                    device: openvino_device,
                    confidence,
                    max_regions,
                },
                DetectorArg::Sidecar => DetectorOptions::Sidecar {
                    socket: PathBuf::from(
                        sidecar_socket
                            .context("--sidecar-socket is required with --detector sidecar")?,
                    ),
                    confidence,
                    max_regions,
                },
            };

            let birdseye = birdseye_dir
                .as_ref()
                .map(|dir| Arc::new(strazh_record::Birdseye::new(PathBuf::from(dir), 320, 3)));

            run(
                config.as_deref(),
                duration,
                RunOptions {
                    ffmpeg,
                    hwaccel,
                    hwaccel_device,
                    record_dir,
                    record_cameras,
                    recordings_dir: recordings_dir.map(PathBuf::from),
                    db_path: db_path.map(PathBuf::from),
                    retain_days,
                    snapshot_dir: snapshot_dir.map(PathBuf::from),
                    preview_dir: preview_dir.map(PathBuf::from),
                    birdseye,
                    preview_fps,
                    debug_dir: debug_dir.map(PathBuf::from),
                    debug_every,
                    debug_max,
                    vod_dir: vod_dir.map(PathBuf::from),
                    api_addr,
                    live_url,
                    stats: Arc::new(Stats::new()),
                    events: EventBus::default(),
                    face: face_options,
                    #[cfg(feature = "ort-dynamic")]
                    face_runtime: None,
                    #[cfg(feature = "ort-dynamic")]
                    lpr_runtime: None,
                    stats_interval: Duration::from_secs(stats_interval.max(1)),
                    stall_timeout: Duration::from_secs(stall_timeout.max(1)),
                    detector,
                    confidence,
                    max_regions,
                },
                cameras,
            )
        }
        Command::Serve {
            config,
            addr,
            db_path,
            preview_dir,
            birdseye_dir,
            snapshot_dir,
            vod_dir,
            faces_dir,
            ffmpeg,
            live_url,
        } => serve_api(
            config.as_deref(),
            &addr,
            db_path,
            preview_dir,
            birdseye_dir,
            snapshot_dir,
            vod_dir,
            faces_dir,
            ffmpeg,
            live_url,
        ),
        Command::Clip {
            db,
            camera,
            start,
            end,
            output,
            stream,
            ffmpeg,
            work_dir,
        } => export_clip_command(
            &db, &camera, start, end, &output, &stream, &ffmpeg, work_dir,
        ),
        Command::Face {
            image,
            model,
            embedding,
            embedding_kind,
            lib,
            repeat,
            compare,
            save_aligned,
            aligned_size,
        } => {
            #[cfg(feature = "ort-dynamic")]
            {
                face_command(
                    &image,
                    &model,
                    &embedding,
                    embedding_kind,
                    &lib,
                    repeat,
                    compare,
                    save_aligned,
                    aligned_size,
                )
            }

            #[cfg(not(feature = "ort-dynamic"))]
            {
                let _ = (
                    image,
                    model,
                    embedding,
                    embedding_kind,
                    lib,
                    repeat,
                    compare,
                    save_aligned,
                    aligned_size,
                );
                anyhow::bail!("face benchmarking requires a build with --features ort-dynamic")
            }
        }
        Command::Config { action } => match action {
            ConfigAction::Import { config, db } => import_config(&config, &db),
        },
        Command::Health { url } => {
            let endpoint = format!("{}/api/version", url.trim_end_matches('/'));
            let resp = ureq::get(&endpoint)
                .timeout(std::time::Duration::from_secs(3))
                .call();
            match resp {
                Ok(r) if r.status() == 200 => Ok(()),
                Ok(r) => anyhow::bail!("health status {}", r.status()),
                Err(e) => Err(e.into()),
            }
        }
        Command::Db { action } => match action {
            DbAction::Backup { db, output } => {
                strazh_record::RecordDb::backup_to(&db, &output)?;
                println!("backup ok: {output}");
                Ok(())
            }
            DbAction::Restore { backup, db } => {
                strazh_record::RecordDb::restore_from(&backup, &db)?;
                println!("restore ok: {db} (restart Strazh to use it)");
                Ok(())
            }
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn export_clip_command(
    db_path: &str,
    camera: &str,
    start: f64,
    end: f64,
    output: &str,
    stream: &str,
    ffmpeg: &str,
    work_dir: Option<String>,
) -> Result<()> {
    let db = RecordDb::open(db_path).context("open recordings index")?;
    let segments = load_segments(&db, camera, start, end, Some(stream))?;

    if segments.is_empty() {
        anyhow::bail!("no {stream} recordings for {camera} in [{start}, {end}]");
    }

    let output = PathBuf::from(output);
    let work_dir = work_dir.map(PathBuf::from).unwrap_or_else(|| {
        output
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    });

    export_clip(
        std::path::Path::new(ffmpeg),
        &segments,
        start,
        end,
        &output,
        &work_dir,
    )?;

    println!(
        "wrote {} from {} segment(s)",
        output.display(),
        segments.len()
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn serve_api(
    config_path: Option<&str>,
    addr: &str,
    db_path: Option<String>,
    preview_dir: Option<String>,
    birdseye_dir: Option<String>,
    snapshot_dir: Option<String>,
    vod_dir: Option<String>,
    faces_dir: Option<String>,
    ffmpeg: String,
    live_url: Option<String>,
) -> Result<()> {
    let (config, yaml) = load_effective_config(
        config_path,
        db_path.as_deref().map(PathBuf::from).as_deref(),
    )?;
    let mut state = ApiState::new(config, yaml);
    state.config_path = config_path.map(PathBuf::from);
    state.db_path = db_path.map(PathBuf::from);
    state.preview_dir = preview_dir.map(PathBuf::from);
    state.snapshot_dir = snapshot_dir.map(PathBuf::from);
    state.vod_dir = vod_dir.map(PathBuf::from);
    state.face_db_path = faces_dir.map(|dir| PathBuf::from(dir).join("faces.db"));
    state.live_url = live_url;
    state.ffmpeg = PathBuf::from(ffmpeg);
    state.birdseye =
        birdseye_dir.map(|dir| Arc::new(strazh_record::Birdseye::new(PathBuf::from(dir), 320, 3)));

    let addr: SocketAddr = addr
        .parse()
        .with_context(|| format!("invalid listen address {addr}"))?;

    strazh_api::serve_blocking(state, addr)?;
    Ok(())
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
        let capture = if detect_enabled_for(camera, None) {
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
            if detect_enabled_for(camera, None) {
                "on"
            } else {
                "off"
            },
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
#[allow(clippy::large_enum_variant)]
enum DetectorOptions {
    None,
    Onnx {
        model: PathBuf,
        confidence: f32,
        max_regions: usize,
    },
    Ort {
        model: PathBuf,
        lib: PathBuf,
        confidence: f32,
        max_regions: usize,
    },
    OpenVino {
        model: PathBuf,
        model_bin: PathBuf,
        device: String,
        confidence: f32,
        max_regions: usize,
    },
    Sidecar {
        socket: PathBuf,
        confidence: f32,
        max_regions: usize,
    },
}

#[derive(Clone)]
struct RunOptions {
    ffmpeg: String,
    hwaccel: String,
    hwaccel_device: Option<String>,
    record_dir: Option<String>,
    record_cameras: Vec<String>,
    recordings_dir: Option<PathBuf>,
    db_path: Option<PathBuf>,
    retain_days: u32,
    snapshot_dir: Option<PathBuf>,
    preview_dir: Option<PathBuf>,
    birdseye: Option<Arc<strazh_record::Birdseye>>,
    preview_fps: f32,
    debug_dir: Option<PathBuf>,
    debug_every: u64,
    debug_max: u64,
    vod_dir: Option<PathBuf>,
    api_addr: Option<String>,
    live_url: Option<String>,
    stats: Arc<Stats>,
    events: EventBus,
    face: FaceOptions,
    #[cfg(feature = "ort-dynamic")]
    face_runtime: Option<Arc<FaceShared>>,
    #[cfg(feature = "ort-dynamic")]
    lpr_runtime: Option<Arc<Mutex<strazh_lpr::LprRuntime>>>,
    stats_interval: Duration,
    stall_timeout: Duration,
    detector: DetectorOptions,
    confidence: f32,
    max_regions: usize,
}

struct DetectorShared {
    detector: Mutex<Box<dyn Detector>>,
    spec: InputSpec,
    labels: Vec<String>,
    min_region: u32,
    max_regions: usize,
    nms: NmsConfig,
    region_grid: Option<strazh_detect::RegionGrid>,
}

/// Build a detector from a typed `detectors:` entry. Only `openvino`,
/// `ort` and `onnx` are implemented; other kinds fall back to the global
/// backend with a warning.
fn build_detector_from_config(
    config: &NvrConfig,
    name: &str,
    confidence: f32,
    max_regions: usize,
) -> Result<Option<Arc<DetectorShared>>> {
    let Some(def) = config.detector(name) else {
        anyhow::bail!("unknown detector {name}");
    };

    match def.kind.as_str() {
        "openvino" => {
            #[cfg(feature = "openvino")]
            {
                let model = PathBuf::from(def.model.clone().context("model is required")?);
                let model_bin =
                    PathBuf::from(def.model_bin.clone().context("model_bin is required")?);
                let spec = InputSpec {
                    width: 300,
                    height: 300,
                    layout: Layout::Nhwc,
                    pixel_format: ModelPixelFormat::Bgr,
                    dtype: DType::U8,
                };
                let labels = coco91_labels();
                let detector = OpenVinoDetector::new(
                    &model,
                    &model_bin,
                    def.device.as_deref().unwrap_or("CPU"),
                    spec,
                    labels.clone(),
                    confidence,
                )?;
                tracing::info!(detector = %name, "per-camera detector loaded (openvino)");
                Ok(Some(shared_detector(
                    Box::new(detector),
                    spec,
                    labels,
                    max_regions,
                )))
            }
            #[cfg(not(feature = "openvino"))]
            {
                let _ = max_regions;
                anyhow::bail!("openvino feature is not enabled")
            }
        }
        other => {
            let _ = (confidence, max_regions);
            tracing::warn!(detector = %name, kind = %other, "unsupported detector kind, using global");
            Ok(None)
        }
    }
}

fn shared_detector(
    detector: Box<dyn Detector>,
    spec: InputSpec,
    labels: Vec<String>,
    max_regions: usize,
) -> Arc<DetectorShared> {
    Arc::new(DetectorShared {
        detector: Mutex::new(detector),
        spec,
        labels,
        min_region: get_min_region_size(spec.width, spec.height),
        max_regions,
        nms: NmsConfig::default(),
        region_grid: None,
    })
}

fn event_row(event: &strazh_events::Event) -> strazh_record::EventRow {
    strazh_record::EventRow {
        id: event.id.clone(),
        camera: event.camera.clone(),
        label: event.label.clone(),
        sub_label: event.sub_label.clone(),
        start_time: event.start_time,
        end_time: event.end_time,
        false_positive: event.false_positive,
        zones: event.zones.clone(),
        entered_zones: event.entered_zones.clone(),
        has_clip: event.has_clip,
        has_snapshot: event.has_snapshot,
        snapshot_path: event.snapshot_path.clone(),
        recognized_license_plate: event.data.recognized_license_plate.clone(),
        data: serde_json::json!({
            "box": event.data.box_norm,
            "region": event.data.region_norm,
            "score": event.data.score,
            "top_score": event.data.top_score,
        }),
    }
}

#[cfg(feature = "ort-dynamic")]
fn print_faces(faces: &[RecognizedFace]) {
    println!("faces:     {}", faces.len());

    for (index, face) in faces.iter().enumerate() {
        println!(
            "  [{index}] box=({},{},{},{}) score={:.3} embedding={}",
            face.detection.rect.x,
            face.detection.rect.y,
            face.detection.rect.w,
            face.detection.rect.h,
            face.detection.score,
            face.embedding.len()
        );
    }
}

#[cfg(feature = "ort-dynamic")]
#[allow(clippy::too_many_arguments)]
fn face_command(
    image_path: &str,
    model: &str,
    embedding_model: &str,
    kind: FaceEmbeddingArg,
    lib: &str,
    repeat: u32,
    compare: Option<String>,
    save_aligned: Option<String>,
    aligned_size: u32,
) -> Result<()> {
    let config = FaceConfig {
        detection_threshold: 0.7,
        min_area: 100,
        ..FaceConfig::default()
    };

    let environment = init_environment(lib)?;
    let mut detector = YuNetDetector::new(
        &environment,
        model,
        config.detection_threshold,
        config.min_area,
    )?;
    let spec = match kind {
        FaceEmbeddingArg::Facenet => EmbeddingSpec::facenet(),
        FaceEmbeddingArg::Arcface => EmbeddingSpec::arcface(),
    };
    let mut embedder = OnnxEmbedder::new(&environment, embedding_model, spec)?;

    let (rgb, width, height) = load_rgb(image_path)?;
    println!("image:     {image_path} ({width}x{height})");

    let faces = recognize_faces(&mut detector, &mut embedder, &rgb, width, height, &config)?;
    print_faces(&faces);

    if let Some(path) = save_aligned {
        if let Some(face) = faces.first() {
            let size = if aligned_size > 0 {
                aligned_size
            } else {
                embedder.input_size()
            };
            let aligned = align_face(&rgb, width, height, &face.detection.landmarks, size)?;
            save_rgb(&path, &aligned, size, size)?;
            println!("aligned:   {path} ({size}x{size})");
        }
    }

    let repeat = repeat.max(1);
    let (cpu_user_start, cpu_sys_start) = cpu_times_self();
    let started = Instant::now();

    for _ in 0..repeat {
        recognize_faces(&mut detector, &mut embedder, &rgb, width, height, &config)?;
    }

    let elapsed = started.elapsed().as_secs_f64();
    let (cpu_user_end, cpu_sys_end) = cpu_times_self();

    println!("runs:      {repeat}");
    println!(
        "avg:       {:.2} ms ({:.1} fps)",
        elapsed / repeat as f64 * 1000.0,
        repeat as f64 / elapsed
    );
    println!(
        "cpu:       user {:.3}s sys {:.3}s",
        cpu_user_end - cpu_user_start,
        cpu_sys_end - cpu_sys_start
    );

    if let Some(compare_path) = compare {
        let (other_rgb, other_width, other_height) = load_rgb(&compare_path)?;
        let other = recognize_faces(
            &mut detector,
            &mut embedder,
            &other_rgb,
            other_width,
            other_height,
            &config,
        )?;

        match (faces.first(), other.first()) {
            (Some(left), Some(right)) => {
                let distance = distance(&left.embedding, &right.embedding);
                println!(
                    "compare:   {compare_path} distance={distance:.4} match={}",
                    distance <= config.recognition_threshold
                );
            }
            _ => println!("compare:   no face found in one of the images"),
        }
    }

    Ok(())
}

/// Load the effective config: canonical SQLite blob when present, otherwise
/// YAML from `--config` (M17.3). Keeps existing deployments working unchanged.
fn load_effective_config(
    config_path: Option<&str>,
    db_path: Option<&std::path::Path>,
) -> Result<(NvrConfig, String)> {
    // M25.8 / ADR-0017: canonical SQLite config is authoritative even when
    // --config is not passed (read-only container without YAML mount).
    if let Some(db) = db_path {
        if let Ok(db) = RecordDb::open(db) {
            if let Ok(Some((_, json, _))) = db.get_config() {
                if let Ok(config) = NvrConfig::from_json_str(&json) {
                    return Ok((config, json));
                }
            }
        }
    }
    if let Some(path) = config_path {
        let yaml = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config {path}"))?;
        let config = NvrConfig::from_yaml_str(&yaml)
            .with_context(|| format!("failed to load config {path}"))?;
        return Ok((config, yaml));
    }
    anyhow::bail!(
        "no config: pass --config <file> or import into the database with `strazh config import`"
    )
}

#[cfg(feature = "ort-dynamic")]
fn face_models_from_options(options: &RunOptions) -> Option<strazh_face::FaceModels> {
    let (Some(model), Some(embedding), Some(lib)) = (
        options.face.model.clone(),
        options.face.embedding.clone(),
        options.face.lib.clone(),
    ) else {
        return None;
    };
    Some(strazh_face::FaceModels {
        model,
        embedding,
        lib,
        arcface: options.face.kind == FaceEmbeddingArg::Arcface,
    })
}

#[cfg(not(feature = "ort-dynamic"))]
fn face_models_from_options(_options: &RunOptions) -> Option<()> {
    None
}

fn run(
    config_path: Option<&str>,
    duration: u64,
    options: RunOptions,
    only: Vec<String>,
) -> Result<()> {
    let mut options = options;

    // M25.8: canonical SQLite config requires db_path before config lookup.
    if options.db_path.is_none() {
        if let Some(recordings_dir) = &options.recordings_dir {
            options.db_path = Some(
                recordings_dir
                    .parent()
                    .unwrap_or(recordings_dir)
                    .join("frigate.db"),
            );
        }
    }
    let (config, config_yaml) = load_effective_config(config_path, options.db_path.as_deref())?;
    let config = Arc::new(config);

    #[cfg(feature = "ort-dynamic")]
    {
        options.face_runtime = build_face_runtime(
            &options.face,
            config.as_ref(),
            &options
                .db_path
                .clone()
                .unwrap_or_else(|| PathBuf::from("/media/frigate/strazh/strazh.db")),
        )?;
        options.lpr_runtime = build_lpr_runtime(&config, &options)?;
    }

    #[cfg(not(feature = "ort-dynamic"))]
    {
        if options.face.requested() {
            anyhow::bail!("face recognition requires a build with --features ort-dynamic");
        }
    }

    let webhooks = Arc::new(std::sync::RwLock::new(
        strazh_events::webhooks::WebhookSender::new(&config.webhooks).map(Arc::new),
    ));

    // M25.3: never expose an unauthenticated API on all interfaces by default.
    if let Some(addr) = &options.api_addr {
        let host = addr
            .rsplit_once(':')
            .map(|(h, _)| h)
            .unwrap_or(addr.as_str());
        let public = host.is_empty() || host == "0.0.0.0" || host == "::";
        if public
            && !config.auth.configured()
            && std::env::var("STRAZH_ALLOW_INSECURE").ok().as_deref() != Some("1")
        {
            anyhow::bail!(
                "refusing to bind {addr} without auth; enable auth: in config or set STRAZH_ALLOW_INSECURE=1"
            );
        }
    }

    if let Some(addr) = &options.api_addr {
        let mut state = ApiState::new((*config).clone(), config_yaml.clone());
        state.config_path = config_path.map(PathBuf::from);
        state.stats = Arc::clone(&options.stats);
        state.events = options.events.clone();
        state.db_path = options.db_path.clone();
        state.preview_dir = options.preview_dir.clone();
        state.snapshot_dir = options.snapshot_dir.clone();
        state.vod_dir = options.vod_dir.clone();
        state.face_db_path = options
            .face
            .faces_dir
            .as_ref()
            .map(|dir| dir.join("faces.db"));
        state.face_dir = options.face.faces_dir.clone();
        state.face_models = face_models_from_options(&options);
        state.persons_db_path = options.db_path.clone();
        state.live_url = options.live_url.clone();
        state.ffmpeg = PathBuf::from(&options.ffmpeg);
        state.record_cameras = options.record_cameras.clone();
        state.retention_days = options.retain_days;
        state.birdseye = options.birdseye.clone();
        state.webhooks = Arc::clone(&webhooks);

        let addr: SocketAddr = addr
            .parse()
            .with_context(|| format!("invalid --api-addr {addr}"))?;

        std::thread::spawn(move || {
            if let Err(error) = strazh_api::serve_blocking(state, addr) {
                tracing::error!(error = %error, "api server stopped");
            }
        });
    }

    let detector = match &options.detector {
        DetectorOptions::None => None,
        DetectorOptions::Onnx {
            model,
            confidence,
            max_regions,
        } => {
            let spec = InputSpec {
                width: 640,
                height: 640,
                layout: Layout::Nchw,
                pixel_format: ModelPixelFormat::Rgb,
                dtype: DType::F32Normalized,
            };
            let labels = coco_labels();
            let onnx = OnnxDetector::new(
                model,
                spec,
                labels.clone(),
                *confidence,
                OutputFormat::Yolo { class_count: 80 },
            )
            .with_context(|| format!("failed to load ONNX model {}", model.display()))?;

            tracing::info!(
                model = %model.display(),
                confidence,
                max_regions,
                "ONNX detector loaded (tract)"
            );

            Some(shared_detector(Box::new(onnx), spec, labels, *max_regions))
        }
        DetectorOptions::Ort {
            model,
            lib,
            confidence,
            max_regions,
        } => {
            #[cfg(feature = "ort-dynamic")]
            {
                let spec = InputSpec {
                    width: 640,
                    height: 640,
                    layout: Layout::Nchw,
                    pixel_format: ModelPixelFormat::Rgb,
                    dtype: DType::F32Normalized,
                };
                let labels = coco_labels();
                let ort = OrtDetector::new(
                    model,
                    lib,
                    spec,
                    labels.clone(),
                    *confidence,
                    OutputFormat::Yolo { class_count: 80 },
                )
                .with_context(|| {
                    format!(
                        "failed to load ONNX Runtime {} / model {}",
                        lib.display(),
                        model.display()
                    )
                })?;

                tracing::info!(
                    model = %model.display(),
                    lib = %lib.display(),
                    confidence,
                    max_regions,
                    "ONNX detector loaded (ort load-dynamic)"
                );

                Some(shared_detector(Box::new(ort), spec, labels, *max_regions))
            }

            #[cfg(not(feature = "ort-dynamic"))]
            {
                let _ = (model, lib, confidence, max_regions);
                anyhow::bail!(
                    "strazh was built without the ort-dynamic feature; \
                     rebuild with `--features ort-dynamic`"
                );
            }
        }
        DetectorOptions::OpenVino {
            model,
            model_bin,
            device,
            confidence,
            max_regions,
        } => {
            #[cfg(feature = "openvino")]
            {
                let spec = InputSpec {
                    width: 300,
                    height: 300,
                    layout: Layout::Nhwc,
                    pixel_format: ModelPixelFormat::Bgr,
                    dtype: DType::U8,
                };
                let labels = coco91_labels();
                let openvino = OpenVinoDetector::new(
                    model,
                    model_bin,
                    device,
                    spec,
                    labels.clone(),
                    *confidence,
                )
                .with_context(|| {
                    format!(
                        "failed to load OpenVINO model {} ({})",
                        model.display(),
                        model_bin.display()
                    )
                })?;

                tracing::info!(
                    model = %model.display(),
                    device = %device,
                    confidence,
                    max_regions,
                    "OpenVINO detector loaded"
                );

                Some(shared_detector(
                    Box::new(openvino),
                    spec,
                    labels,
                    *max_regions,
                ))
            }

            #[cfg(not(feature = "openvino"))]
            {
                let _ = (model, model_bin, device, confidence, max_regions);
                anyhow::bail!(
                    "strazh was built without the openvino feature; \
                     rebuild with `--features openvino`"
                );
            }
        }
        DetectorOptions::Sidecar {
            socket,
            confidence,
            max_regions,
        } => {
            #[cfg(unix)]
            {
                let spec = InputSpec {
                    width: 640,
                    height: 640,
                    layout: Layout::Nhwc,
                    pixel_format: ModelPixelFormat::Rgb,
                    dtype: DType::U8,
                };
                let labels = coco_labels();
                let sidecar = SidecarDetector::new(socket.clone(), spec, *confidence);

                tracing::info!(
                    socket = %socket.display(),
                    confidence,
                    max_regions,
                    "sidecar detector configured"
                );

                Some(shared_detector(
                    Box::new(sidecar),
                    spec,
                    labels,
                    *max_regions,
                ))
            }

            #[cfg(not(unix))]
            {
                let _ = (socket, confidence, max_regions);
                anyhow::bail!("the sidecar detector is only supported on Unix")
            }
        }
    };

    #[cfg(feature = "ort-dynamic")]
    let telegram = Arc::new(TelegramNotifier::new(&telegram::TelegramConfig {
        enabled: config.telegram.enabled,
        token: config.telegram.bot_token.clone(),
        chat_id: config.telegram.chat_id.clone(),
        persons: config.telegram.persons.clone(),
        public_url: config.telegram.public_url.clone(),
    }));

    // P0.4: sidecar enrichment runs on a dedicated worker, never on the
    // per-frame camera loop. db_path may be set later by recording setup, so
    // pass a clone of the configured path (if any).
    let enrichment = Arc::new(EnrichmentWorker::new(
        config.genai.clone(),
        config.semantic_search.clone(),
        options.db_path.clone(),
    ));

    let mqtt = MqttPublisher::new(&config.mqtt, "strazh").map(Arc::new);
    if let Some(mqtt) = &mqtt {
        mqtt.publish_availability(true);
    }

    if let (Some(cache_dir), Some(recordings_dir)) = (&options.record_dir, &options.recordings_dir)
    {
        let cache_dir = PathBuf::from(cache_dir);
        let recordings_dir = recordings_dir.clone();
        let db_path = options.db_path.clone().unwrap_or_else(|| {
            recordings_dir
                .parent()
                .unwrap_or(&recordings_dir)
                .join("frigate.db")
        });
        match RecordDb::open(&db_path) {
            Ok(db) => {
                let manager =
                    RecordManager::new(cache_dir, recordings_dir.clone(), 10.0).with_db(db);
                tracing::info!(
                    recordings = %recordings_dir.display(),
                    db = %db_path.display(),
                    "recording index started"
                );

                let retention_fallback_days = options.retain_days;
                let db_path_for_retention = options.db_path.clone();
                let db_path_for_per_camera = options.db_path.clone();
                std::thread::spawn(move || {
                    let retention_from_db = move || -> (u32, Option<u64>) {
                        let Some(path) = &db_path_for_retention else {
                            return (retention_fallback_days, None);
                        };
                        let Ok(db) = strazh_record::RecordDb::open(path) else {
                            return (retention_fallback_days, None);
                        };
                        let Ok(Some(json)) = db.get_setting("retention") else {
                            return (retention_fallback_days, None);
                        };
                        let Ok(value) = serde_json::from_str::<serde_json::Value>(&json) else {
                            return (retention_fallback_days, None);
                        };
                        (
                            value
                                .get("days")
                                .and_then(|v| v.as_u64())
                                .map(|v| v as u32)
                                .unwrap_or(retention_fallback_days),
                            value.get("max_bytes").and_then(|v| v.as_u64()),
                        )
                    };
                    let per_camera_from_db = move || -> std::collections::BTreeMap<String, u32> {
                        let Some(path) = &db_path_for_per_camera else {
                            return Default::default();
                        };
                        let Ok(db) = strazh_record::RecordDb::open(path) else {
                            return Default::default();
                        };
                        let Ok(Some(json)) = db.get_setting("retention_cameras") else {
                            return Default::default();
                        };
                        serde_json::from_str(&json).unwrap_or_default()
                    };
                    let mut last_cleanup: Option<Instant> = None;

                    while !STOP.load(Ordering::Relaxed) {
                        if let Err(error) = manager.process() {
                            tracing::warn!(error = %error, "record manager error");
                        }

                        let should_cleanup = last_cleanup
                            .map_or(true, |last| last.elapsed() >= Duration::from_secs(3600));

                        if should_cleanup {
                            let (retain_days, max_bytes) = retention_from_db();
                            let per_camera = per_camera_from_db();
                            let result = if per_camera.is_empty() {
                                manager.cleanup(&RetentionConfig {
                                    days: retain_days,
                                    max_bytes,
                                })
                            } else {
                                manager.cleanup_per_camera(retain_days, &per_camera)
                            };
                            if let Some(result) = result {
                                match result {
                                    Ok(stats) => tracing::info!(
                                        recordings = stats.recordings,
                                        bytes = stats.bytes,
                                        "retention cleanup"
                                    ),
                                    Err(error) => {
                                        tracing::warn!(error = %error, "retention cleanup failed")
                                    }
                                }
                            }

                            last_cleanup = Some(Instant::now());
                        }

                        sleep_interruptible(Duration::from_secs(5));
                    }
                });
            }
            Err(error) => {
                tracing::warn!(error = %error, "failed to open recordings database");
            }
        }
    }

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

    // M23.7: watch canonical config version and schedule restarts of active
    // camera loops so UI setting changes apply without restarting the process.
    if let Some(db_path) = options.db_path.clone() {
        let initial_cameras: Vec<String> = config.cameras.keys().cloned().collect();
        let watcher_config = Arc::clone(&config);
        std::thread::spawn(move || {
            let config = watcher_config;
            let mut last_version: Option<i64> = None;
            while !STOP.load(Ordering::Relaxed) {
                if let Ok(db) = RecordDb::open(&db_path) {
                    if let Ok(Some((version, _, _))) = db.get_config() {
                        if let Some(prev) = last_version {
                            if version != prev {
                                tracing::info!(
                                    config_version = version,
                                    "canonical config changed; restarting camera loops"
                                );
                                // M24.2: compare canonical config version against the
                                // last applied one and restart only changed cameras.
                                let applied = db
                                    .get_setting("applied_config_version")
                                    .ok()
                                    .flatten()
                                    .and_then(|v| v.parse::<i64>().ok())
                                    .unwrap_or(0);
                                if version != applied {
                                    let mut changed: Vec<String> = Vec::new();
                                    if let Ok(Some((_, json, _))) = db.get_config() {
                                        if let Ok(fresh) = NvrConfig::from_json_str(&json) {
                                            for name in &initial_cameras {
                                                let prev = config.cameras.get(name);
                                                let next = fresh.cameras.get(name);
                                                let prev_json = prev
                                                    .and_then(|c| serde_json::to_string(c).ok());
                                                let next_json = next
                                                    .and_then(|c| serde_json::to_string(c).ok());
                                                if prev_json != next_json {
                                                    changed.push(name.clone());
                                                }
                                            }
                                        }
                                    }
                                    if !changed.is_empty() {
                                        if let Ok(j) = serde_json::to_string(&changed) {
                                            let _ = db.set_setting("camera_restart_requests", &j);
                                        }
                                    }
                                    let _ = db.set_setting(
                                        "applied_config_version",
                                        &version.to_string(),
                                    );
                                }
                            }
                        }
                        last_version = Some(version);
                    }
                }
                sleep_interruptible(Duration::from_secs(10));
            }
        });
    }

    // Camera enable/disable and delete overrides from the UI (SQLite settings).
    let cam_state = strazh_api::CameraState::load(options.db_path.as_deref());

    let mut handles = Vec::new();

    // M24.5: render birdseye once per second in a single thread instead of
    // once per camera on every 1 fps update.
    if let Some(birdseye) = options.birdseye.clone() {
        std::thread::spawn(move || {
            while !STOP.load(Ordering::Relaxed) {
                sleep_interruptible(Duration::from_secs(1));
                if STOP.load(Ordering::Relaxed) {
                    break;
                }
                let _ = birdseye.render();
            }
        });
    }

    for camera in config.cameras.values() {
        if !camera.enabled
            || cam_state.disabled.contains(&camera.name)
            || cam_state.deleted.contains(&camera.name)
        {
            continue;
        }
        if !only.is_empty() && !only.contains(&camera.name) {
            continue;
        }

        let camera = camera.clone();
        let config = Arc::clone(&config);
        let options = options.clone();
        let detector = detector.clone();
        let detector = match camera.detect.detector.as_deref() {
            Some(name) => match build_detector_from_config(
                &config,
                name,
                options.confidence,
                options.max_regions,
            ) {
                Ok(detector) => detector,
                Err(error) => {
                    anyhow::bail!("camera {}: detector {name}: {error}", camera.name);
                }
            },
            None => detector,
        };
        let mqtt = mqtt.clone();
        #[cfg(feature = "ort-dynamic")]
        let telegram_for_camera = telegram.clone();

        // Audio detection is independent from video capture: it runs its own
        // FFmpeg process reading PCM from the input with the `audio` role.
        let audio_camera = camera.clone();
        let audio_config = Arc::clone(&config);
        let audio_options = options.clone();
        let audio_mqtt = mqtt.clone();
        let audio_webhooks = Some(Arc::clone(&webhooks));
        handles.push(std::thread::spawn(move || {
            run_audio(
                audio_camera,
                audio_config,
                audio_options,
                audio_mqtt,
                audio_webhooks,
            );
        }));

        let enrichment_for_camera = enrichment.clone();
        let camera_webhooks = Some(Arc::clone(&webhooks));
        handles.push(std::thread::spawn(move || {
            #[cfg(feature = "ort-dynamic")]
            run_camera(
                camera,
                config,
                options,
                detector,
                mqtt,
                enrichment_for_camera,
                telegram_for_camera,
                camera_webhooks,
            );
            #[cfg(not(feature = "ort-dynamic"))]
            run_camera(
                camera,
                config,
                options,
                detector,
                mqtt,
                enrichment_for_camera,
                camera_webhooks,
            );
        }));
    }

    if handles.is_empty() {
        anyhow::bail!("no cameras selected");
    }

    tracing::info!(
        cameras = handles.len(),
        duration_s = duration,
        record_dir = ?options.record_dir,
        "strazh started"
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
    if let Some(mqtt) = &mqtt {
        mqtt.publish_availability(false);
    }

    tracing::info!("strazh stopped");
    Ok(())
}

/// Run audio detection for one camera: PCM from FFmpeg → analyzer → events.
/// Audio events are persisted to SQLite and published to MQTT/WS like video
/// events, but have no snapshot/clip (label is the audio class, e.g. `bark`).
#[cfg(feature = "ort-dynamic")]
fn build_lpr_runtime(
    config: &NvrConfig,
    options: &RunOptions,
) -> Result<Option<Arc<Mutex<strazh_lpr::LprRuntime>>>> {
    if !config.lpr.enabled {
        return Ok(None);
    }
    let lib = options
        .face
        .lib
        .clone()
        .unwrap_or_else(|| PathBuf::from("/opt/onnxruntime/libonnxruntime.so"));
    if !lib.exists() {
        anyhow::bail!(
            "LPR requires ONNX Runtime shared library at {}",
            lib.display()
        );
    }
    let environment = strazh_face::init_environment(&lib)
        .map_err(|error| anyhow::anyhow!("LPR ONNX environment: {error}"))?;
    let runtime = strazh_lpr::LprRuntime::new(&environment, &config.lpr)
        .map_err(|error| anyhow::anyhow!("LPR models: {error}"))?;
    tracing::info!("LPR runtime loaded");
    Ok(Some(Arc::new(Mutex::new(runtime))))
}

#[cfg(feature = "ort-dynamic")]
fn is_vehicle_label(label: &str) -> bool {
    matches!(
        label,
        "car" | "motorcycle" | "bus" | "truck" | "school_bus" | "garbage_truck"
    )
}

/// Run LPR on a vehicle event's frame crop and accumulate the result in the
/// per-event cluster. Persists/publishes only when the best plate improves.
#[cfg(feature = "ort-dynamic")]
#[allow(clippy::too_many_arguments)]
fn run_lpr_on_event(
    runtime: &Arc<Mutex<strazh_lpr::LprRuntime>>,
    clusters: &mut std::collections::HashMap<String, strazh_lpr::PlateCluster>,
    frame: &strazh_core::Frame,
    event: &strazh_events::Event,
    event_manager: &mut strazh_events::EventManager,
    event_db: &Option<strazh_record::RecordDb>,
    mqtt: Option<&MqttPublisher>,
    events: &EventBus,
    camera: &str,
) {
    if !is_vehicle_label(&event.label) {
        return;
    }
    let margin = (event.data.rect.w.max(event.data.rect.h) as f32 * 0.05) as u32;
    let region = event.data.rect.expand(margin, frame.width, frame.height);
    let Ok((rgb, width, height)) = crop_yuv_to_rgb(frame, region) else {
        return;
    };

    let result = {
        let mut guard = runtime.lock().unwrap();
        guard.recognize(&rgb, width, height)
    };
    let recognition = match result {
        Ok(Some(value)) => value,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(camera, error = %error, "LPR failed");
            return;
        }
    };

    let cluster = clusters.entry(event.id.clone()).or_default();
    if !cluster.add(recognition.clone()) {
        return;
    }
    let best = cluster.best().unwrap().clone();

    let known_label = runtime
        .lock()
        .unwrap()
        .known_label(&best.plate)
        .map(str::to_string);
    tracing::info!(
        camera,
        event_id = %event.id,
        plate = %best.plate,
        confidence = best.confidence,
        samples = cluster.samples(),
        "license plate recognized"
    );

    if let Some(db) = event_db {
        if let Err(error) = db.set_license_plate(&event.id, &best.plate) {
            tracing::warn!(error = %error, "failed to persist plate");
        }
    }
    if let Some(label) = known_label {
        // P0.2: persist the recognized owner to the event manager, SQLite and
        // MQTT — not only to a WS clone that later gets overwritten.
        if event_manager.set_sub_label(&event.id, Some(label.clone())) {
            tracing::info!(event_id = %event.id, sub_label = %label, "known plate owner recognized");
            if let Some(event) = event_manager.event(&event.id).cloned() {
                if let Some(db) = event_db {
                    if let Err(error) = db.upsert_event(&event_row(&event)) {
                        tracing::warn!(event_id = %event.id, error = %error, "failed to persist LPR sub-label");
                    }
                }
                if let Some(mqtt) = mqtt {
                    mqtt.publish_event(strazh_events::EventChangeKind::Updated, &event);
                }
                events.publish(
                    serde_json::json!({
                        "type": "event",
                        "kind": "update",
                        "event": event_json(&event),
                    })
                    .to_string(),
                );
            }
        }
    }
}

fn run_audio(
    camera: strazh_core::CameraConfig,
    config: Arc<NvrConfig>,
    options: RunOptions,
    mqtt: Option<Arc<MqttPublisher>>,
    webhooks: Option<Arc<std::sync::RwLock<Option<Arc<strazh_events::webhooks::WebhookSender>>>>>,
) {
    let audio = camera.audio.clone().unwrap_or_else(|| config.audio.clone());
    if !audio.enabled {
        return;
    }

    let input = camera
        .ffmpeg
        .inputs
        .iter()
        .find(|input| input.has_role(strazh_core::CameraRole::Audio))
        .cloned();
    let Some(input) = input else {
        tracing::warn!(camera = %camera.name, "audio enabled but no input with audio role");
        return;
    };

    let capture_config = strazh_audio::AudioCaptureConfig {
        input: input.path.clone(),
        ffmpeg_path: options.ffmpeg.clone(),
        input_args: input.input_args.to_vec(),
        global_args: input.global_args.to_vec(),
        num_threads: audio.num_threads,
        realtime: !input.path.contains("://"),
    };

    let db_path = options.db_path.clone();
    let events = options.events.clone();
    let mqtt_for_events = mqtt.clone();
    let camera_name = camera.name.clone();
    let transcription = config.transcription.clone();
    let semantic = config.semantic_search.clone();

    let sink = move |audio_event: strazh_audio::AudioEventData| {
        // Transcribe the finished event once. The sidecar is optional; a
        // failure never blocks persisting/publishing the event itself.
        let transcript = if audio_event.end_time.is_some() && !audio_event.pcm.is_empty() {
            let mut buffer = strazh_audio::TranscriptBuffer::new();
            buffer.push(&audio_event.pcm);
            buffer.transcribe(
                &transcription,
                &audio_event.camera,
                &audio_event.label,
                &audio_event.event_id,
            )
        } else {
            None
        };
        let event = strazh_events::Event {
            id: audio_event.event_id,
            camera: audio_event.camera,
            label: audio_event.label,
            sub_label: None,
            start_time: audio_event.start_time,
            end_time: audio_event.end_time,
            false_positive: None,
            zones: Vec::new(),
            entered_zones: Vec::new(),
            has_clip: false,
            has_snapshot: false,
            snapshot_path: None,
            data: strazh_events::EventData {
                box_norm: [0.0; 4],
                region_norm: [0.0; 4],
                score: audio_event.top_score,
                top_score: audio_event.top_score,
                rect: Rect::new(0, 0, 0, 0),
                region: Rect::new(0, 0, 0, 0),
                recognized_license_plate: None,
            },
        };

        if let Some(db) = &db_path {
            match strazh_record::RecordDb::open(db) {
                Ok(db) => {
                    let mut row = event_row(&event);
                    row.data = serde_json::json!({
                        "type": "audio",
                        "score": audio_event.top_score,
                        "top_score": audio_event.top_score,
                        "rms": audio_event.rms,
                        "dbfs": audio_event.dbfs,
                        "transcript": transcript,
                    });
                    if let Err(error) = db.upsert_event(&row) {
                        tracing::warn!(event_id = %event.id, error = %error, "failed to persist audio event");
                    }
                    // Make spoken words discoverable by the text search sidecar.
                    if let Some(text) = transcript.as_deref() {
                        if semantic.enabled && !semantic.url.trim().is_empty() {
                            if let Some(embedding) = strazh_events::embed_text(&semantic, text) {
                                if let Err(error) =
                                    db.set_embedding(&event.id, &embedding, "semantic")
                                {
                                    tracing::warn!(
                                        event_id = %event.id,
                                        error = %error,
                                        "failed to index transcript embedding"
                                    );
                                }
                            }
                        }
                    }
                }
                Err(error) => tracing::warn!(error = %error, "failed to open audio event db"),
            }
        }

        if let Some(mqtt) = &mqtt_for_events {
            let kind = if event.end_time.is_some() {
                strazh_events::EventChangeKind::Ended
            } else {
                strazh_events::EventChangeKind::Started
            };
            mqtt.publish_event(kind, &event);
        }

        let ev_json = event_json(&event);
        if let Some(sender) = webhooks
            .as_ref()
            .and_then(|w| w.read().unwrap_or_else(|e| e.into_inner()).clone())
        {
            sender.send(
                if event.end_time.is_some() {
                    "end"
                } else {
                    "start"
                },
                &ev_json,
            );
        }
        events.publish(
            serde_json::json!({
                "type": "event",
                "kind": if event.end_time.is_some() { "end" } else { "new" },
                "event": ev_json,
            })
            .to_string(),
        );
    };

    let mut http_classifier = audio.classifier_url.as_ref().map(|url| {
        if url.eq_ignore_ascii_case("builtin") {
            Box::new(strazh_audio::BandClassifier) as Box<dyn strazh_audio::Classifier>
        } else {
            Box::new(strazh_audio::HttpClassifier::new(url.clone()))
                as Box<dyn strazh_audio::Classifier>
        }
    });
    let classifier: &mut dyn strazh_audio::Classifier = match &mut http_classifier {
        Some(classifier) => classifier.as_mut(),
        None => &mut strazh_audio::SoundClassifier,
    };

    let mut backoff = 1u64;
    while !STOP.load(Ordering::Relaxed) {
        match strazh_audio::AudioCapture::spawn(&capture_config) {
            Ok(mut capture) => {
                if let Err(error) = strazh_audio::run_audio_loop(
                    &mut capture,
                    &audio,
                    &camera_name,
                    &STOP,
                    &sink,
                    classifier,
                ) {
                    tracing::warn!(camera = %camera_name, error = %error, "audio loop error");
                }
            }
            Err(error) => {
                tracing::warn!(camera = %camera_name, error = %error, "audio ffmpeg failed");
            }
        }

        if STOP.load(Ordering::Relaxed) {
            break;
        }
        sleep_interruptible(Duration::from_secs(backoff));
        backoff = (backoff * 2).min(30);
    }
}

/// Apply a stored motion-config override (from the tuner UI) on top of YAML.
fn motion_config_with_override(
    base: &strazh_core::MotionConfig,
    override_json: Option<&str>,
) -> strazh_core::MotionConfig {
    let mut cfg = base.clone();
    let Some(json) = override_json else {
        return cfg;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return cfg;
    };
    if let Some(v) = value.get("threshold").and_then(|v| v.as_u64()) {
        cfg.threshold = v as u8;
    }
    if let Some(v) = value.get("contour_area").and_then(|v| v.as_u64()) {
        cfg.contour_area = v as u32;
    }
    if let Some(v) = value.get("frame_height").and_then(|v| v.as_u64()) {
        cfg.frame_height = v as u32;
    }
    if let Some(v) = value.get("frame_alpha").and_then(|v| v.as_f64()) {
        cfg.frame_alpha = v as f32;
    }
    if let Some(v) = value.get("improve_contrast").and_then(|v| v.as_bool()) {
        cfg.improve_contrast = v;
    }
    if let Some(v) = value.get("lightning_threshold").and_then(|v| v.as_f64()) {
        cfg.lightning_threshold = v as f32;
    }
    if let Some(mask) = value.get("mask") {
        if let Ok(entries) = serde_json::from_value::<Vec<strazh_core::MaskEntry>>(mask.clone()) {
            cfg.mask = entries;
        }
    }
    cfg
}

/// Whether a camera should be recorded given the optional allow-list.
/// Empty allow-list means all cameras (backwards compatible).
fn record_camera_allowed(allow: &[String], camera: &str) -> bool {
    allow.is_empty() || allow.iter().any(|name| name == camera)
}

/// Detection override from the UI (stored in SQLite `camera_state`).
fn detect_enabled_for(camera: &CameraConfig, db_path: Option<&std::path::Path>) -> bool {
    let state = strazh_api::CameraState::load(db_path);
    if state.detect_enabled.contains(&camera.name) {
        true
    } else if state.detect_disabled.contains(&camera.name) {
        false
    } else {
        camera.detect.enabled
    }
}

#[allow(clippy::too_many_arguments)]
fn run_camera(
    camera: CameraConfig,
    config: Arc<NvrConfig>,
    options: RunOptions,
    detector: Option<Arc<DetectorShared>>,
    mqtt: Option<Arc<MqttPublisher>>,
    enrichment: Arc<EnrichmentWorker>,
    #[cfg(feature = "ort-dynamic")] telegram: Arc<TelegramNotifier>,
    webhooks: Option<Arc<std::sync::RwLock<Option<Arc<strazh_events::webhooks::WebhookSender>>>>>,
) {
    let mut backoff = 1u64;

    while !STOP.load(Ordering::Relaxed) {
        let started = Instant::now();

        // M24.2: consume restart requests atomically (single consumer) so
        // camera loops and the inner frame loop cannot double-consume.
        if let Some(db_path) = &options.db_path {
            if let Ok(db) = RecordDb::open(db_path) {
                if let Ok(Some(json)) = db.get_setting("camera_restart_requests") {
                    if let Ok(mut list) = serde_json::from_str::<Vec<String>>(&json) {
                        if let Some(pos) = list.iter().position(|n| n == &camera.name) {
                            list.remove(pos);
                            if let Ok(j) = serde_json::to_string(&list) {
                                let _ = db.set_setting("camera_restart_requests", &j);
                            }
                            tracing::info!(camera = %camera.name, "restart requested from UI");
                        }
                    }
                }
            }
        }

        match run_camera_once(
            &camera,
            &config,
            &options,
            detector.as_deref(),
            mqtt.as_deref(),
            Some(enrichment.as_ref()),
            #[cfg(feature = "ort-dynamic")]
            Some(telegram.as_ref()),
            webhooks.as_deref(),
        ) {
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

/// P0.4: read a process's start time from /proc/<pid>/stat (field 22).
/// Combined with the PID this identifies a specific process instance and
/// prevents killing an unrelated process after PID reuse.
#[cfg(target_os = "linux")]
fn proc_start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Field 2 (comm) is parenthesized and may contain spaces — split after ')'.
    let rest = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .collect::<Vec<_>>();
    // After ')' the fields start at state (field 3); starttime is field 22 → index 19.
    rest.get(19)?.parse().ok()
}

#[cfg(not(target_os = "linux"))]
fn proc_start_time(_pid: u32) -> Option<u64> {
    None
}

impl StallWatchdog {
    fn spawn(pid: u32, start: Instant, timeout: Duration, last_frame: Arc<AtomicU64>) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&done);
        let start_time = proc_start_time(pid);
        #[cfg(not(target_os = "linux"))]
        let _ = start_time; // used only in the Linux kill guard

        let handle = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) && !STOP.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));

                let elapsed_ms = start.elapsed().as_millis() as u64;
                let last = last_frame.load(Ordering::Relaxed);
                if elapsed_ms.saturating_sub(last) >= timeout.as_millis() as u64 {
                    // P0.4: on Linux, verify the PID still refers to the same
                    // process we started. Without this, a recycled PID could
                    // make us SIGTERM an unrelated process.
                    #[cfg(target_os = "linux")]
                    if let Some(expected) = start_time {
                        match proc_start_time(pid) {
                            Some(current) if current == expected => {}
                            _ => {
                                tracing::warn!(pid, "ffmpeg already exited; skipping kill");
                                break;
                            }
                        }
                    }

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

#[allow(clippy::too_many_arguments)]
fn run_camera_once(
    camera: &CameraConfig,
    config: &NvrConfig,
    options: &RunOptions,
    detector: Option<&DetectorShared>,
    mqtt: Option<&MqttPublisher>,
    enrichment: Option<&EnrichmentWorker>,
    #[cfg(feature = "ort-dynamic")] telegram: Option<&TelegramNotifier>,
    webhooks: Option<&std::sync::RwLock<Option<Arc<strazh_events::webhooks::WebhookSender>>>>,
) -> Result<()> {
    let input = camera
        .input_path()
        .with_context(|| format!("camera {} has no input", camera.name))?
        .to_string();
    let realtime = !input.contains("://");

    let mode = if detect_enabled_for(camera, options.db_path.as_deref()) {
        CaptureMode::Full
    } else {
        CaptureMode::Keyframe
    };

    // M20.7: per-camera detect_fps override stored in motion_config.
    let mut allowed = options.record_cameras.clone();
    if let Some(db_path) = &options.db_path {
        if let Ok(db) = strazh_record::RecordDb::open(db_path) {
            if let Ok(Some(json)) = db.get_setting("record_cameras") {
                if let Ok(list) = serde_json::from_str::<Vec<String>>(&json) {
                    allowed = list;
                }
            }
        }
    }
    let record_disabled = strazh_api::CameraState::load(options.db_path.as_deref()).record_disabled;
    let record_allowed =
        record_camera_allowed(&allowed, &camera.name) && !record_disabled.contains(&camera.name);
    let record_output = if record_allowed && camera.record_enabled(&config.record) {
        options.record_dir.as_ref().map(|directory| RecordOutput {
            directory: directory.clone(),
            filename_pattern: format!("{}@%Y%m%d%H%M%S%z.mp4", camera.name),
            segment_time: 10,
            copy_audio: false,
        })
    } else {
        None
    };
    // M20.2: a separate `record` input runs in its own FFmpeg copy process.
    let mut separate_record_child = None;
    let record = if let Some(path) = camera.record_input_path() {
        if let Some(out) = &record_output {
            match strazh_capture::spawn_record_only(
                path,
                out,
                &options.ffmpeg,
                &camera.input_args(),
            ) {
                Ok(child) => {
                    tracing::info!(camera = %camera.name, input = %path, "separate recording input started");
                    separate_record_child = Some(child);
                }
                Err(error) => {
                    tracing::warn!(camera = %camera.name, error = %error, "separate recording input failed")
                }
            }
        }
        None
    } else {
        record_output
    };

    let hwaccel = HwAccel::parse(&options.hwaccel, options.hwaccel_device.as_deref());
    if let Some(hwaccel) = &hwaccel {
        tracing::info!(camera = %camera.name, hwaccel = ?hwaccel, "hardware decode enabled");
    }

    let capture = CaptureConfig {
        input,
        width: camera.detect.width,
        height: camera.detect.height,
        fps: camera.detect.fps,
        mode,
        record,
        ffmpeg_path: options.ffmpeg.clone(),
        hwaccel: None,
        hwaccel_args: hwaccel
            .as_ref()
            .map(HwAccel::input_args)
            .unwrap_or_default(),
        hwaccel_filter: hwaccel
            .as_ref()
            .and_then(HwAccel::filter_prefix)
            .map(str::to_string),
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

    // M25.7: additional `detect` inputs are decoded into I420 frames and
    // pushed into the same processing channel as the primary input.
    let detect_inputs = camera.detect_inputs();
    let (extra_tx, extra_rx) = std::sync::mpsc::channel::<strazh_core::Frame>();
    if detect_inputs.len() > 1 {
        let width = camera.detect.width;
        let height = camera.detect.height;
        let fps = camera.detect.fps.max(1);
        let y_size = (width as usize) * (height as usize);
        let frame_bytes = y_size + 2 * (width as usize).div_ceil(2) * (height as usize).div_ceil(2);
        let hwaccel_args = hwaccel
            .as_ref()
            .map(HwAccel::input_args)
            .unwrap_or_default();
        for (idx, input) in detect_inputs.iter().enumerate().skip(1) {
            let mut cmd = std::process::Command::new(&options.ffmpeg);
            let args = if input.input_args.is_empty() {
                camera.input_args()
            } else {
                input.input_args.to_vec()
            };
            cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-re"])
                .args(hwaccel_args.iter().flat_map(|a| a.split_whitespace()))
                .args(args)
                .args(["-i", &input.path])
                .args([
                    "-an",
                    "-sn",
                    "-vf",
                    &format!("scale={width}:{height},fps={fps},format=yuv420p"),
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "yuv420p",
                    "pipe:1",
                ])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null());
            match cmd.spawn() {
                Ok(child) => {
                    let tx = extra_tx.clone();
                    let camera_name = camera.name.clone();
                    let mut child_for_thread = child;
                    std::thread::spawn(move || {
                        use std::io::Read;
                        if let Some(mut pipe) = child_for_thread.stdout.take() {
                            loop {
                                let mut buf = vec![0u8; frame_bytes];
                                match pipe.read_exact(&mut buf) {
                                    Ok(()) => {
                                        if let Ok(frame) = strazh_core::Frame::new(
                                            width,
                                            height,
                                            strazh_core::PixelFormat::Yuv420p,
                                            0,
                                            buf,
                                        ) {
                                            if tx.send(frame).is_err() {
                                                break;
                                            }
                                        }
                                    }
                                    Err(_) => break,
                                }
                            }
                        }
                        let _ = child_for_thread.wait();
                        tracing::warn!(camera = %camera_name, index = idx, "extra detect input stopped");
                    });
                }
                Err(error) => {
                    tracing::warn!(camera = %camera.name, input = %input.path, error = %error, "extra detect input failed")
                }
            }
        }
        drop(extra_tx);
        tracing::info!(camera = %camera.name, inputs = detect_inputs.len(), "extra detect inputs started");
    }

    let motion_override = options.db_path.as_ref().and_then(|path| {
        strazh_record::RecordDb::open(path)
            .ok()
            .and_then(|db| db.get_motion_config(&camera.name).ok().flatten())
    });
    let motion_cfg = motion_config_with_override(&camera.motion, motion_override.as_deref());
    if motion_override.is_some() {
        tracing::info!(camera = %camera.name, "motion config override applied");
    }

    let mut motion_detector = MotionDetector::new(
        camera.detect.width,
        camera.detect.height,
        motion_cfg.clone(),
    );
    motion_detector.set_mask_from_config(
        &motion_cfg.mask,
        camera.detect.width,
        camera.detect.height,
    );

    let filters = ObjectFilters {
        track: camera.track_labels(&config.objects).to_vec(),
        ..ObjectFilters::default()
    };

    let started = Instant::now();
    let mut elapsed_check = Instant::now();
    let last_frame_ms = Arc::new(AtomicU64::new(0));
    let _watchdog = StallWatchdog::spawn(
        source.pid(),
        started,
        options.stall_timeout,
        Arc::clone(&last_frame_ms),
    );

    let detect_interval = if camera.detect.detect_fps > 0 {
        Duration::from_secs_f64(1.0 / camera.detect.detect_fps as f64)
    } else if camera.detect.fps > 0 {
        Duration::from_secs_f64(1.0 / camera.detect.fps as f64)
    } else {
        Duration::ZERO
    };
    let mut last_detect = Instant::now() - detect_interval;
    let mut last_report = Instant::now();
    let mut frames = 0u64;
    let mut interval_frames = 0u64;
    let mut boxes_total = 0u64;
    let mut detections_total = 0u64;
    let mut tracks_total = 0u64;
    let mut stationary_total = 0u64;
    let mut zone_entries_total = 0u64;
    let mut loitering_total = 0u64;
    let mut events_started_total = 0u64;
    let mut events_ended_total = 0u64;
    let mut snapshots_total = 0u64;
    let mut motion_avg = 0.0f64;
    let mut tracker = Tracker::new(TrackConfig::default());
    let mut zone_tracker = ZoneTracker::from_config(
        &camera.zones,
        camera.detect.width,
        camera.detect.height,
        camera.detect.fps,
    );
    #[cfg(feature = "ort-dynamic")]
    let mut lpr_clusters: std::collections::HashMap<String, strazh_lpr::PlateCluster> =
        std::collections::HashMap::new();

    let mut event_manager = EventManager::new(
        EventConfig::default(),
        camera.name.clone(),
        camera.detect.width,
        camera.detect.height,
    );
    let snapshot_config = options
        .snapshot_dir
        .as_ref()
        .map(|directory| SnapshotConfig::new(directory.clone()));

    let mut preview_writer = options.preview_dir.as_ref().map(|directory| {
        PreviewWriter::new(
            directory.clone(),
            camera.name.clone(),
            PreviewConfig {
                fps: options.preview_fps,
                ..PreviewConfig::default()
            },
        )
    });
    let mut last_preview_cleanup: Option<Instant> = None;
    let mut last_birdseye: Option<Instant> = None;

    let event_db = options
        .db_path
        .as_ref()
        .and_then(|path| match RecordDb::open(path) {
            Ok(db) => Some(db),
            Err(error) => {
                tracing::warn!(
                    db = %path.display(),
                    error = %error,
                    "failed to open event database"
                );
                None
            }
        });

    let mut debug_dump = options.debug_dir.as_ref().map(|dir| {
        DebugDump::new(
            dir.clone(),
            camera.name.clone(),
            options.debug_every,
            options.debug_max,
        )
    });

    #[cfg(feature = "ort-dynamic")]
    let face_channels = options
        .face_runtime
        .as_ref()
        .map(|face| start_face_worker(Arc::clone(face)));

    while !STOP.load(Ordering::Relaxed) {
        let frame = match source.next_frame()? {
            Some(frame) => frame,
            None => match extra_rx.try_recv() {
                Ok(frame) => frame,
                Err(_) => break,
            },
        };
        last_frame_ms.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);

        // Birdseye: feed one downscaled frame per second per camera.
        if let Some(birdseye) = &options.birdseye {
            if last_birdseye
                .map(|last| last.elapsed() >= Duration::from_secs(1))
                .unwrap_or(true)
            {
                if let Ok((rgb, width, height)) =
                    crop_yuv_to_rgb(&frame, Rect::new(0, 0, frame.width, frame.height))
                {
                    birdseye.update(&camera.name, &rgb, width as u32, height as u32);
                }
                last_birdseye = Some(Instant::now());
            }
        }

        let t0 = Instant::now();
        let result = motion_detector.detect(&frame);
        let motion_ms = t0.elapsed().as_secs_f64() * 1000.0;

        motion_avg = motion_avg * 0.95 + motion_ms * 0.05;
        frames += 1;
        interval_frames += 1;
        boxes_total += result.boxes.len() as u64;

        let frame_time = unix_time();
        options.stats.frame(&camera.name, frame_time);

        if let Some(dump) = &mut debug_dump {
            let (luma, mw, mh) = motion_detector.debug_luma();
            let _ = dump.maybe_dump(luma, mw, mh, &result, frame_time);
        }

        #[cfg(feature = "ort-dynamic")]
        if let Some((_, result_rx)) = &face_channels {
            apply_face_results(
                result_rx,
                &mut event_manager,
                &event_db,
                &options.events,
                telegram,
                &camera.name,
            );
        }

        if let Some(writer) = preview_writer.as_mut() {
            if writer.is_due(frame_time) {
                let region = Rect::new(0, 0, frame.width, frame.height);
                match crop_yuv_to_rgb(&frame, region) {
                    Ok((rgb, width, height)) => {
                        match writer.maybe_write(frame_time, &rgb, width as u32, height as u32) {
                            Ok(Some(_)) => options.stats.preview_frame(&camera.name),
                            Ok(None) => {}
                            Err(error) => tracing::warn!(
                                camera = %camera.name,
                                error = %error,
                                "failed to write preview frame"
                            ),
                        }
                    }
                    Err(error) => tracing::warn!(
                        camera = %camera.name,
                        error = %error,
                        "failed to convert preview frame"
                    ),
                }
            }

            let should_cleanup = last_preview_cleanup
                .map_or(true, |last| last.elapsed() >= Duration::from_secs(3600));
            if should_cleanup {
                match writer.cleanup(frame_time) {
                    Ok(removed) if removed > 0 => tracing::info!(
                        camera = %camera.name,
                        removed,
                        "preview frames cleaned"
                    ),
                    Ok(_) => {}
                    Err(error) => tracing::warn!(
                        camera = %camera.name,
                        error = %error,
                        "preview cleanup failed"
                    ),
                }
                last_preview_cleanup = Some(Instant::now());
            }
        }

        if detect_enabled_for(camera, options.db_path.as_deref()) {
            if let Some(detector) = detector {
                let due = detect_interval.is_zero() || last_detect.elapsed() >= detect_interval;

                let detections = if due {
                    last_detect = Instant::now();
                    detect_frame(&frame, &result.boxes, detector, &filters)
                } else {
                    Vec::new()
                };
                detections_total += detections.len() as u64;
                options.stats.add_detections(&camera.name, detections.len());

                let stationary_threshold = tracker.config().stationary_threshold;
                let tracks = tracker.update(frame_time, detections);
                tracks_total += tracks.len() as u64;
                options.stats.add_tracks(&camera.name, tracks.len());
                stationary_total += tracks
                    .iter()
                    .filter(|track| track.is_stationary(stationary_threshold))
                    .count() as u64;

                let zone_updates = zone_tracker.update(tracks);
                zone_entries_total += zone_updates
                    .iter()
                    .filter(|update| update.new_zone_entered)
                    .count() as u64;
                loitering_total += zone_updates
                    .iter()
                    .filter(|update| !update.loitering_zones.is_empty())
                    .count() as u64;

                let event_changes = event_manager.update(frame_time, tracks, &zone_updates);
                for change in &event_changes {
                    if let Some(mqtt) = mqtt {
                        mqtt.publish_event(change.kind, &change.event);
                    }

                    if let Some(db) = &event_db {
                        if let Err(error) = db.upsert_event(&event_row(&change.event)) {
                            tracing::warn!(
                                event_id = %change.event.id,
                                error = %error,
                                "failed to persist event"
                            );
                        }
                    }

                    let ev_json = event_json(&change.event);
                    if let Some(sender) = webhooks
                        .as_ref()
                        .and_then(|w| w.read().unwrap_or_else(|e| e.into_inner()).clone())
                    {
                        sender.send(
                            if change.kind == EventChangeKind::Started {
                                "start"
                            } else {
                                "end"
                            },
                            &ev_json,
                        );
                    }
                    options.events.publish(
                        serde_json::json!({
                            "type": "event",
                            "kind": kind_str(change.kind),
                            "event": ev_json,
                        })
                        .to_string(),
                    );

                    match change.kind {
                        EventChangeKind::Started => {
                            events_started_total += 1;
                            options.stats.event_started(&camera.name);
                            tracing::info!(
                                camera = %camera.name,
                                event_id = %change.event.id,
                                label = %change.event.label,
                                zones = ?change.event.zones,
                                "event started"
                            );

                            if let Some(config) = &snapshot_config {
                                match save_snapshot(
                                    &frame,
                                    change.event.data.rect,
                                    &change.event.id,
                                    &camera.name,
                                    config,
                                ) {
                                    Ok(path) => {
                                        snapshots_total += 1;
                                        options.stats.snapshot(&camera.name);
                                        event_manager.mark_snapshot(
                                            &change.event.id,
                                            path.display().to_string(),
                                        );
                                        if let Some(db) = &event_db {
                                            if let Err(error) = db.set_event_snapshot(
                                                &change.event.id,
                                                &path.display().to_string(),
                                            ) {
                                                tracing::warn!(
                                                    event_id = %change.event.id,
                                                    error = %error,
                                                    "failed to persist event snapshot"
                                                );
                                            }
                                        }
                                        tracing::info!(
                                            camera = %camera.name,
                                            event_id = %change.event.id,
                                            path = %path.display(),
                                            "snapshot saved"
                                        );
                                    }
                                    Err(error) => tracing::warn!(
                                        camera = %camera.name,
                                        event_id = %change.event.id,
                                        error = %error,
                                        "snapshot failed"
                                    ),
                                }
                            }

                            #[cfg(feature = "ort-dynamic")]
                            if let Some((job_tx, _)) = &face_channels {
                                queue_face_job(
                                    job_tx,
                                    &frame,
                                    change.event.data.rect,
                                    &change.event.id,
                                );
                            }

                            // P0.4: queue enrichment to a dedicated worker so
                            // slow sidecars never block the camera loop.
                            if let Some(worker) = enrichment {
                                worker.enqueue(EnrichmentJob {
                                    event_id: change.event.id.clone(),
                                    camera: change.event.camera.clone(),
                                    label: change.event.label.clone(),
                                    start_time: change.event.start_time,
                                    snapshot_path: change.event.snapshot_path.clone(),
                                });
                            }

                            // LPR: accumulate recognition across frames of the
                            // vehicle event; the best plate is persisted/published.
                            #[cfg(feature = "ort-dynamic")]
                            if let Some(runtime) = &options.lpr_runtime {
                                run_lpr_on_event(
                                    runtime,
                                    &mut lpr_clusters,
                                    &frame,
                                    &change.event,
                                    &mut event_manager,
                                    &event_db,
                                    mqtt,
                                    &options.events,
                                    &camera.name,
                                );
                            }
                        }
                        EventChangeKind::Ended => {
                            #[cfg(feature = "ort-dynamic")]
                            {
                                lpr_clusters.remove(&change.event.id);
                            }
                            events_ended_total += 1;
                            tracing::info!(
                                camera = %camera.name,
                                event_id = %change.event.id,
                                label = %change.event.label,
                                "event ended"
                            );
                        }
                        EventChangeKind::Updated =>
                        {
                            #[cfg(feature = "ort-dynamic")]
                            if let Some(runtime) = &options.lpr_runtime {
                                run_lpr_on_event(
                                    runtime,
                                    &mut lpr_clusters,
                                    &frame,
                                    &change.event,
                                    &mut event_manager,
                                    &event_db,
                                    mqtt,
                                    &options.events,
                                    &camera.name,
                                );
                            }
                        }
                    }
                }
            }
        }

        // M23.2: break out of this loop on a per-camera restart request.
        if elapsed_check.elapsed() >= std::time::Duration::from_secs(2) {
            elapsed_check = Instant::now();
            if let Some(db_path) = &options.db_path {
                if let Ok(db) = RecordDb::open(db_path) {
                    if let Ok(Some(json)) = db.get_setting("camera_restart_requests") {
                        if let Ok(list) = serde_json::from_str::<Vec<String>>(&json) {
                            if list.contains(&camera.name) {
                                tracing::info!(camera = %camera.name, "camera loop restarting");
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }

        if last_report.elapsed() >= options.stats_interval {
            let interval = last_report.elapsed().as_secs_f64().max(0.001);
            let capture = source.metrics();
            let fps = interval_frames as f64 / interval;

            let skipped = interval_frames.saturating_sub((fps * interval).round() as u64);
            options.stats.capture(
                &camera.name,
                fps,
                capture.avg_read_ms(),
                capture.pool_available,
                capture.pool_capacity,
                skipped,
                capture.read_max_ms(),
                0,
            );

            tracing::info!(
                camera = %camera.name,
                frames,
                fps,
                detect_fps = camera.detect.fps,
                read_ms = capture.avg_read_ms(),
                read_max_ms = capture.read_max_ms,
                bytes = capture.bytes,
                pool_available = capture.pool_available,
                pool_capacity = capture.pool_capacity,
                motion_ms = motion_avg,
                boxes_total,
                detections_total,
                tracks_total,
                stationary_total,
                zone_entries_total,
                loitering_total,
                events_started_total,
                events_ended_total,
                snapshots_total,
                active_events = event_manager.active().count(),
                calibrating = result.calibrating,
                "stats"
            );
            interval_frames = 0;
            last_report = Instant::now();
        }
    }

    if let Some(mut child) = separate_record_child {
        let _ = child.kill();
        let _ = child.wait();
    }

    Ok(())
}

fn detect_frame(
    frame: &strazh_core::Frame,
    motion_boxes: &[strazh_core::Rect],
    detector: &DetectorShared,
    filters: &ObjectFilters,
) -> Vec<ScoredDetection> {
    if motion_boxes.is_empty() {
        return Vec::new();
    }

    let clusters =
        get_cluster_candidates(frame.width, frame.height, detector.min_region, motion_boxes);

    let mut regions: Vec<strazh_core::Rect> = clusters
        .iter()
        .map(|cluster| {
            get_cluster_region_with_grid(
                frame.width,
                frame.height,
                detector.min_region,
                cluster,
                motion_boxes,
                detector.region_grid.as_ref(),
            )
        })
        .collect();

    regions.sort_by_key(|region| (region.x, region.y, region.w, region.h));
    regions.dedup();
    regions.sort_by_key(|region| std::cmp::Reverse(region.area()));
    regions.truncate(detector.max_regions);

    let frame_area = frame.width as u64 * frame.height as u64;
    let mut scored = Vec::new();

    for region in regions {
        let tensor = match prepare_tensor(frame, region, &detector.spec) {
            Ok(tensor) => tensor,
            Err(error) => {
                tracing::debug!(error = %error, "tensor prep failed");
                continue;
            }
        };

        let raw = {
            let mut onnx = detector.detector.lock().unwrap_or_else(|e| e.into_inner());

            match onnx.detect(&tensor) {
                Ok(detections) => detections,
                Err(error) => {
                    tracing::warn!(error = %error, "detector inference failed");
                    continue;
                }
            }
        };

        for detection in raw {
            let Some(rect) = detection_to_rect(&detection, region, frame.width, frame.height)
            else {
                continue;
            };

            let label = detector
                .labels
                .get(detection.class_id)
                .cloned()
                .unwrap_or_else(|| format!("class_{}", detection.class_id));

            if is_object_filtered(&label, detection.score, rect, filters, frame_area) {
                continue;
            }

            scored.push(ScoredDetection::new(label, detection.score, rect, region));
        }
    }

    reduce_detections(frame.width, frame.height, scored, &detector.nms)
}

fn unix_time() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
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

#[cfg(test)]
mod tests {
    use super::{
        detect_enabled_for, load_effective_config, motion_config_with_override,
        record_camera_allowed,
    };
    use strazh_core::{CameraConfig, MotionConfig};
    use strazh_record::RecordDb;

    #[test]
    fn empty_allow_list_records_all_cameras() {
        assert!(record_camera_allowed(&[], "cam1"));
        assert!(record_camera_allowed(&[], "cam2"));
    }

    #[test]
    fn allow_list_records_only_listed_cameras() {
        let allow = vec!["cam1".to_string(), "cam3".to_string()];
        assert!(record_camera_allowed(&allow, "cam1"));
        assert!(record_camera_allowed(&allow, "cam3"));
        assert!(!record_camera_allowed(&allow, "cam2"));
    }

    #[test]
    fn load_effective_config_prefers_canonical_db() {
        let dir = std::env::temp_dir().join(format!("strazh_cfg_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");
        let yaml_path = dir.join("config.yml");
        std::fs::write(
            &yaml_path,
            "cameras:\n  from_yaml:\n    input: rtsp://yaml\n",
        )
        .unwrap();
        let mut cfg = strazh_core::NvrConfig::default();
        let cam = CameraConfig {
            name: "from_db".into(),
            input: Some("rtsp://db".into()),
            ..Default::default()
        };
        cfg.cameras.insert("from_db".into(), cam);
        let mut db = RecordDb::open(&db_path).unwrap();
        db.set_config(&cfg.to_canonical_json_string().unwrap())
            .unwrap();
        drop(db);
        let (loaded, raw) =
            load_effective_config(Some(yaml_path.to_str().unwrap()), Some(&db_path)).unwrap();
        assert!(loaded.cameras.contains_key("from_db"));
        assert!(!loaded.cameras.contains_key("from_yaml"));
        assert!(raw.contains("from_db"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_effective_config_uses_canonical_db_without_yaml() {
        let dir = std::env::temp_dir().join(format!("strazh_db_only_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");
        let mut cfg = strazh_core::NvrConfig::default();
        let cam = CameraConfig {
            name: "from_db".into(),
            input: Some("rtsp://db".into()),
            ..Default::default()
        };
        cfg.cameras.insert("from_db".into(), cam);
        let mut db = RecordDb::open(&db_path).unwrap();
        db.set_config(&cfg.to_canonical_json_string().unwrap())
            .unwrap();
        drop(db);
        let (loaded, _) = load_effective_config(None, Some(&db_path)).unwrap();
        assert!(loaded.cameras.contains_key("from_db"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_effective_config_fails_without_sources() {
        assert!(load_effective_config(None, None).is_err());
    }

    #[test]
    fn motion_override_applies_selected_fields() {
        let base = MotionConfig::default();
        let cfg = motion_config_with_override(
            &base,
            Some(r#"{"threshold": 42, "improve_contrast": true}"#),
        );
        assert_eq!(cfg.threshold, 42);
        assert!(cfg.improve_contrast);
        // Malformed JSON must fall back to base.
        let same = motion_config_with_override(&base, Some("{invalid"));
        assert_eq!(same.threshold, base.threshold);
    }

    #[test]
    fn detect_enabled_for_respects_db_overrides() {
        let dir = std::env::temp_dir().join(format!("strazh_detect_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");
        let cam = CameraConfig {
            name: "cam1".into(),
            detect: strazh_core::DetectConfig {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(detect_enabled_for(&cam, Some(&db_path)));
        let db = RecordDb::open(&db_path).unwrap();
        db.set_setting("camera_state", r#"{"detect_disabled":["cam1"],"disabled":[],"deleted":[],"record_disabled":[],"detect_enabled":[]}"#).unwrap();
        drop(db);
        assert!(!detect_enabled_for(&cam, Some(&db_path)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn proc_start_time_of_missing_process_is_none() {
        // P0.4: an exited/recycled PID must not yield a stale start time.
        assert!(super::proc_start_time(u32::MAX).is_none());
    }
}
