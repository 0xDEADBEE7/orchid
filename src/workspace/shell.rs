//! Confine the entire shell process tree. Checking command strings or just
//! the initial directory would miss redirections, scripts and subprocesses.
use super::{invalid, Workspace};
use crate::config::{Settings, ENV_FILE};
#[cfg(not(target_os = "linux"))]
use std::path::PathBuf;
use std::{env, io, process::Command};

#[cfg(target_os = "linux")]
mod linux;

pub(crate) fn command(settings: &Settings, workspace: &Workspace<'_>) -> io::Result<Command> {
    let cwd = workspace.base.canonicalize()?;
    workspace.check(&cwd)?;
    let roots = workspace.roots()?;
    for root in roots.iter() {
        if root.canonicalize()? != *root || !root.is_dir() {
            return Err(invalid("workspace directory has changed"));
        }
    }
    // The CLI and optional setup script are runtime inputs. This grants
    // neither write access to them nor access to their containing directories.
    let mut runtime = vec![env::current_exe()?.canonicalize()?];
    let setup = settings.root.canonicalize()?.join(ENV_FILE);
    if setup
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file())
    {
        runtime.push(setup);
    }
    let mut command = restricted(&roots, &runtime)?;
    command.current_dir(cwd).envs(settings.child_env());
    Ok(command)
}

#[cfg(target_os = "macos")]
fn restricted(roots: &[PathBuf], runtime: &[PathBuf]) -> io::Result<Command> {
    // Pass paths as parameters so even quotes or parentheses in a directory
    // name cannot change the Seatbelt profile.
    let mut command = Command::new("/usr/bin/sandbox-exec");
    let mut profile = String::from(
        r#"
        (version 1)
        (allow default)
        (deny file-read* file-write*)
        (allow file-read-metadata (literal "/var") (literal "/tmp") (literal "/etc"))
        (allow file-read* (literal "/") (subpath "/bin") (subpath "/usr/bin")
            (subpath "/usr/lib") (subpath "/System/Library")
            (literal "/dev/random") (literal "/dev/urandom"))
        (allow file-read* file-write-data (literal "/dev/null") (literal "/dev/zero"))
    "#,
    );
    for (index, root) in roots.iter().enumerate() {
        parameter(&mut command, "ROOT", index, root);
        profile.push_str(&format!(
            r#"(allow file-read-metadata (path-ancestors (param "ROOT{index}")))
               (allow file-read* file-write* (subpath (param "ROOT{index}")))"#
        ));
    }
    for (index, file) in runtime.iter().enumerate() {
        parameter(&mut command, "FILE", index, file);
        profile.push_str(&format!(
            r#"(allow file-read* (literal (param "FILE{index}")))"#
        ));
    }
    command.arg("-p").arg(profile).arg("/bin/bash");
    Ok(command)
}

#[cfg(target_os = "macos")]
fn parameter(command: &mut Command, name: &str, index: usize, value: &std::path::Path) {
    let mut arg = std::ffi::OsString::from(format!("-D{name}{index}="));
    arg.push(value);
    command.arg(arg);
}

#[cfg(target_os = "linux")]
use linux::restricted;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn restricted(_: &[PathBuf], _: &[PathBuf]) -> io::Result<Command> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "bash workspace confinement is unavailable on this system",
    ))
}
