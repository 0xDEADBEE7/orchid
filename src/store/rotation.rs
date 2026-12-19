//! Keep active appends and numbered compaction snapshots on separate inodes.
use super::{persist, SessionLock, Store};
use crate::model::{self, Event, EventKind, Session, Status};
use std::{
    fs,
    io::{self, BufRead},
    os::unix::fs::MetadataExt,
    path::Path,
};

impl Store {
    /// Rotate only the worker's saved input. Queued messages and edits to the
    /// agent, label or prompt are independent of this transcript replacement.
    pub fn rotate(&self, session: &Session, replacement: &[Event]) -> io::Result<()> {
        let id = &session.metadata.id;
        let dir = self.path(id);
        let _lock = SessionLock::acquire(&dir)?;
        let active = self.load_unlocked(id)?;
        check_worker(&active, session)?;
        let number = active.next_archive_number()?;
        check_replacement(session, replacement, number)?;
        let archive = dir.join(format!("archive-{number}.jsonl"));
        persist::rotate(&dir, &archive, replacement)
    }
}

fn check_worker(active: &Session, worker: &Session) -> io::Result<()> {
    let owns = |s: &Session| {
        s.metadata.status == Status::Running && s.metadata.pid == Some(std::process::id())
    };
    if !owns(active) || !owns(worker) {
        return Err(io::Error::other("worker no longer owns the session"));
    }
    if active.events != worker.events || active.metadata.token_usage != worker.metadata.token_usage
    {
        return Err(io::Error::other("compaction input changed"));
    }
    Ok(())
}

/// Retained events must form an ordered subsequence of the active transcript.
fn check_replacement(session: &Session, events: &[Event], number: u64) -> io::Result<()> {
    model::validate_compaction(events)?;
    let Some((header, retained)) = events.split_first() else {
        return Err(io::Error::other("missing compaction event"));
    };
    if !matches!(header.kind, EventKind::Compaction { archive_number, .. } if archive_number == number)
        || session.events.iter().any(|e| e.event_id == header.event_id)
    {
        return Err(io::Error::other("invalid compaction header"));
    }
    let mut old = session.events.iter();
    if !retained.iter().all(|event| old.any(|e| e == event)) {
        return Err(io::Error::other("invalid retained events"));
    }
    Ok(())
}

/// Length alone cannot distinguish a stale worker from a rotated transcript.
pub(super) fn check_generation(line: Option<&str>, session: &Session) -> io::Result<()> {
    // Skip the message body and usage fields on ordinary progress saves.
    #[derive(serde::Deserialize)]
    struct Header {
        r#type: String,
        event_id: String,
    }
    let stored = line
        .map(serde_json::from_str::<Header>)
        .transpose()
        .map_err(io::Error::other)?
        .filter(|e| e.r#type == "compaction")
        .map(|e| e.event_id);
    let current = session
        .events
        .first()
        .filter(|e| matches!(e.kind, EventKind::Compaction { .. }))
        .map(|e| e.event_id.as_str());
    if stored.as_deref() != current {
        return Err(io::Error::other("session transcript was rotated"));
    }
    Ok(())
}

fn first_event(path: &Path) -> io::Result<Option<Event>> {
    for line in io::BufReader::new(fs::File::open(path)?).lines() {
        let line = line?;
        if !line.trim().is_empty() {
            return serde_json::from_str(&line)
                .map(Some)
                .map_err(io::Error::other);
        }
    }
    Ok(None)
}

fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(info) => Ok(Some(info)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Called after acquiring the exclusive lock, including for the next writer
/// after a kill between linking the archive and publishing the replacement.
pub(super) fn recover(dir: &Path) -> io::Result<()> {
    persist::discard(&dir.join("events.jsonl.tmp"))?;
    let path = dir.join("events.jsonl");
    let Some(active) = metadata(&path)? else {
        return Ok(());
    };
    if !active.is_file() {
        return Err(io::Error::other("expected a regular events.jsonl"));
    }
    if active.nlink() == 1 {
        return Ok(());
    }
    let first = first_event(&path)?;
    let number = model::next_archive_number(first.as_ref())?;
    let archive = dir.join(format!("archive-{number}.jsonl"));
    let Some(link) = metadata(&archive)? else {
        return Ok(());
    };
    if link.is_file() && link.dev() == active.dev() && link.ino() == active.ino() {
        fs::remove_file(archive)?;
    }
    Ok(())
}
