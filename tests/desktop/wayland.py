"""Type through Mutter in a separate GNOME Shell. Inspect actual GTK and Chromium text."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import time

import dbus

from driver import Keyboard, cmd, launch, start_daemon, GHBDTN, HELLO, SPACE

bus = dbus.SessionBus()
base = "/org/gnome/Shell/Extensions/Kbd53"
iface = "org.gnome.Shell.Extensions.Kbd53"
ibus_only = os.getenv("KBD_TEST_IBUS_ONLY") == "1"
xwayland = os.getenv("KBD_TEST_XWAYLAND") == "1"


def bridge(suffix):
    return dbus.Interface(bus.get_object("org.gnome.Shell", base + suffix), iface + suffix)


def connect():
    for _ in range(80):
        try:
            probe = bridge("Test")
            if (ibus_only or json.loads(probe.Panel())) and not json.loads(probe.Info())["overview"]:
                return probe
        except dbus.DBusException:
            pass
        time.sleep(0.1)
    raise RuntimeError("GNOME extensions did not start, see gnome.log")


probe = connect()
ext = bridge("")


def keys(data):
    probe.Keys(dbus.Array([(dbus.UInt32(c), dbus.Boolean(v)) for c, v in data], signature="(ub)"))


keyboard = Keyboard(keys)
pump = keyboard.pump
type_keys = keyboard.type_keys
tap = keyboard.tap
shift_tap = keyboard.shift_tap


def state():
    return json.loads(probe.Info())


def menu():
    return json.loads(probe.Panel())


def text():
    title = state().get("title", "")
    if title.startswith("kbd53 · "):
        return json.loads(title.removeprefix("kbd53 · ").replace("␣", " "))
    return None


def wait(condition, timeout=1.5):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        pump(0.03)
        if condition():
            return
    raise AssertionError((state(), None if ibus_only else menu(), cmd("status")))


def expect(label, value, layout):
    try:
        wait(lambda: text() == value and ext.Context()[0] == layout)
        pump(0.1)
        assert text() == value and ext.Context()[0] == layout
    except AssertionError:
        print("FAIL", label, "expected", repr(value), layout, "got", state(), ext.Context())
        probe.Shot("failed")
        pump(0.25)
        raise
    print("PASS", label, repr(value), layout)


def clear(layout=0):
    tap(1)  # Esc clears only our local test page.
    wait(lambda: text() == "")
    # The IBus backend uses the virtual keyboard to switch. Keep relaying
    # its events while the client waits for the compositor's confirmation.
    with subprocess.Popen(["kbd53", "switch", str(layout)], stdout=subprocess.PIPE, text=True) as client:
        wait(lambda: client.poll() is not None, timeout=4)
        assert client.returncode == 0 and client.stdout.read().strip() == "OK switched"
    pump(0.07)


def click(position):
    probe.Move(*position)
    pump(0.14)
    probe.Click(True)
    keyboard.event(272, 1)
    pump(0.07)
    probe.Click(False)
    keyboard.event(272, 0)
    pump(0.28)


def panel(action):
    if not menu()["open"]:
        click(menu()["button"])
    wait(lambda: menu()["open"])
    assert not ext.Context()[3], "Corrections must stop while a Shell menu is open"
    if action in ("word", "undo"):
        wait(lambda: menu()[action + "On"])
        probe.Shot("menu-" + action)
        pump(0.15)
    click(menu()[action])
    if menu()["open"]:
        click(menu()["button"])
    wait(lambda: not menu()["open"] and ext.Context()[3])


def check_ui():
    ui = launch("ui", ["kbd53-ui"])
    wait(lambda: state().get("wm") == "io.github.kbd53.ui", 6)
    wait(lambda: menu()["active"] and menu()["bindings"] == 2)
    pump(0.65)
    probe.Shot("ui")
    pump(0.25)
    print("PASS settings and GNOME panel on startup", menu()["title"])
    # Relative to the 516x632 window at 1x scale in the private session.
    frame = state()
    def control(x, y):
        click((frame["x"] + x, frame["y"] + y))

    control(449, 74)
    wait(lambda: "paused=true" in cmd("status") and menu()["bindings"] == 0)
    control(449, 74)
    wait(lambda: "paused=false" in cmd("status") and menu()["bindings"] == 2)
    print("PASS settings pause and resume")
    control(459, 168)
    wait(lambda: not menu()["active"])
    control(459, 168)
    wait(lambda: menu()["active"])
    print("PASS changing auto mode updates panel")
    assert "cycle_word=false" in cmd("status")
    control(459, 318)
    wait(lambda: "cycle_word=true" in cmd("status"))
    assert "auto=true" in cmd("status")
    control(459, 318)
    wait(lambda: "cycle_word=false" in cmd("status"))
    print("PASS settings toggle word cycling independently of auto mode")
    control(459, 496)
    wait(lambda: cmd("autostart", "status") == "OK on")
    control(459, 496)
    wait(lambda: cmd("autostart", "status") == "OK off")
    print("PASS enable and disable XDG autostart")
    control(312, 246)
    wait(lambda: "hotkey=DoubleShift" in cmd("status") and menu()["bindings"] == 0)
    control(459, 318)
    wait(lambda: "cycle_word=true" in cmd("status"))
    probe.Shot("cycle")
    pump(0.2)
    print("PASS choose Double Shift and enable cycling in settings")
    control(200, 394)
    type_keys(GHBDTN + [SPACE])
    wait(lambda: ext.Context()[0] == "ru+mac" and "corrections=1 " in cmd("status"))
    type_keys([42, 42])
    wait(lambda: ext.Context()[0] == "us" and "corrections=2 " in cmd("status"))
    type_keys([42, 42])
    wait(lambda: ext.Context()[0] == "ru+mac" and "corrections=3 " in cmd("status"))
    print("PASS settings shortcut cycles the test field after auto correction")
    pump(0.45)
    probe.Shot("sample")
    pump(0.2)
    print("PASS settings test field")
    assert ui.poll() is None
    ui.terminate()
    ui.wait(timeout=4)
    cmd("cycle", "off")
    cmd("hotkey", "Pause")
    wait(lambda: menu()["bindings"] == 2)


def drag(points, y):
    probe.Move(points[0], y)
    pump(0.08)
    probe.Click(True)
    keyboard.event(272, 1)
    for x in points[1:]:
        probe.Move(x, y)
        pump(0.04)
    # Keep holding the button after reaching the final character.
    pump(0.16)
    probe.Click(False)
    keyboard.event(272, 0)
    pump(0.08)


def drag_gtk_word():
    frame = state()
    drag([frame["x"] + x for x in (210, 90, 43, 26, 3)], frame["y"] + 16)


def check_gtk():
    gtk = launch("gtk", ["python3", "/test/gtk_target.py"], GTK_IM_MODULE="wayland", GTK_A11Y="atspi")
    wait(lambda: text() == "", 5)
    pump(0.25)
    cmd("switch", "0")
    type_keys(GHBDTN + [SPACE])
    expect("GTK entry", "привет ", "ru+mac")
    tap(105)
    select_left(6)
    tap(119)
    expect("GTK selected word with Pause", "ghbdtn ", "us")
    shift_tap(119)
    expect("GTK undo selected word", "привет ", "ru+mac")
    # Select All must supersede the previous, shorter IM range.
    select_left(3)
    keyboard.stroke(29, 1)
    tap(30)
    keyboard.stroke(29, 0)
    pump(0.08)
    tap(119)
    expect("GTK Select All with Pause", "ghbdtn ", "us")
    drag_gtk_word()
    tap(119)
    expect("GTK drag with delayed release", "привет ", "ru+mac")
    shift_tap(119)
    expect("GTK undo drag", "ghbdtn ", "us")
    cmd("switch", "0")
    pump(0.1)
    tap(15)  # Tab into Gtk.PasswordEntry
    wait(lambda: not ext.Context()[3])
    before = keyboard.injected
    type_keys(GHBDTN + [SPACE, 119])
    wait(lambda: state().get("title") == "protected-ok")
    pump(0.25)
    assert keyboard.injected == before and "can_word=false" in cmd("status")
    print("PASS GTK private input leaves test text intact")
    gtk.terminate()
    gtk.wait(timeout=4)
    pump(0.2)


def browser(*, use_panel=True):
    # The outer Bubblewrap namespace replaces the browser sandbox in this
    # fixture. No network, host profile or physical devices are mounted.
    chrome = "/opt/chrome/chrome" if Path("/opt/chrome/chrome").exists() else "/opt/chrome/chromium"
    app = launch("chrome", [chrome, "--user-data-dir=/tmp/test-profile", "--password-store=basic",
        "--no-first-run", "--test-type", "--disable-fre", "--disable-gpu",
        "--disable-background-networking", "--disable-component-update", "--disable-sync",
        "--ozone-platform=x11" if xwayland else "--ozone-platform=wayland",
        "--no-default-browser-check", "--no-sandbox",
        "--disable-dev-shm-usage", "--app=file:///test/entry.html"])
    wait(lambda: text() == "", 10)
    pump(0.3)
    if use_panel:
        cmd("switch", "0")
    elif state()["layout"] != "us":
        tap(58)
        wait(lambda: state()["layout"] == "us")
    probe.Move(650, 400)
    pump(0.2)
    probe.Move(660, 400)
    pump(0.25)
    return app


def select_left(count):
    keyboard.stroke(42, 1)
    type_keys([105] * count)
    keyboard.stroke(42, 0)
    pump(0.06)


def expect_selection_denied():
    source, token, _, allowed = ext.Context()
    assert source and allowed and token, "test field must have keyboard focus"
    try:
        now = time.monotonic_ns() // 1000
        ext.Selection(token, dbus.UInt64(now - 20000), dbus.UInt64(now), False)
    except dbus.DBusException as error:
        assert error.get_dbus_name() == iface + ".Unavailable", error
    else:
        raise AssertionError("selection exposed to another D-Bus client")


def check_selection():
    def check(label, expected, layout):
        wait(lambda: text() == expected and state()["layout"] == layout)
        pump(0.1)
        assert text() == expected and state()["layout"] == layout, (state(), cmd("status"))
        print("PASS Chromium selection", label, repr(expected), layout)

    cmd("auto", "off")
    cmd("cycle", "on")
    cmd("hotkey", "DoubleShift")
    clear()
    type_keys(HELLO + [SPACE] + GHBDTN + [SPACE] + HELLO)
    type_keys([105] * 6)
    select_left(6)
    if not ibus_only:
        # The test driver has no right to request the selected text.
        expect_selection_denied()
    before = keyboard.injected
    type_keys([42, 42])
    check("in the middle", "hello привет hello", "ru+mac")
    assert keyboard.injected - before == (14 if ibus_only else 12), "unexpected deletions"
    type_keys([42, 42])
    check("cycle", "hello ghbdtn hello", "us")
    type_keys([54, 54])
    check("undo", "hello привет hello", "ru+mac")
    cmd("cycle", "off")
    tap(58)
    wait(lambda: state()["layout"] == "us")
    select_left(6)
    type_keys([42, 42])
    check("target already active", "hello ghbdtn hello", "us")
    select_left(6)
    before = keyboard.injected
    type_keys([106, 42, 42])
    check("deselection", "hello ghbdtn hello", "us")
    assert keyboard.injected == before
    clear()
    type_keys(GHBDTN)
    select_left(3)
    keyboard.stroke(29, 1)
    tap(30)
    keyboard.stroke(29, 0)
    pump(0.06)
    type_keys([42, 42])
    check("Ctrl+A supersedes a shorter selection", "привет", "ru+mac")
    # Double-click the word in the middle of the first line. This uses
    # Mutter's real click tracker and the browser's own word boundaries.
    clear()
    type_keys(HELLO + [SPACE] + GHBDTN + [SPACE] + HELLO)
    select_left(5)
    probe.Move(222, 279)
    pump(0.08)
    for _ in range(2):
        for down in (True, False):
            probe.Click(down)
            keyboard.event(272, int(down))
            pump(0.05)
    type_keys([42, 42])
    check("double-click", "hello привет hello", "ru+mac")
    type_keys([54, 54])
    check("undo double-click", "hello ghbdtn hello", "us")
    clear()
    shift_tap(GHBDTN[0])
    type_keys(GHBDTN[1:])
    drag([540, 480, 250, 150, 100], 279)
    type_keys([42, 42])
    check("mouse drag with capital letter", "Привет", "ru+mac")
    select_left(6)
    before = keyboard.injected
    click((540, 331))
    type_keys([42, 42])
    check("click after selection", "Привет", "ru+mac")
    assert keyboard.injected == before
    clear()
    type_keys([15, 15, 107])  # Tab into the read-only input, then End.
    wait(lambda: text() == "ghbdtn")
    select_left(6)
    before = keyboard.injected
    type_keys([42, 42])
    pump(0.35)
    check("read-only field", "ghbdtn", "us")
    assert keyboard.injected == before
    shift_tap(15)
    shift_tap(15)
    wait(lambda: text() == "")
    cmd("auto", "on")
    cmd("hotkey", "Pause")
    if not ibus_only:
        wait(lambda: menu()["bindings"] == 2)


def check_chromium():
    check_selection()
    type_keys(GHBDTN + [SPACE])
    expect("English to Russian", "привет ", "ru+mac")
    type_keys(HELLO + [SPACE])
    expect("Russian to English", "привет hello ", "us")
    shift_tap(119)
    expect("Shift+Pause", "привет руддщ ", "ru+mac")
    clear()
    cmd("auto", "off")
    wait(lambda: not menu()["active"])
    type_keys(HELLO + [SPACE] + GHBDTN + [SPACE])
    expect("Manual only", "hello ghbdtn ", "us")
    tap(119)
    expect("Pause last word only", "hello привет ", "ru+mac")
    probe.Shot("mixed")
    pump(0.24)
    clear()
    type_keys(GHBDTN)
    expect("Before manual menu", "ghbdtn", "us")
    panel("word")
    expect("Panel last word", "привет", "ru+mac")
    panel("undo")
    expect("Panel undo", "ghbdtn", "us")
    clear()
    cmd("hotkey", "DoubleShift")
    wait(lambda: menu()["bindings"] == 0)
    type_keys(GHBDTN + [42, 42])
    expect("Double left Shift", "привет", "ru+mac")
    type_keys([54, 54])
    expect("Double right Shift", "ghbdtn", "us")
    clear()
    cmd("cycle", "on")
    type_keys(GHBDTN + [58, 58, 42, 42])
    expect("Double Shift after two Caps layout toggles", "привет", "ru+mac")
    type_keys([58, 58, 42, 42])
    expect("Two Caps taps preserve the active word cycle", "ghbdtn", "us")
    clear()
    type_keys(GHBDTN + [58])
    expect("Caps changes only the keyboard layout", "ghbdtn", "ru+mac")
    type_keys([42, 42])
    expect("Correct even when the target layout is already active", "привет", "ru+mac")
    clear()
    type_keys(GHBDTN + [58, 58])
    before = keyboard.injected
    tap(15)  # Tab into the second field of the same window.
    expect("Second text field", "Second field", "us")
    type_keys([42, 42])
    expect("No cross-field correction", "Second field", "us")
    shift_tap(15)
    type_keys([42, 42])
    expect("Returning to the first field keeps the old word forgotten", "ghbdtn", "us")
    assert keyboard.injected == before and "can_word=false" in cmd("status")
    clear()
    type_keys(HELLO + [SPACE] + GHBDTN + [SPACE, SPACE, 42, 42])
    expect("Double left Shift cycles the last word only", "hello привет  ", "ru+mac")
    assert "can_word=true" in cmd("status")
    type_keys([42, 42])
    expect("Double left Shift wraps and keeps both spaces", "hello ghbdtn  ", "us")
    panel("word")
    expect("Panel continues the shortcut cycle", "hello привет  ", "ru+mac")
    panel("word")
    expect("Panel cycles the same word again", "hello ghbdtn  ", "us")
    type_keys([54, 54])
    expect("Double right Shift undoes only the last step", "hello привет  ", "ru+mac")
    clear()
    type_keys(GHBDTN + [42, 42, 42, 42])
    expect("Two quick double Shift gestures wrap to US", "ghbdtn", "us")
    type_keys([54, 54])
    expect("Undo after quick gestures restores the intermediate word", "привет", "ru+mac")
    cmd("cycle", "off")
    cmd("hotkey", "F12")
    wait(lambda: menu()["key"] == "F12" and menu()["bindings"] == 2)
    clear()
    type_keys(GHBDTN + [88])
    expect("F12 manual shortcut", "привет", "ru+mac")
    shift_tap(88)
    expect("Shift+F12 undo", "ghbdtn", "us")
    cmd("hotkey", "Pause")
    cmd("auto", "on")
    clear()
    type_keys(GHBDTN[:3] + [22, 14] + GHBDTN[3:] + [SPACE])
    expect("Backspace inside a word", "привет ", "ru+mac")
    clear()
    shift_tap(34)
    type_keys(GHBDTN[1:])
    shift_tap(2)
    expect("Title case and punctuation", "Привет!", "ru+mac")
    cmd("pause")
    wait(lambda: menu()["bindings"] == 0)
    type_keys([SPACE] + HELLO + [SPACE])
    expect("Paused", "Привет! руддщ ", "ru+mac")
    cmd("resume")
    clear()
    tap(58)
    wait(lambda: ext.Context()[0] == "ru+mac")
    type_keys(HELLO + [SPACE])
    expect("Caps toggle and English", "hello ", "us")
    clear()
    panel("auto")
    assert "auto=false" in cmd("status")
    type_keys(GHBDTN + [SPACE])
    expect("Panel turns automatic correction off", "ghbdtn ", "us")
    panel("auto")
    assert "auto=true" in cmd("status")
    panel("pause")
    assert "paused=true" in cmd("status")
    type_keys(GHBDTN + [SPACE])
    expect("Panel pause", "ghbdtn ghbdtn ", "us")
    panel("pause")
    assert "paused=false" in cmd("status")
    type_keys(GHBDTN + [SPACE])
    expect("Panel resume", "ghbdtn ghbdtn привет ", "ru+mac")
    phrase = GHBDTN + [SPACE, 47, 48, 35, SPACE]
    for hold, gap in [(6, 8), (11, 15), (16, 20), (20, 27), (26, 34), (32, 45), (50, 60)]:
        clear()
        for key in phrase:
            keyboard.stroke(key, 1)
            pump(hold / 1000)
            keyboard.stroke(key, 0)
            pump(gap / 1000)
        expect(f"Two-word phrase, key {hold} ms + gap {gap} ms", "привет мир ", "ru+mac")
    clear()
    type_keys(phrase + [19, 33, 19, SPACE, 38, 20, 37, 33, SPACE])
    expect("Four consecutive words", "привет мир как дела ", "ru+mac")
    probe.Shot("phrase")
    pump(0.2)
    clear()
    type_keys(GHBDTN)
    for code, down in [(SPACE, 1), (47, 1), (SPACE, 0), (47, 0)]:
        keyboard.stroke(code, down)
        pump(0.02)
    type_keys([48, 35, SPACE])
    expect("Next letter before space release", "привет мир ", "ru+mac")
    shift_tap(119)
    expect("Undo after overlapping keys", "ghbdtn vbh ", "us")
    clear()
    type_keys(GHBDTN)
    keyboard.stroke(42, 1)
    tap(2)
    keyboard.stroke(42, 0)
    type_keys([SPACE, SPACE])
    expect("Punctuation and two spaces", "привет!  ", "ru+mac")
    shift_tap(119)
    expect("Undo includes punctuation and spaces", "ghbdtn!  ", "us")
    clear()
    type_keys(GHBDTN + [SPACE, 44, SPACE])
    expect("Short suffix", "привет я ", "ru+mac")
    clear()
    type_keys([44, SPACE, 26, 36, 45, 18, SPACE])
    expect("Short prefix", "я хочу ", "ru+mac")
    shift_tap(119)
    expect("Undo includes the prefix", "z [jxe ", "us")
    clear()
    type_keys(HELLO + [SPACE] + GHBDTN + [SPACE])
    expect("Preserve a valid English prefix", "hello привет ", "ru+mac")
    clear()
    type_keys([46, 50, 32])
    shift_tap(12)
    type_keys(GHBDTN + [SPACE])
    expect("Keep an identifier intact", "cmd_ghbdtn ", "us")
    clear()
    type_keys(GHBDTN + [105, 119])  # Left, Pause
    expect("Manual correction after moving the caret is ignored", "ghbdtn", "us")
    clear()
    type_keys(GHBDTN + [28])  # Enter
    expect("No correction across lines", "ghbdtn\n", "us")
    clear()
    type_keys(GHBDTN)
    click((540, 331))
    tap(119)
    expect("Ordinary click invalidates the previous word", "ghbdtn", "us")


def check_without_extension():
    # Match the two-layout GNOME configuration that uses IBus and a physical
    # group shortcut. Only the test driver can see the independent Shell probe.
    print("IBus engine", subprocess.check_output(["ibus", "engine"], text=True).strip())
    daemon = start_daemon()
    try:
        assert "panel=false" in cmd("status")
        cmd("auto", "on")
        cmd("hotkey", "DoubleShift")
        cmd("cycle", "on")
        chrome = browser(use_panel=False)
        try:
            def check(sequence, expected, layout):
                type_keys(sequence)
                wait(lambda: text() == expected and state()["layout"] == layout)
                pump(0.12)
                assert text() == expected and state()["layout"] == layout, (state(), cmd("status"))
                print("PASS GNOME without extension", repr(expected), layout)

            check(GHBDTN + [58, 58, 42, 42], "привет", "ru+mac")
            check([58, 58, 42, 42], "ghbdtn", "us")
            check([58, 42, 42], "привет", "ru+mac")
            before = keyboard.injected
            check([15, 42, 42], "Second field", "ru+mac")
            shift_tap(15)
            check([42, 42], "привет", "ru+mac")
            assert keyboard.injected == before and "can_word=false" in cmd("status")
            clear()
            check(GHBDTN + [SPACE], "привет ", "ru+mac")
            check([58, 58, 42, 42], "ghbdtn ", "us")
            before = keyboard.injected
            check([28, 42, 42], "ghbdtn \n", "us")
            assert keyboard.injected == before
            check(GHBDTN + [58, 58, 42, 42], "ghbdtn \nпривет", "ru+mac")
            clear()
            type_keys(GHBDTN)
            # Deliver the entire burst to evdev one frame ahead of Mutter.
            # Until then both the initial and the predicted group are US.
            burst = [(code, down) for code in (58, 58, 42, 42) for down in (1, 0)]
            before = keyboard.injected
            for event in burst:
                keyboard.event(*event)
            pump(0.016)
            assert keyboard.injected == before, "sent a switch before Caps Lock settled"
            keys(burst)
            check([], "привет", "ru+mac")
            check_selection()
        finally:
            chrome.terminate()
            chrome.wait(timeout=5)
        cmd("auto", "off")
        cmd("hotkey", "DoubleShift")
        gtk = launch("gtk", ["python3", "/test/gtk_target.py"], GTK_IM_MODULE="wayland", GTK_A11Y="atspi")
        try:
            wait(lambda: text() == "", 5)
            pump(0.25)
            if state()["layout"] != "us":
                tap(58)
                wait(lambda: state()["layout"] == "us")
            type_keys(GHBDTN)
            tap(102)
            keyboard.stroke(42, 1)
            type_keys([106] * 6)
            keyboard.stroke(42, 0)
            pump(0.08)
            type_keys([42, 42])
            wait(lambda: text() == "привет" and state()["layout"] == "ru+mac")
            print("PASS GTK selection without the GNOME extension")
            type_keys([54, 54])
            wait(lambda: text() == "ghbdtn" and state()["layout"] == "us")
            select_left(6)
            type_keys([42, 42])
            wait(lambda: text() == "привет" and state()["layout"] == "ru+mac")
            print("PASS GTK reverse selection without the GNOME extension")
            type_keys([54, 54])
            wait(lambda: text() == "ghbdtn" and state()["layout"] == "us")
            drag_gtk_word()
            type_keys([42, 42])
            wait(lambda: text() == "привет" and state()["layout"] == "ru+mac")
            print("PASS GTK drag with delayed release without the GNOME extension")
            type_keys([54, 54])
            wait(lambda: text() == "ghbdtn" and state()["layout"] == "us")
            tap(15)
            type_keys(GHBDTN + [SPACE])
            wait(lambda: state().get("title") == "protected-ok")
            select_left(7)
            before = keyboard.injected
            type_keys([42, 42])
            pump(0.25)
            assert keyboard.injected == before and state()["title"] == "protected-ok"
            print("PASS GTK hidden selection is not replayed")
            tap(15)
            wait(lambda: state().get("title") == "read-only")
            tap(102)
            keyboard.stroke(42, 1)
            type_keys([106] * 6)
            keyboard.stroke(42, 0)
            pump(0.08)
            before = keyboard.injected
            type_keys([42, 42])
            pump(0.35)
            assert keyboard.injected == before and state()["layout"] == "us"
            print("PASS GTK read-only selection is not replayed")
        finally:
            gtk.terminate()
            gtk.wait(timeout=4)
        cmd("quit")
        assert daemon.wait(timeout=4) == 0
    finally:
        if daemon.poll() is None:
            daemon.terminate()
            daemon.wait(timeout=3)


def start_at_login():
    assert cmd("extension", "--status") == "OK on"
    env = {**os.environ, "LD_PRELOAD": "/test-devices.so"}
    report = subprocess.check_output(["kbd53", "doctor"], env=env, text=True, timeout=5)
    assert "GNOME Shell" in report and "ru+mac" in report and report.count("Hunspell") >= 2
    print("PASS diagnostics detect the virtual keyboard, extension and both dictionaries")
    assert cmd("autostart", "on") == "OK on"
    entry = Path(os.environ["XDG_CONFIG_HOME"]) / "autostart/kbd53.desktop"
    prefix = os.environ["KBD_TEST_PREFIX"]
    expected = entry.read_text()
    entry.write_text(expected.replace(f"{prefix}/bin/kbd53d", "/opt/old-kbd53/bin/kbd53d"))
    setup = subprocess.check_output(["kbd53", "configure"], env=env, text=True, timeout=6)
    assert "Дополнительные права на устройства не требуются" in setup
    assert cmd("extension", "--status") == "OK on"
    print("PASS setup with access already granted")
    assert entry.read_text() == expected
    print("PASS setup repairs the autostart path after moving the installation")
    line = next(line for line in entry.read_text().splitlines() if line.startswith("Exec="))
    exe, *args = shlex.split(line.removeprefix("Exec="))
    assert exe == f"{prefix}/bin/kbd53d" and args == ["--autostart"]
    local_extension = Path(os.environ["XDG_DATA_HOME"]) / "gnome-shell/extensions/kbd53@kbd53.local"
    assert local_extension.exists() == (prefix != "/usr")
    if prefix == "/usr":
        print("PASS system GNOME extension replaces the old portable copy")
    else:
        assert (local_extension / ".kbd53-installed.sha256").is_file()
        print("PASS portable extension tracks its installed files")
    assert cmd("autostart", "off") == "OK off" and not entry.exists()
    daemon = start_daemon(*args)
    assert "panel=true" in cmd("status")
    print("PASS XDG autostart command")
    return daemon


def restart_in_ui():
    ui = launch("restart", ["kbd53-ui"], LD_PRELOAD="/test-devices.so")
    wait(lambda: state().get("wm") == "io.github.kbd53.ui", 5)
    pump(0.6)
    frame = state()
    click((frame["x"] + 449, frame["y"] + 74))
    wait(lambda: "Вручную" in menu()["title"], 5)
    status = cmd("status")
    assert "hotkey=DoubleShift" in status and "auto=false" in status
    assert "cycle_word=true" in status
    assert "can_word=false" in status and "can_undo=false" in status
    print("PASS GUI restart restores preferences with empty history")
    click((frame["x"] + 433, frame["y"] + 609))
    wait(lambda: "Остановлен" in menu()["title"], 5)
    probe.Shot("stopped")
    click((frame["x"] + 449, frame["y"] + 74))
    wait(lambda: "Вручную" in menu()["title"], 5)
    status = cmd("status")
    assert "hotkey=DoubleShift" in status and "auto=false" in status and "cycle_word=true" in status
    print("PASS immediate stop and restart in a single settings window")
    ui.terminate()
    ui.wait(timeout=4)
    assert "paused=false" in cmd("status")
    print("PASS closing settings keeps the service running")
    cmd("quit")
    wait(lambda: "Остановлен" in menu()["title"])


if ibus_only or xwayland:
    os.environ.update(DISPLAY=state()["display"], XAUTHORITY=state()["auth"])

if xwayland:
    daemon = start_daemon()
    try:
        chrome = browser()
        try:
            check_selection()
        finally:
            chrome.terminate()
            chrome.wait(timeout=5)
    finally:
        cmd("quit")
        assert daemon.wait(timeout=4) == 0
    raise SystemExit(0)

if ibus_only:
    check_without_extension()
    raise SystemExit(0)

daemon = start_at_login()
try:
    check_ui()
    check_gtk()
    chrome = browser()
    check_chromium()
    cmd("auto", "off")
    cmd("hotkey", "DoubleShift")
    cmd("cycle", "on")
    cmd("quit")
    assert daemon.wait(timeout=4) == 0
    wait(lambda: menu()["bindings"] == 0 and "Остановлен" in menu()["title"])
    print("PASS panel releases shortcuts on shutdown")
    keys([(29, 1), (30, 1), (30, 0), (29, 0)])  # Select All in the test browser.
    name = "org.kbd53.Daemon"
    assert bus.request_name(name) == dbus.bus.REQUEST_NAME_REPLY_PRIMARY_OWNER
    try:
        pump(0.35)
        expect_selection_denied()
        print("PASS a different process claiming the daemon name cannot read the selection")
    finally:
        bus.release_name(name)
    chrome.terminate()
    chrome.wait(timeout=5)
    restart_in_ui()
    cmd("extension", "--disable")
    wait(lambda: cmd("extension", "--status") == "OK off")
    enabled = subprocess.check_output(["gnome-extensions", "list", "--enabled"], text=True).splitlines()
    assert "probe@kbd53" in enabled and "kbd53@kbd53.local" not in enabled
    assert not (Path(os.environ["XDG_DATA_HOME"]) / "gnome-shell/extensions/kbd53@kbd53.local").exists()
    if os.environ["KBD_TEST_PREFIX"] == "/usr":
        assert Path("/usr/share/gnome-shell/extensions/kbd53@kbd53.local/extension.js").is_file()
    print("PASS disabling kbd53 preserves other extensions and system files")
finally:
    if daemon.poll() is None:
        daemon.terminate()
        daemon.wait(timeout=3)
