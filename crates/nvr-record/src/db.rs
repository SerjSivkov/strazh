//! SQLite index for recordings and events.
//!
//! The schema is a compatible subset of Frigate's: `recordings` and `events`
//! with indexes on camera/time. WAL is enabled so the API can read while the
//! recorder writes.

use std::path::Path;

use rusqlite::{params, Connection};
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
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

pub struct RecordDb {
    conn: Connection,
}

impl RecordDb {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = Connection::open(path)?;
        let db = Self { conn };
        db.init()?;
        Ok(db)
    }

    pub fn in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.init()?;
        Ok(db)
    }

    fn init(&self) -> Result<(), DbError> {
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
                data TEXT NOT NULL DEFAULT '{}'
            );
            CREATE INDEX IF NOT EXISTS idx_events_camera_time
                ON events(camera, start_time);
            ",
        )?;

        Ok(())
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

    pub fn delete_recordings(&self, ids: &[i64]) -> Result<(), DbError> {
        for id in ids {
            self.conn
                .execute("DELETE FROM recordings WHERE id = ?1", params![id])?;
        }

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

    pub fn summary(&self, camera: &str) -> Result<Vec<DaySummary>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT local_date, local_hour, SUM(duration), SUM(motion), SUM(objects)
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
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;

        let mut days: Vec<DaySummary> = Vec::new();

        for row in rows {
            let (day, hour, duration, motion, objects) = row?;

            if days.last().map(|entry| entry.day != day).unwrap_or(true) {
                days.push(DaySummary {
                    day: day.clone(),
                    events: 0,
                    hours: Vec::new(),
                });
            }

            days.last_mut().unwrap().hours.push(HourSummary {
                hour,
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
