//! A single active keyboard service per session. The kernel releases the lock on exit.
#![allow(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use kbd53_i18n::{io_error, text};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SingletonError {
    #[error("{}", text::service_running_pid(.pid))]
    AlreadyRunning { pid: u32 },
    #[error("{}", text::service_lock_failed(io_error(.source), .path.display()))]
    Io { path: PathBuf, source: io::Error },
}

fn uid() -> u32 {
    // SAFETY: getuid takes no arguments and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(target_os = "linux")]
pub fn default_lock_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("kbd53d.lock"))
        .unwrap_or_else(|| PathBuf::from(format!("/tmp/kbd53d-{}.lock", uid())))
}

#[cfg(target_os = "macos")]
pub fn default_lock_path() -> PathBuf {
    crate::ipc::fallback_dir().join("kbd53d.lock")
}

/// Keep the returned file open for the entire lifetime of the daemon.
pub fn acquire(path: &Path) -> Result<File, SingletonError> {
    let error = |source| SingletonError::Io {
        path: path.into(),
        source,
    };
    #[cfg(target_os = "macos")]
    crate::ipc::prepare_directory(path).map_err(error)?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(error)?;
    let meta = file.metadata().map_err(error)?;
    if !meta.is_file() || meta.uid() != uid() || meta.nlink() != 1 {
        return Err(error(io::Error::other(text::service_lock_invalid())));
    }
    // Rust 1.85 lacks File::try_lock. Linux ties flock to this open file.
    // SAFETY: the descriptor is valid for the duration of the call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::WouldBlock {
            return Err(error(err));
        }
        let mut contents = String::new();
        let _ = file.take(32).read_to_string(&mut contents);
        let pid = contents.trim().parse().unwrap_or(0);
        return Err(SingletonError::AlreadyRunning { pid });
    }
    file.set_len(0).map_err(error)?;
    writeln!(file, "{}", std::process::id()).map_err(error)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn exclusive_until_drop_even_when_a_stale_pid_exists() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("kbd53d.lock");
        fs::write(&path, "123456789012345").unwrap();
        let first = acquire(&path).unwrap();
        let id = std::process::id();
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{id}\n"));
        assert!(matches!(acquire(&path), Err(SingletonError::AlreadyRunning { pid }) if pid == id));
        drop(first);
        assert!(acquire(&path).is_ok());
    }

    #[test]
    fn never_truncates_linked_files() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("keep");
        fs::write(&target, "original").unwrap();
        let symlink = temp.path().join("symbolic");
        let hard = temp.path().join("hard");
        std::os::unix::fs::symlink(&target, &symlink).unwrap();
        fs::hard_link(&target, &hard).unwrap();
        assert!(acquire(&symlink).is_err());
        assert!(acquire(&hard).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), "original");
    }
}
