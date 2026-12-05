//! HTTP API compatible with the Frigate routes used by the UI.
//!
//! M7.1 exposes `/api/version`, `/api/config` and `/api/stats`. Recording,
//! event and VOD routes build on the same [`ApiState`].

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use nvr_core::NvrConfig;
use serde::Serialize;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Per-camera counters maintained by the runner.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CameraCounters {
    pub frames: u64,
    pub detections: u64,
    pub tracks: u64,
    pub events: u64,
    pub snapshots: u64,
    pub preview_frames: u64,
    pub last_frame_time: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsSnapshot {
    pub service: &'static str,
    pub version: &'static str,
    pub uptime_seconds: f64,
    pub cameras: BTreeMap<String, CameraCounters>,
}

/// Shared counters, cheap enough to update once per frame.
pub struct Stats {
    inner: Mutex<BTreeMap<String, CameraCounters>>,
    started: Instant,
}

impl std::fmt::Debug for Stats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stats")
            .field("started", &self.started)
            .finish_non_exhaustive()
    }
}

impl Default for Stats {
    fn default() -> Self {
        Self::new()
    }
}

impl Stats {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(BTreeMap::new()),
            started: Instant::now(),
        }
    }

    fn with<R>(&self, camera: &str, update: impl FnOnce(&mut CameraCounters) -> R) -> R {
        let mut cameras = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let counters = cameras.entry(camera.to_string()).or_default();
        update(counters)
    }

    pub fn frame(&self, camera: &str, frame_time: f64) {
        self.with(camera, |counters| {
            counters.frames += 1;
            counters.last_frame_time = Some(frame_time);
        });
    }

    pub fn add_detections(&self, camera: &str, count: usize) {
        self.with(camera, |counters| counters.detections += count as u64);
    }

    pub fn add_tracks(&self, camera: &str, count: usize) {
        self.with(camera, |counters| counters.tracks += count as u64);
    }

    pub fn event_started(&self, camera: &str) {
        self.with(camera, |counters| counters.events += 1);
    }

    pub fn snapshot(&self, camera: &str) {
        self.with(camera, |counters| counters.snapshots += 1);
    }

    pub fn preview_frame(&self, camera: &str) {
        self.with(camera, |counters| counters.preview_frames += 1);
    }

    pub fn snapshot_json(&self) -> StatsSnapshot {
        StatsSnapshot {
            service: "nvr-core",
            version: VERSION,
            uptime_seconds: self.started.elapsed().as_secs_f64(),
            cameras: self
                .inner
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
        }
    }
}

/// Everything a handler needs; cheap to clone.
#[derive(Clone)]
pub struct ApiState {
    pub config: Arc<NvrConfig>,
    /// Original YAML, returned verbatim by `/api/config` like Frigate.
    pub config_yaml: Arc<String>,
    pub stats: Arc<Stats>,
    pub db_path: Option<PathBuf>,
    pub preview_dir: Option<PathBuf>,
    pub snapshot_dir: Option<PathBuf>,
}

impl ApiState {
    pub fn new(config: NvrConfig, config_yaml: impl Into<String>) -> Self {
        Self {
            config: Arc::new(config),
            config_yaml: Arc::new(config_yaml.into()),
            stats: Arc::new(Stats::new()),
            db_path: None,
            preview_dir: None,
            snapshot_dir: None,
        }
    }
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/version", get(version_handler))
        .route("/api/config", get(config_handler))
        .route("/api/stats", get(stats_handler))
        .with_state(state)
}

#[derive(Serialize)]
struct VersionResponse {
    service: &'static str,
    version: &'static str,
}

async fn version_handler() -> Json<VersionResponse> {
    Json(VersionResponse {
        service: "nvr-core",
        version: VERSION,
    })
}

async fn config_handler(State(state): State<ApiState>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/yaml; charset=utf-8")],
        state.config_yaml.as_str().to_string(),
    )
        .into_response()
}

async fn stats_handler(State(state): State<ApiState>) -> Json<StatsSnapshot> {
    Json(state.stats.snapshot_json())
}

/// Serve until the future is cancelled.
pub async fn serve(state: ApiState, addr: SocketAddr) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "api listening");
    axum::serve(listener, router(state)).await
}

/// Serve on a dedicated runtime; used by the synchronous runner.
pub fn serve_blocking(state: ApiState, addr: SocketAddr) -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(serve(state, addr))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn test_state() -> ApiState {
        let yaml = "cameras:\n  cam:\n    ffmpeg:\n      inputs:\n        - path: /tmp/x.mp4\n";
        let config = NvrConfig::from_yaml_str(yaml).unwrap();
        ApiState::new(config, yaml)
    }

    async fn body_string(response: Response) -> String {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn version_endpoint() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/version")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["version"], VERSION);
        assert_eq!(json["service"], "nvr-core");
    }

    #[tokio::test]
    async fn config_returns_yaml() {
        let state = test_state();
        let expected = state.config_yaml.to_string();
        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/config")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/yaml; charset=utf-8"
        );
        assert_eq!(body_string(response).await, expected);
    }

    #[tokio::test]
    async fn stats_report_counters() {
        let state = test_state();
        state.stats.frame("cam", 1000.0);
        state.stats.add_detections("cam", 2);
        state.stats.add_tracks("cam", 1);
        state.stats.event_started("cam");
        state.stats.snapshot("cam");
        state.stats.preview_frame("cam");

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/stats")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["cameras"]["cam"]["frames"], 1);
        assert_eq!(json["cameras"]["cam"]["detections"], 2);
        assert_eq!(json["cameras"]["cam"]["tracks"], 1);
        assert_eq!(json["cameras"]["cam"]["events"], 1);
        assert_eq!(json["cameras"]["cam"]["snapshots"], 1);
        assert_eq!(json["cameras"]["cam"]["preview_frames"], 1);
        assert!(json["uptime_seconds"].as_f64().unwrap() >= 0.0);
    }

    #[tokio::test]
    async fn unknown_route_is_404() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/nope")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}
