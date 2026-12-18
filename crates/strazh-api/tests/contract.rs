//! Contract tests against Frigate API fixtures.
//!
//! The fixtures are captured shapes of Frigate 0.18 responses. We only assert
//! the subset our API promises: clients written for Frigate must find the same
//! field names and JSON types.

use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use strazh_api::{router, ApiState};
use strazh_core::NvrConfig;
use strazh_record::{EventRow, NewRecording, RecordDb};
use tower::ServiceExt;

const YAML: &str = "cameras:\n  cam:\n    ffmpeg:\n      inputs:\n        - path: /tmp/x.mp4\n";

fn fixture(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn temp_root() -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "strazh-contract-{}-{}-{}",
        std::process::id(),
        unique,
        seq
    ));
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn state_with_db(db_path: PathBuf) -> ApiState {
    let config = NvrConfig::from_yaml_str(YAML).unwrap();
    let mut state = ApiState::new(config, YAML);
    state.db_path = Some(db_path);
    state
}

async fn get_json(state: ApiState, uri: &str) -> (StatusCode, Value) {
    let response = router(state)
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

#[tokio::test]
async fn version_matches_frigate_shape() {
    let expected = fixture("frigate_version.json");
    assert!(expected["version"].is_string(), "fixture is not realistic");

    let config = NvrConfig::from_yaml_str(YAML).unwrap();
    let (status, ours) = get_json(ApiState::new(config, YAML), "/api/version").await;

    assert_eq!(status, StatusCode::OK);
    assert!(ours["version"].is_string());
}

#[tokio::test]
async fn events_match_frigate_shape() {
    let expected = fixture("frigate_events.json");
    let fixture_event = &expected[0];

    let root = temp_root();
    let db_path = root.join("frigate.db");
    let db = RecordDb::open(&db_path).unwrap();
    db.upsert_event(&EventRow {
        id: "1764890000.123456-abcdef".into(),
        camera: "cam".into(),
        label: "person".into(),
        sub_label: None,
        start_time: 1764890000.123,
        end_time: Some(1764890010.123),
        false_positive: Some(false),
        zones: vec!["yard".into()],
        entered_zones: vec!["yard".into()],
        has_clip: true,
        has_snapshot: true,
        snapshot_path: None,
        recognized_license_plate: None,
        data: serde_json::json!({
            "box": [0.1, 0.2, 0.3, 0.4],
            "region": [0.0, 0.1, 0.5, 0.6],
            "score": 0.88,
            "top_score": 0.91,
        }),
    })
    .unwrap();

    let (status, ours) = get_json(state_with_db(db_path), "/api/events?camera=cam").await;
    assert_eq!(status, StatusCode::OK);

    let event = &ours[0];
    let required = [
        "id",
        "camera",
        "label",
        "sub_label",
        "start_time",
        "end_time",
        "false_positive",
        "zones",
        "has_clip",
        "has_snapshot",
        "thumbnail",
        "data",
    ];

    for key in required {
        assert!(event.get(key).is_some(), "response is missing {key}");
        assert!(
            fixture_event.get(key).is_some(),
            "fixture does not document {key}"
        );
    }

    // Extras our API adds on top of the Frigate response model.
    for key in ["entered_zones", "snapshot", "clip"] {
        assert!(event.get(key).is_some(), "response is missing {key}");
    }

    assert!(event["id"].is_string());
    assert!(event["start_time"].is_number());
    assert!(event["zones"].is_array());
    assert!(event["has_clip"].is_boolean());
    assert!(event["data"]["box"].is_array());
    assert!(event["data"]["score"].is_number());

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn recordings_summary_matches_frigate_shape() {
    let expected = fixture("frigate_recordings_summary.json");
    let fixture_day = &expected[0];
    let fixture_hour = &fixture_day["hours"][0];

    let root = temp_root();
    let db_path = root.join("frigate.db");
    let db = RecordDb::open(&db_path).unwrap();
    for start in [100.0, 110.0] {
        db.insert_recording(&NewRecording {
            camera: "cam".into(),
            path: format!("/rec/{start}.mp4"),
            start_time: start,
            end_time: start + 10.0,
            duration: 10.0,
            motion: 5,
            objects: 1,
            stream_type: "main".into(),
            local_date: "2026-12-05".into(),
            local_hour: "03".into(),
        })
        .unwrap();
    }

    let (status, ours) = get_json(state_with_db(db_path), "/api/cam/recordings/summary").await;
    assert_eq!(status, StatusCode::OK);

    let day = &ours[0];
    for key in ["day", "hours"] {
        assert!(day.get(key).is_some(), "response is missing {key}");
        assert!(
            fixture_day.get(key).is_some(),
            "fixture does not document {key}"
        );
    }
    assert!(day["day"].is_string());

    let hour = &day["hours"][0];
    for key in ["hour", "duration", "events", "motion", "objects"] {
        assert!(hour.get(key).is_some(), "response is missing {key}");
        assert!(
            fixture_hour.get(key).is_some(),
            "fixture does not document {key}"
        );
    }
    assert!(hour["hour"].is_string());
    assert!(hour["duration"].is_number());

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stats_match_frigate_shape() {
    let expected = fixture("frigate_stats.json");
    assert!(expected["cameras"].is_object(), "fixture is not realistic");

    let config = NvrConfig::from_yaml_str(YAML).unwrap();
    let state = ApiState::new(config, YAML);
    state.stats.frame("cam", 1000.0);

    let (status, ours) = get_json(state, "/api/stats").await;
    assert_eq!(status, StatusCode::OK);
    assert!(ours["cameras"].is_object());
    assert!(ours["cameras"]["cam"]["frames"].is_number());
    assert!(ours["version"].is_string());
}
