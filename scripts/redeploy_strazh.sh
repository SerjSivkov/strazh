#!/bin/sh
# Idempotent production redeploy (M23.14, M24.8: canonical SQLite config per ADR-0017).
# Pulls the image BEFORE touching the running container; if the pull or
# health check fails, the current service stays up.
set -eu
IMAGE="${1:-ghcr.io/serjsivkov/strazh:latest}"

echo "redeploy: pulling $IMAGE"
docker pull "$IMAGE"

echo "redeploy: backing up database"
if docker ps -a --format '{{.Names}}' | grep -qx strazh; then
  if ! docker exec strazh strazh db backup \
    --db /media/frigate/strazh/strazh.db \
    --output /media/frigate/strazh/backups/pre-redeploy.db; then
    echo "redeploy: database backup failed; aborting" >&2
    exit 1
  fi
fi

echo "redeploy: recreating container"
docker stop strazh 2>/dev/null || true
docker rm strazh 2>/dev/null || true
docker run -d --name strazh \
  --restart unless-stopped \
  --read-only \
  --user 1000:1000 \
  --security-opt no-new-privileges:true \
  --memory 4g \
  --tmpfs /tmp:rw,noexec,nosuid,size=256m \
  --tmpfs /run:rw,noexec,nosuid,size=64m \
  -p 5001:5000 \
  -e TZ=Europe/Moscow \
  -e STRAZH_CONFIDENCE=0.4 \
  -e STRAZH_FACES=1 \
  -e STRAZH_MAX_REGIONS=2 \
  -e STRAZH_MODEL=/models/ssdlite_mobilenet_v2.xml \
  -e STRAZH_CACHE_DIR=/media/frigate/strazh/cache \
  -e STRAZH_BIRDSEYE_DIR=/media/frigate/strazh/cache/birdseye \
  -e STRAZH_RECORD=1 \
  -e STRAZH_RETAIN_DAYS=5 \
  -e STRAZH_DETECTOR=openvino \
  -e STRAZH_MODEL_BIN=/models/ssdlite_mobilenet_v2.bin \
  -e STRAZH_LIVE_URL=https://nvr.cloud-basis.ru:1984 \
  -e STRAZH_FACE_MODEL=/models/facedet.onnx \
  -e STRAZH_FACE_EMBEDDING=/models/facenet.onnx \
  -e STRAZH_FACE_EMBEDDING_KIND=facenet \
  -e STRAZH_RESTART_ENABLED=0 \
  -e STRAZH_TRUSTED_PROXIES=127.0.0.1 \
  -e STRAZH_API_ADDR=0.0.0.0:5000 \
  -v /sys/fs/cgroup:/sys/fs/cgroup:ro \
  -v /var/lib/docker/containers:/var/lib/docker/containers:ro \
  -v /opt/nvr/media:/media/frigate \
  -v /tmp/strazh-docker/models:/models:ro \
  -v /opt/nvr/strazh-config:/config \
  "$IMAGE"

echo "redeploy: waiting for health"
i=0
while [ "$i" -lt 30 ]; do
  if docker exec strazh strazh health >/dev/null 2>&1; then
    echo "redeploy: ok ($(curl -fsS http://127.0.0.1:5001/api/version))"
    exit 0
  fi
  i=$((i + 1))
  sleep 2
done
echo "redeploy: container did not become healthy" >&2
exit 1
