# Strazh

**English** | [Русский](README.md)

[Changelog](CHANGELOG.md) · [Roadmap](TODO.md) · [Frigate parity](docs/60-frigate-parity.md)

An NVR server in Rust: camera capture → motion → detection → tracking →
events → recording → REST API → web UI. It reads Frigate-style configs and
writes recordings in Frigate's layout, but shares no code or processes with
Frigate. It was started as a lower-CPU alternative to Frigate.

> **Status:** working product, ready to install on your own server. Most
> Frigate features are implemented (see the [comparison](docs/60-frigate-parity.md)).
> Models are not shipped in the repo — download them separately; motion
> detection and recording work without any model.

## Features

- **Capture:** FFmpeg, `full` and `keyframe-only` modes (`-skip_frame nokey`),
  hwaccel (VAAPI/QSV/NVDEC/VideoToolbox), watchdog and auto-restart.
- **Motion:** SIMD detection, polygon masks, calibration, lightning guard.
- **Detection:** Frigate-style regions, NMS/object filters, backends:
  tract-onnx, ONNX Runtime, OpenVINO, sidecar (Coral/Hailo/DeepX).
- **Events:** IoU + velocity tracking, zones, stationary/loitering, snapshots,
  review status, MQTT (`strazh/...`, configurable prefix), bulk operations.
- **Recording:** Frigate segment layout, SQLite index, retention, clip.mp4
  with HTTP Range seeking and audio preservation, VOD/HLS, 1 fps preview frames.
- **Faces and plates:** YuNet + FaceNet/ArcFace, person identities with a photo
  gallery; LPR (YOLOv9 + PaddleOCR) with known plates.
- **Extensions:** webhooks (UI settings, hot-apply), class dictionary and
  bulk classification, object crop by bounding box, face training from photo
  and embedding reprocess, built-in audio classifier (bark/speech/yell), speech transcription (Whisper/sherpa-onnx)
  with conversation search, GenAI descriptions and semantic search via
  optional HTTP sidecars.
- **UI:** cameras (with go2rtc Live, multiple `detect` inputs), events, recordings, multiview (up to 9
  cameras at once + ZIP download), persons, timeline, logs, system, motion
  tuner with a mask editor and `detect_fps`; login form (cookie session, admin/viewer
  roles), camera groups, renaming, recording/retention controls, manual log/recording
  purge, "no signal" placeholder, full RU/EN localization.
- **Observability & integrations:** Prometheus `/metrics` (including
  `strazh_sqlite_busy_total` and disk exhaustion forecast), structured JSON
  logs (`STRAZH_LOG_FORMAT=json`, `X-Request-Id` correlation id), OpenAPI 3.0 (`/api/openapi.json`,
  `/api/v2/openapi.json`, `/api/v2/status`), webhooks (`webhooks:`,
  `X-Strazh-Secret`, `labels` filter), MQTT, Telegram.
- **Reliability:** online SQLite backup (`strazh db backup/restore`,
  `scripts/backup-db.sh` + cron, docs/76), idempotent redeploy
  (`scripts/redeploy_strazh.sh`), CI: fmt/clippy/test, `check-docs.sh`,
  Playwright UI smoke.
- **Docker:** multiarch amd64/arm64 Debian-based image, non-root (`USER strazh`),
  `read_only: true`, healthcheck via `strazh health`, example docker-compose
  and k3s/Traefik manifests.

## Requirements

- Linux x86_64 with Docker Engine 24+ and Compose v2 (the image contains
  native OpenVINO/ONNX Runtime libraries; arm64 is unverified).
- Cameras with an RTSP or HLS stream (H.264) reachable from the host.
- A model for object detection / faces / LPR (downloaded separately, below).
- 4 GB RAM and 2+ CPU cores for 4–8 cameras; exact numbers depend on the
  stream and detector.

Models are **not in git** (`models/` is gitignored) and are not baked into
the image.

## Quick start (Docker)

Fastest path — the prebuilt image from GitHub Container Registry (no build
needed):

```bash
mkdir -p strazh && cd strazh && mkdir -p config models media
curl -sLO https://raw.githubusercontent.com/SerjSivkov/strazh/master/config/config.example.yml
mv config.example.yml config/config.yml   # edit your cameras!
docker run -d --name strazh --restart unless-stopped \
  -p 5000:5000 \
  -v "$PWD/config/config.yml:/config/config.yml:ro" \
  -v "$PWD/media:/media/frigate" \
  -v "$PWD/models:/models:ro" \
  serjsivkov/strazh:latest
```

Or build from source:

```bash
git clone https://github.com/SerjSivkov/strazh.git
cd strazh
cp config/config.example.yml config/config.yml   # edit your cameras!
mkdir -p models media
docker compose up -d --build
```

### Ready-to-use `docker-compose.yml`

To run with the prebuilt image (no build) via compose, create a
`docker-compose.yml` with:

```yaml
services:
  strazh:
    image: serjsivkov/strazh:latest        # or ghcr.io/serjsivkov/strazh:latest
    container_name: strazh
    restart: unless-stopped
    ports:
      - "5000:5000"
    volumes:
      - ./config/config.yml:/config/config.yml:ro
      - ./media:/media/frigate
      - ./models:/models:ro
    environment:
      TZ: ${TZ:-UTC}
      STRAZH_DETECTOR: ${STRAZH_DETECTOR:-none}   # none = motion without models
      STRAZH_RECORD: "1"
      STRAZH_RETAIN_DAYS: "3"
    shm_size: "64mb"
```

Run it:

```bash
mkdir -p strazh && cd strazh && mkdir -p config models media
curl -sLO https://raw.githubusercontent.com/SerjSivkov/strazh/master/config/config.example.yml
mv config.example.yml config/config.yml   # edit your cameras!
# put the docker-compose.yml from the block above into this folder
docker compose up -d
docker logs strazh
```

Open `http://localhost:5000`. Without models, motion detection and recording
work; object detection is disabled (`STRAZH_DETECTOR=none`).

Check:

```bash
curl http://localhost:5000/api/version
docker logs strazh
```

### Enable object detection

```bash
./scripts/download-models.sh detector            # OpenVINO SSD (XML+BIN)
STRAZH_DETECTOR=openvino docker compose up -d
```

Other options: `yolo`, `face`, `lpr`, `all` — see `./scripts/download-models.sh`.
`STRAZH_MODELS_DIR` sets the download directory for `download-models.sh`; the container reads models from `/models` (mount it explicitly if needed).

### Local build

```bash
cargo build --release --features openvino,ort-dynamic
./target/release/strazh validate --config config/config.yml
./target/release/strazh run --config config/config.yml \
  --record-dir /tmp/cache --recordings-dir /tmp/recordings \
  --api-addr 127.0.0.1:5000
```

## Configuration: what lives in YAML vs SQLite

Since `0.4.44` the **canonical source of truth is SQLite** (`config` table in
`strazh.db`, [ADR-0017](architecture/adr-0017-sqlite-runtime-config.md)):
cameras, groups, names, order, flags and thresholds live in the DB and apply
without restarting the process. YAML `/config/config.yml` is **optional** —
used for initial import (`strazh config import`) and as a fallback adapter
(`docker/entrypoint.sh` passes `--config` only if the file exists).

- `cameras:` — camera list, stream URLs (`input:` or `ffmpeg.inputs:`),
  `detect` (fps, width/height, detector), `motion`, `record`, `objects`, `zones`;
- `auth:` — login/password for the web UI;
- `detectors:`, `mqtt:`, `telegram:`, `genai:`, `semantic_search:`, `lpr:`,
  `audio:`, `transcription:`, `face_recognition:` — optional integrations.

UI-managed settings are written to the canonical SQLite config: add/remove
cameras, names and groups, display order, enable/disable, recording and
detection toggles, archive retention (global and per-camera), motion masks
and thresholds. JSON export/import: `/api/settings/export|import`.
Secrets (`auth.password`, `mqtt.password`, `telegram.bot_token`) come from
env (`STRAZH_ADMIN_PASSWORD`, `STRAZH_MQTT_PASSWORD`,
`STRAZH_TELEGRAM_TOKEN`) or `!env VAR` and are never written to the canonical JSON.

Minimal `/config/config.yml` (full example in
[config/config.example.yml](config/config.example.yml)):

```yaml
auth:
  enabled: true
  user: admin
  password: change-me          # keep out of git

mqtt:
  enabled: false

cameras:
  cam_1:
    friendly_name: "Entrance 1"
    enabled: true
    input: "rtsp://user:password@192.168.1.10:554/stream"
    detect:
      enabled: false           # without models, motion + recording work
      fps: 5
      width: 1280
      height: 720
    record:
      enabled: true
```

> Note: `enabled: true` and `record.enabled: true` in `config.yml` only enable
> the *capability* of recording. Actual recording to disk is additionally
> controlled by the UI flags ("Recording to disk" on the System page, or the
> "Enable recording" button on the camera page) and the
> `/api/settings/record-cameras` list. The `record` badge on a camera card
> shows the effective state.

## Security

Since `0.4.29` the web UI has a **login form**: "Login" and "Password" fields
on the page, an HttpOnly cookie session (`SameSite=Lax`, 12 hours), and a
"Log out" button. Since `0.4.37` users have `admin`/`viewer` roles (PBKDF2-HMAC-SHA256
in SQLite), `X-CSRF-Token` on cookie-authenticated mutations, `Origin` check,
login rate limit (10 attempts / 5 min) and an `auth_log`. Users and password
changes are managed on the "Users" tab of the System page; service restart
and user management require `admin`. Enable auth:

```yaml
auth:
  enabled: true
  user: admin
  password: change-me          # keep out of git
  # token: change-me-too       # optional: Authorization: Bearer <token> for API clients
```

It is off by default for backwards compatibility. When auth is disabled,
**do not expose port 5000 directly** — protect it with a reverse proxy or
firewall. API clients can still authenticate with `Authorization: Bearer` or
HTTP Basic, but the server never sends `WWW-Authenticate: Basic`, so browsers
do not show a native credential popup instead of the login form.

Secrets (`auth.password`, `auth.token`, `mqtt.password`, `telegram.bot_token`)
must not be committed: keep `config.yml` outside git with mode `600`, or use
environment variables on the reverse proxy. `!env VAR` in YAML and the environment variables
`STRAZH_ADMIN_PASSWORD`, `STRAZH_ADMIN_USER`, `STRAZH_TELEGRAM_TOKEN`,
`STRAZH_MQTT_PASSWORD` are supported (they take precedence over the file and
are never written to the canonical JSON). `POST /api/system/restart` is
disabled by default and only enabled with `STRAZH_RESTART_SOCK` (mounted
`docker.sock`) and `STRAZH_CONTAINER_NAME`; `STRAZH_RESTART_ENABLED=0`
forces it off. Since `0.8.0` all responses include
security headers (CSP, `X-Content-Type-Options`, `X-Frame-Options`,
`Referrer-Policy`), a 16 MiB request body limit and dot-safe camera paths;
admin controls are hidden for the `viewer` role.
If Traefik sits in front of Strazh, do not attach a `basicAuth` middleware to
its ingress — it intercepts requests before the login form (see
[docs/58-traefik.md](docs/58-traefik.md)).

## Troubleshooting

| Symptom | Check |
| --- | --- |
| `OpenVINO model not found` in logs | run `./scripts/download-models.sh detector` or set `STRAZH_DETECTOR=none` |
| Camera does not connect | is the config URL reachable from the host? `docker logs strazh`, `ffmpeg -i <url>` |
| No events | detector disabled or no motion at night; check `/api/stats` |
| Port 5000 busy | change the mapping in `docker-compose.yml` |
| No recording | check `--record-dir` / `STRAZH_RECORD`, free disk space, and recording flags on the System / camera page |

For motion debugging use `--debug-dir` (PGM+JSON frames), see docs/53.

## Compared to Frigate

Measured on the same host (6 vCPU) with Frigate 0.18.3 and Strazh running
side by side. Absolute values depend on load; the ratios matter.

| Scenario | Frigate | Strazh | Result |
| --- | ---: | ---: | --- |
| 3 motion-only cameras, CPU | 100.6% | 19.2% | **5.24× less** |
| Motion, 180p | 3.1 ms | 1.5 ms | ~2× faster |
| 13 cameras, container CPU | ~405% (9 active) | ~168% (13 active) | **~2.4× less** |
| Face embedding | 0.65 s (FaceNet small) | 0.34 s (FaceNet ONNX) | comparable |

Strazh used to run ArcFace R50 (2.4 s per embedding); production now uses
FaceNet small ONNX — **7.1× faster** at comparable quality
(see [docs/48-face-bench.md](docs/48-face-bench.md)).

Methods: [docs/54](docs/54-motion-bench.md),
[docs/68](docs/68-load-all-cameras.md), [docs/10](docs/10-server-baseline.md).

## UI

- **Cameras** — grouped grid with 1 fps preview, go2rtc Live, motion tuner and
  masks; drag-and-drop ordering of cameras and groups, renaming, on-demand
  frame, "no signal" placeholder, recording/detection/power buttons.
- **Events** — filters (camera/label/plate/period), Today / 7 days quick
  filters, CSV export, filter presets, bulk operations, semantic search, detail modal with
  snapshot and clip.
- **Recordings** — day/hour summary, HLS player, manual purge by date range, selective ZIP clip export,
  Telegram digest, preview timelapse MP4 export.
- **Multiview** — up to 9 cameras (Live/archive), sync controls, ZIP download.
- **Persons** — known/unknown faces, photos, manual correction.
- **Timeline / Logs / System** — review statuses, text summaries, host and
  container metrics, disk exhaustion forecast, "Overview / Recording / Archive /
  Users / API & config" tabs, camera health indicator and per-camera restart,
  first-run wizard, add camera from UI, settings export/import, YAML export, 24 h camera activity chart, config editor,
  restart button.

## Architecture

| Crate | Purpose |
| --- | --- |
| `strazh-core` | config, frames, buffer pool |
| `strazh-capture` | FFmpeg → rawvideo, keyframe, hwaccel, recording |
| `strazh-motion` | motion detector, masks, debug dump |
| `strazh-detect` | regions, tensor prep, NMS, tract/ORT/OpenVINO/sidecar |
| `strazh-track` | tracker, zones, loitering |
| `strazh-events` | events, snapshots, MQTT, GenAI, semantic search |
| `strazh-record` | segments, SQLite, retention, VOD, preview |
| `strazh-api` | axum API, WebSocket, SPA |
| `strazh-face` / `strazh-lpr` / `strazh-audio` | faces, plates, audio |
| `strazh-cli` | `strazh` and `strazh-bench` binaries |

Decisions: [architecture/](architecture/), overview — [docs/04-architecture.md](docs/04-architecture.md).

## Documentation

- [docs/](docs/) — 76 documents: benchmarks, API, config, deployment, UI, backup ([docs/76](docs/76-backup-restore.md)).
- [docs/57-docker.md](docs/57-docker.md) — Docker.
- [docs/58-traefik.md](docs/58-traefik.md) — HTTPS via Traefik.
- [docs/60-frigate-parity.md](docs/60-frigate-parity.md) — feature coverage.
- [TODO.md](TODO.md) — roadmap and status.

## License

MIT. Ideas and algorithms from Frigate are reused with attribution.
"Frigate" is a trademark of Frigate, Inc.; Strazh is not affiliated with it.
