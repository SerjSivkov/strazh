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
- **Extensions:** audio detection, speech transcription (Whisper/sherpa-onnx)
  with conversation search, GenAI descriptions and semantic search via
  optional HTTP sidecars.
- **UI:** cameras (with go2rtc Live), events, recordings, multiview (up to 9
  cameras at once + ZIP download), persons, timeline, logs, system, motion
  tuner with a mask editor.
- **Docker:** Debian-based image, API on `:5000`, healthcheck, example
  docker-compose and k3s/Traefik manifests.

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
Set `STRAZH_MODELS_DIR` to change the destination.

### Local build

```bash
cargo build --release --features openvino,ort-dynamic
./target/release/strazh validate --config config/config.yml
./target/release/strazh run --config config/config.yml \
  --record-dir /tmp/cache --recordings-dir /tmp/recordings \
  --api-addr 127.0.0.1:5000
```

## Security

Since 0.2.1 the API has **built-in authentication** (basic auth and/or Bearer
token). It is disabled by default for backwards compatibility. Enable it in
`config.yml`:

```yaml
auth:
  enabled: true
  user: admin
  password: change-me
  # token: change-me-too   # or Authorization: Bearer <token>
```

When auth is disabled, do not expose port 5000 directly — put it behind a
reverse proxy with basic auth or a firewall (example:
[docs/58-traefik.md](docs/58-traefik.md)). Keep secrets (MQTT password,
Telegram token) out of git: use an untracked `config.yml` or environment
variables. The `!env` YAML tag is **not supported**.

## Troubleshooting

| Symptom | Check |
| --- | --- |
| `OpenVINO model not found` in logs | run `./scripts/download-models.sh detector` or set `STRAZH_DETECTOR=none` |
| Camera does not connect | is the config URL reachable from the host? `docker logs strazh`, `ffmpeg -i <url>` |
| No events | detector disabled or no motion at night; check `/api/stats` |
| Port 5000 busy | change the mapping in `docker-compose.yml` |
| No recording | check `--record-dir` / `STRAZH_RECORD` and free disk space |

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

- **Cameras** — grid with 1 fps preview, go2rtc Live, motion tuner and masks.
- **Events** — filters (camera/label/plate/period), bulk operations, semantic
  search, detail modal with snapshot and clip.
- **Recordings** — day/hour summary, HLS player.
- **Persons** — known/unknown faces, photos, manual correction.
- **Timeline / Logs / System** — review statuses, text summaries, metrics.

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

- [docs/](docs/) — 68 documents: benchmarks, API, config, deployment, UI.
- [docs/57-docker.md](docs/57-docker.md) — Docker.
- [docs/58-traefik.md](docs/58-traefik.md) — HTTPS and basic auth.
- [docs/60-frigate-parity.md](docs/60-frigate-parity.md) — feature coverage.
- [TODO.md](TODO.md) — roadmap and status.

## License

MIT. Ideas and algorithms from Frigate are reused with attribution.
"Frigate" is a trademark of Frigate, Inc.; Strazh is not affiliated with it.
