//! MQTT publishing for events.
//!
//! Topics use `mqtt.topic_prefix` (`strazh` by default):
//! * `<prefix>/events` — JSON with `type` (`new`/`update`/`end`), `before`,
//!   `after`;
//! * `<prefix>/<camera>/<label>` — `ON` / `OFF`;
//! * `<prefix>/available` — `online` / `offline`.
//!
//! Set `topic_prefix: frigate` to keep existing Frigate consumers working.
//!
//! When `mqtt.enabled` is false, [`MqttPublisher::new`] returns `None` and the
//! runner pays no cost.

use std::time::Duration;

use rumqttc::{Client, MqttOptions, QoS};
use serde_json::{json, Value};
use strazh_core::MqttConfig;

use crate::event::{Event, EventChangeKind};

pub struct MqttPublisher {
    client: Client,
    prefix: String,
}

impl MqttPublisher {
    /// Connect to the broker. Returns `None` when MQTT is disabled.
    pub fn new(config: &MqttConfig, client_id: &str) -> Option<Self> {
        if !config.enabled {
            return None;
        }

        let (host, port) = parse_host(&config.host);
        let mut options = MqttOptions::new(client_id, host, port);
        options.set_keep_alive(Duration::from_secs(30));

        if !config.user.is_empty() {
            options.set_credentials(config.user.clone(), config.password.clone());
        }

        let (client, mut connection) = Client::new(options, 10);
        let prefix = sanitize_prefix(&config.topic_prefix);

        std::thread::spawn(move || {
            for notification in connection.iter() {
                if let Err(error) = notification {
                    tracing::warn!(error = %error, "mqtt connection error");
                }
            }
        });

        Some(Self { client, prefix })
    }

    pub fn publish_availability(&self, online: bool) {
        let payload = if online { "online" } else { "offline" };

        if let Err(error) = self.client.publish(
            availability_topic(&self.prefix),
            QoS::AtLeastOnce,
            true,
            payload,
        ) {
            tracing::warn!(error = %error, "mqtt availability publish failed");
        }
    }

    pub fn publish_event(&self, kind: EventChangeKind, event: &Event) {
        let event_value = event_json(event);
        let before = if kind == EventChangeKind::Started {
            json!({})
        } else {
            event_value.clone()
        };

        let payload = json!({
            "type": kind_str(kind),
            "before": before,
            "after": event_value,
        });

        if let Err(error) = self.client.publish(
            events_topic(&self.prefix),
            QoS::AtLeastOnce,
            false,
            payload.to_string(),
        ) {
            tracing::warn!(error = %error, "mqtt event publish failed");
        }

        let state = if kind == EventChangeKind::Ended {
            "OFF"
        } else {
            "ON"
        };
        let topic = object_topic(&self.prefix, &event.camera, &event.label);

        if let Err(error) = self.client.publish(topic, QoS::AtLeastOnce, false, state) {
            tracing::warn!(error = %error, "mqtt object state publish failed");
        }
    }
}

pub fn events_topic(prefix: &str) -> String {
    format!("{prefix}/events")
}

pub fn availability_topic(prefix: &str) -> String {
    format!("{prefix}/available")
}

pub fn object_topic(prefix: &str, camera: &str, label: &str) -> String {
    format!("{prefix}/{camera}/{label}")
}

fn sanitize_prefix(value: &str) -> String {
    let trimmed = value.trim().trim_matches('/');

    if trimmed.is_empty() {
        "strazh".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn kind_str(kind: EventChangeKind) -> &'static str {
    match kind {
        EventChangeKind::Started => "new",
        EventChangeKind::Updated => "update",
        EventChangeKind::Ended => "end",
    }
}

pub fn event_json(event: &Event) -> Value {
    json!({
        "id": event.id,
        "camera": event.camera,
        "label": event.label,
        "sub_label": event.sub_label,
        "start_time": event.start_time,
        "end_time": event.end_time,
        "false_positive": event.false_positive,
        "zones": event.zones,
        "entered_zones": event.entered_zones,
        "has_clip": event.has_clip,
        "has_snapshot": event.has_snapshot,
        "recognized_license_plate": event.data.recognized_license_plate,
        "data": {
            "box": event.data.box_norm,
            "region": event.data.region_norm,
            "score": event.data.score,
            "top_score": event.data.top_score,
        }
    })
}

fn parse_host(host: &str) -> (String, u16) {
    if let Some((host, port)) = host.rsplit_once(':') {
        if let Ok(port) = port.parse::<u16>() {
            return (host.to_string(), port);
        }
    }

    (
        if host.is_empty() {
            "127.0.0.1".to_string()
        } else {
            host.to_string()
        },
        1883,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Event, EventData};
    use strazh_core::Rect;

    fn event() -> Event {
        Event {
            id: "10.0-cam-1".into(),
            camera: "cam".into(),
            label: "person".into(),
            sub_label: None,
            start_time: 10.0,
            end_time: Some(11.0),
            false_positive: None,
            zones: vec!["entrance".into()],
            entered_zones: vec!["entrance".into()],
            has_clip: false,
            has_snapshot: true,
            snapshot_path: Some("/tmp/snap.jpg".into()),
            data: EventData {
                box_norm: [0.1, 0.2, 0.3, 0.4],
                region_norm: [0.0, 0.1, 0.5, 0.6],
                score: 0.9,
                top_score: 0.9,
                rect: Rect::new(10, 10, 20, 20),
                region: Rect::new(0, 0, 100, 100),
                recognized_license_plate: None,
            },
        }
    }

    #[test]
    fn event_json_has_api_fields() {
        let value = event_json(&event());
        assert_eq!(value["id"], "10.0-cam-1");
        assert_eq!(value["camera"], "cam");
        assert_eq!(value["label"], "person");
        assert_eq!(value["zones"][0], "entrance");
        let box_x = value["data"]["box"][0].as_f64().unwrap();
        assert!((box_x - 0.1).abs() < 1e-5);
        assert_eq!(value["has_snapshot"].as_bool(), Some(true));
    }

    #[test]
    fn kind_strings_match_frigate() {
        assert_eq!(kind_str(EventChangeKind::Started), "new");
        assert_eq!(kind_str(EventChangeKind::Updated), "update");
        assert_eq!(kind_str(EventChangeKind::Ended), "end");
    }

    #[test]
    fn disabled_mqtt_returns_none() {
        let config = MqttConfig {
            enabled: false,
            host: "localhost".into(),
            user: String::new(),
            password: String::new(),
            topic_prefix: "strazh".into(),
        };
        assert!(MqttPublisher::new(&config, "test").is_none());
    }

    #[test]
    fn topics_use_prefix() {
        assert_eq!(events_topic("strazh"), "strazh/events");
        assert_eq!(availability_topic("strazh"), "strazh/available");
        assert_eq!(object_topic("strazh", "cam", "person"), "strazh/cam/person");
        assert_eq!(events_topic("frigate"), "frigate/events");
    }

    #[test]
    fn host_parsing() {
        assert_eq!(parse_host("192.168.1.10"), ("192.168.1.10".into(), 1883));
        assert_eq!(
            parse_host("192.168.1.10:1884"),
            ("192.168.1.10".into(), 1884)
        );
        assert_eq!(parse_host(""), ("127.0.0.1".into(), 1883));
    }
}
