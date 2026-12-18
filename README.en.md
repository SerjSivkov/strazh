# Strazh

**English** | [Русский](README.md)

[Changelog](CHANGELOG.md)

A Rust NVR core: capture → decode → motion → detection → tracking →
recording → API → web UI. It reads Frigate-compatible configs and writes
recordings in Frigate's layout, but does not depend on Frigate's code or
processes.

> **Status:** working prototype. Implemented: capture, motion, detection
> (tract / ONNX Runtime / OpenVINO / sidecar), tracking, zones, events,
> snapshots, MQTT, recording with a SQLite index and retention, VOD/HLS,
> preview frames, HTTP API, WebSocket, faces (YuNet + ArcFace/FaceNet),
> a Docker image, HTTPS via Traefik, and a web UI.

## Compared to Frigate

Measured on the same host (6 vCPU) with Frigate 0.18.3 and Strazh running
side by side. Absolute numbers depend on load; the ratios matter.

### Motion-only cameras: keyframe-only

![CPU: 3 motion-only cameras](docs/assets/cpu-motion-only.svg)

Three motion-only cameras (detect disabled, 1 fps): Frigate decodes every
frame — **100.6% CPU**; Strazh uses `-skip_frame nokey` — **19.2% CPU**,
i.e. **5.24× less** on the same hardware.

### Motion detector latency

![Motion latency](docs/assets/motion-latency.svg)

At 180p Strazh is about **2× faster** than Frigate's OpenCV path (1.5 vs
3.1 ms per 720p frame). At 100p it is about **1.4× slower**: the integer
downscale with factor 7 loses to `cv2.resize(INTER_AREA)`.

### Detector and faces: honest limits

- Four detect cameras after the M9.2 cutover: Frigate freed ~174% CPU,
  Strazh took ~187% — **parity** while the OpenVINO detector runs at 5 fps.
  The win comes from keyframe on motion-only cameras and detector tuning.
- Faces: Strazh's ArcFace R50 is **about 6× slower** than Frigate's FaceNet
  small. Production needs a light ONNX model (FaceNet/MobileFaceNet) or a
  GPU.

![Face embedding latency](docs/assets/face-latency.svg)

| Scenario | Frigate | Strazh | Result |
| --- | ---: | ---: | --- |
| 3 motion-only cameras, CPU | 100.6% | 19.2% | **5.24× less** |
| Motion, 180p | 3.1 ms | 1.5 ms | **~2× faster** |
| Motion, 100p | 1.7 ms | 2.4 ms | ~1.4× slower |
| 4 detect cameras (cutover) | 550% → 376% (13 → 9 cameras) | +187% → **80%** (`detect_fps: 2`) | **2.3× better** |
| Face embedding | 0.65 s | 4.1 s | ~6× slower |

Methodology: [docs/54-motion-bench.md](docs/54-motion-bench.md),
[docs/48-face-bench.md](docs/48-face-bench.md),
[docs/10-server-baseline.md](docs/10-server-baseline.md).

## Features

- Frigate-compatible YAML subset (cameras, detect, motion, record, zones,
  objects, MQTT, faces); unknown keys are ignored.
- Capture through a child FFmpeg: full decode or keyframe-only, hwaccel
  (VAAPI/QSV/NVDEC/VideoToolbox), watchdog and backoff.
- Motion: downscale, SIMD diff/threshold, dilation, components, masks,
  calibration and lightning guard.
- Detection: Frigate regions, NMS/filters, tract, ONNX Runtime
  (load-dynamic), OpenVINO, Unix-socket sidecar.
- Tracking: IoU + velocity, stationary objects, zones, loitering.
- Events: lifecycle, JPEG snapshots, MQTT (`strazh/...`, configurable
  prefix), SQLite.
- Recording: Frigate layout, SQLite index, retention, clip.mp4, VOD/HLS,
  1 fps preview frames.
- API: version/config/stats, cameras, recordings summary and snapshot,
  events + false positive, preview, VOD, WebSocket `/ws`.
- Web UI: cameras, events, recordings, system.
- Docker image and HTTPS via Traefik with basic auth.

## Quick start

### Docker (recommended)

```bash
cp config/config.example.yml config/config.yml
mkdir -p models media

# copy the OpenVINO model once from an existing Frigate container
docker cp frigate:/openvino-model/. ./models/

docker compose up -d --build
```

Open `http://localhost:5000` (or the domain configured through Traefik).
The model is optional: without it Strazh runs motion-only.

### Local

```bash
cargo build --release --features openvino,ort-dynamic
./target/release/strazh validate --config config/config.example.yml
./target/release/strazh run --config config/config.example.yml \
  --record-dir /tmp/cache --recordings-dir /tmp/recordings \
  --api-addr 127.0.0.1:5000
```

## UI

- **Cameras** — grid with 1 fps previews, statuses, fps and events.
- **Events** — filters by camera/label/time, gallery, detail with snapshot
  and clip, false-positive toggle.
- **Recordings** — day/hour summary, HLS player.
- **System** — version, uptime, per-camera metrics.

External access is protected by basic auth at the ingress (see
[docs/58-traefik.md](docs/58-traefik.md)). The API has no built-in auth —
do not expose the port directly.

## Architecture

| Crate | Purpose |
| --- | --- |
| `strazh-core` | config, frames, buffer pool |
| `strazh-capture` | FFmpeg → rawvideo, keyframe, hwaccel, recording |
| `strazh-motion` | motion detector, masks, debug dump |
| `strazh-detect` | regions, tensor prep, NMS, tract/ORT/OpenVINO/sidecar |
| `strazh-track` | tracker, zones, loitering |
| `strazh-events` | events, snapshots, MQTT |
| `strazh-record` | segments, SQLite, retention, VOD, preview |
| `strazh-api` | axum API, WebSocket, SPA |
| `strazh-face` | YuNet, alignment, embeddings |
| `strazh-cli` | `strazh`, `strazh-bench` binaries |

More: [docs/04-architecture.md](docs/04-architecture.md).

## Documentation

- [docs/05-roadmap.md](docs/05-roadmap.md) — stages and status.
- [docs/10-server-baseline.md](docs/10-server-baseline.md) — Frigate baseline.
- [docs/54-motion-bench.md](docs/54-motion-bench.md) — motion vs Frigate.
- [docs/57-docker.md](docs/57-docker.md) — Docker image.
- [docs/58-traefik.md](docs/58-traefik.md) — HTTPS and basic auth.
- [docs/59-ui.md](docs/59-ui.md) — web UI.
- [docs/61-detect-rate.md](docs/61-detect-rate.md) — detection rate.
- [docs/56-migration.md](docs/56-migration.md) — migration runbook.
- [docs/60-frigate-parity.md](docs/60-frigate-parity.md) — Frigate feature parity.
- [architecture/](architecture/) — ADRs.

## License

MIT. Frigate is MIT too; ideas and algorithms are reused with attribution.
"Frigate" is a trademark of Frigate, Inc.; this project is called Strazh
and is not affiliated with it.
