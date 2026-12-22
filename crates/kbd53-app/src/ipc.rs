//! One newline-terminated command and one `OK` or `ERR` reply per Unix connection.

use std::cell::OnceCell;
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use kbd53_config::Hotkey;
use kbd53_core::layout::LayoutId;
use thiserror::Error;

const MAX_REQUEST: usize = 256;
const MAX_RESPONSE: usize = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_millis(500);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),
    #[error("malformed IPC message: {0}")]
    Malformed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IpcKind {
    Status,
    Pause,
    Resume,
    Reload,
    Version,
    Layouts,
    Switch(LayoutId),
    Quit,
    Convert,
    Word,
    Undo,
    Auto(bool),
    Hotkey(Hotkey),
}

#[derive(Debug, Clone)]
pub(crate) enum IpcResponse {
    Ok(String),
    Err(String),
}

#[derive(Debug)]
pub(crate) struct IpcRequest {
    pub(crate) kind: IpcKind,
    client: UnixStream,
}

impl IpcRequest {
    /// Write synchronously so even QUIT is acknowledged before the main loop exits.
    pub(crate) fn respond(self, reply: IpcResponse) {
        if let Err(error) = write_reply(self.client, reply) {
            tracing::debug!(%error, "IPC client disconnected before reply");
        }
    }
}

fn write_reply(mut client: UnixStream, response: IpcResponse) -> io::Result<()> {
    client.set_write_timeout(Some(IO_TIMEOUT))?;
    let (status, payload) = match response {
        IpcResponse::Ok(text) => ("OK", text),
        IpcResponse::Err(text) => ("ERR", text),
    };
    if payload.len() > MAX_RESPONSE - status.len() - 1 {
        return client.write_all(b"ERR reply too large\n");
    }
    let payload = payload.replace(['\n', '\r'], " ");
    client.write_all(format!("{status} {payload}\n").as_bytes())
}

#[must_use]
pub fn socket_path(cfg: &kbd53_config::Config) -> PathBuf {
    if cfg.ipc.socket.as_os_str().is_empty() {
        default_socket_path()
    } else {
        cfg.ipc.socket.clone()
    }
}

#[allow(unsafe_code)]
fn uid() -> u32 {
    // SAFETY: geteuid has no arguments or preconditions.
    unsafe { libc::geteuid() }
}

fn fallback_dir() -> PathBuf {
    PathBuf::from(format!("/tmp/kbd53-{}", uid()))
}

#[must_use]
fn default_socket_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(fallback_dir)
        .join("kbd53.sock")
}

fn prepare_directory(path: &Path) -> io::Result<()> {
    let dir = fallback_dir();
    if path.parent() != Some(&dir) {
        return Ok(());
    }
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != uid() || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "unsafe IPC runtime directory",
        ));
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct SocketId(u64, u64);

impl SocketId {
    fn at(path: &Path) -> io::Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.file_type().is_socket() || meta.uid() != uid() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "expected a Unix socket owned by this user",
            ));
        }
        Ok(Self(meta.dev(), meta.ino()))
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        if Self::at(path)? != *self {
            return Err(io::Error::new(ErrorKind::AddrInUse, "socket was replaced"));
        }
        fs::remove_file(path)
    }
}

/// The main loop owns the filesystem entry for the lifetime of the daemon.
pub(crate) struct IpcListener {
    socket_path: PathBuf,
    id: SocketId,
    listener: UnixListener,
    worker: OnceCell<JoinHandle<()>>,
}

impl IpcListener {
    pub(crate) fn bind(path: &Path) -> Result<Self, IpcError> {
        prepare_directory(path)?;
        let listener = match UnixListener::bind(path) {
            Err(error) if error.kind() == ErrorKind::AddrInUse => {
                let id = SocketId::at(path)?;
                // A failed probe is conclusive only for a refused connection.
                // Permission errors or a busy owner must never trigger deletion.
                if !matches!(UnixStream::connect(path), Err(e) if e.kind() == ErrorKind::ConnectionRefused)
                {
                    return Err(error.into());
                }
                id.remove(path)?;
                UnixListener::bind(path)?
            }
            result => result?,
        };
        let bound = Self {
            socket_path: path.to_owned(),
            id: SocketId::at(path)?,
            listener,
            worker: OnceCell::new(),
        };
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Ok(bound)
    }

    pub(crate) fn spawn(&self, sink: Sender<IpcRequest>) -> Result<(), IpcError> {
        if self.worker.get().is_some() {
            return Err(
                io::Error::new(ErrorKind::AlreadyExists, "IPC listener already started").into(),
            );
        }
        let listener = self.listener.try_clone()?;
        let worker = thread::Builder::new()
            .name("kbd53-ipc".into())
            .spawn(move || {
                for incoming in listener.incoming() {
                    let mut client = match incoming {
                        Ok(client) => client,
                        Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    match read_line(&mut client, MAX_REQUEST, IO_TIMEOUT)
                        .and_then(|line| parse(&line))
                    {
                        Ok(kind) => {
                            if let Err(error) = sink.try_send(IpcRequest { kind, client }) {
                                error
                                    .into_inner()
                                    .respond(IpcResponse::Err("daemon busy".into()));
                            }
                        }
                        Err(error) => {
                            let _ = write_reply(client, IpcResponse::Err(error.to_string()));
                        }
                    }
                }
            })?;
        let _ = self.worker.set(worker);
        Ok(())
    }
}

impl Drop for IpcListener {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            // SAFETY: the live listener owns this fd. On Linux shutdown wakes
            // accept on its duplicate without connecting to a possibly new path.
            if unsafe { libc::shutdown(self.listener.as_raw_fd(), libc::SHUT_RDWR) } == 0 {
                let _ = worker.join();
            }
        }
        let _ = self.id.remove(&self.socket_path);
    }
}

// Bound the whole message, even when a peer drips one byte per read.
fn read_line(stream: &mut UnixStream, limit: usize, timeout: Duration) -> Result<String, IpcError> {
    let deadline = Instant::now() + timeout;
    let mut line = Vec::new();
    let mut chunk = [0; 512];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::from(ErrorKind::TimedOut).into());
        }
        stream.set_read_timeout(Some(remaining))?;
        let count = stream.read(&mut chunk)?;
        if count == 0 {
            return Err(io::Error::from(ErrorKind::UnexpectedEof).into());
        }
        let data = &chunk[..count];
        let end = data.iter().position(|&b| b == b'\n').unwrap_or(count);
        if line.len() + end > limit {
            return Err(IpcError::Malformed("line too long".into()));
        }
        line.extend_from_slice(&data[..end]);
        if end < count {
            return String::from_utf8(line)
                .map_err(|_| IpcError::Malformed("invalid UTF-8".into()));
        }
    }
}

fn parse(s: &str) -> Result<IpcKind, IpcError> {
    let normalized = s.to_ascii_uppercase();
    let mut words = normalized.split_ascii_whitespace();
    let (command, arg) = (words.next().unwrap_or_default(), words.next());
    if words.next().is_some() {
        return Err(IpcError::Malformed("too many arguments".into()));
    }
    match (command, arg) {
        ("STATUS", None) => Ok(IpcKind::Status),
        ("PAUSE", None) => Ok(IpcKind::Pause),
        ("RESUME", None) => Ok(IpcKind::Resume),
        ("RELOAD", None) => Ok(IpcKind::Reload),
        ("VERSION", None) => Ok(IpcKind::Version),
        ("LAYOUTS", None) => Ok(IpcKind::Layouts),
        ("SWITCH", Some(arg)) => arg
            .parse::<u32>()
            .map(|id| IpcKind::Switch(LayoutId(id)))
            .map_err(|_| IpcError::Malformed("SWITCH needs a numeric id".into())),
        ("QUIT", None) => Ok(IpcKind::Quit),
        ("CONVERT", None) => Ok(IpcKind::Convert),
        ("WORD", None) => Ok(IpcKind::Word),
        ("UNDO", None) => Ok(IpcKind::Undo),
        ("HOTKEY", Some("PAUSE")) => Ok(IpcKind::Hotkey(Hotkey::Pause)),
        ("HOTKEY", Some("F12")) => Ok(IpcKind::Hotkey(Hotkey::F12)),
        ("HOTKEY", Some("DOUBLESHIFT" | "DOUBLE-SHIFT")) => {
            Ok(IpcKind::Hotkey(Hotkey::DoubleShift))
        }
        ("HOTKEY", Some("OFF")) => Ok(IpcKind::Hotkey(Hotkey::Off)),
        ("AUTO", Some("ON")) => Ok(IpcKind::Auto(true)),
        ("AUTO", Some("OFF")) => Ok(IpcKind::Auto(false)),
        _ => Err(IpcError::Malformed(
            "unknown command or invalid arguments".into(),
        )),
    }
}

/// Send one request and require a complete, bounded response from the daemon.
pub fn send(socket: &Path, line: &str) -> Result<String, IpcError> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.len() > MAX_REQUEST || line.contains(['\n', '\r']) {
        return Err(IpcError::Malformed("expected one short command".into()));
    }
    SocketId::at(socket)?;
    let mut client = UnixStream::connect(socket)?;
    client.set_write_timeout(Some(IO_TIMEOUT))?;
    client.write_all(format!("{line}\n").as_bytes())?;
    let reply = read_line(&mut client, MAX_RESPONSE, RESPONSE_TIMEOUT)?;
    let reply = reply.trim();
    if !matches!(reply.split_ascii_whitespace().next(), Some("OK" | "ERR")) {
        return Err(IpcError::Malformed("invalid reply".into()));
    }
    Ok(reply.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_simple_commands() {
        assert_eq!(parse("status").unwrap(), IpcKind::Status);
        assert_eq!(parse("PAUSE").unwrap(), IpcKind::Pause);
        assert_eq!(parse("Resume").unwrap(), IpcKind::Resume);
        assert_eq!(parse("word").unwrap(), IpcKind::Word);
        assert_eq!(parse("Auto ON").unwrap(), IpcKind::Auto(true));
        assert_eq!(parse("auto off").unwrap(), IpcKind::Auto(false));
        assert_eq!(parse("switch 2").unwrap(), IpcKind::Switch(LayoutId(2)));
    }

    #[test]
    fn parse_unknown_returns_error() {
        for invalid in [
            "foobar",
            "",
            "switch",
            "switch -1",
            "switch 2 3",
            "quit now",
            "auto yes",
        ] {
            assert!(parse(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn bind_and_drop_preserve_unrelated_files_and_listeners() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        fs::write(&path, "important").unwrap();
        assert!(IpcListener::bind(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "important");
        fs::remove_file(&path).unwrap();
        let active = UnixListener::bind(&path).unwrap();
        assert!(IpcListener::bind(&path).is_err());
        drop(active);
        let guard = IpcListener::bind(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let replacement = UnixListener::bind(&path).unwrap();
        drop(guard);
        assert!(UnixStream::connect(&path).is_ok());
        drop(replacement);
    }

    #[test]
    fn quit_reply_survives_immediate_listener_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let listener = IpcListener::bind(&path).unwrap();
        let (tx, rx) = crossbeam_channel::bounded(1);
        listener.spawn(tx).unwrap();
        let socket = path.clone();
        let client = thread::spawn(move || send(&socket, "quit"));
        let request = rx.recv_timeout(RESPONSE_TIMEOUT).unwrap();
        assert_eq!(request.kind, IpcKind::Quit);
        request.respond(IpcResponse::Ok("bye".into()));
        drop(listener);
        assert_eq!(client.join().unwrap().unwrap(), "OK bye");
        assert!(!path.exists());
    }
}
