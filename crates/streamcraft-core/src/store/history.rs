use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: Uuid,
    pub title: String,
    pub source_url: String,
    pub output_path: String,
    pub completed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DownloadHistoryStore {
    pub entries: Vec<HistoryEntry>,
}

impl DownloadHistoryStore {
    pub fn path() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("StreamCraft")
            .join("history.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self).unwrap())
    }

    pub fn push(&mut self, entry: HistoryEntry) {
        self.entries.insert(0, entry);
        if self.entries.len() > 500 {
            self.entries.truncate(500);
        }
    }

    pub fn remove(&mut self, id: Uuid) -> bool {
        let n = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != n
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str) -> HistoryEntry {
        HistoryEntry {
            id: Uuid::new_v4(),
            title: title.into(),
            source_url: "https://x/a.m3u8".into(),
            output_path: "/tmp/a.mp4".into(),
            completed_at: Utc::now(),
        }
    }

    #[test]
    fn remove_and_clear() {
        let mut s = DownloadHistoryStore::default();
        let a = entry("a");
        let id = a.id;
        s.push(a);
        s.push(entry("b"));
        assert_eq!(s.entries[0].title, "b");
        assert!(s.remove(id));
        assert!(!s.remove(id));
        assert_eq!(s.entries.len(), 1);
        s.clear();
        assert!(s.entries.is_empty());
    }
}
