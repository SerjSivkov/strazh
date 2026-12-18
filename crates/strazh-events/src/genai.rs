//! GenAI enrichment for events (M11.6).
//!
//! Calls an optional HTTP sidecar with event metadata and stores the returned
//! description in `events.data.genai`. Failures are logged and never block
//! event processing.

use std::time::Duration;

use serde_json::{json, Value};
use strazh_core::GenAiConfig;

use crate::event::Event;

/// Call the GenAI sidecar for an event. Returns the parsed JSON payload on
/// success, `None` when disabled, filtered out, or on any error.
pub fn enrich_event(config: &GenAiConfig, event: &Event) -> Option<Value> {
    if !config.enabled || config.url.trim().is_empty() {
        return None;
    }
    if !config.labels.is_empty() && !config.labels.contains(&event.label) {
        return None;
    }

    let snapshot = event
        .snapshot_path
        .as_deref()
        .map(|path| format!("file://{path}"))
        .unwrap_or_default();
    let body = json!({
        "camera": event.camera,
        "label": event.label,
        "event_id": event.id,
        "snapshot_url": snapshot,
        "start_time": event.start_time,
    });

    let response = ureq::post(&config.url)
        .timeout(Duration::from_secs(config.timeout_secs.max(1)))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string());

    let value = match response {
        Ok(response) => response
            .into_string()
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok()),
        Err(error) => {
            tracing::warn!(error = %error, "genai enrichment request failed");
            return None;
        }
    };

    match value {
        Some(value) => Some(value),
        None => {
            tracing::warn!("genai enrichment returned invalid JSON");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_config_returns_none() {
        assert!(enrich_event(&GenAiConfig::default(), &test_event()).is_none());
    }

    #[test]
    fn label_filter_applies() {
        let config = GenAiConfig {
            enabled: true,
            url: "http://127.0.0.1:1/none".into(),
            labels: vec!["car".into()],
            ..GenAiConfig::default()
        };
        // person event is filtered out before any network call.
        assert!(enrich_event(&config, &test_event()).is_none());
    }

    fn test_event() -> Event {
        Event {
            id: "e1".into(),
            camera: "cam".into(),
            label: "person".into(),
            sub_label: None,
            start_time: 1.0,
            end_time: None,
            false_positive: None,
            zones: Vec::new(),
            entered_zones: Vec::new(),
            has_clip: false,
            has_snapshot: false,
            snapshot_path: None,
            data: crate::EventData {
                box_norm: [0.0; 4],
                region_norm: [0.0; 4],
                score: 0.9,
                top_score: 0.9,
                rect: strazh_core::Rect::new(0, 0, 1, 1),
                region: strazh_core::Rect::new(0, 0, 1, 1),
                recognized_license_plate: None,
            },
        }
    }
}
