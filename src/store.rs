//! Provides the store functionality.
use crate::model::{Event, EventKind, LogRecord, Metadata, Session, Status};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

mod persist;
mod queue;
mod rotation;
use persist::append_serialized;

#[derive(Debug, Clone)]
/// Performs the Store operation.
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// Creates a new value.
    pub fn new(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        fs::create_dir_all(root.join("sessions"))?;
        let global = root.join("logs.jsonl");
        if !global.exists() {
            fs::write(global, "")?;
        }
        Ok(Self { root })
    }

    /// Performs the create operation.
    pub fn create(&self, session: &Session) -> io::Result<()> {
        self.create_with_prompt(session, "")
    }

    /// Publish metadata only once the new session's files are ready.
    pub fn create_with_prompt(&self, session: &Session, prompt: &str) -> io::Result<()> {
        let dir = self.path(&session.metadata.id);
        persist::create(&dir, || persist::save(&dir, session, Some(prompt)))
    }

    /// Read metadata and events from the same save.
    pub fn load(&self, id: &str) -> io::Result<Session> {
        let _lock = self.read_lock(id)?;
        self.load_unlocked(id)
    }

    /// Keep the worker's prompt and agent together. Return a prompt read
    /// error separately so the worker can still record a failed turn.
    pub(crate) fn load_for_worker(&self, id: &str) -> io::Result<(Session, io::Result<String>)> {
        let _lock = self.read_lock(id)?;
        let session = self.load_unlocked(id)?;
        Ok((session, fs::read_to_string(self.path(id).join("prompt.md"))))
    }

    // Older sessions may have no lock file until their first write.
    fn read_lock(&self, id: &str) -> io::Result<Option<fs::File>> {
        let lock = match fs::File::open(self.path(id).join(".flock")) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        lock.lock_shared()?;
        Ok(Some(lock))
    }

    fn load_unlocked(&self, id: &str) -> io::Result<Session> {
        let metadata = self.metadata(id)?;
        let events = read_jsonl(&self.path(id).join("events.jsonl"))?;
        crate::model::validate_compaction(&events)?;
        Ok(Session { metadata, events })
    }

    /// Reads only a session's `metadata.json`. It is replaced atomically, so no
    /// lock is needed, and nothing is created.
    pub fn metadata(&self, id: &str) -> io::Result<Metadata> {
        serde_json::from_slice(&fs::read(self.path(id).join("metadata.json"))?)
            .map_err(io::Error::other)
    }

    /// Marks a session whose worker died as failed, answering any open tool
    /// calls. Also returns the index of the first event it added, if any.
    pub fn reconcile(&self, id: &str) -> io::Result<(Session, Option<usize>)> {
        let _lock = SessionLock::acquire(&self.path(id))?;
        let mut session = self.load_unlocked(id)?;
        let before = session.events.len();
        if session.metadata.status == Status::Running
            && !session.metadata.pid.is_some_and(process_alive)
        {
            session.metadata.status = Status::Failed;
            session.metadata.pid = None;
            session.metadata.termination_reason = Some("worker process disappeared".into());
            session.close_pending("worker process disappeared");
            let message = "worker process disappeared".into();
            session.append(Event::new(EventKind::Failure { message }));
            self.save_unlocked(&session)?;
            return Ok((session, Some(before)));
        }
        Ok((session, None))
    }

    /// Persists data to storage.
    pub fn save(&self, session: &Session) -> io::Result<()> {
        let _lock = SessionLock::acquire(&self.path(&session.metadata.id))?;
        self.save_unlocked(session)
    }

    /// Performs the append event operation.
    pub fn append_event(&self, id: &str, event: crate::model::Event) -> io::Result<Session> {
        let dir = self.path(id);
        let _lock = SessionLock::acquire(&dir)?;
        let mut session = self.load_unlocked(id)?;
        session.append(event);
        self.save_unlocked(&session)?;
        Ok(session)
    }

    /// Performs the save unlocked operation.
    fn save_unlocked(&self, session: &Session) -> io::Result<()> {
        let mut session = session.clone();
        self.preserve_external_fields(&mut session)?;
        persist::save(&self.path(&session.metadata.id), &session, None)
    }

    /// Keeps fields that other commands (`set`, `session`) may have changed on disk
    /// while a long-lived in-memory copy was held, e.g. by a worker.
    fn preserve_external_fields(&self, session: &mut Session) -> io::Result<()> {
        let current = self.metadata(&session.metadata.id)?;
        session.metadata.agent = current.agent;
        session.metadata.agent_name = current.agent_name;
        session.metadata.policy = current.policy;
        session.metadata.label = current.label;
        session.metadata.working_dir = current.working_dir;
        Ok(())
    }

    /// Appends a log record to the session's and the global log, if its level
    /// is at least the configured one.
    pub fn log_both(&self, id: &str, record: &LogRecord, configured: &str) -> io::Result<()> {
        if level_rank(&record.level) < level_rank(configured) {
            return Ok(());
        }
        append_log(&self.path(id).join("logs.jsonl"), record)?;
        append_log(&self.root.join("logs.jsonl"), record)
    }

    /// Lists the available entries.
    pub fn list(&self) -> io::Result<Vec<Session>> {
        let sessions = fs::read_dir(self.root.join("sessions"))?
            .filter_map(|entry| {
                let path = match entry {
                    Ok(entry) => entry.path(),
                    Err(_) => return None,
                };
                if !path.is_dir() {
                    return None;
                }
                let id = path
                    .file_name()
                    .and_then(|x| x.to_str())
                    .map(str::to_owned)?;
                self.load(&id).ok()
            })
            .collect::<Vec<_>>();
        Ok(sessions)
    }

    /// Lists every session's metadata without reading event streams; entries
    /// without a valid `metadata.json` (e.g. stray directories) are skipped.
    pub fn list_metadata(&self) -> io::Result<Vec<Metadata>> {
        Ok(fs::read_dir(self.root.join("sessions"))?
            .filter_map(|entry| self.metadata(entry.ok()?.file_name().to_str()?).ok())
            .collect())
    }

    /// Serialize deletion with worker claims and releases. A running worker
    /// must finish or be stopped before its session can move.
    pub fn archive(&self, id: &str) -> io::Result<()> {
        let dir = self.path(id);
        let _lock = SessionLock::acquire(&dir)?;
        let metadata = self.metadata(id)?;
        if metadata.status == Status::Running || metadata.pid.is_some_and(process_alive) {
            return Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                format!(
                    "session {id} is running. Wait for it to finish or stop it before deleting"
                ),
            ));
        }
        let archive = self.root.join("archive");
        fs::create_dir_all(&archive)?;
        fs::rename(dir, archive.join(id))
    }

    /// Performs the update with prompt operation.
    pub fn update_with_prompt<F>(&self, id: &str, prompt: &str, edit: F) -> io::Result<Session>
    where
        F: FnOnce(&mut Session),
    {
        let _lock = SessionLock::acquire(&self.path(id))?;
        let mut session = self.load_unlocked(id)?;
        edit(&mut session);
        persist::save(&self.path(id), &session, Some(prompt))?;
        Ok(session)
    }

    /// Performs the update operation.
    pub fn update<F>(&self, id: &str, edit: F) -> io::Result<Session>
    where
        F: FnOnce(&mut Session),
    {
        let _lock = SessionLock::acquire(&self.path(id))?;
        let mut session = self.load_unlocked(id)?;
        edit(&mut session);
        persist::save(&self.path(id), &session, None)?;
        Ok(session)
    }

    /// Performs the path operation.
    fn path(&self, id: &str) -> PathBuf {
        self.root.join("sessions").join(id)
    }
}

/// An exclusive flock on the session's lock file. The kernel releases it when the
/// file is dropped or the process dies, so a killed writer never wedges a session.
/// (A distinct filename from the old marker-file lock, which it replaces.)
struct SessionLock {
    _file: fs::File,
}

impl SessionLock {
    /// Blocks until the session lock is held.
    fn acquire(dir: &Path) -> io::Result<Self> {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(".flock"))?;
        file.lock()?;
        rotation::recover(dir)?;
        Ok(Self { _file: file })
    }
}

/// Returns whether a process exists (signal 0), without writing to stderr.
pub fn process_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Performs the append log operation.
fn append_log(path: &Path, record: &LogRecord) -> io::Result<()> {
    let mut line = serde_json::to_string(record).map_err(io::Error::other)?;
    line.push('\n');
    use std::io::Write;
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// Performs the level rank operation.
fn level_rank(level: &str) -> u8 {
    match level {
        "debug" => 0,
        "info" => 1,
        "warning" => 2,
        "error" => 3,
        _ => 1,
    }
}

/// Performs the read jsonl operation.
fn read_jsonl<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Vec<T>> {
    let text = fs::read_to_string(path)?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(io::Error::other))
        .collect()
}

/// Performs the default root operation.
pub fn default_root() -> PathBuf {
    if let Some(root) = std::env::var_os("ORCHID_CONFIG") {
        return PathBuf::from(root);
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".config").join("orchid"))
        .unwrap_or_else(|| PathBuf::from(".orchid-simplified"))
}
