//! Asynchronous event enrichment worker (P0.4).
//!
//! GenAI description and semantic embedding call optional HTTP sidecars that
//! can take seconds. Running them on the per-frame camera loop would stall
//! capture/detection for every camera, so jobs are queued to a dedicated
//! thread with a bounded queue. The worker opens its own SQLite connection
//! once and never blocks the camera loop.

use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::Duration;

use strazh_core::{GenAiConfig, SemanticSearchConfig};
use strazh_events::{embed_snapshot, enrich_event};
use strazh_record::RecordDb;
use tracing::{info, warn};

const QUEUE_CAPACITY: usize = 128;
const STOP_POLL: Duration = Duration::from_millis(500);

/// Minimal owned snapshot of an event needed by the sidecars.
#[derive(Debug, Clone)]
pub struct EnrichmentJob {
    pub event_id: String,
    pub camera: String,
    pub label: String,
    pub start_time: f64,
    pub snapshot_path: Option<String>,
}

pub struct EnrichmentWorker {
    tx: Option<SyncSender<EnrichmentJob>>,
}

impl EnrichmentWorker {
    /// Create a worker. When both sidecars are disabled, no thread is started.
    pub fn new(
        genai: GenAiConfig,
        semantic: SemanticSearchConfig,
        db_path: Option<std::path::PathBuf>,
    ) -> Self {
        if !genai.enabled && !semantic.enabled {
            return Self { tx: None };
        }

        let (tx, rx) = sync_channel::<EnrichmentJob>(QUEUE_CAPACITY);
        thread::spawn(move || worker(&genai, &semantic, db_path.as_deref(), rx));
        info!("event enrichment worker started");
        Self { tx: Some(tx) }
    }

    /// Queue an event for enrichment. Drops silently (with a warning) when the
    /// queue is full — enrichment is best-effort and must never block capture.
    pub fn enqueue(&self, job: EnrichmentJob) {
        if let Some(tx) = &self.tx {
            if tx.try_send(job).is_err() {
                warn!("enrichment queue full, job dropped");
            }
        }
    }
}

fn worker(
    genai: &GenAiConfig,
    semantic: &SemanticSearchConfig,
    db_path: Option<&std::path::Path>,
    rx: Receiver<EnrichmentJob>,
) {
    // One connection for the worker's lifetime; opened lazily on first job.
    let mut db: Option<RecordDb> = None;
    if let Some(path) = db_path {
        match RecordDb::open(path) {
            Ok(opened) => db = Some(opened),
            Err(error) => warn!(error = %error, "enrichment worker cannot open db"),
        }
    }

    loop {
        let job = match rx.recv_timeout(STOP_POLL) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };

        if genai.enabled {
            let event = strazh_events::Event {
                id: job.event_id.clone(),
                camera: job.camera.clone(),
                label: job.label.clone(),
                sub_label: None,
                start_time: job.start_time,
                end_time: None,
                false_positive: None,
                zones: Vec::new(),
                entered_zones: Vec::new(),
                has_clip: false,
                has_snapshot: false,
                snapshot_path: job.snapshot_path.clone(),
                data: strazh_events::EventData {
                    box_norm: [0.0; 4],
                    region_norm: [0.0; 4],
                    score: 0.0,
                    top_score: 0.0,
                    rect: strazh_core::Rect::new(0, 0, 0, 0),
                    region: strazh_core::Rect::new(0, 0, 0, 0),
                    recognized_license_plate: None,
                },
            };
            if let Some(description) = enrich_event(genai, &event) {
                if let Some(db) = &db {
                    let mut attributes = serde_json::Map::new();
                    attributes.insert("genai".into(), description);
                    if let Err(error) = db
                        .set_event_attributes(&job.event_id, &serde_json::Value::Object(attributes))
                    {
                        warn!(event_id = %job.event_id, error = %error, "failed to persist genai enrichment");
                    }
                }
            }
        }

        if semantic.enabled {
            if let Some(path) = &job.snapshot_path {
                let url = format!("file://{path}");
                if let Some(embedding) = embed_snapshot(semantic, &url) {
                    if let Some(db) = &db {
                        if let Err(error) = db.set_embedding(&job.event_id, &embedding, "semantic")
                        {
                            warn!(event_id = %job.event_id, error = %error, "failed to persist event embedding");
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_worker_is_a_noop() {
        let worker = EnrichmentWorker::new(
            GenAiConfig::default(),
            SemanticSearchConfig::default(),
            None,
        );
        assert!(worker.tx.is_none());
        // Must not panic even when enqueue is called on a disabled worker.
        worker.enqueue(EnrichmentJob {
            event_id: "e1".into(),
            camera: "cam".into(),
            label: "person".into(),
            start_time: 1.0,
            snapshot_path: None,
        });
    }
}
