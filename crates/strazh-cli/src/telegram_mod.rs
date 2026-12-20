//! Telegram notifications for recognized persons.
//!
//! Sending happens on a dedicated thread with a bounded queue so face
//! recognition and capture never block on the network.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::thread;
use std::time::Duration;

use tracing::{info, warn};

#[derive(Debug, Clone)]
pub struct TelegramConfig {
    pub enabled: bool,
    pub token: String,
    pub chat_id: String,
    pub persons: Vec<String>,
    pub public_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Notification {
    pub person: String,
    pub camera: String,
    pub event_id: String,
    pub time: f64,
    /// Optional GenAI description of the event (M13.5).
    pub description: Option<String>,
}

pub struct TelegramNotifier {
    tx: Option<SyncSender<Notification>>,
}

impl TelegramNotifier {
    pub fn new(config: &TelegramConfig) -> Self {
        if !config.enabled || config.token.is_empty() || config.chat_id.is_empty() {
            return Self { tx: None };
        }

        let (tx, rx) = sync_channel::<Notification>(64);
        let token = config.token.clone();
        let chat_id = config.chat_id.clone();
        let persons = config.persons.clone();
        let public_url = config.public_url.clone();

        let count = persons.len();
        thread::spawn(move || worker(&token, &chat_id, &persons, public_url.as_deref(), rx));

        info!(persons = count, "telegram notifier started");
        Self { tx: Some(tx) }
    }

    pub fn notify(&self, notification: Notification) {
        if let Some(tx) = &self.tx {
            if tx.try_send(notification).is_err() {
                warn!("telegram queue full, notification dropped");
            }
        }
    }
}

fn worker(
    token: &str,
    chat_id: &str,
    persons: &[String],
    public_url: Option<&str>,
    rx: Receiver<Notification>,
) {
    while let Ok(notification) = rx.recv() {
        if !persons
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&notification.person))
        {
            continue;
        }

        let text = format_message(&notification, public_url);
        let url = format!("https://api.telegram.org/bot{token}/sendMessage");

        for attempt in 0..2 {
            let payload = serde_json::json!({
                "chat_id": chat_id,
                "text": text,
                "parse_mode": "HTML",
                "disable_web_page_preview": true,
            })
            .to_string();

            let result = ureq::post(&url)
                .timeout(Duration::from_secs(10))
                .set("Content-Type", "application/json")
                .send_string(&payload);

            match result {
                Ok(_) => {
                    info!(event_id = %notification.event_id, "telegram notification sent");
                    break;
                }
                Err(error) => {
                    warn!(attempt, error = %error, "telegram send failed");
                    if attempt == 0 {
                        thread::sleep(Duration::from_secs(1));
                    }
                }
            }
        }
    }
}

/// Build the HTML message body for a notification (M13.5).
fn format_message(notification: &Notification, public_url: Option<&str>) -> String {
    let time = chrono::DateTime::from_timestamp(notification.time as i64, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();

    let mut text = format!(
        "🚨 Обнаружена персона: <b>{}</b>\nКамера: {}\nВремя: {}",
        escape_html(&notification.person),
        escape_html(&notification.camera),
        time
    );
    if let Some(description) = notification
        .description
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        text.push_str(&format!("\n📝 {}", escape_html(description)));
    }
    if let Some(base) = public_url {
        text.push_str(&format!(
            "\n<a href=\"{}/api/events/{}/snapshot.jpg\">Снапшот</a>",
            base.trim_end_matches('/'),
            urlencode(&notification.event_id)
        ));
    }
    text
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn urlencode(value: &str) -> String {
    value
        .chars()
        .flat_map(|character| match character {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => {
                vec![character]
            }
            other => format!("%{:02X}", other as u32).chars().collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html() {
        assert_eq!(escape_html("<b>x</b>"), "&lt;b&gt;x&lt;/b&gt;");
    }

    #[test]
    fn urlencodes_event_id() {
        assert_eq!(urlencode("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn message_includes_genai_description_escaped() {
        let notification = Notification {
            person: "Иван".into(),
            camera: "cam1".into(),
            event_id: "e1".into(),
            time: 0.0,
            description: Some("человек <b>в куртке</b>".into()),
        };
        let text = format_message(&notification, None);
        assert!(text.contains("📝 человек &lt;b&gt;в куртке&lt;/b&gt;"));
        assert!(text.contains("<b>Иван</b>"));
        assert!(!text.contains("Снапшот"));
    }

    #[test]
    fn message_without_description_has_no_genai_line() {
        let notification = Notification {
            person: "Иван".into(),
            camera: "cam1".into(),
            event_id: "e1".into(),
            time: 0.0,
            description: None,
        };
        assert!(!format_message(&notification, None).contains("📝"));
    }
}
