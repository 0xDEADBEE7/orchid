//! Disposable activity and label logs. Session locks precede the index lock.
use super::Store;
use crate::Metadata;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Write},
    os::unix::fs::OpenOptionsExt,
};

#[path = "page.rs"]
mod page;
pub use page::{SessionPage, SessionRow};

#[derive(Serialize, Deserialize)]
pub struct Summary {
    pub id: String,
    pub label: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Label<'a> {
    id: &'a str,
    label: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    archived: bool,
}

pub(super) enum Change {
    Created,
    Activity,
    Renamed,
    Archived,
}

struct Index {
    lock: File,
    activity: File,
    labels: File,
    rebuilt: bool,
    generation: String,
}

fn open(store: &Store, name: &str) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(store.path(name))
}

impl Index {
    fn acquire(store: &Store) -> io::Result<Self> {
        let mut lock = open(store, ".index.lock")?;
        lock.lock()?;
        let mut generation = String::new();
        lock.read_to_string(&mut generation)?;
        let missing =
            !store.path(".index").try_exists()? || !store.path(".labels.jsonl").try_exists()?;
        let mut index = Self {
            lock,
            activity: open(store, ".index")?,
            labels: open(store, ".labels.jsonl")?,
            rebuilt: false,
            generation,
        };
        if missing || uuid::Uuid::parse_str(&index.generation).is_err() {
            index.rebuild(store)?;
            index.rebuilt = true;
        }
        Ok(index)
    }

    fn rebuild(&mut self, store: &Store) -> io::Result<()> {
        self.lock.set_len(0)?;
        let mut sessions = store.list_metadata()?;
        sessions.sort_by_key(|m| m.updated_at);
        // Existing readers keep the previous inode and their original end offset.
        let generation = uuid::Uuid::new_v4().to_string();
        let path = store.path(&format!(".index.{generation}"));
        self.activity = File::options()
            .create_new(true)
            .read(true)
            .append(true)
            .open(&path)?;
        self.labels.set_len(0)?;
        let mut activity = BufWriter::new(&self.activity);
        let mut labels = BufWriter::new(&self.labels);
        for session in sessions {
            writeln!(activity, "{}", session.id)?;
            write_label(&mut labels, &session, false)?;
        }
        activity.flush()?;
        labels.flush()?;
        std::fs::rename(path, store.path(".index"))?;
        self.generation = generation;
        self.lock.write_all(self.generation.as_bytes())
    }

    fn record(&mut self, metadata: &Metadata, change: Change) -> io::Result<()> {
        if self.rebuilt {
            return Ok(());
        }
        // An interrupted append leaves the generation invalid, forcing a rebuild.
        self.lock.set_len(0)?;
        if matches!(change, Change::Created | Change::Activity) {
            writeln!(self.activity, "{}", metadata.id)?;
        }
        if !matches!(change, Change::Activity) {
            write_label(
                &mut self.labels,
                metadata,
                matches!(change, Change::Archived),
            )?;
        }
        self.lock.write_all(self.generation.as_bytes())
    }
}

fn write_label(mut out: impl Write, metadata: &Metadata, archived: bool) -> io::Result<()> {
    let record = Label {
        id: &metadata.id,
        label: metadata.label.clone(),
        archived,
    };
    out.write_all(&serde_json::to_vec(&record)?)?;
    out.write_all(b"\n")
}

impl Store {
    pub(super) fn record(&self, metadata: &Metadata, change: Change) {
        // A failed cache update must not roll back an already published session.
        if let Err(error) =
            Index::acquire(self).and_then(|mut index| index.record(metadata, change))
        {
            eprintln!("session index update failed: {error}");
        }
    }

    pub fn labels(&self) -> io::Result<Vec<Summary>> {
        let index = Index::acquire(self)?;
        let mut text = String::new();
        BufReader::new(&index.labels).read_to_string(&mut text)?;
        drop(index);
        let mut labels = HashMap::new();
        for line in text.lines() {
            let entry: Label = serde_json::from_str(line)?;
            if entry.archived {
                labels.remove(entry.id);
            } else {
                labels.insert(entry.id, entry.label);
            }
        }
        Ok(labels
            .into_iter()
            .map(|(id, label)| Summary {
                id: id.into(),
                label,
            })
            .collect())
    }
}
