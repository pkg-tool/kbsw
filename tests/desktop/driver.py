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

GHBDTN = [34, 35, 48, 32, 20, 49]
HELLO = [35, 18, 38, 38, 24]
SPACE = 57
EVENT = struct.Struct("@llHHi")


def launch(name, argv, **env):
    with open(f"/results/{name}.log", "w") as log:
        return subprocess.Popen(argv, env={**os.environ, **env}, stdout=log, stderr=subprocess.STDOUT)


def cmd(*args):
    return subprocess.check_output(["kbd53", *args], text=True, timeout=4).strip()


def start_daemon(*args):
    daemon = launch("daemon", ["kbd53d", *args], LD_PRELOAD="/test-devices.so")
    for _ in range(100):
        if (Path(os.environ["XDG_RUNTIME_DIR"]) / "kbd53.sock").is_socket():
            return daemon
        assert daemon.poll() is None, "kbd53d failed to start, see daemon.log"
        time.sleep(0.05)
    daemon.terminate()
    raise TimeoutError("kbd53d startup")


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
