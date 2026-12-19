//! Confine the entire shell process tree. Checking command strings or just
//! the initial directory would miss redirections, scripts and subprocesses.
use super::{invalid, Workspace};
use crate::config::Settings;
use runtime::Runtime;
use std::{ffi::OsStr, io, process::Command};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod runtime;
mod setup;

pub(crate) fn command(settings: &Settings, workspace: &Workspace<'_>) -> io::Result<Command> {
    let cwd = workspace.base.canonicalize()?;
    workspace.check(&cwd)?;
    let roots = workspace.roots()?;
    for root in roots.iter() {
        if root.canonicalize()? != *root || !root.is_dir() {
            return Err(invalid("workspace directory has changed"));
        }
    }
    let mut runtime = Runtime::new(settings)?;
    // Resolve PATH from the same environment we pass to the command. Neither
    // the sandboxed env.bash nor model input can extend these grants.
    let environment = setup::environment(settings, &mut runtime)?;
    if let Some(path) = environment.get(OsStr::new("PATH")) {
        runtime.search_path(path, &roots);
    }
    let mut command = restricted(&roots, runtime)?;
    command.current_dir(cwd).env_clear().envs(environment);
    Ok(command)
}

#[cfg(target_os = "linux")]
use linux::restricted;
#[cfg(target_os = "macos")]
use macos::restricted;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn restricted(_: &[std::path::PathBuf], _: Runtime) -> io::Result<Command> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "bash workspace confinement is unavailable on this system",
    ))
}
