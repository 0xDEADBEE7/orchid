//! Resolve grants when an agent is installed. At execution time the stored
//! absolute paths are authoritative, even if a symlink or agent file changed.
use crate::{agent::Agent, Metadata};
use std::{
    env, io,
    path::{Path, PathBuf},
};

mod open;
pub(crate) use open::{read, write};

impl Agent {
    pub(crate) fn resolve_workspace(&mut self, root: &Path) -> io::Result<()> {
        let mut directories = Vec::new();
        for input in self.workspace.iter().flatten() {
            let directory = canonical_dir(input, root).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("workspace {}: {error}", input.display()),
                )
            })?;
            if !directories.contains(&directory) {
                directories.push(directory);
            }
        }
        self.workspace = Some(directories);
        Ok(())
    }
}

fn canonical_dir(input: &Path, root: &Path) -> io::Result<PathBuf> {
    if input.as_os_str().is_empty() {
        return Err(invalid("directory must not be empty"));
    }
    let path = expand_home(input, root)?.canonicalize()?;
    if !path.is_dir() || path.to_str().is_none() {
        return Err(invalid("expected a directory with a UTF-8 path"));
    }
    Ok(path)
}

pub(crate) fn expand_home(input: &Path, base: &Path) -> io::Result<PathBuf> {
    if let Ok(suffix) = input.strip_prefix("~") {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| invalid("expanding ~ requires an absolute HOME"))?;
        return Ok(home.join(suffix));
    }
    Ok(base.join(input))
}

impl Metadata {
    pub(crate) fn include_working_dir(&mut self, root: &Path) {
        let dir = self.working_dir.as_deref().map(Path::new).unwrap_or(root);
        let workspace = self.agent.workspace.get_or_insert_default();
        self.working_dir_in_agent_workspace = workspace.iter().any(|path| path == dir);
        if !self.working_dir_in_agent_workspace {
            workspace.push(dir.to_owned());
        }
    }

    pub(crate) fn move_workspace(&mut self, previous: Option<&str>, root: &Path) {
        if !self.working_dir_in_agent_workspace {
            let previous = previous.map(Path::new).unwrap_or(root);
            if let Some(workspace) = &mut self.agent.workspace {
                workspace.retain(|path| path != previous);
            }
        }
        self.include_working_dir(root);
    }
}

/// Relative paths start at base. Only the snapshot grants access, including
/// when an owner has edited the roots to remove the original base.
pub(crate) struct Workspace<'a> {
    base: &'a Path,
    roots: Option<&'a [PathBuf]>,
    temp: Option<&'a Path>,
}

impl<'a> Workspace<'a> {
    pub fn new(agent: &'a Agent, base: &'a Path) -> Self {
        Self {
            base,
            roots: agent.workspace.as_deref(),
            temp: None,
        }
    }

    pub fn with_temp(mut self, temp: Option<&'a Path>) -> Self {
        self.temp = temp;
        self
    }

    pub fn roots(&self) -> Vec<&Path> {
        let mut roots = match self.roots {
            Some(paths) => paths.iter().map(PathBuf::as_path).collect(),
            None => vec![self.base],
        };
        if let Some(temp) = self.temp {
            if !roots.contains(&temp) {
                roots.push(temp);
            }
        }
        roots
    }

    fn check(&self, resolved: &Path) -> io::Result<()> {
        let allowed = match self.roots {
            // Library callers and older sessions without a snapshot.
            None => resolved.starts_with(self.base.canonicalize()?),
            Some(roots) if roots.iter().all(|root| root.is_absolute()) => {
                roots.iter().any(|root| resolved.starts_with(root))
            }
            Some(_) => return Err(invalid("session workspace paths must be absolute")),
        };
        if allowed || self.temp.is_some_and(|root| resolved.starts_with(root)) {
            Ok(())
        } else {
            Err(invalid("path is outside the session workspace"))
        }
    }

    pub fn file(&self, input: &str) -> io::Result<PathBuf> {
        let path = expand_home(Path::new(input), self.base)?;
        let name = path
            .file_name()
            .filter(|_| !input.is_empty())
            .ok_or_else(|| invalid("path is empty"))?;
        // A missing leaf may be created. Never treat a dangling link as one.
        let resolved = match path.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => path
                .canonicalize()
                .map_err(|_| invalid("path is a broken symbolic link"))?,
            Ok(_) => path.canonicalize()?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                path.parent().unwrap().canonicalize()?.join(name)
            }
            Err(err) => return Err(err),
        };
        self.check(&resolved)?;
        Ok(resolved)
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
