#![allow(unsafe_code)]

//! Minimal SIGINT/SIGTERM/SIGHUP handler via a self-pipe.
//!
//! Idea: the signal handler writes one byte to a pipe; a reader thread
//! picks up the corresponding sentinel and forwards it to the
//! orchestrator.
//!
//! That is enough for:
//! - SIGINT/SIGTERM → graceful shutdown,
//! - SIGHUP → reload the config.

use std::io::Read;
use std::os::fd::{FromRawFd, RawFd};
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
    // SAFETY: write to our self-pipe; one byte; errors ignored (the
    // pipe may be closed during shutdown).
    unsafe {
        let _ = libc::write(fd, &byte as *const u8 as *const libc::c_void, 1);
    }
}

/// Install handlers and start the reader thread.
pub fn install(sink: Sender<Signal>) -> std::io::Result<()> {
    let mut fds = [0i32; 2];
    // SAFETY: pipe2 takes a 2-element array of i32 — fds is on the stack.
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let read_fd: RawFd = fds[0];
    let write_fd: RawFd = fds[1];

    // Never block a signal handler if the event loop is already busy.
    // SAFETY: both descriptors have just been created by pipe2.
    if unsafe { libc::fcntl(write_fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        let error = std::io::Error::last_os_error();
        unsafe {
            libc::close(read_fd);
            libc::close(write_fd);
        }
        return Err(error);
    }
    WRITE_FD.store(write_fd, Ordering::Relaxed);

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
            // SAFETY: read_fd was returned by pipe2; once File takes
            // ownership it is closed exactly once on Drop.
            let mut file = unsafe { std::fs::File::from_raw_fd(read_fd) };
            let mut byte = [0u8; 1];
            loop {
                match file.read(&mut byte) {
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
                        error!(error = %e, "signal pipe read failed");
                        return;
                    }
                }
            }
        })?;

    Ok(())
}
