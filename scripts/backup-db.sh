#!/bin/sh
# Online backup of the Strazh SQLite database (M16.1, M23.11).
# Uses `strazh db backup` (SQLite backup API), safe while WAL is live.
# Writes inside the container's mounted /media/frigate, then moves to host backups.
set -eu

DB="${STRAZH_DB_PATH:-/media/frigate/strazh/strazh.db}"
DEST_DIR="${STRAZH_BACKUP_DIR:-/opt/nvr/backups}"
STAMP=$(date +%Y%m%d-%H%M)
CONTAINER_DIR="/media/frigate/strazh/backups"
CONTAINER_FILE="$CONTAINER_DIR/strazh-$STAMP.db"

mkdir -p "$DEST_DIR/$STAMP"
docker exec strazh strazh db backup --db "$DB" --output "$CONTAINER_FILE"
mv "/opt/nvr/media/strazh/backups/strazh-$STAMP.db" "$DEST_DIR/$STAMP/strazh.db"

# Keep last 14 DB snapshots (oldest first in the rotation list).
find "$DEST_DIR" -mindepth 2 -maxdepth 2 -name strazh.db -type f \
  | sort -r | tail -n +15 | xargs -r rm -f
echo "$(date -Is) strazh db backup ok: $DEST_DIR/$STAMP/strazh.db ($(du -h "$DEST_DIR/$STAMP/strazh.db" | cut -f1))"
