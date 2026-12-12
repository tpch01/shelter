use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[derive(Default, Deserialize, Serialize)]
pub struct Book {
    tags: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Copy)]
pub enum Edit {
    Replace,
    Add,
    Remove,
}

impl Book {
    pub fn for_download(&self, id: &str) -> &[String] {
        self.tags.get(id).map_or(&[], Vec::as_slice)
    }

    pub fn names(&self) -> Vec<String> {
        let mut names = BTreeMap::new();
        for tag in self.tags.values().flatten() {
            names.entry(tag.to_lowercase()).or_insert(tag.clone());
        }
        names.into_values().collect()
    }

    pub fn edit(&mut self, ids: &[String], incoming: &[String], operation: Edit) {
        let mut canonical = self
            .names()
            .into_iter()
            .map(|name| (name.to_lowercase(), name))
            .collect::<BTreeMap<_, _>>();
        for label in incoming {
            canonical
                .entry(label.to_lowercase())
                .or_insert(label.clone());
        }
        let incoming = incoming
            .iter()
            .map(|label| label.to_lowercase())
            .collect::<BTreeSet<_>>();
        for id in ids {
            let old = self
                .for_download(id)
                .iter()
                .map(|name| name.to_lowercase())
                .collect::<BTreeSet<_>>();
            let keys = match operation {
                Edit::Replace => incoming.clone(),
                Edit::Add => old.union(&incoming).cloned().collect(),
                Edit::Remove => old.difference(&incoming).cloned().collect(),
            };
            if keys.is_empty() {
                self.tags.remove(id);
            } else {
                self.tags.insert(
                    id.clone(),
                    keys.iter().map(|key| canonical[key].clone()).collect(),
                );
            }
        }
    }

    pub fn rename(&mut self, old: &str, new: &str) {
        let old = old.to_lowercase();
        let new_key = new.to_lowercase();
        let replacement = if old == new_key {
            new.to_owned()
        } else {
            self.names()
                .into_iter()
                .find(|tag| tag.to_lowercase() == new_key)
                .unwrap_or_else(|| new.to_owned())
        };
        for tags in self.tags.values_mut() {
            for tag in tags.iter_mut() {
                if tag.to_lowercase() == old {
                    *tag = replacement.clone();
                }
            }
            tags.sort_by_key(|tag| tag.to_lowercase());
            tags.dedup_by(|one, other| one.to_lowercase() == other.to_lowercase());
        }
    }

    pub fn remove_name(&mut self, label: &str) {
        let key = label.to_lowercase();
        self.tags.retain(|_, labels| {
            labels.retain(|label| label.to_lowercase() != key);
            !labels.is_empty()
        });
    }

    pub fn remove_downloads(&mut self, ids: &[String]) {
        for id in ids {
            self.tags.remove(id);
        }
    }
}

pub fn parse(text: &str) -> Result<Vec<String>, String> {
    let mut labels = Vec::new();
    for label in text
        .split(',')
        .map(str::trim)
        .filter(|label| !label.is_empty())
    {
        if label.chars().count() > 40 || label.chars().any(char::is_control) {
            return Err("Use up to 40 characters per tag, with no control characters.".into());
        }
        labels.push(label.to_owned());
    }
    Ok(labels)
}

pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn user() -> Self {
        Self {
            path: gtk::glib::user_data_dir().join("shelter").join("tags.json"),
        }
    }

    pub fn load(&self) -> io::Result<Book> {
        match fs::read(&self.path) {
            Ok(data) => serde_json::from_slice(&data).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Book::default()),
            Err(error) => Err(error),
        }
    }

    pub fn update(&self, edit: impl FnOnce(&mut Book)) -> io::Result<Book> {
        let mut book = self.load()?;
        edit(&mut book);
        self.save(&book)?;
        Ok(book)
    }

    fn save(&self, book: &Book) -> io::Result<()> {
        let parent = self.path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let temporary = self.path.with_extension("tmp");
        let mut file = OpenOptions::new()
            .write(true)
            .truncate(true)
            .create(true)
            .mode(0o600)
            .open(&temporary)?;
        serde_json::to_writer(&mut file, book).map_err(io::Error::other)?;
        file.sync_all()?;
        fs::rename(temporary, &self.path)?;
        File::open(parent)?.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_edits_preserve_other_tags_and_rename_merges_duplicates() {
        let directory =
            std::env::temp_dir().join(format!("shelter-tags-{}", gtk::glib::uuid_string_random()));
        let store = Store {
            path: directory.join("tags.json"),
        };
        let first = vec!["first".to_owned()];
        let both = vec![first[0].clone(), "second".to_owned()];
        store
            .update(|book| {
                book.edit(&first, &parse("Work, Archive").unwrap(), Edit::Replace);
                book.edit(&both, &parse("work, Release").unwrap(), Edit::Add);
                book.edit(&both, &parse("release").unwrap(), Edit::Remove);
                book.rename("Archive", "Work");
            })
            .unwrap();
        let stored = store.load().unwrap();
        assert_eq!(stored.for_download("first"), &["Work"]);
        assert_eq!(stored.for_download("second"), &["Work"]);
        store.update(|book| book.remove_name("WORK")).unwrap();
        assert!(store.load().unwrap().names().is_empty());
        fs::remove_dir_all(directory).unwrap();
    }
}
