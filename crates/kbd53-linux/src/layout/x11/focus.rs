//! Follow the X input focus directly, even without an EWMH window manager.

use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use kbd53_platform::PlatformError;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConnectionExt as _, EventMask, FocusOutEvent, NotifyDetail,
    NotifyMode, Window, FOCUS_OUT_EVENT,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use super::{local_connection, local_display, reply, unavailable, Watch};

pub(super) fn watch(epoch: Arc<AtomicU32>, notify: Box<dyn Fn() + Send + Sync>) -> Option<Watch> {
    // Keep passive-grab events and PRIMARY transfers on the main connection.
    let (conn, root) = local_connection(&local_display().ok()?).ok()?;
    listen(conn, root, epoch, notify)
}

fn listen(
    conn: RustConnection,
    root: Window,
    epoch: Arc<AtomicU32>,
    notify: impl Fn() + Send + 'static,
) -> Option<Watch> {
    let mut watched = subscribe(&conn, root, x11rb::NONE).ok()?;
    Watch::start(conn.stream().as_raw_fd(), move || loop {
        let event = match conn.poll_for_event() {
            Ok(Some(event)) => event,
            Ok(None) => return true,
            Err(_) => return false,
        };
        let Event::FocusOut(out) = event else {
            continue;
        };
        if !left_window(&out, watched) {
            continue;
        }
        // Invalidate immediately, even after a rapid round trip. Wake
        // once the new window is watched so a second move cannot be lost.
        epoch.fetch_add(1, Ordering::Release);
        let Ok(next) = subscribe(&conn, root, watched) else {
            return false;
        };
        watched = next;
        notify();
    })
}

fn left_window(out: &FocusOutEvent, watched: Window) -> bool {
    // Ignore SendEvent, pointer crossings and passive keyboard grabs.
    // Real focus changes are possible while a grab (e.g. Alt+Tab) is held.
    out.event == watched
        && out.response_type == FOCUS_OUT_EVENT
        && matches!(out.mode, NotifyMode::NORMAL | NotifyMode::WHILE_GRABBED)
        && !matches!(
            out.detail,
            NotifyDetail::POINTER | NotifyDetail::VIRTUAL | NotifyDetail::NONLINEAR_VIRTUAL
        )
}

fn subscribe(
    conn: &RustConnection,
    root: Window,
    mut watched: Window,
) -> Result<Window, PlatformError> {
    let target = || {
        let window = reply(conn.get_input_focus())?.focus;
        // Moving from None or PointerRoot to a client sends FocusOut on
        // the root. Sibling-to-sibling transitions only reach the client.
        Ok::<_, PlatformError>(if window <= 1 { root } else { window })
    };
    let mut current = target()?;
    while current != watched {
        if watched != x11rb::NONE {
            conn.change_window_attributes(
                watched,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
            )
            .map_err(unavailable)?
            .ignore_error(); // The previous window may already be gone.
        }
        watched = current;
        let pending = conn
            .change_window_attributes(
                watched,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::FOCUS_CHANGE),
            )
            .map_err(unavailable)?;
        // Recheck after installing the mask. If the window disappeared
        // while subscribing, follow the new focus instead of losing it.
        current = target()?;
        if current == watched {
            pending.check().map_err(unavailable)?;
        } else {
            pending.ignore_error();
        }
    }
    Ok(watched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc;
    use std::time::Duration;
    use x11rb::protocol::xproto;
    use x11rb::rust_connection::DefaultStream;
    use x11rb::x11_utils::Serialize;

    #[test]
    fn follows_focus_without_a_wm_and_ignores_grabs() {
        const ROOT: Window = 42;
        const A: Window = 43;
        const B: Window = 44;
        const TIMEOUT: Duration = Duration::from_secs(2);
        let (client, server) = UnixStream::pair().unwrap();
        let mut server = std::fs::File::from(std::os::fd::OwnedFd::from(server));
        let (stream, _) = DefaultStream::from_unix_stream(client).unwrap();
        let conn = RustConnection::for_connected_stream(
            stream,
            xproto::Setup {
                resource_id_base: 0x200000,
                resource_id_mask: 0x1fffff,
                maximum_request_length: u16::MAX,
                ..Default::default()
            },
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        let epoch = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&epoch);
        let startup = std::thread::spawn(move || {
            listen(conn, ROOT, counter, move || tx.send(()).unwrap()).unwrap()
        });
        let mut events = server.try_clone().unwrap();
        let last_reply = std::cell::Cell::new(0);
        let mut out = |event, mode, detail| {
            let mut packet = vec![];
            FocusOutEvent {
                response_type: FOCUS_OUT_EVENT,
                sequence: last_reply.get(),
                event,
                mode,
                detail,
            }
            .serialize_into(&mut packet);
            packet.resize(32, 0);
            events.write_all(&packet).unwrap();
        };
        let mut sequence = 0;
        let mut focus = |focus, masks: &[(Window, EventMask)]| {
            for &(window, mask) in masks {
                let mut request = [0; 16];
                server.read_exact(&mut request).unwrap();
                sequence += 1;
                assert_eq!(request[0], xproto::CHANGE_WINDOW_ATTRIBUTES_REQUEST);
                assert_eq!(request[4..8], window.to_ne_bytes());
                assert_eq!(request[12..], u32::from(mask).to_ne_bytes());
            }
            let mut request = [0; 4];
            server.read_exact(&mut request).unwrap();
            sequence += 1;
            assert_eq!(request[0], xproto::GET_INPUT_FOCUS_REQUEST);
            let mut packet = vec![];
            xproto::GetInputFocusReply {
                sequence,
                focus,
                ..Default::default()
            }
            .serialize_into(&mut packet);
            packet.resize(32, 0);
            server.write_all(&packet).unwrap();
            last_reply.set(sequence);
        };
        let follow = EventMask::FOCUS_CHANGE;
        let leave = EventMask::NO_EVENT;
        focus(1, &[]);
        focus(1, &[(ROOT, follow)]);
        let watch = startup.join().unwrap();
        out(ROOT, NotifyMode::NORMAL, NotifyDetail::POINTER_ROOT);
        focus(A, &[]);
        focus(A, &[(ROOT, leave), (A, follow)]);
        rx.recv_timeout(TIMEOUT).unwrap();
        out(A, NotifyMode::GRAB, NotifyDetail::NONLINEAR);
        out(A, NotifyMode::UNGRAB, NotifyDetail::NONLINEAR);
        out(A, NotifyMode::NORMAL, NotifyDetail::POINTER);
        // A -> B -> A before the observer can query the new focus.
        out(A, NotifyMode::NORMAL, NotifyDetail::NONLINEAR);
        focus(A, &[]);
        rx.recv_timeout(TIMEOUT).unwrap();
        out(A, NotifyMode::WHILE_GRABBED, NotifyDetail::NONLINEAR);
        focus(B, &[]);
        // B disappears during subscription. Follow the newest window
        // before reporting the change, then accept events on that one.
        focus(A, &[(A, leave), (B, follow)]);
        focus(A, &[(B, leave), (A, follow)]);
        rx.recv_timeout(TIMEOUT).unwrap();
        out(A, NotifyMode::NORMAL, NotifyDetail::NONLINEAR);
        focus(B, &[]);
        focus(B, &[(A, leave), (B, follow)]);
        rx.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(epoch.load(Ordering::Acquire), 4);
        // No shutdown event is sent. Dropping must interrupt the wait.
        drop(watch);
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
