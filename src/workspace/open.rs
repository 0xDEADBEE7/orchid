//! Open the checked, canonical path without following a link swapped in
//! between path resolution and the actual read or write.
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

pub(crate) fn read(path: &Path) -> io::Result<String> {
    let mut content = String::new();
    open(path, false)?.read_to_string(&mut content)?;
    Ok(content)
}

pub(crate) fn write(path: &Path, content: &str) -> io::Result<()> {
    open(path, true)?.write_all(content.as_bytes())
}

#[cfg(not(target_os = "linux"))]
fn open(path: &Path, write: bool) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(target_os = "macos")]
    let flags = libc::O_NOFOLLOW_ANY;
    #[cfg(not(target_os = "macos"))]
    let flags = libc::O_NOFOLLOW;
    File::options()
        .read(!write)
        .write(write)
        .create(write)
        .truncate(write)
        .custom_flags(flags)
        .open(path)
}

#[cfg(target_os = "linux")]
fn open(path: &Path, write: bool) -> io::Result<File> {
    let flags = if write {
        libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC
    } else {
        libc::O_RDONLY
    };
    open_without_links(path, flags, if write { 0o666 } else { 0 })
}

#[cfg(target_os = "linux")]
pub(crate) fn open_without_links(path: &Path, flags: i32, mode: u64) -> io::Result<File> {
    use linux_raw_sys::general::{open_how, RESOLVE_NO_SYMLINKS};
    use std::{
        ffi::CString,
        os::{fd::FromRawFd, unix::ffi::OsStrExt},
    };
    let path = CString::new(path.as_os_str().as_bytes())?;
    let options = open_how {
        flags: (flags | libc::O_CLOEXEC) as u64,
        mode,
        resolve: RESOLVE_NO_SYMLINKS.into(),
    };
    // SAFETY: both pointers remain valid for the syscall. On success openat2
    // returns a new descriptor whose ownership passes to File exactly once.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            libc::AT_FDCWD,
            path.as_ptr(),
            &options,
            std::mem::size_of_val(&options),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}
