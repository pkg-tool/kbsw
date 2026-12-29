"""Exercise loss and recovery of the isolated X11 input and output FIFOs."""

import fcntl
import os
from pathlib import Path, PurePosixPath
import stat
import time


if not __debug__ or not (
    os.getenv("KBD53_ISOLATED") == "1"
    and os.getenv("DISPLAY") == ":73"
    and os.getenv("HOME") == "/tmp/kbd53-test"
    and os.getenv("XDG_SESSION_TYPE") == "x11"
    and os.getenv("DBUS_SYSTEM_BUS_ADDRESS") == "unix:path=/tmp/kbd53-test/local-system"
):
    raise SystemExit("Use scripts/test-desktop.sh x11")

from driver import EVENT, GHBDTN, SPACE, wait_keyboard_access

US, RU = 0, 1
SHIFT, PAUSE = 42, 119


def _check_fixture(keyboard):
    # Require the sibling bind mounts created by the private bwrap launcher.
    # Environment variables alone must never authorize changing a device path.
    mounts = {}
    for line in Path("/proc/self/mountinfo").read_text().splitlines():
        fields = line.split()
        mounts[fields[4]] = PurePosixPath(fields[3])
    work = mounts.get("/results", PurePosixPath("/")).parent
    expected = {
        "/results": "results", "/dev/input": "input", "/dev/uinput": "virtual-output",
        "/test-devices.so": "devices.so", "/run/udev/data/c0:0": "udev-test",
    }
    if (not work.name.startswith("x11.") or work.parent.name != "verification"
            or any(mounts.get(path) != work / name for path, name in expected.items())):
        raise RuntimeError("The isolated X11 fixture mounts are missing")
    for fd, path in [(keyboard.keyboard, "/dev/input/event0"), (keyboard.output, "/dev/uinput")]:
        existing = os.fstat(fd)
        if not stat.S_ISFIFO(existing.st_mode) or not os.path.samestat(existing, os.lstat(path)):
            raise RuntimeError("Only the two private test FIFOs are allowed")


def _open_keyboard(directory):
    # Pin the FIFO before opening it for I/O, even if its name changes.
    node = os.open("event0", os.O_PATH | os.O_NOFOLLOW, dir_fd=directory)
    try:
        if not stat.S_ISFIFO(os.fstat(node).st_mode):
            raise RuntimeError("Expected the replacement FIFO")
        return os.open(f"/proc/self/fd/{node}", os.O_RDWR | os.O_NONBLOCK)
    finally:
        os.close(node)


def _fresh_correction(ui, label, before):
    keyboard = ui.keyboard
    keyboard.tap(PAUSE)
    ui.expect(label + " forgets the old word", "ghbdtn", US)
    assert keyboard.injected == before
    keyboard.type_keys([SPACE] + GHBDTN + [SPACE])
    ui.expect(label + " accepts a fresh correction", "ghbdtn привет ", RU)
    ui.clear()


def _swap_keyboard(ui, daemon, directory, retired, replacement, overrun):
    keyboard = ui.keyboard
    before = keyboard.injected
    keyboard.type_keys(GHBDTN)
    keyboard.wait_status("can_word=true")
    keyboard.stroke(SHIFT, 1)
    try:
        keyboard.pump(0.06)
        if overrun:
            # SYN_DROPPED without the following SYN_REPORT. This generation
            # of the device will disappear before a resync is possible.
            sec, ns = divmod(time.time_ns(), 10**9)
            os.write(keyboard.keyboard, EVENT.pack(sec, ns // 1000, 0, 3, 0))
            wait_keyboard_access(daemon, keyboard, True)
            keyboard.wait_status("can_word=false")
        # A non-numeric suffix keeps the retired FIFO out of discovery.
        # No device or file is unlinked. Close the last writer to deliver HUP.
        os.rename("event0", retired, src_dir_fd=directory, dst_dir_fd=directory)
        os.close(keyboard.keyboard)
        wait_keyboard_access(daemon, keyboard, False)
        keyboard.wait_status("can_word=false", "can_undo=false")
    finally:
        # X11 releases Shift when its keyboard disappears. The daemon must
        # infer this from disconnect, without receiving a physical release.
        keyboard.keys([(SHIFT, 0)])
    os.rename(replacement, "event0", src_dir_fd=directory, dst_dir_fd=directory)
    keyboard.keyboard = _open_keyboard(directory)
    keyboard.event(0, 0)  # KEY_RESERVED marks the new queue for the open/drain check.
    wait_keyboard_access(daemon, keyboard, True)
    label = "X11 disconnect during SYN_DROPPED" if overrun else "X11 unplug with Shift held"
    _fresh_correction(ui, label, before)


def _broken_frame(ui, daemon):
    keyboard = ui.keyboard
    before = keyboard.injected
    keyboard.type_keys(GHBDTN)
    keyboard.wait_status("can_word=true")
    os.write(keyboard.keyboard, b"\x00\x01\x02")
    wait_keyboard_access(daemon, keyboard, False)
    keyboard.wait_status("can_word=false", "can_undo=false")
    keyboard.event(0, 0)
    wait_keyboard_access(daemon, keyboard, True)
    _fresh_correction(ui, "X11 truncated evdev frame", before)


def _blocked_output(ui):
    keyboard = ui.keyboard
    before = keyboard.injected
    keyboard.type_keys(GHBDTN)
    keyboard.wait_status("can_word=true")
    # Fill the output FIFO so the daemon's next nonblocking write fails.
    # Keep GTK and accessibility responsive without draining this FIFO.
    output = keyboard.output
    filler = bytes(fcntl.fcntl(output, fcntl.F_GETPIPE_SZ))
    keyboard.output, writer = os.pipe2(os.O_NONBLOCK)
    try:
        assert os.write(output, filler) == len(filler)
        keyboard.tap(PAUSE)
        keyboard.wait_status("hint=edit-interrupted", "can_word=false", "can_undo=false")
        assert os.read(output, len(filler)) == filler
    finally:
        os.close(keyboard.output)
        os.close(writer)
        keyboard.output = output
    keyboard.pump(0.3)
    assert keyboard.injected == before and ui.text() == "ghbdtn"
    ui.clear()
    keyboard.type_keys(GHBDTN + [SPACE])
    ui.expect("X11 uinput write error does not replay the failed edit", "привет ", RU)
    ui.clear()


def check_hotplug(ui, daemon):
    keyboard = ui.keyboard
    _check_fixture(keyboard)
    wait_keyboard_access(daemon, keyboard, True)
    directory = os.open("/dev/input", os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        if os.listdir(directory) != ["event0"]:
            raise RuntimeError("Expected only the isolated keyboard")
        os.mkfifo("event0.spare", 0o600, dir_fd=directory)
        _swap_keyboard(ui, daemon, directory, "event0.original", "event0.spare", False)
        _swap_keyboard(ui, daemon, directory, "event0.spare", "event0.original", True)
    finally:
        os.close(directory)
    _broken_frame(ui, daemon)
    _blocked_output(ui)
    wait_keyboard_access(daemon, keyboard, True)
    print("PASS X11 input and output recovered without restarting kbd53d", daemon.pid)
