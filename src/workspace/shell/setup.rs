//! Only the configured startup file runs with the worker's permissions.
//! The model's command is supplied separately, to the confined Bash process.
use super::super::{expand_home, invalid};
use super::Runtime;
use crate::config::{BashSetup, Settings, SetupShell, ENV_FILE};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs, io,
    os::unix::{ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) type Environment = BTreeMap<OsString, OsString>;

// Pass the path literally. Reserve stdout for the environment, even if the
// file prints a banner. A separate status check preserves `set -e` in the file.
const SOURCE: &str = r#"
source "$1" >/dev/null
case $? in
    0) exec /usr/bin/env -0 ;;
    *) exit "$?" ;;
esac
"#;

struct Profile<'a> {
    setup: &'a BashSetup,
    file: PathBuf,
    metadata: fs::Metadata,
}

fn error(setup: &BashSetup, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("bash_setup {}: {error}", setup.file.display()),
    )
}

pub(super) fn environment(settings: &Settings, runtime: &mut Runtime) -> io::Result<Environment> {
    let profile = resolve(settings)?;
    let env_bash = settings.root.canonicalize()?.join(ENV_FILE);
    let mut child_env = settings.child_env();
    if profile
        .as_ref()
        .is_some_and(|profile| profile.matches(&env_bash))
    {
        // A trusted env.bash needs neither a second run nor a sandbox grant.
        child_env.retain(|(key, _)| *key != "BASH_ENV");
    } else if env_bash
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file())
    {
        runtime.files.insert(env_bash);
    }
    let mut vars = match profile {
        Some(profile) => profile
            .source(&child_env)
            .and_then(|bytes| parse_environment(&bytes))
            .map_err(|err| error(profile.setup, err))?,
        None => env::vars_os().collect(),
    };
    vars.extend(
        child_env
            .into_iter()
            .map(|(key, value)| (OsString::from(key), value)),
    );
    Ok(vars)
}

fn resolve(settings: &Settings) -> io::Result<Option<Profile<'_>>> {
    let Some(setup) = &settings.bash_setup else {
        return Ok(None);
    };
    let file = expand_home(&setup.file, &settings.root)
        .and_then(|path| path.canonicalize())
        .map_err(|err| error(setup, err))?;
    let metadata = file.metadata().map_err(|err| error(setup, err))?;
    if !metadata.is_file() {
        return Err(error(setup, invalid("expected a regular file")));
    }
    Ok(Some(Profile {
        file,
        setup,
        metadata,
    }))
}

impl Profile<'_> {
    // A symlink or hard link can give the startup file a second name.
    fn matches(&self, path: &Path) -> bool {
        path.metadata().is_ok_and(|other| {
            other.dev() == self.metadata.dev() && other.ino() == self.metadata.ino()
        })
    }

    fn source(&self, child_env: &[(&str, OsString)]) -> io::Result<Vec<u8>> {
        let (shell, flags): (&str, &[&str]) = match self.setup.shell {
            SetupShell::Bash => ("/bin/bash", &["--noprofile", "--norc"]),
            SetupShell::Zsh => ("/bin/zsh", &["-f"]),
        };
        let output = Command::new(shell)
            .args(flags)
            .args(["-c", SOURCE, "orchid-setup"])
            .arg(&self.file)
            .current_dir(self.file.parent().unwrap())
            .envs(child_env.iter().map(|(key, value)| (*key, value)))
            // Never promote env.bash or an inherited startup file to trusted setup.
            .env_remove("BASH_ENV")
            .env_remove("ENV")
            .stderr(Stdio::null())
            .output()
            .map_err(|error| io::Error::new(error.kind(), format!("{shell}: {error}")))?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "{shell} failed ({})",
                output.status
            )));
        }
        Ok(output.stdout)
    }
}

// Keep unsets as well as exports. Values may contain newlines, '=' and
// non-UTF-8 bytes. Never interpret them as shell code or include them in errors.
fn parse_environment(output: &[u8]) -> io::Result<Environment> {
    let records = output
        .strip_suffix(&[0])
        .ok_or_else(|| invalid("setup did not return an environment"))?;
    let mut environment = Environment::new();
    for record in records.split(|&byte| byte == 0) {
        let split = record
            .iter()
            .position(|&byte| byte == b'=')
            .filter(|&index| index > 0)
            .ok_or_else(|| invalid("invalid setup environment"))?;
        let key = &record[..split];
        if !matches!(key, b"BASH_ENV" | b"PWD" | b"OLDPWD" | b"SHLVL" | b"_") {
            environment.insert(
                OsString::from_vec(key.to_owned()),
                OsString::from_vec(record[split + 1..].to_owned()),
            );
        }
    }
    Ok(environment)
}
