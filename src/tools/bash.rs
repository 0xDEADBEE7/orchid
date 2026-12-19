//! Prepare the environment separately so Bash and Zsh startup files work
//! the same way. Only the final Bash process receives the tool command.
use crate::{
    config::{BashSetup, Settings, SetupShell},
    workspace::expand_home,
};
use std::{
    ffi::OsStr,
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::Path,
    process::{Command, Stdio},
};

fn private_dir(path: &Path) -> io::Result<()> {
    if let Err(err) = std::fs::DirBuilder::new().mode(0o700).create(path) {
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    let meta = path.symlink_metadata()?;
    let uid = unsafe { libc::geteuid() };
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("unsafe temporary directory: {}", path.display()),
        ));
    }
    Ok(())
}

#[test]
fn private_dir_reuses_only_private_directories() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let base = tempfile::tempdir().unwrap();
    let path = base.path().join("session");
    private_dir(&path).unwrap();
    private_dir(&path).unwrap();
    let link = base.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(private_dir(&link).is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(private_dir(&path).is_err());
}

pub(crate) fn prepare(
    settings: &mut Settings,
    session: &crate::model::Session,
    model: &str,
) -> io::Result<()> {
    let context = &mut settings.bash_context;
    context.push(("ORCHDID_MODEL", model.into()));
    if let Some(parent) = &session.metadata.parent {
        context.push(("ORCHID_PARENT_SESSION_ID", parent.into()));
    }
    let id = uuid::Uuid::parse_str(&session.metadata.id)
        .map_err(|_| super::invalid("invalid session ID"))?;
    let parent = Path::new("/tmp/orchid");
    private_dir(parent)?;
    let tmp = parent.join(id.to_string());
    private_dir(&tmp)?;
    context.push(("TMPDIR", tmp.as_os_str().to_owned()));
    // macOS resolves /tmp to /private/tmp for file-tool checks.
    let root = tmp.canonicalize()?;
    let base = session.metadata.working_dir.as_deref().map(Path::new);
    let roots = settings
        .agent
        .workspace
        .get_or_insert_with(|| vec![base.unwrap_or(&settings.root).to_owned()]);
    if !roots.contains(&root) {
        roots.push(root);
    }
    Ok(())
}

fn baseline(shell: &mut Command, settings: &Settings, dir: &Path) {
    shell.env_clear();
    for key in ["HOME", "USER", "LOGNAME", "PATH", "TZ"] {
        if let Some(value) = std::env::var_os(key) {
            shell.env(key, value);
        }
    }
    let lang = std::env::var_os("LANG").filter(|s| !s.is_empty());
    shell.env("LANG", lang.unwrap_or_else(|| "en_US.UTF-8".into()));
    context(shell, settings, dir);
}

fn context(shell: &mut Command, settings: &Settings, dir: &Path) {
    let workspace = match &settings.agent.workspace {
        Some(roots) => roots
            .iter()
            .map(|p| p.as_os_str())
            .collect::<Vec<_>>()
            .join(OsStr::new(" ")),
        None => dir.as_os_str().to_owned(),
    };
    shell
        .env("SHELL", "/bin/bash")
        .env("WORKSPACE", workspace)
        .env_remove("ORCHID_PARENT_SESSION_ID")
        .envs(settings.orchid_env())
        .envs(settings.bash_context.iter().cloned());
}

pub(super) fn command(settings: &Settings, dir: &Path) -> io::Result<Command> {
    let mut bash = Command::new("/bin/bash");
    bash.current_dir(dir);
    if let Some(setup) = &settings.bash_setup {
        if !dir.is_dir() {
            return Err(super::invalid("invalid Bash working directory"));
        }
        apply_setup(&mut bash, settings, setup, dir).map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("bash_setup {}: {err}", setup.file.display()),
            )
        })?;
        context(&mut bash, settings, dir);
    } else {
        baseline(&mut bash, settings, dir);
        let file = settings.root.join(crate::config::ENV_FILE);
        if file.is_file() {
            bash.env("BASH_ENV", file);
        }
    }
    Ok(bash)
}

fn apply_setup(
    bash: &mut Command,
    settings: &Settings,
    setup: &BashSetup,
    dir: &Path,
) -> io::Result<()> {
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
    let mut startup = Command::new(shell);
    baseline(&mut startup, settings, dir);
    let output = startup
        .args(flags)
        .args(["-c", script, "orchid-setup"])
        .arg(&file)
        .current_dir(file.parent().unwrap())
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
