//! Publish session metadata last while the caller holds the session lock.
use crate::model::{Event, Metadata, Session};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Reserve the ID exclusively. Until the first save publishes metadata, no
/// other store operation can load this session. Release the ID on failure.
pub(super) fn create(dir: &Path, save: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    fs::create_dir(dir)?;
    let initialize = || {
        let _lock = super::SessionLock::acquire(dir)?;
        fs::File::create_new(dir.join("logs.jsonl"))?;
        fs::File::create_new(dir.join("events.jsonl"))?;
        save()
    };
    initialize().inspect_err(|_| {
        for name in [
            "metadata.json",
            "prompt.md",
            "events.jsonl",
            "logs.jsonl",
            ".flock",
        ] {
            let _ = fs::remove_file(dir.join(name));
        }
        let _ = fs::remove_dir(dir);
    })
}

/// Publish the prompt, session and parent in that order. Roll back each
/// replacement and the appended bytes if a later step fails.
pub(super) fn save(
    dir: &Path,
    session: &Session,
    prompt: Option<&str>,
    metadata: Staged,
    parent: Option<Staged>,
) -> io::Result<()> {
    crate::model::validate_compaction(&session.events)?;
    let prompt = prompt
        .map(|text| Staged::write(dir, "prompt.md", text.as_bytes()))
        .transpose()?;
    let path = dir.join("events.jsonl");
    let stored = fs::read_to_string(&path)?;
    let mut lines = stored
        .lines()
        .filter(|line| !line.trim().is_empty())
        .peekable();
    super::rotation::check_generation(lines.peek().copied(), session)?;
    let new = session
        .events
        .get(lines.count()..)
        .ok_or_else(|| io::Error::other("event stream cannot shrink"))?;
    let publish = || {
        let commit = || match parent {
            Some(parent) => metadata.publish_before(|| parent.publish()),
            None => metadata.publish(),
        };
        match prompt {
            Some(prompt) => prompt.publish_before(commit),
            None => commit(),
        }
    };
    if new.is_empty() {
        return publish();
    }
    append(&path, new, publish)
}

/// The final rename commits both the new active transcript and the snapshot.
pub(super) fn rotate(dir: &Path, archive: &Path, events: &[Event]) -> io::Result<()> {
    let old = fs::OpenOptions::new()
        .write(true)
        .open(dir.join("events.jsonl"))?;
    let permissions = writable(&old)?.permissions();
    let (staged, mut output) = Staged::create(dir, "events.jsonl")?;
    output.set_permissions(permissions)?;
    write_events(&mut output, events)?;
    commit_rotation(dir, archive, staged)
}

/// Never leave an alias of the active file behind when publication fails.
fn commit_rotation(dir: &Path, archive: &Path, staged: Staged) -> io::Result<()> {
    fs::hard_link(&staged.path, archive)?;
    if let Err(error) = staged.publish() {
        super::rotation::recover(dir)?;
        return Err(error);
    }
    Ok(())
}

pub(super) fn discard(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// A same-directory temporary file. Abandoning a save removes its staged files.
pub(super) struct Staged {
    path: PathBuf,
    temp: PathBuf,
}

impl Staged {
    fn create(dir: &Path, name: &str) -> io::Result<(Self, fs::File)> {
        let temp = dir.join(format!("{name}.tmp"));
        // Only this session's writer holds the lock. Unlink a stale temporary
        // file before writing so an old link cannot redirect the write.
        discard(&temp)?;
        let output = fs::File::create_new(&temp)?;
        let staged = Self {
            path: dir.join(name),
            temp,
        };
        Ok((staged, output))
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<Self> {
        let (staged, mut output) = Self::create(dir, name)?;
        output.write_all(bytes)?;
        Ok(staged)
    }

    pub(super) fn publish(&self) -> io::Result<()> {
        fs::rename(&self.temp, &self.path)
    }

    /// Keep the original inode until the subsequent rename commits.
    fn publish_before(self, commit: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let backup = self
            .path
            .with_extension(format!("{}.previous", uuid::Uuid::new_v4()));
        let replacing = self.path.try_exists()?;
        if replacing {
            let old = fs::OpenOptions::new().write(true).open(&self.path)?;
            fs::set_permissions(&self.temp, writable(&old)?.permissions())?;
            fs::hard_link(&self.path, &backup)?;
        }
        if let Err(error) = self.publish() {
            let _ = fs::remove_file(backup);
            return Err(error);
        }
        if let Err(error) = commit() {
            // Leave the backup intact if restoring the original also fails.
            if replacing {
                fs::rename(&backup, &self.path)?;
            } else {
                fs::remove_file(&self.path)?;
            }
            return Err(error);
        }
        if replacing {
            let _ = fs::remove_file(backup);
        }
        Ok(())
    }
}

pub(super) fn stage_metadata(dir: &Path, metadata: &Metadata) -> io::Result<Staged> {
    let json = serde_json::to_vec_pretty(metadata).map_err(io::Error::other)?;
    Staged::write(dir, "metadata.json", &json)
}

/// Keep the previous crash marker until the recovered snapshot is on disk.
pub(super) fn repair_metadata(dir: &Path, metadata: &Metadata) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(metadata).map_err(io::Error::other)?;
    let repair = Staged::write(dir, "metadata.recovered", &json)?;
    fs::rename(&repair.temp, dir.join("metadata.json"))?;
    discard(&dir.join("metadata.json.tmp"))
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temp);
    }
}

/// Respect files explicitly marked read-only even under a privileged account.
fn writable(file: &fs::File) -> io::Result<fs::Metadata> {
    let metadata = file.metadata()?;
    if metadata.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "read-only session file",
        ));
    }
    Ok(metadata)
}

/// Queue writes use the same rollback on short writes as the transcript.
pub(super) fn append_serialized<T: serde::Serialize>(path: &Path, events: &[T]) -> io::Result<()> {
    append(path, events, || Ok(()))
}

fn append<T: serde::Serialize>(
    path: &Path,
    events: &[T],
    publish: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let original = writable(&file)?.len();
    if let Err(error) = write_events(&mut file, events).and_then(|_| publish()) {
        file.set_len(original)?;
        return Err(error);
    }
    Ok(())
}

fn write_events<T: serde::Serialize>(file: &mut fs::File, events: &[T]) -> io::Result<()> {
    events.iter().try_for_each(|event| {
        let mut line = serde_json::to_vec(event).map_err(io::Error::other)?;
        line.push(b'\n');
        file.write_all(&line)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    #[test]
    fn failed_parent_publication_restores_all_three_child_files() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).unwrap();
        let mut session = Session::new(None, None, None);
        store.create_with_prompt(&session, "original").unwrap();
        let dir = store.path(&session.metadata.id);
        let bytes = || {
            ["metadata.json", "prompt.md", "events.jsonl"]
                .map(|name| fs::read(dir.join(name)).unwrap())
        };
        let before = bytes();
        session.append(Session::message("user", "hello".into()));
        let metadata = stage_metadata(&dir, &session.metadata).unwrap();
        let parent = Staged::write(root.path(), "metadata.json", b"parent").unwrap();
        fs::remove_file(&parent.temp).unwrap();
        assert!(save(&dir, &session, Some("new"), metadata, Some(parent)).is_err());
        assert_eq!(bytes(), before);
    }

    #[test]
    fn failed_rotation_rename_removes_the_link_before_a_failure_can_be_saved() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).unwrap();
        let session = Session::new(None, None, None);
        store.create(&session).unwrap();
        let dir = store.path(&session.metadata.id);
        let archive = dir.join("archive-0.jsonl");
        let staged = Staged::write(&dir, "events.jsonl", b"replacement").unwrap();
        fs::remove_file(&staged.temp).unwrap();
        assert!(commit_rotation(&dir, &archive, staged).is_err());
        assert!(!archive.exists());
        assert_eq!(store.load(&session.metadata.id).unwrap(), session);
    }

    #[test]
    fn failed_initial_save_releases_only_the_new_session_id() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).unwrap();
        let session = Session::new(None, None, None);
        let id = &session.metadata.id;
        let dir = store.path(id);
        let result = create(&dir, || {
            assert!(dir.join("events.jsonl").exists());
            Err(io::Error::other("initial save failed"))
        });
        assert!(result.is_err());
        assert!(!dir.exists());
        store.create_with_prompt(&session, "first").unwrap();
        assert_eq!(
            store
                .create_with_prompt(&session, "second")
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        let (loaded, prompt) = store.load_for_worker(id).unwrap();
        assert_eq!(loaded, session);
        assert_eq!(prompt.unwrap(), "first");
    }
}
