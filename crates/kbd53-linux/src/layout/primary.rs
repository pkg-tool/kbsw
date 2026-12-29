//! One bounded ICCCM PRIMARY transfer. Callers verify focus and the user's
//! selection gesture. The clipboard and surrounding text are never requested.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use kbd53_i18n::text;
use kbd53_platform::window::{Selection, SelectionGesture, MAX_SELECTION_CHARS};
use kbd53_platform::PlatformError;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, GetPropertyReply, Property,
    Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use super::x11::{reply, unavailable};

const TIMEOUT: Duration = Duration::from_millis(120);
const PRIMARY: AtomEnum = AtomEnum::PRIMARY;

pub(super) fn token(fields: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    fields.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn recent(acquired: u32, server_now: u32, gesture: SelectionGesture) -> bool {
    let now = Instant::now();
    from_gesture(acquired, server_now, now - gesture.start, now - gesture.end)
}

fn from_gesture(acquired: u32, server_now: u32, start_age: Duration, end_age: Duration) -> bool {
    // Both X timestamps count milliseconds modulo 2^32. Allow the toolkit
    // to see a key just before evdev forwards it, and give the compositor
    // time to publish a selection. Reject unrelated changes after the drag.
    let age = u128::from(server_now.wrapping_sub(acquired));
    acquired != 0 && age <= start_age.as_millis() + 5 && age + 250 >= end_age.as_millis()
}

fn decode(bytes: Vec<u8>) -> Result<String, PlatformError> {
    let text = String::from_utf8(bytes).map_err(|_| unavailable(text::selection_encoding()))?;
    // A successful empty reply is distinct from a refused or invalid
    // transfer. Some GTK 4 versions send one for a backwards selection.
    if !text.is_empty() && !valid_text(&text) {
        return Err(unavailable(text::selection_oversized()));
    }
    Ok(text)
}

pub(super) fn valid_text(text: &str) -> bool {
    // A hidden GTK entry can offer a string of masking glyphs.
    Selection::valid_text(text)
        && !text
            .chars()
            .all(|c| matches!(c, '•' | '●' | '◦' | '·' | '*'))
}

/// Use a separate connection for other event subscriptions. This drains
/// the transfer connection's queue while waiting for SelectionNotify.
pub(super) fn read_utf8(
    conn: &RustConnection,
    root: Window,
    owner: Window,
) -> Result<Option<String>, PlatformError> {
    if owner == x11rb::NONE {
        return Ok(None);
    }
    Request::new(conn, root, owner, None)?.text()
}

pub(super) struct Request<'a> {
    conn: &'a RustConnection,
    owner: Window,
    requestor: Window,
    focus: Option<Window>,
    deadline: Instant,
}

impl<'a> Request<'a> {
    pub(super) fn new(
        conn: &'a RustConnection,
        root: Window,
        owner: Window,
        focus: Option<Window>,
    ) -> Result<Self, PlatformError> {
        // Never reuse a window which may still receive a late response.
        let requestor = conn.generate_id().map_err(unavailable)?;
        conn.create_window(
            0,
            requestor,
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
        Ok(Self {
            conn,
            owner,
            requestor,
            focus,
            deadline: Instant::now() + TIMEOUT,
        })
    }

    fn check(&self) -> Result<(), PlatformError> {
        if let Some(window) = self.focus {
            if reply(self.conn.get_input_focus())?.focus != window {
                return Err(unavailable(text::input_focus_changed()));
            }
        }
        if reply(self.conn.get_selection_owner(PRIMARY.into()))?.owner != self.owner {
            return Err(unavailable(text::selection_owner_changed()));
        }
        Ok(())
    }

    /// The selection's acquisition time and the server's current time, both
    /// in X server milliseconds. Some Xwayland bridges lack TIMESTAMP.
    pub(super) fn timestamp(&self) -> Result<Option<(u32, u32)>, PlatformError> {
        // A fresh X server may not have interned TIMESTAMP yet, even if
        // the application supports the target.
        let atom = reply(self.conn.intern_atom(false, b"TIMESTAMP"))?.atom;
        let Some((now, property)) = self.convert(atom, AtomEnum::INTEGER.into(), 1)? else {
            return Ok(None);
        };
        let acquired = property
            .value32()
            .and_then(|mut values| values.next())
            .ok_or_else(|| unavailable(text::selection_time()))?;
        Ok(Some((acquired, now)))
    }

    /// X11 clients can replace PRIMARY while keeping the same owner and
    /// focus. Check the original acquisition time on both sides of AT-SPI
    /// without extending this request's transfer deadline.
    pub(super) fn verified_text<T>(
        &self,
        acquired: u32,
        verify: impl FnOnce(String) -> Result<Option<T>, PlatformError>,
    ) -> Result<Option<T>, PlatformError> {
        let Some(text) = self.text()?.filter(|text| !text.is_empty()) else {
            return Ok(None);
        };
        let check = |reason| {
            if self.timestamp()?.map(|(stamp, _)| stamp) != Some(acquired) {
                return Err(unavailable(reason));
            }
            Ok(())
        };
        check(text::selection_conversion_changed())?;
        let selection = verify(text)?;
        check(text::selection_gtk_changed())?;
        Ok(selection)
    }

    fn text(&self) -> Result<Option<String>, PlatformError> {
        let utf8 = reply(self.conn.intern_atom(false, b"UTF8_STRING"))?.atom;
        // GetProperty counts four-byte units. Never follow INCR or ask for
        // subsequent chunks. A scalar needs at most four UTF-8 bytes.
        let Some((_, property)) = self.convert(utf8, utf8, MAX_SELECTION_CHARS as u32)? else {
            return Ok(None);
        };
        if property.format != 8 {
            return Err(unavailable(text::selection_format()));
        }
        decode(property.value).map(Some)
    }

    fn convert(
        &self,
        target: Atom,
        kind: Atom,
        limit: u32,
    ) -> Result<Option<(u32, GetPropertyReply)>, PlatformError> {
        if target == x11rb::NONE {
            return Ok(None);
        }
        self.check()?;
        let conn = self.conn;
        conn.convert_selection(
            self.requestor,
            PRIMARY.into(),
            target,
            target,
            x11rb::CURRENT_TIME,
        )
        .map_err(unavailable)?;
        conn.flush().map_err(unavailable)?;
        let mut written_at = None;
        while Instant::now() < self.deadline {
            match conn.poll_for_event().map_err(unavailable)? {
                // PropertyNotify carries the X server's clock, in the same
                // time domain as the ICCCM TIMESTAMP supplied by the owner.
                Some(Event::PropertyNotify(event))
                    if event.window == self.requestor
                        && event.atom == target
                        && event.state == Property::NEW_VALUE
                        && event.response_type & 0x80 == 0 =>
                {
                    written_at = Some(event.time)
                }
                Some(Event::SelectionNotify(event))
                    if event.requestor == self.requestor
                        && event.selection == u32::from(PRIMARY)
                        && event.target == target =>
                {
                    let Some(now) = written_at else {
                        return Ok(None);
                    };
                    if event.property != target {
                        return Ok(None);
                    }
                    self.check()?;
                    let property =
                        reply(conn.get_property(true, self.requestor, target, kind, 0, limit))?;
                    if property.type_ != kind || property.bytes_after != 0 {
                        return Err(unavailable(text::selection_incomplete()));
                    }
                    return Ok(Some((now, property)));
                }
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        Err(unavailable(text::selection_timeout()))
    }
}

impl Drop for Request<'_> {
    fn drop(&mut self) {
        // Also remove a partial transfer or a late reply on an otherwise
        // idle connection. GetProperty only deletes a fully read property.
        let _ = self.conn.destroy_window(self.requestor);
        let _ = self.conn.flush();
    }
}

#[cfg(test)]
#[path = "primary/tests.rs"]
mod protocol_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_includes_focus_owner_and_acquisition_time() {
        let current = token((42u32, 43u32, 100u32));
        assert_eq!(current, token((42u32, 43u32, 100u32)));
        for changed in [(41u32, 43u32, 100u32), (42, 44, 100), (42, 43, 101)] {
            assert_ne!(current, token(changed));
        }
    }

    #[test]
    fn recent_covers_the_whole_drag_and_excludes_later_updates() {
        let now = Instant::now();
        let gesture = SelectionGesture {
            start: now - Duration::from_secs(8),
            end: now - Duration::from_secs(2),
            key: None,
        };
        assert!(recent(5000, 10000, gesture));
        assert!(!recent(9999, 10000, gesture));
        assert!(!recent(1, 10000, gesture));
    }

    #[test]
    fn timestamps_are_relative_to_the_gesture_even_across_wrap() {
        let recent = |acquired, now, since| from_gesture(acquired, now, since, since);
        assert!(recent(u32::MAX - 2, 2, Duration::ZERO));
        assert!(recent(100, 120100, Duration::from_secs(120)));
        assert!(!recent(0, 5, Duration::from_secs(1)));
        assert!(!recent(120100, 120000, Duration::from_secs(1)));
        assert!(!recent(100, 120100, Duration::from_secs(119)));
        // A click just after the previous selection cannot revive it.
        assert!(!recent(100, 130, Duration::from_millis(24)));
        // Waiting after a real drag is fine. PRIMARY from a later client is not.
        let start = Duration::from_secs(8);
        let end = Duration::from_secs(6);
        assert!(from_gesture(3000, 10000, start, end));
        assert!(from_gesture(4250, 10000, start, end));
        assert!(!from_gesture(4251, 10000, start, end));
    }

    #[test]
    fn validates_utf8_and_limits_scalar_count_without_truncating() {
        assert!(decode("я".repeat(MAX_SELECTION_CHARS).into_bytes()).is_ok());
        assert!(decode(vec![b'a'; MAX_SELECTION_CHARS + 1]).is_err());
        assert!(decode(vec![0xff]).is_err());
        assert!(decode(b"first\nsecond".to_vec()).is_err());
        assert!(decode("●●●●●●".as_bytes().to_vec()).is_err());
        assert!(!valid_text("•●◦·*"));
        assert!(valid_text("a*"));
        assert_eq!(decode(vec![]).unwrap(), "");
        assert!(!valid_text(""));
    }
}
