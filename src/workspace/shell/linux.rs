//! Landlock applies in the child immediately before exec and is inherited
//! by its descendants. Require ABI 3 so even truncate-only opens are covered.
use super::super::open::open_without_links;
use super::Runtime;
use linux_raw_sys::landlock::{
    landlock_path_beneath_attr, landlock_rule_type::LANDLOCK_RULE_PATH_BENEATH,
    LANDLOCK_ACCESS_FS_EXECUTE as EXECUTE, LANDLOCK_ACCESS_FS_READ_DIR as LIST,
    LANDLOCK_ACCESS_FS_READ_FILE as READ, LANDLOCK_ACCESS_FS_TRUNCATE as TRUNCATE,
    LANDLOCK_ACCESS_FS_WRITE_FILE as WRITE,
};
use std::{
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{fs::PermissionsExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::Command,
};

// The filesystem rights up to and including TRUNCATE form a contiguous mask.
const FILESYSTEM: u32 = (TRUNCATE << 1) - 1;

pub(super) fn restricted(roots: &[PathBuf], runtime: Runtime) -> io::Result<Command> {
    let rules = ruleset()?;
    for root in roots {
        allow(&rules, root, FILESYSTEM)?;
    }
    allow_runtime(&rules, &runtime)?;
    for directory in [
        "/bin",
        "/usr/bin",
        "/lib",
        "/lib64",
        "/usr/lib",
        "/usr/lib64",
    ] {
        system(&rules, directory, READ | EXECUTE)?;
    }
    for file in ["/etc/ld.so.cache", "/dev/urandom", "/dev/random"] {
        system(&rules, file, READ)?;
    }
    for device in ["/dev/null", "/dev/zero"] {
        system(&rules, device, READ | WRITE | TRUNCATE)?;
    }
    let mut command = Command::new("/bin/bash");
    // SAFETY: the closure owns the ruleset until exec, allocates nothing
    // and makes only syscalls in the forked child. No unrestricted retry.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                || libc::syscall(libc::SYS_landlock_restrict_self, rules.as_raw_fd(), 0) != 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(command)
}

fn allow_runtime(rules: &File, runtime: &Runtime) -> io::Result<()> {
    for directory in &runtime.directories {
        allow(rules, directory, READ | LIST | EXECUTE)?;
    }
    for path in &runtime.files {
        let file = open_without_links(path, libc::O_PATH, 0)?;
        if !file.metadata()?.is_file() {
            return Err(super::invalid("bash runtime file has changed"));
        }
        grant(rules, &file, READ | EXECUTE)?;
    }
    for path in runtime.executables(false) {
        // A program may disappear or change while the toolchain is being
        // updated. Check the actual descriptor before granting access.
        let Ok(file) = open_without_links(&path, libc::O_PATH, 0) else {
            continue;
        };
        let info = file.metadata()?;
        if info.is_file() && info.permissions().mode() & 0o111 != 0 {
            grant(rules, &file, READ | EXECUTE)?;
        }
    }
    Ok(())
}

fn ruleset() -> io::Result<File> {
    let rights = u64::from(FILESYSTEM);
    // SAFETY: the first (and only required) field of landlock_ruleset_attr
    // is handled_access_fs. The kernel reads exactly the supplied size.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &rights,
            std::mem::size_of_val(&rights),
            0,
        )
    };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return Err(io::Error::new(
            error.kind(),
            format!("bash workspace requires Landlock ABI 3: {error}"),
        ));
    }
    // SAFETY: create_ruleset returned a fresh close-on-exec file descriptor.
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

fn system(rules: &File, path: &str, rights: u32) -> io::Result<()> {
    match Path::new(path).canonicalize() {
        Ok(path) => allow(rules, &path, rights),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn allow(rules: &File, path: &Path, rights: u32) -> io::Result<()> {
    let file = open_without_links(path, libc::O_PATH, 0)?;
    grant(rules, &file, rights)
}

fn grant(rules: &File, file: &File, rights: u32) -> io::Result<()> {
    let rule = landlock_path_beneath_attr {
        allowed_access: rights.into(),
        parent_fd: file.as_raw_fd(),
    };
    // SAFETY: the kernel reads this packed ABI structure synchronously.
    // Both borrowed descriptors outlive the call.
    let result = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            rules.as_raw_fd(),
            LANDLOCK_RULE_PATH_BENEATH as u32,
            &rule,
            0,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
