//! Mutter mirrors Wayland PRIMARY through Xwayland. Its bridge can retain
//! the last selection after deselection and does not offer TIMESTAMP.
//! Watch ownership metadata only. Request text solely on a manual shortcut.

use kbd53_i18n::text;
use kbd53_platform::window::{Selection, SelectionGesture};
use kbd53_platform::PlatformError;
use x11rb::connection::Connection as _;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask as Mask};
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::layout::primary::{read_utf8, recent};
use crate::layout::x11::{
    caps_locked, local_connection, local_display, reply, same_client, unavailable,
};

pub(super) struct Primary {
    display: String,
    monitor: RustConnection,
    root: Window,
    window: Window,
    manager: Window,
    latest: Option<(Window, u32)>,
}

impl Primary {
    pub(super) fn connect() -> Result<Self, PlatformError> {
        let display = local_display()?;
        let (monitor, root) = local_connection(&display)?;
        if !reply(monitor.query_extension(b"XWAYLAND"))?.present {
            return Err(unavailable(text::selection_xwayland_missing()));
        }
        reply(monitor.xfixes_query_version(5, 0))?;
        // Xwayland has one screen. Its window manager and X server
        // belong to the same compositor session.
        let wm = reply(monitor.intern_atom(true, b"WM_S0"))?.atom;
        let manager = if wm == x11rb::NONE {
            x11rb::NONE
        } else {
            reply(monitor.get_selection_owner(wm))?.owner
        };
        let window = monitor.generate_id().map_err(unavailable)?;
        monitor
            .create_window(
                0,
                window,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )
            .map_err(unavailable)?
            .check()
            .map_err(unavailable)?;
        monitor
            .xfixes_select_selection_input(
                window,
                AtomEnum::PRIMARY.into(),
                Mask::SET_SELECTION_OWNER
                    | Mask::SELECTION_WINDOW_DESTROY
                    | Mask::SELECTION_CLIENT_CLOSE,
            )
            .map_err(unavailable)?
            .check()
            .map_err(unavailable)?;
        Ok(Self {
            display,
            monitor,
            root,
            window,
            manager,
            latest: None,
        })
    }

    // Mutter gives its own placeholder window X focus while the user
    // types into a native Wayland app. Use this only to pace output,
    // never to identify an app or authorize a correction.
    pub(super) fn client_focused(&self) -> Result<bool, PlatformError> {
        let focus = reply(self.monitor.get_input_focus())?.focus;
        Ok(focus > 1
            && focus != self.root
            && !same_client(focus, self.manager, self.monitor.setup().resource_id_mask))
    }

    fn snapshot(
        &mut self,
        gesture: SelectionGesture,
    ) -> Result<Option<(Window, u32)>, PlatformError> {
        let conn = &self.monitor;
        // Get the server's clock from a property on our own invisible window.
        // The reply below also flushes pending XFixes notifications.
        conn.change_property8(
            PropMode::REPLACE,
            self.window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"",
        )
        .map_err(unavailable)?;
        let owner = reply(conn.get_selection_owner(AtomEnum::PRIMARY.into()))?.owner;
        let now = self
            .drain()?
            .ok_or_else(|| unavailable(text::selection_xwayland_time()))?;
        Ok(self.latest.filter(|&(id, timestamp)| {
            id != x11rb::NONE && id == owner && recent(timestamp, now, gesture)
        }))
    }

    // Keep ownership metadata current even if the shortcut is rarely used.
    pub(super) fn drain(&mut self) -> Result<Option<u32>, PlatformError> {
        let mut now = None;
        for _ in 0..4096 {
            let Some(event) = self.monitor.poll_for_event().map_err(unavailable)? else {
                return Ok(now);
            };
            match event {
                Event::XfixesSelectionNotify(e)
                    if e.window == self.window
                        && e.selection == u32::from(AtomEnum::PRIMARY)
                        && e.response_type & 128 == 0 =>
                {
                    self.latest = Some((e.owner, e.selection_timestamp));
                }
                Event::PropertyNotify(e)
                    if e.window == self.window
                        && e.atom == u32::from(AtomEnum::WM_NAME)
                        && e.response_type & 128 == 0 =>
                {
                    now = Some(e.time);
                }
                _ => {}
            }
        }
        Err(unavailable(text::selection_xwayland_busy()))
    }

    pub(super) fn selection(
        &mut self,
        gesture: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        let Some((owner, timestamp)) = self.snapshot(gesture)? else {
            return Ok(None);
        };
        if caps_locked(&self.monitor)? {
            return Ok(None);
        }
        // The transfer consumes its own events and cannot swallow a change
        // of ownership, including two selections from the same bridge.
        let (reader, _) = RustConnection::connect(Some(&self.display)).map_err(unavailable)?;
        let Some(text) = read_utf8(&reader, self.root, owner)? else {
            return Ok(None);
        };
        if self.snapshot(gesture)? != Some((owner, timestamp)) {
            return Err(unavailable(text::selection_transfer_changed()));
        }
        let selection = crate::layout::atspi::verify(
            Selection {
                text,
                token: (u64::from(owner) << 32) | u64::from(timestamp),
            },
            true,
        )?;
        if self.snapshot(gesture)? != Some((owner, timestamp)) {
            return Err(unavailable(text::selection_gtk_changed()));
        }
        Ok(selection)
    }
}
