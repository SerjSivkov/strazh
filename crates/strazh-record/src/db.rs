//! SQLite index for recordings and events.
//!
//! The schema is a compatible subset of Frigate's: `recordings` and `events`
//! with indexes on camera/time. WAL is enabled so the API can read while the
//! recorder writes.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde::Serialize;
use thiserror::Error;

impl DbError {
    /// True for transient SQLITE_BUSY / SQLITE_LOCKED contention (M24.9).
    pub fn is_busy(&self) -> bool {
        matches!(self, DbError::Sqlite(rusqlite::Error::SqliteFailure(e, _))
            if e.code == rusqlite::ErrorCode::DatabaseBusy
                || e.code == rusqlite::ErrorCode::DatabaseLocked)
    }
}

#[derive(Debug, Error)]
pub enum DbError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone)]
pub struct NewRecording {
    pub camera: String,
    pub path: String,
    pub start_time: f64,
    pub end_time: f64,
    pub duration: f64,
    pub motion: u32,
    pub objects: u32,
    pub stream_type: String,
    pub local_date: String,
    pub local_hour: String,
}

#[derive(Debug, Clone)]
pub struct RecordingRow {
    pub id: i64,
    pub camera: String,
    pub path: String,
    pub start_time: f64,
    pub end_time: f64,
    pub duration: f64,
    pub motion: u32,
    pub objects: u32,
    pub stream_type: String,
    pub local_date: String,
    pub local_hour: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HourSummary {
    pub hour: String,
    /// Epoch of the first recording in this hour (for playback ranges).
    pub start_time: f64,
    pub duration: u32,
    pub motion: u32,
    pub objects: u32,
    pub events: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct DaySummary {
    pub day: String,
    pub events: u32,
    pub hours: Vec<HourSummary>,
}

/// Event row persisted by the runner and served by `/api/events`.
#[derive(Debug, Clone, Serialize)]
pub struct EventRow {
    pub id: String,
    pub camera: String,
    pub label: String,
    pub sub_label: Option<String>,
    pub start_time: f64,
    pub end_time: Option<f64>,
    pub false_positive: Option<bool>,
    pub zones: Vec<String>,
    pub entered_zones: Vec<String>,
    pub has_clip: bool,
    pub has_snapshot: bool,
    pub snapshot_path: Option<String>,
    pub recognized_license_plate: Option<String>,
    pub data: serde_json::Value,
}

/// Per-day event counts for `/api/events/summary`.
#[derive(Debug, Clone, Serialize)]
pub struct EventSummaryDay {
    pub day: String,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct EventSummaryLabel {
    pub label: String,
    pub camera: String,
    pub count: u32,
}

/// Filters for [`RecordDb::events`]. `None` means "any".
#[derive(Debug, Clone, Default)]
pub struct EventsQuery {
    pub camera: Option<String>,
    pub label: Option<String>,
    pub sub_label: Option<String>,
    pub plate: Option<String>,
    pub after: Option<f64>,
    pub before: Option<f64>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

pub struct RecordDb {
    conn: Connection,
}

/// P1.8: paths whose schema has already been initialized in this process.
/// Avoids re-running PRAGMAs and `CREATE TABLE IF NOT EXISTS` on every open.
static INITIALIZED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
    std::sync::OnceLock::new();

/// Count of SQLITE_BUSY errors across all connections (M23.13).
static BUSY_ERRORS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn busy_errors() -> u64 {
    BUSY_ERRORS.load(std::sync::atomic::Ordering::Relaxed)
}

fn note_error(error: &rusqlite::Error) {
    if matches!(error, rusqlite::Error::SqliteFailure(e, _)
        if e.code == rusqlite::ErrorCode::DatabaseBusy || e.code == rusqlite::ErrorCode::DatabaseLocked)
    {
        BUSY_ERRORS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

impl RecordDb {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = match Connection::open(path) {
            Ok(c) => c,
            Err(e) => {
                note_error(&e);
                return Err(e.into());
            }
        };
        let mut db = Self { conn };
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let set =
            INITIALIZED.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
        // P1.7: hold the guard across check + init so two concurrent first
        // opens cannot both run ALTER TABLE / PRAGMA journal_mode.
        let mut guard = set
            .lock()
            .map_err(|error| DbError::Other(format!("schema init lock poisoned: {error}")))?;
        let already = guard.contains(&key);
        let schema_ok = if already {
            db.conn
                .query_row(
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name='events'",
                    [],
                    |_| Ok(()),
                )
                .is_ok()
        } else {
            false
        };
        if !schema_ok {
            if let Err(e) = db.init() {
                if let DbError::Sqlite(ref sqlite_err) = e {
                    note_error(sqlite_err);
                }
                return Err(e);
            }
            guard.insert(key);
        }
        drop(guard);
        Ok(db)
    }

    pub fn in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        let mut db = Self { conn };
        db.init()?;
        Ok(db)
    }

    /// Online backup of a live WAL database to `dest` using SQLite's backup
    /// API. Unlike copying the file, this produces a consistent snapshot even
    /// while the recorder is writing.
    pub fn backup_to(source: impl AsRef<Path>, dest: impl AsRef<Path>) -> Result<(), DbError> {
        let source = source.as_ref();
        let dest = dest.as_ref();
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let from = Connection::open_with_flags(
            source,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )?;
        let mut to = Connection::open(dest)?;
        let backup = rusqlite::backup::Backup::new(&from, &mut to)?;
        backup.run_to_completion(100, std::time::Duration::from_millis(10), None)?;
        Ok(())
    }

    /// Restore a backup into `dest` (via a temp file in the same directory,
    /// then rename). Stop Strazh before restoring over its live database.
    pub fn restore_from(backup: impl AsRef<Path>, dest: impl AsRef<Path>) -> Result<(), DbError> {
        let backup = backup.as_ref();
        let dest = dest.as_ref();
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temp = dest.with_extension(format!(
            "restore-tmp-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        {
            let from = Connection::open_with_flags(
                backup,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
            )?;
            let mut to = Connection::open(&temp)?;
            let b = rusqlite::backup::Backup::new(&from, &mut to)?;
            b.run_to_completion(100, std::time::Duration::from_millis(10), None)?;
        }
        std::fs::rename(&temp, dest)?;
        Ok(())
    }

    /// Current schema version (M16.2). Increment when adding a migration.
    pub const SCHEMA_VERSION: i64 = 3;

    fn init(&mut self) -> Result<(), DbError> {
        // Apply explicit busy timeout to every connection (M16.2).
        self.conn.busy_timeout(std::time::Duration::from_secs(5))?;
        self.conn.execute_batch(
            "
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;

            CREATE TABLE IF NOT EXISTS recordings (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                camera TEXT NOT NULL,
                path TEXT NOT NULL UNIQUE,
                start_time REAL NOT NULL,
                end_time REAL NOT NULL,
                duration REAL NOT NULL,
                motion INTEGER NOT NULL DEFAULT 0,
                objects INTEGER NOT NULL DEFAULT 0,
                stream_type TEXT NOT NULL DEFAULT 'main',
                local_date TEXT NOT NULL,
                local_hour TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_recordings_camera_time
                ON recordings(camera, start_time);

            CREATE TABLE IF NOT EXISTS events (
                id TEXT PRIMARY KEY,
                camera TEXT NOT NULL,
                label TEXT NOT NULL,
                sub_label TEXT,
                start_time REAL NOT NULL,
                end_time REAL,
                false_positive INTEGER,
                zones TEXT NOT NULL DEFAULT '[]',
                entered_zones TEXT NOT NULL DEFAULT '[]',
                has_clip INTEGER NOT NULL DEFAULT 0,
                has_snapshot INTEGER NOT NULL DEFAULT 0,
                snapshot_path TEXT,
                recognized_license_plate TEXT,
                data TEXT NOT NULL DEFAULT '{}'
            );
            CREATE INDEX IF NOT EXISTS idx_events_camera_time
                ON events(camera, start_time);

            CREATE TABLE IF NOT EXISTS review (
                event_id TEXT PRIMARY KEY,
                status TEXT NOT NULL DEFAULT 'unreviewed',
                reviewed_at REAL,
                note TEXT
            );
            CREATE TABLE IF NOT EXISTS event_embeddings (
                event_id TEXT PRIMARY KEY,
                embedding BLOB NOT NULL,
                model TEXT NOT NULL DEFAULT '',
                created_at REAL NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_event_embeddings_model
                ON event_embeddings(model);
            CREATE TABLE IF NOT EXISTS motion_config (
                camera TEXT PRIMARY KEY,
                config TEXT NOT NULL,
                updated_at REAL NOT NULL
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at REAL NOT NULL
            );
            ",
        )?;

        self.migrate()?;
        Ok(())
    }

    /// Versioned migrations (M16.2). Every migration is idempotent and runs
    /// inside a transaction; `schema_version` is updated at the end.
    fn migrate(&mut self) -> Result<(), DbError> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (
                version INTEGER PRIMARY KEY,
                applied_at REAL NOT NULL
            );",
        )?;
        let current: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_version",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if current >= Self::SCHEMA_VERSION {
            return Ok(());
        }
        if current > Self::SCHEMA_VERSION {
            return Err(DbError::Other(format!(
                "database schema version {current} is newer than supported {}",
                Self::SCHEMA_VERSION
            )));
        }

        // v1: LPR column on older databases (previously ad-hoc ALTER TABLE).
        if current < 1 {
            let tx = self.conn.transaction()?;
            let has_plate: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('events')
                     WHERE name = 'recognized_license_plate'",
                    [],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            if has_plate == 0 {
                tx.execute_batch("ALTER TABLE events ADD COLUMN recognized_license_plate TEXT;")?;
            }
            Self::mark_version(&tx, 1)?;
            tx.commit()?;
        }

        // v2: canonical config blob (M17), created empty so migration is safe
        // even before M17 populates it.
        if current < 2 {
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS config (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    version INTEGER NOT NULL DEFAULT 1,
                    json TEXT NOT NULL,
                    updated_at REAL NOT NULL
                );",
            )?;
            Self::mark_version(&tx, 2)?;
            tx.commit()?;
        }

        // v3: users with roles and auth audit log (M18.1).
        if current < 3 {
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS users (
                    username TEXT PRIMARY KEY,
                    role TEXT NOT NULL DEFAULT 'viewer',
                    salt TEXT NOT NULL,
                    pbkdf2 TEXT NOT NULL,
                    created_at REAL NOT NULL,
                    updated_at REAL NOT NULL
                );
                CREATE TABLE IF NOT EXISTS auth_log (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    ts REAL NOT NULL,
                    username TEXT NOT NULL,
                    event TEXT NOT NULL,
                    detail TEXT NOT NULL DEFAULT ''
                );",
            )?;
            Self::mark_version(&tx, 3)?;
            tx.commit()?;
        }

        Ok(())
    }

    /// Auth helpers for users/roles and audit log (M18.1).
    pub fn user_auth(&self, username: &str) -> Result<Option<(String, String, String)>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT role, salt, pbkdf2 FROM users WHERE username = ?1")?;
        let mut rows = stmt.query_map(params![username], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn list_users(&self) -> Result<Vec<(String, String, f64, f64)>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT username, role, created_at, updated_at FROM users ORDER BY username",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, f64>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn create_user(
        &mut self,
        username: &str,
        role: &str,
        salt: &str,
        hash: &str,
    ) -> Result<(), DbError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        self.conn.execute(
            "INSERT INTO users (username, role, salt, pbkdf2, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![username, role, salt, hash, now],
        )?;
        Ok(())
    }

    pub fn update_password(
        &mut self,
        username: &str,
        role: &str,
        salt: &str,
        hash: &str,
    ) -> Result<(), DbError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        self.conn.execute(
            "INSERT INTO users (username, role, salt, pbkdf2, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(username) DO UPDATE SET salt = excluded.salt,
                                                 pbkdf2 = excluded.pbkdf2,
                                                 updated_at = excluded.updated_at",
            params![username, role, salt, hash, now],
        )?;
        Ok(())
    }

    pub fn delete_user(&self, username: &str) -> Result<(), DbError> {
        self.conn
            .execute("DELETE FROM users WHERE username = ?1", params![username])?;
        Ok(())
    }

    pub fn log_auth(&self, username: &str, event: &str, detail: &str) -> Result<(), DbError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        self.conn.execute(
            "INSERT INTO auth_log (ts, username, event, detail) VALUES (?1, ?2, ?3, ?4)",
            params![now, username, event, detail],
        )?;
        Ok(())
    }

    pub fn auth_log_entries(
        &self,
        limit: i64,
    ) -> Result<Vec<(f64, String, String, String)>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT ts, username, event, detail FROM auth_log ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok((
                row.get::<_, f64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    fn mark_version(tx: &rusqlite::Transaction<'_>, version: i64) -> Result<(), DbError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        tx.execute(
            "INSERT OR REPLACE INTO schema_version (version, applied_at) VALUES (?1, ?2)",
            params![version, now],
        )?;
        Ok(())
    }

    /// Canonical config blob from SQLite (M17.1): `(version, json, updated_at)`.
    pub fn get_config(&self) -> Result<Option<(i64, String, f64)>, DbError> {
        let mut statement = self
            .conn
            .prepare("SELECT version, json, updated_at FROM config WHERE id = 1")?;
        let mut rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
            ))
        })?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    /// Atomically replace the canonical config blob and bump its version.
    pub fn set_config(&mut self, json: &str) -> Result<i64, DbError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let tx = self.conn.transaction()?;
        let version: i64 = tx.query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM config",
            [],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO config (id, version, json, updated_at) VALUES (1, ?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET version = excluded.version,
                                           json = excluded.json,
                                           updated_at = excluded.updated_at",
            params![version, json, now],
        )?;
        tx.commit()?;
        Ok(version)
    }

    /// Current schema version stored in the database.
    pub fn schema_version(&self) -> Result<i64, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_version",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0))
    }

    pub fn insert_recording(&self, recording: &NewRecording) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO recordings
                (camera, path, start_time, end_time, duration, motion, objects,
                 stream_type, local_date, local_hour)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                recording.camera,
                recording.path,
                recording.start_time,
                recording.end_time,
                recording.duration,
                recording.motion,
                recording.objects,
                recording.stream_type,
                recording.local_date,
                recording.local_hour,
            ],
        )?;

        Ok(())
    }

    pub fn recordings_between(
        &self,
        camera: &str,
        start: f64,
        end: f64,
    ) -> Result<Vec<RecordingRow>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT id, camera, path, start_time, end_time, duration, motion,
                    objects, stream_type, local_date, local_hour
             FROM recordings
             WHERE camera = ?1 AND end_time >= ?2 AND start_time <= ?3
             ORDER BY start_time",
        )?;

        let rows = statement.query_map(params![camera, start, end], map_recording)?;
        let mut recordings = Vec::new();
        for row in rows {
            recordings.push(row?);
        }

        Ok(recordings)
    }

    /// Recording covering `time`, preferring `main` over `sub`.
    pub fn recording_at(&self, camera: &str, time: f64) -> Result<Option<RecordingRow>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT id, camera, path, start_time, end_time, duration, motion,
                    objects, stream_type, local_date, local_hour
             FROM recordings
             WHERE camera = ?1 AND start_time <= ?2 AND end_time >= ?2
             ORDER BY stream_type ASC, start_time DESC
             LIMIT 1",
        )?;

        let mut rows = statement.query_map(params![camera, time], map_recording)?;

        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn recordings_before(&self, cutoff: f64) -> Result<Vec<RecordingRow>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT id, camera, path, start_time, end_time, duration, motion,
                    objects, stream_type, local_date, local_hour
             FROM recordings
             WHERE start_time < ?1
             ORDER BY start_time",
        )?;

        let rows = statement.query_map(params![cutoff], map_recording)?;
        let mut recordings = Vec::new();
        for row in rows {
            recordings.push(row?);
        }

        Ok(recordings)
    }

    /// Recording rows with start_time in [after, before), optionally per camera (M20.16).
    pub fn recordings_in_range(
        &self,
        camera: Option<&str>,
        after: f64,
        before: f64,
    ) -> Result<Vec<RecordingRow>, DbError> {
        let mut statement = match camera {
            Some(_) => self.conn.prepare(
                "SELECT id, camera, path, start_time, end_time, duration, motion, objects,
                        stream_type, local_date, local_hour
                 FROM recordings
                 WHERE camera = ?1 AND start_time >= ?2 AND start_time < ?3
                 ORDER BY start_time",
            )?,
            None => self.conn.prepare(
                "SELECT id, camera, path, start_time, end_time, duration, motion, objects,
                        stream_type, local_date, local_hour
                 FROM recordings
                 WHERE start_time >= ?1 AND start_time < ?2
                 ORDER BY start_time",
            )?,
        };
        let rows = match camera {
            Some(name) => statement.query_map(params![name, after, before], map_recording)?,
            None => statement.query_map(params![after, before], map_recording)?,
        };
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn delete_recordings(&self, ids: &[i64]) -> Result<(), DbError> {
        if ids.is_empty() {
            return Ok(());
        }
        // P1.10: one transaction instead of one implicit transaction per row.
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut statement = tx.prepare("DELETE FROM recordings WHERE id = ?1")?;
            for id in ids {
                statement.execute(params![id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Insert or update an event (started/updated/ended).
    pub fn upsert_event(&self, event: &EventRow) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO events
                (id, camera, label, sub_label, start_time, end_time, false_positive,
                 zones, entered_zones, has_clip, has_snapshot, snapshot_path,
                 recognized_license_plate, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(id) DO UPDATE SET
                camera = excluded.camera,
                label = excluded.label,
                sub_label = excluded.sub_label,
                start_time = excluded.start_time,
                end_time = excluded.end_time,
                false_positive = excluded.false_positive,
                zones = excluded.zones,
                entered_zones = excluded.entered_zones,
                has_clip = excluded.has_clip,
                has_snapshot = excluded.has_snapshot,
                snapshot_path = excluded.snapshot_path,
                recognized_license_plate = excluded.recognized_license_plate,
                data = excluded.data",
            params![
                event.id,
                event.camera,
                event.label,
                event.sub_label,
                event.start_time,
                event.end_time,
                event.false_positive.map(i64::from),
                serde_json::to_string(&event.zones).unwrap_or_else(|_| "[]".into()),
                serde_json::to_string(&event.entered_zones).unwrap_or_else(|_| "[]".into()),
                i64::from(event.has_clip),
                i64::from(event.has_snapshot),
                event.snapshot_path,
                event.recognized_license_plate,
                event.data.to_string(),
            ],
        )?;

        Ok(())
    }

    pub fn events(&self, query: &EventsQuery) -> Result<Vec<EventRow>, DbError> {
        let limit = query.limit.unwrap_or(100).clamp(1, 1000) as i64;

        let mut statement = self.conn.prepare(
            "SELECT id, camera, label, sub_label, start_time, end_time, false_positive,
                    zones, entered_zones, has_clip, has_snapshot, snapshot_path,
                    recognized_license_plate, data
             FROM events
             WHERE (?1 IS NULL OR camera = ?1)
               AND (?2 IS NULL OR label = ?2)
               AND (?3 IS NULL OR sub_label = ?3)
               AND (?4 IS NULL OR start_time >= ?4)
               AND (?5 IS NULL OR start_time <= ?5)
               AND (?6 IS NULL OR recognized_license_plate = ?6)
             ORDER BY start_time DESC
             LIMIT ?7 OFFSET ?8",
        )?;

        let rows = statement.query_map(
            params![
                query.camera.as_deref(),
                query.label.as_deref(),
                query.sub_label.as_deref(),
                query.after,
                query.before,
                query.plate.as_deref(),
                limit,
                query.offset.unwrap_or(0) as i64,
            ],
            map_event,
        )?;

        let mut events = Vec::new();
        for row in rows {
            events.push(row?);
        }

        Ok(events)
    }

    /// Distinct recognized names, for `/api/sub_labels`.
    pub fn sub_labels(&self, camera: Option<&str>) -> Result<Vec<String>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT sub_label FROM events
                 WHERE sub_label IS NOT NULL
                   AND (?1 IS NULL OR camera = ?1)
                 ORDER BY sub_label",
        )?;

        let rows = statement.query_map(params![camera], |row| row.get::<_, String>(0))?;

        let mut labels = Vec::new();
        for row in rows {
            labels.push(row?);
        }

        Ok(labels)
    }

    pub fn review_status(&self, event_id: &str) -> Result<Option<String>, DbError> {
        let mut statement = self
            .conn
            .prepare("SELECT status FROM review WHERE event_id = ?1")?;
        let mut rows = statement.query_map(params![event_id], |row| row.get::<_, String>(0))?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn set_review(
        &self,
        event_id: &str,
        status: &str,
        note: Option<&str>,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO review (event_id, status, reviewed_at, note)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(event_id) DO UPDATE SET
                status = excluded.status,
                reviewed_at = excluded.reviewed_at,
                note = excluded.note",
            params![
                event_id,
                status,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0),
                note
            ],
        )?;
        Ok(())
    }

    /// Events with review status, newest first.
    pub fn timeline(
        &self,
        camera: Option<&str>,
        status: Option<&str>,
        after: Option<f64>,
        limit: usize,
        event_ids_json: Option<&str>,
    ) -> Result<Vec<(EventRow, Option<String>)>, DbError> {
        // P1.5: person filter lives in SQL (before LIMIT) so pagination is
        // correct even when the person's events are older than the newest N.
        let mut statement = self.conn.prepare(
            "SELECT e.id, e.camera, e.label, e.sub_label, e.start_time, e.end_time,
                    e.false_positive, e.zones, e.entered_zones, e.has_clip,
                    e.has_snapshot, e.snapshot_path, e.recognized_license_plate, e.data, r.status
             FROM events e
             LEFT JOIN review r ON r.event_id = e.id
             WHERE (?1 IS NULL OR e.camera = ?1)
               AND (?2 IS NULL OR r.status = ?2)
               AND (?3 IS NULL OR e.start_time >= ?3)
               AND (?5 IS NULL OR e.id IN (SELECT value FROM json_each(?5)))
             ORDER BY e.start_time DESC
             LIMIT ?4",
        )?;

        let rows = statement.query_map(
            params![camera, status, after, limit as i64, event_ids_json],
            |row| {
                let event = EventRow {
                    id: row.get(0)?,
                    camera: row.get(1)?,
                    label: row.get(2)?,
                    sub_label: row.get(3)?,
                    start_time: row.get(4)?,
                    end_time: row.get(5)?,
                    false_positive: row.get::<_, Option<i64>>(6)?.map(|value| value != 0),
                    zones: serde_json::from_str(&row.get::<_, String>(7)?).unwrap_or_default(),
                    entered_zones: serde_json::from_str(&row.get::<_, String>(8)?)
                        .unwrap_or_default(),
                    has_clip: row.get::<_, i64>(9)? != 0,
                    has_snapshot: row.get::<_, i64>(10)? != 0,
                    snapshot_path: row.get(11)?,
                    recognized_license_plate: row.get(12)?,
                    data: serde_json::from_str(&row.get::<_, String>(13)?).unwrap_or_default(),
                };
                let status: Option<String> = row.get(14)?;
                Ok((event, status))
            },
        )?;

        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }

    /// Daily counts, optionally filtered by camera.
    pub fn event_summary_days(
        &self,
        camera: Option<&str>,
        after: Option<f64>,
    ) -> Result<Vec<EventSummaryDay>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT strftime('%Y-%m-%d', start_time, 'unixepoch', 'localtime') AS day,
                    COUNT(*)
             FROM events
             WHERE (?1 IS NULL OR camera = ?1)
               AND (?2 IS NULL OR start_time >= ?2)
             GROUP BY day
             ORDER BY day DESC",
        )?;

        let rows = statement.query_map(params![camera, after], |row| {
            Ok(EventSummaryDay {
                day: row.get(0)?,
                count: row.get(1)?,
            })
        })?;

        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }

        Ok(result)
    }

    /// Counts grouped by camera and label.
    pub fn event_summary_labels(
        &self,
        camera: Option<&str>,
        after: Option<f64>,
    ) -> Result<Vec<EventSummaryLabel>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT label, camera, COUNT(*)
             FROM events
             WHERE (?1 IS NULL OR camera = ?1)
               AND (?2 IS NULL OR start_time >= ?2)
             GROUP BY label, camera
             ORDER BY COUNT(*) DESC",
        )?;

        let rows = statement.query_map(params![camera, after], |row| {
            Ok(EventSummaryLabel {
                label: row.get(0)?,
                camera: row.get(1)?,
                count: row.get(2)?,
            })
        })?;

        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }

        Ok(result)
    }

    pub fn event(&self, id: &str) -> Result<Option<EventRow>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT id, camera, label, sub_label, start_time, end_time, false_positive,
                    zones, entered_zones, has_clip, has_snapshot, snapshot_path,
                    recognized_license_plate, data
             FROM events
             WHERE id = ?1
             LIMIT 1",
        )?;

        let mut rows = statement.query_map(params![id], map_event)?;

        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    /// Delete an event row; returns `true` when it existed.
    /// P0.6: delete an event and all dependent rows in one transaction.
    fn delete_event_cascade(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<bool, DbError> {
        let rows = tx.execute("DELETE FROM events WHERE id = ?1", params![id])?;
        if rows > 0 {
            tx.execute("DELETE FROM review WHERE event_id = ?1", params![id])?;
            tx.execute(
                "DELETE FROM event_embeddings WHERE event_id = ?1",
                params![id],
            )?;
        }
        Ok(rows > 0)
    }

    pub fn delete_event(&self, id: &str) -> Result<bool, DbError> {
        let tx = self.conn.unchecked_transaction()?;
        let deleted = Self::delete_event_cascade(&tx, id)?;
        tx.commit()?;
        Ok(deleted)
    }

    /// Apply false-positive flag to many ids in one transaction.
    pub fn set_events_false_positive(&self, ids: &[String], value: bool) -> Result<usize, DbError> {
        let mut updated = 0;
        let transaction = self.conn.unchecked_transaction()?;

        for id in ids {
            updated += transaction.execute(
                "UPDATE events SET false_positive = ?2 WHERE id = ?1",
                params![id, i64::from(value)],
            )?;
        }

        transaction.commit()?;
        Ok(updated)
    }

    /// Delete many events in one transaction. Returns the number removed.
    /// Event IDs with start_time in [after, before) (M20.15).
    pub fn event_ids_in_range(&self, after: f64, before: f64) -> Result<Vec<String>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM events WHERE start_time >= ?1 AND start_time < ?2 ORDER BY start_time",
        )?;
        let rows = stmt.query_map(params![after, before], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn delete_events(&self, ids: &[String]) -> Result<usize, DbError> {
        let mut deleted = 0;
        let transaction = self.conn.unchecked_transaction()?;

        for id in ids {
            if Self::delete_event_cascade(&transaction, id)? {
                deleted += 1;
            }
        }

        transaction.commit()?;
        Ok(deleted)
    }

    pub fn set_event_false_positive(&self, id: &str, value: bool) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE events SET false_positive = ?2 WHERE id = ?1",
            params![id, i64::from(value)],
        )?;

        Ok(())
    }

    /// Merge classification attributes into `events.data` JSON.
    pub fn set_event_attributes(
        &self,
        id: &str,
        attributes: &serde_json::Value,
    ) -> Result<bool, DbError> {
        let mut data: serde_json::Value = self.conn.query_row(
            "SELECT data FROM events WHERE id = ?1",
            params![id],
            |row| {
                row.get::<_, String>(0)
                    .map(|value| serde_json::from_str(&value).unwrap_or(serde_json::Value::Null))
            },
        )?;

        let object = data
            .as_object_mut()
            .ok_or_else(|| rusqlite::Error::InvalidQuery)?;

        match attributes {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    object.insert(key.clone(), value.clone());
                }
            }
            _ => {
                object.insert("classification".to_string(), attributes.clone());
            }
        }

        Ok(self.conn.execute(
            "UPDATE events SET data = ?2 WHERE id = ?1",
            params![
                id,
                serde_json::to_string(&data).map_err(|error| {
                    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
                })?
            ],
        )? > 0)
    }

    /// Generic settings store (JSON values) used by UI-configurable options.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>, DbError> {
        let mut statement = self
            .conn
            .prepare("SELECT value FROM settings WHERE key = ?1")?;
        let mut rows = statement.query_map(params![key], |row| row.get::<_, String>(0))?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), DbError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(0.0);
        self.conn.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value,
                                           updated_at = excluded.updated_at",
            params![key, value, now],
        )?;
        Ok(())
    }

    /// Stored motion-config override for a camera (JSON) or `None`.
    pub fn get_motion_config(&self, camera: &str) -> Result<Option<String>, DbError> {
        let mut statement = self
            .conn
            .prepare("SELECT config FROM motion_config WHERE camera = ?1")?;
        let mut rows = statement.query_map(params![camera], |row| row.get::<_, String>(0))?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn set_motion_config(&self, camera: &str, config: &str) -> Result<(), DbError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(0.0);
        self.conn.execute(
            "INSERT INTO motion_config (camera, config, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(camera) DO UPDATE SET config = excluded.config,
                                             updated_at = excluded.updated_at",
            params![camera, config, now],
        )?;
        Ok(())
    }

    pub fn clear_motion_config(&self, camera: &str) -> Result<(), DbError> {
        self.conn.execute(
            "DELETE FROM motion_config WHERE camera = ?1",
            params![camera],
        )?;
        Ok(())
    }

    /// Store an embedding vector for an event (f32 little-endian blob).
    pub fn set_embedding(
        &self,
        event_id: &str,
        embedding: &[f32],
        model: &str,
    ) -> Result<(), DbError> {
        let blob: Vec<u8> = embedding
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(0.0);
        self.conn.execute(
            "INSERT INTO event_embeddings (event_id, embedding, model, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(event_id) DO UPDATE SET
                embedding = excluded.embedding, model = excluded.model,
                created_at = excluded.created_at",
            params![event_id, blob, model, now],
        )?;
        Ok(())
    }

    /// Cosine-similarity search over stored event embeddings. Returns
    /// `(event_id, score)` pairs sorted by descending similarity.
    pub fn search_similar(
        &self,
        query: &[f32],
        model: &str,
        limit: usize,
    ) -> Result<Vec<(String, f32)>, DbError> {
        let mut statement = self
            .conn
            .prepare("SELECT event_id, embedding FROM event_embeddings WHERE model = ?1")?;
        let rows = statement.query_map(params![model], |row| {
            let id: String = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            Ok((id, blob))
        })?;

        // P1.9: precompute the query norm once and skip wrong-sized blobs
        // before decoding them — avoids deserializing every stored vector.
        let expected_bytes = query.len() * 4;
        let q_norm: f32 = query.iter().map(|value| value * value).sum();
        let q_len = q_norm.sqrt();
        let mut results: Vec<(String, f32)> = Vec::new();
        for row in rows {
            let (id, blob) = row?;
            if blob.len() != expected_bytes || q_len == 0.0 {
                continue;
            }
            let mut dot = 0.0f32;
            let mut s_norm = 0.0f32;
            for (chunk, a) in blob.chunks_exact(4).zip(query.iter()) {
                let b = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                dot += a * b;
                s_norm += b * b;
            }
            let denom = q_len * s_norm.sqrt();
            if denom > 0.0 {
                results.push((id, dot / denom));
            }
        }
        results.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        results.truncate(limit);
        Ok(results)
    }

    pub fn set_license_plate(&self, id: &str, plate: &str) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE events SET recognized_license_plate = ?2 WHERE id = ?1",
            params![id, plate],
        )?;
        Ok(())
    }

    pub fn clear_license_plate(&self, id: &str) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE events SET recognized_license_plate = NULL WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn set_event_snapshot(&self, id: &str, path: &str) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE events SET has_snapshot = 1, snapshot_path = ?2 WHERE id = ?1",
            params![id, path],
        )?;

        Ok(())
    }

    pub fn all_recordings(&self) -> Result<Vec<RecordingRow>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT id, camera, path, start_time, end_time, duration, motion,
                    objects, stream_type, local_date, local_hour
             FROM recordings
             ORDER BY start_time",
        )?;

        let rows = statement.query_map([], map_recording)?;
        let mut recordings = Vec::new();
        for row in rows {
            recordings.push(row?);
        }

        Ok(recordings)
    }

    /// Timestamp of the most recent recording segment for a camera (M19.4).
    pub fn last_segment_time(&self, camera: &str) -> Result<Option<f64>, DbError> {
        Ok(self.conn.query_row(
            "SELECT MAX(start_time) FROM recordings WHERE camera = ?1",
            params![camera],
            |row| row.get::<_, Option<f64>>(0),
        )?)
    }

    /// Most recent segment timestamp per camera in one query (M24.1).
    pub fn last_segment_times(&self) -> Result<std::collections::BTreeMap<String, f64>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT camera, MAX(start_time) FROM recordings GROUP BY camera")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<f64>>(1)?))
        })?;
        let mut out = std::collections::BTreeMap::new();
        for row in rows {
            if let (name, Some(ts)) = row? {
                out.insert(name, ts);
            }
        }
        Ok(out)
    }

    pub fn summary(&self, camera: &str) -> Result<Vec<DaySummary>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT local_date, local_hour, MIN(start_time), SUM(duration), SUM(motion), SUM(objects)
             FROM recordings
             WHERE camera = ?1
             GROUP BY local_date, local_hour
             ORDER BY local_date DESC, local_hour DESC",
        )?;

        let rows = statement.query_map(params![camera], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, f64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;

        let mut days: Vec<DaySummary> = Vec::new();

        for row in rows {
            let (day, hour, start_time, duration, motion, objects) = row?;

            if days.last().map(|entry| entry.day != day).unwrap_or(true) {
                days.push(DaySummary {
                    day: day.clone(),
                    events: 0,
                    hours: Vec::new(),
                });
            }

            days.last_mut().unwrap().hours.push(HourSummary {
                hour,
                start_time,
                duration: duration.round() as u32,
                motion: motion as u32,
                objects: objects as u32,
                events: 0,
            });
        }

        Ok(days)
    }
}

fn map_recording(row: &rusqlite::Row<'_>) -> rusqlite::Result<RecordingRow> {
    Ok(RecordingRow {
        id: row.get(0)?,
        camera: row.get(1)?,
        path: row.get(2)?,
        start_time: row.get(3)?,
        end_time: row.get(4)?,
        duration: row.get(5)?,
        motion: row.get::<_, i64>(6)? as u32,
        objects: row.get::<_, i64>(7)? as u32,
        stream_type: row.get(8)?,
        local_date: row.get(9)?,
        local_hour: row.get(10)?,
    })
}

fn map_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<EventRow> {
    let zones: String = row.get(7)?;
    let entered_zones: String = row.get(8)?;
    let plate: Option<String> = row.get(12)?;
    let data: String = row.get(13)?;

    Ok(EventRow {
        id: row.get(0)?,
        camera: row.get(1)?,
        label: row.get(2)?,
        sub_label: row.get(3)?,
        start_time: row.get(4)?,
        end_time: row.get(5)?,
        false_positive: row.get::<_, Option<i64>>(6)?.map(|value| value != 0),
        zones: serde_json::from_str(&zones).unwrap_or_default(),
        entered_zones: serde_json::from_str(&entered_zones).unwrap_or_default(),
        has_clip: row.get::<_, i64>(9)? != 0,
        has_snapshot: row.get::<_, i64>(10)? != 0,
        snapshot_path: row.get(11)?,
        recognized_license_plate: plate,
        data: serde_json::from_str(&data).unwrap_or(serde_json::Value::Null),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versioned_migrations_are_idempotent() {
        let path =
            std::env::temp_dir().join(format!("strazh-migrate-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = RecordDb::open(&path).unwrap();
            assert_eq!(db.schema_version().unwrap(), RecordDb::SCHEMA_VERSION);
            db.set_setting("camera_names", "{}").unwrap();
        }
        // Re-open (simulates process restart) — must not fail or re-run DDL.
        {
            let db = RecordDb::open(&path).unwrap();
            assert_eq!(db.schema_version().unwrap(), RecordDb::SCHEMA_VERSION);
            assert_eq!(db.get_setting("camera_names").unwrap().unwrap(), "{}");
            let versions: i64 = db
                .conn
                .query_row("SELECT COUNT(*) FROM schema_version", [], |row| row.get(0))
                .unwrap();
            assert_eq!(versions, RecordDb::SCHEMA_VERSION);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn online_backup_and_restore_roundtrip() {
        let dir = std::env::temp_dir().join(format!("strazh-backup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let live = dir.join("live.db");
        let backup = dir.join("backup.db");
        let restored = dir.join("restored.db");

        {
            let db = RecordDb::open(&live).unwrap();
            db.set_setting("camera_names", r#"{"cam":"Тест"}"#).unwrap();
            db.insert_recording(&NewRecording {
                camera: "cam".into(),
                path: "/tmp/cam@1.mp4".into(),
                start_time: 100.0,
                end_time: 110.0,
                duration: 10.0,
                motion: 0,
                objects: 1,
                stream_type: "main".into(),
                local_date: "2026-12-24".into(),
                local_hour: "12".into(),
            })
            .unwrap();
        }

        RecordDb::backup_to(&live, &backup).unwrap();
        assert!(backup.exists());
        RecordDb::restore_from(&backup, &restored).unwrap();

        let db = RecordDb::open(&restored).unwrap();
        assert_eq!(
            db.get_setting("camera_names").unwrap().unwrap(),
            r#"{"cam":"Тест"}"#
        );
        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM recordings", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn recording(path: &str, start: f64, day: &str, hour: &str) -> NewRecording {
        NewRecording {
            camera: "cam".into(),
            path: path.into(),
            start_time: start,
            end_time: start + 10.0,
            duration: 10.0,
            motion: 1,
            objects: 2,
            stream_type: "main".into(),
            local_date: day.into(),
            local_hour: hour.into(),
        }
    }

    #[test]
    fn inserts_and_reads_recording() {
        let db = RecordDb::in_memory().unwrap();
        db.insert_recording(&recording("/rec/a.mp4", 100.0, "2026-12-05", "03"))
            .unwrap();

        let rows = db.recordings_between("cam", 90.0, 120.0).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, "/rec/a.mp4");
        assert_eq!(rows[0].motion, 1);
        assert_eq!(rows[0].objects, 2);
    }

    #[test]
    fn summary_groups_by_local_date_and_hour() {
        let db = RecordDb::in_memory().unwrap();
        db.insert_recording(&recording("/rec/a.mp4", 100.0, "2026-12-05", "03"))
            .unwrap();
        db.insert_recording(&recording("/rec/b.mp4", 110.0, "2026-12-05", "03"))
            .unwrap();
        db.insert_recording(&recording("/rec/c.mp4", 200.0, "2026-12-05", "04"))
            .unwrap();
        db.insert_recording(&recording("/rec/d.mp4", 300.0, "2026-12-04", "23"))
            .unwrap();

        let days = db.summary("cam").unwrap();
        assert_eq!(days.len(), 2);
        assert_eq!(days[0].day, "2026-12-05");
        assert_eq!(days[0].hours.len(), 2);
        assert_eq!(days[0].hours[0].hour, "04");
        assert_eq!(days[0].hours[1].hour, "03");
        assert_eq!(days[0].hours[1].duration, 20);
        assert!((days[0].hours[1].start_time - 100.0).abs() < 1e-6);
        assert_eq!(days[1].day, "2026-12-04");
    }

    #[test]
    fn finds_recording_at_time_preferring_main() {
        let db = RecordDb::in_memory().unwrap();
        let mut sub = recording("/rec/sub.mp4", 100.0, "2026-12-05", "03");
        sub.stream_type = "sub".into();
        db.insert_recording(&sub).unwrap();
        db.insert_recording(&recording("/rec/main.mp4", 100.0, "2026-12-05", "03"))
            .unwrap();

        let row = db.recording_at("cam", 105.0).unwrap().unwrap();
        assert_eq!(row.path, "/rec/main.mp4");

        assert!(db.recording_at("cam", 500.0).unwrap().is_none());
    }

    #[test]
    fn finds_and_deletes_old_recordings() {
        let db = RecordDb::in_memory().unwrap();
        db.insert_recording(&recording("/rec/old.mp4", 100.0, "2026-12-01", "03"))
            .unwrap();
        db.insert_recording(&recording("/rec/new.mp4", 500.0, "2026-12-05", "03"))
            .unwrap();

        let old = db.recordings_before(200.0).unwrap();
        assert_eq!(old.len(), 1);
        assert_eq!(old[0].path, "/rec/old.mp4");

        db.delete_recordings(&[old[0].id]).unwrap();
        assert!(db.recordings_before(200.0).unwrap().is_empty());
    }

    #[test]
    fn upserts_and_queries_events() {
        fn event(id: &str, camera: &str, label: &str, start: f64) -> EventRow {
            EventRow {
                id: id.into(),
                camera: camera.into(),
                label: label.into(),
                sub_label: None,
                start_time: start,
                end_time: None,
                false_positive: None,
                zones: vec!["yard".into()],
                entered_zones: Vec::new(),
                has_clip: false,
                has_snapshot: false,
                snapshot_path: None,
                recognized_license_plate: None,
                data: serde_json::json!({"score": 0.9}),
            }
        }

        let db = RecordDb::in_memory().unwrap();
        let mut first = event("a", "cam", "person", 100.0);
        db.upsert_event(&first).unwrap();
        first.end_time = Some(110.0);
        first.has_clip = true;
        db.upsert_event(&first).unwrap();
        db.upsert_event(&event("b", "cam", "car", 200.0)).unwrap();
        db.upsert_event(&event("c", "other", "person", 300.0))
            .unwrap();
        // P0.1: recognized plate must survive upsert (including ON CONFLICT).
        let mut plated = event("d", "cam", "car", 120.0);
        plated.recognized_license_plate = Some("A123BC77".into());
        db.upsert_event(&plated).unwrap();
        plated.recognized_license_plate = Some("A999BC77".into());
        db.upsert_event(&plated).unwrap();

        let stored = db.event("a").unwrap().unwrap();
        assert_eq!(stored.end_time, Some(110.0));
        assert!(stored.has_clip);
        assert_eq!(stored.zones, vec!["yard".to_string()]);
        assert_eq!(
            db.event("d").unwrap().unwrap().recognized_license_plate,
            Some("A999BC77".into())
        );

        let people = db
            .events(&EventsQuery {
                camera: Some("cam".into()),
                label: Some("person".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(people.len(), 1);
        assert_eq!(people[0].id, "a");

        first.sub_label = Some("alice".into());
        db.upsert_event(&first).unwrap();
        let named = db
            .events(&EventsQuery {
                sub_label: Some("alice".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(named.len(), 1);
        assert_eq!(db.sub_labels(None).unwrap(), vec!["alice"]);

        let recent = db
            .events(&EventsQuery {
                after: Some(150.0),
                limit: Some(1),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, "c");

        db.set_event_false_positive("a", true).unwrap();
        assert_eq!(db.event("a").unwrap().unwrap().false_positive, Some(true));

        // P0.6: dependent rows must be removed together with the event.
        db.set_review("c", "alert", None).unwrap();
        db.set_embedding("c", &[0.1, 0.2], "semantic").unwrap();
        assert!(db.delete_event("c").unwrap());
        assert!(db.event("c").unwrap().is_none());
        assert_eq!(db.review_status("c").unwrap(), None);
        assert!(db
            .search_similar(&[0.1, 0.2], "semantic", 10)
            .unwrap()
            .into_iter()
            .all(|(id, _)| id != "c"));
        assert!(!db.delete_event("missing").unwrap());

        db.set_event_snapshot("b", "/snap/b.jpg").unwrap();
        let b = db.event("b").unwrap().unwrap();
        assert!(b.has_snapshot);
        assert_eq!(b.snapshot_path.as_deref(), Some("/snap/b.jpg"));
    }
}
