//! Event lifecycle for tracked objects.
//!
//! M5.3: start an event when a track first appears, keep it updated while the
//! object is seen, and end it after `post_capture` seconds without a
//! detection. Snapshots and MQTT build on these changes.

pub mod event;
pub mod genai;
pub mod mqtt;
pub mod semantic;
pub mod sidecar_http;
pub mod snapshot;
pub mod webhooks;

pub use event::{Event, EventChange, EventChangeKind, EventConfig, EventData, EventManager};
pub use genai::enrich_event;
pub use mqtt::{event_json, kind_str, MqttPublisher};
pub use semantic::{embed_snapshot, embed_text};
pub use snapshot::{save_snapshot, snapshot_exists, SnapshotConfig, SnapshotError};
