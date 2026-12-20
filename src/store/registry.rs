//! Maintain the reverse side of a session's parent link under the parent's lock.
use super::{persist, SessionLock, Store};
use crate::{Child, Metadata, Session};
use std::{collections::HashMap, fs, io, path::Path};

struct Parent {
    _lock: SessionLock,
    metadata: Metadata,
}

impl Store {
    /// An inherited parent may belong to a different configuration root.
    pub fn create_with_inherited_parent(&self, session: &Session, prompt: &str) -> io::Result<()> {
        self.create_registered(session, prompt, true)
    }

    pub(super) fn create_registered(
        &self,
        session: &Session,
        prompt: &str,
        inherited: bool,
    ) -> io::Result<()> {
        let mut session = session.clone();
        let child = &mut session.metadata;
        // Bare library sessions can have neither an agent nor a directory.
        if child.agent.workspace.is_some()
            || child.working_dir.is_some()
            || !child.agent.prompt.is_empty()
        {
            child.agent.resolve_workspace(&self.root)?;
            child.include_working_dir(&self.root);
        }
        let dir = self.path(&child.id);
        persist::create(&dir, || {
            self.commit(&mut session, Some(prompt), inherited)?;
            self.record(&session.metadata, super::Change::Created);
            Ok(())
        })
    }

    /// The caller holds this session's exclusive lock. Always lock upwards
    /// and replace only the direct parent's metadata, never its event stream.
    pub(super) fn commit(
        &self,
        session: &mut Session,
        prompt: Option<&str>,
        optional_parent: bool,
    ) -> io::Result<()> {
        let child = &mut session.metadata;
        let mut parent = self.lock_parent(child, optional_parent)?;
        let registration = if let Some(parent) = &mut parent {
            let metadata = &mut parent.metadata;
            let last = metadata
                .children
                .get(&child.id)
                .map_or(0, |entry| entry.version);
            let version = last
                .max(child.parent_version.unwrap_or(0))
                .checked_add(1)
                .ok_or_else(|| io::Error::other("child update version exhausted"))?;
            child.parent_version = Some(version);
            metadata
                .children
                .insert(child.id.clone(), Child::from(&*child));
            Some(self.stage_metadata(metadata)?)
        } else {
            None
        };
        let metadata = self.stage_metadata(child)?;
        persist::save(
            &self.path(&child.id),
            session,
            prompt,
            metadata,
            registration,
        )
    }

    /// Hooks run after release, so never save the worker's stale session.
    pub(crate) fn refresh_subscription(&self, id: &str) -> io::Result<()> {
        let _lock = SessionLock::acquire(&self.path(id))?;
        let mut metadata = self.metadata(id)?;
        if metadata.pid.is_none() {
            let previous = metadata.subscription.take();
            metadata.refresh_subscription(&self.root);
            if previous != metadata.subscription {
                self.stage_metadata(&metadata)?.publish()?;
            }
        }
        Ok(())
    }

    /// A later failed save must not lose the evidence of a previous crash.
    fn stage_metadata(&self, metadata: &Metadata) -> io::Result<persist::Staged> {
        let dir = self.path(&metadata.id);
        if dir.join("metadata.json.tmp").is_file() {
            persist::repair_metadata(&dir, &self.metadata(&metadata.id)?)?;
        }
        persist::stage_metadata(&dir, metadata)
    }

    pub(super) fn archive_registered(
        &self,
        child: &Metadata,
        dir: &Path,
        archive: &Path,
    ) -> io::Result<()> {
        let Some(mut parent) = self.lock_parent(child, true)? else {
            return fs::rename(dir, archive);
        };
        let metadata = &mut parent.metadata;
        metadata.children.remove(&child.id);
        let change = self.stage_metadata(metadata)?;
        fs::rename(dir, archive)?;
        if let Err(error) = change.publish() {
            fs::rename(archive, dir)?;
            return Err(error);
        }
        Ok(())
    }

    fn lock_parent(&self, child: &Metadata, optional: bool) -> io::Result<Option<Parent>> {
        let Some(id) = &child.parent else {
            return Ok(None);
        };
        let missing = || {
            if optional {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("--parent {id}: no such session"),
                ))
            }
        };
        // Never follow a path from an environment variable or an old session.
        if matches!(id.as_str(), "" | "." | "..")
            || id.contains(['/', '\\', '\0'])
            || id.eq_ignore_ascii_case(&child.id)
        {
            return missing();
        }
        let dir = self.path(id);
        let lock = || {
            if !dir.symlink_metadata()?.is_dir() || !dir.join("metadata.json").try_exists()? {
                return missing();
            }
            let _lock = SessionLock::metadata(&dir)?;
            let metadata = self.metadata(id)?;
            Ok(Some(Parent { _lock, metadata }))
        };
        match lock() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => missing(),
            Err(error) => Err(io::Error::new(
                error.kind(),
                format!("--parent {id}: {error}"),
            )),
            parent => parent,
        }
    }

    /// Read-only, including for sessions created before the reverse index.
    pub fn metadata(&self, id: &str) -> io::Result<Metadata> {
        let (mut metadata, rebuild) = self.read_metadata(id)?;
        if rebuild {
            metadata.children = self
                .metadata_entries()?
                .into_iter()
                .filter(|(entry, _)| entry.parent.as_deref() == Some(id))
                .map(|(entry, _)| (entry.id.clone(), Child::from(&entry)))
                .collect();
        }
        Ok(metadata)
    }

    fn read_metadata(&self, id: &str) -> io::Result<(Metadata, bool)> {
        let dir = self.path(id);
        let mut raw: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("metadata.json"))?)
                .map_err(io::Error::other)?;
        if raw["children"].is_array() {
            raw.as_object_mut().unwrap().remove("children");
        }
        // A writer killed between the child and parent renames leaves the
        // staged parent file behind. Recompute from the surviving sessions.
        let rebuild = raw.get("children").is_none() || dir.join("metadata.json.tmp").is_file();
        let mut metadata: Metadata = serde_json::from_value(raw).map_err(io::Error::other)?;
        if metadata.id != id {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "session id does not match its directory",
            ));
        }
        if metadata.agent.workspace.is_none()
            && (metadata.working_dir.is_some() || !metadata.agent.prompt.is_empty())
        {
            metadata.include_working_dir(&self.root);
        }
        Ok((metadata, rebuild))
    }

    fn metadata_entries(&self) -> io::Result<Vec<(Metadata, bool)>> {
        Ok(fs::read_dir(self.root.join("sessions"))?
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let name = entry.file_name();
                let id = name.to_str()?;
                if !entry.file_type().ok()?.is_dir() {
                    return None;
                }
                self.read_metadata(id).ok()
            })
            .collect())
    }

    /// Resolve all legacy links in one pass without opening transcripts.
    pub fn list_metadata(&self) -> io::Result<Vec<Metadata>> {
        let mut entries = self.metadata_entries()?;
        let mut missing = HashMap::new();
        for (index, (metadata, rebuild)) in entries.iter_mut().enumerate() {
            if *rebuild {
                metadata.children.clear();
                missing.insert(metadata.id.clone(), index);
            }
        }
        if !missing.is_empty() {
            let links = entries
                .iter()
                .filter_map(|(child, _)| {
                    let index = missing.get(child.parent.as_ref()?)?;
                    Some((*index, Child::from(child)))
                })
                .collect::<Vec<_>>();
            for (index, child) in links {
                entries[index].0.children.insert(child.id.clone(), child);
            }
        }
        Ok(entries.into_iter().map(|(metadata, _)| metadata).collect())
    }
}
