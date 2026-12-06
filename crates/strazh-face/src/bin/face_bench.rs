//! Standalone face benchmark: detect, align and embed an image.
//!
//! Usage:
//!   strazh-face-bench <image> <facedet.onnx> <embedding.onnx> <arcface|facenet> \
//!                  <libonnxruntime.so> [repeat] [compare.jpg] [aligned.png] [aligned_size]
//!
//! Prints detections, embedding size, average latency, CPU time and — with a
//! second image — the L2 distance between the largest faces.

use std::env;
use std::process::ExitCode;
use std::time::Instant;

use strazh_face::{
    align_face, distance, init_environment, load_rgb, recognize_faces, save_rgb, EmbeddingSpec,
    FaceConfig, FaceDetector, FaceEmbedder, OnnxEmbedder, RecognizedFace, YuNetDetector,
};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();

    if args.len() < 6 {
        eprintln!(
            "usage: {} <image> <facedet.onnx> <embedding.onnx> <arcface|facenet> \
             <libonnxruntime.so> [repeat] [compare.jpg] [aligned.png] [aligned_size]",
            args[0]
        );
        return ExitCode::FAILURE;
    }

    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), strazh_face::FaceError> {
    let image_path = &args[1];
    let detector_model = &args[2];
    let embedding_model = &args[3];
    let spec = match args[4].as_str() {
        "arcface" => EmbeddingSpec::arcface(),
        "facenet" => EmbeddingSpec::facenet(),
        other => {
            return Err(strazh_face::FaceError::Model(format!(
                "unknown embedding kind {other}; expected arcface or facenet"
            )))
        }
    };
    let lib = &args[5];
    let repeat = args
        .get(6)
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(3)
        .max(1);
    let compare = args.get(7).filter(|value| !value.is_empty());
    let save_aligned = args.get(8).filter(|value| !value.is_empty());
    let aligned_size = args
        .get(9)
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);

    let config = FaceConfig {
        detection_threshold: 0.7,
        min_area: 100,
        ..FaceConfig::default()
    };

    let environment = init_environment(lib)?;
    let mut detector = YuNetDetector::new(
        &environment,
        detector_model,
        config.detection_threshold,
        config.min_area,
    )?;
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
            save_rgb(path, &aligned, size, size)?;
            println!("aligned:   {path} ({size}x{size})");
        }
    }

    let (user_start, sys_start) = cpu_times();
    let started = Instant::now();
    let mut detect_seconds = 0.0;
    let mut embed_seconds = 0.0;
    let mut embedded_faces = 0usize;

    for _ in 0..repeat {
        let detect_started = Instant::now();
        let detections = detector.detect(&rgb, width, height)?;
        detect_seconds += detect_started.elapsed().as_secs_f64();

        for detection in detections {
            if detection.rect.area() < config.min_area as u64 {
                continue;
            }

            let embed_started = Instant::now();
            let aligned = align_face(
                &rgb,
                width,
                height,
                &detection.landmarks,
                embedder.input_size(),
            )?;
            let _ = embedder.embed(&aligned)?;
            embed_seconds += embed_started.elapsed().as_secs_f64();
            embedded_faces += 1;
        }
    }

    let elapsed = started.elapsed().as_secs_f64();
    let (user_end, sys_end) = cpu_times();

    println!("runs:      {repeat}");
    println!(
        "avg:       {:.2} ms ({:.1} fps)",
        elapsed / repeat as f64 * 1000.0,
        repeat as f64 / elapsed
    );
    println!(
        "detect:    {:.2} ms/run",
        detect_seconds / repeat as f64 * 1000.0
    );
    println!(
        "embed:     {:.2} ms/face",
        if embedded_faces > 0 {
            embed_seconds / embedded_faces as f64 * 1000.0
        } else {
            0.0
        }
    );
    println!(
        "cpu:       user {:.3}s sys {:.3}s",
        user_end - user_start,
        sys_end - sys_start
    );

    if let Some(compare_path) = compare {
        let (other_rgb, other_width, other_height) = load_rgb(compare_path)?;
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
                let value = distance(&left.embedding, &right.embedding);
                println!(
                    "compare:   {compare_path} distance={value:.4} match={}",
                    value <= config.recognition_threshold
                );
            }
            _ => println!("compare:   no face found in one of the images"),
        }
    }

    Ok(())
}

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

#[cfg(unix)]
fn cpu_times() -> (f64, f64) {
    // SAFETY: `getrusage` fills a zeroed `rusage`; the return value is checked.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            let user = usage.ru_utime.tv_sec as f64 + usage.ru_utime.tv_usec as f64 / 1_000_000.0;
            let system = usage.ru_stime.tv_sec as f64 + usage.ru_stime.tv_usec as f64 / 1_000_000.0;
            (user, system)
        } else {
            (0.0, 0.0)
        }
    }
}

#[cfg(not(unix))]
fn cpu_times() -> (f64, f64) {
    (0.0, 0.0)
}
