//! Apply Seatbelt to the command shell and all of its descendants.
use super::Runtime;
use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Command,
};

// An inaccessible optional config (notably ~/.gitconfig) should look absent.
// EPERM makes programs such as Git abort before even printing their version.
const PROFILE: &str = r#"
    (version 1)
    (allow default)
    (deny file-read* (with errno ENOENT))
    (deny file-write*)
    (allow file-read-metadata (literal "/var") (literal "/tmp") (literal "/etc")
        (literal "/private/var/db/xcode_select_link"))
    (allow file-read* (literal "/") (subpath "/bin") (subpath "/usr/bin")
        (subpath "/usr/lib") (subpath "/System/Library")
        (subpath "/Library/Developer/CommandLineTools")
        (subpath "/Applications/Xcode.app/Contents/Developer")
        (literal "/dev/random") (literal "/dev/urandom"))
    (allow file-read* file-write-data (literal "/dev/null") (literal "/dev/zero"))

    (define (workspace dir)
        (allow file-read-metadata (path-ancestors dir))
        (allow file-read* file-write* (subpath dir)))
    (define (input-file path) (allow file-read* (literal path)))
    (define (input-dir dir) (allow file-read* (subpath dir)))
    (define (alias-path path)
        (allow file-read-metadata (literal path) (path-ancestors path)))
    (define (bin-dir dir)
        (let ((child (regex (string-append "^" (regex-quote dir) "/[^/]+$"))))
            (allow file-read-metadata (require-all child (vnode-type SYMLINK)))
            (allow file-read* (require-all child (vnode-type REGULAR-FILE)
                (require-any (file-mode #o0100) (file-mode #o0010) (file-mode #o0001))))))
    (define (brew-prefix prefix)
        (allow file-read-metadata (require-all (vnode-type SYMLINK)
            (require-any (subpath (string-append prefix "/opt"))
                         (subpath (string-append prefix "/lib"))))))
"#;

pub(super) fn restricted(roots: &[PathBuf], mut runtime: Runtime) -> io::Result<Command> {
    let mut command = Command::new("/usr/bin/sandbox-exec");
    let mut profile = PROFILE.to_owned();
    let brew = toolchains(&mut runtime);
    parameters(&mut command, &mut profile, "workspace", roots);
    parameters(&mut command, &mut profile, "brew-prefix", &brew);
    parameters(&mut command, &mut profile, "bin-dir", &runtime.bins);
    parameters(&mut command, &mut profile, "alias-path", &runtime.aliases);
    parameters(
        &mut command,
        &mut profile,
        "input-dir",
        &runtime.directories,
    );
    parameters(&mut command, &mut profile, "input-file", &runtime.files);
    command.arg("-p").arg(profile).arg("/bin/bash");
    Ok(command)
}

fn toolchains(runtime: &mut Runtime) -> Vec<PathBuf> {
    // The shims in /usr/bin consult xcrun's cache. Grant only the existing
    // regular file, never write access or the surrounding temporary directory.
    if let Ok(dir) = env::temp_dir().canonicalize() {
        let cache = dir.join("xcrun_db");
        if cache.symlink_metadata().is_ok_and(|m| m.is_file()) {
            runtime.files.insert(cache);
        }
    }
    // Homebrew links tools and their libraries to versioned packages in the
    // Cellar. Keep the prefix's etc, var and other user data out of the grant.
    let targets = runtime.executables(true);
    let mut brew = Vec::new();
    for prefix in [Path::new("/opt/homebrew"), Path::new("/usr/local")] {
        let cellar = prefix.join("Cellar");
        if runtime
            .bins
            .iter()
            .chain(&targets)
            .any(|p| p.starts_with(&cellar))
        {
            runtime.directories.insert(cellar);
            brew.push(prefix.to_path_buf());
        }
    }
    runtime.files.extend(
        targets
            .into_iter()
            .filter(|file| !runtime.directories.iter().any(|dir| file.starts_with(dir))),
    );
    brew
}

// Parameter values cannot change the profile, even with quotes, parentheses
// or regular expression syntax in the directory name.
fn parameters<'a>(
    command: &mut Command,
    profile: &mut String,
    rule: &str,
    paths: impl IntoIterator<Item = &'a PathBuf>,
) {
    for (index, path) in paths.into_iter().enumerate() {
        let mut arg = OsString::from(format!("-D{rule}{index}="));
        arg.push(path);
        command.arg(arg);
        profile.push_str(&format!(r#"({rule} (param "{rule}{index}"))"#));
    }
}
