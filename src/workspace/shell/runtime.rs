//! Read-only inputs to the shell. PATH grants the programs in a directory,
//! never the directory tree. Only the global config can add data paths.
use super::super::{expand_home, invalid};
use crate::config::Settings;
use std::{
    collections::BTreeSet,
    env,
    ffi::OsStr,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Runtime {
    pub files: BTreeSet<PathBuf>,
    pub directories: BTreeSet<PathBuf>,
    pub bins: BTreeSet<PathBuf>,
    // macOS checks metadata access to a symlink as well as its destination.
    pub aliases: BTreeSet<PathBuf>,
}

impl Runtime {
    pub fn new(settings: &Settings) -> io::Result<Self> {
        let mut runtime = Self::default();
        runtime.files.insert(env::current_exe()?.canonicalize()?);
        for path in &settings.bash_read_only {
            runtime
                .add_read_only(path, &settings.root)
                .map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!("bash_read_only {}: {error}", path.display()),
                    )
                })?;
        }
        Ok(runtime)
    }

    fn add_read_only(&mut self, input: &Path, root: &Path) -> io::Result<()> {
        if input.as_os_str().is_empty() {
            return Err(invalid("path must not be empty"));
        }
        let path = std::path::absolute(expand_home(input, root)?)?;
        let resolved = path.canonicalize()?;
        let metadata = resolved.metadata()?;
        if path != resolved {
            self.aliases.insert(path);
        }
        if metadata.is_dir() {
            self.directories.insert(resolved);
        } else if metadata.is_file() {
            self.files.insert(resolved);
        } else {
            return Err(invalid("expected a regular file or directory"));
        }
        Ok(())
    }

    pub fn search_path(&mut self, path: &OsStr, roots: &[PathBuf]) {
        for entry in env::split_paths(path) {
            let Some(dir) = bin_directory(&entry, roots) else {
                continue;
            };
            if entry != dir {
                self.aliases.insert(entry);
            }
            if dir != Path::new("/bin") && dir != Path::new("/usr/bin") {
                self.bins.insert(dir);
            }
        }
    }

    // Seatbelt can filter direct children by execute bits. Landlock requires
    // one rule per file. Both need the resolved targets of executable links.
    pub fn executables(&self, links_only: bool) -> BTreeSet<PathBuf> {
        self.bins
            .iter()
            .filter_map(|dir| fs::read_dir(dir).ok())
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| executable(entry, links_only))
            .collect()
    }
}

// Relative entries already use workspace rights. Avoid following links
// planted in a writable directory, even if PATH names it through an alias.
fn bin_directory(entry: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let writable = |path: &Path| roots.iter().any(|root| path.starts_with(root));
    if !entry.is_absolute() || writable(entry) {
        return None;
    }
    let dir = entry.canonicalize().ok()?;
    if !dir.is_dir() || writable(&dir) {
        return None;
    }
    if entry != dir
        && entry
            .ancestors()
            .skip(1)
            .any(|parent| parent.canonicalize().is_ok_and(|path| writable(&path)))
    {
        return None;
    }
    Some(dir)
}

fn executable(entry: fs::DirEntry, links_only: bool) -> Option<PathBuf> {
    let kind = entry.file_type().ok()?;
    let path = if kind.is_symlink() {
        entry.path().canonicalize().ok()?
    } else if !links_only && kind.is_file() {
        entry.path()
    } else {
        return None;
    };
    let metadata = path.metadata().ok()?;
    (metadata.is_file() && metadata.permissions().mode() & 0o111 != 0).then_some(path)
}
