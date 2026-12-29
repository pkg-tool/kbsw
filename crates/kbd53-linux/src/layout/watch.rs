//! A dedicated desktop connection lets a listener sleep until an event
//! arrives, without competing with focus queries or polling on a timer.

use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::thread::{self, JoinHandle};

pub(crate) struct Watch {
    listener: Option<(UnixStream, JoinHandle<()>)>,
}

impl Watch {
    /// The drain callback owns the connection, consumes any queued
    /// messages and returns false on disconnect.
    pub(super) fn start(fd: RawFd, drain: impl FnMut() -> bool + Send + 'static) -> Option<Self> {
        Self::start_with_disconnect(fd, drain, || {})
    }

    /// Also report a broken connection, including a hangup without data.
    /// Dropping the watch intentionally does not trigger the callback.
    pub(crate) fn start_with_disconnect(
        fd: RawFd,
        mut drain: impl FnMut() -> bool + Send + 'static,
        disconnected: impl FnOnce() + Send + 'static,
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
                    if sockets[1].revents != 0 {
                        return;
                    }
                    if result < 0 || sockets[0].revents & libc::POLLIN == 0 {
                        break;
                    }
                }
                disconnected();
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_lost_connection_notifies_once_and_normal_shutdown_stays_quiet() {
        for lost in [false, true] {
            let (mut client, peer) = UnixStream::pair().unwrap();
            client.set_nonblocking(true).unwrap();
            let (tx, rx) = mpsc::channel();
            let watch = Watch::start_with_disconnect(
                client.as_raw_fd(),
                move || match client.read(&mut [0]) {
                    Ok(n) => n != 0,
                    Err(e) => e.kind() == io::ErrorKind::WouldBlock,
                },
                move || tx.send(()).unwrap(),
            )
            .unwrap();
            if lost {
                drop(peer);
                rx.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            drop(watch);
            assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        }
    }
}
