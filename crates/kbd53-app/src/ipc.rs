//! One newline-terminated command and one `OK` or `ERR` reply per Unix connection.

use std::cell::OnceCell;
use std::fs;
use std::io::{self, ErrorKind, Write};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use kbd53_config::Hotkey;
use kbd53_core::layout::LayoutId;
use kbd53_i18n::{io_error, text, Language};
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::io::Errno;
use rustix::net::{recv, RecvFlags};
use thiserror::Error;

const MAX_REQUEST: usize = 256;
const MAX_RESPONSE: usize = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_millis(500);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("{}", text::ipc_io(io_error(.0)))]
    Io(#[from] io::Error),
    #[error("{}", text::ipc_malformed(.0))]
    Malformed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IpcKind {
    Status,
    ActiveApp,
    Editing(bool),
    SampleEmpty,
    Pause,
    Resume,
    Reload,
    Version,
    Layouts,
    Switch(LayoutId),
    Quit,
    Convert,
    Word,
    Case,
    Undo,
    Offer(OfferAction, u64),
    Set(Setting),
}

/// Persistent controls share one save-before-apply path. Pause and resume
/// remain session commands and never change the startup preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setting {
    Auto(bool),
    ShortWords(bool),
    Cycle(bool),
    Hotkey(Hotkey),
    CaseKey(Hotkey),
    Language(Language),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OfferAction {
    Review,
    Accept,
    Dismiss,
}

// A response to an explicit review can contain the proposed spelling.
pub(crate) enum IpcResponse {
    Ok(String),
    Err(String),
}

impl From<Result<String, String>> for IpcResponse {
    fn from(result: Result<String, String>) -> Self {
        match result {
            Ok(message) => Self::Ok(message),
            Err(error) => Self::Err(error),
        }
    }
}

#[derive(Debug)]
pub(crate) struct IpcRequest {
    pub(crate) kind: IpcKind,
    pub(crate) received: Instant,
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
        return writeln!(client, "ERR {}", text::ipc_too_large());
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

/// Return the kernel's identity for a local client. The daemon also checks
/// the login session because concurrent desktops can share the same UID.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn local_client_pid(socket: &UnixStream) -> Option<u32> {
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: socket owns the fd, peer is writable for exactly len bytes,
    // and both buffers remain live for the duration of getsockopt.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut len,
        )
    };
    verified_pid(result, len, peer)
}

#[cfg(target_os = "linux")]
fn verified_pid(result: libc::c_int, len: libc::socklen_t, peer: libc::ucred) -> Option<u32> {
    let expected = size_of::<libc::ucred>() as libc::socklen_t;
    (result == 0 && len == expected && peer.uid == uid() && peer.pid > 0).then_some(peer.pid as u32)
}

pub(crate) fn fallback_dir() -> PathBuf {
    PathBuf::from(format!("/tmp/kbd53-{}", uid()))
}

#[must_use]
fn default_socket_path() -> PathBuf {
    // Finder and a terminal do not share shell-specific XDG variables.
    #[cfg(target_os = "linux")]
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(fallback_dir);
    #[cfg(target_os = "macos")]
    let dir = fallback_dir();
    dir.join("kbd53.sock")
}

pub(crate) fn prepare_directory(path: &Path) -> io::Result<()> {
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
            text::ipc_runtime(),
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
                text::ipc_owner(),
            ));
        }
        Ok(Self(meta.dev(), meta.ino()))
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        if Self::at(path)? != *self {
            return Err(io::Error::new(ErrorKind::AddrInUse, text::ipc_replaced()));
        }
        fs::remove_file(path)
    }
}

/// The main loop owns the filesystem entry for the lifetime of the daemon.
pub(crate) struct IpcListener {
    socket_path: PathBuf,
    id: SocketId,
    listener: UnixListener,
    worker: OnceCell<(UnixStream, JoinHandle<()>)>,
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

    pub(crate) fn spawn(
        &self,
        sink: Sender<IpcRequest>,
        accepts: impl Fn(&UnixStream) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        if self.worker.get().is_some() {
            return Err(io::Error::new(ErrorKind::AlreadyExists, text::ipc_started()).into());
        }
        let listener = self.listener.try_clone()?;
        listener.set_nonblocking(true)?;
        let (stop, closed) = UnixStream::pair()?;
        let worker = thread::Builder::new()
            .name("kbd53-ipc".into())
            .spawn(move || {
                while ready(&listener, &closed) {
                    let client = match listener.accept() {
                        Ok((client, _)) => client,
                        Err(error)
                            if matches!(
                                error.kind(),
                                ErrorKind::Interrupted | ErrorKind::WouldBlock
                            ) =>
                        {
                            continue
                        }
                        Err(_) => break,
                    };
                    let received = Instant::now();
                    // BSD accept can inherit O_NONBLOCK from the listener.
                    if client.set_nonblocking(false).is_err() {
                        continue;
                    }
                    match read_line(&client, MAX_REQUEST, IO_TIMEOUT).and_then(|line| parse(&line))
                    {
                        // Check after reading the full line. A client may have
                        // started writing before a login or seat change.
                        Ok(_) if !accepts(&client) => {
                            let _ =
                                write_reply(client, IpcResponse::Err(text::ipc_session().into()));
                        }
                        Ok(kind) => {
                            if let Err(error) = sink.try_send(IpcRequest {
                                kind,
                                received,
                                client,
                            }) {
                                error
                                    .into_inner()
                                    .respond(IpcResponse::Err(text::ipc_busy().into()));
                            }
                        }
                        Err(error) => {
                            let _ = write_reply(client, IpcResponse::Err(error.to_string()));
                        }
                    }
                }
            })?;
        let _ = self.worker.set((stop, worker));
        Ok(())
    }
}

// A listening socket cannot be shut down portably. Waking poll with a
// private descriptor also works after the path was replaced or unlinked.
fn ready(listener: &UnixListener, closed: &UnixStream) -> bool {
    let mut fds = [
        PollFd::new(listener, PollFlags::IN),
        PollFd::new(closed, PollFlags::IN),
    ];
    loop {
        match poll(&mut fds, None) {
            Ok(_) => {
                return fds[1].revents().is_empty() && fds[0].revents().contains(PollFlags::IN)
            }
            Err(Errno::INTR) => continue,
            Err(_) => return false,
        }
    }
}

impl Drop for IpcListener {
    fn drop(&mut self) {
        if let Some((stop, worker)) = self.worker.take() {
            drop(stop);
            let _ = worker.join();
        }
        let _ = self.id.remove(&self.socket_path);
    }
}

// A peer may close immediately after writing a complete reply. Darwin can
// reject setsockopt on that socket even though the reply is still readable.
// Wait for data without changing socket options or the mode used for writes.
fn read_chunk(stream: &UnixStream, chunk: &mut [u8], deadline: Instant) -> io::Result<usize> {
    let mut fds = [PollFd::new(stream, PollFlags::IN)];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        let wait = Timespec::try_from(remaining).map_err(|_| ErrorKind::InvalidInput)?;
        match poll(&mut fds, Some(&wait)) {
            Ok(0) => return Err(ErrorKind::TimedOut.into()),
            Err(Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        // A hangup can arrive with the last bytes. Only recv can tell
        // a complete message from an empty or truncated one.
        match recv(stream, &mut *chunk, RecvFlags::DONTWAIT) {
            Ok((count, _)) => return Ok(count),
            Err(Errno::AGAIN | Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
        }
    }
}

// Bound the whole message, even when a peer drips one byte per read.
fn read_line(stream: &UnixStream, limit: usize, timeout: Duration) -> Result<String, IpcError> {
    let deadline = Instant::now() + timeout;
    let mut line = Vec::new();
    let mut chunk = [0; 512];
    loop {
        let count = read_chunk(stream, &mut chunk, deadline)?;
        if count == 0 {
            return Err(io::Error::from(ErrorKind::UnexpectedEof).into());
        }
        let data = &chunk[..count];
        let end = data.iter().position(|&b| b == b'\n').unwrap_or(count);
        if line.len() + end > limit {
            return Err(IpcError::Malformed(text::ipc_line().into()));
        }
        line.extend_from_slice(&data[..end]);
        if end < count {
            return String::from_utf8(line)
                .map_err(|_| IpcError::Malformed(text::ipc_utf8().into()));
        }
    }
}

fn parse(s: &str) -> Result<IpcKind, IpcError> {
    let normalized = s.to_ascii_uppercase();
    let mut words = normalized.split_ascii_whitespace();
    let (command, arg) = (words.next().unwrap_or_default(), words.next());
    if words.next().is_some() {
        return Err(IpcError::Malformed(text::ipc_arguments().into()));
    }
    match (command, arg) {
        ("STATUS", None) => Ok(IpcKind::Status),
        ("ACTIVEAPP", None) => Ok(IpcKind::ActiveApp),
        ("EDITING", Some("ON")) => Ok(IpcKind::Editing(true)),
        ("EDITING", Some("OFF")) => Ok(IpcKind::Editing(false)),
        ("SAMPLE", Some("EMPTY")) => Ok(IpcKind::SampleEmpty),
        ("PAUSE", None) => Ok(IpcKind::Pause),
        ("RESUME", None) => Ok(IpcKind::Resume),
        ("RELOAD", None) => Ok(IpcKind::Reload),
        ("VERSION", None) => Ok(IpcKind::Version),
        ("LAYOUTS", None) => Ok(IpcKind::Layouts),
        ("SWITCH", Some(arg)) => arg
            .parse::<u32>()
            .map(|id| IpcKind::Switch(LayoutId(id)))
            .map_err(|_| IpcError::Malformed(text::ipc_switch().into())),
        ("QUIT", None) => Ok(IpcKind::Quit),
        ("CONVERT", None) => Ok(IpcKind::Convert),
        ("WORD", None) => Ok(IpcKind::Word),
        ("CASE", None) => Ok(IpcKind::Case),
        ("UNDO", None) => Ok(IpcKind::Undo),
        ("REVIEW" | "ACCEPT" | "DISMISS", Some(value)) => {
            let id = value
                .parse::<u64>()
                .ok()
                .filter(|id| *id != 0)
                .ok_or_else(|| IpcError::Malformed(text::ipc_offer().into()))?;
            let action = match command {
                "REVIEW" => OfferAction::Review,
                "ACCEPT" => OfferAction::Accept,
                _ => OfferAction::Dismiss,
            };
            Ok(IpcKind::Offer(action, id))
        }
        ("HOTKEY" | "CASEKEY", Some(arg)) => {
            let key = match arg {
                "PAUSE" => Hotkey::Pause,
                #[cfg(target_os = "macos")]
                "F15" => Hotkey::Pause,
                "F12" => Hotkey::F12,
                "DOUBLESHIFT" | "DOUBLE-SHIFT" if command == "HOTKEY" => Hotkey::DoubleShift,
                #[cfg(target_os = "macos")]
                "DOUBLERIGHTOPTION" | "DOUBLE-RIGHT-OPTION" if command == "CASEKEY" => {
                    Hotkey::DoubleRightOption
                }
                "OFF" => Hotkey::Off,
                _ => return Err(IpcError::Malformed(text::ipc_shortcut().into())),
            };
            Ok(IpcKind::Set(if command == "CASEKEY" {
                Setting::CaseKey(key)
            } else {
                Setting::Hotkey(key)
            }))
        }
        ("AUTO", Some("ON")) => Ok(IpcKind::Set(Setting::Auto(true))),
        ("AUTO", Some("OFF")) => Ok(IpcKind::Set(Setting::Auto(false))),
        ("SHORT-WORDS", Some("ON")) => Ok(IpcKind::Set(Setting::ShortWords(true))),
        ("SHORT-WORDS", Some("OFF")) => Ok(IpcKind::Set(Setting::ShortWords(false))),
        ("CYCLE", Some("ON")) => Ok(IpcKind::Set(Setting::Cycle(true))),
        ("CYCLE", Some("OFF")) => Ok(IpcKind::Set(Setting::Cycle(false))),
        ("LANGUAGE", Some(code)) => Language::from_code(code)
            .map(Setting::Language)
            .map(IpcKind::Set)
            .ok_or_else(|| IpcError::Malformed(text::ipc_language(kbd53_i18n::CODES.join(", ")))),
        _ => Err(IpcError::Malformed(text::ipc_unknown().into())),
    }
}

/// Send one request and require a complete, bounded response from the daemon.
pub fn send(socket: &Path, line: &str) -> Result<String, IpcError> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.len() > MAX_REQUEST || line.contains(['\n', '\r']) {
        return Err(IpcError::Malformed(text::ipc_command().into()));
    }
    SocketId::at(socket)?;
    let mut client = UnixStream::connect(socket)?;
    client.set_write_timeout(Some(IO_TIMEOUT))?;
    client.write_all(format!("{line}\n").as_bytes())?;
    let reply = read_line(&client, MAX_RESPONSE, RESPONSE_TIMEOUT)?;
    let reply = reply.trim();
    if !matches!(reply.split_ascii_whitespace().next(), Some("OK" | "ERR")) {
        return Err(IpcError::Malformed(text::ipc_reply().into()));
    }
    // 9.4.0 reports both language fields, but only accepts auto, en and
    // ru. Recognize its fixed wire reply without masking real save errors.
    if reply == "ERR malformed IPC message: LANGUAGE requires auto, en or ru"
        && matches!(parse(line), Ok(IpcKind::Set(Setting::Language(_))))
    {
        return Ok(format!("ERR {}", text::language_upgrade()));
    }
    Ok(reply.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffered_reply_survives_peer_close_across_chunks() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let reply = format!("OK {}", "abc".repeat(512));
        writeln!(server, "{reply}").unwrap();
        drop(server);
        assert_eq!(read_line(&client, MAX_RESPONSE, IO_TIMEOUT).unwrap(), reply);
    }

    #[test]
    fn line_limit_counts_bytes_across_reads_but_excludes_the_newline() {
        let line = "x".repeat(512);
        for suffix in ["", "y", "yz", "é"] {
            let (client, mut server) = UnixStream::pair().unwrap();
            writeln!(server, "{line}{suffix}").unwrap();
            drop(server);
            let result = read_line(&client, line.len() + 1, IO_TIMEOUT);
            if suffix.len() <= 1 {
                assert_eq!(result.unwrap(), format!("{line}{suffix}"));
            } else {
                assert!(matches!(result, Err(IpcError::Malformed(_))));
            }
        }
    }

    #[test]
    fn shutdown_wins_when_a_client_is_already_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("waiting.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (stop, closed) = UnixStream::pair().unwrap();
        let _client = UnixStream::connect(&path).unwrap();
        assert!(ready(&listener, &closed));
        drop(stop);
        assert!(!ready(&listener, &closed));
    }

    #[test]
    fn incomplete_messages_distinguish_timeout_from_peer_close() {
        let (client, mut server) = UnixStream::pair().unwrap();
        server.write_all(b"OK partial").unwrap();
        assert!(matches!(
            read_line(&client, MAX_RESPONSE, Duration::from_millis(20)),
            Err(IpcError::Io(e)) if e.kind() == ErrorKind::TimedOut
        ));
        assert_eq!(client.read_timeout().unwrap(), None);
        server.write_all(b"OK partial").unwrap();
        drop(server);
        assert!(matches!(
            read_line(&client, MAX_RESPONSE, IO_TIMEOUT),
            Err(IpcError::Io(e)) if e.kind() == ErrorKind::UnexpectedEof
        ));
    }

    #[test]
    fn older_service_explains_how_to_enable_a_new_language() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("old.sock");
        let server = UnixListener::bind(&socket).unwrap();
        let worker = thread::spawn(move || {
            for reply in [
                "ERR malformed IPC message: LANGUAGE requires auto, en or ru",
                "ERR failed to save configuration",
            ] {
                let (mut client, _) = server.accept().unwrap();
                assert_eq!(
                    read_line(&client, MAX_REQUEST, IO_TIMEOUT).unwrap(),
                    "LANGUAGE de"
                );
                writeln!(client, "{reply}").unwrap();
            }
        });
        assert_eq!(
            send(&socket, "LANGUAGE de").unwrap(),
            format!("ERR {}", text::language_upgrade())
        );
        assert_eq!(
            send(&socket, "LANGUAGE de").unwrap(),
            "ERR failed to save configuration"
        );
        worker.join().unwrap();
    }

    #[test]
    fn parse_simple_commands() {
        assert_eq!(parse("status").unwrap(), IpcKind::Status);
        assert_eq!(parse("editing on").unwrap(), IpcKind::Editing(true));
        assert_eq!(parse("editing off").unwrap(), IpcKind::Editing(false));
        assert_eq!(parse("sample empty").unwrap(), IpcKind::SampleEmpty);
        assert!(parse("sample text").is_err());
        assert!(parse("editing").is_err());
        assert_eq!(parse("PAUSE").unwrap(), IpcKind::Pause);
        assert_eq!(parse("Resume").unwrap(), IpcKind::Resume);
        assert_eq!(parse("word").unwrap(), IpcKind::Word);
        assert_eq!(parse("case").unwrap(), IpcKind::Case);
        assert_eq!(
            parse("casekey F12").unwrap(),
            IpcKind::Set(Setting::CaseKey(Hotkey::F12))
        );
        assert!(parse("casekey DoubleShift").is_err());
        for key in ["DoubleRightOption", "double-right-option"] {
            assert!(parse(&format!("hotkey {key}")).is_err());
            let result = parse(&format!("casekey {key}"));
            #[cfg(target_os = "macos")]
            assert_eq!(
                result.unwrap(),
                IpcKind::Set(Setting::CaseKey(Hotkey::DoubleRightOption))
            );
            #[cfg(not(target_os = "macos"))]
            assert!(result.is_err());
        }
        assert_eq!(
            parse("review 5").unwrap(),
            IpcKind::Offer(OfferAction::Review, 5)
        );
        assert_eq!(
            parse("accept 7").unwrap(),
            IpcKind::Offer(OfferAction::Accept, 7)
        );
        assert_eq!(
            parse("DISMISS 48").unwrap(),
            IpcKind::Offer(OfferAction::Dismiss, 48)
        );
        for invalid in ["review", "review 0", "accept a", "dismiss 42 text"] {
            assert!(parse(invalid).is_err());
        }
        assert_eq!(parse("Auto ON").unwrap(), IpcKind::Set(Setting::Auto(true)));
        assert_eq!(
            parse("auto off").unwrap(),
            IpcKind::Set(Setting::Auto(false))
        );
        assert_eq!(
            parse("short-words on").unwrap(),
            IpcKind::Set(Setting::ShortWords(true))
        );
        assert_eq!(
            parse("SHORT-WORDS OFF").unwrap(),
            IpcKind::Set(Setting::ShortWords(false))
        );
        assert_eq!(
            parse("cycle on").unwrap(),
            IpcKind::Set(Setting::Cycle(true))
        );
        assert_eq!(
            parse("CYCLE OFF").unwrap(),
            IpcKind::Set(Setting::Cycle(false))
        );
        assert_eq!(
            parse("language en").unwrap(),
            IpcKind::Set(Setting::Language(Language::English))
        );
        assert_eq!(
            parse("LANGUAGE RU").unwrap(),
            IpcKind::Set(Setting::Language(Language::Russian))
        );
        assert_eq!(
            parse("LANGUAGE auto").unwrap(),
            IpcKind::Set(Setting::Language(Language::System))
        );
        assert!(matches!(
            parse("LANGUAGE DE").unwrap(),
            IpcKind::Set(Setting::Language(Language::German))
        ));
        assert!(parse("LANGUAGE xx").is_err());
        assert_eq!(parse("switch 2").unwrap(), IpcKind::Switch(LayoutId(2)));
        assert_eq!(
            parse("hotkey pause").unwrap(),
            IpcKind::Set(Setting::Hotkey(Hotkey::Pause))
        );
        #[cfg(target_os = "macos")]
        assert_eq!(
            parse("hotkey F15").unwrap(),
            IpcKind::Set(Setting::Hotkey(Hotkey::Pause))
        );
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
            "short-words",
            "short-words yes",
            "short-words on off",
            "cycle",
            "cycle yes",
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
        let (tx, rx) = crossbeam_channel::bounded(1);
        guard.spawn(tx, |_| true).unwrap();
        fs::remove_file(&path).unwrap();
        let replacement = UnixListener::bind(&path).unwrap();
        drop(guard);
        assert!(rx.try_recv().unwrap_err().is_disconnected());
        assert!(UnixStream::connect(&path).is_ok());
        drop(replacement);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn incomplete_or_anonymous_credentials_never_identify_a_client() {
        let len = size_of::<libc::ucred>() as libc::socklen_t;
        let peer = libc::ucred {
            pid: 73,
            uid: uid(),
            gid: 17,
        };
        assert_eq!(verified_pid(0, len, peer), Some(73));
        assert_eq!(verified_pid(-1, len, peer), None);
        assert_eq!(verified_pid(0, len - 1, peer), None);
        assert_eq!(verified_pid(0, len + 1, peer), None);
        assert_eq!(
            verified_pid(
                0,
                len,
                libc::ucred {
                    uid: uid() ^ 1,
                    ..peer
                }
            ),
            None
        );
        for pid in [-1, 0] {
            assert_eq!(verified_pid(0, len, libc::ucred { pid, ..peer }), None);
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_rejected_login_cannot_read_status_or_queue_a_command() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let listener = IpcListener::bind(&path).unwrap();
        let (tx, rx) = crossbeam_channel::bounded(1);
        let allowed = Arc::new(AtomicBool::new(false));
        let check = Arc::clone(&allowed);
        listener
            .spawn(tx, move |socket| {
                assert_eq!(local_client_pid(socket), Some(std::process::id()));
                check.load(Ordering::Acquire)
            })
            .unwrap();
        for line in ["status", "review 1", "word", "quit"] {
            assert_eq!(
                send(&path, line).unwrap(),
                format!("ERR {}", text::ipc_session())
            );
            assert!(rx.try_recv().unwrap_err().is_empty());
        }
        allowed.store(true, Ordering::Release);
        let client = thread::spawn(move || send(&path, "status"));
        let request = rx.recv_timeout(RESPONSE_TIMEOUT).unwrap();
        assert_eq!(request.kind, IpcKind::Status);
        request.respond(IpcResponse::Ok("ready".into()));
        assert_eq!(client.join().unwrap().unwrap(), "OK ready");
    }

    #[test]
    fn quit_reply_survives_immediate_listener_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let listener = IpcListener::bind(&path).unwrap();
        let (tx, rx) = crossbeam_channel::bounded(1);
        listener.spawn(tx, |_| true).unwrap();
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
