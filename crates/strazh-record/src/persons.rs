//! Person identity tied to events: unknown persons, embedding matching and
//! manual correction. See architecture/adr-0012-person-identity.md.

use rusqlite::{params, Connection};
use thiserror::Error;

/// A known (confirmed) or unknown (auto-created) person.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub known: bool,
    pub created_at: f64,
    pub event_count: usize,
    pub embedding_count: usize,
}

#[derive(Debug, Error)]
pub enum PersonError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("invalid embedding")]
    InvalidEmbedding,
}

pub struct PersonStore {
    conn: Connection,
}

impl PersonStore {
    pub fn new(conn: &Connection) -> Result<Self, PersonError> {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS persons (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                known INTEGER NOT NULL DEFAULT 0,
                created_at REAL NOT NULL
            );
            CREATE TABLE IF NOT EXISTS person_embeddings (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                person_id TEXT NOT NULL REFERENCES persons(id),
                embedding BLOB NOT NULL,
                event_id TEXT,
                created_at REAL NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_person_embeddings_person
                ON person_embeddings(person_id);
            CREATE TABLE IF NOT EXISTS event_persons (
                event_id TEXT NOT NULL,
                person_id TEXT NOT NULL,
                PRIMARY KEY (event_id, person_id)
            );
            CREATE INDEX IF NOT EXISTS idx_event_persons_person
                ON event_persons(person_id);
            ",
        )?;

        Ok(Self {
            conn: Connection::open_in_memory()?,
        })
    }

    /// Attach identity tables to an existing connection by opening the same
    /// database file. Used by the API (the main `RecordDb` owns the WAL).
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, PersonError> {
        // P1.7: avoid re-running DDL/WAL PRAGMAs on every request.
        static INITIALIZED: std::sync::OnceLock<
            std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
        > = std::sync::OnceLock::new();
        let key =
            std::fs::canonicalize(path.as_ref()).unwrap_or_else(|_| path.as_ref().to_path_buf());
        let conn = Connection::open(path)?;
        let set =
            INITIALIZED.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
        let mut guard = set
            .lock()
            .map_err(|_| PersonError::Sqlite(rusqlite::Error::ExecuteReturnedResults))?;
        let schema_ok = guard.contains(&key)
            && conn
                .query_row(
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name='persons'",
                    [],
                    |_| Ok(()),
                )
                .is_ok();
        if schema_ok {
            drop(guard);
            return Ok(Self { conn });
        }
        conn.execute_batch(
            "
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;

            CREATE TABLE IF NOT EXISTS persons (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                known INTEGER NOT NULL DEFAULT 0,
                created_at REAL NOT NULL
            );
            CREATE TABLE IF NOT EXISTS person_embeddings (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                person_id TEXT NOT NULL REFERENCES persons(id),
                embedding BLOB NOT NULL,
                event_id TEXT,
                created_at REAL NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_person_embeddings_person
                ON person_embeddings(person_id);
            CREATE TABLE IF NOT EXISTS event_persons (
                event_id TEXT NOT NULL,
                person_id TEXT NOT NULL,
                PRIMARY KEY (event_id, person_id)
            );
            CREATE INDEX IF NOT EXISTS idx_event_persons_person
                ON event_persons(person_id);
            ",
        )?;
        guard.insert(key);

        Ok(Self { conn })
    }

    fn new_id() -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        format!("p_{:016x}", nanos)
    }

    fn now() -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(0.0)
    }

    pub fn persons(&self) -> Result<Vec<Person>, PersonError> {
        let mut statement = self.conn.prepare(
            "SELECT p.id, p.name, p.known, p.created_at,
                    (SELECT COUNT(*) FROM event_persons ep WHERE ep.person_id = p.id),
                    (SELECT COUNT(*) FROM person_embeddings pe WHERE pe.person_id = p.id)
             FROM persons p
             ORDER BY p.known DESC, p.name",
        )?;

        let rows = statement.query_map([], |row| {
            Ok(Person {
                id: row.get(0)?,
                name: row.get(1)?,
                known: row.get::<_, i64>(2)? != 0,
                created_at: row.get(3)?,
                event_count: row.get(4)?,
                embedding_count: row.get(5)?,
            })
        })?;

        let mut persons = Vec::new();
        for row in rows {
            persons.push(row?);
        }

        Ok(persons)
    }

    pub fn person(&self, id: &str) -> Result<Option<Person>, PersonError> {
        let mut statement = self.conn.prepare(
            "SELECT p.id, p.name, p.known, p.created_at,
                    (SELECT COUNT(*) FROM event_persons ep WHERE ep.person_id = p.id),
                    (SELECT COUNT(*) FROM person_embeddings pe WHERE pe.person_id = p.id)
             FROM persons p WHERE p.id = ?1",
        )?;

        let mut rows = statement.query_map(params![id], |row| {
            Ok(Person {
                id: row.get(0)?,
                name: row.get(1)?,
                known: row.get::<_, i64>(2)? != 0,
                created_at: row.get(3)?,
                event_count: row.get(4)?,
                embedding_count: row.get(5)?,
            })
        })?;

        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    /// P1.2: one query returning all person→event links, grouped by person.
    pub fn events_by_person(
        &self,
    ) -> Result<std::collections::HashMap<String, Vec<String>>, PersonError> {
        let mut statement = self.conn.prepare(
            "SELECT person_id, event_id FROM event_persons ORDER BY person_id, event_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut map: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for row in rows {
            let (person_id, event_id) = row?;
            map.entry(person_id).or_default().push(event_id);
        }
        Ok(map)
    }

    /// P1.1: one query mapping every event to its person name, instead of
    /// N×M queries in the log handler.
    pub fn event_person_names(
        &self,
    ) -> Result<std::collections::HashMap<String, (String, String)>, PersonError> {
        let mut statement = self.conn.prepare(
            "SELECT ep.event_id, p.name, p.id FROM event_persons ep
             JOIN persons p ON p.id = ep.person_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, String>(1)?, row.get::<_, String>(2)?),
            ))
        })?;
        let mut map = std::collections::HashMap::new();
        for row in rows {
            let (event_id, person) = row?;
            map.insert(event_id, person);
        }
        Ok(map)
    }

    pub fn event_ids(&self, person_id: &str) -> Result<Vec<String>, PersonError> {
        let mut statement = self
            .conn
            .prepare("SELECT event_id FROM event_persons WHERE person_id = ?1 ORDER BY event_id")?;
        let rows = statement.query_map(params![person_id], |row| row.get::<_, String>(0))?;

        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?);
        }

        Ok(ids)
    }

    pub fn embeddings(&self, person_id: &str) -> Result<Vec<Vec<f32>>, PersonError> {
        let mut statement = self
            .conn
            .prepare("SELECT embedding FROM person_embeddings WHERE person_id = ?1")?;
        let rows = statement.query_map(params![person_id], |row| {
            let blob: Vec<u8> = row.get(0)?;
            Ok(blob
                .chunks_exact(4)
                .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
                .collect())
        })?;

        let mut embeddings = Vec::new();
        for row in rows {
            embeddings.push(row?);
        }

        Ok(embeddings)
    }

    /// Find the closest person embedding within `threshold`.
    pub fn match_embedding(
        &self,
        embedding: &[f32],
        threshold: f32,
    ) -> Result<Option<(String, f32)>, PersonError> {
        let mut statement = self
            .conn
            .prepare("SELECT person_id, embedding FROM person_embeddings")?;
        let rows = statement.query_map([], |row| {
            let person_id: String = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            let stored: Vec<f32> = blob
                .chunks_exact(4)
                .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
                .collect();
            Ok((person_id, stored))
        })?;

        let mut best: Option<(String, f32)> = None;
        for row in rows {
            let (person_id, stored) = row?;
            if stored.len() != embedding.len() {
                continue;
            }

            let distance = strazh_detect::person_distance(embedding, &stored);
            if best
                .as_ref()
                .map(|(_, best)| distance < *best)
                .unwrap_or(true)
            {
                best = Some((person_id, distance));
            }
        }

        Ok(best.filter(|(_, distance)| *distance <= threshold))
    }

    /// Add a training embedding to a known person without an event link.
    pub fn add_embedding(&self, person_id: &str, embedding: &[f32]) -> Result<(), PersonError> {
        if self.person(person_id)?.is_none() {
            return Err(PersonError::InvalidEmbedding);
        }
        let blob: Vec<u8> = embedding
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        self.conn.execute(
            "INSERT INTO person_embeddings (person_id, embedding, event_id, created_at)
             VALUES (?1, ?2, NULL, datetime('now'))",
            params![person_id, blob],
        )?;
        Ok(())
    }

    /// Match an existing person or create an unknown one, then link the event.
    /// Returns `(person_id, known)`.
    pub fn link_event(
        &self,
        event_id: &str,
        embedding: &[f32],
        threshold: f32,
    ) -> Result<(String, bool), PersonError> {
        let (person_id, known) = match self.match_embedding(embedding, threshold)? {
            Some((id, _)) => {
                let person = self.person(&id)?.ok_or(PersonError::InvalidEmbedding)?;
                (id, person.known)
            }
            None => {
                let id = Self::new_id();
                let count: i64 =
                    self.conn
                        .query_row("SELECT COUNT(*) FROM persons", [], |row| row.get(0))?;
                let name = format!("Unknown {}", count + 1);

                self.conn.execute(
                    "INSERT INTO persons (id, name, known, created_at) VALUES (?1, ?2, 0, ?3)",
                    params![id, name, Self::now()],
                )?;
                (id, false)
            }
        };

        let blob: Vec<u8> = embedding
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        self.conn.execute(
            "INSERT INTO person_embeddings (person_id, embedding, event_id, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![person_id, blob, event_id, Self::now()],
        )?;
        self.conn.execute(
            "INSERT OR IGNORE INTO event_persons (event_id, person_id) VALUES (?1, ?2)",
            params![event_id, person_id],
        )?;

        Ok((person_id, known))
    }

    pub fn add_event(&self, person_id: &str, event_id: &str) -> Result<bool, PersonError> {
        if self.person(person_id)?.is_none() {
            return Ok(false);
        }

        let changed = self.conn.execute(
            "INSERT OR IGNORE INTO event_persons (event_id, person_id) VALUES (?1, ?2)",
            params![event_id, person_id],
        )?;

        Ok(changed > 0)
    }

    pub fn remove_event(&self, person_id: &str, event_id: &str) -> Result<bool, PersonError> {
        let changed = self.conn.execute(
            "DELETE FROM event_persons WHERE event_id = ?1 AND person_id = ?2",
            params![event_id, person_id],
        )?;

        Ok(changed > 0)
    }

    /// P1.4: remove all person links for a deleted event.
    pub fn remove_event_links(&self, event_id: &str) -> Result<usize, PersonError> {
        let changed = self.conn.execute(
            "DELETE FROM event_persons WHERE event_id = ?1",
            params![event_id],
        )?;
        Ok(changed)
    }

    pub fn delete(&self, person_id: &str) -> Result<bool, PersonError> {
        let transaction = self.conn.unchecked_transaction()?;
        transaction.execute(
            "DELETE FROM event_persons WHERE person_id = ?1",
            params![person_id],
        )?;
        transaction.execute(
            "DELETE FROM person_embeddings WHERE person_id = ?1",
            params![person_id],
        )?;
        let changed =
            transaction.execute("DELETE FROM persons WHERE id = ?1", params![person_id])?;
        transaction.commit()?;
        Ok(changed > 0)
    }

    pub fn update(
        &self,
        person_id: &str,
        name: Option<&str>,
        known: Option<bool>,
    ) -> Result<bool, PersonError> {
        let mut sets = Vec::new();
        let mut values: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();

        if let Some(name) = name {
            sets.push("name = ?");
            values.push(Box::new(name.to_string()));
        }
        if let Some(known) = known {
            sets.push("known = ?");
            values.push(Box::new(i64::from(known)));
        }

        if sets.is_empty() {
            return Ok(self.person(person_id)?.is_some());
        }

        values.push(Box::new(person_id.to_string()));
        let sql = format!("UPDATE persons SET {} WHERE id = ?", sets.join(", "));

        let params: Vec<&dyn rusqlite::ToSql> = values.iter().map(|value| value.as_ref()).collect();

        Ok(self.conn.execute(&sql, params.as_slice())? > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_unknown_person_and_links_events() {
        let store = PersonStore::open(":memory:").unwrap();
        let embedding = vec![1.0, 0.0, 0.0];

        let (id, known) = store.link_event("e1", &embedding, 0.2).unwrap();
        assert!(!known);
        assert_eq!(store.persons().unwrap()[0].name, "Unknown 1");

        let (same, _) = store.link_event("e2", &embedding, 0.2).unwrap();
        assert_eq!(id, same);
        assert_eq!(store.person(&id).unwrap().unwrap().event_count, 2);

        let (other, _) = store.link_event("e3", &[0.0, 1.0, 0.0], 0.2).unwrap();
        assert_ne!(id, other);
        assert_eq!(store.persons().unwrap().len(), 2);
    }

    #[test]
    fn manual_add_remove_and_rename() {
        let store = PersonStore::open(":memory:").unwrap();
        let (id, _) = store.link_event("e1", &[1.0, 0.0], 0.2).unwrap();

        assert!(store.update(&id, Some("Иван"), Some(true)).unwrap());
        let person = store.person(&id).unwrap().unwrap();
        assert_eq!(person.name, "Иван");
        assert!(person.known);

        assert!(store.add_event(&id, "e2").unwrap());
        assert_eq!(store.event_ids(&id).unwrap().len(), 2);

        assert!(store.remove_event(&id, "e1").unwrap());
        assert_eq!(store.event_ids(&id).unwrap(), vec!["e2"]);
    }
}
