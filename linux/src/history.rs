use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct HistoryEntry {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub recipe: Option<crate::direct::Recipe>,
    #[serde(default)]
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<u64>,
    #[serde(default)]
    pub owned_file: Option<crate::direct::OwnedFile>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Outcome {
    Completed,
    Failed,
    Cancelled,
}

impl HistoryEntry {
    pub fn outcome(&self) -> Outcome {
        if self.status.starts_with("Failed:") {
            Outcome::Failed
        } else if self.status.starts_with("Cancelled") {
            Outcome::Cancelled
        } else {
            Outcome::Completed
        }
    }

    pub fn downloaded_path(&self) -> Option<PathBuf> {
        self.path
            .clone()
            .or_else(|| self.status.strip_prefix("Saved to ").map(PathBuf::from))
    }
}

pub struct HistoryStore {
    path: PathBuf,
}

impl HistoryStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn load(&self) -> io::Result<Vec<HistoryEntry>> {
        match fs::read(&self.path) {
            Ok(data) => serde_json::from_slice(&data).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub fn load_with_ids(&self) -> io::Result<Vec<HistoryEntry>> {
        let mut entries = self.load()?;
        let mut changed = false;
        for entry in &mut entries {
            if entry.id.is_none() {
                entry.id = Some(gtk::glib::uuid_string_random().to_string());
                changed = true;
            }
        }
        if changed {
            self.save(&entries)?;
        }
        Ok(entries)
    }

    pub fn append(&self, entry: HistoryEntry) -> io::Result<()> {
        let mut entries = self.load()?;
        if entry.id.as_ref().is_some_and(|id| {
            entries
                .iter()
                .any(|existing| existing.id.as_ref() == Some(id))
        }) {
            return Ok(());
        }
        entries.push(entry);
        self.save(&entries)
    }

    pub fn remove_entries(&self, removal: &[HistoryEntry]) -> io::Result<()> {
        let mut entries = self.load()?;
        for entry in removal {
            if let Some(index) = entries.iter().position(|item| item == entry) {
                entries.remove(index);
            }
        }
        self.save(&entries)
    }

    fn save(&self, entries: &[HistoryEntry]) -> io::Result<()> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("Invalid history path"))?;
        fs::create_dir_all(parent)?;
        let temporary = self.path.with_extension("json.tmp");
        let data = serde_json::to_vec(entries).map_err(io::Error::other)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&data)?;
        file.sync_all()?;
        fs::rename(temporary, &self.path)?;
        fs::File::open(parent)?.sync_all()
    }
}

pub fn default_path() -> PathBuf {
    Path::new(&gtk::glib::user_data_dir())
        .join("shelter")
        .join("history.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn path() -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "shelter-history-{}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            ))
            .join("history.json")
    }

    #[test]
    fn stores_and_loads_entries() {
        let path = path();
        let store = HistoryStore::new(path.clone());
        let entry = HistoryEntry {
            id: None,
            recipe: None,
            path: None,
            size: None,
            created_at: 1_000_000,
            started_at: Some(2_000_000),
            completed_at: Some(3_000_000),
            owned_file: None,
            name: "file.zip".into(),
            status: "Completed".into(),
        };
        store.append(entry.clone()).unwrap();
        assert_eq!(store.load().unwrap(), vec![entry]);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn assigns_distinct_stable_ids_to_legacy_history_entries() {
        let path = path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            br#"[{"name":"file","status":"Completed"},{"name":"file","status":"Completed"}]"#,
        )
        .unwrap();
        let store = HistoryStore::new(path.clone());
        let entries = store.load_with_ids().unwrap();
        assert!(entries.iter().all(|entry| entry.id.is_some()));
        assert!(entries
            .iter()
            .all(|entry| entry.started_at.is_none() && entry.completed_at.is_none()));
        assert_ne!(entries[0].id, entries[1].id);
        assert_eq!(entries, store.load_with_ids().unwrap());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn damaged_history_is_not_overwritten() {
        let path = path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"invalid json").unwrap();
        let store = HistoryStore::new(path.clone());
        assert!(store
            .append(HistoryEntry {
                id: None,
                recipe: None,
                path: None,
                size: None,
                created_at: 0,
                started_at: None,
                completed_at: None,
                owned_file: None,
                name: "file".into(),
                status: "Completed".into()
            })
            .is_err());
        assert!(store.remove_entries(&[]).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"invalid json");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn restored_history_can_start_a_new_attempt_without_reusing_the_old_record() {
        let path = path();
        let store = HistoryStore::new(path.clone());
        let url = url::Url::parse("https://example.test/file.zip").unwrap();
        let job = crate::direct::Job::new(&url, path.parent().unwrap().to_owned(), true, true);
        let record = HistoryEntry {
            id: Some(job.id().into()),
            name: "file.zip".into(),
            status: "Completed".into(),
            recipe: Some(job.recipe()),
            path: None,
            size: None,
            created_at: 0,
            started_at: None,
            completed_at: None,
            owned_file: None,
        };
        store.append(record).unwrap();
        let saved = store.load().unwrap().pop().unwrap();
        let retry = saved.recipe.unwrap().fresh_job().unwrap();
        assert_ne!(job.id(), retry.id());
        assert_eq!(job.recipe(), retry.recipe());
        assert!(retry.needs_headers);
        assert!(retry.parallel);
        assert!(retry.progress().is_none());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn removes_only_one_matching_entry() {
        let path = path();
        let store = HistoryStore::new(path.clone());
        let entry = HistoryEntry {
            id: None,
            recipe: None,
            path: None,
            size: None,
            created_at: 0,
            started_at: None,
            completed_at: None,
            owned_file: None,
            name: "file.zip".into(),
            status: "Completed".into(),
        };
        store.append(entry.clone()).unwrap();
        store.append(entry.clone()).unwrap();
        store.remove_entries(std::slice::from_ref(&entry)).unwrap();
        assert_eq!(store.load().unwrap(), vec![entry]);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
