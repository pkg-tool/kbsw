"""Type through Mutter in a separate GNOME Shell. Inspect actual GTK and Chromium text."""
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import time
import tomllib

import dbus

from driver import Keyboard, cmd, launch, start_daemon, GHBDTN, HELLO, SPACE

bus = dbus.SessionBus()
base = "/org/gnome/Shell/Extensions/Kbd53"
iface = "org.gnome.Shell.Extensions.Kbd53"
ibus_only = os.getenv("KBD_TEST_IBUS_ONLY") == "1"
xwayland = os.getenv("KBD_TEST_XWAYLAND") == "1"
test_layouts = os.getenv("KBD_TEST_LAYOUTS", "")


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


def switch_layout(layout):
    # The IBus backend uses the virtual keyboard to switch. Keep relaying
    # its events while the client waits for the compositor's confirmation.
    with subprocess.Popen(["kbd53", "switch", str(layout)], stdout=subprocess.PIPE, text=True) as client:
        wait(lambda: client.poll() is not None, timeout=4)
        assert client.returncode == 0 and client.stdout.read().strip() == "OK switched"


def clear(layout=0):
    tap(1)  # Esc clears only our local test page.
    wait(lambda: text() == "")
    switch_layout(layout)
    pump(0.07)


def clear_gtk(layout=0):
    if text() != "":
        keyboard.stroke(29, 1)
        tap(30)
        keyboard.stroke(29, 0)
        tap(14)
        wait(lambda: text() == "")
    switch_layout(layout)


def click(position):
    probe.Move(*position)
    pump(0.14)
    # Keep the original evdev timestamp even when Shell holds the
    # virtual pointer call until it finishes opening the menu.
    pressed = time.time_ns()
    probe.Click(True)
    keyboard.event(272, 1, at_ns=pressed)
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
        assert not ext.OnPanelAt(dbus.UInt64(time.monotonic_ns() // 1000 - 750000))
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
    control(451, 366)  # Clear keeps the test field ready for the next word.
    wait(lambda: "can_undo=false" in cmd("status"))
    probe.Shot("sample-empty")
    pump(0.2)
    type_keys(HELLO + [SPACE])
    wait(lambda: ext.Context()[0] == "us" and "corrections=4 " in cmd("status"))
    type_keys([54, 54])
    wait(lambda: ext.Context()[0] == "ru+mac" and "can_undo=false" in cmd("status"))
    pump(0.4)
    probe.Shot("sample-undo")
    pump(0.2)
    print("PASS fresh test after Clear, correction in the other direction and undo")
    assert ui.poll() is None
    ui.terminate()
    ui.wait(timeout=4)
    cmd("cycle", "off")
    cmd("hotkey", "Pause")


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
    # There is no focused app between windows. Verify both grabs once
    # the editor can accept input, before the first keystroke.
    wait(lambda: menu()["bindings"] == 2)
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
    keyboard.stroke(29, 1)
    tap(30)
    keyboard.stroke(29, 0)
    tap(14)
    wait(lambda: text() == "")
    type_keys(GHBDTN + [SPACE])
    expect("first word after Select All and Backspace", "привет ", "ru+mac")
    shift_tap(119)
    expect("undo after clearing the field restores just the new word", "ghbdtn ", "us")
    cmd("hotkey", "DoubleShift")
    wait(lambda: menu()["bindings"] == 0)
    probe.HoldUndo(True)
    try:
        cmd("hotkey", "Pause")
        assert "word_available=false" in cmd("status")
        wait(lambda: "hint=word-unavailable" in cmd("status") and "недоступна" in menu()["hint"])
        assert ext.Bindings() == (0, 0) and "Pause" not in menu()["correction"]
        clear_gtk()
        before = keyboard.injected
        type_keys(GHBDTN + [119])
        shift_tap(119)
        expect("busy Shift+Pause prevents a partial GNOME grab", "ghbdtn", "us")
        assert keyboard.injected == before and "can_word=false" in cmd("status")
    finally:
        probe.HoldUndo(False)
    cmd("hotkey", "DoubleShift")
    cmd("hotkey", "Pause")
    assert "word_available=true" in cmd("status")
    wait(lambda: ext.Bindings() == (119, 0) and not menu()["hint"])
    cmd("switch", "0")
    pump(0.1)
    tap(15)  # Tab into Gtk.PasswordEntry
    wait(lambda: not ext.Context()[3])
    wait(lambda: "hint=restricted" in cmd("status") and menu()["bindings"] == 0)
    before = keyboard.injected
    type_keys(GHBDTN + [SPACE, 119])
    wait(lambda: state().get("title") == "protected-ok")
    pump(0.25)
    assert keyboard.injected == before and "can_word=false" in cmd("status")
    print("PASS GTK private input leaves test text intact")
    gtk.terminate()
    gtk.wait(timeout=4)
    pump(0.2)


def browser(*, use_panel=True, x11=xwayland):
    # The outer Bubblewrap namespace replaces the browser sandbox in this
    # fixture. No network, host profile or physical devices are mounted.
    chrome = "/opt/chrome/chrome" if Path("/opt/chrome/chrome").exists() else "/opt/chrome/chromium"
    app = launch("chrome", [chrome, "--user-data-dir=/tmp/test-profile", "--password-store=basic",
        "--no-first-run", "--test-type", "--disable-fre", "--disable-gpu",
        "--disable-background-networking", "--disable-component-update", "--disable-sync",
        "--ozone-platform=x11" if x11 else "--ozone-platform=wayland",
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


def check_typing_speed():
    phrase = GHBDTN + [SPACE, 47, 48, 35, SPACE]
    # A shorter space than the previous letter can hide a rolling sequence.
    # The next letter can also arrive sooner than the preceding key gap.
    rhythms = [(h, g, h, g) for h, g in [
        (6, 8), (11, 15), (16, 20), (20, 27), (26, 34), (32, 45), (50, 60), (90, 45),
    ]]
    rhythms += [
        (50, 30, 6, 30), (50, 45, 6, 45), (50, 60, 50, 30),
        (26, 37, 26, 75), (50, 120, 50, 22), (50, 150, 50, 150),
    ]
    for hold, gap, space_hold, space_gap in rhythms:
        clear()
        for key in phrase:
            keyboard.stroke(key, 1)
            pump((space_hold if key == SPACE else hold) / 1000)
            keyboard.stroke(key, 0)
            pump((space_gap if key == SPACE else gap) / 1000)
        wait(lambda: text() == "привет мир " and state()["layout"] == "ru+mac")
        pump(0.1)
        assert text() == "привет мир " and state()["layout"] == "ru+mac"
        print(f"PASS Two-word phrase, key {hold}/{gap} ms, space {space_hold}/{space_gap} ms",
              repr(text()), state()["layout"])
    return phrase


def check_xwayland_delivery():
    # Older GTK IBus clients send direct Backspace and Space events
    # separately from Unicode commits. Check the browser's final text.
    assert ext.ClientIsX11()
    cmd("auto", "off")
    cmd("cycle", "on")
    cmd("hotkey", "DoubleShift")
    clear()
    shift_tap(GHBDTN[0])
    type_keys(GHBDTN[1:] + [SPACE, 47, 48, 35, SPACE])
    wait(lambda: text() == "Ghbdtn vbh ")
    keyboard.stroke(29, 1)
    tap(30)
    keyboard.stroke(29, 0)
    pump(0.08)
    type_keys([42, 42])
    expect("Xwayland selected phrase", "Привет мир ", "ru+mac")
    type_keys([42, 42])
    expect("Xwayland phrase cycle", "Ghbdtn vbh ", "us")
    type_keys([54, 54])
    expect("Xwayland phrase undo", "Привет мир ", "ru+mac")
    cmd("case-key", "f12")
    wait(lambda: menu()["caseKey"] == "F12" and ext.Bindings()[1] == 88)
    select_left(11)
    tap(88)
    expect("Xwayland case", "ПРИВЕТ МИР ", "ru+mac")
    type_keys([54, 54])
    expect("Xwayland case undo", "Привет мир ", "ru+mac")
    cmd("case-key", "off")
    wait(lambda: menu()["bindings"] == 0)
    clear()
    # The repeated phrase fits the character limit but cycling it
    # would exceed the available time including deletion and spaces.
    for key in (GHBDTN + [SPACE, 47, 48, 35, SPACE]) * 11:
        keyboard.stroke(key, 1)
        pump(0.004)
        keyboard.stroke(key, 0)
        pump(0.004)
    original = "ghbdtn vbh " * 11
    wait(lambda: text() == original)
    keyboard.stroke(29, 1)
    tap(30)
    keyboard.stroke(29, 0)
    pump(0.08)
    before = keyboard.injected
    type_keys([42, 42])
    wait(lambda: "hint=shorter-selection" in cmd("status") and "меньше текста" in menu()["hint"])
    assert keyboard.injected == before and text() == original and state()["layout"] == "us"
    tap(47)
    expect("Xwayland keeps the full highlight after declining a long replacement", "v", "us")
    cmd("cycle", "off")
    cmd("auto", "on")
    check_typing_speed()


def check_chromium():
    assert not ext.ClientIsX11()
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
    probe.DelayNextOpen()
    panel("word")
    expect("Panel last word after slow menu open", "привет", "ru+mac")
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
    wait(lambda: "can_undo=true" in cmd("status"))
    type_keys([54, 54])
    expect("Undo after quick gestures restores the intermediate word", "привет", "ru+mac")
    cmd("cycle", "off")
    cmd("hotkey", "F12")
    wait(lambda: menu()["key"] == "F12" and menu()["bindings"] == 2)
    assert "word_available=true" in cmd("status") and not menu()["hint"]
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
    phrase = check_typing_speed()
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


def wait_for_ibus():
    # Shell restarts IBus with XIM when Xwayland starts. Query the same
    # display as the daemon, after the probe has supplied DISPLAY and XAUTHORITY.
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if state()["inputReady"]:
            try:
                engine = subprocess.run(
                    ["ibus", "engine"], text=True, capture_output=True, timeout=2
                )
                if engine.returncode == 0 and engine.stdout.strip().startswith("xkb:us:"):
                    return engine.stdout.strip()
            except subprocess.TimeoutExpired:
                pass
        pump(0.1)
    raise AssertionError(("IBus never confirmed the initial US keyboard", state()))


def check_programmatic_focus():
    # Move focus inside one window without Tab, a click or an app switch.
    # Shell can distinguish two ordinary fields with the same input purpose.
    # Without the extension we can only rely on IBus reporting a type change.
    import gi
    gi.require_version("Gtk", "4.0")
    from gi.repository import GLib, Gtk

    cmd("hotkey", "DoubleShift")
    cmd("cycle", "on")
    window = Gtk.Window()
    fields = Gtk.Box()
    entry = Gtk.Entry()
    other = Gtk.PasswordEntry() if ibus_only else Gtk.Entry()
    fields.append(entry)
    fields.append(other)
    window.set_child(fields)
    previous = keyboard.iterate
    keyboard.iterate = lambda: GLib.MainContext.default().iteration(False)
    try:
        window.present()
        entry.grab_focus()
        wait(lambda: window.is_active() and state()["purpose"] == 0, 5)
        if state()["layout"] != "us":
            tap(58)
            wait(lambda: state()["layout"] == "us")
        type_keys(GHBDTN + [58, 58, 42, 42])
        wait(lambda: entry.get_text() == "привет" and state()["layout"] == "ru+mac")
        wait(lambda: {"can_word=true", "can_undo=true"}.issubset(cmd("status").split()))
        before = keyboard.injected
        if not ibus_only:
            token = ext.Context()[1]
        other.grab_focus()
        if ibus_only:
            wait(lambda: state()["purpose"] == 8)
        else:
            wait(lambda: other.get_delegate().has_focus() and ext.Context()[1] != token)
            assert state()["purpose"] == 0
        wait(lambda: {"can_word=false", "can_undo=false"}.issubset(cmd("status").split()))
        entry.grab_focus_without_selecting()
        wait(lambda: entry.get_delegate().has_focus() and state()["purpose"] == 0)
        type_keys([42, 42, 54, 54])
        pump(0.25)
        assert keyboard.injected == before and state()["layout"] == "ru+mac"
        assert entry.get_text() == "привет" and other.get_text() == ""
        print("PASS silent field change clears the word and undo after double Caps",
              "changed purpose" if ibus_only else "same purpose")
    finally:
        window.destroy()
        keyboard.iterate = previous


def shell_mirrors_xkb():
    shell = bus.get_object("org.gnome.Shell", "/org/gnome/Shell")
    version = shell.Get("org.gnome.Shell", "ShellVersion", dbus_interface=dbus.PROPERTIES_IFACE)
    print("GNOME Shell", version)
    parts = version.strip().split(".")
    major = int(parts[0])
    minor = int(parts[1]) if len(parts) > 1 and parts[1].isdigit() else 0
    return major >= 50 or (major == 49 and minor >= 3) or (major == 48 and minor >= 8)


def check_legacy_ibus():
    # Older Shell releases report the US engine even while typing in Russian.
    # Refuse the backend before interpreting any input with the wrong map.
    wait(lambda: state()["inputReady"], 12)
    assert cmd("extension", "--status") == "OK off"
    before = keyboard.injected
    chrome = browser(use_panel=False)
    try:
        type_keys(GHBDTN)
        wait(lambda: text() == "ghbdtn")
        env = {**os.environ, "LD_PRELOAD": "/test-devices.so", "LANGUAGE": "en"}
        start = subprocess.run(["kbd53d"], env=env, capture_output=True, timeout=6, text=True)
        assert start.returncode == 1 and "IBus" in start.stderr and "kbd53 extension" in start.stderr, start
        assert not (Path(os.environ["XDG_RUNTIME_DIR"]) / "kbd53.sock").exists()
        print("PASS GNOME requires the extension when IBus cannot confirm two XKB sources")
        type_keys([SPACE, 42, 42])
        wait(lambda: text() == "ghbdtn " and state()["layout"] == "us")
        tap(58)
        wait(lambda: state()["layout"] == "ru+mac")
        type_keys(GHBDTN + [SPACE, 42, 42])
        pump(0.35)
        assert text() == "ghbdtn привет " and state()["layout"] == "ru+mac", state()
        assert keyboard.injected == before
        print("PASS startup refusal leaves English and Russian input untouched")
    finally:
        chrome.terminate()
        chrome.wait(timeout=5)
    ui = launch("two-source-setup", ["kbd53-ui"], LD_PRELOAD="/test-devices.so", LANGUAGE="en")
    try:
        wait(lambda: state().get("wm") == "io.github.kbd53.ui", 6)
        pump(0.75)
        probe.Shot("two-source-setup")
        pump(0.25)
        assert cmd("extension", "--status") == "OK off"
    finally:
        ui.terminate()
        ui.wait(timeout=4)


def check_without_extension():
    # Match the two-layout GNOME configuration that uses IBus and a physical
    # group shortcut. Only the test driver can see the independent Shell probe.
    print("IBus engine", wait_for_ibus())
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

            # Mutter has an X focus placeholder even for this native
            # window. A short fix must still be a single atomic write.
            batches = []
            def record(events):
                if len(events) > 1:
                    batches.append([code for code, down in events if down])
                keys(events)
            keyboard.keys = record
            try:
                check(GHBDTN + [58, 58, 42, 42], "привет", "ru+mac")
            finally:
                keyboard.keys = keys
            assert [14] * 6 + GHBDTN in batches, batches
            print("PASS native Wayland keeps a short correction in one write")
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
            # Delay delivery of the virtual toggle too. If Backspace is
            # already waiting in that batch, the switch was never confirmed.
            time.sleep(0.015)
            def relay(events):
                pressed = {code for code, down in events if down}
                assert not {58, 14}.issubset(pressed), "deletion before virtual Caps reached Mutter"
                keys(events)
            keyboard.keys = relay
            try:
                check([], "привет", "ru+mac")
            finally:
                keyboard.keys = keys
            check_typing_speed()
            check_selection()
        finally:
            chrome.terminate()
            chrome.wait(timeout=5)
        # Without the companion, Mutter owns X focus for a native window.
        # Exercise the fallback with a real Xwayland client as well.
        cmd("auto", "off")
        cmd("hotkey", "DoubleShift")
        cmd("cycle", "on")
        chrome = browser(use_panel=False, x11=True)
        try:
            check(GHBDTN + [42, 42], "привет", "ru+mac")
            check([42, 42], "ghbdtn", "us")
            check([54, 54], "привет", "ru+mac")
            cmd("auto", "on")
            check_typing_speed()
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
        check_programmatic_focus()
        cmd("quit")
        assert daemon.wait(timeout=4) == 0
    finally:
        if daemon.poll() is None:
            daemon.terminate()
            daemon.wait(timeout=3)


def check_extension_setup():
    # This profile was running with two sources and the existing Caps shortcut.
    # Adding a third should lead to the extension, without erasing the other two.
    schema = "org.gnome.desktop.input-sources"
    def setting(key):
        return subprocess.check_output(["gsettings", "get", schema, key], text=True)
    options = setting("xkb-options")
    sources = "[('xkb', 'us'), ('xkb', 'de'), ('xkb', 'ru+mac')]"
    subprocess.run(["gsettings", "set", schema, "sources", sources], check=True)
    initial = setting("sources")
    assert "de" in initial and cmd("extension", "--status") == "OK off"
    env = {**os.environ, "LD_PRELOAD": "/test-devices.so", "LANGUAGE": "en"}
    start = subprocess.run(["kbd53d"], env=env, capture_output=True, timeout=6, text=True)
    assert start.returncode == 1 and "kbd53 extension" in start.stderr and "3 input sources" in start.stderr
    print("PASS third source fails safely with an actionable diagnostic without the extension")
    ui = launch("setup", ["kbd53-ui"], LD_PRELOAD="/test-devices.so", LANGUAGE="en")
    try:
        wait(lambda: state().get("wm") == "io.github.kbd53.ui", 6)
        pump(0.75)
        frame = state()
        def control(x, y):
            click((frame["x"] + x, frame["y"] + y))
        def shot(name):
            probe.Shot(name)
            pump(0.25)
        shot("setup")
        control(448, 74)
        shot("extension")
        tap(1)  # Dismiss the explanation without enabling anything.
        pump(0.35)
        assert cmd("extension", "--status") == "OK off"
        assert "kbd53@kbd53.local" not in subprocess.check_output(
            ["gsettings", "get", "org.gnome.shell", "enabled-extensions"], text=True)
        print("PASS opening the GNOME setup explanation does not change settings")
        control(448, 74)
        control(85, 440)
        pump(0.8)
        shot("extension-result")
        enabled = subprocess.check_output(
            ["gsettings", "get", "org.gnome.shell", "enabled-extensions"], text=True)
        assert "probe@kbd53" in enabled and "kbd53@kbd53.local" in enabled, enabled
        def verify_sources():
            current = (setting("sources"), setting("xkb-options"))
            assert (initial, options) == current, (initial, options, current)
        verify_sources()
        print("PASS explicit extension setup preserves other extensions, layouts and the user's shortcut")
        # A second enable now has unchanged files. Both operations must
        # preserve the new source even if Shell cached the older keyfile.
        cmd("extension")
        verify_sources()
        cmd("extension", "--disable")
        verify_sources()
        enabled = subprocess.check_output(
            ["gsettings", "get", "org.gnome.shell", "enabled-extensions"], text=True)
        assert "probe@kbd53" in enabled and "kbd53@kbd53.local" not in enabled, enabled
        print("PASS repeated enable and disable preserve the latest keyboard preferences")
    finally:
        ui.terminate()
        ui.wait(timeout=4)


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
    check_layout_restart(frame)
    ui.terminate()
    ui.wait(timeout=4)
    assert "paused=false" in cmd("status")
    print("PASS closing settings keeps the service running")
    cmd("quit")
    wait(lambda: "Остановлен" in menu()["title"])


def check_layout_restart(frame):
    # Keep the daemon's unique bus name to detect an unexpected restart.
    name = "org.kbd53.Daemon"
    owner = bus.get_name_owner(name)
    power = (frame["x"] + 449, frame["y"] + 74)
    restart = (frame["x"] + 423, frame["y"] + 139)
    assert cmd("layouts") == "OK 0=us,1=ru+mac"
    click(power)
    wait(lambda: "paused=true" in cmd("status"))
    # Change the list while Settings is in the background, then refocus it.
    gtk = launch("restart-gtk", ["python3", "/test/gtk_target.py"], GTK_IM_MODULE="wayland")
    try:
        wait(lambda: text() == "", 5)
        probe.AddGerman()
        wait(lambda: len(ext.LayoutSettings()[0]) == 3, 3)
        wait(lambda: "Сначала снимите паузу" in menu()["hint"])
        stale = subprocess.run(["kbd53", "layouts"], capture_output=True, text=True, timeout=4)
        assert stale.returncode == 1 and stale.stderr.startswith("ERR "), stale
        assert "hint=layouts-changed" in cmd("status")
        probe.Focus(frame["id"])
        wait(lambda: state()["id"] == frame["id"])
    finally:
        gtk.terminate()
        gtk.wait(timeout=4)
    pump(0.6)
    probe.Shot("restart-paused")
    click(restart)
    assert "paused=true" in cmd("status") and bus.get_name_owner(name) == owner
    click(power)
    wait(lambda: "paused=false" in cmd("status"))
    wait(lambda: "Перезапустите службу" in menu()["hint"])
    assert "Нужен перезапуск" in menu()["title"]
    pump(0.5)
    probe.Shot("restart-ready")
    assert bus.get_name_owner(name) == owner
    click(restart)
    wait(lambda: bus.name_has_owner(name) and bus.get_name_owner(name) != owner, 5)
    assert cmd("layouts") == "OK 0=us,1=ru+mac,2=de"
    status = cmd("status")
    assert "hotkey=DoubleShift" in status and "auto=false" in status and "cycle_word=true" in status
    assert "hint=layouts-changed" not in status
    switch_layout(2)
    assert ext.Context()[0] == "de"
    print("PASS Restart stays disabled on pause, preserves settings and activates the new layout")


def reload_config(config_file, body):
    config_file.parent.mkdir(parents=True, exist_ok=True)
    config_file.write_text(body)
    assert cmd("reload") == "OK reloaded"
    pump(0.25)


def check_direct_switches(layouts, samples, probe_keys, clear_fn=clear, label=""):
    for start in range(len(layouts)):
        for target in range(len(layouts)):
            if start == target:
                continue
            clear_fn(start)
            assert ext.Context()[0] == layouts[start], (start, ext.Context())
            switch_layout(target)
            probe_keys()
            expect(f"{label}direct {start} to {target}", samples[target], layouts[target])


def check_three_layouts(layouts, samples, probe_keys):
    config_file = Path(os.environ["XDG_CONFIG_HOME"]) / "kbd53/config.toml"
    cmd("auto", "off")
    cmd("hotkey", "DoubleShift")
    cmd("cycle", "off")
    check_direct_switches(layouts, samples, probe_keys, clear, "Chromium ")
    clear()
    cmd("auto", "on")
    type_keys(GHBDTN + [SPACE])
    expect("auto US to third layout", "привет ", "ru+mac")
    type_keys([54, 54])
    expect("undo auto to third layout", "ghbdtn ", "us")
    cmd("auto", "off")
    cmd("cycle", "off")
    clear()
    type_keys(GHBDTN + [42, 42])
    expect("single word with cycling off", "привет", "ru+mac")
    clear()
    type_keys(GHBDTN)
    select_left(6)
    type_keys([42, 42])
    expect("selection with cycling off stays identical in DE", "ghbdtn", "de")
    clear()
    cmd("cycle", "on")
    shift_tap(21)
    for out, layout in [("Z", "de"), ("Н", "ru+mac"), ("Y", "us")]:
        type_keys([42, 42])
        expect("cycle", out, layout)
    type_keys([54, 54])
    expect("cycle undo", "Н", "ru+mac")
    for hotkey, keys, undo_keys in [
        ("DoubleShift", [42, 42, 42, 42], [54, 54]),
        ("F12", [88, 88], [88]),
        ("Pause", [119, 119], [119]),
    ]:
        clear()
        cmd("hotkey", hotkey)
        wait(lambda: menu()["bindings"] == (0 if hotkey == "DoubleShift" else 2))
        shift_tap(21)
        type_keys(keys)
        expect(f"rapid {hotkey} advances two layouts", "Н", "ru+mac")
        if hotkey == "DoubleShift":
            type_keys(undo_keys)
        else:
            shift_tap(undo_keys[0])
        expect(f"rapid {hotkey} undo restores German", "Z", "de")
    cmd("hotkey", "DoubleShift")
    wait(lambda: menu()["bindings"] == 0)
    clear()
    type_keys(GHBDTN + [58, 58, 58, 42, 42])
    expect("full hardware cycle keeps the word", "ghbdtn", "de")
    type_keys([42, 42])
    expect("next manual step after a hardware cycle", "привет", "ru+mac")
    clear()
    type_keys(GHBDTN)
    select_left(6)
    for out, layout in [("ghbdtn", "de"), ("привет", "ru+mac"), ("ghbdtn", "us")]:
        type_keys([42, 42])
        expect("selection cycle", out, layout)
    type_keys([54, 54])
    expect("selection undo", "привет", "ru+mac")
    try:
        reload_config(
            config_file,
            '[general]\nauto=false\nhotkey="DoubleShift"\ncycle_word=false\n'
            '[layouts]\nmanual=["us","ru+mac"]\n',
        )
        clear()
        type_keys(GHBDTN + [42, 42])
        expect("manual subset word skips DE", "привет", "ru+mac")
        clear()
        type_keys(GHBDTN)
        select_left(6)
        type_keys([42, 42])
        expect("manual subset selection skips DE", "привет", "ru+mac")
        cmd("cycle", "on")
        clear()
        shift_tap(21)
        for out, layout in [("Н", "ru+mac"), ("Y", "us")]:
            type_keys([42, 42])
            expect("manual subset cycle skips DE", out, layout)
        clear(1)
        tap(21)
        expect("system switch to DE stays available", "z", "de")
        reload_config(
            config_file,
            '[general]\nauto=true\nhotkey="DoubleShift"\n'
            '[layouts]\nmanual=["us","de"]\n',
        )
        clear()
        type_keys(GHBDTN + [SPACE])
        expect("auto ignores manual subset", "привет ", "ru+mac")
        clear()
        shift_tap(21)
        switch_layout(2)
        select_left(1)
        before = keyboard.injected
        type_keys([42, 42])
        pump(0.35)
        expect("ambiguous Y selection leaves text intact", "Y", "ru+mac")
        assert keyboard.injected == before
        reload_config(
            config_file,
            '[general]\nauto=false\nhotkey="DoubleShift"\n'
            '[layouts]\nmanual=["us","fr"]\n',
        )
        clear()
        type_keys(GHBDTN)
        before = keyboard.injected
        type_keys([42, 42])
        pump(0.35)
        expect("unavailable manual ID prevents editing", "ghbdtn", "us")
        assert keyboard.injected == before
        clear(1)
        tap(21)
        expect("system switch to DE remains available after missing ID", "z", "de")
    finally:
        config_file.unlink(missing_ok=True)


def check_four_layouts(layouts, samples, probe_keys):
    config_file = Path(os.environ["XDG_CONFIG_HOME"]) / "kbd53/config.toml"
    cmd("auto", "off")
    cmd("hotkey", "DoubleShift")
    cmd("cycle", "off")
    # Distinguish both Russian variants with Shift+7 ('?' vs '.').
    check_direct_switches(layouts, samples, probe_keys, clear, "Chromium ")
    try:
        for pair, layout, out in [
            ("all", "us", "ghbdtn&"),
            ("ru", "us", "ghbdtn&"),
            ("=ru", "ru", "привет?"),
            ("ru+mac", "ru+mac", "привет."),
            ("de", "us", "ghbdtn&"),
        ]:
            clear()
            pairs = "[]" if pair == "all" else f'[["us","{pair}"]]'
            reload_config(
                config_file,
                f'[general]\nauto=true\nhotkey="DoubleShift"\n[layouts]\npairs={pairs}\n',
            )
            type_keys(GHBDTN)
            shift_tap(8)
            pump(0.35)
            expect("Shift+7 with automatic pair " + pair, out, layout)
            if pair == "ru+mac":
                type_keys([54, 54])
                expect("undo auto to fourth variant", "ghbdtn&", "us")
        clear()
        type_keys(GHBDTN + [SPACE])
        pump(0.35)
        expect("pair us/de filters automatic correction", "ghbdtn ", "us")
        type_keys([42, 42])
        expect("manual word ignores automatic pairs", "привет ", "ru")
        cmd("auto", "off")
        cmd("cycle", "on")
        clear()
        type_keys(GHBDTN)
        for dest, word in [(1, "ghbdtn"), (2, "привет"), (3, "привет"), (0, "ghbdtn")]:
            type_keys([42, 42])
            expect("manual cycle across four variants", word, layouts[dest])
        type_keys([54, 54])
        expect("undo returns to fourth variant", "привет", "ru+mac")
    finally:
        config_file.unlink(missing_ok=True)


if ibus_only or xwayland:
    os.environ.update(DISPLAY=state()["display"], XAUTHORITY=state()["auth"])

if (xwayland and Path("/etc/xdg/Xwayland-session.d/10-ibus-x11").is_file()
        and os.access("/usr/libexec/ibus-x11", os.X_OK)
        and not shell_mirrors_xkb()):
    # The headless Shell 46 fixture has no login manager to run the
    # distribution's Xwayland session hooks.
    launch("ibus-x11", ["/usr/libexec/ibus-x11"])
    pump(0.35)


def check_settings():
    wait(lambda: state()["inputReady"], 12)
    config = Path(os.environ["XDG_CONFIG_HOME"]) / "kbd53/config.toml"
    result = subprocess.run(["kbd53-ui", "--check-ui"], capture_output=True, timeout=30, check=True)
    assert b"PASS kbd53-ui rendered all settings pages" in result.stdout
    print("PASS native settings window check without a controls worker")
    ui = launch("ui", ["kbd53-ui"])
    try:
        wait(lambda: state().get("wm") == "io.github.kbd53.ui", 6)
        frame = state()

        def control(x, y):
            click((frame["x"] + x, frame["y"] + y))

        def shot(name):
            pump(0.55)
            probe.Shot(name)
            pump(0.15)

        # Coordinates relative to the 516x632 settings window at 1x.
        shot("main")
        control(471, 449)
        wait(lambda: "language=en lang=en" in cmd("status"))
        wait(lambda: menu()["settings"] == "Settings" and menu()["autoLabel"] == "Auto-correct", 6)
        assert "Fix last word" in menu()["correction"] and "Corrections" in menu()["title"]
        assert tomllib.loads(config.read_text())["general"]["language"] == "en"
        assert "Correct the selection" in subprocess.check_output(["kbd53", "--help"], text=True)
        shot("english")
        control(417, 449)
        wait(lambda: "language=ru lang=ru" in cmd("status"))
        wait(lambda: menu()["settings"] == "Настройки", 6)
        assert "Исправить выделение" in subprocess.check_output(["kbd53", "--help"], text=True)
        control(343, 449)
        wait(lambda: "language=auto lang=ru" in cmd("status"))
        assert "language" not in tomllib.loads(config.read_text()).get("general", {})
        print("PASS language selector updates the Shell menu and CLI and follows the desktop again")
        control(365, 120)
        pump(0.45)
        control(210, 298)
        shot("layouts")
        control(445, 66)
        wait(lambda: config.is_file() and "manual" in config.read_text())
        settings = tomllib.loads(config.read_text())
        assert settings["layouts"] == {"manual": ["us", "ru+mac"], "pairs": [["=us", "=ru+mac"]]}
        print("PASS pick one pair without changing the three system keyboards")
        control(458, 120)
        pump(0.55)
        control(246, 230)
        wait(lambda: "mode=off" in cmd("status"))
        start = keyboard.injected
        type_keys(GHBDTN + [SPACE])
        pump(0.4)
        assert keyboard.injected == start and ext.Context()[0] == "us"
        assert "can_word=false" in cmd("status")
        tap(14)  # Remove only the test separator.
        print("PASS typed rule survives an automatic word boundary verbatim")
        before = config.read_bytes()
        keyboard.stroke(56, 1)  # Alt+F4 with a draft still in the rule field.
        tap(62)
        keyboard.stroke(56, 0)
        shot("confirm-alt")
        assert ui.poll() is None and config.read_bytes() == before
        control(380, 99)  # Stay
        control(261, 261)
        control(44, 148)
        shot("rules")
        control(445, 66)
        wait(lambda: "suggest_exceptions" in config.read_text())
        rules = tomllib.loads(config.read_text())["rules"]
        wait(lambda: "mode=global" in cmd("status"))
        assert rules["suggest_exceptions"] and rules["entries"] == [{"pattern": "ghbdtn"}], rules
        print("PASS Alt+F4, Stay and Save preserve the rule and suggestions setting")
        control(440, 216)
        shot("case")
        control(212, 350)
        wait(lambda: "case_key=F12" in cmd("status") and menu()["caseKey"] == "F12")
        assert ext.Bindings() == (119, 88) and menu()["bindings"] == 3
        print("PASS pick a separate key for selection case")
        control(104, 434)  # Dismiss the case shortcut dialog.
        before = config.read_bytes()
        control(458, 120)  # Open Rules again, then discard a different draft.
        wait(lambda: "mode=off" in cmd("status"))
        control(246, 264)  # The suggestions note adds two lines here.
        type_keys(HELLO)
        control(498, 17)  # Window close button
        shot("confirm-discard")
        assert ui.poll() is None and config.read_bytes() == before
        control(312, 99)  # Discard
        assert ui.wait(timeout=5) == 0
        assert config.read_bytes() == before
        print("PASS closing a draft requires confirmation and leaves saved rules intact")
    finally:
        if ui.poll() is None:
            ui.terminate()
            ui.wait(timeout=5)
    chrome = browser()
    try:
        assert cmd("layouts") == "OK 0=us,1=de,2=ru+mac"
        cmd("hotkey", "DoubleShift")
        clear()
        type_keys(GHBDTN + [SPACE])
        pump(0.4)
        expect("settings applied without restart", "ghbdtn ", "us")
        type_keys([42, 42])
        expect("manual correction skips German and overrides Keep", "привет ", "ru+mac")
        wait(lambda: menu()["caseKey"] == "F12" and ext.Bindings()[1] == 88)
        select_left(7)
        tap(88)
        expect("case preserves the keyboard", "ПРИВЕТ ", "ru+mac")
        type_keys([54, 54])
        expect("case undo", "привет ", "ru+mac")
        tap(88)
        pump(0.3)
        expect("no case command without a fresh selection", "привет ", "ru+mac")
        assert cmd("case-key", "off") == "OK case_key=off"
        wait(lambda: menu()["bindings"] == 0)
        before = config.read_text()
        for count in (1, 2):
            clear()
            type_keys([47, 48, 35, SPACE])
            expect("auto-correct vbh", "мир ", "ru+mac")
            type_keys([54, 54])
            expect("undo automatic correction", "vbh ", "us")
            status = cmd("status")
            assert "vbh" not in status and "мир" not in status
            assert ("offer=0 " in status) == (count == 1)
            assert config.read_text() == before
        review = launch("review", ["kbd53-ui"])
        try:
            wait(lambda: state().get("wm") == "io.github.kbd53.ui", 6)
            frame = state()
            pump(0.7)
            control(451, 120)
            shot("offer")
            control(126, 132)
            shot("review")
            assert config.read_text() == before
            control(116, 155)
            wait(lambda: "offer=0 " in cmd("status") and "vbh" in config.read_text())
            entries = tomllib.loads(config.read_text())["rules"]["entries"]
            assert entries == [{"pattern": "ghbdtn"}, {"pattern": "vbh"}], entries
            print("PASS suggestion saved exactly once after explicit acceptance")
        finally:
            review.terminate()
            review.wait(timeout=5)
        wait(lambda: text() == "vbh ")
        clear()
        type_keys([47, 48, 35, SPACE])
        pump(0.35)
        expect("accepted exception applied immediately", "vbh ", "us")
        # Pick an ID by focusing a GTK window. No input and no window title
        # are needed, and returning does not apply the draft automatically.
        assert cmd("hotkey", "F12") == "OK hotkey=F12"
        prefs = launch("apps", ["kbd53-ui"])
        before = config.read_text()
        def editor(label):
            return launch(label, ["python3", "/test/gtk_target.py"],
                          GTK_IM_MODULE="wayland", GTK_A11Y="atspi")
        try:
            wait(lambda: state().get("wm") == "io.github.kbd53.ui", 6)
            frame = state()
            pump(0.7)
            control(302, 120)
            shot("apps")
            # The system owns layout changes at first. Enabling the option
            # becomes possible only after GNOME gives up per-window mode.
            assert "memory=system" in cmd("status")
            control(44, 297)
            control(445, 66)
            assert config.read_text() == before
            probe.PerWindow(False)
            wait(lambda: "memory=off" in cmd("status"))
            pump(2.2)  # Allow the next settings poll to reflect system ownership.
            control(44, 297)
            shot("remember")
            control(445, 66)
            wait(lambda: "memory=on" in cmd("status") and "mode=global" in cmd("status"))
            assert tomllib.loads(config.read_text())["apps"]["remember_layout"] is True
            probe.PerWindow(True)
            wait(lambda: "memory=system" in cmd("status"))
            control(302, 120)
            wait(lambda: "mode=off" in cmd("status"))
            control(44, 297)
            control(445, 66)
            wait(lambda: "remember_layout" not in config.read_text() and "mode=global" in cmd("status"))
            before = config.read_text()
            print("PASS app layout setting can yield to GNOME and be turned off")
            control(302, 120)
            wait(lambda: "mode=off" in cmd("status"))
            control(106, 127)
            target = editor("pick")
            try:
                wait(lambda: text() == "", 5)
                pump(0.8)
                assert text() == "" and config.read_text() == before
            finally:
                target.terminate()
                target.wait(timeout=4)
            wait(lambda: state().get("wm") == "io.github.kbd53.ui")
            shot("picked")
            control(445, 66)
            wait(lambda: "manual_only" in config.read_text())
            expected = tomllib.loads(before)
            expected["apps"] = {"manual_only": ["org.kbd53.TestInput"]}
            assert tomllib.loads(config.read_text()) == expected
            print("PASS app picker saves the GTK ID after confirmation")
        finally:
            prefs.terminate()
            prefs.wait(timeout=5)
        wait(lambda: text() == "vbh ")
        clear(2)
        type_keys(HELLO + [SPACE])
        expect("global browser auto-correction", "hello ", "us")
        target = editor("manual")
        try:
            wait(lambda: text() == "" and "mode=manual" in cmd("status"), 5)
            wait(lambda: menu()["bindings"] == 2)
            switch_layout(2)
            type_keys(HELLO + [SPACE])
            pump(0.4)
            expect("manual-only app", "руддщ ", "ru+mac")
            tap(88)
            expect("manual-only correction", "hello ", "us")
            shift_tap(88)
            expect("manual-only undo", "руддщ ", "ru+mac")
            assert "F12 delivered" not in Path("/results/manual.log").read_text()
            switch_layout(0)
        finally:
            target.terminate()
            target.wait(timeout=4)
        wait(lambda: text() == "hello " and "mode=global" in cmd("status"))
        assert "can_undo=false" in cmd("status") and "auto=true" in cmd("status")
        original = config.read_text()
        reload_config(config, original.replace("manual_only", "blocklist"))
        target = editor("excluded")
        try:
            wait(lambda: text() == "", 5)
            wait(lambda: menu()["bindings"] == 0)
            assert "mode=off" in cmd("status") and "shortcuts=false" in cmd("status")
            before = keyboard.injected
            tap(88)
            wait(lambda: "F12 delivered" in Path("/results/excluded.log").read_text())
            type_keys(GHBDTN + [SPACE])
            select_left(7)
            tap(88)
            pump(0.3)
            assert keyboard.injected == before and "can_word=false" in cmd("status")
            expect("excluded app owns F12 from its first key", "ghbdtn ", "us")
        finally:
            target.terminate()
            target.wait(timeout=4)
        wait(lambda: text() == "hello " and menu()["bindings"] == 2)
        assert "mode=global" in cmd("status") and "can_word=false" in cmd("status")
        print("PASS re-reserving F12 on exit restores no text history")
        reload_config(config, original)
    finally:
        chrome.terminate()
        chrome.wait(timeout=5)


def check_memory():
    wait(lambda: state()["inputReady"], 12)
    config = Path(os.environ["XDG_CONFIG_HOME"]) / "kbd53/config.toml"
    prefs = '[general]\nauto=false\nhotkey="DoubleShift"\n[apps]\nremember_layout=true\n'
    assert ext.LayoutMemory() == "available"
    reload_config(config, prefs)
    assert "memory=on" in cmd("status")
    chrome = browser()
    gtk = None
    try:
        browser_id = state()["id"]
        switch_layout(1)
        tap(21)
        expect("learn browser layout", "н", "ru+mac")
        gtk = launch("gtk", ["python3", "/test/gtk_target.py"],
                     GTK_IM_MODULE="wayland", GTK_A11Y="atspi")
        wait(lambda: text() == "", 5)
        gtk_id = state()["id"]
        switch_layout(0)
        tap(21)
        expect("learn GTK layout", "y", "us")
        before = keyboard.injected
        for i in range(3):
            probe.Focus(browser_id)
            expect("browser restore", "н" * (i + 1), "ru+mac")
            assert "can_word=false" in cmd("status") and "can_undo=false" in cmd("status")
            tap(21)
            expect("first key in browser", "н" * (i + 2), "ru+mac")
            probe.Focus(gtk_id)
            expect("GTK restore", "y" * (i + 1), "us")
            tap(21)
            expect("first key in GTK", "y" * (i + 2), "us")
        # A physical key arrives in the same round trip as a focus change.
        # The key and the final source must agree even if the request raced.
        probe.Focus(browser_id)
        tap(21)
        pump(0.35)
        typed = text()
        layout = ext.Context()[0]
        assert (typed, layout) in [("ннннy", "us"), ("ннннн", "ru+mac")], (typed, layout)
        print("PASS immediate typing and the final source agree", repr(typed), layout)
        switch_layout(1)
        probe.Focus(gtk_id)
        expect("GTK after a quick switch", "yyyy", "us")
        # An application-switch chord is still down. Do not retry on release.
        keyboard.stroke(42, 1)
        pump(0.05)
        probe.Focus(browser_id)
        wait(lambda: state()["id"] == browser_id)
        pump(0.15)
        keyboard.stroke(42, 0)
        pump(0.2)
        expect("held key cancels restoration", typed, "us")
        switch_layout(1)
        probe.Focus(gtk_id)
        expect("return to GTK", "yyyy", "us")
        probe.Focus(browser_id)
        wait(lambda: state()["id"] == browser_id)
        switch_layout(0)
        pump(0.25)
        expect("explicit switch wins without a retry", typed, "us")
        assert keyboard.injected == before
        probe.PerWindow(True)
        wait(lambda: ext.LayoutMemory() == "system" and "memory=system" in cmd("status"))
        probe.PerWindow(False)
        wait(lambda: ext.LayoutMemory() == "available" and "memory=on" in cmd("status"))
        switch_layout(1)
        probe.Focus(gtk_id)
        pump(0.25)
        expect("system ownership cleared previous app memory", "yyyy", "ru+mac")
        cmd("pause")
        probe.Focus(browser_id)
        pump(0.25)
        expect("no switch during pause", typed, "ru+mac")
        cmd("resume")
        assert keyboard.injected == before
        print("PASS automatic restoration injected no keyboard events")
    finally:
        for target in (gtk, chrome):
            if target and target.poll() is None:
                target.terminate()
                target.wait(timeout=5)


if os.getenv("KBD_TEST_SETTINGS") == "1" or os.getenv("KBD_TEST_MEMORY") == "1":
    if os.getenv("KBD_TEST_MEMORY"):
        os.environ["RUST_LOG"] = "kbd53_app::pipeline=debug"
    daemon = start_daemon()
    try:
        (check_memory if os.getenv("KBD_TEST_MEMORY") else check_settings)()
    finally:
        if daemon.poll() is None:
            cmd("quit")
            assert daemon.wait(timeout=4) == 0
    raise SystemExit(0)

if test_layouts:
    cases = {
        "us,de,ru+mac": (
            ["us", "de", "ru+mac"],
            ["y", "z", "н"],
            lambda: tap(21),
            check_three_layouts,
        ),
        "us,de,ru,ru+mac": (
            ["us", "de", "ru", "ru+mac"],
            ["y&", "z/", "н?", "н."],
            lambda: (tap(21), shift_tap(8)),
            check_four_layouts,
        ),
    }
    if test_layouts not in cases:
        raise SystemExit(f"Unsupported KBD_TEST_LAYOUTS={test_layouts!r}")
    layouts, samples, probe_keys, check = cases[test_layouts]
    daemon = start_daemon()
    try:
        expected = "OK " + ",".join(f"{i}={name}" for i, name in enumerate(layouts))
        assert cmd("layouts") == expected
        # Run direct switches in GTK right after startup before launching Chromium.
        gtk = launch("gtk", ["python3", "/test/gtk_target.py"], GTK_IM_MODULE="wayland", GTK_A11Y="atspi")
        try:
            wait(lambda: text() == "", 5)
            cmd("auto", "off")
            cmd("hotkey", "DoubleShift")
            if not state()["inputReady"]:
                # The first IBus connection can reselect the saved MRU.
                # A word from that period must never become editable later.
                assert not ext.Context()[3]
                tap(21)
                wait(lambda: state()["inputReady"] and ext.Context()[3], 12)
                assert "can_word=false" in cmd("status")
                print("PASS startup waits for the Shell input manager")
            check_direct_switches(layouts, samples, probe_keys, clear_gtk, "GTK ")
        finally:
            gtk.terminate()
            gtk.wait(timeout=4)
        chrome = browser()
        try:
            check(layouts, samples, probe_keys)
        finally:
            chrome.terminate()
            chrome.wait(timeout=5)
    finally:
        if daemon.poll() is None:
            cmd("quit")
            assert daemon.wait(timeout=4) == 0
    raise SystemExit(0)

if xwayland:
    wait(lambda: state()["inputReady"], 12)
    daemon = start_daemon()
    try:
        chrome = browser()
        try:
            check_selection()
            check_xwayland_delivery()
        finally:
            chrome.terminate()
            chrome.wait(timeout=5)
    finally:
        cmd("quit")
        assert daemon.wait(timeout=4) == 0
    raise SystemExit(0)

if ibus_only:
    if shell_mirrors_xkb():
        check_without_extension()
    else:
        check_legacy_ibus()
    check_extension_setup()
    raise SystemExit(0)

daemon = start_at_login()
try:
    wait(lambda: state()["inputReady"], 12)
    check_ui()
    check_gtk()
    if shutil.which("ibus-daemon"):
        check_programmatic_focus()
        cmd("cycle", "off")
        cmd("hotkey", "Pause")
    chrome = browser()
    wait(lambda: menu()["bindings"] == 2)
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
