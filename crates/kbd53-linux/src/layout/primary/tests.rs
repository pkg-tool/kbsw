//! Exercise x11rb's wire protocol without a display or an authorization cookie.

use super::*;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use x11rb::protocol::xproto as x;
use x11rb::rust_connection::DefaultStream;
use x11rb::x11_utils::Serialize;

const ROOT: Window = 42;
const EDITOR: Window = 43;
const OWNER: Window = 44;
const STAMP: Atom = 101;
const UTF8: Atom = 102;
const INCR: Atom = 103;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Case {
    Success,
    Refusal,
    Silent,
    NewOwner,
    LostFocus,
    ReselectedDuringTransfer,
    ReselectedDuringLookup,
    BadTimestamp,
    Truncated,
    Incremental,
}

fn serve(socket: UnixStream, case: Case) {
    let mut socket = std::fs::File::from(std::os::fd::OwnedFd::from(socket));
    let (mut owner, mut focus) = (OWNER, EDITOR);
    let (mut requestor, mut target) = (0, 0);
    let mut timestamps = 0;
    for sequence in 1..=64 {
        let mut header = [0; 4];
        socket.read_exact(&mut header).unwrap();
        let [opcode, flag, lo, hi] = header;
        let mut body = vec![0; usize::from(u16::from_ne_bytes([lo, hi])) * 4 - 4];
        socket.read_exact(&mut body).unwrap();
        let word = |n: usize| u32::from_ne_bytes(body[n * 4..n * 4 + 4].try_into().unwrap());
        let mut packet = Vec::new();
        match opcode {
            x::CREATE_WINDOW_REQUEST => {
                requestor = word(0);
                assert_eq!(word(1), ROOT);
                continue;
            }
            x::DESTROY_WINDOW_REQUEST => {
                assert_eq!(word(0), requestor);
                return;
            }
            x::GET_INPUT_FOCUS_REQUEST => x::GetInputFocusReply {
                sequence,
                focus,
                ..Default::default()
            }
            .serialize_into(&mut packet),
            x::GET_SELECTION_OWNER_REQUEST => {
                assert_eq!(word(0), u32::from(PRIMARY));
                x::GetSelectionOwnerReply {
                    sequence,
                    owner,
                    ..Default::default()
                }
                .serialize_into(&mut packet);
            }
            x::INTERN_ATOM_REQUEST => {
                assert_eq!(flag, 0);
                let len = usize::from(u16::from_ne_bytes(body[..2].try_into().unwrap()));
                target = match &body[4..4 + len] {
                    b"TIMESTAMP" => STAMP,
                    b"UTF8_STRING" => UTF8,
                    _ => panic!("unexpected atom"),
                };
                x::InternAtomReply {
                    sequence,
                    atom: target,
                    ..Default::default()
                }
                .serialize_into(&mut packet);
            }
            x::CONVERT_SELECTION_REQUEST => {
                assert_eq!(
                    [word(0), word(1), word(2), word(3)],
                    [requestor, PRIMARY.into(), target, target]
                );
                // Change context after the client's initial checks.
                let mut property = target;
                if target == UTF8 {
                    match case {
                        Case::Silent => continue,
                        Case::Refusal => property = x11rb::NONE,
                        Case::NewOwner => owner += 1,
                        Case::LostFocus => focus += 1,
                        _ => {}
                    }
                }
                if property != x11rb::NONE {
                    x::PropertyNotifyEvent {
                        response_type: x::PROPERTY_NOTIFY_EVENT,
                        sequence,
                        window: requestor,
                        atom: target,
                        time: 123,
                        state: Property::NEW_VALUE,
                    }
                    .serialize_into(&mut packet);
                    packet.resize(32, 0);
                }
                x::SelectionNotifyEvent {
                    response_type: x::SELECTION_NOTIFY_EVENT | 0x80,
                    sequence,
                    requestor,
                    selection: PRIMARY.into(),
                    target,
                    property,
                    time: 0,
                }
                .serialize_into(&mut packet);
                packet.resize(packet.len().next_multiple_of(32), 0);
            }
            x::GET_PROPERTY_REQUEST => {
                assert_eq!((flag, word(0), word(1), word(3)), (1, requestor, target, 0));
                let (kind, format, value) = if target == STAMP {
                    assert_eq!((word(2), word(4)), (AtomEnum::INTEGER.into(), 1));
                    let format = if case == Case::BadTimestamp { 8 } else { 32 };
                    timestamps += 1;
                    let stamp = match (case, timestamps) {
                        (Case::ReselectedDuringTransfer, 2) | (Case::ReselectedDuringLookup, 3) => {
                            120u32
                        }
                        _ => 110,
                    };
                    (
                        AtomEnum::INTEGER.into(),
                        format,
                        stamp.to_ne_bytes().to_vec(),
                    )
                } else {
                    assert_eq!((word(2), word(4)), (UTF8, MAX_SELECTION_CHARS as u32));
                    assert_eq!((owner, focus), (OWNER, EDITOR));
                    if case == Case::Incremental {
                        (INCR, 32, 4096u32.to_ne_bytes().to_vec())
                    } else {
                        (UTF8, 8, "Привет!".as_bytes().to_vec())
                    }
                };
                GetPropertyReply {
                    sequence,
                    format,
                    type_: kind,
                    length: value.len().div_ceil(4) as u32,
                    value_len: value.len() as u32 / u32::from(format / 8),
                    bytes_after: u32::from(target == UTF8 && case == Case::Truncated),
                    value,
                }
                .serialize_into(&mut packet);
            }
            _ => panic!("unexpected X11 request {opcode}"),
        }
        packet.resize(packet.len().max(32).next_multiple_of(4), 0);
        socket.write_all(&packet).unwrap();
    }
    panic!("requestor window was never destroyed");
}

fn transfer(case: Case) -> Result<Option<String>, PlatformError> {
    let (client, server) = UnixStream::pair().unwrap();
    let server = std::thread::spawn(move || serve(server, case));
    let (stream, _) = DefaultStream::from_unix_stream(client).unwrap();
    let setup = x::Setup {
        resource_id_base: 0x200000,
        resource_id_mask: 0x1fffff,
        maximum_request_length: u16::MAX,
        ..Default::default()
    };
    let conn = RustConnection::for_connected_stream(stream, setup).unwrap();
    let request = Request::new(&conn, ROOT, OWNER, Some(EDITOR)).unwrap();
    let text = request.timestamp().and_then(|stamp| {
        assert_eq!(stamp, Some((110, 123)));
        request.verified_text(110, |text| Ok(Some(text)))
    });
    drop(request);
    drop(conn);
    server.join().unwrap();
    text
}

#[test]
fn primary_timestamp_and_utf8_require_a_complete_reply() {
    assert_eq!(transfer(Case::Success).unwrap().as_deref(), Some("Привет!"));
    assert_eq!(transfer(Case::Refusal).unwrap(), None);
    for case in [Case::BadTimestamp, Case::Truncated, Case::Incremental] {
        assert!(transfer(case).is_err(), "{case:?}");
    }
}

#[test]
fn ownership_or_focus_change_blocks_the_property_read() {
    for case in [Case::NewOwner, Case::LostFocus] {
        assert!(transfer(case).is_err(), "{case:?}");
    }
}

#[test]
fn same_owner_reselection_blocks_the_edit_even_during_accessibility_lookup() {
    for (case, reason) in [
        (
            Case::ReselectedDuringTransfer,
            text::selection_conversion_changed(),
        ),
        (Case::ReselectedDuringLookup, text::selection_gtk_changed()),
    ] {
        assert!(transfer(case).unwrap_err().to_string().contains(reason));
    }
}

#[test]
fn silent_owner_times_out_and_releases_the_window() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(transfer(Case::Silent)).unwrap());
    let result = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(result.unwrap_err().to_string().contains("did not respond"));
}
