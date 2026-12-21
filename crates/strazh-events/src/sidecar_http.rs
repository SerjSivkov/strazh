//! P1.4: bounded HTTP response reading for HTTP sidecars (GenAI / semantic).
//! A faulty sidecar must not be able to force an unbounded allocation.

use std::io::Read;
use std::time::Duration;

use serde_json::Value;

/// Maximum bytes accepted from a sidecar response (1 MiB).
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// POST JSON to `url` and parse a bounded JSON response.
pub fn post_json_capped(url: &str, body: &Value, timeout_secs: u64) -> Result<Value, String> {
    let response = ureq::post(url)
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
        .map_err(|error| error.to_string())?;

    let mut reader = response.into_reader().take(MAX_RESPONSE_BYTES as u64 + 1);
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|error| format!("response read: {error}"))?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(format!(
            "sidecar response too large (> {MAX_RESPONSE_BYTES} bytes)"
        ));
    }
    serde_json::from_slice(&bytes).map_err(|error| format!("invalid JSON: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_is_one_megabyte() {
        assert_eq!(MAX_RESPONSE_BYTES, 1024 * 1024);
    }
}
