//! Write Quartz events in complete key pairs. The foreground editor can
//! change even after the batch passed its slower Accessibility checks.

use std::thread;
use std::time::Duration;

use kbd53_platform::PlatformError;

pub(crate) fn post_batches<T>(
    events: &[T],
    check_batch: impl Fn() -> Result<(), PlatformError>,
    check_input: &dyn Fn() -> Result<(), PlatformError>,
    mut post: impl FnMut(&T),
) -> Result<(), PlatformError> {
    if events.len() % 2 != 0 {
        return Err(PlatformError::Malformed(
            kbd53_i18n::text::input_key_chord().into(),
        ));
    }
    // Let long replacements drain. Keep AX and HID queries outside the
    // inner loop. Only the atomic input and focus checks run per key.
    for (index, batch) in events.chunks(32).enumerate() {
        if index != 0 {
            thread::sleep(Duration::from_micros(500));
        }
        check_input()?;
        check_batch()?;
        for key in batch.chunks_exact(2) {
            check_input()?;
            post(&key[0]);
            post(&key[1]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn a_missing_final_release_rejects_the_entire_edit() {
        for count in [1, 31, 33, 65] {
            let result = post_batches(
                &vec![0; count],
                || Ok(()),
                &|| Ok(()),
                |_| panic!("an incomplete key pair must not reach the editor"),
            );
            assert!(matches!(result, Err(PlatformError::Malformed(_))));
        }
    }

    #[test]
    fn long_edits_let_the_client_drain_each_batch_before_the_next_probe() {
        let mut posted = Vec::new();
        post_batches(
            &[0; 66],
            || Ok(()),
            &|| Ok(()),
            |_| posted.push(std::time::Instant::now()),
        )
        .unwrap();
        assert_eq!(posted.len(), 66);
        for start in [32, 64] {
            assert!(posted[start].duration_since(posted[start - 1]) >= Duration::from_micros(500));
        }
    }

    #[test]
    fn access_loss_before_any_batch_stops_at_the_last_complete_pair() {
        let events: Vec<usize> = (0..70).collect();
        for permitted in 0..=3 {
            let calls = Cell::new(0);
            let mut posted = Vec::new();
            let result = post_batches(
                &events,
                || {
                    calls.set(calls.get() + 1);
                    if calls.get() > permitted {
                        return Err(PlatformError::PermissionDenied("revoked".into()));
                    }
                    Ok(())
                },
                &|| Ok(()),
                |&event| posted.push(event),
            );
            assert_eq!(posted, &events[..events.len().min(permitted * 32)]);
            assert_eq!(result.is_ok(), permitted == 3);
        }
    }

    #[test]
    fn input_during_a_slow_field_check_vetoes_the_next_batch() {
        let checks = Cell::new(0);
        let mut posted = 0;
        let result = post_batches(
            &[0; 64],
            || {
                checks.set(checks.get() + 1);
                Ok(())
            },
            &|| {
                if checks.get() == 2 {
                    return Err(PlatformError::InputQueued);
                }
                Ok(())
            },
            |_| posted += 1,
        );
        assert!(matches!(result, Err(PlatformError::InputQueued)));
        assert_eq!(posted, 32);
    }

    #[test]
    fn changed_focus_inside_a_batch_finishes_only_the_current_key() {
        let events: Vec<_> = (0..70).collect();
        for interrupted_at in [0, 1, 2, 15, 31, 32, 33, 66] {
            let interrupted = Cell::new(interrupted_at == 0);
            let mut posted = Vec::new();
            let result = post_batches(
                &events,
                || Ok(()),
                &|| {
                    if interrupted.get() {
                        return Err(PlatformError::InputQueued);
                    }
                    Ok(())
                },
                |&event| {
                    posted.push(event);
                    if posted.len() == interrupted_at {
                        interrupted.set(true);
                    }
                },
            );
            assert!(matches!(result, Err(PlatformError::InputQueued)));
            assert_eq!(posted, &events[..interrupted_at.next_multiple_of(2)]);
        }
    }
}
