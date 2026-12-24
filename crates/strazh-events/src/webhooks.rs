//! Outbound webhooks for event notifications (M20.4).
//! Best-effort: failures are logged and never block the capture loop.

use strazh_core::WebhooksConfig;

pub struct WebhookSender {
    config: WebhooksConfig,
    agent: ureq::Agent,
}

impl WebhookSender {
    pub fn new(config: &WebhooksConfig) -> Option<Self> {
        if !config.enabled || config.url.is_empty() {
            return None;
        }
        let timeout = std::time::Duration::from_secs(config.timeout_secs.clamp(1, 30));
        let agent = ureq::AgentBuilder::new()
            .timeout(timeout)
            .timeout_read(timeout)
            .timeout_write(timeout)
            .build();
        Some(Self {
            config: config.clone(),
            agent,
        })
    }

    /// Send an event JSON payload. `kind` is "start" or "end".
    pub fn send(&self, kind: &str, event: &serde_json::Value) {
        if self.config.started_only && kind != "start" {
            return;
        }
        if !self.config.labels.is_empty() {
            let label = event.get("label").and_then(|v| v.as_str()).unwrap_or("");
            if !self.config.labels.iter().any(|l| l == label) {
                return;
            }
        }
        let payload = serde_json::json!({
            "type": "event",
            "kind": kind,
            "event": event,
        });
        let mut req = self.agent.post(&self.config.url);
        if !self.config.secret.is_empty() {
            req = req.set("X-Strazh-Secret", &self.config.secret);
        }
        for attempt in 0..2 {
            match req.clone().send_json(&payload) {
                Ok(_) => return,
                Err(error) => tracing::warn!(
                    attempt,
                    error = %error,
                    "webhook delivery failed"
                ),
            }
        }
    }
}
