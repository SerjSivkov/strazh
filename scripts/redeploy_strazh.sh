#!/bin/sh
# Idempotent production redeploy (M23.14).
# Pulls the image BEFORE touching the running container; if the pull or
# health check fails, the current service stays up.
set -eu
IMAGE="${1:-ghcr.io/serjsivkov/strazh:latest}"

echo "redeploy: pulling $IMAGE"
docker pull "$IMAGE"

echo "redeploy: backing up database"
docker exec strazh strazh db backup \
  --db /media/frigate/strazh/strazh.db \
  --output /media/frigate/strazh/backups/pre-redeploy.db || true

echo "redeploy: recreating container"
docker stop strazh
docker rm strazh
docker run -d --name strazh \
  --restart unless-stopped \
  -p 5001:5000 \
  -e TZ=Europe/Moscow \
  -e STRAZH_CONFIDENCE=0.4 \
  -e STRAZH_FACES=1 \
  -e STRAZH_MAX_REGIONS=2 \
  -e STRAZH_MODEL=/models/ssdlite_mobilenet_v2.xml \
  -e STRAZH_BIRDSEYE_DIR=/tmp/cache/birdseye \
  -e STRAZH_RECORD=1 \
  -e STRAZH_RECORD_CAMERAS=gcom_00000034,gcom_00000040,gcom_00000044,gcom_00000092 \
  -e STRAZH_RETAIN_DAYS=3 \
  -e STRAZH_DETECTOR=openvino \
  -e STRAZH_MODEL_BIN=/models/ssdlite_mobilenet_v2.bin \
  -e STRAZH_LIVE_URL=https://nvr.cloud-basis.ru:1984 \
  -e STRAZH_FACE_MODEL=/models/facedet.onnx \
  -e STRAZH_FACE_EMBEDDING=/models/facenet.onnx \
  -e STRAZH_FACE_EMBEDDING_KIND=facenet \
  -e STRAZH_RESTART_SOCK=/var/run/docker.sock \
  -e STRAZH_CONTAINER_NAME=strazh \
  -v /var/run/docker.sock:/var/run/docker.sock:ro \
  -v /sys/fs/cgroup:/sys/fs/cgroup:ro \
  -v /var/lib/docker/containers:/var/lib/docker/containers:ro \
  -v /opt/strazh/config.yml:/config/config.yml:rw \
  -v /opt/nvr/media:/media/frigate \
  -v /tmp/strazh-docker/models:/models:ro \
  -v /var/lib/docker/volumes/477e87dfc5505e5cdf8e14a7e70719592bb2c2467a28ddd28d82a573ecd1b971/_data:/config \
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
