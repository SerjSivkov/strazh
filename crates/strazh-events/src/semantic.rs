//! Semantic-search embedding client (M11.7).
//!
//! Talks to an optional HTTP sidecar that turns text or an image URL into a
//! float vector. The vector is stored in SQLite and ranked by cosine similarity.

use std::time::Duration;

use serde_json::{json, Value};
use strazh_core::SemanticSearchConfig;

/// POST a JSON body to the sidecar and parse a float vector from the response.
/// The response may be `{"embedding":[...]}` or a bare `[...]` array.
pub fn request_embedding(config: &SemanticSearchConfig, body: Value) -> Option<Vec<f32>> {
    if !config.enabled || config.url.trim().is_empty() {
        return None;
    }

    let response = ureq::post(&config.url)
        .timeout(Duration::from_secs(config.timeout_secs.max(1)))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string());

    let value = match response {
        Ok(response) => match response.into_string() {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(value) => value,
                Err(error) => {
                    tracing::warn!(error = %error, "semantic search invalid JSON");
                    return None;
                }
            },
            Err(error) => {
                tracing::warn!(error = %error, "semantic search response error");
                return None;
            }
        },
        Err(error) => {
            tracing::warn!(error = %error, "semantic search request failed");
            return None;
        }
    };

    let array = value
        .get("embedding")
        .or_else(|| value.get("vector"))
        .unwrap_or(&value);
    let values = array.as_array()?;
    let embedding: Vec<f32> = values
        .iter()
        .filter_map(|value| value.as_f64().map(|number| number as f32))
        .collect();
    if embedding.is_empty() {
        None
    } else {
        Some(embedding)
    }
}

/// Embed a text query (e.g. "red car at the entrance").
pub fn embed_text(config: &SemanticSearchConfig, text: &str) -> Option<Vec<f32>> {
    request_embedding(config, json!({ "text": text }))
}

/// Embed an event snapshot so it can be found later by a text query.
pub fn embed_snapshot(config: &SemanticSearchConfig, image_url: &str) -> Option<Vec<f32>> {
    request_embedding(config, json!({ "image_url": image_url }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_config_returns_none() {
        assert!(embed_text(&SemanticSearchConfig::default(), "car").is_none());
    }

    #[test]
    fn parses_bare_array() {
        let value: Value = serde_json::from_str("[0.1, 0.2, 0.3]").unwrap();
        let array = value.as_array().unwrap();
        let embedding: Vec<f32> = array
            .iter()
            .filter_map(|v| v.as_f64().map(|n| n as f32))
            .collect();
        assert_eq!(embedding.len(), 3);
        assert!((embedding[0] - 0.1).abs() < 1e-6);
    }
}
