#![allow(unsafe_code)]

//! Minimal SIGINT/SIGTERM/SIGHUP handler via a Unix socket pair.
//!
//! Idea: the signal handler writes one byte to a socket. A reader thread
//! picks up the corresponding sentinel and forwards it to the
//! orchestrator.
//!
//! That is enough for:
//! - SIGINT/SIGTERM → graceful shutdown,
//! - SIGHUP → reload the config.

use std::io::Read;
use std::os::fd::IntoRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicI32, Ordering};

use crossbeam_channel::Sender;
use tracing::error;

#[derive(Debug, Clone, Copy)]
pub enum Signal {
    Term,
    Hup,
}

static WRITE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handler(sig: libc::c_int) {
    let fd = WRITE_FD.load(Ordering::Relaxed);
    if fd < 0 {
        return;
    }
    let byte = match sig {
        libc::SIGINT | libc::SIGTERM => b'T',
        libc::SIGHUP => b'H',
        _ => return,
    };
    // SAFETY: write to our socket; one byte; errors ignored (the
    // pipe may be closed during shutdown).
    unsafe {
        let _ = libc::write(fd, &byte as *const u8 as *const libc::c_void, 1);
    }
}

/// Install handlers and start the reader thread.
pub fn install(sink: Sender<Signal>) -> std::io::Result<()> {
    // UnixStream::pair creates close-on-exec descriptors on both platforms.
    // The writer must stay valid for the lifetime of the signal handlers.
    let (mut reader, writer) = UnixStream::pair()?;
    writer.set_nonblocking(true)?;
    WRITE_FD.store(writer.into_raw_fd(), Ordering::Relaxed);

    // SAFETY: sigaction with our static handler function and no union
    // fields.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handler as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        for &sig in &[libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            if libc::sigaction(sig, &sa, std::ptr::null_mut()) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
    }

    std::thread::Builder::new()
        .name("kbd53-signals".into())
        .spawn(move || {
            let mut byte = [0u8; 1];
            loop {
                match reader.read(&mut byte) {
                    Ok(0) => return,
                    Ok(_) => {
                        let s = match byte[0] {
                            b'H' => Signal::Hup,
                            _ => Signal::Term,
                        };
                        if sink.send(s).is_err() {
                            return;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        error!(error = %e, "signal socket read failed");
                        return;
                    }
                }
            }
        })?;

    Ok(())
}
