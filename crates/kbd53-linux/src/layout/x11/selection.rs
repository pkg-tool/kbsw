//! X11 must tie PRIMARY to the focused client and a recent user gesture.

use kbd53_platform::window::{Selection, SelectionGesture};
use kbd53_platform::PlatformError;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};

use super::{reply, same_client};
use crate::layout::primary::{recent, token, Request};
use x11rb::rust_connection::RustConnection;

pub(super) fn primary(
    conn: &RustConnection,
    root: Window,
    window: Window,
    gesture: SelectionGesture,
) -> Result<Option<Selection>, PlatformError> {
    let owner = reply(conn.get_selection_owner(AtomEnum::PRIMARY.into()))?.owner;
    if !same_client(window, owner, conn.setup().resource_id_mask) || super::caps_locked(conn)? {
        return Ok(None);
    }
    let request = Request::new(conn, root, owner, Some(window))?;
    let Some((acquired, now)) = request.timestamp()? else {
        return Ok(None);
    };
    if !recent(acquired, now, gesture) {
        return Ok(None);
    }
    request.verified_text(acquired, |text| {
        crate::layout::atspi::verify(
            Selection {
                text,
                token: token((window, owner, acquired)),
            },
            false,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_helper_in_the_focused_client_can_own_primary() {
        let mask = 0x1f_ffff;
        assert!(same_client(0x20_0123, 0x20_0700, mask));
        assert!(!same_client(0x20_0123, 0x40_0123, mask));
        assert!(!same_client(0x20_0123, 0, mask));
        assert!(!same_client(0x20_0123, 0x40_0123, u32::MAX));
    }
}
