use crate::media::models::DownloadJob;
use rusqlite::{params, Connection};
use std::path::PathBuf;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum JobStoreError {
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("job serialization: {0}")]
    Json(String),
}

pub struct DownloadJobStore {
    conn: Connection,
}

impl DownloadJobStore {
    pub fn open_default() -> Result<Self, JobStoreError> {
        let dir = dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("StreamCraft");
        std::fs::create_dir_all(&dir)?;
        Self::open(dir.join("jobs.sqlite"))
    }

    pub fn open(path: PathBuf) -> Result<Self, JobStoreError> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS jobs (
                id TEXT PRIMARY KEY,
                payload TEXT NOT NULL,
                state TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );",
        )?;
        Ok(Self { conn })
    }

    pub fn upsert_json(&self, id: Uuid, state: &str, payload: &str) -> Result<(), JobStoreError> {
        self.conn.execute(
            "INSERT INTO jobs (id, payload, state, updated_at) VALUES (?1, ?2, ?3, datetime('now'))
             ON CONFLICT(id) DO UPDATE SET payload=excluded.payload, state=excluded.state, updated_at=excluded.updated_at",
            params![id.to_string(), payload, state],
        )?;
        Ok(())
    }

    pub fn list_json(&self) -> Result<Vec<(String, String, String)>, JobStoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, state, payload FROM jobs ORDER BY updated_at DESC")?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

impl DownloadJobStore {
    pub fn delete(&self, id: Uuid) -> Result<(), JobStoreError> {
        self.conn
            .execute("DELETE FROM jobs WHERE id = ?1", params![id.to_string()])?;
        Ok(())
    }

    pub fn save(&self, job: &DownloadJob) -> Result<(), JobStoreError> {
        let payload = serde_json::to_string(job).map_err(|e| JobStoreError::Json(e.to_string()))?;
        self.upsert_json(job.id, &format!("{:?}", job.state), &payload)
    }

    /// All stored jobs, oldest first. Unreadable rows are skipped (schema drift).
    pub fn load_all(&self) -> Result<Vec<DownloadJob>, JobStoreError> {
        let mut jobs: Vec<DownloadJob> = self
            .list_json()?
            .into_iter()
            .filter_map(|(_, _, payload)| serde_json::from_str(&payload).ok())
            .collect();
        jobs.sort_by_key(|j| j.created_at);
        Ok(jobs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::queue::tests::job;

    #[test]
    fn round_trip_and_delete() {
        let dir = std::env::temp_dir().join(format!("sc-jobs-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = DownloadJobStore::open(dir.join("jobs.sqlite")).unwrap();
        let mut j = job();
        j.progress = 0.4;
        store.save(&j).unwrap();
        let back = store.load_all().unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].id, j.id);
        assert_eq!(back[0].media.source_url, j.media.source_url);
        assert!((back[0].progress - 0.4).abs() < 1e-9);
        store.delete(j.id).unwrap();
        assert!(store.load_all().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
