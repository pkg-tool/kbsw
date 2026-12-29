//! AppKit menu actions and Settings frames run on the same main thread.
//! Keep the callback independent of egui locks and of hidden-window repaints.
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quit {
    Ready,
    Guarded,
    Requested,
}

thread_local! {
    static QUIT: Cell<Quit> = const { Cell::new(Quit::Ready) };
}

/// Return true when AppKit must show Settings instead of quitting directly.
pub fn request() -> bool {
    if QUIT.get() == Quit::Ready {
        return false;
    }
    QUIT.set(Quit::Requested);
    true
}

/// Publish the latest frame and release a waiting request only after the
/// operation succeeds. A notice cancels it, even if the draft was saved.
pub fn after_frame(busy: bool, notice: bool, dirty: bool) -> bool {
    let requested = QUIT.get() == Quit::Requested && !notice;
    if requested && busy {
        return false;
    }
    QUIT.set(if busy || notice || dirty || requested {
        Quit::Guarded
    } else {
        Quit::Ready
    });
    requested
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_windows_need_no_frame_and_stay_cancels_the_request() {
        assert!(!request());
        assert!(!after_frame(false, false, true));
        assert!(request());
        assert!(after_frame(false, false, true));
        // Stay leaves the draft in place without repeating the request.
        assert!(!after_frame(false, false, true));
        assert!(request());
    }

    #[test]
    fn a_new_notice_cancels_a_quit_waiting_for_the_service() {
        for notice in [true, false] {
            assert!(!after_frame(true, false, false));
            assert!(request());
            assert!(!after_frame(true, false, false));
            assert_eq!(after_frame(false, notice, false), !notice);
            assert!(!after_frame(false, false, false));
            assert!(!request());
        }
    }
}
