//! Face recognition runtime and worker (M23.8).

use std::path::PathBuf;
#[cfg(feature = "ort-dynamic")]
use std::sync::{Arc, Mutex};

#[cfg(feature = "ort-dynamic")]
use crate::telegram::{Notification, TelegramNotifier};
#[cfg(feature = "ort-dynamic")]
use anyhow::Result;
use clap::ValueEnum;
#[cfg(feature = "ort-dynamic")]
use strazh_api::EventBus;
#[cfg(feature = "ort-dynamic")]
use strazh_core::{NvrConfig, Rect};
#[cfg(feature = "ort-dynamic")]
use strazh_detect::crop_yuv_to_rgb;
#[cfg(feature = "ort-dynamic")]
use strazh_events::{event_json, EventManager};
#[cfg(feature = "ort-dynamic")]
use strazh_face::{
    init_environment, recognize_faces, sync_from_dir, EmbeddingSpec, FaceConfig, FaceDetector,
    FaceEmbedder, FaceLibrary, OnnxEmbedder, YuNetDetector,
};
#[cfg(feature = "ort-dynamic")]
use strazh_record::{PersonStore, RecordDb};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub(crate) enum FaceEmbeddingArg {
    #[default]
    Facenet,
    Arcface,
}

/// CLI options for face recognition models.
#[derive(Debug, Clone, Default)]
#[cfg_attr(not(feature = "ort-dynamic"), allow(dead_code))]
pub(crate) struct FaceOptions {
    pub(crate) faces_dir: Option<PathBuf>,
    pub(crate) model: Option<PathBuf>,
    pub(crate) embedding: Option<PathBuf>,
    pub(crate) lib: Option<PathBuf>,
    pub(crate) kind: FaceEmbeddingArg,
}

impl FaceOptions {
    pub(crate) fn requested(&self) -> bool {
        self.faces_dir.is_some() || self.model.is_some() || self.embedding.is_some()
    }
}

#[cfg(feature = "ort-dynamic")]
#[cfg(feature = "ort-dynamic")]
pub(crate) struct FaceShared {
    detector: Mutex<Box<dyn FaceDetector>>,
    embedder: Mutex<Box<dyn FaceEmbedder>>,
    library: Mutex<FaceLibrary>,
    persons: Mutex<PersonStore>,
    config: FaceConfig,
}

#[cfg(feature = "ort-dynamic")]
#[cfg(feature = "ort-dynamic")]
pub(crate) fn build_face_runtime(
    options: &FaceOptions,
    config: &NvrConfig,
    db_path: &std::path::Path,
) -> Result<Option<Arc<FaceShared>>> {
    if !config.face_recognition.enabled {
        return Ok(None);
    }

    let (Some(dir), Some(model), Some(embedding), Some(lib)) = (
        &options.faces_dir,
        &options.model,
        &options.embedding,
        &options.lib,
    ) else {
        if options.requested() {
            anyhow::bail!(
                "face recognition requires --faces-dir, --face-model, --face-embedding \
                 and --face-lib/--onnx-lib"
            );
        }
        return Ok(None);
    };

    let face_config = FaceConfig {
        detection_threshold: config.face_recognition.detection_threshold,
        min_area: config.face_recognition.min_area,
        recognition_threshold: config.face_recognition.recognition_threshold,
        unknown_score: config.face_recognition.unknown_score,
        min_faces: config.face_recognition.min_faces as usize,
        blur_confidence_filter: config.face_recognition.blur_confidence_filter,
    };

    let environment = init_environment(lib)?;
    let mut detector = YuNetDetector::new(
        &environment,
        model,
        face_config.detection_threshold,
        face_config.min_area,
    )?;
    let spec = match options.kind {
        FaceEmbeddingArg::Facenet => EmbeddingSpec::facenet(),
        FaceEmbeddingArg::Arcface => EmbeddingSpec::arcface(),
    };
    let mut embedder = OnnxEmbedder::new(&environment, embedding, spec)?;

    let library = FaceLibrary::open(dir.join("faces.db"))?;
    let stats = sync_from_dir(&library, dir, &mut detector, &mut embedder, &face_config)?;
    tracing::info!(
        faces_dir = %dir.display(),
        added = stats.added,
        skipped = stats.skipped,
        failed = stats.failed,
        removed = stats.removed,
        "face library synced"
    );

    let persons = PersonStore::open(db_path)?;

    Ok(Some(Arc::new(FaceShared {
        detector: Mutex::new(Box::new(detector)),
        embedder: Mutex::new(Box::new(embedder)),
        library: Mutex::new(library),
        persons: Mutex::new(persons),
        config: face_config,
    })))
}

#[cfg(feature = "ort-dynamic")]
#[cfg(feature = "ort-dynamic")]
pub(crate) struct FaceJob {
    event_id: String,
    rgb: Vec<u8>,
    width: u32,
    height: u32,
}

#[cfg(feature = "ort-dynamic")]
#[cfg(feature = "ort-dynamic")]
pub(crate) type FaceResult = (String, String);

/// Spawn a dedicated recognition thread; the camera loop only queues crops
/// and polls results, so slow inference never stalls capture.
#[cfg(feature = "ort-dynamic")]
#[cfg(feature = "ort-dynamic")]
pub(crate) fn start_face_worker(
    face: Arc<FaceShared>,
) -> (
    std::sync::mpsc::SyncSender<FaceJob>,
    std::sync::mpsc::Receiver<FaceResult>,
) {
    let (job_tx, job_rx) = std::sync::mpsc::sync_channel::<FaceJob>(4);
    let (result_tx, result_rx) = std::sync::mpsc::channel::<FaceResult>();

    std::thread::spawn(move || {
        while let Ok(job) = job_rx.recv() {
            if let Some(name) = recognize_job(&face, &job) {
                if result_tx.send((job.event_id, name)).is_err() {
                    break;
                }
            }
        }
    });

    (job_tx, result_rx)
}

#[cfg(feature = "ort-dynamic")]
#[cfg(feature = "ort-dynamic")]
fn recognize_job(face: &FaceShared, job: &FaceJob) -> Option<String> {
    let mut detector = face
        .detector
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let mut embedder = face
        .embedder
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());

    let faces = recognize_faces(
        &mut **detector,
        &mut **embedder,
        &job.rgb,
        job.width,
        job.height,
        &face.config,
    )
    .ok()?;

    if faces.is_empty() {
        return None;
    }

    let library = face
        .library
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());

    let trained = library
        .classify(&faces[0].embedding, face.config.recognition_threshold)
        .ok()
        .flatten();

    let persons = face
        .persons
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());

    let mut person_ids: Vec<String> = Vec::new();
    for detected in &faces {
        if let Ok((person_id, _)) = persons.link_event(
            &job.event_id,
            &detected.embedding,
            face.config.recognition_threshold,
        ) {
            person_ids.push(person_id);
        }
    }

    if person_ids.is_empty() {
        return None;
    }

    if let Some(matched) = trained {
        if let Some(person) = persons.person(&person_ids[0]).ok().flatten() {
            if person.name != matched.name {
                let _ = persons.update(&person.id, Some(&matched.name), Some(true));
            }
        }
    }

    Some(person_ids[0].clone())
}

#[cfg(feature = "ort-dynamic")]
#[cfg(feature = "ort-dynamic")]
pub(crate) fn queue_face_job(
    sender: &std::sync::mpsc::SyncSender<FaceJob>,
    frame: &strazh_core::Frame,
    rect: Rect,
    event_id: &str,
) {
    let margin = (rect.w.max(rect.h) as f32 * 0.1) as u32;
    let region = rect.expand(margin, frame.width, frame.height);

    let Ok((rgb, width, height)) = crop_yuv_to_rgb(frame, region) else {
        return;
    };

    // Best effort: drop the job when the worker is busy with previous events.
    let _ = sender.try_send(FaceJob {
        event_id: event_id.to_string(),
        rgb,
        width: width as u32,
        height: height as u32,
    });
}

#[cfg(feature = "ort-dynamic")]
#[cfg(feature = "ort-dynamic")]
pub(crate) fn apply_face_results(
    receiver: &std::sync::mpsc::Receiver<FaceResult>,
    event_manager: &mut EventManager,
    event_db: &Option<RecordDb>,
    events: &EventBus,
    telegram: Option<&TelegramNotifier>,
    camera: &str,
) {
    while let Ok((event_id, name)) = receiver.try_recv() {
        if !event_manager.set_sub_label(&event_id, Some(name.clone())) {
            continue;
        }

        tracing::info!(event_id, sub_label = %name, "face recognized");

        if let Some(notifier) = telegram {
            let start_time = event_manager
                .event(&event_id)
                .map(|event| event.start_time)
                .unwrap_or_else(|| {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|duration| duration.as_secs_f64())
                        .unwrap_or(0.0)
                });
            // Include the GenAI description from the event attributes when
            // available (M13.5). The sidecar writes it to `data.genai`.
            let description = event_db
                .as_ref()
                .and_then(|db| db.event(&event_id).ok().flatten())
                .and_then(|row| {
                    row.data
                        .get("genai")
                        .and_then(|value| value.as_str())
                        .map(str::to_string)
                });
            notifier.notify(Notification {
                person: name.clone(),
                camera: camera.to_string(),
                event_id: event_id.clone(),
                time: start_time,
                description,
            });
        }

        if let Some(event) = event_manager.event(&event_id).cloned() {
            if let Some(db) = event_db {
                if let Err(error) = db.upsert_event(&crate::event_row(&event)) {
                    tracing::warn!(event_id, error = %error, "failed to persist sub-label");
                }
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
