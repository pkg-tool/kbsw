//! X11 must tie PRIMARY to the focused client and a recent user gesture.

use kbd53_platform::window::{Selection, SelectionGesture};
use kbd53_platform::PlatformError;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};

use super::{reply, unavailable};
use crate::layout::primary::{recent, token, Request};
use x11rb::rust_connection::RustConnection;

// GTK usually owns PRIMARY on an invisible helper window. Xorg allocates
// each client a distinct resource-ID prefix, regardless of its WM_CLASS.
fn same_client(window: Window, owner: Window, resource_mask: u32) -> bool {
    let prefix = window & !resource_mask;
    prefix != 0 && owner & !resource_mask == prefix
}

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
    let Some(text) = request.text()?.filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if request.timestamp()?.map(|(stamp, _)| stamp) != Some(acquired) {
        return Err(unavailable("selection changed during conversion"));
    }
    let selection = crate::layout::atspi::verify(
        Selection {
            text,
            token: token((window, owner, acquired)),
        },
        false,
    )?;
    request.check()?;
    Ok(selection)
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
