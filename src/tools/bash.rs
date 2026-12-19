//! Prepare the environment separately so Bash and Zsh startup files work
//! the same way. Only the final Bash process receives the tool command.
use crate::{
    config::{BashSetup, Settings, SetupShell},
    workspace::expand_home,
};
use std::{
    ffi::OsStr,
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::{Command, Stdio},
};

pub(super) fn command(settings: &Settings, dir: &Path) -> io::Result<Command> {
    let mut bash = Command::new("/bin/bash");
    bash.current_dir(dir);
    if let Some(setup) = &settings.bash_setup {
        if !dir.is_dir() {
            return Err(super::invalid("invalid Bash working directory"));
        }
        apply_setup(&mut bash, settings, setup).map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("bash_setup {}: {err}", setup.file.display()),
            )
        })?;
        bash.envs(settings.orchid_env());
    } else {
        bash.envs(settings.child_env());
    }
    Ok(bash)
}

fn apply_setup(bash: &mut Command, settings: &Settings, setup: &BashSetup) -> io::Result<()> {
    let file = expand_home(&setup.file, &settings.root)?.canonicalize()?;
    if !file.is_file() {
        return Err(super::invalid("expected a regular file"));
    }
    let (shell, flags): (&str, &[&str]) = match setup.shell {
        SetupShell::Bash => ("/bin/bash", &["--noprofile", "--norc"]),
        SetupShell::Zsh => ("/bin/zsh", &["-f"]),
    };
    // Pass the filename literally. Keep startup output out of tool results,
    // and check the status separately so 'set -e' works in a sourced file.
    let script = r#"
        source "$1" >/dev/null
        case $? in
            0) exec /usr/bin/env -0 ;;
            *) exit "$?" ;;
        esac
    "#;
    let output = Command::new(shell)
        .args(flags)
        .args(["-c", script, "orchid-setup"])
        .arg(&file)
        .current_dir(file.parent().unwrap())
        .envs(settings.orchid_env())
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .stderr(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "{shell} failed ({})",
            output.status
        )));
    }
    import_environment(bash, &output.stdout)
}

// Replace the inherited environment so unset takes effect too. NUL
// separators preserve multiline values, '=' and non-UTF-8 bytes.
fn import_environment(bash: &mut Command, output: &[u8]) -> io::Result<()> {
    let records = output
        .strip_suffix(&[0])
        .ok_or_else(|| super::invalid("setup did not return an environment"))?;
    bash.env_clear();
    for record in records.split(|&byte| byte == 0) {
        let split = record
            .iter()
            .position(|&byte| byte == b'=')
            .filter(|&index| index > 0)
            .ok_or_else(|| super::invalid("invalid setup environment"))?;
        let key = &record[..split];
        if !matches!(key, b"BASH_ENV" | b"PWD" | b"OLDPWD" | b"SHLVL" | b"_") {
            bash.env(
                OsStr::from_bytes(key),
                OsStr::from_bytes(&record[split + 1..]),
            );
        }
    }
    Ok(())
}
