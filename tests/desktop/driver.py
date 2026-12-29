"""Relay only synthetic events between the temporary FIFOs and a nested desktop."""
import os
from pathlib import Path
import select
import struct
import subprocess
import time

if (os.getenv("KBD53_ISOLATED") != "1" or os.getenv("HOME") != "/tmp/kbd53-test"
        or not all(Path(p).is_fifo() for p in ("/dev/input/event0", "/dev/uinput"))):
    raise SystemExit("Use scripts/test-desktop.sh")

SPACE = 57
EVENT = struct.Struct("@llHHi")
US_CODES = {" ": SPACE}
for start, row in [(16, "qwertyuiop[]"), (30, "asdfghjkl;'"), (44, "zxcvbnm,./")]:
    US_CODES.update((letter, code) for code, letter in enumerate(row, start))


def us_keys(text):
    """Unshifted physical keys for the given US keyboard spelling."""
    return [US_CODES[c] for c in text]


GHBDTN = us_keys("ghbdtn")
HELLO = us_keys("hello")


def launch(name, argv, **env):
    with open(f"/results/{name}.log", "w") as log:
        return subprocess.Popen(argv, env={**os.environ, **env}, stdout=log, stderr=subprocess.STDOUT)


def cmd(*args):
    return subprocess.check_output(["kbd53", *args], text=True, timeout=4).strip()


def session_control():
    import dbus

    assert os.environ["DBUS_SYSTEM_BUS_ADDRESS"] == "unix:path=/tmp/kbd53-test/local-system"
    manager = dbus.SystemBus().get_object("org.freedesktop.login1", "/org/freedesktop/login1")
    return dbus.Interface(manager, "org.kbd53.TestLogin")


def start_daemon(*args):
    daemon = launch("daemon", ["kbd53d", *args], LD_PRELOAD="/test-devices.so")
    for _ in range(100):
        if (Path(os.environ["XDG_RUNTIME_DIR"]) / "kbd53.sock").is_socket():
            return daemon
        assert daemon.poll() is None, "kbd53d failed to start, see daemon.log"
        time.sleep(0.05)
    daemon.terminate()
    raise TimeoutError("kbd53d startup")


def _pending_bytes(keyboard):
    import fcntl
    import termios

    return struct.unpack("@i", fcntl.ioctl(keyboard.keyboard, termios.FIONREAD, bytes(4)))[0]


def _input_fds(daemon):
    assert daemon.poll() is None, "kbd53d stopped"
    targets = []
    for descriptor in Path(f"/proc/{daemon.pid}/fd").iterdir():
        try:
            target = os.readlink(descriptor)
        except FileNotFoundError:
            continue  # An IPC client closed while we were listing descriptors.
        if target.startswith("/dev/input/event"):
            targets.append(target)
    return targets


def wait_keyboard_access(daemon, keyboard, opened):
    """Wait for the evdev worker, which can run after a status reply."""
    deadline = time.monotonic() + 1.5
    while True:
        targets = _input_fds(daemon)
        if not opened and not targets:
            return
        # The device fixture drains the old FIFO on open, just as a new
        # evdev descriptor starts with a fresh queue.
        if opened and "/dev/input/event0" in targets and not _pending_bytes(keyboard):
            return
        assert time.monotonic() < deadline, (opened, targets, _pending_bytes(keyboard) if opened else None)
        keyboard.pump(0.015)


def type_with_keyboard_closed(daemon, keyboard, codes):
    """The editor receives every key. The daemon must not read even one."""
    wait_keyboard_access(daemon, keyboard, False)
    before = _pending_bytes(keyboard)
    keyboard.type_keys(codes)
    keyboard.pump(0.06)
    assert not _input_fds(daemon)
    # Each press and release writes EV_KEY followed by SYN_REPORT.
    expected = before + 4 * len(codes) * EVENT.size
    assert _pending_bytes(keyboard) == expected, "blocked input was consumed"


def _session_request(command):
    """Connect from this PID so the mock can vary its login independently."""
    import socket

    path = Path(os.environ["XDG_RUNTIME_DIR"]) / "kbd53.sock"
    if path != Path("/tmp/kbd53-test/run/kbd53.sock") or not path.is_socket() or path.is_symlink():
        raise RuntimeError("Expected the isolated control socket")
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(str(path))
        client.sendall(command.encode("ascii") + b"\n")
        with client.makefile("rb") as stream:
            reply = stream.readline(4096)
    assert reply.endswith(b"\n"), "no complete control reply"
    return reply.decode().strip()


def check_login_peer(login, second):
    """The same UID can have a scoped client and an unscoped user service."""
    def rejected():
        status = _session_request("STATUS")
        assert status.startswith("ERR ") and "paused=" not in status, status
        for request in ("WORD", "QUIT"):
            assert _session_request(request) == status, request

    pid = os.getpid()
    try:
        login.SetProcess(pid, "c2")
        rejected()
        login.SetProcess(pid, "")
        if second:
            rejected()
        else:
            assert _session_request("STATUS").startswith("OK paused=")
    finally:
        login.SetProcess(pid, "c1")
    status = _session_request("STATUS")
    assert status.startswith("OK paused=")
    assert ("blocked=true" if second else "blocked=false") in status.split()
    print("PASS control socket checks STATUS, WORD and QUIT against the peer login",
          "two logins" if second else "one login")


class Keyboard:
    def __init__(self, keys, iterate=lambda: None, interval=0.004):
        self.keys = keys
        self.iterate = iterate
        self.interval = interval
        self.injected = 0
        self.keyboard = os.open("/dev/input/event0", os.O_RDWR | os.O_NONBLOCK)
        self.output = os.open("/dev/uinput", os.O_RDWR | os.O_NONBLOCK)

    def event(self, code, value, *, at_ns=None):
        seconds, ns = divmod(time.time_ns() if at_ns is None else at_ns, 10**9)
        os.write(self.keyboard, EVENT.pack(seconds, ns // 1000, 1, code, value)
                 + EVENT.pack(seconds, ns // 1000, 0, 0, 0))

    def wait_output(self, timeout):
        return select.select([self.output], [], [], min(self.interval, timeout))[0]

    def pump(self, seconds):
        until = time.monotonic() + seconds
        while time.monotonic() < until:
            self.iterate()
            if self.wait_output(max(0, until - time.monotonic())):
                data = os.read(self.output, 65536)
                transitions = [(c, v) for _, _, kind, c, v in EVENT.iter_unpack(data) if kind == 1]
                if transitions:
                    self.keys(transitions)
                    self.injected += len(transitions)
        self.iterate()

    def wait_status(self, *expected):
        deadline = time.monotonic() + 0.8
        while True:
            status = cmd("status")
            tokens = set(status.split())
            if all(item in tokens for item in expected):
                return status
            assert time.monotonic() < deadline, (expected, status)
            self.pump(0.025)

    def stroke(self, code, value):
        self.keys([(code, value)])
        self.event(code, value)

    def tap(self, code):
        self.stroke(code, 1)
        self.pump(0.019)
        self.stroke(code, 0)
        self.pump(0.021)

    def type_keys(self, codes):
        for code in codes:
            self.tap(code)

    def shift_tap(self, code):
        self.stroke(42, 1)
        self.tap(code)
        self.stroke(42, 0)
        self.pump(0.03)
