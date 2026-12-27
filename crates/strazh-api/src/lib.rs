//! HTTP API compatible with the Frigate routes used by the UI.
//!
//! M7.1 exposes `/api/version`, `/api/config` and `/api/stats`. Recording,
//! event and VOD routes build on the same [`ApiState`].

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::DefaultBodyLimit;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use strazh_core::NvrConfig;
use strazh_face::FaceLibrary;
use strazh_record::{
    export_hls, frame_path, latest_frame, list_frames, load_segments, remux_clip, sanitize_camera,
    snapshot_from_recording, DaySummary, DbError, EventRow, EventSummaryDay, EventSummaryLabel,
    EventsQuery, PersonStore, RecordDb,
};
use tokio::sync::broadcast;

pub mod restart;
pub mod session;
pub mod system;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const UI_INDEX: &str = include_str!("../../../ui/index.html");
const UI_APP_JS: &str = include_str!("../../../ui/app.js");
const UI_I18N_JS: &str = include_str!("../../../ui/i18n.js");
const UI_STYLE_CSS: &str = include_str!("../../../ui/style.css");
const UI_HLS_JS: &str = include_str!("../../../ui/hls.min.js");
const UI_FAVICON: &str = include_str!("../../../ui/assets/favicon.svg");
const UI_NO_SIGNAL: &str = include_str!("../../../ui/assets/no-signal.svg");
const UI_MANIFEST: &str = include_str!("../../../ui/manifest.webmanifest");
const UI_SW: &str = include_str!("../../../ui/sw.js");

/// JSON error in Frigate's `{"success": false, "message": ...}` shape.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Unauthorized")
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl From<DbError> for ApiError {
    fn from(error: DbError) -> Self {
        // M24.9: SQLite contention is transient — return 503 so clients/proxies
        // can retry instead of treating it as an internal server error.
        if error.is_busy() {
            return Self::unavailable(format!("database error: {error}"));
        }
        Self::internal(format!("database error: {error}"))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({
                "success": false,
                "message": self.message,
            })),
        )
            .into_response()
    }
}

fn ensure_camera(state: &ApiState, camera: &str) -> Result<(), ApiError> {
    if state.config_snapshot().cameras.contains_key(camera) {
        Ok(())
    } else {
        Err(ApiError::not_found(format!("camera {camera} not found")))
    }
}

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
    /// Frames per second over the last stats interval.
    pub capture_fps: f64,
    /// Average time blocked reading a frame (decode + pipe + pacing).
    pub read_wait_ms: f64,
    pub pool_available: u64,
    pub pool_capacity: u64,
    /// Frames skipped by capture/detection throttling (M20.3).
    pub skipped: u64,
    /// Average decode/read time over the interval (ms).
    pub decode_ms: f64,
    /// Frames waiting in the buffer pool (capacity - available).
    pub queue: u64,
    /// Frames dropped due to a full pool or stalled pipeline.
    pub drops: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsSnapshot {
    pub service: &'static str,
    pub version: &'static str,
    pub uptime_seconds: f64,
    pub cameras: BTreeMap<String, CameraCounters>,
    pub system: system::SystemMetrics,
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

    #[allow(clippy::too_many_arguments)]
    pub fn capture(
        &self,
        camera: &str,
        fps: f64,
        read_wait_ms: f64,
        pool_available: usize,
        pool_capacity: usize,
        skipped: u64,
        decode_ms: f64,
        drops: u64,
    ) {
        self.with(camera, |counters| {
            counters.capture_fps = fps;
            counters.read_wait_ms = read_wait_ms;
            counters.pool_available = pool_available as u64;
            counters.pool_capacity = pool_capacity as u64;
            counters.skipped = skipped;
            counters.decode_ms = decode_ms;
            counters.queue = pool_capacity.saturating_sub(pool_available) as u64;
            counters.drops = drops;
        });
    }

    pub fn last_frame_time(&self, camera: &str) -> Option<f64> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get(camera)
            .and_then(|c| c.last_frame_time)
    }

    pub fn snapshot_json(&self, sys: system::SystemMetrics) -> StatsSnapshot {
        StatsSnapshot {
            service: "strazh",
            version: VERSION,
            uptime_seconds: self.started.elapsed().as_secs_f64(),
            cameras: self
                .inner
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone(),
            system: sys,
        }
    }
}

/// Fan-out bus for WebSocket clients.
#[derive(Debug, Clone)]
pub struct EventBus {
    tx: broadcast::Sender<String>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(1));
        Self { tx }
    }

    /// Publish a message; no subscribers is not an error.
    pub fn publish(&self, message: impl Into<String>) {
        let _ = self.tx.send(message.into());
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(256)
    }
}

/// Cached single frames for disabled cameras (camera → (timestamp, JPEG)).
type FrameCache = Arc<Mutex<std::collections::HashMap<String, (std::time::Instant, Vec<u8>)>>>;

/// Everything a handler needs; cheap to clone.
#[derive(Clone)]
pub struct ApiState {
    /// Live config cache; refreshed from SQLite `config` on every mutation (M17.2).
    config: Arc<std::sync::RwLock<Arc<NvrConfig>>>,
    /// Original YAML, returned verbatim by `/api/config` like Frigate.
    pub config_yaml: Arc<String>,
    /// Path to the config file on disk (for the PUT editor, if writable).
    pub config_path: Option<PathBuf>,
    pub stats: Arc<Stats>,
    pub events: EventBus,
    pub db_path: Option<PathBuf>,
    pub preview_dir: Option<PathBuf>,
    pub snapshot_dir: Option<PathBuf>,
    /// Cache directory for generated HLS playlists.
    pub vod_dir: Option<PathBuf>,
    /// SQLite database with face embeddings.
    pub face_db_path: Option<PathBuf>,
    /// SQLite database with persons and event links.
    pub persons_db_path: Option<PathBuf>,
    /// Base URL of go2rtc HLS (e.g. https://nvr.example.com:1984).
    pub live_url: Option<String>,
    /// FFmpeg binary for frame extraction and remuxing.
    pub ffmpeg: PathBuf,
    /// Cameras allowed to write segments (from env/CLI).
    pub record_cameras: Vec<String>,
    /// Retention in days from env/CLI.
    pub retention_days: u32,
    /// Shared birdseye mosaic state (when enabled).
    pub birdseye: Option<Arc<strazh_record::Birdseye>>,
    /// Previous /proc/stat sample for system CPU usage.
    cpu_prev: Arc<Mutex<Option<[u64; 8]>>>,
    /// Previous Docker cgroup sample for per-container CPU usage.
    cgroup_prev: Arc<Mutex<Option<system::CgroupSample>>>,
    /// Directory with face gallery photos (`<faces_dir>/<name>/*.jpg`).
    pub face_dir: Option<PathBuf>,
    /// Face recognition model paths (from runner CLI options).
    #[cfg(feature = "ort-dynamic")]
    pub face_models: Option<strazh_face::FaceModels>,
    #[cfg(not(feature = "ort-dynamic"))]
    pub face_models: Option<()>,
    /// Cached daily archive estimate (bytes, days, cameras) and timestamp (M25.3).
    #[allow(clippy::type_complexity)]
    pub archive_estimate_cache: Arc<Mutex<Option<(std::time::Instant, u64, usize, usize)>>>,
    /// Limits concurrent FFmpeg subprocesses spawned by API handlers (M24.3).
    pub ffmpeg_semaphore: Arc<tokio::sync::Semaphore>,
    /// Live outbound webhook sender, replaceable from the UI without restart (M22.5).
    pub webhooks: Arc<std::sync::RwLock<Option<Arc<strazh_events::webhooks::WebhookSender>>>>,
    /// Previous (free_gb, timestamp) sample for disk exhaustion prediction (M23.12).
    disk_prev: Arc<Mutex<Option<(f64, std::time::Instant)>>>,
    /// P0.5: serializes config writes so concurrent PUTs cannot collide.
    config_write_lock: Arc<Mutex<()>>,
    /// Short-lived on-demand frames for disabled cameras.
    frame_cache: FrameCache,
    /// Web login cookie sessions.
    pub sessions: Arc<session::SessionStore>,
}

impl ApiState {
    /// Snapshot of the current config (cheap Arc clone).
    pub fn config_snapshot(&self) -> Arc<NvrConfig> {
        Arc::clone(
            &self
                .config
                .read()
                .unwrap_or_else(|poison| poison.into_inner()),
        )
    }

    /// Replace the in-memory config cache after a successful DB write.
    pub fn set_config_cache(&self, config: NvrConfig) {
        *self
            .config
            .write()
            .unwrap_or_else(|poison| poison.into_inner()) = Arc::new(config);
    }

    /// Reload the canonical config from SQLite (M17.2). Returns the new version.
    pub async fn reload_config_from_db(&self) -> Result<i64, ApiError> {
        let db_path = events_db(self)?;
        let (version, json) =
            tokio::task::spawn_blocking(move || -> Result<(i64, String), ApiError> {
                let db = RecordDb::open(&db_path)?;
                match db.get_config()? {
                    Some((version, json, _)) => Ok((version, json)),
                    None => Err(ApiError::unavailable("canonical config is not imported")),
                }
            })
            .await
            .map_err(|error| ApiError::internal(error.to_string()))??;
        let config = NvrConfig::from_json_str(&json)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        self.set_config_cache(config);
        Ok(version)
    }

    pub fn new(config: NvrConfig, config_yaml: impl Into<String>) -> Self {
        Self {
            config: Arc::new(std::sync::RwLock::new(Arc::new(config))),
            config_yaml: Arc::new(config_yaml.into()),
            config_path: None,
            stats: Arc::new(Stats::new()),
            events: EventBus::default(),
            db_path: None,
            preview_dir: None,
            snapshot_dir: None,
            vod_dir: None,
            face_db_path: None,
            persons_db_path: None,
            live_url: None,
            ffmpeg: PathBuf::from("ffmpeg"),
            record_cameras: Vec::new(),
            retention_days: 3,
            birdseye: None,
            cpu_prev: Arc::new(Mutex::new(None)),
            cgroup_prev: Arc::new(Mutex::new(None)),
            disk_prev: Arc::new(Mutex::new(None)),
            config_write_lock: Arc::new(Mutex::new(())),
            face_dir: None,
            face_models: None,
            webhooks: Arc::new(std::sync::RwLock::new(None)),
            ffmpeg_semaphore: Arc::new(tokio::sync::Semaphore::new(4)),
            archive_estimate_cache: Arc::new(Mutex::new(None)),
            frame_cache: Arc::new(Mutex::new(std::collections::HashMap::new())),
            sessions: Arc::new(session::SessionStore::default()),
        }
    }
}

/// P1.11: reject cross-origin state-changing requests (CSRF) when an Origin
/// header is present and does not match the request's Host. Requests without
/// Origin (curl, same-origin fetch, server-to-server) pass through.
pub async fn csrf_middleware(
    State(state): State<ApiState>,
    request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let method = request.method().clone();
    if matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(request).await;
    }
    // M18.2: cookie-authenticated mutations require a CSRF token matching the
    // session-bound token (double-submit cookie + header). API clients using
    // Basic/Bearer are unaffected.
    // Login establishes a new session + CSRF token, so a stale cookie must not
    // block the login request itself.
    if request.uri().path() != "/api/auth/login" {
        if let Some(session) = cookie_token(request.headers(), SESSION_COOKIE) {
            let provided = request
                .headers()
                .get("x-csrf-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !state.sessions.verify_csrf(&session, provided) {
                return (StatusCode::FORBIDDEN, "invalid CSRF token").into_response();
            }
        } else if request.headers().get(header::AUTHORIZATION).is_some() {
            // M24.7: browsers cache Basic credentials and send them on
            // cross-site form POSTs. Require an explicit same-origin Origin
            // (or a custom header, which forces CORS preflight) on mutations.
            let origin = request
                .headers()
                .get(header::ORIGIN)
                .and_then(|v| v.to_str().ok());
            let custom = request.headers().get("x-strazh-client").is_some();
            let host = request
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let same_origin = origin
                .map(|o| {
                    let o_host = o
                        .trim_start_matches("http://")
                        .trim_start_matches("https://")
                        .split('/')
                        .next()
                        .unwrap_or("");
                    o_host.eq_ignore_ascii_case(host)
                })
                .unwrap_or(false);
            if !custom && !same_origin {
                return (
                    StatusCode::FORBIDDEN,
                    "cross-origin Basic mutation rejected",
                )
                    .into_response();
            }
        }
    }
    if let Some(origin) = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
    {
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let origin_host = origin
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .split('/')
            .next()
            .unwrap_or("");
        if !host.is_empty() && !origin_host.eq_ignore_ascii_case(host) {
            return (StatusCode::FORBIDDEN, "cross-origin request rejected").into_response();
        }
    }
    next.run(request).await
}

const SESSION_COOKIE: &str = "strazh_session";
const CSRF_COOKIE: &str = "strazh_csrf";

fn cookie_token(headers: &HeaderMap, name: &str) -> Option<String> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(raw) = value.to_str() else { continue };
        for part in raw.split(';') {
            let part = part.trim();
            if let Some((key, val)) = part.split_once('=') {
                if key == name {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b) {
        diff |= left ^ right;
    }
    diff == 0
}

fn session_cookie_header(token: &str, max_age: u32) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static(""))
}

fn csrf_cookie_header(token: &str, max_age: u32) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "{CSRF_COOKIE}={token}; Path=/; SameSite=Lax; Max-Age={max_age}"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// Optional authentication middleware. When `auth.enabled` is false the
/// request passes through unchanged (backwards compatible). When enabled it
/// accepts a `strazh_session` cookie issued by `/api/auth/login`,
/// `Authorization: Bearer <token>` (if configured), or HTTP Basic with the
/// configured user/password.
pub async fn auth_middleware(
    State(state): State<ApiState>,
    request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let auth = &state.config_snapshot().auth;
    // P0.2: liveness endpoints must stay public so the Docker HEALTHCHECK and
    // basic readiness probes work even when auth is enabled. Static UI assets
    // must be public too so the login form can load before authentication.
    let path = request.uri().path();
    // M26.3: /metrics may be restricted with STRAZH_METRICS_AUTH=1 (when auth
    // is enabled). /api/status/metrics is always authenticated. Liveness
    // endpoints and static UI assets remain public for the login form.
    let public_metrics =
        path == "/metrics" && std::env::var("STRAZH_METRICS_AUTH").ok().as_deref() != Some("1");
    if path == "/api/version"
        || path == "/api/version/assets"
        || public_metrics
        || path == "/status"
        || path == "/"
        || path == "/api/auth/login"
        || path == "/api/auth/session"
        || path.starts_with("/assets/")
        || path == "/sw.js"
        || path == "/manifest.webmanifest"
    {
        return next.run(request).await;
    }
    if !auth.configured() {
        return next.run(request).await;
    }
    if let Some(token) = cookie_token(request.headers(), SESSION_COOKIE) {
        if let Some((_, role)) = state.sessions.identity(&token) {
            if role == "viewer"
                && !matches!(request.method(), &Method::GET | &Method::HEAD)
                && path != "/api/auth/logout"
            {
                return (StatusCode::FORBIDDEN, "viewer role is read-only").into_response();
            }
            return next.run(request).await;
        }
    }

    let header = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");

    // P2.1: constant-time byte comparison to avoid leaking credentials via
    // early-exit timing.
    fn ct_eq(a: &[u8], b: &[u8]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        let mut diff = 0u8;
        for (left, right) in a.iter().zip(b) {
            diff |= left ^ right;
        }
        diff == 0
    }

    // M26.5: resolve the effective role uniformly for cookie, Bearer and Basic.
    let mut api_role: Option<String> = None;
    if !auth.token.is_empty() {
        let expected = format!("Bearer {}", auth.token);
        if ct_eq(header.as_bytes(), expected.as_bytes()) {
            api_role = Some("admin".to_string());
        }
    }
    if api_role.is_none() && !auth.user.is_empty() && header.starts_with("Basic ") {
        if let Some(encoded) = header.strip_prefix("Basic ") {
            if let Ok(decoded) =
                base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded)
            {
                if let Ok(pair) = std::str::from_utf8(&decoded) {
                    if let Some((user, password)) = pair.split_once(':') {
                        api_role = verify_user(&state, user, password);
                    }
                }
            }
        }
    }

    if api_role.is_none() {
        // M25.6: rate-limit Basic/Bearer brute force, not just /api/auth/login.
        let peer = request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|p| p.0);
        let ip = client_login_ip(request.headers(), peer);
        let key = format!("api-auth:{ip}");
        if state
            .sessions
            .rate_limited(&key, 30, std::time::Duration::from_secs(300))
        {
            return (StatusCode::TOO_MANY_REQUESTS, "Too many API auth attempts").into_response();
        }
        state
            .sessions
            .record_failure(&key, std::time::Duration::from_secs(300));
        // Never send WWW-Authenticate: Basic — browsers remember it and pop up
        // a native credential dialog instead of letting the SPA login form run.
        let mut response = (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
        if path.starts_with("/api/") {
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        return response;
    }
    // M26.5: viewer role is read-only for Basic/Bearer too.
    if api_role.as_deref() == Some("viewer")
        && !matches!(request.method(), &Method::GET | &Method::HEAD)
    {
        return (StatusCode::FORBIDDEN, "viewer role is read-only").into_response();
    }
    next.run(request).await
}

/// Refresh the live config cache after successful settings mutations (M17.2).
async fn config_sync_middleware(
    State(state): State<ApiState>,
    request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let path = request.uri().path().to_string();
    let method = request.method().clone();
    let response = next.run(request).await;
    if response.status().is_success()
        && (method == Method::PUT || method == Method::PATCH)
        && (path.starts_with("/api/settings/")
            || path.starts_with("/api/cameras/") && path.ends_with("/motion"))
    {
        // Best-effort: ignore when canonical config has not been imported yet.
        let _ = state.reload_config_from_db().await;
    }
    response
}

/// M26.13: correlation id for every HTTP request. Accepts X-Request-Id from
/// the caller (bounded to safe characters) or generates a random hex id.
async fn request_id_middleware(request: Request<axum::body::Body>, next: Next) -> Response {
    let supplied = request
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 64
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .map(str::to_string);
    let request_id = supplied
        .unwrap_or_else(|| crate::session::random_salt_hex() + &crate::session::random_salt_hex());
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let span = tracing::info_span!(
        "http.request",
        request_id = %request_id,
        method = %method,
        path = %path
    );
    let _enter = span.enter();
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        "x-request-id",
        HeaderValue::from_str(&request_id).unwrap_or_else(|_| HeaderValue::from_static("unknown")),
    );
    tracing::info!(status = %response.status(), "http.response");
    response
}

/// M25.20: baseline security headers for all HTTP responses.
/// CSP allows inline styles/scripts used by the self-hosted SPA (no inline
/// event handlers remain after M25.17).
async fn security_headers_middleware(request: Request<axum::body::Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' ws: wss:; font-src 'self' data:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'; form-action 'self'",
        ),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert(
        "Permissions-Policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    response
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/", get(ui_index_handler))
        .route("/assets/app.js", get(ui_js_handler))
        .route("/assets/i18n.js", get(ui_i18n_handler))
        .route("/assets/style.css", get(ui_css_handler))
        .route("/assets/hls.min.js", get(ui_hls_handler))
        .route("/assets/favicon.svg", get(ui_favicon_handler))
        .route("/assets/no-signal.svg", get(ui_no_signal_handler))
        .route("/manifest.webmanifest", get(ui_manifest_handler))
        .route("/sw.js", get(ui_sw_handler))
        .route("/status", get(index_handler))
        .route(
            "/api/cameras",
            get(cameras_handler).post(camera_create_handler),
        )
        .route("/api/birdseye/latest.jpg", get(birdseye_handler))
        .route("/api/birdseye/info", get(birdseye_info_handler))
        .route(
            "/api/settings/record-cameras",
            get(record_cameras_handler).put(record_cameras_update_handler),
        )
        .route(
            "/api/settings/camera-order",
            get(camera_order_handler).put(camera_order_update_handler),
        )
        .route(
            "/api/settings/camera-names",
            get(camera_names_handler).put(camera_names_update_handler),
        )
        .route(
            "/api/settings/camera-state",
            get(camera_state_handler).put(camera_state_update_handler),
        )
        .route(
            "/api/settings/camera-groups",
            get(camera_groups_handler).put(camera_groups_update_handler),
        )
        .route("/api/settings/export", get(settings_export_handler))
        .route("/api/settings/import", post(settings_import_handler))
        .route("/api/cameras/:camera/frame", get(camera_frame_handler))
        .route("/api/cameras/:camera/restart", post(camera_restart_handler))
        .route(
            "/api/cameras/:camera/motion",
            get(camera_motion_handler)
                .patch(camera_motion_update_handler)
                .delete(camera_motion_reset_handler),
        )
        .route("/api/:camera/latest.jpg", get(latest_frame_handler))
        .route("/api/version", get(version_handler))
        .route("/api/version/assets", get(asset_version_handler))
        .route("/api/health/history", get(health_history_handler))
        .route("/api/telegram/digest", get(telegram_digest_handler))
        .route("/api/telegram/digest/send", post(telegram_digest_send_handler))
        .route("/metrics", get(prometheus_handler))
        .route("/api/status/metrics", get(prometheus_handler))
        .route("/api/v2/status", get(version_handler))
        .route("/api/openapi.json", get(openapi_handler))
        .route("/api/v2/openapi.json", get(openapi_handler))
        .route("/api/auth/login", post(auth_login_handler))
        .route("/api/auth/logout", post(auth_logout_handler))
        .route("/api/auth/session", get(auth_session_handler))
        .route("/api/auth/password", post(auth_password_handler))
        .route(
            "/api/auth/users",
            get(auth_users_handler).post(auth_user_create_handler),
        )
        .route(
            "/api/auth/users/:username",
            delete(auth_user_delete_handler),
        )
        .route("/api/auth/log", get(auth_log_handler))
        .route("/api/system/restart", post(restart_handler))
        .route(
            "/api/config",
            get(config_handler).put(config_update_handler),
        )
        .route(
            "/api/config/canonical",
            get(canonical_config_handler).put(canonical_config_update_handler),
        )
        .route("/api/config/export", get(config_export_handler))
        .route(
            "/api/settings/retention",
            get(retention_settings_handler).put(retention_settings_update_handler),
        )
        .route(
            "/api/settings/retention/cameras",
            get(retention_cameras_handler).put(retention_cameras_update_handler),
        )
        .route(
            "/api/settings/webhooks",
            get(webhooks_settings_handler).put(webhooks_settings_update_handler),
        )
        .route("/api/stats", get(stats_handler))
        .route(
            "/api/:camera/recordings/summary",
            get(recordings_summary_handler),
        )
        .route(
            "/api/:camera/recordings/:frame_time/snapshot.jpg",
            get(recording_snapshot_handler),
        )
        .route(
            "/api/preview/:camera/start/:start/end/:end/frames",
            get(preview_frames_handler),
        )
        .route("/api/preview/:camera/:file", get(preview_frame_handler))
        .route(
            "/api/preview/:camera/start/:start/end/:end/clip.mp4",
            get(preview_clip_handler),
        )
        .route("/api/events", get(events_handler))
        .route(
            "/api/events/presets",
            get(event_presets_handler).post(event_preset_create_handler),
        )
        .route("/api/events/presets/:name", delete(event_preset_delete_handler))
        .route("/api/events/search", get(events_search_handler))
        .route("/api/events/summary", get(events_summary_handler))
        .route("/api/timeline", get(timeline_handler))
        .route("/api/log", get(log_handler))
        .route("/api/events/:event_id/review", patch(event_review_handler))
        .route(
            "/api/events/bulk/false_positive",
            patch(bulk_false_positive_handler),
        )
        .route("/api/events/bulk/delete", post(bulk_delete_handler))
        .route("/api/events/bulk/classify", patch(bulk_classify_handler))
        .route(
            "/api/classes",
            get(classes_handler).put(classes_update_handler),
        )
        .route("/api/events/purge", post(events_purge_handler))
        .route("/api/recordings/purge", post(recordings_purge_handler))
        .route("/api/recordings/count", get(recordings_count_handler))
        .route(
            "/api/events/:event_id",
            get(event_handler).delete(event_delete_handler),
        )
        .route(
            "/api/events/:event_id/false_positive",
            patch(event_false_positive_handler),
        )
        .route(
            "/api/events/:event_id/attributes",
            patch(event_attributes_handler),
        )
        .route("/api/events/:event_id/plate", patch(event_plate_handler))
        .route("/api/faces", get(faces_handler))
        .route("/api/sub_labels", get(sub_labels_handler))
        .route("/api/persons", get(persons_handler))
        .route(
            "/api/persons/:person_id",
            get(person_handler)
                .patch(person_update_handler)
                .delete(person_delete_handler),
        )
        .route(
            "/api/persons/:person_id/events",
            post(person_add_event_handler),
        )
        .route(
            "/api/persons/:person_id/events/:event_id",
            delete(person_remove_event_handler),
        )
        .route("/api/persons/:person_id/train", post(person_train_handler))
        .route("/api/persons/reprocess", post(persons_reprocess_handler))
        .route(
            "/api/events/:event_id/snapshot.jpg",
            get(event_snapshot_handler),
        )
        .route(
            "/api/events/:event_id/thumbnail.jpg",
            get(event_snapshot_handler),
        )
        .route("/api/events/:event_id/clip.mp4", get(event_clip_handler))
        .route("/api/events/:event_id/crop.jpg", get(event_crop_handler))
        .route(
            "/api/:camera/start/:start/end/:end/clip.mp4",
            get(clip_handler),
        )
        .route(
            "/api/vod/:camera/start/:start/end/:end/:file",
            get(vod_file_handler),
        )
        .route("/api/vod/download", get(vod_download_handler))
        .route("/api/live/:camera/*path", get(live_proxy_handler))
        .route("/ws", get(ws_handler))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        // M17.2: every successful settings mutation refreshes the live config
        // cache from SQLite so auth/cameras/record flags stay in sync.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            config_sync_middleware,
        ))
        // P1.11: cross-origin mutating requests are rejected when they carry
        // an Origin header that does not match the request's Host (basic auth
        // is sent automatically by browsers, so CSRF needs an explicit guard).
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            csrf_middleware,
        ))
        .layer(axum::middleware::from_fn(
            |req: axum::extract::Request<axum::body::Body>, next: axum::middleware::Next| async move {
                let mut req = req;
                if req.extensions().get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().is_none() {
                    req.extensions_mut().insert(axum::extract::ConnectInfo(
                        std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                    ));
                }
                next.run(req).await
            },
        ))
        .layer(axum::middleware::from_fn(request_id_middleware))
        .layer(axum::middleware::from_fn(security_headers_middleware))
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
        .with_state(state)
}

async fn ui_index_handler() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        UI_INDEX,
    )
        .into_response()
}

async fn ui_i18n_handler() -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        UI_I18N_JS,
    )
        .into_response()
}

async fn ui_js_handler() -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        UI_APP_JS,
    )
        .into_response()
}

async fn ui_favicon_handler() -> Response {
    ([(header::CONTENT_TYPE, "image/svg+xml")], UI_FAVICON).into_response()
}

async fn ui_no_signal_handler() -> Response {
    ([(header::CONTENT_TYPE, "image/svg+xml")], UI_NO_SIGNAL).into_response()
}

async fn ui_hls_handler() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        UI_HLS_JS,
    )
        .into_response()
}

async fn ui_manifest_handler() -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/manifest+json"),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        UI_MANIFEST,
    )
        .into_response()
}

async fn ui_sw_handler() -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        UI_SW,
    )
        .into_response()
}

async fn ui_css_handler() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        UI_STYLE_CSS,
    )
        .into_response()
}

#[derive(Debug, Serialize)]
struct CameraInfo {
    name: String,
    friendly_name: String,
    enabled: bool,
    detect_enabled: bool,
    width: u32,
    height: u32,
    fps: u32,
    zones: Vec<String>,
    record_enabled: bool,
    motion_threshold: u8,
    motion_frame_height: u32,
    motion_mask_count: usize,
    /// Seconds since the last captured frame (None = no frames yet).
    last_frame_age_seconds: Option<f64>,
    /// True when no frame arrived for more than 30 seconds (M16.4).
    stale: bool,
    /// Seconds since the last recording segment in the SQLite index (M19.4).
    last_segment_age_seconds: Option<f64>,
    /// go2rtc HLS URL for live view (when configured).
    live_url: Option<String>,
}

/// Add a camera to the canonical config in SQLite (M19.3). Requires
/// `strazh config import` first; changes apply after a restart.
#[derive(Deserialize)]
struct CameraCreateBody {
    name: String,
    friendly_name: String,
    input: String,
    #[serde(default = "default_camera_fps")]
    fps: u32,
    #[serde(default = "default_camera_width")]
    width: u32,
    #[serde(default = "default_camera_height")]
    height: u32,
    #[serde(default)]
    detect_enabled: bool,
    #[serde(default = "default_true")]
    record_enabled: bool,
}

fn default_camera_fps() -> u32 {
    5
}
fn default_camera_width() -> u32 {
    1280
}
fn default_camera_height() -> u32 {
    720
}
fn default_true() -> bool {
    true
}

async fn camera_create_handler(
    State(state): State<ApiState>,
    Json(body): Json<CameraCreateBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let name = body.name.trim().to_string();
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(ApiError::bad_request(
            "camera name must be 1..64 ASCII alphanumeric/_/- chars",
        ));
    }
    let input = body.input.trim().to_string();
    if input.is_empty()
        || (!input.starts_with("rtsp://")
            && !input.starts_with("http://")
            && !input.starts_with("https://"))
    {
        return Err(ApiError::bad_request(
            "input must be an RTSP or HTTP(S) URL",
        ));
    }
    let friendly = body.friendly_name.trim().to_string();
    let (detect_enabled, record_enabled) = (body.detect_enabled, body.record_enabled);
    let (fps, width, height) = (body.fps, body.width, body.height);
    let name_for_closure = name.clone();
    let db_path = events_db(&state)?;
    let write_lock = Arc::clone(&state.config_write_lock);
    let version = tokio::task::spawn_blocking(move || -> Result<i64, ApiError> {
        let _guard = write_lock
            .lock()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let mut db = RecordDb::open(&db_path)?;
        let (_, json, _) = db.get_config()?.ok_or_else(|| {
            ApiError::unavailable("canonical config is not imported; run `strazh config import`")
        })?;
        let mut config =
            NvrConfig::from_json_str(&json).map_err(|e| ApiError::internal(e.to_string()))?;
        if config.cameras.contains_key(&name_for_closure) {
            return Err(ApiError::bad_request("camera already exists"));
        }
        let detect = strazh_core::DetectConfig {
            enabled: detect_enabled,
            fps,
            width,
            height,
            ..Default::default()
        };
        let record = strazh_core::RecordConfig {
            enabled: record_enabled,
            ..Default::default()
        };
        let camera = strazh_core::CameraConfig {
            name: name_for_closure.clone(),
            friendly_name: if friendly.is_empty() {
                name_for_closure.clone()
            } else {
                friendly
            },
            input: Some(input),
            detect,
            record,
            ..Default::default()
        };
        config.cameras.insert(name_for_closure.clone(), camera);
        let canonical = config
            .to_canonical_json_string()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(db.set_config(&canonical)?)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    state.reload_config_from_db().await?;
    Ok(Json(
        serde_json::json!({"success": true, "camera": name, "config_version": version, "restart_required": true}),
    ))
}

async fn birdseye_handler(State(state): State<ApiState>) -> Result<Response, ApiError> {
    let birdseye = state
        .birdseye
        .ok_or_else(|| ApiError::unavailable("birdseye is not enabled"))?;
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiError> {
        let path = birdseye.jpeg_path();
        if !path.exists() {
            birdseye
                .render()
                .map_err(|error| ApiError::internal(error.to_string()))?;
        }
        std::fs::read(&path).map_err(|error| ApiError::internal(error.to_string()))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg")),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        bytes,
    )
        .into_response())
}

async fn birdseye_info_handler(
    State(state): State<ApiState>,
) -> Result<Json<strazh_record::BirdseyeInfo>, ApiError> {
    let birdseye = state
        .birdseye
        .ok_or_else(|| ApiError::unavailable("birdseye is not enabled"))?;
    Ok(Json(birdseye.info()))
}

/// Disabled/deleted camera overrides stored in SQLite settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CameraState {
    #[serde(default)]
    pub disabled: Vec<String>,
    #[serde(default)]
    pub deleted: Vec<String>,
    /// Cameras explicitly excluded from recording (works even when the
    /// record_cameras allow-list is empty, which means "all cameras").
    #[serde(default)]
    pub record_disabled: Vec<String>,
    /// Camera names with detection explicitly enabled from the UI.
    /// Empty means follow the config YAML.
    #[serde(default)]
    pub detect_enabled: Vec<String>,
    /// Camera names with detection explicitly disabled from the UI.
    #[serde(default)]
    pub detect_disabled: Vec<String>,
}

impl CameraState {
    pub fn load(db_path: Option<&std::path::Path>) -> Self {
        let Some(path) = db_path else {
            return Self::default();
        };
        let Ok(db) = RecordDb::open(path) else {
            return Self::default();
        };
        db.get_setting("camera_state")
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }
}

/// M24.1: one blocking SQLite read for all camera settings and the latest
/// segment per camera, instead of 4+ sync connections on the tokio worker.
async fn cameras_handler(State(state): State<ApiState>) -> Json<Vec<CameraInfo>> {
    let cfg = state.config_snapshot();
    let db_path = state.db_path.clone();
    let fallback_record = state.record_cameras.clone();
    let cam_state = CameraState::load(db_path.as_deref());

    type CameraSqlData = (
        std::collections::BTreeMap<String, String>,
        Vec<String>,
        std::collections::BTreeMap<String, f64>,
    );
    let (name_overrides, record_allowed, last_segments): CameraSqlData =
        tokio::task::spawn_blocking(move || {
            let Some(path) = db_path else {
                return Default::default();
            };
            let Ok(db) = RecordDb::open(&path) else {
                return Default::default();
            };
            let names = db
                .get_setting("camera_names")
                .ok()
                .flatten()
                .and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_default();
            let allowed = db
                .get_setting("record_cameras")
                .ok()
                .flatten()
                .and_then(|json| serde_json::from_str::<Vec<String>>(&json).ok())
                .unwrap_or(fallback_record);
            let segments = db.last_segment_times().unwrap_or_default();
            (names, allowed, segments)
        })
        .await
        .unwrap_or_default();

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let cameras = cfg
        .cameras
        .values()
        .filter(|camera| !cam_state.deleted.contains(&camera.name))
        .map(|camera| {
            let last_frame = state.stats.last_frame_time(&camera.name);
            CameraInfo {
                name: camera.name.clone(),
                friendly_name: name_overrides
                    .get(&camera.name)
                    .cloned()
                    .unwrap_or_else(|| camera.friendly_name.clone()),
                enabled: camera.enabled && !cam_state.disabled.contains(&camera.name),
                detect_enabled: if cam_state.detect_enabled.contains(&camera.name) {
                    true
                } else if cam_state.detect_disabled.contains(&camera.name) {
                    false
                } else {
                    camera.detect.enabled
                },
                width: camera.detect.width,
                height: camera.detect.height,
                fps: camera.detect.fps,
                zones: camera.zones.keys().cloned().collect(),
                record_enabled: camera.record_enabled(&cfg.record)
                    && (record_allowed.is_empty()
                        || record_allowed.iter().any(|name| name == &camera.name))
                    && !cam_state.record_disabled.contains(&camera.name),
                motion_threshold: camera.motion.threshold,
                motion_frame_height: camera.motion.frame_height,
                motion_mask_count: camera.motion.mask.len(),
                last_frame_age_seconds: last_frame.map(|t| (now - t).max(0.0)),
                stale: last_frame.map(|t| now - t > 30.0).unwrap_or(false),
                last_segment_age_seconds: last_segments
                    .get(&camera.name)
                    .map(|t| (now - t).max(0.0)),
                // Serve live through our own proxy so go2rtc's relative playlist
                // URLs resolve correctly in hls.js (avoids cross-origin path bugs).
                live_url: state
                    .live_url
                    .as_ref()
                    .map(|_| format!("/api/live/{}/master.m3u8", camera.name)),
            }
        })
        .collect();

    Json(cameras)
}

/// Motion tuning values exposed to the UI: effective config plus whether the
/// values come from a stored override (vs. the YAML config).
#[derive(Debug, Serialize)]
struct MotionConfigResponse {
    enabled: bool,
    threshold: u8,
    contour_area: u32,
    frame_height: u32,
    frame_alpha: f32,
    improve_contrast: bool,
    lightning_threshold: f32,
    /// Inference rate override (M20.7); 0 = every frame.
    detect_fps: u32,
    mask: Vec<strazh_core::MaskEntry>,
    overridden: bool,
}

fn motion_config_response(
    base: &strazh_core::MotionConfig,
    override_json: Option<&str>,
) -> MotionConfigResponse {
    let mut cfg = base.clone();
    if let Some(json) = override_json {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(json) {
            if let Some(v) = value.get("threshold").and_then(|v| v.as_u64()) {
                cfg.threshold = v as u8;
            }
            if let Some(v) = value.get("contour_area").and_then(|v| v.as_u64()) {
                cfg.contour_area = v as u32;
            }
            if let Some(v) = value.get("frame_height").and_then(|v| v.as_u64()) {
                cfg.frame_height = v as u32;
            }
            if let Some(v) = value.get("frame_alpha").and_then(|v| v.as_f64()) {
                cfg.frame_alpha = v as f32;
            }
            if let Some(v) = value.get("improve_contrast").and_then(|v| v.as_bool()) {
                cfg.improve_contrast = v;
            }
            if let Some(v) = value.get("lightning_threshold").and_then(|v| v.as_f64()) {
                cfg.lightning_threshold = v as f32;
            }
            let _ = value;
            if let Some(mask) = value.get("mask") {
                if let Ok(entries) =
                    serde_json::from_value::<Vec<strazh_core::MaskEntry>>(mask.clone())
                {
                    cfg.mask = entries;
                }
            }
        }
    }
    MotionConfigResponse {
        enabled: cfg.enabled,
        threshold: cfg.threshold,
        contour_area: cfg.contour_area,
        frame_height: cfg.frame_height,
        frame_alpha: cfg.frame_alpha,
        improve_contrast: cfg.improve_contrast,
        lightning_threshold: cfg.lightning_threshold,
        detect_fps: override_json
            .and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok())
            .and_then(|v| v.get("detect_fps").and_then(|x| x.as_u64()))
            .unwrap_or(0) as u32,
        mask: cfg.mask,
        overridden: override_json.is_some(),
    }
}

fn camera_motion_base(
    state: &ApiState,
    camera: &str,
) -> Result<strazh_core::MotionConfig, ApiError> {
    state
        .config_snapshot()
        .cameras
        .get(camera)
        .map(|camera| camera.motion.clone())
        .ok_or_else(|| ApiError::not_found("camera not found"))
}

/// Request a single camera loop restart without restarting the process (M23.2).
async fn camera_restart_handler(
    State(state): State<ApiState>,
    AxumPath(camera): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_admin(&state, &headers)?;
    ensure_camera(&state, &camera)?;
    let db_path = events_db(&state)?;
    let name = camera.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        let mut requests: Vec<String> = db
            .get_setting("camera_restart_requests")?
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        if !requests.contains(&name) {
            requests.push(name);
            db.set_setting(
                "camera_restart_requests",
                &serde_json::to_string(&requests).map_err(|e| ApiError::internal(e.to_string()))?,
            )?;
        }
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    auth_log(
        state.db_path.as_deref(),
        "system",
        "camera_restart_requested",
        &camera,
    );
    Ok(Json(serde_json::json!({"success": true, "camera": camera})))
}

async fn camera_motion_handler(
    State(state): State<ApiState>,
    AxumPath(camera): AxumPath<String>,
) -> Result<Json<MotionConfigResponse>, ApiError> {
    let base = camera_motion_base(&state, &camera)?;
    let override_json = state.db_path.as_ref().and_then(|path| {
        RecordDb::open(path)
            .ok()
            .and_then(|db| db.get_motion_config(&camera).ok().flatten())
    });
    Ok(Json(motion_config_response(
        &base,
        override_json.as_deref(),
    )))
}

#[derive(Debug, Deserialize)]
struct MotionConfigPatch {
    threshold: Option<u8>,
    contour_area: Option<u32>,
    frame_height: Option<u32>,
    frame_alpha: Option<f32>,
    improve_contrast: Option<bool>,
    lightning_threshold: Option<f32>,
    mask: Option<Vec<strazh_core::MaskEntry>>,
}

async fn camera_motion_update_handler(
    State(state): State<ApiState>,
    AxumPath(camera): AxumPath<String>,
    Json(patch): Json<MotionConfigPatch>,
) -> Result<Json<MotionConfigResponse>, ApiError> {
    let base = camera_motion_base(&state, &camera)?;
    let db_path = events_db(&state)?;
    let override_json = tokio::task::spawn_blocking(move || -> Result<String, ApiError> {
        let db = RecordDb::open(&db_path)?;
        let mut value = db
            .get_motion_config(&camera)?
            .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
            .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
        let object = value
            .as_object_mut()
            .ok_or_else(|| ApiError::internal("invalid motion config override"))?;
        macro_rules! insert_if_some {
            ($field:ident) => {
                if let Some(v) = patch.$field {
                    object.insert(stringify!($field).into(), serde_json::json!(v));
                }
            };
        }
        insert_if_some!(threshold);
        insert_if_some!(contour_area);
        insert_if_some!(frame_height);
        insert_if_some!(frame_alpha);
        insert_if_some!(improve_contrast);
        insert_if_some!(lightning_threshold);
        if let Some(mask) = patch.mask {
            object.insert("mask".into(), serde_json::json!(mask));
        }
        let json =
            serde_json::to_string(&value).map_err(|error| ApiError::internal(error.to_string()))?;
        db.set_motion_config(&camera, &json)?;
        Ok(json)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(motion_config_response(&base, Some(&override_json))))
}

async fn camera_motion_reset_handler(
    State(state): State<ApiState>,
    AxumPath(camera): AxumPath<String>,
) -> Result<Json<MotionConfigResponse>, ApiError> {
    let base = camera_motion_base(&state, &camera)?;
    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        db.clear_motion_config(&camera)?;
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;
    Ok(Json(motion_config_response(&base, None)))
}

async fn latest_frame_handler(
    State(state): State<ApiState>,
    AxumPath(camera): AxumPath<String>,
) -> Result<Response, ApiError> {
    ensure_camera(&state, &camera)?;

    let root = state
        .preview_dir
        .clone()
        .ok_or_else(|| ApiError::unavailable("preview frames are not configured"))?;
    let camera_for_task = camera.clone();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0);

    let frame = tokio::task::spawn_blocking(move || latest_frame(&root, &camera_for_task, now))
        .await
        .map_err(|error| ApiError::internal(error.to_string()))?;

    let Some(frame) = frame else {
        return Err(ApiError::not_found("no preview frame yet"));
    };

    let bytes = tokio::fs::read(&frame.path)
        .await
        .map_err(|_| ApiError::not_found("preview frame not found"))?;

    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

/// On-demand single frame from a camera's source (works even when the camera
/// is disabled and no capture loop is running). Cached briefly to avoid
/// hammering the upstream HLS stream.
async fn camera_frame_handler(
    State(state): State<ApiState>,
    AxumPath(camera): AxumPath<String>,
) -> Result<Response, ApiError> {
    let config = state
        .config_snapshot()
        .cameras
        .get(&camera)
        .ok_or_else(|| ApiError::not_found("camera not found"))?
        .clone();
    let path = config
        .input_path()
        .ok_or_else(|| ApiError::unavailable("camera has no input path"))?
        .to_string();
    let input_args = config.input_args();
    let ffmpeg = state.ffmpeg.clone();

    // M24.3: short-lived JPEG cache for all cameras (coalesces 43-camera polling).
    {
        let cache = state.frame_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, bytes)) = cache.get(&camera) {
            if at.elapsed() < std::time::Duration::from_secs(3) {
                return Ok((
                    [
                        (header::CONTENT_TYPE, "image/jpeg"),
                        (header::CACHE_CONTROL, "no-store"),
                    ],
                    bytes.clone(),
                )
                    .into_response());
            }
        }
    }
    let _permit = state
        .ffmpeg_semaphore
        .acquire()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;

    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiError> {
        let mut cmd = std::process::Command::new(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        for arg in input_args {
            cmd.arg(arg);
        }
        cmd.args(["-i", &path, "-frames:v", "1"])
            .args(["-f", "image2", "-c:v", "mjpeg", "-q:v", "3", "pipe:1"]);
        let output = strazh_record::ffmpeg_timeout::output_with_timeout(
            &mut cmd,
            std::time::Duration::from_secs(20),
        )
        .map_err(|error| ApiError::internal(format!("frame capture failed: {error}")))?;
        if !output.status.success() || output.stdout.is_empty() {
            return Err(ApiError::internal(format!(
                "frame capture failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output.stdout)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    let mut cache = state.frame_cache.lock().unwrap_or_else(|e| e.into_inner());
    cache.insert(camera, (std::time::Instant::now(), bytes.clone()));
    if cache.len() > 64 {
        cache.clear();
    }
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

async fn index_handler(State(state): State<ApiState>) -> Response {
    let cameras = state.config_snapshot().cameras.len();
    let html = format!(
        r#"<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Strazh</title>
<style>
body{{font-family:system-ui,sans-serif;max-width:42rem;margin:4rem auto;padding:0 1rem;color:#222}}
code{{background:#f4f4f4;padding:.1rem .3rem;border-radius:3px}}
li{{margin:.35rem 0}}
</style></head>
<body>
<h1>Strazh</h1>
<p>NVR core is running. Version <code>{version}</code>, cameras <code>{cameras}</code>.</p>
<ul>
<li><a href="/api/version">/api/version</a></li>
<li><a href="/api/stats">/api/stats</a></li>
<li><a href="/api/config">/api/config</a></li>
<li><a href="/api/events">/api/events</a></li>
<li><a href="/api/sub_labels">/api/sub_labels</a></li>
<li><a href="/api/faces">/api/faces</a></li>
</ul>
</body></html>"#,
        version = VERSION,
        cameras = cameras
    );

    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response()
}

#[derive(Serialize)]
struct VersionResponse {
    service: &'static str,
    version: &'static str,
}

/// OpenAPI 3.0 specification for the documented public API (M23.9).
fn openapi_spec() -> serde_json::Value {
    use serde_json::json;
    let routes: &[(&str, &str, &str)] = &[
        ("/api/version", "get", "Service version"),
        ("/api/v2/status", "get", "Service version (v2 alias)"),
        ("/api/openapi.json", "get", "OpenAPI specification"),
        ("/api/cameras", "get", "List cameras (effective state)"),
        (
            "/api/cameras",
            "post",
            "Add camera to canonical SQLite config",
        ),
        (
            "/api/stats",
            "get",
            "Per-camera counters and system resources",
        ),
        ("/api/events", "get", "List events with filters"),
        ("/api/events/purge", "post", "Delete events in a date range"),
        (
            "/api/recordings/count",
            "get",
            "Count recording segments in a range",
        ),
        (
            "/api/recordings/purge",
            "post",
            "Delete recording segments in a range",
        ),
        (
            "/api/settings/record-cameras",
            "get",
            "Recording allow-list",
        ),
        ("/api/settings/retention", "get", "Retention settings"),
        ("/api/settings/camera-order", "get", "Camera display order"),
        ("/api/settings/camera-names", "get", "Camera display names"),
        ("/api/settings/camera-groups", "get", "Camera groups"),
        (
            "/api/settings/camera-state",
            "get",
            "Camera disabled/deleted/record/detect state",
        ),
        (
            "/api/settings/export",
            "get",
            "Export all user settings as JSON",
        ),
        (
            "/api/settings/import",
            "post",
            "Import user settings from JSON",
        ),
        ("/api/config/canonical", "get", "Canonical config in SQLite"),
        (
            "/api/auth/login",
            "post",
            "Login (cookie session + CSRF token)",
        ),
        ("/api/auth/logout", "post", "Logout"),
        ("/api/auth/session", "get", "Current session info"),
        ("/api/auth/users", "get", "List users (admin)"),
        ("/api/auth/log", "get", "Auth event log (admin)"),
        ("/api/system/restart", "post", "Restart Strazh (admin)"),
    ];
    let mut paths = serde_json::Map::new();
    for (path, method, summary) in routes {
        let entry = paths
            .entry((*path).to_string())
            .or_insert_with(|| serde_json::Map::new().into());
        if let Some(obj) = entry.as_object_mut() {
            obj.insert(
                (*method).to_string(),
                json!({"summary": summary, "responses": {"200": {"description": "OK"}}}),
            );
        }
    }
    json!({
        "openapi": "3.0.3",
        "info": {
            "title": "Strazh NVR API",
            "version": "2.0.0",
            "description": "Frigate-inspired NVR API. Cookie sessions require X-CSRF-Token for mutations; API clients may use Bearer token or Basic auth."
        },
        "paths": paths,
    })
}

/// Prometheus exposition format from live stats (M23.10).
async fn prometheus_handler(State(state): State<ApiState>) -> Response {
    let (sys, _, _) = system::collect(None, state.db_path.as_deref(), None);
    let snapshot = state.stats.snapshot_json(sys);
    let mut out = String::new();
    out.push_str("# HELP strazh_up Service is running.\n# TYPE strazh_up gauge\nstrazh_up 1\n");
    out.push_str(&format!(
        "# HELP strazh_uptime_seconds Uptime.\n# TYPE strazh_uptime_seconds gauge\nstrazh_uptime_seconds {:.1}\n",
        snapshot.uptime_seconds
    ));
    out.push_str(&format!(
        "# HELP strazh_sqlite_busy_total SQLITE_BUSY / SQLITE_LOCKED errors.\n# TYPE strazh_sqlite_busy_total counter\nstrazh_sqlite_busy_total {}\n",
        strazh_record::db::busy_errors()
    ));
    if let Some(cpu) = snapshot.system.cpu_percent {
        out.push_str(&format!(
            "# HELP strazh_host_cpu_percent Host CPU usage.\n# TYPE strazh_host_cpu_percent gauge\nstrazh_host_cpu_percent {cpu:.2}\n"
        ));
    }
    if let Some(ram) = snapshot.system.ram_used_percent {
        out.push_str(&format!(
            "# HELP strazh_host_ram_percent Host RAM usage.\n# TYPE strazh_host_ram_percent gauge\nstrazh_host_ram_percent {ram:.2}\n"
        ));
    }
    if let Some(hours) = snapshot.system.disk_hours_left {
        out.push_str(&format!(
            "# HELP strazh_disk_hours_left Predicted hours until recordings disk is full.\n# TYPE strazh_disk_hours_left gauge\nstrazh_disk_hours_left {hours:.2}\n"
        ));
    }
    if let Some(disk) = snapshot.system.disk_used_percent {
        out.push_str(&format!(
            "# HELP strazh_host_disk_percent Recordings disk usage.\n# TYPE strazh_host_disk_percent gauge\nstrazh_host_disk_percent {disk:.2}\n"
        ));
    }
    for (name, c) in &snapshot.cameras {
        let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
        let labels = format!("camera=\"{escaped}\"");
        for (metric, help, value) in [
            ("frames_total", "Captured frames", c.frames as f64),
            ("capture_fps", "Capture FPS", c.capture_fps),
            ("detections_total", "Detections", c.detections as f64),
            ("tracks_total", "Tracks", c.tracks as f64),
            ("events_total", "Events", c.events as f64),
            ("snapshots_total", "Snapshots", c.snapshots as f64),
            ("read_wait_ms", "Average read wait", c.read_wait_ms),
            ("decode_ms", "Max decode time", c.decode_ms),
            ("queue_frames", "Frames in pool queue", c.queue as f64),
            ("skipped_frames_total", "Skipped frames", c.skipped as f64),
            ("drops_total", "Dropped frames", c.drops as f64),
        ] {
            out.push_str(&format!(
                "# HELP strazh_camera_{metric} {help}\n# TYPE strazh_camera_{metric} gauge\nstrazh_camera_{metric}{{{labels}}} {value:.3}\n"
            ));
        }
    }
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        out,
    )
        .into_response()
}

async fn openapi_handler() -> Json<serde_json::Value> {
    Json(openapi_spec())
}

/// M26.10: 24-hour per-camera health history (events per hour + live stats).
async fn health_history_handler(
    State(state): State<ApiState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let db_path = events_db(&state)?;
    let (sys, _, _) = system::collect(None, state.db_path.as_deref(), None);
    let snapshot = state.stats.snapshot_json(sys);
    let history = tokio::task::spawn_blocking(move || -> Result<serde_json::Value, ApiError> {
        let db = RecordDb::open(&db_path)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let rows = db.events(&EventsQuery {
            after: Some(now - 86400.0),
            limit: Some(1000),
            ..Default::default()
        })?;
        let mut buckets: BTreeMap<String, BTreeMap<u32, u32>> = BTreeMap::new();
        for row in &rows {
            let hour = ((now - row.start_time) / 3600.0).floor().clamp(0.0, 23.0) as u32;
            *buckets
                .entry(row.camera.clone())
                .or_default()
                .entry(23 - hour)
                .or_default() += 1;
        }
        serde_json::to_value(buckets).map_err(|e| ApiError::internal(e.to_string()))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(serde_json::json!({
        "hours": 24,
        "events_by_camera": history,
        "stats": snapshot,
    })))
}

/// M26.8: build a daily/weekly Telegram digest from recorded events.
#[derive(Debug, Deserialize)]
struct DigestParams {
    /// Lookback window in hours (1..=168).
    #[serde(default = "default_digest_hours")]
    hours: u64,
}

fn default_digest_hours() -> u64 {
    24
}

fn build_digest_text(db_path: &std::path::Path, hours: u64) -> Result<String, ApiError> {
    let db = RecordDb::open(db_path)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let rows = db.events(&EventsQuery {
        after: Some(now - hours as f64 * 3600.0),
        before: Some(now),
        limit: Some(1000),
        ..Default::default()
    })?;
    let mut persons: BTreeMap<String, usize> = BTreeMap::new();
    let mut cameras: BTreeMap<String, usize> = BTreeMap::new();
    for row in &rows {
        *cameras.entry(row.camera.clone()).or_default() += 1;
        if row.label == "person" {
            let name = row
                .sub_label
                .as_deref()
                .filter(|v| !v.is_empty() && *v != "unknown")
                .unwrap_or("unknown");
            *persons.entry(name.to_string()).or_default() += 1;
        }
    }
    let mut text = format!("📊 Сводка Strazh за {} ч: {} событий\n", hours, rows.len());
    text.push_str("\nКамеры:\n");
    if cameras.is_empty() {
        text.push_str("  нет событий\n");
    } else {
        for (camera, count) in cameras.iter().take(20) {
            text.push_str(&format!("  {camera}: {count}\n"));
        }
    }
    text.push_str("\nПерсоны:\n");
    if persons.is_empty() {
        text.push_str("  нет распознаваний\n");
    } else {
        for (person, count) in persons.iter().take(20) {
            text.push_str(&format!("  {person}: {count}\n"));
        }
    }
    Ok(text)
}

async fn telegram_digest_handler(
    State(state): State<ApiState>,
    Query(params): Query<DigestParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !(1..=168).contains(&params.hours) {
        return Err(ApiError::bad_request("hours must be in 1..=168"));
    }
    let db_path = events_db(&state)?;
    let text = tokio::task::spawn_blocking(move || build_digest_text(&db_path, params.hours))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(
        serde_json::json!({"success": true, "hours": params.hours, "text": text}),
    ))
}

async fn telegram_digest_send_handler(
    State(state): State<ApiState>,
    Query(params): Query<DigestParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !(1..=168).contains(&params.hours) {
        return Err(ApiError::bad_request("hours must be in 1..=168"));
    }
    let cfg = state.config_snapshot();
    let token = std::env::var("STRAZH_TELEGRAM_TOKEN")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            (!cfg.telegram.bot_token.is_empty() && !cfg.telegram.bot_token.starts_with("!env"))
                .then(|| cfg.telegram.bot_token.clone())
        })
        .ok_or_else(|| ApiError::bad_request("STRAZH_TELEGRAM_TOKEN is not configured"))?;
    let chat_id = cfg.telegram.chat_id.clone();
    if chat_id.is_empty() {
        return Err(ApiError::bad_request("telegram.chat_id is not configured"));
    }
    let db_path = events_db(&state)?;
    let text = tokio::task::spawn_blocking(move || build_digest_text(&db_path, params.hours))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    let url = format!("https://api.telegram.org/bot{token}/sendMessage");
    let payload = serde_json::json!({
        "chat_id": chat_id,
        "text": text,
        "disable_web_page_preview": true,
    })
    .to_string();
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        ureq::post(&url)
            .timeout(std::time::Duration::from_secs(10))
            .set("Content-Type", "application/json")
            .send_string(&payload)
            .map_err(|e| ApiError::internal(format!("telegram send failed: {e}")))?;
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(
        serde_json::json!({"success": true, "hours": params.hours, "sent": true}),
    ))
}

/// M25.19: asset version for SW/UI cache-busting, derived from CARGO_PKG_VERSION.
async fn asset_version_handler() -> Json<serde_json::Value> {
    Json(
        serde_json::json!({"version": VERSION, "cache": format!("strazh-shell-v{}", VERSION.replace('.', "-"))}),
    )
}

async fn version_handler() -> Json<VersionResponse> {
    Json(VersionResponse {
        service: "strazh",
        version: VERSION,
    })
}

#[derive(Deserialize)]
struct LoginBody {
    user: String,
    password: String,
}

fn auth_enabled(state: &ApiState) -> bool {
    state.config_snapshot().auth.configured()
}

/// M26.5: single role resolver for cookie, Bearer and Basic credentials.
fn request_identity(state: &ApiState, headers: &HeaderMap) -> Option<(String, String)> {
    if let Some(token) = cookie_token(headers, SESSION_COOKIE) {
        if let Some(identity) = state.sessions.identity(&token) {
            return Some(identity);
        }
    }
    let header = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let auth = &state.config_snapshot().auth;
    if !auth.token.is_empty()
        && ct_eq(
            header.as_bytes(),
            format!("Bearer {}", auth.token).as_bytes(),
        )
    {
        return Some((auth.user.clone(), "admin".to_string()));
    }
    if let Some(encoded) = header.strip_prefix("Basic ") {
        if let Ok(decoded) =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded)
        {
            if let Ok(pair) = std::str::from_utf8(&decoded) {
                if let Some((user, password)) = pair.split_once(':') {
                    return verify_user(state, user, password).map(|role| (user.to_string(), role));
                }
            }
        }
    }
    None
}

fn has_session_or_basic(state: &ApiState, headers: &HeaderMap) -> bool {
    request_identity(state, headers).is_some()
}

async fn auth_session_handler(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    if !auth_enabled(&state) {
        return Json(serde_json::json!({"auth_required": false, "authenticated": true}))
            .into_response();
    }
    let authenticated = has_session_or_basic(&state, &headers);
    let role = request_identity(&state, &headers)
        .map(|(_, role)| role)
        .unwrap_or_default();
    let csrf_token = cookie_token(&headers, SESSION_COOKIE).and_then(|t| state.sessions.csrf(&t));
    let mut response = Json(
        serde_json::json!({"auth_required": true, "authenticated": authenticated, "role": role, "csrf_token": csrf_token}),
    )
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Auth log entry with timestamp, username, event and detail.
fn auth_log(db_path: Option<&std::path::Path>, username: &str, event: &str, detail: &str) {
    let Some(path) = db_path else { return };
    let path = path.to_path_buf();
    let username = username.to_string();
    let event = event.to_string();
    let detail = detail.to_string();
    let _ = std::thread::spawn(move || {
        if let Ok(db) = RecordDb::open(&path) {
            let _ = db.log_auth(&username, &event, &detail);
        }
    })
    .join();
}

/// Verify credentials against the `users` table (PBKDF2) or fall back to the
/// single admin account in `auth:` config (M18.1). Returns the user's role.
fn verify_user(state: &ApiState, user: &str, password: &str) -> Option<String> {
    let cfg = state.config_snapshot();
    if let Some(db_path) = state.db_path.as_deref() {
        if let Ok(db) = RecordDb::open(db_path) {
            if let Ok(Some((role, salt, hash))) = db.user_auth(user) {
                return session::verify_password(password, &salt, &hash).then_some(role);
            }
        }
    }
    if ct_eq(user.as_bytes(), cfg.auth.user.as_bytes())
        && ct_eq(password.as_bytes(), cfg.auth.password.as_bytes())
    {
        return Some("admin".to_string());
    }
    // M26.1: equalize PBKDF2 work for unknown usernames to prevent timing
    // enumeration of valid accounts.
    session::dummy_verify(password);
    None
}

/// M25.5: resolve the client IP for login rate limiting. XFF/X-Real-IP are
/// trusted only when the direct peer is in STRAZH_TRUSTED_PROXIES (IP or CIDR).
fn client_login_ip(headers: &HeaderMap, peer: Option<std::net::SocketAddr>) -> String {
    let trusted = std::env::var("STRAZH_TRUSTED_PROXIES")
        .ok()
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let peer_ip = peer.map(|p| p.ip());
    let proxy_ok = peer_ip.is_some_and(|ip| {
        trusted.iter().any(|entry| {
            if entry == "*" {
                return std::env::var("STRAZH_TRUST_ALL_PROXIES").ok().as_deref() == Some("1");
            }
            if let Ok(cidr) = entry.parse::<ipnet::IpNet>() {
                return cidr.contains(&ip);
            }
            entry.parse::<std::net::IpAddr>().ok() == Some(ip)
        })
    });
    if proxy_ok {
        if let Some(real) = headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
        {
            if !real.is_empty() {
                return real.to_string();
            }
        }
        if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(first) = xff.split(',').next().map(str::trim) {
                if !first.is_empty() {
                    return first.to_string();
                }
            }
        }
    }
    peer_ip
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

async fn auth_login_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    Json(body): Json<LoginBody>,
) -> Response {
    if !auth_enabled(&state) {
        return Json(serde_json::json!({"success": true})).into_response();
    }
    let ip = client_login_ip(&headers, Some(peer));
    let key = format!("{ip}:{}", body.user);
    if state
        .sessions
        .rate_limited(&key, 10, std::time::Duration::from_secs(300))
    {
        auth_log(state.db_path.as_deref(), &body.user, "rate_limited", &ip);
        return (StatusCode::TOO_MANY_REQUESTS, "Too many login attempts").into_response();
    }
    let Some(role) = verify_user(&state, &body.user, &body.password) else {
        state
            .sessions
            .record_failure(&key, std::time::Duration::from_secs(300));
        auth_log(state.db_path.as_deref(), &body.user, "login_failed", &ip);
        let mut response = (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({"success": false, "message": "Неверный логин или пароль"})),
        )
            .into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    };
    state.sessions.clear_failures(&key);
    auth_log(state.db_path.as_deref(), &body.user, "login_ok", &ip);
    let (token, csrf) = state.sessions.create(&body.user, &role);
    let mut response = Json(serde_json::json!({"success": true, "role": role, "csrf_token": csrf}))
        .into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, session_cookie_header(&token, 12 * 3600));
    response
        .headers_mut()
        .append(header::SET_COOKIE, csrf_cookie_header(&csrf, 12 * 3600));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn auth_logout_handler(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    if let Some(token) = cookie_token(&headers, SESSION_COOKIE) {
        if let Some((user, _)) = state.sessions.identity(&token) {
            auth_log(state.db_path.as_deref(), &user, "logout", "");
        }
        state.sessions.revoke(&token);
    }
    let mut response = Json(serde_json::json!({"success": true})).into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, session_cookie_header("", 0));
    response
        .headers_mut()
        .append(header::SET_COOKIE, csrf_cookie_header("", 0));
    response
}

fn require_admin(state: &ApiState, headers: &HeaderMap) -> Result<(String, String), ApiError> {
    let (user, role) = request_identity(state, headers).ok_or_else(ApiError::unauthorized)?;
    if role != "admin" {
        return Err(ApiError::forbidden("admin role required"));
    }
    Ok((user, role))
}

#[derive(Deserialize)]
struct UserBody {
    username: String,
    password: String,
    #[serde(default = "default_viewer_role")]
    role: String,
}

fn default_viewer_role() -> String {
    "viewer".to_string()
}

async fn auth_users_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_admin(&state, &headers)?;
    let db_path = events_db(&state)?;
    let users = tokio::task::spawn_blocking(move || -> Result<Vec<serde_json::Value>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.list_users()?.into_iter().map(|(username, role, created_at, updated_at)| {
            serde_json::json!({"username": username, "role": role, "created_at": created_at, "updated_at": updated_at})
        }).collect())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(serde_json::json!({"users": users})))
}

async fn auth_user_create_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(body): Json<UserBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (actor, _) = require_admin(&state, &headers)?;
    if body.username.is_empty() || body.username.len() > 64 || body.password.len() < 6 {
        return Err(ApiError::bad_request(
            "username 1..64 chars, password >= 6 chars",
        ));
    }
    if body.role != "admin" && body.role != "viewer" {
        return Err(ApiError::bad_request("role must be admin or viewer"));
    }
    let db_path = events_db(&state)?;
    let salt = session::random_salt_hex();
    let hash = session::hash_password(&body.password, &salt);
    let username = body.username.clone();
    let role = body.role.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let mut db = RecordDb::open(&db_path)?;
        Ok(db.create_user(&username, &role, &salt, &hash)?)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    auth_log(
        state.db_path.as_deref(),
        &actor,
        "user_created",
        &body.username,
    );
    Ok(Json(serde_json::json!({"success": true})))
}

async fn auth_user_delete_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(username): AxumPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (actor, _) = require_admin(&state, &headers)?;
    if username == state.config_snapshot().auth.user {
        return Err(ApiError::bad_request("cannot delete the bootstrap admin"));
    }
    let db_path = events_db(&state)?;
    let target = username.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.delete_user(&target)?)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    state.sessions.revoke_user(&username);
    auth_log(state.db_path.as_deref(), &actor, "user_deleted", &username);
    Ok(Json(serde_json::json!({"success": true})))
}

#[derive(Deserialize)]
struct PasswordBody {
    old_password: String,
    new_password: String,
}

async fn auth_password_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(body): Json<PasswordBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (user, _) = request_identity(&state, &headers).ok_or_else(ApiError::unauthorized)?;
    if body.new_password.len() < 6 {
        return Err(ApiError::bad_request("new password must be >= 6 chars"));
    }
    let db_path = events_db(&state)?;
    let user_for_db = user.clone();
    let old = body.old_password.clone();
    let new = body.new_password.clone();
    let cfg = state.config_snapshot().auth.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let mut db = RecordDb::open(&db_path)?;
        let role = match db.user_auth(&user_for_db)? {
            Some((role, salt, hash)) => {
                if !session::verify_password(&old, &salt, &hash) {
                    return Err(ApiError::bad_request("old password is incorrect"));
                }
                role
            }
            None => {
                if !ct_eq(user_for_db.as_bytes(), cfg.user.as_bytes())
                    || !ct_eq(old.as_bytes(), cfg.password.as_bytes())
                {
                    return Err(ApiError::bad_request("old password is incorrect"));
                }
                "admin".to_string()
            }
        };
        let salt = session::random_salt_hex();
        let hash = session::hash_password(&new, &salt);
        Ok(db.update_password(&user_for_db, &role, &salt, &hash)?)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    auth_log(state.db_path.as_deref(), &user, "password_changed", "");
    Ok(Json(serde_json::json!({"success": true})))
}

async fn auth_log_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_admin(&state, &headers)?;
    let db_path = events_db(&state)?;
    let entries =
        tokio::task::spawn_blocking(move || -> Result<Vec<serde_json::Value>, ApiError> {
            let db = RecordDb::open(&db_path)?;
            Ok(db.auth_log_entries(100)?.into_iter().map(|(ts, username, event, detail)| {
            serde_json::json!({"ts": ts, "username": username, "event": event, "detail": detail})
        }).collect())
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(serde_json::json!({"entries": entries})))
}

async fn restart_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    // M18.3: restart is an admin-only, audited operation.
    let (user, _) = require_admin(&state, &headers)?;
    auth_log(state.db_path.as_deref(), &user, "restart_requested", "");
    let result = tokio::task::spawn_blocking(restart::restart_self)
        .await
        .map_err(|error| ApiError::internal(error.to_string()))?;
    match result {
        Ok(()) => Ok(Json(
            serde_json::json!({"success": true, "message": "restarting"}),
        )),
        Err(error) => {
            auth_log(state.db_path.as_deref(), &user, "restart_failed", &error);
            Err(ApiError::unavailable(error))
        }
    }
}

/// P0.1: placeholder used in `/api/config` output instead of secret values.
const REDACTED: &str = "********";
/// Credential-like keys whose values are redacted on GET and restored on PUT.
const SECRET_KEYS: &[&str] = &[
    "password",
    "token",
    "bot_token",
    "secret",
    "api_key",
    "webhook_url",
];

fn is_secret_key(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SECRET_KEYS.iter().any(|secret| lower == *secret)
        || ["pass", "token", "secret", "api_key"]
            .iter()
            .any(|k| lower.contains(k))
        || lower == "auth_token"
        || lower == "url"
        || lower == "path"
}

/// M25.13: scrub inline credentials from URLs (`scheme://user:pass@host`)
/// and query-string tokens (`?token=`/`?key=`).
fn redact_inline_url(value: &str) -> String {
    let mut out = value.to_string();
    if let Some(scheme_end) = out.find("://") {
        let after = scheme_end + 3;
        if let Some(at) = out[after..].find('@') {
            let at_abs = after + at;
            let host_start = out[at_abs + 1..]
                .find('/')
                .map(|i| at_abs + 1 + i)
                .unwrap_or(out.len());
            out.replace_range(after..at_abs, "REDACTED");
            let _ = host_start;
        }
    }
    if let Some(q) = out.find('?') {
        let (base, query) = out.split_at(q);
        let scrubbed = query
            .split('&')
            .map(|pair| {
                let key = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
                if [
                    "token", "key", "secret", "pass", "password", "auth", "apikey",
                ]
                .iter()
                .any(|k| key.contains(k))
                {
                    format!("{}={}", pair.split('=').next().unwrap_or(""), REDACTED)
                } else {
                    pair.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("&");
        out = format!("{base}{scrubbed}");
    }
    out
}

/// P0.1: restore secret values from the on-disk config when the editor saves
/// redacted YAML. Without this, a Save would replace credentials with the
/// literal `********` and silently break auth/MQTT/Telegram.
fn merge_redacted_secrets(new_yaml: &str, old_yaml: &str) -> String {
    let mut new_value: serde_yaml::Value = match serde_yaml::from_str(new_yaml) {
        Ok(value) => value,
        Err(_) => return new_yaml.to_string(),
    };
    let old_value: serde_yaml::Value = match serde_yaml::from_str(old_yaml) {
        Ok(value) => value,
        Err(_) => return new_yaml.to_string(),
    };

    fn merge(new: &mut serde_yaml::Value, old: &serde_yaml::Value) {
        if let (serde_yaml::Value::Mapping(new_map), serde_yaml::Value::Mapping(old_map)) =
            (new, old)
        {
            for (key, child) in new_map.iter_mut() {
                if let serde_yaml::Value::String(name) = key {
                    if is_secret_key(name) {
                        let is_placeholder =
                            matches!(child, serde_yaml::Value::String(s) if s == REDACTED);
                        if is_placeholder {
                            if let Some(old_child) = old_map.get(key) {
                                *child = old_child.clone();
                            }
                        }
                        continue;
                    }
                }
                if let Some(old_child) = old_map.get(key) {
                    if let (serde_yaml::Value::String(new_s), serde_yaml::Value::String(old_s)) =
                        (&mut *child, old_child)
                    {
                        if new_s.contains(REDACTED) {
                            *new_s = old_s.clone();
                            continue;
                        }
                    }
                    merge(child, old_child);
                }
            }
        }
    }

    merge(&mut new_value, &old_value);
    serde_yaml::to_string(&new_value).unwrap_or_else(|_| new_yaml.to_string())
}

/// P0.1: redact credential-like keys from the YAML served by `/api/config`.
/// The editor still reads the raw file through its own authenticated path;
/// this endpoint is safe to expose even when API auth is disabled.
fn redact_config_yaml(yaml: &str) -> String {
    fn redact_value(value: &mut serde_yaml::Value) {
        match value {
            serde_yaml::Value::Mapping(map) => {
                for (key, child) in map.iter_mut() {
                    if let serde_yaml::Value::String(name) = key {
                        if is_secret_key(name) {
                            *child = serde_yaml::Value::String(REDACTED.to_string());
                            continue;
                        }
                        if let serde_yaml::Value::String(text) = child {
                            let k = name.to_ascii_lowercase();
                            if k == "url" || k == "path" || k.contains("url") {
                                *text = redact_inline_url(text);
                            }
                            continue;
                        }
                    }
                    redact_value(child);
                }
            }
            serde_yaml::Value::Sequence(items) => {
                for item in items {
                    redact_value(item);
                }
            }
            _ => {}
        }
    }

    let mut value: serde_yaml::Value = match serde_yaml::from_str(yaml) {
        Ok(value) => value,
        Err(_) => return REDACTED.to_string(), // never leak unparsable YAML
    };
    redact_value(&mut value);
    serde_yaml::to_string(&value).unwrap_or_else(|_| REDACTED.to_string())
}

/// Canonical config stored in SQLite (M17.2). Secrets are redacted like /api/config.
async fn canonical_config_handler(State(state): State<ApiState>) -> Result<Response, ApiError> {
    let db_path = events_db(&state)?;
    let stored =
        tokio::task::spawn_blocking(move || -> Result<Option<(i64, String, f64)>, ApiError> {
            Ok(RecordDb::open(&db_path)?.get_config()?)
        })
        .await
        .map_err(|error| ApiError::internal(error.to_string()))??;
    match stored {
        Some((version, json, updated_at)) => {
            let redacted = redact_config_yaml(&json);
            Ok((
                StatusCode::OK,
                [(header::CACHE_CONTROL, "no-store")],
                Json(serde_json::json!({
                    "version": version,
                    "updated_at": updated_at,
                    "config": serde_yaml::from_str::<serde_yaml::Value>(&redacted).unwrap_or(serde_yaml::Value::Null),
                })),
            )
                .into_response())
        }
        None => Ok((
            StatusCode::OK,
            Json(serde_json::json!({"version": 0, "config": null})),
        )
            .into_response()),
    }
}

/// M26.6: export the canonical runtime config from SQLite as redacted YAML.
/// Safe for download/sharing: secrets are never included.
async fn config_export_handler(State(state): State<ApiState>) -> Result<Response, ApiError> {
    let db_path = events_db(&state)?;
    let stored =
        tokio::task::spawn_blocking(move || -> Result<Option<(i64, String, f64)>, ApiError> {
            Ok(RecordDb::open(&db_path)?.get_config()?)
        })
        .await
        .map_err(|error| ApiError::internal(error.to_string()))??;
    let (_, json, _) =
        stored.ok_or_else(|| ApiError::unavailable("canonical config is not initialized"))?;
    let redacted = redact_config_yaml(&json);
    let yaml = serde_yaml::to_string(
        &serde_yaml::from_str::<serde_yaml::Value>(&redacted)
            .map_err(|e| ApiError::internal(e.to_string()))?,
    )
    .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/yaml; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"strazh-config.yaml\"",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        yaml,
    )
        .into_response())
}

/// Replace the canonical config in SQLite and refresh the live cache (M17.2).
async fn canonical_config_update_handler(
    State(state): State<ApiState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let config_value = body
        .get("config")
        .ok_or_else(|| ApiError::bad_request("config is required"))?
        .clone();
    let db_path = events_db(&state)?;
    let write_lock = Arc::clone(&state.config_write_lock);
    let version = tokio::task::spawn_blocking(move || -> Result<i64, ApiError> {
        let _guard = write_lock
            .lock()
            .map_err(|error| ApiError::internal(format!("config lock poisoned: {error}")))?;
        let mut db = RecordDb::open(&db_path)?;
        // Restore secrets when the client sends redacted placeholders.
        let current = db
            .get_config()?
            .map(|(_, json, _)| json)
            .unwrap_or_default();
        let merged = merge_redacted_secrets(
            &serde_json::to_string(&config_value)
                .map_err(|error| ApiError::internal(error.to_string()))?,
            &current,
        );
        let parsed = NvrConfig::from_json_str(&merged)
            .map_err(|error| ApiError::bad_request(format!("invalid config: {error}")))?;
        let canonical = parsed
            .to_canonical_json_string()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        Ok(db.set_config(&canonical)?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;
    state.reload_config_from_db().await?;
    Ok(Json(
        serde_json::json!({"success": true, "version": version}),
    ))
}

async fn config_handler(State(state): State<ApiState>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/yaml; charset=utf-8")],
        redact_config_yaml(state.config_yaml.as_str()),
    )
        .into_response()
}

/// Validate and save edited YAML (M13.6). The running process keeps its
/// in-memory config until restart; a timestamped backup is written first.
async fn config_update_handler(
    State(state): State<ApiState>,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = state
        .config_path
        .clone()
        .ok_or_else(|| ApiError::unavailable("config file path is not configured"))?;
    let yaml = std::str::from_utf8(&body)
        .map_err(|error| ApiError::bad_request(format!("config is not UTF-8: {error}")))?
        .to_string();
    // P0.1: the editor loads a redacted YAML; restore secrets from disk before
    // validating/writing so Save never overwrites credentials with ********.
    let current = std::fs::read_to_string(&path)
        .map_err(|error| ApiError::internal(format!("read config: {error}")))?;
    let yaml = merge_redacted_secrets(&yaml, &current);
    // Validate before writing anything to disk.
    NvrConfig::from_yaml_str(&yaml)
        .map_err(|error| ApiError::bad_request(format!("invalid config: {error}")))?;

    let write_lock = Arc::clone(&state.config_write_lock);
    let result = tokio::task::spawn_blocking(move || -> Result<String, ApiError> {
        // P0.5: serialize writers and use unique names for backup/temp.
        let _guard = write_lock
            .lock()
            .map_err(|error| ApiError::internal(format!("config lock poisoned: {error}")))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let unique = format!("{}-{stamp}", std::process::id());
        let backup = path.with_extension(format!("yaml.bak-{unique}"));
        std::fs::copy(&path, &backup)
            .map_err(|error| ApiError::internal(format!("backup failed: {error}")))?;
        let temp = path.with_extension(format!("yaml.tmp-{unique}"));
        std::fs::write(&temp, &yaml)
            .map_err(|error| ApiError::internal(format!("write failed: {error}")))?;
        // A bind-mounted config file cannot be renamed over (EBUSY). Fall
        // back to an in-place write in that case; the backup is already made.
        if let Err(error) = std::fs::rename(&temp, &path) {
            if error.raw_os_error() == Some(16) {
                std::fs::write(&path, &yaml).map_err(|error| {
                    ApiError::internal(format!("in-place write failed: {error}"))
                })?;
                let _ = std::fs::remove_file(&temp);
            } else {
                return Err(ApiError::internal(format!("rename failed: {error}")));
            }
        }
        Ok(backup.display().to_string())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(serde_json::json!({
        "success": true,
        "message": "config saved; restart Strazh to apply",
        "backup": result,
    })))
}

/// Estimate daily archive bytes from complete (non-today) days of existing
/// recordings, restricted to active cameras (derived from the archive itself).
/// Returns `(bytes_per_day, days_counted, cameras_counted)`.
/// M22.5: webhook settings stored in the canonical SQLite config.
#[derive(Debug, Serialize)]
struct WebhooksSettingsResponse {
    enabled: bool,
    url: String,
    /// Always redacted in GET responses; PUT with "********" keeps the old value.
    secret: String,
    labels: Vec<String>,
    started_only: bool,
    timeout_secs: u64,
    source: String,
}

fn webhooks_from_config(cfg: &NvrConfig) -> WebhooksSettingsResponse {
    WebhooksSettingsResponse {
        enabled: cfg.webhooks.enabled,
        url: cfg.webhooks.url.clone(),
        secret: if cfg.webhooks.secret.is_empty() {
            String::new()
        } else {
            "********".to_string()
        },
        labels: cfg.webhooks.labels.clone(),
        started_only: cfg.webhooks.started_only,
        timeout_secs: cfg.webhooks.timeout_secs,
        source: "database".to_string(),
    }
}

async fn webhooks_settings_handler(
    State(state): State<ApiState>,
) -> Result<Json<WebhooksSettingsResponse>, ApiError> {
    Ok(Json(webhooks_from_config(&state.config_snapshot())))
}

async fn webhooks_settings_update_handler(
    State(state): State<ApiState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<WebhooksSettingsResponse>, ApiError> {
    let enabled = body
        .get("enabled")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| ApiError::bad_request("enabled must be a boolean"))?;
    let url = body
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if enabled && !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(ApiError::bad_request(
            "webhook url must be http:// or https://",
        ));
    }
    let mut secret = body
        .get("secret")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if secret == "********" {
        let db_path = events_db(&state)?;
        secret = tokio::task::spawn_blocking(move || -> Result<String, ApiError> {
            let db = RecordDb::open(&db_path)?;
            let current = db
                .get_config()?
                .and_then(|(_, json, _)| NvrConfig::from_json_str(&json).ok())
                .map(|cfg| cfg.webhooks.secret)
                .unwrap_or_default();
            Ok(current)
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    }
    let labels: Vec<String> = body
        .get("labels")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let started_only = body
        .get("started_only")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let timeout_secs = body
        .get("timeout_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(5)
        .clamp(1, 30);

    let db_path = events_db(&state)?;
    let write_lock = Arc::clone(&state.config_write_lock);
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let _guard = write_lock
            .lock()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let mut db = RecordDb::open(&db_path)?;
        let (_, json, _) = db.get_config()?.ok_or_else(|| {
            ApiError::unavailable("canonical config is not imported; run `strazh config import`")
        })?;
        let mut config =
            NvrConfig::from_json_str(&json).map_err(|e| ApiError::internal(e.to_string()))?;
        config.webhooks = strazh_core::WebhooksConfig {
            enabled,
            url,
            secret,
            labels,
            started_only,
            timeout_secs,
        };
        let canonical = config
            .to_canonical_json_string()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        db.set_config(&canonical)?;
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    state.reload_config_from_db().await?;
    let response = webhooks_from_config(&state.config_snapshot());
    // Hot-apply the sender so webhooks work without a process restart.
    let sender = strazh_events::webhooks::WebhookSender::new(&state.config_snapshot().webhooks)
        .map(Arc::new);
    *state.webhooks.write().unwrap_or_else(|e| e.into_inner()) = sender;
    Ok(Json(response))
}

/// M25.11: single authoritative source of enabled recording cameras for
/// retention estimates and settings responses: SQLite `record_cameras`, then
/// env/CLI allow-list, then canonical config cameras with recording enabled.
fn enabled_record_cameras(state: &ApiState) -> Vec<String> {
    if let Ok(db_path) = events_db(state) {
        if let Ok(db) = RecordDb::open(&db_path) {
            if let Ok(Some(json)) = db.get_setting("record_cameras") {
                if let Ok(list) = serde_json::from_str::<Vec<String>>(&json) {
                    return list;
                }
            }
        }
    }
    if !state.record_cameras.is_empty() {
        return state.record_cameras.clone();
    }
    let cfg = state.config_snapshot();
    cfg.cameras
        .iter()
        .filter(|(_, cam)| cam.enabled && (cam.record.enabled || cfg.record.enabled))
        .map(|(name, _)| name.clone())
        .collect()
}

async fn archive_daily_estimate(state: &ApiState) -> Result<Option<(u64, usize, usize)>, ApiError> {
    {
        let cache = state
            .archive_estimate_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((at, bytes, days, cameras)) = *cache {
            if at.elapsed() < std::time::Duration::from_secs(60) {
                return Ok(Some((bytes, days, cameras)));
            }
        }
    }
    let db_path = events_db(state)?;
    let enabled = enabled_record_cameras(state);
    let enabled_set: std::collections::BTreeSet<String> = enabled.iter().cloned().collect();
    tokio::task::spawn_blocking(move || -> Result<Option<(u64, usize, usize)>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        let rows = db.all_recordings()?;
        let mut per_day: std::collections::BTreeMap<String, u64> =
            std::collections::BTreeMap::new();
        let mut cameras_seen = std::collections::BTreeSet::new();
        for row in rows {
            if !enabled_set.is_empty() && !enabled_set.contains(&row.camera) {
                continue;
            }
            let size = std::fs::metadata(&row.path).map(|m| m.len()).unwrap_or(0);
            cameras_seen.insert(row.camera);
            *per_day.entry(row.local_date).or_default() += size;
        }
        if per_day.is_empty() {
            return Ok(None);
        }
        let days = per_day.len();
        let today = strazh_record::segment::local_date_now();
        let mut complete: Vec<u64> = per_day
            .iter()
            .filter(|(date, _)| *date != &today)
            .map(|(_, size)| *size)
            .collect();
        if complete.is_empty() {
            complete.push(*per_day.values().next().unwrap_or(&0));
        }
        let total: u64 = complete.iter().sum();
        Ok(Some((
            total / complete.len() as u64,
            days,
            cameras_seen.len(),
        )))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))?
}

async fn stats_handler(State(state): State<ApiState>) -> Json<StatsSnapshot> {
    let disk_path = state
        .db_path
        .as_deref()
        .and_then(|path| path.parent())
        .map(std::path::Path::to_path_buf);
    let prev = *state.cpu_prev.lock().unwrap_or_else(|e| e.into_inner());
    let cgroup_prev = state
        .cgroup_prev
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    // P1.8: /proc, statvfs and cgroup reads are blocking I/O — keep them off
    // the tokio worker like every DB handler does.
    let (sys, now, cgroup_now) = match tokio::task::spawn_blocking(move || {
        system::collect(prev, disk_path.as_deref(), cgroup_prev.as_ref())
    })
    .await
    {
        Ok(result) => result,
        Err(error) => {
            tracing::warn!(error = %error, "system metrics collection failed");
            (system::SystemMetrics::default(), [0; 8], None)
        }
    };
    *state.cpu_prev.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
    *state.cgroup_prev.lock().unwrap_or_else(|e| e.into_inner()) = cgroup_now;
    let mut sys = sys;
    if let Some(free_gb) = sys.disk_free_gb {
        let mut prev = state.disk_prev.lock().unwrap_or_else(|e| e.into_inner());
        let now_ts = std::time::Instant::now();
        if let Some((prev_free, prev_ts)) = *prev {
            let dt_secs = now_ts.duration_since(prev_ts).as_secs_f64();
            if dt_secs >= 10.0 {
                let rate_gb_per_day = ((prev_free - free_gb) / dt_secs * 86400.0).max(0.0);
                if rate_gb_per_day > 0.001 {
                    sys.disk_gib_per_day = Some(rate_gb_per_day);
                    sys.disk_hours_left = Some(free_gb / rate_gb_per_day * 24.0);
                }
            }
        }
        *prev = Some((free_gb, now_ts));
    }

    // Estimate archive growth from the existing recordings of active cameras
    // (M24: free-space delta alone is unreliable under active retention).
    if let Ok(Some((bytes_per_day, days, cameras_count))) = archive_daily_estimate(&state).await {
        let gib_per_day = bytes_per_day as f64 / 1024.0 / 1024.0 / 1024.0;
        sys.archive_gib_per_day = Some(gib_per_day);
        sys.archive_days_counted = Some(days);
        sys.archive_cameras_counted = Some(cameras_count);
        if let Some(free_gb) = sys.disk_free_gb {
            if gib_per_day > 0.001 {
                sys.archive_days_left = Some(free_gb / gib_per_day);
                sys.disk_gib_per_day = Some(gib_per_day);
                sys.disk_hours_left = Some(free_gb / gib_per_day * 24.0);
            }
        }
    }
    Json(state.stats.snapshot_json(sys))
}

#[derive(Debug, Serialize)]
struct RetentionSettingsResponse {
    days: u32,
    max_bytes: Option<u64>,
    source: String,
    /// Estimated bytes of recordings per day for the selected cameras.
    estimated_bytes_per_day: Option<u64>,
    cameras: Vec<String>,
}

async fn retention_settings_handler(
    State(state): State<ApiState>,
) -> Result<Json<RetentionSettingsResponse>, ApiError> {
    let db_path = events_db(&state)?;
    let stored = tokio::task::spawn_blocking(move || -> Result<Option<String>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.get_setting("retention")?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    let (days, max_bytes, source) = match stored {
        Some(json) => {
            let value: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
            (
                value.get("days").and_then(|v| v.as_u64()).unwrap_or(3) as u32,
                value.get("max_bytes").and_then(|v| v.as_u64()),
                "database".to_string(),
            )
        }
        None => (state.retention_days, None, "environment".to_string()),
    };

    let estimate = archive_daily_estimate(&state)
        .await?
        .map(|(bytes, _, _)| bytes);

    Ok(Json(RetentionSettingsResponse {
        days,
        max_bytes,
        source,
        estimated_bytes_per_day: estimate,
        cameras: enabled_record_cameras(&state),
    }))
}

async fn retention_settings_update_handler(
    State(state): State<ApiState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<RetentionSettingsResponse>, ApiError> {
    let days = body
        .get("days")
        .and_then(|v| v.as_u64())
        .filter(|v| *v > 0 && *v <= 365)
        .ok_or_else(|| ApiError::bad_request("days must be 1..365"))? as u32;
    let max_bytes = body.get("max_bytes").and_then(|v| v.as_u64());
    let value = serde_json::json!({ "days": days, "max_bytes": max_bytes }).to_string();
    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        db.set_setting("retention", &value)?;
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(RetentionSettingsResponse {
        days,
        max_bytes,
        source: "database".to_string(),
        estimated_bytes_per_day: None,
        cameras: state.record_cameras.clone(),
    }))
}

#[derive(Debug, Serialize)]
struct RetentionCamerasResponse {
    days: std::collections::BTreeMap<String, u32>,
    default_days: u32,
    source: String,
    all: Vec<String>,
}

async fn retention_cameras_handler(
    State(state): State<ApiState>,
) -> Result<Json<RetentionCamerasResponse>, ApiError> {
    let all: Vec<String> = state.config_snapshot().cameras.keys().cloned().collect();
    let db_path = events_db(&state)?;
    let stored = tokio::task::spawn_blocking(move || -> Result<Option<String>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.get_setting("retention_cameras")?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    let days = match stored {
        Some(json) => serde_json::from_str::<std::collections::BTreeMap<String, u32>>(&json)
            .unwrap_or_default(),
        None => std::collections::BTreeMap::new(),
    };
    let source = if days.is_empty() {
        "none".to_string()
    } else {
        "database".to_string()
    };
    Ok(Json(RetentionCamerasResponse {
        days,
        default_days: state.retention_days,
        source,
        all,
    }))
}

async fn retention_cameras_update_handler(
    State(state): State<ApiState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<RetentionCamerasResponse>, ApiError> {
    let mut days: std::collections::BTreeMap<String, u32> = Default::default();
    if let Some(object) = body.get("days").and_then(|value| value.as_object()) {
        for (camera, value) in object {
            ensure_camera(&state, camera)?;
            let value = value
                .as_u64()
                .filter(|days| *days > 0 && *days <= 365)
                .ok_or_else(|| ApiError::bad_request("days must be 1..365"))?;
            days.insert(camera.clone(), value as u32);
        }
    }
    let json =
        serde_json::to_string(&days).map_err(|error| ApiError::internal(error.to_string()))?;
    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        db.set_setting("retention_cameras", &json)?;
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    let all = state.config_snapshot().cameras.keys().cloned().collect();
    Ok(Json(RetentionCamerasResponse {
        days,
        default_days: state.retention_days,
        source: "database".to_string(),
        all,
    }))
}

#[derive(Debug, Serialize)]
struct RecordCamerasResponse {
    cameras: Vec<String>,
    source: String,
    all: Vec<String>,
}

async fn record_cameras_handler(
    State(state): State<ApiState>,
) -> Result<Json<RecordCamerasResponse>, ApiError> {
    let all: Vec<String> = state.config_snapshot().cameras.keys().cloned().collect();
    let db_path = events_db(&state)?;
    let stored = tokio::task::spawn_blocking(move || -> Result<Option<String>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.get_setting("record_cameras")?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    let (cameras, source) = match stored {
        Some(json) => (
            serde_json::from_str::<Vec<String>>(&json).unwrap_or_default(),
            "database".to_string(),
        ),
        None if !state.record_cameras.is_empty() => {
            (state.record_cameras.clone(), "environment".to_string())
        }
        None => (all.clone(), "all".to_string()),
    };

    Ok(Json(RecordCamerasResponse {
        cameras,
        source,
        all,
    }))
}

async fn record_cameras_update_handler(
    State(state): State<ApiState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<RecordCamerasResponse>, ApiError> {
    let cameras: Vec<String> = body
        .get("cameras")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .map(str::to_string)
                .collect()
        })
        .ok_or_else(|| ApiError::bad_request("cameras must be an array"))?;

    for camera in &cameras {
        ensure_camera(&state, camera)?;
    }

    let value =
        serde_json::to_string(&cameras).map_err(|error| ApiError::internal(error.to_string()))?;
    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        db.set_setting("record_cameras", &value)?;
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    // Empty list means "all cameras" (clear the override).
    let all: Vec<String> = state.config_snapshot().cameras.keys().cloned().collect();
    let effective = if cameras.is_empty() {
        all.clone()
    } else {
        cameras
    };
    Ok(Json(RecordCamerasResponse {
        cameras: effective,
        source: "database".to_string(),
        all,
    }))
}

/// Camera display order (M14.8). Persisted as a JSON array in `settings`.
#[derive(Debug, Serialize)]
struct CameraOrderResponse {
    cameras: Vec<String>,
    source: String,
    all: Vec<String>,
}

async fn camera_order_handler(
    State(state): State<ApiState>,
) -> Result<Json<CameraOrderResponse>, ApiError> {
    let all: Vec<String> = state.config_snapshot().cameras.keys().cloned().collect();
    let db_path = events_db(&state)?;
    let stored = tokio::task::spawn_blocking(move || -> Result<Option<String>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.get_setting("camera_order")?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    let (cameras, source) = match stored {
        Some(json) => (
            serde_json::from_str::<Vec<String>>(&json).unwrap_or_else(|_| all.clone()),
            "database".to_string(),
        ),
        None => (all.clone(), "config".to_string()),
    };
    Ok(Json(CameraOrderResponse {
        cameras,
        source,
        all,
    }))
}

async fn camera_order_update_handler(
    State(state): State<ApiState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<CameraOrderResponse>, ApiError> {
    let cameras: Vec<String> = body
        .get("cameras")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .map(str::to_string)
                .collect()
        })
        .ok_or_else(|| ApiError::bad_request("cameras must be an array"))?;

    // Validate: every configured camera appears exactly once, no unknown ones.
    let all: Vec<String> = state.config_snapshot().cameras.keys().cloned().collect();
    let mut sorted = cameras.clone();
    sorted.sort();
    let mut expected = all.clone();
    expected.sort();
    if sorted != expected {
        return Err(ApiError::bad_request(
            "camera order must contain each configured camera exactly once",
        ));
    }

    let value =
        serde_json::to_string(&cameras).map_err(|error| ApiError::internal(error.to_string()))?;
    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        db.set_setting("camera_order", &value)?;
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(CameraOrderResponse {
        cameras,
        source: "database".to_string(),
        all,
    }))
}

/// Display names (friendly_name) overrides per camera, stored in settings.
#[derive(Debug, Serialize)]
struct CameraNamesResponse {
    names: std::collections::BTreeMap<String, String>,
    source: String,
    /// Effective display names for every configured camera, including
    /// disabled/deleted ones (overrides + config YAML fallback).
    all: std::collections::BTreeMap<String, String>,
}

fn effective_camera_names(
    state: &ApiState,
    overrides: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
    state
        .config_snapshot()
        .cameras
        .iter()
        .map(|(name, camera)| {
            let effective = overrides
                .get(name)
                .cloned()
                .unwrap_or_else(|| camera.friendly_name.clone());
            (name.clone(), effective)
        })
        .collect()
}

async fn camera_names_handler(
    State(state): State<ApiState>,
) -> Result<Json<CameraNamesResponse>, ApiError> {
    let db_path = events_db(&state)?;
    let stored = tokio::task::spawn_blocking(move || -> Result<Option<String>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.get_setting("camera_names")?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    let (names, source) = match stored {
        Some(json) => (
            serde_json::from_str::<std::collections::BTreeMap<String, String>>(&json)
                .unwrap_or_default(),
            "database".to_string(),
        ),
        None => (std::collections::BTreeMap::new(), "config".to_string()),
    };
    let all = effective_camera_names(&state, &names);
    Ok(Json(CameraNamesResponse { names, source, all }))
}

async fn camera_names_update_handler(
    State(state): State<ApiState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<CameraNamesResponse>, ApiError> {
    let names: std::collections::BTreeMap<String, String> = body
        .get("names")
        .and_then(|value| value.as_object())
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|name| (key.clone(), name.to_string()))
                })
                .collect()
        })
        .ok_or_else(|| ApiError::bad_request("names must be an object"))?;

    for camera in names.keys() {
        ensure_camera(&state, camera)?;
    }
    for name in names.values() {
        if name.trim().is_empty() || name.len() > 128 {
            return Err(ApiError::bad_request(
                "camera name must be 1..128 characters",
            ));
        }
    }

    let value =
        serde_json::to_string(&names).map_err(|error| ApiError::internal(error.to_string()))?;
    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        db.set_setting("camera_names", &value)?;
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    let all = effective_camera_names(&state, &names);
    Ok(Json(CameraNamesResponse {
        names,
        source: "database".to_string(),
        all,
    }))
}

async fn camera_state_handler(
    State(state): State<ApiState>,
) -> Result<Json<CameraState>, ApiError> {
    let db_path = events_db(&state)?;
    let stored = tokio::task::spawn_blocking(move || -> Result<CameraState, ApiError> {
        Ok(CameraState::load(Some(&db_path)))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;
    Ok(Json(stored))
}

async fn camera_state_update_handler(
    State(state): State<ApiState>,
    Json(body): Json<CameraState>,
) -> Result<Json<CameraState>, ApiError> {
    for camera in body.disabled.iter().chain(body.deleted.iter()) {
        ensure_camera(&state, camera)?;
    }
    let value =
        serde_json::to_string(&body).map_err(|error| ApiError::internal(error.to_string()))?;
    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        db.set_setting("camera_state", &value)?;
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(body))
}

/// Camera groups: named groups and a camera -> group mapping stored in SQLite.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CameraGroups {
    /// Ordered list of group names. Empty means no grouping (single list).
    #[serde(default)]
    pub groups: Vec<String>,
    /// Camera name -> group name. Cameras absent from the map are "ungrouped".
    #[serde(default)]
    pub camera_groups: std::collections::BTreeMap<String, String>,
}

impl CameraGroups {
    pub fn load(db_path: Option<&std::path::Path>) -> Self {
        let Some(path) = db_path else {
            return Self::default();
        };
        let Ok(db) = RecordDb::open(path) else {
            return Self::default();
        };
        db.get_setting("camera_groups")
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    /// Effective groups: SQLite overrides take precedence, otherwise fall back
    /// to `camera_groups.groups` and `camera.group` in the YAML config (M16.3).
    pub fn effective(config: &strazh_core::NvrConfig, db_path: Option<&std::path::Path>) -> Self {
        let stored = Self::load(db_path);
        if !stored.groups.is_empty() || !stored.camera_groups.is_empty() {
            return stored;
        }
        let mut groups = config.camera_groups.groups.clone();
        let mut camera_groups = std::collections::BTreeMap::new();
        for (name, camera) in &config.cameras {
            if !camera.group.is_empty() {
                camera_groups.insert(name.clone(), camera.group.clone());
                if !groups.contains(&camera.group) {
                    groups.push(camera.group.clone());
                }
            }
        }
        Self {
            groups,
            camera_groups,
        }
    }
}

#[derive(Debug, Serialize)]
struct CameraGroupsResponse {
    groups: Vec<String>,
    camera_groups: std::collections::BTreeMap<String, String>,
    all: Vec<String>,
}

async fn camera_groups_handler(
    State(state): State<ApiState>,
) -> Result<Json<CameraGroupsResponse>, ApiError> {
    let db_path = events_db(&state)?;
    let config = state.config_snapshot();
    let stored = tokio::task::spawn_blocking(move || -> Result<CameraGroups, ApiError> {
        Ok(CameraGroups::effective(&config, Some(&db_path)))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;
    Ok(Json(CameraGroupsResponse {
        groups: stored.groups,
        camera_groups: stored.camera_groups,
        all: state.config_snapshot().cameras.keys().cloned().collect(),
    }))
}

async fn camera_groups_update_handler(
    State(state): State<ApiState>,
    Json(body): Json<CameraGroups>,
) -> Result<Json<CameraGroupsResponse>, ApiError> {
    let mut groups = Vec::new();
    for name in body.groups {
        let name = name.trim();
        if name.is_empty() || name.len() > 128 {
            return Err(ApiError::bad_request(
                "group name must be 1..128 characters",
            ));
        }
        if groups.iter().any(|existing: &String| existing == name) {
            return Err(ApiError::bad_request("duplicate group name"));
        }
        groups.push(name.to_string());
    }
    let mut camera_groups = std::collections::BTreeMap::new();
    for (camera, group) in body.camera_groups {
        ensure_camera(&state, &camera)?;
        if !groups.iter().any(|known| known == &group) {
            return Err(ApiError::bad_request(format!("unknown group: {group}")));
        }
        camera_groups.insert(camera, group);
    }
    let value = serde_json::to_string(&CameraGroups {
        groups: groups.clone(),
        camera_groups: camera_groups.clone(),
    })
    .map_err(|error| ApiError::internal(error.to_string()))?;
    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        db.set_setting("camera_groups", &value)?;
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(CameraGroupsResponse {
        groups,
        camera_groups,
        all: state.config_snapshot().cameras.keys().cloned().collect(),
    }))
}

/// Export all user settings as a single JSON document (M19.5).
async fn settings_export_handler(
    State(state): State<ApiState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let db_path = events_db(&state)?;
    let keys = [
        "camera_order",
        "camera_names",
        "camera_groups",
        "camera_state",
        "record_cameras",
        "retention",
        "retention_cameras",
    ];
    let settings = tokio::task::spawn_blocking(
        move || -> Result<std::collections::BTreeMap<String, serde_json::Value>, ApiError> {
            let db = RecordDb::open(&db_path)?;
            let mut out = std::collections::BTreeMap::new();
            for key in keys {
                if let Some(json) = db.get_setting(key)? {
                    if let Ok(value) = serde_json::from_str(&json) {
                        out.insert(key.to_string(), value);
                    }
                }
            }
            Ok(out)
        },
    )
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(serde_json::json!({
        "strazh_settings_version": 1,
        "version": VERSION,
        "settings": settings,
    })))
}

/// M26.4: typed schema for settings import; every key is validated strictly
/// before anything is written to SQLite.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsImport {
    #[serde(default)]
    camera_order: Option<Vec<String>>,
    #[serde(default)]
    camera_names: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    camera_groups: Option<CameraGroups>,
    #[serde(default)]
    camera_state: Option<CameraState>,
    #[serde(default)]
    record_cameras: Option<Vec<String>>,
    #[serde(default)]
    retention: Option<RetentionPatch>,
    #[serde(default)]
    retention_cameras: Option<std::collections::BTreeMap<String, u32>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetentionPatch {
    days: u32,
    #[serde(default)]
    max_bytes: Option<u64>,
}

const MAX_IMPORT_BYTES: usize = 2 * 1024 * 1024;

/// Import user settings from a JSON document exported by `/api/settings/export` (M19.5, M26.4).
async fn settings_import_handler(
    State(state): State<ApiState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let raw = serde_json::to_vec(&body).map_err(|e| ApiError::internal(e.to_string()))?;
    if raw.len() > MAX_IMPORT_BYTES {
        return Err(ApiError::bad_request("settings import exceeds 2 MiB limit"));
    }
    let imported_count = body
        .get("settings")
        .and_then(|v| v.as_object())
        .ok_or_else(|| ApiError::bad_request("settings object is required"))?
        .len();
    let import: SettingsImport = serde_json::from_value(body)
        .map_err(|e| ApiError::bad_request(format!("invalid settings schema: {e}")))?;

    // Collect and validate every camera reference before writing anything.
    let mut cameras: Vec<String> = Vec::new();
    if let Some(v) = &import.camera_order {
        cameras.extend(v.iter().cloned());
    }
    if let Some(v) = &import.camera_names {
        cameras.extend(v.keys().cloned());
    }
    if let Some(v) = &import.camera_groups {
        cameras.extend(v.camera_groups.keys().cloned());
        for group in &v.groups {
            if group.trim().is_empty() || group.len() > 64 {
                return Err(ApiError::bad_request("invalid camera group name"));
            }
        }
    }
    if let Some(v) = &import.camera_state {
        cameras.extend(v.disabled.iter().cloned());
        cameras.extend(v.deleted.iter().cloned());
        cameras.extend(v.record_disabled.iter().cloned());
        cameras.extend(v.detect_enabled.iter().cloned());
        cameras.extend(v.detect_disabled.iter().cloned());
    }
    if let Some(v) = &import.record_cameras {
        cameras.extend(v.iter().cloned());
    }
    if let Some(v) = &import.retention_cameras {
        cameras.extend(v.keys().cloned());
        if v.values().any(|days| *days > 3650) {
            return Err(ApiError::bad_request("retention days out of range"));
        }
    }
    for camera in &cameras {
        ensure_camera(&state, camera)?;
    }
    if import.retention.as_ref().is_some_and(|r| r.days > 3650) {
        return Err(ApiError::bad_request("retention days out of range"));
    }

    let mut entries: Vec<(String, String)> = Vec::new();
    macro_rules! push {
        ($field:ident) => {
            if let Some(value) = &import.$field {
                entries.push((
                    stringify!($field).to_string(),
                    serde_json::to_string(value).map_err(|e| ApiError::internal(e.to_string()))?,
                ));
            }
        };
    }
    // Serialize retention in the shape expected by retention_settings_handler.
    if let Some(r) = &import.retention {
        let value = serde_json::json!({"days": r.days, "max_bytes": r.max_bytes});
        entries.push(("retention".to_string(), value.to_string()));
    }
    push!(camera_order);
    push!(camera_names);
    push!(camera_groups);
    push!(camera_state);
    push!(record_cameras);
    push!(retention_cameras);

    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        for (key, value) in entries {
            db.set_setting(&key, &value)?;
        }
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    state.reload_config_from_db().await?;
    Ok(Json(
        serde_json::json!({"success": true, "imported": imported_count}),
    ))
}

async fn recordings_summary_handler(
    State(state): State<ApiState>,
    AxumPath(camera): AxumPath<String>,
) -> Result<Json<Vec<DaySummary>>, ApiError> {
    ensure_camera(&state, &camera)?;

    let db_path = state
        .db_path
        .clone()
        .ok_or_else(|| ApiError::unavailable("recordings database is not configured"))?;

    let summary = tokio::task::spawn_blocking(move || -> Result<Vec<DaySummary>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.summary(&camera)?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(summary))
}

#[derive(Debug, Deserialize)]
struct SnapshotQuery {
    /// Optional output height; width keeps the aspect ratio.
    height: Option<u32>,
}

async fn recording_snapshot_handler(
    State(state): State<ApiState>,
    AxumPath((camera, frame_time)): AxumPath<(String, f64)>,
    Query(params): Query<SnapshotQuery>,
) -> Result<Response, ApiError> {
    ensure_camera(&state, &camera)?;

    let db_path = state
        .db_path
        .clone()
        .ok_or_else(|| ApiError::unavailable("recordings database is not configured"))?;
    let ffmpeg = state.ffmpeg.clone();

    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        let recording = db.recording_at(&camera, frame_time)?.ok_or_else(|| {
            ApiError::not_found(format!("no recording for {camera} at {frame_time}"))
        })?;

        let offset = (frame_time - recording.start_time).max(0.0);
        // P1.5: clamp untrusted height before it reaches ffmpeg's scale filter.
        let height = params.height.map(|value| value.clamp(1, 4096));
        snapshot_from_recording(
            &ffmpeg,
            std::path::Path::new(&recording.path),
            offset,
            height,
        )
        .map_err(|error| ApiError::internal(format!("frame extraction failed: {error}")))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Debug, Serialize)]
struct PreviewFrameResponse {
    time: f64,
    frame: String,
}

async fn preview_frames_handler(
    State(state): State<ApiState>,
    AxumPath((camera, start, end)): AxumPath<(String, f64, f64)>,
) -> Result<Json<Vec<PreviewFrameResponse>>, ApiError> {
    ensure_camera(&state, &camera)?;

    if end < start {
        return Err(ApiError::bad_request("end must be greater than start"));
    }

    let root = state
        .preview_dir
        .clone()
        .ok_or_else(|| ApiError::unavailable("preview frames are not configured"))?;
    let camera_for_task = camera.clone();

    let frames = tokio::task::spawn_blocking(move || {
        list_frames(&root, &camera_for_task, start, end)
            .map_err(|error| ApiError::internal(error.to_string()))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(
        frames
            .into_iter()
            .map(|frame| PreviewFrameResponse {
                time: frame.time,
                frame: format!("/api/preview/{camera}/{:.3}.jpg", frame.time),
            })
            .collect(),
    ))
}

/// Export preview frames for a period as a timelapse MP4 (M20.6).
async fn preview_clip_handler(
    State(state): State<ApiState>,
    AxumPath((camera, start, end)): AxumPath<(String, f64, f64)>,
) -> Result<Response, ApiError> {
    ensure_camera(&state, &camera)?;
    if end <= start || end - start > 86400.0 * 7.0 {
        return Err(ApiError::bad_request("range must be 1 sec .. 7 days"));
    }
    let root = state
        .preview_dir
        .clone()
        .ok_or_else(|| ApiError::unavailable("preview frames are not configured"))?;
    let ffmpeg = state.ffmpeg.clone();
    let camera_for_task = camera.clone();

    let _permit = state
        .ffmpeg_semaphore
        .acquire()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiError> {
        let frames = list_frames(&root, &camera_for_task, start, end)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        if frames.is_empty() {
            return Err(ApiError::not_found("no preview frames in range"));
        }
        let dir = std::env::temp_dir().join(format!(
            "strazh-preview-clip-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).map_err(|e| ApiError::internal(e.to_string()))?;
        for (i, frame) in frames.iter().enumerate() {
            std::fs::copy(&frame.path, dir.join(format!("{:05}.jpg", i)))
                .map_err(|e| ApiError::internal(e.to_string()))?;
        }
        let out = dir.join("preview.mp4");
        let mut cmd = std::process::Command::new(&ffmpeg);
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-framerate",
            "5",
            "-i",
            dir.join("%05d.jpg").to_string_lossy().as_ref(),
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            out.to_string_lossy().as_ref(),
        ]);
        let result = strazh_record::ffmpeg_timeout::output_with_timeout(
            &mut cmd,
            std::time::Duration::from_secs(60),
        );
        let data = match result {
            Ok(output) if output.status.success() => std::fs::read(&out).ok(),
            _ => None,
        };
        let _ = std::fs::remove_dir_all(&dir);
        data.ok_or_else(|| ApiError::internal("preview clip export failed"))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("video/mp4")),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_str(&format!("attachment; filename=\"{camera}_preview.mp4\""))
                    .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        bytes,
    )
        .into_response())
}

async fn preview_frame_handler(
    State(state): State<ApiState>,
    AxumPath((camera, file)): AxumPath<(String, String)>,
) -> Result<Response, ApiError> {
    ensure_camera(&state, &camera)?;

    let root = state
        .preview_dir
        .clone()
        .ok_or_else(|| ApiError::unavailable("preview frames are not configured"))?;

    let stem = file
        .strip_suffix(".jpg")
        .ok_or_else(|| ApiError::bad_request("expected a .jpg frame"))?;
    let time: f64 = stem
        .parse()
        .map_err(|_| ApiError::bad_request("invalid frame time"))?;
    let path = frame_path(&root, &camera, time)
        .ok_or_else(|| ApiError::bad_request("invalid frame time"))?;

    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| ApiError::not_found("preview frame not found"))?;

    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, max-age=60"),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Debug, Serialize)]
struct EventResponse {
    #[serde(flatten)]
    event: EventRow,
    thumbnail: String,
    snapshot: String,
    clip: String,
}

impl EventResponse {
    fn from_row(row: EventRow) -> Self {
        let id = row.id.clone();
        Self {
            event: row,
            thumbnail: format!("/api/events/{id}/thumbnail.jpg"),
            snapshot: format!("/api/events/{id}/snapshot.jpg"),
            clip: format!("/api/events/{id}/clip.mp4"),
        }
    }
}

#[derive(Debug, Deserialize)]
struct EventsParams {
    camera: Option<String>,
    label: Option<String>,
    /// M26.9: comma-separated list of labels to include.
    labels: Option<String>,
    sub_label: Option<String>,
    plate: Option<String>,
    after: Option<f64>,
    before: Option<f64>,
    limit: Option<u32>,
    offset: Option<u32>,
}

fn events_db(state: &ApiState) -> Result<PathBuf, ApiError> {
    state
        .db_path
        .clone()
        .ok_or_else(|| ApiError::unavailable("recordings database is not configured"))
}

#[derive(Debug, Serialize)]
struct EventsSummaryResponse {
    days: Vec<EventSummaryDay>,
    labels: Vec<EventSummaryLabel>,
}

#[derive(Debug, Deserialize)]
struct TimelineParams {
    camera: Option<String>,
    status: Option<String>,
    after: Option<f64>,
    limit: Option<usize>,
}

#[derive(Debug, Serialize)]
struct LogEntry {
    time: f64,
    camera: String,
    label: String,
    person: Option<String>,
    person_id: Option<String>,
    event_id: String,
    snapshot: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LogParams {
    camera: Option<String>,
    person_id: Option<String>,
    after: Option<f64>,
    limit: Option<usize>,
}

async fn log_handler(
    State(state): State<ApiState>,
    Query(params): Query<LogParams>,
) -> Result<Json<Vec<LogEntry>>, ApiError> {
    if let Some(camera) = &params.camera {
        ensure_camera(&state, camera)?;
    }

    let db_path = events_db(&state)?;
    let persons_path = persons_db(&state)?;
    let camera = params.camera;
    let person_id = params.person_id;
    let after = params.after;
    let limit = params.limit.unwrap_or(500).clamp(1, 5000);

    let entries = tokio::task::spawn_blocking(move || -> Result<Vec<LogEntry>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        let persons = PersonStore::open(&persons_path)
            .map_err(|error| ApiError::internal(error.to_string()))?;

        // P1.5: resolve the person's event IDs first, then filter in SQL so
        // LIMIT applies AFTER filtering (not before).
        let event_ids_json = if let Some(id) = &person_id {
            if persons
                .person(id)
                .map_err(|error| ApiError::internal(error.to_string()))?
                .is_none()
            {
                return Err(ApiError::not_found("person not found"));
            }
            let ids = persons
                .event_ids(id)
                .map_err(|error| ApiError::internal(error.to_string()))?;
            Some(serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into()))
        } else {
            None
        };

        let mut events = db
            .timeline(
                camera.as_deref(),
                None,
                after,
                limit,
                event_ids_json.as_deref(),
            )?
            .into_iter()
            .map(|(event, _)| event)
            .collect::<Vec<_>>();

        events.sort_by(|left, right| {
            left.start_time
                .partial_cmp(&right.start_time)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // P1.1: build one event→person map before the loop instead of running
        // two SQLite queries per event × per person.
        let person_by_event = persons
            .event_person_names()
            .map_err(|error| ApiError::internal(error.to_string()))?;

        Ok(events
            .into_iter()
            .map(|event| {
                let matched = person_by_event.get(&event.id).cloned();

                LogEntry {
                    time: event.start_time,
                    camera: event.camera,
                    label: event.label,
                    person: matched.as_ref().map(|(name, _)| name.clone()),
                    person_id: matched.map(|(_, id)| id),
                    event_id: event.id.clone(),
                    snapshot: if event.has_snapshot {
                        Some(format!("/api/events/{}/snapshot.jpg", event.id))
                    } else {
                        None
                    },
                }
            })
            .collect())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(entries))
}

#[derive(Debug, Serialize)]
struct TimelineEntry {
    #[serde(flatten)]
    event: EventRow,
    review_status: Option<String>,
}

async fn timeline_handler(
    State(state): State<ApiState>,
    Query(params): Query<TimelineParams>,
) -> Result<Json<Vec<TimelineEntry>>, ApiError> {
    if let Some(camera) = &params.camera {
        ensure_camera(&state, camera)?;
    }

    let db_path = events_db(&state)?;
    let camera = params.camera;
    let status = params.status;
    let after = params.after;
    let limit = params.limit.unwrap_or(100).clamp(1, 1000);

    let entries = tokio::task::spawn_blocking(move || -> Result<Vec<TimelineEntry>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db
            .timeline(camera.as_deref(), status.as_deref(), after, limit, None)?
            .into_iter()
            .map(|(event, review_status)| TimelineEntry {
                event,
                review_status,
            })
            .collect())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(entries))
}

#[derive(Debug, Deserialize)]
struct ReviewBody {
    status: String,
    note: Option<String>,
}

async fn event_review_handler(
    State(state): State<ApiState>,
    AxumPath(event_id): AxumPath<String>,
    Json(body): Json<ReviewBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !matches!(
        body.status.as_str(),
        "unreviewed" | "alert" | "detection" | "dismissed"
    ) {
        return Err(ApiError::bad_request("invalid review status"));
    }

    let db_path = events_db(&state)?;
    let status = body.status;
    let note = body.note;

    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = RecordDb::open(&db_path)?;
        if db.event(&event_id)?.is_none() {
            return Err(ApiError::not_found("event not found"));
        }
        db.set_review(&event_id, &status, note.as_deref())?;
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(serde_json::json!({"success": true})))
}

async fn events_summary_handler(
    State(state): State<ApiState>,
    Query(params): Query<EventsParams>,
) -> Result<Json<EventsSummaryResponse>, ApiError> {
    if let Some(camera) = &params.camera {
        ensure_camera(&state, camera)?;
    }

    let db_path = events_db(&state)?;
    let camera = params.camera;
    let after = params.after;

    let summary =
        tokio::task::spawn_blocking(move || -> Result<EventsSummaryResponse, ApiError> {
            let db = RecordDb::open(&db_path)?;

            Ok(EventsSummaryResponse {
                days: db.event_summary_days(camera.as_deref(), after)?,
                labels: db.event_summary_labels(camera.as_deref(), after)?,
            })
        })
        .await
        .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(summary))
}

#[derive(Debug, Deserialize)]
struct BulkEventsBody {
    ids: Vec<String>,
    false_positive: Option<bool>,
}

/// M22.1: dictionary of classification keys (`model:value`) used in the UI.
#[derive(Debug, Serialize)]
struct ClassesResponse {
    /// Key → list of observed values, collected from `events.data` and settings.
    classes: BTreeMap<String, Vec<String>>,
    source: String,
}

async fn classes_handler(State(state): State<ApiState>) -> Result<Json<ClassesResponse>, ApiError> {
    let db_path = events_db(&state)?;
    let classes =
        tokio::task::spawn_blocking(move || -> Result<BTreeMap<String, Vec<String>>, ApiError> {
            let db = RecordDb::open(&db_path)?;
            let mut out: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
            if let Some(json) = db.get_setting("class_labels")? {
                if let Ok(map) = serde_json::from_str::<BTreeMap<String, Vec<String>>>(&json) {
                    for (key, values) in map {
                        out.entry(key).or_default().extend(values);
                    }
                }
            }
            // Collect observed model:value pairs from event attributes.
            for row in db.events(&strazh_record::EventsQuery {
                camera: None,
                label: None,
                sub_label: None,
                plate: None,
                after: None,
                before: None,
                limit: Some(1000),
                offset: Some(0),
            })? {
                if let Some(obj) = row.data.as_object() {
                    for (key, val) in obj {
                        if key == "box_norm"
                            || key == "region_norm"
                            || key == "score"
                            || key == "top_score"
                        {
                            continue;
                        }
                        let value_str = match val {
                            serde_json::Value::String(s) => Some(s.clone()),
                            serde_json::Value::Bool(b) => Some(b.to_string()),
                            serde_json::Value::Number(n) => Some(n.to_string()),
                            _ => None,
                        };
                        if let Some(v) = value_str {
                            if !v.is_empty() && v.len() <= 128 {
                                out.entry(key.clone()).or_default().insert(v);
                            }
                        }
                    }
                }
            }
            Ok(out
                .into_iter()
                .map(|(k, v)| (k, v.into_iter().collect()))
                .collect())
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(ClassesResponse {
        classes,
        source: "database".to_string(),
    }))
}

async fn classes_update_handler(
    State(state): State<ApiState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<ClassesResponse>, ApiError> {
    let map = body
        .get("classes")
        .and_then(|v| v.as_object())
        .ok_or_else(|| ApiError::bad_request("classes object is required"))?;
    let mut clean: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, values) in map {
        if key.trim().is_empty() || key.len() > 64 {
            return Err(ApiError::bad_request("class key must be 1..64 chars"));
        }
        let list: Vec<String> = values
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && s.len() <= 128)
                    .collect()
            })
            .unwrap_or_default();
        clean.insert(key.trim().to_string(), list);
    }
    let db_path = events_db(&state)?;
    let value = serde_json::to_string(&clean).map_err(|e| ApiError::internal(e.to_string()))?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        Ok(RecordDb::open(&db_path)?.set_setting("class_labels", &value)?)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(ClassesResponse {
        classes: clean,
        source: "database".to_string(),
    }))
}

/// M22.1: apply `key=value` classification attributes to multiple events.
async fn bulk_classify_handler(
    State(state): State<ApiState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ids: Vec<String> = body
        .get("ids")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return Err(ApiError::bad_request("ids must not be empty"));
    }
    let key = body
        .get("key")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let value = body
        .get("value")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if key.is_empty() || key.len() > 64 || value.is_empty() || value.len() > 128 {
        return Err(ApiError::bad_request(
            "key and value must be 1..64 / 1..128 chars",
        ));
    }
    let attributes = serde_json::json!({ key: value });
    let db_path = events_db(&state)?;
    let updated = tokio::task::spawn_blocking(move || -> Result<usize, ApiError> {
        let db = RecordDb::open(&db_path)?;
        let mut count = 0;
        for id in &ids {
            if db.set_event_attributes(id, &attributes)? {
                count += 1;
            }
        }
        Ok(count)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    state.events.publish(
        serde_json::json!({"type": "event", "kind": "bulk_classify", "count": updated}).to_string(),
    );
    Ok(Json(
        serde_json::json!({"success": true, "updated": updated}),
    ))
}

async fn bulk_false_positive_handler(
    State(state): State<ApiState>,
    Json(body): Json<BulkEventsBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let value = body.false_positive.unwrap_or(true);
    let db_path = events_db(&state)?;

    let updated = tokio::task::spawn_blocking(move || -> Result<usize, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.set_events_false_positive(&body.ids, value)?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    state.events.publish(
        serde_json::json!({
            "type": "event",
            "kind": "bulk_update",
            "count": updated,
            "false_positive": value,
        })
        .to_string(),
    );

    Ok(Json(
        serde_json::json!({"success": true, "updated": updated}),
    ))
}

async fn bulk_delete_handler(
    State(state): State<ApiState>,
    Json(body): Json<BulkEventsBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let db_path = events_db(&state)?;

    let persons_path = persons_db(&state)?;
    let deleted = tokio::task::spawn_blocking(move || -> Result<usize, ApiError> {
        let db = RecordDb::open(&db_path)?;
        // P1.4: collect snapshot paths before deleting rows, like single delete.
        let snapshots: Vec<String> = body
            .ids
            .iter()
            .filter_map(|id| db.event(id).ok().flatten())
            .filter_map(|row| row.snapshot_path)
            .collect();
        let deleted = db.delete_events(&body.ids)?;
        for path in snapshots {
            let _ = std::fs::remove_file(path);
        }
        // P1.4: remove person→event links too (separate persons DB).
        if let Ok(store) = strazh_record::PersonStore::open(&persons_path) {
            for id in &body.ids {
                let _ = store.remove_event_links(id);
            }
        }
        Ok(deleted)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    state.events.publish(
        serde_json::json!({
            "type": "event",
            "kind": "bulk_delete",
            "count": deleted,
        })
        .to_string(),
    );

    Ok(Json(
        serde_json::json!({"success": true, "deleted": deleted}),
    ))
}

/// Manually purge events (and their log lines) for a date range (M20.15).
#[derive(Deserialize)]
struct PurgeEventsBody {
    /// Inclusive start (Unix seconds or YYYY-MM-DD).
    after: String,
    /// Exclusive end (Unix seconds or YYYY-MM-DD).
    before: String,
}

fn parse_purge_time(raw: &str) -> Result<f64, ApiError> {
    if let Ok(secs) = raw.parse::<f64>() {
        if secs.is_finite() && (0.0..=1e12).contains(&secs) {
            return Ok(secs);
        }
        return Err(ApiError::bad_request("timestamp out of range"));
    }
    let parts: Vec<&str> = raw.split('-').collect();
    if parts.len() != 3
        || parts[0].len() != 4
        || parts[1].len() != 2
        || parts[2].len() != 2
        || parts.iter().any(|p| !p.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(ApiError::bad_request("use YYYY-MM-DD or Unix seconds"));
    }
    let y: i64 = parts[0]
        .parse()
        .map_err(|_| ApiError::bad_request("invalid year"))?;
    let m: u32 = parts[1]
        .parse()
        .map_err(|_| ApiError::bad_request("invalid month"))?;
    let d: u32 = parts[2]
        .parse()
        .map_err(|_| ApiError::bad_request("invalid day"))?;
    let month_days = match m {
        1 => 0,
        2 => 31,
        3 => 59,
        4 => 90,
        5 => 120,
        6 => 151,
        7 => 181,
        8 => 212,
        9 => 243,
        10 => 273,
        11 => 304,
        12 => 334,
        _ => return Err(ApiError::bad_request("invalid month")),
    };
    if !(1..=31).contains(&d) {
        return Err(ApiError::bad_request("invalid day"));
    }
    let leap = if m > 2 && (y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)) {
        1
    } else {
        0
    };
    let days = (y - 1970) * 365 + ((y - 1969) / 4) - ((y - 1901) / 100)
        + ((y - 1601) / 400)
        + month_days as i64
        + d as i64
        - 1
        + leap;
    Ok((days * 86400) as f64)
}

async fn events_purge_handler(
    State(state): State<ApiState>,
    Json(body): Json<PurgeEventsBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let after = parse_purge_time(&body.after)?;
    let before = parse_purge_time(&body.before)?;
    if before <= after {
        return Err(ApiError::bad_request("before must be greater than after"));
    }
    if before - after > 366.0 * 86400.0 {
        return Err(ApiError::bad_request("range must not exceed 366 days"));
    }
    let db_path = events_db(&state)?;
    let persons_path = persons_db(&state)?;
    let deleted = tokio::task::spawn_blocking(move || -> Result<usize, ApiError> {
        let db = RecordDb::open(&db_path)?;
        let ids = db.event_ids_in_range(after, before)?;
        let snapshots: Vec<String> = ids
            .iter()
            .filter_map(|id| db.event(id).ok().flatten())
            .filter_map(|row| row.snapshot_path)
            .collect();
        let deleted = db.delete_events(&ids)?;
        for path in snapshots {
            let _ = std::fs::remove_file(path);
        }
        if let Ok(store) = strazh_record::PersonStore::open(&persons_path) {
            for id in &ids {
                let _ = store.remove_event_links(id);
            }
        }
        Ok(deleted)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;
    auth_log(
        state.db_path.as_deref(),
        "system",
        "events_purged",
        &format!("{}..{} deleted={}", body.after, body.before, deleted),
    );
    state.events.publish(
        serde_json::json!({"type": "event", "kind": "purge", "count": deleted}).to_string(),
    );
    Ok(Json(
        serde_json::json!({"success": true, "deleted": deleted}),
    ))
}

/// Manually purge recording segments for a date range and optional camera (M20.16).
#[derive(Deserialize)]
struct PurgeRecordingsBody {
    after: String,
    before: String,
    camera: Option<String>,
}

/// Count recording segments in a range before manual purge (M20.16).
#[derive(Deserialize)]
struct RecordingsCountParams {
    after: String,
    before: String,
    camera: Option<String>,
}

async fn recordings_count_handler(
    State(state): State<ApiState>,
    Query(params): Query<RecordingsCountParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let after = parse_purge_time(&params.after)?;
    let before = parse_purge_time(&params.before)?;
    if before <= after {
        return Err(ApiError::bad_request("before must be greater than after"));
    }
    if let Some(camera) = &params.camera {
        ensure_camera(&state, camera)?;
    }
    let db_path = events_db(&state)?;
    let camera = params.camera.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<(usize, u64), ApiError> {
        let db = RecordDb::open(&db_path)?;
        let rows = db.recordings_in_range(camera.as_deref(), after, before)?;
        let bytes = rows
            .iter()
            .map(|r| std::fs::metadata(&r.path).map(|m| m.len()).unwrap_or(0))
            .sum();
        Ok((rows.len(), bytes))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(
        serde_json::json!({"recordings": result.0, "bytes": result.1}),
    ))
}

async fn recordings_purge_handler(
    State(state): State<ApiState>,
    Json(body): Json<PurgeRecordingsBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let after = parse_purge_time(&body.after)?;
    let before = parse_purge_time(&body.before)?;
    if before <= after {
        return Err(ApiError::bad_request("before must be greater than after"));
    }
    if before - after > 366.0 * 86400.0 {
        return Err(ApiError::bad_request("range must not exceed 366 days"));
    }
    if let Some(camera) = &body.camera {
        ensure_camera(&state, camera)?;
    }
    let db_path = events_db(&state)?;
    let camera = body.camera.clone();
    let stats = tokio::task::spawn_blocking(move || -> Result<serde_json::Value, ApiError> {
        let db = RecordDb::open(&db_path)?;
        let rows = db.recordings_in_range(camera.as_deref(), after, before)?;
        let mut bytes = 0u64;
        for row in &rows {
            if let Ok(meta) = std::fs::metadata(&row.path) {
                bytes += meta.len();
            }
            match std::fs::remove_file(&row.path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    tracing::warn!(path = %row.path, error = %error, "failed to delete recording")
                }
            }
        }
        let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
        db.delete_recordings(&ids)?;
        Ok(serde_json::json!({"recordings": rows.len(), "bytes": bytes}))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;
    auth_log(
        state.db_path.as_deref(),
        "system",
        "recordings_purged",
        &format!(
            "{}..{} camera={} recordings={} bytes={}",
            body.after,
            body.before,
            body.camera.as_deref().unwrap_or("all"),
            stats["recordings"],
            stats["bytes"]
        ),
    );
    Ok(Json(
        serde_json::json!({"success": true, "recordings": stats["recordings"], "bytes": stats["bytes"]}),
    ))
}

fn persons_db(state: &ApiState) -> Result<PathBuf, ApiError> {
    state
        .persons_db_path
        .clone()
        .or_else(|| state.db_path.clone())
        .ok_or_else(|| ApiError::unavailable("persons database is not configured"))
}

#[derive(Debug, Serialize)]
struct PersonResponse {
    #[serde(flatten)]
    person: strazh_record::Person,
    events: Vec<String>,
    snapshots: Vec<String>,
}

/// M22.4: upload face photos for a person, detect + embed and store in the
/// face library and person store without restarting the process.
#[cfg(feature = "ort-dynamic")]
async fn person_train_handler(
    State(state): State<ApiState>,
    AxumPath(person_id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    if body.is_empty() || body.len() > 8 * 1024 * 1024 {
        return Err(ApiError::bad_request("image must be 1..8 MiB"));
    }
    let face_db = state
        .face_db_path
        .clone()
        .ok_or_else(|| ApiError::unavailable("face library is not configured"))?;
    let persons_db = persons_db(&state)?;
    let cfg = state.config_snapshot();
    let face_dir = state.face_dir.clone();
    #[cfg(feature = "ort-dynamic")]
    let models = state
        .face_models
        .clone()
        .ok_or_else(|| ApiError::unavailable("face recognition models are not configured"))?;
    let threshold = cfg.face_recognition.recognition_threshold;

    let result = tokio::task::spawn_blocking(move || -> Result<serde_json::Value, ApiError> {
        #[cfg(feature = "ort-dynamic")]
        use strazh_face::{EmbeddingSpec, FaceConfig, OnnxEmbedder, YuNetDetector, init_environment, recognize_faces};
        let store = PersonStore::open(&persons_db)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let person = store
            .person(&person_id)
            .map_err(|e| ApiError::internal(e.to_string()))?
            .ok_or_else(|| ApiError::not_found("person not found"))?;
        let Some(dir) = face_dir else {
            return Err(ApiError::unavailable("face library is not configured"));
        };
        let decoded = image::load_from_memory(&body)
            .map_err(|e| ApiError::bad_request(format!("invalid image: {e}")))?;
        let rgb = decoded.to_rgb8();
        let (width, height) = rgb.dimensions();
        let face_config = FaceConfig {
            detection_threshold: cfg.face_recognition.detection_threshold,
            min_area: cfg.face_recognition.min_area,
            recognition_threshold: threshold,
            unknown_score: cfg.face_recognition.unknown_score,
            min_faces: cfg.face_recognition.min_faces as usize,
            blur_confidence_filter: cfg.face_recognition.blur_confidence_filter,
        };
        let env = init_environment(&models.lib).map_err(|e| ApiError::internal(e.to_string()))?;
        let mut detector = YuNetDetector::new(&env, &models.model, face_config.detection_threshold, face_config.min_area)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let spec = if models.arcface {
            EmbeddingSpec::arcface()
        } else {
            EmbeddingSpec::facenet()
        };
        let mut embedder = OnnxEmbedder::new(&env, &models.embedding, spec)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let faces = recognize_faces(&mut detector, &mut embedder, rgb.as_raw(), width, height, &face_config)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let Some(best) = faces.iter().max_by(|a, b| a.detection.score.total_cmp(&b.detection.score)) else {
            return Err(ApiError::bad_request("no face detected in image"));
        };
        // Persist photo under <faces_dir>/<person.name>/ so startup sync keeps it.
        let safe_name: String = person
            .name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == ' ' { c } else { '_' })
            .collect();
        let safe_name = if safe_name.trim().is_empty() { "person".to_string() } else { safe_name };
        let person_dir = dir.join(&safe_name);
        std::fs::create_dir_all(&person_dir).map_err(|e| ApiError::internal(e.to_string()))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let filename = format!("train_{stamp}.jpg");
        let relative = format!("{}/{}", safe_name, filename);
        std::fs::write(person_dir.join(&filename), &body)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let library = FaceLibrary::open(&face_db).map_err(|e| ApiError::internal(e.to_string()))?;
        library.insert(&safe_name, Some(&relative), &best.embedding)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        // Also add the embedding directly to the person store for immediate matching.
        store
            .add_embedding(&person.id, &best.embedding)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(serde_json::json!({"success": true, "person_id": person_id, "photo": relative, "embeddings": 1}))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(result))
}

/// M22.4: recompute person embeddings from existing event snapshots.
#[cfg(feature = "ort-dynamic")]
async fn persons_reprocess_handler(
    State(state): State<ApiState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let db_path = events_db(&state)?;
    let persons_db = persons_db(&state)?;
    let cfg = state.config_snapshot();
    #[cfg(feature = "ort-dynamic")]
    let models = state
        .face_models
        .clone()
        .ok_or_else(|| ApiError::unavailable("face recognition models are not configured"))?;
    let result = tokio::task::spawn_blocking(move || -> Result<serde_json::Value, ApiError> {
        #[cfg(feature = "ort-dynamic")]
        use strazh_face::{EmbeddingSpec, FaceConfig, OnnxEmbedder, YuNetDetector, init_environment, recognize_faces};
        let db = RecordDb::open(&db_path)?;
        let store = PersonStore::open(&persons_db)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let mut processed = 0usize;
        let mut added = 0usize;
        let mut failed = 0usize;
        let events = db.events(&strazh_record::EventsQuery {
            camera: None,
            label: None,
            sub_label: None,
            plate: None,
            after: None,
            before: None,
            limit: Some(1000),
            offset: Some(0),
        })?;
        let face_config = FaceConfig {
            detection_threshold: cfg.face_recognition.detection_threshold,
            min_area: cfg.face_recognition.min_area,
            recognition_threshold: cfg.face_recognition.recognition_threshold,
            unknown_score: cfg.face_recognition.unknown_score,
            min_faces: cfg.face_recognition.min_faces as usize,
            blur_confidence_filter: cfg.face_recognition.blur_confidence_filter,
        };
        let env = init_environment(&models.lib).map_err(|e| ApiError::internal(e.to_string()))?;
        let mut detector = YuNetDetector::new(&env, &models.model, face_config.detection_threshold, face_config.min_area)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let spec = if models.arcface {
            EmbeddingSpec::arcface()
        } else {
            EmbeddingSpec::facenet()
        };
        let mut embedder = OnnxEmbedder::new(&env, &models.embedding, spec)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        for event in events {
            let Some(path) = &event.snapshot_path else { continue };
            if let Ok(bytes) = std::fs::read(path) {
                if let Ok(img) = image::load_from_memory(&bytes) {
                    let rgb = img.to_rgb8();
                    let (w, h) = rgb.dimensions();
                    processed += 1;
                    if let Ok(faces) = recognize_faces(&mut detector, &mut embedder, rgb.as_raw(), w, h, &face_config) {
                        if let Some(best) = faces.iter().max_by(|a, b| a.detection.score.total_cmp(&b.detection.score)) {
                            if store.link_event(&event.id, &best.embedding, cfg.face_recognition.recognition_threshold).is_ok() {
                                added += 1;
                            }
                            continue;
                        }
                    }
                    failed += 1;
                }
            }
        }
        Ok(serde_json::json!({"success": true, "processed": processed, "linked": added, "failed": failed}))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(result))
}

#[cfg(not(feature = "ort-dynamic"))]
async fn person_train_handler() -> StatusCode {
    StatusCode::NOT_IMPLEMENTED
}

#[cfg(not(feature = "ort-dynamic"))]
async fn persons_reprocess_handler() -> StatusCode {
    StatusCode::NOT_IMPLEMENTED
}

async fn persons_handler(
    State(state): State<ApiState>,
) -> Result<Json<Vec<PersonResponse>>, ApiError> {
    let path = persons_db(&state)?;

    let persons = tokio::task::spawn_blocking(move || -> Result<Vec<PersonResponse>, ApiError> {
        let store =
            PersonStore::open(&path).map_err(|error| ApiError::internal(error.to_string()))?;

        // P1.2: one query for all person→event links instead of one per person.
        let by_person = store
            .events_by_person()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        store
            .persons()
            .map_err(|error| ApiError::internal(error.to_string()))?
            .into_iter()
            .map(|person| {
                let events = by_person.get(&person.id).cloned().unwrap_or_default();
                Ok(PersonResponse {
                    person,
                    snapshots: events
                        .iter()
                        .map(|id| format!("/api/events/{id}/snapshot.jpg"))
                        .collect(),
                    events,
                })
            })
            .collect()
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(persons))
}

async fn person_handler(
    State(state): State<ApiState>,
    AxumPath(person_id): AxumPath<String>,
) -> Result<Json<PersonResponse>, ApiError> {
    let path = persons_db(&state)?;

    let response =
        tokio::task::spawn_blocking(move || -> Result<Option<PersonResponse>, ApiError> {
            let store =
                PersonStore::open(&path).map_err(|error| ApiError::internal(error.to_string()))?;
            let person = store
                .person(&person_id)
                .map_err(|error| ApiError::internal(error.to_string()))?;

            Ok(person.map(|person| {
                let events = store.event_ids(&person.id).unwrap_or_default();
                PersonResponse {
                    snapshots: events
                        .iter()
                        .map(|id| format!("/api/events/{id}/snapshot.jpg"))
                        .collect(),
                    person,
                    events,
                }
            }))
        })
        .await
        .map_err(|error| ApiError::internal(error.to_string()))??
        .ok_or_else(|| ApiError::not_found("person not found"))?;

    Ok(Json(response))
}

#[derive(Debug, Deserialize)]
struct PersonUpdateBody {
    name: Option<String>,
    known: Option<bool>,
}

async fn person_update_handler(
    State(state): State<ApiState>,
    AxumPath(person_id): AxumPath<String>,
    Json(body): Json<PersonUpdateBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = persons_db(&state)?;

    let updated = tokio::task::spawn_blocking(move || -> Result<bool, ApiError> {
        let store =
            PersonStore::open(&path).map_err(|error| ApiError::internal(error.to_string()))?;
        store
            .update(&person_id, body.name.as_deref(), body.known)
            .map_err(|error| ApiError::internal(error.to_string()))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    if !updated {
        return Err(ApiError::not_found("person not found"));
    }

    Ok(Json(serde_json::json!({"success": true})))
}

#[derive(Debug, Deserialize)]
struct PersonEventBody {
    event_id: String,
}

async fn person_delete_handler(
    State(state): State<ApiState>,
    AxumPath(person_id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = persons_db(&state)?;

    let deleted = tokio::task::spawn_blocking(move || -> Result<bool, ApiError> {
        let store =
            PersonStore::open(&path).map_err(|error| ApiError::internal(error.to_string()))?;
        store
            .delete(&person_id)
            .map_err(|error| ApiError::internal(error.to_string()))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    if !deleted {
        return Err(ApiError::not_found("person not found"));
    }

    Ok(Json(serde_json::json!({"success": true})))
}

async fn person_add_event_handler(
    State(state): State<ApiState>,
    AxumPath(person_id): AxumPath<String>,
    Json(body): Json<PersonEventBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = persons_db(&state)?;

    let added = tokio::task::spawn_blocking(move || -> Result<bool, ApiError> {
        let store =
            PersonStore::open(&path).map_err(|error| ApiError::internal(error.to_string()))?;
        store
            .add_event(&person_id, &body.event_id)
            .map_err(|error| ApiError::internal(error.to_string()))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    if !added {
        return Err(ApiError::not_found("person not found"));
    }

    Ok(Json(serde_json::json!({"success": true})))
}

async fn person_remove_event_handler(
    State(state): State<ApiState>,
    AxumPath((person_id, event_id)): AxumPath<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = persons_db(&state)?;

    let removed = tokio::task::spawn_blocking(move || -> Result<bool, ApiError> {
        let store =
            PersonStore::open(&path).map_err(|error| ApiError::internal(error.to_string()))?;
        store
            .remove_event(&person_id, &event_id)
            .map_err(|error| ApiError::internal(error.to_string()))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    if !removed {
        return Err(ApiError::not_found("link not found"));
    }

    Ok(Json(serde_json::json!({"success": true})))
}

/// M26.9: saved event filter presets stored as JSON in SQLite settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EventPreset {
    name: String,
    camera: Option<String>,
    labels: Vec<String>,
    after: Option<f64>,
    before: Option<f64>,
}

fn load_event_presets(db_path: &std::path::Path) -> Result<Vec<EventPreset>, ApiError> {
    let db = RecordDb::open(db_path)?;
    Ok(db
        .get_setting("event_presets")?
        .and_then(|s| serde_json::from_str::<Vec<EventPreset>>(&s).ok())
        .unwrap_or_default())
}

async fn event_presets_handler(
    State(state): State<ApiState>,
) -> Result<Json<Vec<EventPreset>>, ApiError> {
    let db_path = events_db(&state)?;
    let presets = tokio::task::spawn_blocking(move || load_event_presets(&db_path))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(presets))
}

async fn event_preset_create_handler(
    State(state): State<ApiState>,
    Json(preset): Json<EventPreset>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if preset.name.trim().is_empty() || preset.name.len() > 64 {
        return Err(ApiError::bad_request("invalid preset name"));
    }
    if let Some(camera) = &preset.camera {
        ensure_camera(&state, camera)?;
    }
    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let mut presets = load_event_presets(&db_path)?;
        presets.retain(|p| p.name != preset.name);
        presets.push(preset);
        let json =
            serde_json::to_string(&presets).map_err(|e| ApiError::internal(e.to_string()))?;
        RecordDb::open(&db_path)?.set_setting("event_presets", &json)?;
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(serde_json::json!({"success": true})))
}

async fn event_preset_delete_handler(
    State(state): State<ApiState>,
    AxumPath(name): AxumPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let db_path = events_db(&state)?;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let mut presets = load_event_presets(&db_path)?;
        presets.retain(|p| p.name != name);
        let json =
            serde_json::to_string(&presets).map_err(|e| ApiError::internal(e.to_string()))?;
        RecordDb::open(&db_path)?.set_setting("event_presets", &json)?;
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(serde_json::json!({"success": true})))
}

async fn events_handler(
    State(state): State<ApiState>,
    Query(params): Query<EventsParams>,
) -> Result<Json<Vec<EventResponse>>, ApiError> {
    if let Some(camera) = &params.camera {
        ensure_camera(&state, camera)?;
    }

    let db_path = events_db(&state)?;
    let allowed_labels: Option<Vec<String>> = params.labels.as_deref().map(|raw| {
        raw.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    });

    let events = tokio::task::spawn_blocking(move || -> Result<Vec<EventRow>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        let mut rows = db.events(&EventsQuery {
            camera: params.camera,
            label: params.label,
            sub_label: params.sub_label,
            plate: params.plate,
            after: params.after,
            before: params.before,
            limit: params.limit.map(|v| v.max(1000)),
            offset: params.offset,
        })?;
        if let Some(labels) = allowed_labels {
            rows.retain(|row| labels.iter().any(|l| l == &row.label));
        }
        Ok(rows)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(
        events.into_iter().map(EventResponse::from_row).collect(),
    ))
}

#[derive(Debug, Deserialize)]
struct SearchParams {
    q: String,
    limit: Option<usize>,
}

#[derive(Debug, Serialize)]
struct SearchHit {
    #[serde(flatten)]
    event: EventResponse,
    score: f32,
}

/// Semantic search: embed the query via the sidecar, rank stored event
/// embeddings by cosine similarity. Returns 503 when disabled/unavailable.
async fn events_search_handler(
    State(state): State<ApiState>,
    Query(params): Query<SearchParams>,
) -> Result<Json<Vec<SearchHit>>, ApiError> {
    let db_path = events_db(&state)?;
    let config = state.config_snapshot().semantic_search.clone();
    if !config.enabled || config.url.trim().is_empty() {
        return Err(ApiError::unavailable("semantic search is disabled"));
    }

    let query = params.q.trim().to_string();
    if query.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let limit = params.limit.unwrap_or(20).clamp(1, 100);
    let min_score = config.min_score;

    let hits = tokio::task::spawn_blocking(move || -> Result<Vec<SearchHit>, ApiError> {
        // P1.3: sidecar HTTP call is blocking — keep it off the tokio worker.
        let embedding = strazh_events::embed_text(&config, &query)
            .ok_or_else(|| ApiError::internal("failed to embed search query"))?;
        let db = RecordDb::open(&db_path)?;
        let similar = db.search_similar(&embedding, "semantic", limit)?;
        let mut results = Vec::new();
        for (id, score) in similar {
            if score < min_score {
                continue;
            }
            if let Some(row) = db.event(&id)? {
                results.push(SearchHit {
                    event: EventResponse::from_row(row),
                    score,
                });
            }
        }
        Ok(results)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(hits))
}

async fn event_handler(
    State(state): State<ApiState>,
    AxumPath(event_id): AxumPath<String>,
) -> Result<Json<EventResponse>, ApiError> {
    let db_path = events_db(&state)?;

    let event = tokio::task::spawn_blocking(move || -> Result<Option<EventRow>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.event(&event_id)?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??
    .ok_or_else(|| ApiError::not_found("event not found"))?;

    Ok(Json(EventResponse::from_row(event)))
}

async fn faces_handler(
    State(state): State<ApiState>,
) -> Result<Json<BTreeMap<String, Vec<String>>>, ApiError> {
    let path = state
        .face_db_path
        .clone()
        .ok_or_else(|| ApiError::unavailable("face library is not configured"))?;

    let faces =
        tokio::task::spawn_blocking(move || -> Result<BTreeMap<String, Vec<String>>, ApiError> {
            let library =
                FaceLibrary::open(&path).map_err(|error| ApiError::internal(error.to_string()))?;
            library
                .faces()
                .map_err(|error| ApiError::internal(error.to_string()))
        })
        .await
        .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(faces))
}

async fn sub_labels_handler(State(state): State<ApiState>) -> Result<Json<Vec<String>>, ApiError> {
    let db_path = events_db(&state)?;

    let labels = tokio::task::spawn_blocking(move || -> Result<Vec<String>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.sub_labels(None)?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    Ok(Json(labels))
}

#[derive(Debug, Deserialize)]
struct FalsePositiveBody {
    false_positive: bool,
}

async fn event_false_positive_handler(
    State(state): State<ApiState>,
    AxumPath(event_id): AxumPath<String>,
    Json(body): Json<FalsePositiveBody>,
) -> Result<Json<EventResponse>, ApiError> {
    let db_path = events_db(&state)?;

    let event = tokio::task::spawn_blocking(move || -> Result<Option<EventRow>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        db.set_event_false_positive(&event_id, body.false_positive)?;
        Ok(db.event(&event_id)?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??
    .ok_or_else(|| ApiError::not_found("event not found"))?;

    Ok(Json(EventResponse::from_row(event)))
}

async fn event_attributes_handler(
    State(state): State<ApiState>,
    AxumPath(event_id): AxumPath<String>,
    Json(attributes): Json<serde_json::Value>,
) -> Result<Json<EventResponse>, ApiError> {
    let db_path = events_db(&state)?;

    let event = tokio::task::spawn_blocking(move || -> Result<Option<EventRow>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        if !db.set_event_attributes(&event_id, &attributes)? {
            return Ok(None);
        }
        Ok(db.event(&event_id)?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??
    .ok_or_else(|| ApiError::not_found("event not found"))?;

    Ok(Json(EventResponse::from_row(event)))
}

#[derive(Debug, Deserialize)]
struct PlateBody {
    plate: Option<String>,
}

async fn event_plate_handler(
    State(state): State<ApiState>,
    AxumPath(event_id): AxumPath<String>,
    Json(body): Json<PlateBody>,
) -> Result<Json<EventResponse>, ApiError> {
    let db_path = events_db(&state)?;

    let event = tokio::task::spawn_blocking(move || -> Result<Option<EventRow>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        if db.event(&event_id)?.is_none() {
            return Ok(None);
        }
        match body.plate {
            Some(plate) => db.set_license_plate(&event_id, &plate)?,
            None => db.clear_license_plate(&event_id)?,
        }
        Ok(db.event(&event_id)?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??
    .ok_or_else(|| ApiError::not_found("event not found"))?;

    Ok(Json(EventResponse::from_row(event)))
}

async fn event_delete_handler(
    State(state): State<ApiState>,
    AxumPath(event_id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let db_path = events_db(&state)?;
    let persons_path = persons_db(&state)?;
    let id_for_task = event_id.clone();

    let deleted = tokio::task::spawn_blocking(move || -> Result<bool, ApiError> {
        let db = RecordDb::open(&db_path)?;
        let event = db.event(&id_for_task)?;
        let deleted = db.delete_event(&id_for_task)?;

        if deleted {
            if let Some(path) = event.and_then(|row| row.snapshot_path) {
                let _ = std::fs::remove_file(path);
            }
            // P1.4: remove person links for the deleted event.
            if let Ok(store) = strazh_record::PersonStore::open(&persons_path) {
                let _ = store.remove_event_links(&id_for_task);
            }
        }

        Ok(deleted)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    if !deleted {
        return Err(ApiError::not_found("event not found"));
    }

    state.events.publish(
        serde_json::json!({
            "type": "event",
            "kind": "delete",
            "id": event_id,
        })
        .to_string(),
    );

    Ok(Json(serde_json::json!({
        "success": true,
        "deleted": event_id,
    })))
}

async fn event_snapshot_handler(
    State(state): State<ApiState>,
    AxumPath(event_id): AxumPath<String>,
) -> Result<Response, ApiError> {
    let db_path = events_db(&state)?;

    let snapshot_path = tokio::task::spawn_blocking(move || -> Result<Option<String>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.event(&event_id)?.and_then(|event| event.snapshot_path))
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??
    .ok_or_else(|| ApiError::not_found("event snapshot not found"))?;

    let bytes = tokio::fs::read(&snapshot_path)
        .await
        .map_err(|_| ApiError::not_found("event snapshot not found"))?;

    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, max-age=60"),
        ],
        bytes,
    )
        .into_response())
}

fn build_clip(
    db_path: &std::path::Path,
    ffmpeg: &std::path::Path,
    camera: &str,
    start: f64,
    end: f64,
) -> Result<Vec<u8>, ApiError> {
    let db = RecordDb::open(db_path)?;

    let mut segments = load_segments(&db, camera, start, end, Some("main"))
        .map_err(|error| ApiError::internal(error.to_string()))?;

    if segments.is_empty() {
        segments = load_segments(&db, camera, start, end, Some("sub"))
            .map_err(|error| ApiError::internal(error.to_string()))?;
    }

    if segments.is_empty() {
        return Err(ApiError::not_found("no recordings in range"));
    }

    remux_clip(ffmpeg, &segments, start, end, &std::env::temp_dir())
        .map_err(|error| ApiError::internal(format!("clip export failed: {error}")))
}

/// Serve an MP4 with HTTP Range support (single `bytes=start-end` range).
/// Returns 206 Partial Content with correct `Content-Range`, or 416 on an
/// unsatisfiable range. `Accept-Ranges: bytes` is always advertised.
fn mp4_response_with_range(range: Option<&str>, bytes: Vec<u8>) -> Response {
    let total = bytes.len();
    let mut response = if let Some(range) = range.and_then(parse_byte_range) {
        let (raw_start, requested_end) = range;
        // P0.3: suffix range uses usize::MAX as a sentinel for the last bytes.
        let start = if raw_start == usize::MAX {
            total.saturating_sub(requested_end)
        } else {
            raw_start
        };
        let end = if raw_start == usize::MAX {
            total.saturating_sub(1)
        } else {
            requested_end
        };
        if total == 0 || start >= total || start > end {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{total}"))],
                Vec::new(),
            )
                .into_response();
        }
        let end = end.min(total - 1);
        let slice = bytes[start..=end].to_vec();
        let mut response = (StatusCode::PARTIAL_CONTENT, slice).into_response();
        response.headers_mut().insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{total}"))
                .unwrap_or_else(|_| HeaderValue::from_static("bytes 0-0/0")),
        );
        response
    } else {
        (StatusCode::OK, bytes).into_response()
    };
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    response
}

/// Parse a single-range `Range: bytes=...` header. Supports `a-b`, `a-`, `-n`.
fn parse_byte_range(value: &str) -> Option<(usize, usize)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None; // multi-range not supported; serve full body
    }
    let (start, end) = spec.split_once('-')?;
    if start.is_empty() {
        let suffix = end.parse::<usize>().ok()?;
        if suffix == 0 {
            return None;
        }
        // P0.3: `bytes=-n` means the LAST n bytes (RFC 7233). Use a sentinel
        // start of usize::MAX so the caller can compute total - n.
        return Some((usize::MAX, suffix));
    }
    let start = start.parse::<usize>().ok()?;
    let end = if end.is_empty() {
        usize::MAX
    } else {
        end.parse::<usize>().ok()?
    };
    Some((start, end))
}

async fn clip_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath((camera, start, end)): AxumPath<(String, f64, f64)>,
) -> Result<Response, ApiError> {
    ensure_camera(&state, &camera)?;

    if end <= start {
        return Err(ApiError::bad_request("end must be greater than start"));
    }

    let db_path = events_db(&state)?;
    let ffmpeg = state.ffmpeg.clone();

    let _permit = state
        .ffmpeg_semaphore
        .acquire()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let bytes =
        tokio::task::spawn_blocking(move || build_clip(&db_path, &ffmpeg, &camera, start, end))
            .await
            .map_err(|error| ApiError::internal(error.to_string()))??;

    let range = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    Ok(mp4_response_with_range(range.as_deref(), bytes))
}

/// M22.3: crop the detected object bounding box from the event snapshot.
async fn event_crop_handler(
    State(state): State<ApiState>,
    AxumPath(event_id): AxumPath<String>,
) -> Result<Response, ApiError> {
    let db_path = events_db(&state)?;
    let event = tokio::task::spawn_blocking(move || -> Result<Option<EventRow>, ApiError> {
        Ok(RecordDb::open(&db_path)?.event(&event_id)?)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??
    .ok_or_else(|| ApiError::not_found("event not found"))?;

    let snapshot = event
        .snapshot_path
        .ok_or_else(|| ApiError::not_found("event snapshot not found"))?;
    let data = event.data;
    let box_norm = data
        .get("box_norm")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            if arr.len() != 4 {
                return None;
            }
            let vals: Option<Vec<f32>> = arr.iter().map(|v| v.as_f64().map(|n| n as f32)).collect();
            vals.and_then(|v| v.try_into().ok())
                .filter(|v: &[f32; 4]| v.iter().all(|n| n.is_finite()))
        })
        .map(|v| {
            [
                v[0].clamp(0.0, 1.0),
                v[1].clamp(0.0, 1.0),
                v[2].clamp(v[0], 1.0),
                v[3].clamp(v[1], 1.0),
            ]
        })
        .unwrap_or([0.0, 0.0, 1.0, 1.0]);

    let padding = 0.05f32;
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiError> {
        let img = image::open(&snapshot)
            .map_err(|e| ApiError::not_found(format!("snapshot unavailable: {e}")))?;
        let (w, h) = (img.width(), img.height());
        let x1 = ((box_norm[0] - padding).max(0.0) * w as f32).floor() as u32;
        let y1 = ((box_norm[1] - padding).max(0.0) * h as f32).floor() as u32;
        let x2 = ((box_norm[2] + padding).min(1.0) * w as f32).ceil() as u32;
        let y2 = ((box_norm[3] + padding).min(1.0) * h as f32).ceil() as u32;
        let cw = x2.saturating_sub(x1).max(1).min(w - x1.min(w - 1));
        let ch = y2.saturating_sub(y1).max(1).min(h - y1.min(h - 1));
        let cropped = img.crop_imm(x1.min(w - 1), y1.min(h - 1), cw, ch);
        let mut out = std::io::Cursor::new(Vec::new());
        cropped
            .write_to(&mut out, image::ImageFormat::Jpeg)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(out.into_inner())
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, max-age=60"),
        ],
        bytes,
    )
        .into_response())
}

async fn event_clip_handler(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(event_id): AxumPath<String>,
) -> Result<Response, ApiError> {
    let db_path = events_db(&state)?;
    let ffmpeg = state.ffmpeg.clone();

    let _permit = state
        .ffmpeg_semaphore
        .acquire()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let event = tokio::task::spawn_blocking(move || -> Result<Option<EventRow>, ApiError> {
        let db = RecordDb::open(&db_path)?;
        Ok(db.event(&event_id)?)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??
    .ok_or_else(|| ApiError::not_found("event not found"))?;

    let start = event.start_time;
    let end = event.end_time.unwrap_or(start + 10.0).max(start + 0.5);
    let camera = event.camera;
    let db_path = events_db(&state)?;

    let bytes =
        tokio::task::spawn_blocking(move || build_clip(&db_path, &ffmpeg, &camera, start, end))
            .await
            .map_err(|error| ApiError::internal(error.to_string()))??;

    let range = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    Ok(mp4_response_with_range(range.as_deref(), bytes))
}

/// Download a ZIP archive with one MP4 per selected camera for a time range.
/// Maximum 9 cameras (3×3 grid) and 2 GB total to protect the host.
async fn vod_download_handler(
    State(state): State<ApiState>,
    Query(params): Query<VodDownloadParams>,
) -> Result<Response, ApiError> {
    const MAX_CAMERAS: usize = 9;
    const MAX_TOTAL_BYTES: usize = 2 * 1024 * 1024 * 1024;

    let cameras: Vec<String> = params
        .cameras
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();
    if cameras.is_empty() {
        return Err(ApiError::bad_request("no cameras selected"));
    }
    if cameras.len() > MAX_CAMERAS {
        return Err(ApiError::bad_request("at most 9 cameras can be downloaded"));
    }
    for camera in &cameras {
        ensure_camera(&state, camera)?;
    }
    if params.end <= params.start {
        return Err(ApiError::bad_request("end must be greater than start"));
    }

    let db_path = events_db(&state)?;
    let ffmpeg = state.ffmpeg.clone();
    let (start, end) = (params.start, params.end);

    let _permit = state
        .ffmpeg_semaphore
        .acquire()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiError> {
        let mut buffer = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .compression_level(Some(4));
            let mut total = 0usize;

            for camera in cameras {
                let clip = match build_clip(&db_path, &ffmpeg, &camera, start, end) {
                    Ok(clip) => clip,
                    Err(error) if error.status == StatusCode::NOT_FOUND => continue, // no recording — skip camera
                    Err(error) => return Err(error),
                };
                total = total.saturating_add(clip.len());
                if total > MAX_TOTAL_BYTES {
                    return Err(ApiError::bad_request("requested clips exceed 2 GB"));
                }
                let name = format!(
                    "{}_{}_{}.mp4",
                    sanitize_camera(&camera),
                    start as i64,
                    end as i64
                );
                zip.start_file(name, options)
                    .map_err(|error| ApiError::internal(error.to_string()))?;
                std::io::Write::write_all(&mut zip, &clip)
                    .map_err(|error| ApiError::internal(error.to_string()))?;
            }
            zip.finish()
                .map_err(|error| ApiError::internal(error.to_string()))?;
        }
        Ok(buffer.into_inner())
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    let filename = format!("strazh_{}_{}.zip", start as i64, end as i64);
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            ),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
                    .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
            ),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
struct VodDownloadParams {
    cameras: String,
    start: f64,
    end: f64,
}

/// Proxy go2rtc HLS and rewrite relative playlist URLs so hls.js resolves
/// them against our origin. `/api/live/<cam>/master.m3u8` fetches go2rtc's
/// `/api/stream.m3u8?src=<cam>`; other paths are forwarded under `/api/`.
async fn live_proxy_handler(
    State(state): State<ApiState>,
    AxumPath((camera, path)): AxumPath<(String, String)>,
    Query(query): Query<std::collections::BTreeMap<String, String>>,
) -> Result<Response, ApiError> {
    ensure_camera(&state, &camera)?;
    let base = state
        .live_url
        .as_ref()
        .ok_or_else(|| ApiError::unavailable("live URL is not configured"))?
        .trim_end_matches('/')
        .to_string();

    // S-P1.6: restrict upstream go2rtc API exposure to HLS paths only.
    if path != "master.m3u8"
        && !path.starts_with("hls/")
        && !path.ends_with(".m3u8")
        && !path.ends_with(".ts")
        && !path.ends_with(".mp4")
        && !path.ends_with(".m4s")
    {
        return Err(ApiError::bad_request("unsupported live path"));
    }
    let (upstream, prefix) = if path == "master.m3u8" {
        (
            format!("{base}/api/stream.m3u8?src={camera}"),
            format!("/api/live/{camera}/hls"),
        )
    } else {
        // P2.2: percent-encode query values so '&'/'=' inside a value are not
        // reinterpreted as separate parameters by the upstream.
        fn urlencode(value: &str) -> String {
            value
                .bytes()
                .map(|byte| match byte {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                        (byte as char).to_string()
                    }
                    other => format!("%{other:02X}"),
                })
                .collect()
        }
        let query_string = query
            .iter()
            .map(|(key, value)| format!("{}={}", urlencode(key), urlencode(value)))
            .collect::<Vec<_>>()
            .join("&");
        let separator = if query_string.is_empty() { "" } else { "?" };
        (
            format!("{base}/api/{path}{separator}{query_string}"),
            format!("/api/live/{camera}/hls"),
        )
    };

    let is_playlist = path.ends_with(".m3u8");
    let body = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiError> {
        let response = ureq::get(&upstream)
            .timeout(std::time::Duration::from_secs(10))
            .call()
            .map_err(|error| ApiError::internal(format!("live upstream: {error}")))?;
        use std::io::Read;
        // M24.3: cap upstream segment size to avoid unbounded memory use.
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(32 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| ApiError::internal(format!("live body: {error}")))?;
        if bytes.len() > 32 * 1024 * 1024 {
            return Err(ApiError::bad_request("live segment exceeds 32 MiB"));
        }
        Ok(bytes)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))??;

    let content_type = if is_playlist {
        "application/vnd.apple.mpegurl"
    } else {
        "video/mp2t"
    };
    // Rewrite relative references in playlists (text) to our proxy prefix.
    // Segments are binary MPEG-TS and must be passed through byte-for-byte.
    let rewritten = if is_playlist {
        let text = String::from_utf8_lossy(&body).to_string();
        rewrite_hls_relative(&text, &prefix).into_bytes()
    } else {
        body
    };

    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        rewritten,
    )
        .into_response())
}

/// Rewrite relative HLS playlist/segment lines to absolute proxy paths.
fn rewrite_hls_relative(playlist: &str, prefix: &str) -> String {
    playlist
        .lines()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return line.to_string();
            }
            if trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.starts_with('/')
            {
                return line.to_string();
            }
            // Relative: master -> "hls/playlist.m3u8?id=..." becomes
            // "<prefix>/hls/playlist.m3u8?id=..."; variant -> "segment.ts?..."
            // becomes "<prefix>/segment.ts?..." (prefix already includes /hls).
            let rest = trimmed.strip_prefix("hls/").unwrap_or(trimmed);
            format!("{prefix}/{rest}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_safe_vod_file(name: &str) -> bool {
    if name == "master.m3u8" || name == "index.m3u8" || name == "init.mp4" {
        return true;
    }

    name.strip_prefix("seg_")
        .and_then(|rest| rest.strip_suffix(".m4s"))
        .map(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or(false)
}

fn vod_root(state: &ApiState) -> PathBuf {
    state
        .vod_dir
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join("strazh-vod"))
}

fn vod_dir_for(root: &std::path::Path, camera: &str, start: f64, end: f64) -> PathBuf {
    root.join(sanitize_camera(camera))
        .join(format!("{start:.3}-{end:.3}"))
}

async fn vod_file_handler(
    State(state): State<ApiState>,
    AxumPath((camera, start, end, file)): AxumPath<(String, f64, f64, String)>,
) -> Result<Response, ApiError> {
    ensure_camera(&state, &camera)?;

    if end <= start {
        return Err(ApiError::bad_request("end must be greater than start"));
    }

    if !is_safe_vod_file(&file) {
        return Err(ApiError::bad_request("unsupported VOD file"));
    }

    let dir = vod_dir_for(&vod_root(&state), &camera, start, end);

    if file == "master.m3u8" {
        let db_path = events_db(&state)?;
        let ffmpeg = state.ffmpeg.clone();
        let camera_for_task = camera.clone();
        let dir_for_task = dir.clone();

        let _permit = state
            .ffmpeg_semaphore
            .acquire()
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        tokio::task::spawn_blocking(move || {
            if dir_for_task.join("index.m3u8").exists() {
                return Ok::<(), ApiError>(());
            }

            let db = RecordDb::open(&db_path)?;
            let mut segments = load_segments(&db, &camera_for_task, start, end, Some("main"))
                .map_err(|error| ApiError::internal(error.to_string()))?;

            if segments.is_empty() {
                segments = load_segments(&db, &camera_for_task, start, end, Some("sub"))
                    .map_err(|error| ApiError::internal(error.to_string()))?;
            }

            if segments.is_empty() {
                return Err(ApiError::not_found("no recordings in range"));
            }

            export_hls(
                &ffmpeg,
                &segments,
                &dir_for_task,
                6.0,
                &std::env::temp_dir(),
            )
            .map_err(|error| ApiError::internal(format!("hls export failed: {error}")))?;

            Ok(())
        })
        .await
        .map_err(|error| ApiError::internal(error.to_string()))??;

        let bytes = tokio::fs::read(dir.join("index.m3u8"))
            .await
            .map_err(|_| ApiError::not_found("vod playlist not found"))?;

        return Ok((
            [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
            bytes,
        )
            .into_response());
    }

    let bytes = tokio::fs::read(dir.join(&file))
        .await
        .map_err(|_| ApiError::not_found("vod segment not found"))?;

    let content_type = if file.ends_with(".m3u8") {
        "application/vnd.apple.mpegurl"
    } else {
        "video/mp4"
    };

    Ok(([(header::CONTENT_TYPE, content_type)], bytes).into_response())
}

async fn ws_handler(State(state): State<ApiState>, ws: WebSocketUpgrade) -> Response {
    // Subscribe before the handshake completes so no early event is lost.
    let receiver = state.events.subscribe();
    ws.on_upgrade(move |socket| ws_loop(socket, receiver))
}

async fn ws_loop(mut socket: WebSocket, mut receiver: broadcast::Receiver<String>) {
    loop {
        tokio::select! {
            message = receiver.recv() => match message {
                Ok(text) => {
                    if socket.send(Message::Text(text)).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "websocket client lagged");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                Some(Ok(Message::Ping(payload))) => {
                    if socket.send(Message::Pong(payload)).await.is_err() {
                        break;
                    }
                }
                Some(Ok(_)) => {}
            },
        }
    }
}

/// Serve until the future is cancelled.
pub async fn serve(state: ApiState, addr: SocketAddr) -> std::io::Result<()> {
    // M26.1: fail closed before binding if the OS CSPRNG is unavailable.
    session::ensure_entropy().map_err(std::io::Error::other)?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "api listening");
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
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
    use futures_util::StreamExt;
    use http_body_util::BodyExt;
    use strazh_record::{NewRecording, PreviewConfig, PreviewWriter};
    use tower::ServiceExt;

    fn test_state() -> ApiState {
        let yaml = "cameras:\n  cam:\n    ffmpeg:\n      inputs:\n        - path: /tmp/x.mp4\n";
        let config = NvrConfig::from_yaml_str(yaml).unwrap();
        ApiState::new(config, yaml)
    }

    fn auth_state() -> ApiState {
        let yaml = "cameras:\n  cam:\n    ffmpeg:\n      inputs:\n        - path: /tmp/x.mp4\n";
        let mut config = NvrConfig::from_yaml_str(yaml).unwrap();
        config.auth.enabled = true;
        config.auth.user = "admin".into();
        config.auth.password = "secret".into();
        config.auth.token = "tok".into();
        ApiState::new(config, yaml)
    }

    #[tokio::test]
    async fn request_id_echoed_and_generated() {
        let app = router(test_state());
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/version")
                    .header("x-request-id", "abc-123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.headers().get("x-request-id").unwrap(), "abc-123");
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/version")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.headers().get("x-request-id").unwrap().len(), 64);
    }

    #[tokio::test]
    async fn security_headers_present() {
        let app = router(test_state());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/version")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response
            .headers()
            .contains_key(header::CONTENT_SECURITY_POLICY));
        assert_eq!(
            response
                .headers()
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .unwrap(),
            "nosniff"
        );
        assert_eq!(
            response.headers().get(header::X_FRAME_OPTIONS).unwrap(),
            "DENY"
        );
        assert_eq!(
            response.headers().get(header::REFERRER_POLICY).unwrap(),
            "strict-origin-when-cross-origin"
        );
    }

    #[tokio::test]
    async fn oversized_body_rejected() {
        let app = router(test_state());
        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(vec![b'x'; 17 * 1024 * 1024]))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn healthcheck_endpoints_are_public_with_auth_enabled() {
        // P0.2: Docker HEALTHCHECK hits /api/version without credentials.
        for path in ["/api/version", "/status"] {
            let response = router(auth_state())
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "path {path}");
        }
    }

    #[tokio::test]
    async fn auth_disabled_by_default() {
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
    }

    #[tokio::test]
    async fn auth_requires_credentials() {
        let response = router(auth_state())
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn login_cookie_grants_access_and_logout_revokes() {
        let mut state = auth_state();
        state.db_path =
            Some(std::env::temp_dir().join(format!("strazh-login-{}.db", std::process::id())));
        let _ = std::fs::remove_file(state.db_path.as_ref().unwrap());
        // Session endpoint is public and reports auth state.
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/auth/session")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["auth_required"], true);
        assert_eq!(json["authenticated"], false);

        // Wrong password is rejected.
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"user":"admin","password":"wrong"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        // Correct credentials issue a session cookie.
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"user":"admin","password":"secret"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        assert!(cookie.starts_with("strazh_session="));
        let body = body_string(response).await;
        let csrf: String = serde_json::from_str::<serde_json::Value>(&body).unwrap()["csrf_token"]
            .as_str()
            .unwrap()
            .to_string();

        // Cookie grants access to protected API.
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        // Logout revokes the session.
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/logout")
                    .header("cookie", &cookie)
                    .header("x-csrf-token", &csrf)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let _ = std::fs::remove_file(format!("strazh-login-{}.db", std::process::id()));
    }

    #[tokio::test]
    async fn auth_accepts_bearer_token() {
        let response = router(auth_state())
            .oneshot(
                Request::builder()
                    .uri("/api/version")
                    .header("authorization", "Bearer tok")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn auth_accepts_basic_credentials() {
        let encoded =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "admin:secret");
        let response = router(auth_state())
            .oneshot(
                Request::builder()
                    .uri("/api/config")
                    .header("authorization", format!("Basic {encoded}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn auth_rejects_wrong_basic_password() {
        let encoded =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "admin:wrong");
        let response = router(auth_state())
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .header("authorization", format!("Basic {encoded}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn auth_protects_mutating_config_endpoint() {
        let response = router(auth_state())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/config")
                    .header("content-type", "text/yaml")
                    .body(Body::from("cameras: {}\n"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn csrf_rejects_cross_origin_mutation() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/config")
                    .header("host", "strazh.local")
                    .header("origin", "https://evil.example")
                    .header("content-type", "text/yaml")
                    .body(Body::from("cameras: {}\n"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn csrf_allows_same_origin_mutation() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/config")
                    .header("host", "strazh.local")
                    .header("origin", "https://strazh.local")
                    .header("content-type", "text/yaml")
                    .body(Body::from("cameras: {}\n"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(response.status(), StatusCode::FORBIDDEN);
    }

    async fn body_string(response: Response) -> String {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[test]
    fn rewrite_hls_relative_paths() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nhls/playlist.m3u8?id=abc\n";
        let out = rewrite_hls_relative(master, "/api/live/cam1/hls");
        assert!(out.contains("/api/live/cam1/hls/playlist.m3u8?id=abc"));

        let variant = "#EXTM3U\n#EXTINF:0.5,\nsegment.ts?id=x&n=0\n";
        let out = rewrite_hls_relative(variant, "/api/live/cam1/hls");
        assert!(out.contains("/api/live/cam1/hls/segment.ts?id=x&n=0"));
    }

    #[test]
    fn parse_byte_range_cases() {
        assert_eq!(parse_byte_range("bytes=0-9"), Some((0, 9)));
        assert_eq!(parse_byte_range("bytes=10-"), Some((10, usize::MAX)));
        assert_eq!(parse_byte_range("bytes=-5"), Some((usize::MAX, 5)));
        assert_eq!(parse_byte_range("bytes=0-1,3-4"), None);
        assert_eq!(parse_byte_range("items=0-9"), None);
    }

    #[tokio::test]
    async fn mp4_range_returns_partial_content() {
        let bytes = b"0123456789".to_vec();
        let response = mp4_response_with_range(Some("bytes=2-5"), bytes);
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 2-5/10"
        );
        assert_eq!(
            response.headers().get(header::ACCEPT_RANGES).unwrap(),
            "bytes"
        );
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(&body[..], b"2345");
    }

    #[tokio::test]
    async fn mp4_suffix_range_returns_last_bytes() {
        let response = mp4_response_with_range(Some("bytes=-4"), b"0123456789".to_vec());
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 6-9/10"
        );
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(&body[..], b"6789");
    }

    #[tokio::test]
    async fn mp4_suffix_larger_than_body_returns_all() {
        let response = mp4_response_with_range(Some("bytes=-100"), b"abc".to_vec());
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(&body[..], b"abc");
    }

    #[tokio::test]
    async fn mp4_unsatisfiable_range_returns_416() {
        let response = mp4_response_with_range(Some("bytes=20-30"), b"short".to_vec());
        assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            response.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes */5"
        );
    }

    #[tokio::test]
    async fn mp4_without_range_returns_full_body() {
        let response = mp4_response_with_range(None, b"abcdef".to_vec());
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::ACCEPT_RANGES).unwrap(),
            "bytes"
        );
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(&body[..], b"abcdef");
    }

    #[tokio::test]
    async fn vod_download_rejects_no_cameras() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/vod/download?cameras=&start=100&end=110")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn vod_download_rejects_more_than_nine_cameras() {
        let cameras = (0..10)
            .map(|n| format!("cam{n}"))
            .collect::<Vec<_>>()
            .join(",");
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/vod/download?cameras={cameras}&start=100&end=110"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn vod_download_rejects_bad_range() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/vod/download?cameras=cam&start=110&end=100")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn retention_cameras_roundtrip() {
        let mut state = test_state();
        state.db_path = Some(std::env::temp_dir().join(format!(
            "strazh-retention-cameras-{}.db",
            std::process::id()
        )));
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/retention/cameras")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"days":{"cam":1}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/settings/retention/cameras")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["days"]["cam"], 1);
        assert_eq!(json["source"], "database");
    }

    #[tokio::test]
    async fn camera_state_roundtrip_and_effect() {
        let mut state = test_state();
        state.db_path = Some(
            std::env::temp_dir().join(format!("strazh-camera-state-{}.db", std::process::id())),
        );
        let _ = std::fs::remove_file(state.db_path.as_ref().unwrap());

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/camera-state")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"disabled":["cam"],"deleted":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        // /api/cameras now marks cam disabled.
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/cameras")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json[0]["enabled"], false);

        // Unknown camera rejected.
        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/camera-state")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"disabled":["bogus"],"deleted":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let _ = std::fs::remove_file(format!("strazh-camera-state-{}.db", std::process::id()));
    }

    #[tokio::test]
    async fn camera_names_roundtrip_and_validation() {
        let mut state = test_state();
        state.db_path = Some(
            std::env::temp_dir().join(format!("strazh-camera-names-{}.db", std::process::id())),
        );
        let _ = std::fs::remove_file(state.db_path.as_ref().unwrap());

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/camera-names")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"names":{"cam":"Новое имя"}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/settings/camera-names")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["names"]["cam"], "Новое имя");

        // Unknown camera rejected.
        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/camera-names")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"names":{"bogus":"x"}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let _ = std::fs::remove_file(format!("strazh-camera-names-{}.db", std::process::id()));
    }

    #[tokio::test]
    async fn camera_groups_fall_back_to_yaml_config() {
        let yaml = "camera_groups:\n  groups:\n    - Подъезды\ncameras:\n  cam:\n    friendly_name: Вход\n    group: Подъезды\n    input: /tmp/x.mp4\n";
        let config = NvrConfig::from_yaml_str(yaml).unwrap();
        assert_eq!(config.camera_groups.groups, vec!["Подъезды"]);
        assert_eq!(config.cameras["cam"].group, "Подъезды");
        let groups = super::CameraGroups::effective(&config, None);
        assert_eq!(groups.groups, vec!["Подъезды"]);
        assert_eq!(
            groups.camera_groups.get("cam").map(String::as_str),
            Some("Подъезды")
        );
    }

    #[tokio::test]
    async fn camera_groups_roundtrip_and_validation() {
        let mut state = test_state();
        state.db_path = Some(
            std::env::temp_dir().join(format!("strazh-camera-groups-{}.db", std::process::id())),
        );
        let _ = std::fs::remove_file(state.db_path.as_ref().unwrap());

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/camera-groups")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"groups":["Подъезды","Парковка"],"camera_groups":{"cam":"Подъезды"}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/settings/camera-groups")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["groups"][0], "Подъезды");
        assert_eq!(json["camera_groups"]["cam"], "Подъезды");

        // Unknown group is rejected.
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/camera-groups")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"groups":[],"camera_groups":{"cam":"bogus"}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        // Duplicate group is rejected.
        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/camera-groups")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"groups":["A","A"],"camera_groups":{}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let _ = std::fs::remove_file(format!("strazh-camera-groups-{}.db", std::process::id()));
    }

    #[tokio::test]
    async fn camera_order_roundtrip_and_validation() {
        let mut state = test_state();
        state.db_path = Some(
            std::env::temp_dir().join(format!("strazh-camera-order-{}.db", std::process::id())),
        );
        let _ = std::fs::remove_file(state.db_path.as_ref().unwrap());

        // PUT a valid order.
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/camera-order")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"cameras":["cam"]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        // GET returns the stored order.
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/settings/camera-order")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["cameras"][0], "cam");
        assert_eq!(json["source"], "database");
        assert_eq!(json["all"][0], "cam");

        // Unknown camera is rejected.
        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/camera-order")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"cameras":["bogus"]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let _ = std::fs::remove_file(format!("strazh-camera-order-{}.db", std::process::id()));
    }

    #[tokio::test]
    async fn record_cameras_settings_roundtrip() {
        let mut state = test_state();
        state.db_path = Some(
            std::env::temp_dir().join(format!("strazh-record-settings-{}.db", std::process::id())),
        );
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/record-cameras")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"cameras":["cam"]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/settings/record-cameras")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["cameras"][0], "cam");
        assert_eq!(json["source"], "database");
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
        assert_eq!(json["service"], "strazh");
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
        let body = body_string(response).await;
        // P0.1: body is valid YAML parsed from the config (re-serialized).
        assert!(serde_yaml::from_str::<serde_yaml::Value>(&body).is_ok());
        assert!(!body.is_empty());
        assert!(!expected.is_empty());
    }

    #[test]
    fn config_redacts_secret_keys() {
        let yaml = "mqtt:\n  password: super-secret\nauth:\n  token: abc123\n  user: admin\ntelegram:\n  bot_token: 123:XYZ\n";
        let redacted = redact_config_yaml(yaml);
        assert!(!redacted.contains("super-secret"));
        assert!(!redacted.contains("abc123"));
        assert!(!redacted.contains("123:XYZ"));
        assert!(redacted.contains("admin")); // non-secret stays
        assert!(redacted.contains("********"));

        // P0.1: saving a redacted YAML must restore the original secrets.
        let restored = merge_redacted_secrets(&redacted, yaml);
        assert!(restored.contains("super-secret"));
        assert!(restored.contains("abc123"));
        assert!(restored.contains("123:XYZ"));
        assert!(!restored.contains("********"));
    }

    fn temp_config_path(name: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("strazh-config-{}-{}.yml", std::process::id(), name));
        let _ = std::fs::remove_file(&path);
        std::fs::write(
            &path,
            "cameras:\n  cam:\n    ffmpeg:\n      inputs:\n        - path: /tmp/x.mp4\n",
        )
        .unwrap();
        path
    }

    #[tokio::test]
    async fn config_update_saves_with_backup() {
        let path = temp_config_path("save");
        let yaml = "cameras:\n  cam:\n    ffmpeg:\n      inputs:\n        - path: /tmp/y.mp4\n";
        let mut state = test_state();
        state.config_path = Some(path.clone());

        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/config")
                    .header("Content-Type", "text/yaml")
                    .body(Body::from(yaml.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["success"], true);
        assert!(json["backup"].as_str().unwrap().contains("bak-"));
        let saved: serde_yaml::Value =
            serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let expected: serde_yaml::Value = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(saved, expected); // P0.1: re-serialization may change indentation
                                     // Clean up the config and its backup.
        let _ = std::fs::remove_file(&path);
        for entry in std::fs::read_dir(std::env::temp_dir()).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(&format!(
                "strazh-config-{}-save.yml.bak-",
                std::process::id()
            )) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    #[tokio::test]
    async fn config_update_rejects_invalid_yaml() {
        let path = temp_config_path("invalid");
        let mut state = test_state();
        state.config_path = Some(path.clone());
        let original = std::fs::read_to_string(&path).unwrap();

        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/config")
                    .header("Content-Type", "text/yaml")
                    .body(Body::from("cameras: [not a map\n".to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn config_update_requires_path() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/config")
                    .header("Content-Type", "text/yaml")
                    .body(Body::from("cameras: {}\n"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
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
    async fn pwa_assets_are_served() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/manifest.webmanifest")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/manifest+json"
        );
        let body = body_string(response).await;
        assert!(body.contains("\"name\": \"Strazh NVR\""));

        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/sw.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/javascript; charset=utf-8"
        );
        let body = body_string(response).await;
        assert!(body.contains("service worker"));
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

    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn temp_root() -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let seq = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "strazh-api-{}-{}-{}",
            std::process::id(),
            unique,
            seq
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn recording(start: f64, hour: &str) -> NewRecording {
        NewRecording {
            camera: "cam".into(),
            path: format!("/rec/{start}.mp4"),
            start_time: start,
            end_time: start + 10.0,
            duration: 10.0,
            motion: 1,
            objects: 0,
            stream_type: "main".into(),
            local_date: "2026-12-05".into(),
            local_hour: hour.into(),
        }
    }

    #[tokio::test]
    async fn timeline_and_review() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        let db = RecordDb::open(&db_path).unwrap();
        db.upsert_event(&EventRow {
            id: "evt".into(),
            camera: "cam".into(),
            label: "person".into(),
            sub_label: None,
            start_time: 1000.0,
            end_time: None,
            false_positive: None,
            zones: Vec::new(),
            entered_zones: Vec::new(),
            has_clip: false,
            has_snapshot: false,
            snapshot_path: None,
            recognized_license_plate: None,
            data: serde_json::json!({}),
        })
        .unwrap();

        let mut state = test_state();
        state.db_path = Some(db_path);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/events/evt/review")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"status":"alert","note":"checked"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/timeline?status=alert")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 1);
        assert_eq!(json[0]["review_status"], "alert");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn persons_api_lists_and_corrects() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        let store = PersonStore::open(&db_path).unwrap();
        let (id, _) = store.link_event("e1", &[1.0, 0.0, 0.0], 0.2).unwrap();

        let mut state = test_state();
        state.persons_db_path = Some(db_path);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/persons")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 1);
        assert_eq!(json[0]["name"], "Unknown 1");

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/persons/{id}"))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"name":"Иван","known":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/persons/{id}/events"))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"event_id":"e2"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/persons/{id}/events/e1"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/persons/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn bulk_event_operations() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        let db = RecordDb::open(&db_path).unwrap();
        for id in ["a", "b", "c"] {
            db.upsert_event(&EventRow {
                id: id.into(),
                camera: "cam".into(),
                label: "person".into(),
                sub_label: None,
                start_time: 1000.0,
                end_time: None,
                false_positive: None,
                zones: Vec::new(),
                entered_zones: Vec::new(),
                has_clip: false,
                has_snapshot: false,
                snapshot_path: None,
                recognized_license_plate: None,
                data: serde_json::json!({}),
            })
            .unwrap();
        }

        let mut state = test_state();
        state.db_path = Some(db_path);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/events/bulk/false_positive")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"ids":["a","b"],"false_positive":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["updated"], 2);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/events/bulk/delete")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"ids":["a","b"]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["deleted"], 2);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/events?limit=1&offset=0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn events_summary_endpoint() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        let db = RecordDb::open(&db_path).unwrap();
        db.upsert_event(&EventRow {
            id: "evt".into(),
            camera: "cam".into(),
            label: "person".into(),
            sub_label: None,
            start_time: 1000.0,
            end_time: None,
            false_positive: None,
            zones: Vec::new(),
            entered_zones: Vec::new(),
            has_clip: false,
            has_snapshot: false,
            snapshot_path: None,
            recognized_license_plate: None,
            data: serde_json::json!({}),
        })
        .unwrap();

        let mut state = test_state();
        state.db_path = Some(db_path);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/events/summary?camera=cam")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["labels"][0]["label"], "person");
        assert_eq!(json["labels"][0]["count"], 1);
        assert_eq!(json["days"][0]["count"], 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn event_can_be_deleted() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        let db = RecordDb::open(&db_path).unwrap();
        db.upsert_event(&EventRow {
            id: "evt".into(),
            camera: "cam".into(),
            label: "person".into(),
            sub_label: None,
            start_time: 1000.0,
            end_time: Some(1010.0),
            false_positive: None,
            zones: Vec::new(),
            entered_zones: Vec::new(),
            has_clip: false,
            has_snapshot: false,
            snapshot_path: None,
            recognized_license_plate: None,
            data: serde_json::json!({}),
        })
        .unwrap();

        let mut state = test_state();
        state.db_path = Some(db_path);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/events/evt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["success"], true);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/events/evt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn event_false_positive_can_be_updated() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        let db = RecordDb::open(&db_path).unwrap();
        db.upsert_event(&EventRow {
            id: "evt".into(),
            camera: "cam".into(),
            label: "person".into(),
            sub_label: None,
            start_time: 1000.0,
            end_time: Some(1010.0),
            false_positive: None,
            zones: Vec::new(),
            entered_zones: Vec::new(),
            has_clip: false,
            has_snapshot: false,
            snapshot_path: None,
            recognized_license_plate: None,
            data: serde_json::json!({}),
        })
        .unwrap();

        let mut state = test_state();
        state.db_path = Some(db_path);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/events/evt/false_positive")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"false_positive":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["false_positive"], true);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn event_plate_can_be_set_and_filtered() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        let db = RecordDb::open(&db_path).unwrap();
        db.upsert_event(&EventRow {
            id: "evt".into(),
            camera: "cam".into(),
            label: "car".into(),
            sub_label: None,
            start_time: 1000.0,
            end_time: Some(1010.0),
            false_positive: None,
            zones: Vec::new(),
            entered_zones: Vec::new(),
            has_clip: false,
            has_snapshot: false,
            snapshot_path: None,
            recognized_license_plate: None,
            data: serde_json::json!({}),
        })
        .unwrap();

        let mut state = test_state();
        state.db_path = Some(db_path.clone());

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/events/evt/plate")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"plate":"A123BC777"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["recognized_license_plate"], "A123BC777");

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/events?plate=A123BC777")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 1);
        assert_eq!(json[0]["recognized_license_plate"], "A123BC777");

        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/events/evt/plate")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"plate":null}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert!(json["recognized_license_plate"].is_null());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn recordings_summary_groups_hours() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        let db = RecordDb::open(&db_path).unwrap();
        db.insert_recording(&recording(100.0, "03")).unwrap();
        db.insert_recording(&recording(110.0, "03")).unwrap();
        db.insert_recording(&recording(3700.0, "04")).unwrap();

        let mut state = test_state();
        state.db_path = Some(db_path);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/cam/recordings/summary")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json[0]["day"], "2026-12-05");
        assert_eq!(json[0]["hours"].as_array().unwrap().len(), 2);
        assert_eq!(json[0]["hours"][1]["hour"], "03");
        assert_eq!(json[0]["hours"][1]["duration"], 20);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn recording_snapshot_is_404_without_recording() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        RecordDb::open(&db_path).unwrap();

        let mut state = test_state();
        state.db_path = Some(db_path);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/cam/recordings/100.0/snapshot.jpg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn preview_frames_are_listed_and_served() {
        let root = temp_root();
        let writer = PreviewWriter::new(
            &root,
            "cam",
            PreviewConfig {
                fps: 1.0,
                width: 0,
                quality: 80,
                retention_hours: 1,
            },
        );
        writer.write_rgb(1000.0, &[64u8; 2 * 2 * 3], 2, 2).unwrap();

        let mut state = test_state();
        state.preview_dir = Some(root.clone());

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/preview/cam/start/900/end/1100/frames")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 1);
        assert_eq!(json[0]["time"], 1000.0);
        assert_eq!(json[0]["frame"], "/api/preview/cam/1000.000.jpg");

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/preview/cam/1000.000.jpg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/jpeg");
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert!(!bytes.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn events_are_listed_and_served() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        let snapshot_path = root.join("snap.jpg");
        std::fs::write(&snapshot_path, b"jpegdata").unwrap();

        let db = RecordDb::open(&db_path).unwrap();
        db.upsert_event(&EventRow {
            id: "evt".into(),
            camera: "cam".into(),
            label: "person".into(),
            sub_label: None,
            start_time: 1000.0,
            end_time: Some(1010.0),
            false_positive: None,
            zones: vec!["yard".into()],
            entered_zones: vec!["yard".into()],
            has_clip: false,
            has_snapshot: true,
            snapshot_path: Some(snapshot_path.display().to_string()),
            recognized_license_plate: None,
            data: serde_json::json!({"score": 0.9}),
        })
        .unwrap();

        let mut state = test_state();
        state.db_path = Some(db_path);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/events?camera=cam&label=person")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 1);
        assert_eq!(json[0]["id"], "evt");
        assert_eq!(json[0]["label"], "person");
        assert_eq!(json[0]["snapshot"], "/api/events/evt/snapshot.jpg");

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/events/evt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/events/evt/snapshot.jpg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/jpeg");
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&bytes[..], b"jpegdata");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn vod_file_names_are_restricted() {
        assert!(is_safe_vod_file("master.m3u8"));
        assert!(is_safe_vod_file("index.m3u8"));
        assert!(is_safe_vod_file("init.mp4"));
        assert!(is_safe_vod_file("seg_00001.m4s"));

        assert!(!is_safe_vod_file("../secret"));
        assert!(!is_safe_vod_file("seg_x.m4s"));
        assert!(!is_safe_vod_file("seg_1.mp4"));
        assert!(!is_safe_vod_file("other.m3u8"));
    }

    #[tokio::test]
    async fn clips_are_404_without_recordings() {
        let root = temp_root();
        let db_path = root.join("frigate.db");
        RecordDb::open(&db_path).unwrap();

        let mut state = test_state();
        state.db_path = Some(db_path);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/cam/start/100/end/110/clip.mp4")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/events/nope/clip.mp4")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/vod/cam/start/100/end/110/master.m3u8")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn event_bus_fans_out() {
        let bus = EventBus::new(8);
        let mut first = bus.subscribe();
        let mut second = bus.subscribe();

        bus.publish("one");

        assert_eq!(first.recv().await.unwrap(), "one");
        assert_eq!(second.recv().await.unwrap(), "one");
    }

    #[tokio::test]
    async fn websocket_broadcasts_events() {
        let state = test_state();
        let bus = state.events.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router(state)).await;
        });

        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .unwrap();

        bus.publish("{\"type\":\"event\"}");

        let message = tokio::time::timeout(std::time::Duration::from_secs(2), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();

        assert_eq!(message.to_text().unwrap(), "{\"type\":\"event\"}");
    }

    #[tokio::test]
    async fn faces_and_sub_labels_are_listed() {
        let root = temp_root();
        let face_db = root.join("faces.db");
        {
            let library = FaceLibrary::open(&face_db).unwrap();
            library
                .insert("alice", Some("alice/a.jpg"), &[1.0, 0.0])
                .unwrap();
        }

        let db_path = root.join("frigate.db");
        let db = RecordDb::open(&db_path).unwrap();
        db.upsert_event(&EventRow {
            id: "evt".into(),
            camera: "cam".into(),
            label: "person".into(),
            sub_label: Some("alice".into()),
            start_time: 1000.0,
            end_time: Some(1010.0),
            false_positive: None,
            zones: Vec::new(),
            entered_zones: Vec::new(),
            has_clip: false,
            has_snapshot: false,
            snapshot_path: None,
            recognized_license_plate: None,
            data: serde_json::json!({}),
        })
        .unwrap();

        let mut state = test_state();
        state.face_db_path = Some(face_db);
        state.db_path = Some(db_path);

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/faces")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json["alice"][0], "a.jpg");

        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/sub_labels")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json, serde_json::json!(["alice"]));

        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/events?sub_label=alice")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 1);
        assert_eq!(json[0]["sub_label"], "alice");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn recordings_summary_validates_camera_and_db() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/nope/recordings/summary")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/cam/recordings/summary")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    // M24.15: handler-level coverage for new M22/M24 endpoints.
    #[tokio::test]
    async fn webhooks_settings_validate_url() {
        let state = test_state();
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/webhooks")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"enabled":true,"url":"ftp://bad"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/settings/webhooks")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn classes_and_crop_validate_inputs() {
        let mut state = test_state();
        let dir = std::env::temp_dir().join(format!("strazh_api_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        state.db_path = Some(dir.join("test.db"));
        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/classes")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = test_state();
        state.db_path = Some(dir.join("test.db"));
        let response = router(state.clone())
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/events/bulk/classify")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"ids":[],"key":"face","value":"John"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/events/missing/crop.jpg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn vod_download_validates_camera_limit() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/api/vod/download?cameras=a,b,c,d,e,f,g,h,i,j&start=1&end=2")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn authenticated_metrics_endpoint_requires_auth() {
        let app = router(auth_state());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/status/metrics")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = router(auth_state())
            .oneshot(
                Request::builder()
                    .uri("/api/status/metrics")
                    .header(header::AUTHORIZATION, "Bearer tok")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn config_export_returns_redacted_yaml() {
        let yaml = "cameras:\n  cam:\n    ffmpeg:\n      inputs:\n        - path: /tmp/x.mp4\nauth:\n  enabled: true\n  user: admin\n  password: secret\n  token: tok\n";
        let config = NvrConfig::from_yaml_str(yaml).unwrap();
        let db = std::env::temp_dir().join(format!("strazh-export-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db);
        let mut state = ApiState::new(config, yaml);
        state.db_path = Some(db.clone());
        let mut rdb = strazh_record::RecordDb::open(&db).unwrap();
        rdb.set_config(yaml).unwrap();
        drop(rdb);
        let response = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/config/export")
                    .header(header::AUTHORIZATION, "Bearer tok")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "attachment; filename=\"strazh-config.yaml\""
        );
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.contains("cam:"), "export body: {text}");
        assert!(
            !text.contains("secret"),
            "export must redact secrets: {text}"
        );
        let _ = std::fs::remove_file(&db);
    }

    #[tokio::test]
    async fn basic_auth_role_uses_db_user_role() {
        let yaml = "cameras:\n  cam:\n    ffmpeg:\n      inputs:\n        - path: /tmp/x.mp4\n";
        let mut config = NvrConfig::from_yaml_str(yaml).unwrap();
        config.auth.enabled = true;
        config.auth.user = "admin".into();
        config.auth.password = "secret".into();
        let db = std::env::temp_dir().join(format!("strazh-basic-role-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db);
        let mut rdb = strazh_record::RecordDb::open(&db).unwrap();
        let salt = session::random_salt_hex();
        let hash = session::hash_password("viewpass", &salt);
        rdb.create_user("viewer1", "viewer", &salt, &hash).unwrap();
        drop(rdb);
        let mut state = ApiState::new(config, yaml);
        state.db_path = Some(db.clone());
        let cred = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            "viewer1:viewpass",
        );
        let app = router(state);
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/auth/session")
                    .header(header::AUTHORIZATION, format!("Basic {cred}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["role"], "viewer");
        // Viewer must not be able to mutate settings via Basic auth.
        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/auth/logout")
                    .header(header::AUTHORIZATION, format!("Basic {cred}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let _ = std::fs::remove_file(&db);
    }

    #[tokio::test]
    async fn settings_import_rejects_unknown_and_invalid_types() {
        let state = test_state();
        let app = router(state);
        for body in [
            r#"{"settings":{"camera_order":"not-an-array"}}"#,
            r#"{"settings":{"unknown_key":1}}"#,
            r#"{"settings":{"retention":{"days":99999}}}"#,
            r#"{"settings":{"camera_names":{"ghost":"Ghost"}}}"#,
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/api/settings/import")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "body: {body}");
        }
    }

    #[tokio::test]
    async fn prometheus_handler_exposes_up() {
        let response = router(test_state())
            .oneshot(
                Request::builder()
                    .uri("/metrics")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&body).contains("strazh_up 1"));
    }

    #[tokio::test]
    async fn basic_mutation_requires_same_origin() {
        let state = auth_state();
        let response = router(state)
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings/retention")
                    .header("authorization", "Basic YWRtaW46c2VjcmV0")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"days":5}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
}
