#!/bin/sh
# Online backup of the Strazh SQLite database (M16.1).
# Uses `strazh db backup` (SQLite backup API), so it is safe while WAL is live.
set -eu

DB="${STRAZH_DB_PATH:-/media/frigate/strazh/strazh.db}"
DEST_DIR="${STRAZH_BACKUP_DIR:-/opt/nvr/backups}"
STAMP=$(date +%Y%m%d-%H%M)
DEST="$DEST_DIR/$STAMP/strazh.db"
STRAZH_BIN="${STRAZH_BIN:-strazh}"

mkdir -p "$(dirname "$DEST")"
"$STRAZH_BIN" db backup --db "$DB" --output "$DEST"

# Keep last 14 DB backups (each is a full consistent snapshot).
ls -1dt "$DEST_DIR"/*/strazh.db 2>/dev/null | tail -n +15 | xargs -r rm -f
echo "$(date -Is) strazh db backup ok: $DEST ($(du -h "$DEST" | cut -f1))"
