//! A dedicated desktop connection lets a listener sleep until an event
//! arrives, without competing with focus queries or polling on a timer.

use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::thread::{self, JoinHandle};

pub(super) struct Watch {
    listener: Option<(UnixStream, JoinHandle<()>)>,
}

impl Watch {
    /// The drain callback owns the connection, consumes any queued
    /// messages and returns false on disconnect.
    pub(super) fn start(
        fd: RawFd,
        mut drain: impl FnMut() -> bool + Send + 'static,
    ) -> Option<Self> {
        let (stop, wake) = UnixStream::pair().ok()?;
        let worker = thread::Builder::new()
            .name("kbd53-focus".into())
            .spawn(move || {
                let mut sockets = [fd, wake.as_raw_fd()].map(|fd| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
                while drain() {
                    // SAFETY: both descriptors remain owned by this thread
                    // and poll writes only to the initialized two-element array.
                    let result = unsafe { libc::poll(sockets.as_mut_ptr(), 2, -1) };
                    if result < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
                    {
                        continue;
                    }
                    if result < 0
                        || sockets[1].revents != 0
                        || sockets[0].revents & libc::POLLIN == 0
                    {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            listener: Some((stop, worker)),
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some((stop, worker)) = self.listener.take() {
            drop(stop);
            let _ = worker.join();
        }
    }
}
