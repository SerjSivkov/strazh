//! `nvr-core` — the future NVR binary.
//!
//! For now it only validates and summarizes a Frigate-compatible config. The
//! `run` command (capture → motion → record) lands in M2.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use nvr_core::NvrConfig;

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
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Validate { config } => validate(&config),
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
