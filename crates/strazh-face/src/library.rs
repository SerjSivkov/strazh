//! Face library: named embeddings persisted in SQLite.
//!
//! Training images live in `<faces_dir>/<name>/<file>` (Frigate's layout).
//! `sync_from_dir` embeds every new image and stores the vector; matching is
//! a nearest-neighbour search over the library.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{params, Connection};

use crate::embedding::distance;
use crate::pipeline::{recognize_faces, FaceConfig, FaceDetector, FaceEmbedder};
use crate::FaceError;

const IMAGE_EXTENSIONS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

pub struct FaceLibrary {
    conn: Connection,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FaceMatch {
    pub name: String,
    pub distance: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncStats {
    pub added: usize,
    pub skipped: usize,
    pub failed: usize,
    pub removed: usize,
}

impl FaceLibrary {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, FaceError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| FaceError::Db(error.to_string()))?;
        }

        // P1.7: avoid repeating DDL/WAL PRAGMAs for the same library path.
        static INITIALIZED: std::sync::OnceLock<
            std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
        > = std::sync::OnceLock::new();
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let set =
            INITIALIZED.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
        let fresh = set
            .lock()
            .map(|mut guard| guard.insert(key))
            .unwrap_or(true);
        let conn = Connection::open(path).map_err(db)?;
        let library = Self { conn };
        if fresh {
            library.init()?;
        }
        Ok(library)
    }

    pub fn in_memory() -> Result<Self, FaceError> {
        let conn = Connection::open_in_memory().map_err(db)?;
        let library = Self { conn };
        library.init()?;
        Ok(library)
    }

    fn init(&self) -> Result<(), FaceError> {
        self.conn
            .execute_batch(
                "
                PRAGMA journal_mode=WAL;
                PRAGMA synchronous=NORMAL;

                CREATE TABLE IF NOT EXISTS face_embeddings (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    path TEXT UNIQUE,
                    embedding BLOB NOT NULL,
                    created_at REAL NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_face_embeddings_name
                    ON face_embeddings(name);
                ",
            )
            .map_err(db)
    }

    pub fn insert(
        &self,
        name: &str,
        path: Option<&str>,
        embedding: &[f32],
    ) -> Result<i64, FaceError> {
        let blob = encode_embedding(embedding);

        self.conn
            .execute(
                "INSERT OR REPLACE INTO face_embeddings
                    (name, path, embedding, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![name, path, blob, now()],
            )
            .map_err(db)?;

        Ok(self.conn.last_insert_rowid())
    }

    pub fn contains_path(&self, path: &str) -> Result<bool, FaceError> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM face_embeddings WHERE path = ?1",
                params![path],
                |row| row.get(0),
            )
            .map_err(db)?;

        Ok(count > 0)
    }

    pub fn embeddings(&self) -> Result<Vec<(String, Vec<f32>)>, FaceError> {
        let mut statement = self
            .conn
            .prepare("SELECT name, embedding FROM face_embeddings")
            .map_err(db)?;

        let rows = statement
            .query_map([], |row| {
                let name: String = row.get(0)?;
                let blob: Vec<u8> = row.get(1)?;
                Ok((name, decode_embedding(&blob)))
            })
            .map_err(db)?;

        let mut embeddings = Vec::new();
        for row in rows {
            embeddings.push(row.map_err(db)?);
        }

        Ok(embeddings)
    }

    /// Nearest library entry within `threshold`.
    pub fn classify(
        &self,
        embedding: &[f32],
        threshold: f32,
    ) -> Result<Option<FaceMatch>, FaceError> {
        let mut best: Option<FaceMatch> = None;

        for (name, stored) in self.embeddings()? {
            if stored.len() != embedding.len() {
                continue;
            }

            let distance = distance(embedding, &stored);
            if best
                .as_ref()
                .map(|current| distance < current.distance)
                .unwrap_or(true)
            {
                best = Some(FaceMatch { name, distance });
            }
        }

        Ok(best.filter(|matched| matched.distance <= threshold))
    }

    pub fn names(&self) -> Result<Vec<String>, FaceError> {
        let mut statement = self
            .conn
            .prepare("SELECT DISTINCT name FROM face_embeddings ORDER BY name")
            .map_err(db)?;

        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(db)?;

        let mut names = Vec::new();
        for row in rows {
            names.push(row.map_err(db)?);
        }

        Ok(names)
    }

    /// `{name: [file names]}` for `/api/faces`.
    pub fn faces(&self) -> Result<BTreeMap<String, Vec<String>>, FaceError> {
        let mut statement = self
            .conn
            .prepare("SELECT name, path FROM face_embeddings ORDER BY name, path")
            .map_err(db)?;

        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(db)?;

        let mut faces: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for row in rows {
            let (name, path) = row.map_err(db)?;
            let file = path
                .as_deref()
                .and_then(|path| {
                    Path::new(path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(str::to_string)
                })
                .unwrap_or_default();
            faces.entry(name).or_default().push(file);
        }

        Ok(faces)
    }

    pub fn remove_name(&self, name: &str) -> Result<usize, FaceError> {
        self.conn
            .execute("DELETE FROM face_embeddings WHERE name = ?1", params![name])
            .map_err(db)
    }

    /// Remove rows whose training image no longer exists under `root`.
    pub fn prune_missing(&self, root: &Path) -> Result<usize, FaceError> {
        let mut statement = self
            .conn
            .prepare("SELECT id, path FROM face_embeddings WHERE path IS NOT NULL")
            .map_err(db)?;

        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(db)?;

        let mut missing = Vec::new();
        for row in rows {
            let (id, path) = row.map_err(db)?;
            if !root.join(&path).is_file() {
                missing.push(id);
            }
        }

        let mut removed = 0;
        for id in missing {
            self.conn
                .execute("DELETE FROM face_embeddings WHERE id = ?1", params![id])
                .map_err(db)?;
            removed += 1;
        }

        Ok(removed)
    }
}

/// Embed every new image under `<faces_dir>/<name>/`.
pub fn sync_from_dir(
    library: &FaceLibrary,
    faces_dir: &Path,
    detector: &mut dyn FaceDetector,
    embedder: &mut dyn FaceEmbedder,
    config: &FaceConfig,
) -> Result<SyncStats, FaceError> {
    let mut stats = SyncStats::default();

    let Ok(entries) = std::fs::read_dir(faces_dir) else {
        return Ok(stats);
    };

    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }

        let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name == "train" {
            continue;
        }

        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };

        for file in files.flatten() {
            let path = file.path();
            let extension = path
                .extension()
                .and_then(|extension| extension.to_str())
                .map(|extension| extension.to_ascii_lowercase())
                .unwrap_or_default();

            if !IMAGE_EXTENSIONS.contains(&extension.as_str()) {
                continue;
            }

            let relative = path
                .strip_prefix(faces_dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();

            if library.contains_path(&relative)? {
                stats.skipped += 1;
                continue;
            }

            let decoded = image::ImageReader::open(&path)
                .map_err(|error| FaceError::Image(error.to_string()))
                .and_then(|reader| {
                    reader
                        .decode()
                        .map_err(|error| FaceError::Image(error.to_string()))
                });

            let image = match decoded {
                Ok(image) => image,
                Err(error) => {
                    stats.failed += 1;
                    tracing::warn!(path = %path.display(), error = %error, "failed to decode face image");
                    continue;
                }
            };

            let rgb = image.to_rgb8();
            let (width, height) = rgb.dimensions();

            match recognize_faces(detector, embedder, rgb.as_raw(), width, height, config) {
                Ok(faces) if !faces.is_empty() => {
                    let best = faces
                        .iter()
                        .max_by(|left, right| {
                            left.detection.score.total_cmp(&right.detection.score)
                        })
                        .expect("non-empty");
                    library.insert(name, Some(&relative), &best.embedding)?;
                    stats.added += 1;
                }
                Ok(_) => {
                    stats.failed += 1;
                    tracing::warn!(path = %path.display(), "no face found in training image");
                }
                Err(error) => {
                    stats.failed += 1;
                    tracing::warn!(path = %path.display(), error = %error, "face embedding failed");
                }
            }
        }
    }

    stats.removed = library.prune_missing(faces_dir)?;
    Ok(stats)
}

fn encode_embedding(embedding: &[f32]) -> Vec<u8> {
    embedding
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn decode_embedding(blob: &[u8]) -> Vec<f32> {
    blob.chunks_exact(4)
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

fn db(error: rusqlite::Error) -> FaceError {
    FaceError::Db(error.to_string())
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::FACE_TEMPLATE;
    use crate::detect::FaceDetection;
    use strazh_core::Rect;

    struct OneFace;

    impl FaceDetector for OneFace {
        fn detect(
            &mut self,
            _rgb: &[u8],
            width: u32,
            height: u32,
        ) -> Result<Vec<FaceDetection>, FaceError> {
            Ok(vec![FaceDetection {
                rect: Rect::new(0, 0, width, height),
                score: 0.9,
                landmarks: FACE_TEMPLATE,
            }])
        }
    }

    struct FixedEmbedding(Vec<f32>);

    impl FaceEmbedder for FixedEmbedding {
        fn input_size(&self) -> u32 {
            8
        }

        fn embed(&mut self, _rgb: &[u8]) -> Result<Vec<f32>, FaceError> {
            Ok(self.0.clone())
        }
    }

    fn temp_root() -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "strazh-face-library-{}-{}",
            std::process::id(),
            unique
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn inserts_and_classifies() {
        let library = FaceLibrary::in_memory().unwrap();
        library
            .insert("alice", Some("alice/a.jpg"), &[1.0, 0.0, 0.0])
            .unwrap();
        library
            .insert("bob", Some("bob/b.jpg"), &[0.0, 1.0, 0.0])
            .unwrap();

        let matched = library.classify(&[0.9, 0.1, 0.0], 0.5).unwrap().unwrap();
        assert_eq!(matched.name, "alice");
        assert!(library.classify(&[0.0, 0.0, 1.0], 0.5).unwrap().is_none());

        assert_eq!(library.names().unwrap(), vec!["alice", "bob"]);
        let faces = library.faces().unwrap();
        assert_eq!(faces["alice"], vec!["a.jpg"]);
    }

    #[test]
    fn syncs_training_images_once() {
        let root = temp_root();
        let alice = root.join("alice");
        std::fs::create_dir_all(&alice).unwrap();

        let mut image = image::RgbImage::from_pixel(64, 64, image::Rgb([200, 150, 120]));
        for y in 0..64 {
            for x in 0..64 {
                image.put_pixel(
                    x,
                    y,
                    image::Rgb([if (x + y) % 2 == 0 { 40 } else { 220 }, 150, 120]),
                );
            }
        }
        image.save(alice.join("a.png")).unwrap();

        let library = FaceLibrary::open(root.join("faces.db")).unwrap();
        let mut detector = OneFace;
        let mut embedder = FixedEmbedding(vec![1.0, 0.0, 0.0, 0.0]);
        let config = FaceConfig::default();

        let stats = sync_from_dir(&library, &root, &mut detector, &mut embedder, &config).unwrap();
        assert_eq!(stats.added, 1);
        assert_eq!(stats.removed, 0);

        let stats = sync_from_dir(&library, &root, &mut detector, &mut embedder, &config).unwrap();
        assert_eq!(stats.added, 0);
        assert_eq!(stats.skipped, 1);

        let matched = library
            .classify(&[1.0, 0.0, 0.0, 0.0], 0.1)
            .unwrap()
            .unwrap();
        assert_eq!(matched.name, "alice");

        std::fs::remove_file(alice.join("a.png")).unwrap();
        let stats = sync_from_dir(&library, &root, &mut detector, &mut embedder, &config).unwrap();
        assert_eq!(stats.removed, 1);
        assert!(library.names().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }
}
