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

from driver import Keyboard, cmd, launch, session_control, start_daemon, us_keys, GHBDTN, HELLO, SPACE
from accessibility import check_accessibility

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
    # A setup or startup-refusal test may have no daemon yet. A failed
    # status command would hide the actual window and condition that failed.
    socket = Path(os.environ["XDG_RUNTIME_DIR"]) / "kbd53.sock"
    status = cmd("status") if socket.is_socket() else "service stopped"
    raise AssertionError((state(), None if ibus_only else menu(), status))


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


# Locations in the 800×640 client at 1×. Mutter reports the
# decorated frame, including a one-point border and the Wayland title bar.
SETTINGS = {
    "correction": (97, 107), "layouts": (97, 152), "rules": (97, 197),
    "apps": (97, 242), "system": (97, 287), "language": (109, 584),
    "language-auto": (147, 442), "language-de": (147, 477),
    "language-en": (147, 512), "language-ru": (147, 547),
    "power": (714, 40), "restart": (694, 134), "enable-extension": (216, 432),
    "sample": (497, 201), "clear": (734, 201),
    "automatic": (734, 309), "automatic-label": (295, 300),
    "short-words": (734, 361), "short-words-hint": (301, 370),
    "cycle": (734, 413), "cycle-hint": (301, 422),
    "word-key": (718, 516), "word-Pause": (640, 367),
    "word-F12": (640, 403), "word-DoubleShift": (640, 439),
    "word-F12-in-use": (640, 386),  # The conflict note moves this popup up.
    "case-key": (718, 602), "case-Pause": (244, 352),
    "case-F12": (350, 352), "close-case": (562, 429),
    "autostart": (734, 208), "diagnostics": (712, 381), "stop": (705, 443),
    "cancel-stop": (385, 364), "confirm-stop": (513, 364),
    "save": (726, 39), "save-and-leave": (558, 355),
    "stay": (341, 355), "discard": (448, 355), "pair-en-ru": (406, 303),
    "rule": (575, 202), "add-rule": (712, 240), "suggest": (734, 101),
    "rule-with-note": (575, 222), "review": (312, 124), "accept": (317, 147),
    "remember": (734, 248), "pick-app": (673, 106),
}


def control(name):
    frame = state()
    assert frame.get("wm") == "io.github.kbd53.ui", (name, frame)
    x, y = SETTINGS[name]
    click((frame["x"] + 1 + x, frame["y"] + 35 + y))


def shot(name):
    pump(0.55)
    probe.Shot(name)
    pump(0.15)


def pixels(name):
    import gi
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf
    image = GdkPixbuf.Pixbuf.new_from_file("/results/" + name + ".png")
    data = image.get_pixels()

    def rgb(x, y):
        offset = y * image.get_rowstride() + x * image.get_n_channels()
        return data[offset:offset + 3]
    return rgb


def indicator(mode):
    wait(lambda: menu()["mode"] == mode)
    name = "indicator-" + mode
    shot(name)
    read = pixels(name)
    x, y = menu()["icon"]
    mask = tuple(sum(read(x + i, y + j)) > 3 * 140
                 for i in range(-9, 9) for j in range(-9, 9))
    assert 20 < sum(mask) < 180, (mode, x, y, sum(mask))
    return mask


def check_panel_shortcuts(hotkey, *, opened=False):
    keys = {
        "Pause": ("Pause", "Shift+Pause"),
        "F12": ("F12", "Shift+F12"),
        "DoubleShift": ("2× левый Shift", "2× правый Shift"),
        None: ("", ""),
    }[hotkey]
    # The binding signal precedes the asynchronous status refresh.
    wait(lambda: tuple(row["key"] for row in menu()["shortcuts"]) == keys)
    rows = menu()["shortcuts"]
    labels = ("Исправить последнее слово", "Отменить исправление")
    for row, label, key in zip(rows, labels, keys, strict=True):
        assert row["label"] == label and row["key"] == key, row
        assert row["visible"] == bool(key), row
        assert row["name"] == (f"{label}, {key}" if key else label), row
        if opened:
            assert "bounds" in row, row
            label_end, left, right = row["bounds"]
            assert label_end < left < right, row
    if opened:
        assert abs(rows[0]["bounds"][2] - rows[1]["bounds"][2]) <= 1, rows


def panel(action, hotkey=None):
    if not menu()["open"]:
        click(menu()["button"])
    wait(lambda: menu()["open"])
    assert not ext.Context()[3], "Corrections must stop while a Shell menu is open"
    if action in ("word", "undo"):
        assert not ext.OnPanelAt(dbus.UInt64(time.monotonic_ns() // 1000 - 750000))
        wait(lambda: menu()[action + "On"])
        probe.Shot("menu-" + action)
        pump(0.15)
        check_panel_shortcuts(hotkey, opened=True)
    click(menu()[action])
    if menu()["open"]:
        click(menu()["button"])
    wait(lambda: not menu()["open"] and ext.Context()[3])


def check_ui():
    ui = launch("ui", ["kbd53-ui"], LD_PRELOAD="/test-devices.so")
    wait(lambda: state().get("wm") == "io.github.kbd53.ui", 6)
    wait(lambda: menu()["active"] and menu()["bindings"] == 2)
    pump(0.65)
    probe.Shot("ui")
    pump(0.25)
    print("PASS settings and GNOME panel on startup", menu()["title"])
    icons = {indicator("auto")}
    control("power")
    wait(lambda: "paused=true" in cmd("status") and menu()["bindings"] == 0)
    check_panel_shortcuts(None)
    icons.add(indicator("paused"))
    control("power")
    wait(lambda: "paused=false" in cmd("status") and menu()["bindings"] == 2)
    print("PASS settings pause and resume")
    control("automatic-label")
    wait(lambda: not menu()["active"])
    icons.add(indicator("manual"))
    assert len(icons) == 3
    print("PASS panel indicator renders three distinct visible states")
    control("sample")
    type_keys(GHBDTN)
    wait(lambda: {"auto=false", "can_word=true", "corrections=0"}.issubset(cmd("status").split()))
    shot("manual-input")
    control("clear")
    wait(lambda: "can_word=false" in cmd("status").split())
    print("PASS manual test field waits for its key and Clear forgets the pending word")
    config = Path(os.environ["XDG_CONFIG_HOME"]) / "kbd53/config.toml"
    assert "short_words=false" in cmd("status").split()
    control("short-words-hint")
    wait(lambda: {"auto=false", "short_words=true", "cycle_word=false"}.issubset(cmd("status").split()))
    assert tomllib.loads(config.read_text())["general"]["short_words"] is True
    control("automatic")
    wait(lambda: menu()["active"])
    print("PASS changing auto mode updates panel")
    assert "short_words=true" in cmd("status").split()
    control("short-words")
    wait(lambda: {"auto=true", "short_words=false", "cycle_word=false"}.issubset(cmd("status").split()))
    assert "short_words" not in tomllib.loads(config.read_text())["general"]
    print("PASS short words default to off and survive toggling auto-correction")
    control("cycle-hint")
    wait(lambda: "cycle_word=true" in cmd("status"))
    assert "auto=true" in cmd("status")
    control("cycle")
    wait(lambda: "cycle_word=false" in cmd("status"))
    print("PASS settings toggle word cycling independently of auto mode")
    owner = bus.get_name_owner("org.kbd53.Daemon")
    control("system")
    shot("system")
    assert cmd("autostart", "status") == "OK off"
    control("diagnostics")
    shot("diagnostics")
    # The report blocks the switch behind it. The same point must work
    # once the modal is dismissed, regardless of the report's height.
    control("autostart")
    assert cmd("autostart", "status") == "OK off"
    tap(1)
    control("autostart")
    wait(lambda: cmd("autostart", "status") == "OK on")
    control("autostart")
    wait(lambda: cmd("autostart", "status") == "OK off")
    print("PASS enable and disable XDG autostart")
    control("stop")
    shot("cancel-stop")
    control("cancel-stop")
    assert ui.poll() is None and bus.get_name_owner("org.kbd53.Daemon") == owner
    assert "paused=false" in cmd("status")
    print("PASS diagnostics and cancelling Stop keep the same service running")
    control("correction")
    assert "hotkey=Pause" in cmd("status")
    for key, code in (("F12", 88), ("Pause", 119), ("DoubleShift", 0)):
        control("word-key")
        if key == "F12":
            shot("word-menu")
        control("word-" + key)
        wait(lambda: f"hotkey={key} " in cmd("status") and ext.Bindings() == (code, 0)
             and menu()["bindings"] == (2 if code else 0))
        assert "cycle_word=false" in cmd("status") and menu()["active"]
        check_panel_shortcuts(key)
    print("PASS the shortcut menu selects F12, restores Pause and selects double Left Shift")
    control("cycle")
    wait(lambda: "cycle_word=true" in cmd("status"))
    probe.Shot("cycle")
    pump(0.2)
    print("PASS choose Double Shift and enable cycling in settings")
    control("short-words")
    wait(lambda: "short_words=true" in cmd("status").split())
    control("sample")
    wait(lambda: "example=ru" in cmd("status").split())
    before = keyboard.injected
    type_keys([48, SPACE])
    pump(0.25)
    assert keyboard.injected == before and ext.Context()[0] == "us"
    type_keys(GHBDTN + [SPACE])
    wait(lambda: ext.Context()[0] == "ru+mac" and "corrections=1 " in cmd("status"))
    wait(lambda: keyboard.injected - before == 9 * 4)
    shot("short-sample")
    print("PASS empty settings field waits for the full word and corrects all nine characters")
    before = keyboard.injected
    type_keys([42, 42])
    wait(lambda: ext.Context()[0] == "us" and "corrections=2 " in cmd("status"))
    wait(lambda: keyboard.injected - before == 7 * 4)
    type_keys([42, 42])
    wait(lambda: ext.Context()[0] == "ru+mac" and "corrections=3 " in cmd("status"))
    print("PASS settings shortcut cycles the test field after auto correction")
    pump(0.45)
    probe.Shot("sample")
    pump(0.2)
    print("PASS settings test field")
    control("clear")  # Keep the test field ready for the next word.
    wait(lambda: {"can_undo=false", "example=en"}.issubset(cmd("status").split()))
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
    cmd("short-words", "off")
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
    cmd("short-words", "on")
    type_keys([48, SPACE] + GHBDTN + [SPACE])
    expect("GTK confirms the beginning of a field", "и привет ", "ru+mac")
    shift_tap(119)
    expect("GTK restores the original phrase", "b ghbdtn ", "us")
    cmd("short-words", "off")
    clear_gtk()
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
        check_panel_shortcuts(None)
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
    check_panel_shortcuts("Pause")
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
    now = time.monotonic_ns() // 1000
    for read, args in [
            (ext.Selection, (token, dbus.UInt64(now - 20000), dbus.UInt64(now), False)),
            (ext.TypingMatches, (token, dbus.UInt32(9), dbus.UInt32(7), True, dbus.UInt64(now)))]:
        try:
            read(*args)
        except dbus.DBusException as error:
            assert error.get_dbus_name() == iface + ".Unavailable", error
        else:
            raise AssertionError("field information exposed to another D-Bus client")


def browser_first_line():
    # Chrome for Testing can insert a banner above the document. Locate
    # the textarea's top border in entry.html after the browser has settled.
    shot("browser-field")
    read = pixels("browser-field")
    border = bytes.fromhex("6378bf")
    for y in range(840):
        if all(read(x, y) == border for x in (350, 500, 650)):
            # Border, padding and half of the first line at 32 px.
            return y + 40
    raise AssertionError("Missing textarea border in /results/browser-field.png")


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
    first_line = browser_first_line()
    probe.Move(222, first_line)
    pump(0.08)
    for _ in range(2):
        for down in (True, False):
            stamp = time.time_ns()
            probe.Click(down)
            keyboard.event(272, int(down), at_ns=stamp)
            pump(0.05)
    type_keys([42, 42])
    check("double-click", "hello привет hello", "ru+mac")
    type_keys([54, 54])
    check("undo double-click", "hello ghbdtn hello", "us")
    clear()
    shift_tap(GHBDTN[0])
    type_keys(GHBDTN[1:])
    drag([540, 480, 250, 150, 100], first_line)
    type_keys([42, 42])
    check("mouse drag with capital letter", "Привет", "ru+mac")
    select_left(6)
    before = keyboard.injected
    click((540, 400))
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
        (50, 150, 50, 55), (50, 180, 50, 25),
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
    cmd("short-words", "on")
    clear()
    type_keys([17, 18, 102, 107, 48, SPACE] + GHBDTN + [SPACE])
    expect("Xwayland preserves web without a caret offset", "web привет ", "ru+mac")
    clear()
    type_keys(GHBDTN + [SPACE, 48, SPACE, 47, 48, 35, SPACE])
    expect("Xwayland joins two confirmed words", "привет и мир ", "ru+mac")
    cmd("short-words", "off")
    check_typing_speed()


def check_short_words():
    assert "short_words=false" in cmd("status").split()
    b = [48, SPACE]
    hello = GHBDTN + [SPACE]
    world = [47, 48, 35, SPACE]
    clear()
    type_keys(b + hello)
    expect("Leave b alone by default", "b привет ", "ru+mac")
    clear()
    type_keys([16, 22, 23, 102, 107, 44, SPACE] + hello)
    expect("Navigation does not split quiz", "quiz привет ", "ru+mac")
    assert cmd("short-words", "on") == "OK short_words=true"
    try:
        clear()
        type_keys(b)
        pump(0.3)
        expect("A space alone cannot switch the layout", "b ", "us")
        type_keys(hello)
        expect("A confirmed following word includes b", "и привет ", "ru+mac")
        shift_tap(119)
        expect("Undo restores both words and both spaces", "b ghbdtn ", "us")
        for typed, result in [
                ("f rfr ", "а как "), ("d vbht ", "в мире "), ("c nj,jq ", "с тобой "),
                ("r ljve ", "к дому "), ("j vbht ", "о мире "), ("e vtyz ", "у меня "),
                ("b z yt [jxe ", "и я не хочу "), ("b d vbh ", "и в мир ")]:
            clear()
            type_keys(us_keys(typed))
            expect("Short word with packaged dictionaries", result, "ru+mac")
        clear()
        type_keys(hello + b + world)
        expect("Fast typing with two confirming words", "привет и мир ", "ru+mac")
        shift_tap(119)
        expect("One undo restores all three words", "ghbdtn b vbh ", "us")
        clear()
        type_keys(hello + b)
        pump(0.3)
        expect("Never predict the following word", "ghbdtn b ", "us")
        tap(119)
        expect("Manual shortcut can still correct b", "ghbdtn и ", "ru+mac")
        clear()
        type_keys([25, 38, 30, 49, SPACE])  # plan
        shift_tap(44)
        type_keys([SPACE] + hello)
        expect("A letter after an English word can be a label", "plan Z привет ", "ru+mac")
        for key, prefix in [(65, "job "), (66, "h ")]:
            clear()
            type_keys([key] + b)
            wait(lambda: text() == prefix)
            type_keys(hello)
            expect("Preserve a change made by the editor", prefix + "привет ", "ru+mac")
        clear()
        type_keys([66] + hello + b + world)
        expect("A changed connector protects the earlier word", "ghbdtn h мир ", "ru+mac")
        for trigger, value in [(tap, "ok "), (shift_tap, "b planet ")]:
            clear()
            before = keyboard.injected
            trigger(67)  # Simulate the editor changing the text on the final Space.
            type_keys(b + hello)
            pump(0.55)
            expect("A replaced final word cancels the entire edit", value, "us")
            assert keyboard.injected == before and "can_undo=false" in cmd("status").split()
        for before, after in [
                ([17, 18, 102, 107] + b, "web "),  # we, Home, End, b
                ([25, 32, 102, 107, 33, SPACE], "pdf "),
                (b + [SPACE], "b  "),
                (b + [28], "b \n"),
                (b + [102, 107], "b ")]:
            clear()
            type_keys(before + hello)
            expect("Respect separators and navigation", after + "привет ", "ru+mac")
        clear()
        type_keys(b)
        cmd("auto", "off")
        cmd("auto", "on")
        type_keys(hello)
        expect("Enabling auto does not reuse an earlier prefix", "b привет ", "ru+mac")
    finally:
        assert cmd("short-words", "off") == "OK short_words=false"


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
    panel("word", "Pause")
    expect("Panel last word after slow menu open", "привет", "ru+mac")
    panel("undo", "Pause")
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
    panel("word", "DoubleShift")
    expect("Panel continues the shortcut cycle", "hello привет  ", "ru+mac")
    panel("word", "DoubleShift")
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
    check_short_words()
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
    click((540, 400))
    tap(119)
    expect("Ordinary click invalidates the previous word", "ghbdtn", "us")


def check_login_changes():
    from driver import check_login_peer, type_with_keyboard_closed, wait_keyboard_access

    login = session_control()
    profile = Path(os.environ["XDG_CONFIG_HOME"]) / "kbd53/config.toml"
    previous = profile.read_text()
    try:
        reload_config(profile, '[general]\nauto=true\nhotkey="DoubleShift"\n'
                      '[rules]\nsuggest_exceptions=true\n')
        wait(lambda: menu()["bindings"] == 0)
        for count in (1, 2):
            clear()
            type_keys(us_keys("vbh "))
            expect("trigger local rule suggestion", "мир ", "ru+mac")
            type_keys([54, 54])
            expect("undo automatic correction", "vbh ", "us")
            assert ("offer=0 " in cmd("status")) == (count == 1)
        for prop in ("LockedHint", "Active", "Remote", "PreparingForSleep", "SecondLogin"):
            clear()
            type_keys(GHBDTN)
            keyboard.wait_status("can_word=true")
            if prop == "SecondLogin":
                check_login_peer(login, second=False)
                keyboard.wait_status("can_word=true")
            login.Pulse(prop)
            keyboard.wait_status("blocked=false", "can_word=false", "can_undo=false", "offer=0")
            wait_keyboard_access(daemon, keyboard, True)
            before = keyboard.injected
            type_keys([42, 42])
            expect(f"brief {prop} expires the word in the same editor", "ghbdtn", "us")
            assert keyboard.injected == before

            clear()
            type_keys(GHBDTN + [SPACE])
            expect("fresh input after reactivation", "привет ", "ru+mac")
            keyboard.wait_status("can_undo=true")
            login.Pulse(prop)
            keyboard.wait_status("blocked=false", "can_undo=false")
            wait_keyboard_access(daemon, keyboard, True)
            before = keyboard.injected
            type_keys([54, 54])
            expect(f"brief {prop} expires undo", "привет ", "ru+mac")
            assert keyboard.injected == before

            clear()
            login.Change(prop, prop != "Active")
            try:
                keyboard.wait_status("blocked=true", "can_word=false", "can_undo=false")
                if prop == "SecondLogin":
                    check_login_peer(login, second=True)
                before = keyboard.injected
                type_with_keyboard_closed(daemon, keyboard, GHBDTN + [SPACE, 42, 42])
                expect(f"{prop} blocks auto and manual edits", "ghbdtn ", "us")
                assert keyboard.injected == before
            finally:
                login.Change(prop, prop == "Active")
            keyboard.wait_status("blocked=false", "can_word=false", "can_undo=false")
            wait_keyboard_access(daemon, keyboard, True)
            type_keys([42, 42])
            expect(f"no retained input after {prop}", "ghbdtn ", "us")
            assert keyboard.injected == before
            print(f"PASS {prop} closes evdev, leaves every key unread and reopens cleanly")
        clear()
        type_keys(GHBDTN + [SPACE])
        expect("fresh input after the second login closes", "привет ", "ru+mac")
    finally:
        reload_config(profile, previous)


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
            cmd("short-words", "on")
            clear()
            check([17, 18, 102, 107, 48, SPACE] + GHBDTN + [SPACE], "web привет ", "ru+mac")
            clear()
            tap(45)  # x
            keyboard.stroke(29, 1)
            tap(30)
            keyboard.stroke(29, 0)
            tap(14)
            wait(lambda: text() == "")
            check([48, SPACE] + GHBDTN + [SPACE], "и привет ", "ru+mac")
            check([54, 54], "b ghbdtn ", "us")
            cmd("short-words", "off")
            print("PASS IBus can start a short phrase after Select All and Backspace")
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
        shot("setup")
        control("power")
        shot("extension")
        tap(1)  # Dismiss the explanation without enabling anything.
        pump(0.35)
        assert cmd("extension", "--status") == "OK off"
        assert "kbd53@kbd53.local" not in subprocess.check_output(
            ["gsettings", "get", "org.gnome.shell", "enabled-extensions"], text=True)
        print("PASS opening the GNOME setup explanation does not change settings")
        control("power")
        control("enable-extension")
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
    control("power")
    wait(lambda: "Вручную" in menu()["title"], 5)
    status = cmd("status")
    assert "hotkey=DoubleShift" in status and "auto=false" in status
    assert "cycle_word=true" in status
    assert "can_word=false" in status and "can_undo=false" in status
    print("PASS GUI restart restores preferences with empty history")
    control("system")
    control("stop")
    control("confirm-stop")
    wait(lambda: "Остановлен" in menu()["title"], 5)
    probe.Shot("stopped")
    control("power")
    wait(lambda: "Вручную" in menu()["title"], 5)
    status = cmd("status")
    assert "hotkey=DoubleShift" in status and "auto=false" in status and "cycle_word=true" in status
    print("PASS immediate stop and restart in a single settings window")
    check_layout_restart()
    ui.terminate()
    ui.wait(timeout=4)
    assert "paused=false" in cmd("status")
    print("PASS closing settings keeps the service running")
    cmd("quit")
    wait(lambda: "Остановлен" in menu()["title"])


def check_layout_restart():
    # Keep the daemon's unique bus name to detect an unexpected restart.
    name = "org.kbd53.Daemon"
    owner = bus.get_name_owner(name)
    frame = state()
    assert cmd("layouts") == "OK 0=us,1=ru+mac"
    control("power")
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
    control("restart")
    assert "paused=true" in cmd("status") and bus.get_name_owner(name) == owner
    control("power")
    wait(lambda: "paused=false" in cmd("status"))
    wait(lambda: "Перезапустите службу" in menu()["hint"])
    assert "Нужен перезапуск" in menu()["title"]
    pump(0.5)
    probe.Shot("restart-ready")
    assert bus.get_name_owner(name) == owner
    control("restart")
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


def check_layout_only_undo(config_file):
    previous = config_file.read_text()
    try:
        clear(1)
        before = keyboard.injected
        type_keys(us_keys("also "))
        expect("a shared spelling keeps German active", "also ", "de")
        tap(21)
        expect("the next physical key still types German Z", "also z", "de")
        assert keyboard.injected == before
        for prefs, source, value, target, original, probe_letter in [
            ('[[rules.entries]]\npattern="also"\ntarget="us"\n', 1, "also ", "us", "de", "z"),
            ('[detection]\nallow_retype=false\n', 0, "ghbdtn ", "ru+mac", "us", "y"),
        ]:
            reload_config(config_file, '[general]\nauto=true\nhotkey="DoubleShift"\n'
                          'cycle_word=false\n' + prefs)
            clear(source)
            before = keyboard.injected
            type_keys(us_keys(value))
            expect("intentional layout change without rewriting", value, target)
            keyboard.wait_status("can_undo=true")
            type_keys([54, 54])
            expect("undo restores the layout with cycling off", value, original)
            keyboard.wait_status("can_undo=false")
            type_keys([54, 54])
            tap(21)
            expect("second undo is inert", value + probe_letter, original)
            assert keyboard.injected == before
    finally:
        reload_config(config_file, previous)


def check_three_layouts(layouts, samples, probe_keys):
    config_file = Path(os.environ["XDG_CONFIG_HOME"]) / "kbd53/config.toml"
    cmd("auto", "off")
    cmd("hotkey", "DoubleShift")
    cmd("cycle", "off")
    check_direct_switches(layouts, samples, probe_keys, clear, "Chromium ")
    clear()
    cmd("auto", "on")
    check_layout_only_undo(config_file)
    clear()
    type_keys(GHBDTN + [SPACE])
    expect("auto US to third layout", "привет ", "ru+mac")
    type_keys([54, 54])
    expect("undo auto to third layout", "ghbdtn ", "us")
    cmd("short-words", "on")
    clear()
    type_keys([48, SPACE] + GHBDTN + [SPACE])
    expect("Short word and dictionary match in the third layout", "и привет ", "ru+mac")
    type_keys([54, 54])
    expect("Undo the third-layout phrase", "b ghbdtn ", "us")
    cmd("short-words", "off")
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
            cmd("short-words", "on")
            clear()
            type_keys([48, SPACE] + GHBDTN + [SPACE])
            pump(0.35)
            if pair == "de":
                expect("Excluded Russian layouts cannot authorize a short word", "b ghbdtn ", "us")
            else:
                target = "ru+mac" if pair == "ru+mac" else "ru"
                expect("Short phrase with automatic pair " + pair, "и привет ", target)
            cmd("short-words", "off")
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


def check_appearance(language):
    """Only called in the private session created by scripts/test-desktop.sh."""
    portal = "org.freedesktop.portal.Desktop"
    path = "/org/freedesktop/portal/desktop"
    interface = "org.freedesktop.portal.Settings"
    namespace = "org.freedesktop.appearance"
    key = "color-scheme"
    desktop = "org.gnome.desktop.interface"
    # Minimal test images need not include a desktop portal.
    stub = not bus.name_has_owner(portal)
    if stub:
        assert bus.request_name(portal) == dbus.bus.REQUEST_NAME_REPLY_PRIMARY_OWNER
    else:
        settings = dbus.Interface(bus.get_object(portal, path), interface)
        original = subprocess.check_output(["gsettings", "get", desktop, key], text=True).strip()

    try:
        window = state()
        for theme, value in (("light", 2), ("dark", 1)):
            if stub:
                change = dbus.lowlevel.SignalMessage(path, interface, "SettingChanged")
                change.append(namespace, key, dbus.UInt32(value), signature="ssv")
                bus.send_message(change)
                bus.flush()
            else:
                subprocess.run(["gsettings", "set", desktop, key, "prefer-" + theme], check=True)
                wait(lambda: settings.ReadAll([namespace])[namespace][key] == value, 4)
            name = theme + "-" + language
            shot(name)
            if language == "en":
                shot("settings-" + theme)
            assert window["id"] == state()["id"]
            read = pixels(name)
            for y in (16, 445):  # Blank parts of the title bar and sidebar.
                pixel = read(window["x"] + 75, window["y"] + y)
                assert (sum(pixel) > 3 * 150) == (theme == "light"), (theme, y, pixel)
    finally:
        if stub:
            bus.release_name(portal)
        else:
            subprocess.run(["gsettings", "set", desktop, key, original], check=True)
    print("PASS title bar and settings follow light and dark changes in the same window",
          "(portal fixture)" if stub else "(desktop portal)")


def check_settings():
    wait(lambda: state()["inputReady"], 12)
    config = Path(os.environ["XDG_CONFIG_HOME"]) / "kbd53/config.toml"
    result = subprocess.run(["kbd53-ui", "--check-ui"], capture_output=True, timeout=30, check=True)
    for code in ("ru", "de", "en"):
        assert f"PASS kbd53-ui rendered all settings pages ({code})".encode() in result.stdout
    print("PASS native settings window check without a controls worker")
    ui = launch("ui", ["kbd53-ui"])
    try:
        wait(lambda: state().get("wm") == "io.github.kbd53.ui", 6)

        def wait_language(code):
            # The panel and the window have independent refresh intervals.
            title = {"de": "kbd53-Einstellungen", "en": "kbd53 Settings", "ru": "Настройки kbd53"}[code]
            wait(lambda: state().get("title") == title, 5)

        shot("main")
        check_appearance("ru")
        check_accessibility(bus, ui, wait)

        def choose(preference, effective, settings, automatic, help_text):
            control("language")
            if preference == "ru":
                shot("language-open")
            control("language-" + preference)
            wait(lambda: f"language={preference} lang={effective}" in cmd("status"), 4)
            assert "system_lang=ru" in cmd("status")
            wait(lambda: menu()["settings"] == settings and menu()["autoLabel"] == automatic, 6)
            wait_language(effective)
            saved = tomllib.loads(config.read_text()).get("general", {}).get("language")
            assert saved == (None if preference == "auto" else preference)
            assert help_text in subprocess.check_output(["kbd53", "--help"], text=True)
            shot("language-" + preference)

        choose("ru", "ru", "Настройки", "Автоисправление", "Исправить выделение")
        cmd("pause")
        choose("de", "de", "Einstellungen", "Autokorrektur", "Markierung oder letztes Wort")
        assert "paused=true" in cmd("status") and "Pausiert" in menu()["title"]
        control("power")  # Fortsetzen
        wait(lambda: "paused=false" in cmd("status") and "Pausiert" not in menu()["title"], 6)
        shot("active-de")
        assert "Letztes Wort korrigieren" in menu()["correction"] and "Korrekturen" in menu()["title"]
        tap(1)
        check_appearance("de")
        wait_language("de")
        choose("en", "en", "Settings", "Auto-correct", "Correct the selection")
        assert "Fix last word" in menu()["correction"] and "Corrections" in menu()["title"]
        tap(1)  # Clear focus. Appearance must follow the desktop even with an explicit language.
        check_appearance("en")
        wait_language("en")
        assert "language=en lang=en" in cmd("status")
        choose("auto", "ru", "Настройки", "Автоисправление", "Исправить выделение")
        print("PASS language selector updates the Shell menu and CLI and follows the desktop again")
        print("PASS changing the language while paused keeps corrections paused")
        before = config.read_bytes()
        control("layouts")
        pump(0.45)
        control("pair-en-ru")
        shot("layouts")
        control("rules")
        shot("save-layouts")
        assert ui.poll() is None and config.read_bytes() == before
        control("save-and-leave")
        wait(lambda: config.is_file() and "manual" in config.read_text())
        settings = tomllib.loads(config.read_text())
        assert settings["layouts"] == {"manual": ["us", "ru+mac"], "pairs": [["=us", "=ru+mac"]]}
        print("PASS pick one pair without changing the three system keyboards")
        # Saving from the confirmation should finish the requested navigation.
        pump(0.55)
        wait(lambda: "mode=off" in cmd("status"))
        control("rule")
        start = keyboard.injected
        type_keys(GHBDTN + [SPACE])
        pump(0.4)
        assert keyboard.injected == start and ext.Context()[0] == "us"
        assert "can_word=false" in cmd("status")
        select_left(2)  # Select "n " in the unsaved rule.
        print("PASS typed rule survives an automatic word boundary verbatim")
        assert cmd("language", "de") == "OK language=de"
        wait(lambda: menu()["settings"] == "Einstellungen", 6)
        wait_language("de")
        shot("draft-de")
        # Replacing the selection with "n" must produce exactly "ghbdtn".
        # The saved rule below checks the caret and selection survived.
        tap(GHBDTN[-1])
        assert cmd("language", "auto") == "OK language=auto"
        wait(lambda: menu()["settings"] == "Настройки", 6)
        wait_language("ru")
        before = config.read_bytes()
        keyboard.stroke(56, 1)  # Alt+F4 with a draft still in the rule field.
        tap(62)
        keyboard.stroke(56, 0)
        shot("confirm-alt")
        assert ui.poll() is None and config.read_bytes() == before
        assert cmd("language", "de") == "OK language=de"
        wait(lambda: menu()["settings"] == "Einstellungen", 6)
        wait_language("de")
        shot("confirm-alt-de")
        assert cmd("language", "auto") == "OK language=auto"
        wait(lambda: menu()["settings"] == "Настройки", 6)
        wait_language("ru")
        assert ui.poll() is None and config.read_bytes() == before
        control("stay")
        control("correction")
        shot("leave-rules")
        assert "mode=off" in cmd("status") and config.read_bytes() == before
        control("stay")
        control("add-rule")
        control("suggest")
        shot("rules")
        control("save")
        wait(lambda: "suggest_exceptions" in config.read_text())
        rules = tomllib.loads(config.read_text())["rules"]
        wait(lambda: "mode=global" in cmd("status"))
        assert rules["suggest_exceptions"] and rules["entries"] == [{"pattern": "ghbdtn"}], rules
        print("PASS language changes preserve an editor selection and the discard confirmation")
        print("PASS Alt+F4, Stay and Save preserve the rule and suggestions setting")
        before = config.read_bytes()
        control("case-key")
        shot("case")
        control("case-Pause")  # Reserved by the word action.
        assert {"hotkey=Pause", "case_key=off"}.issubset(cmd("status").split())
        assert ext.Bindings() == (119, 0) and config.read_bytes() == before
        control("case-F12")
        wait(lambda: "case_key=F12" in cmd("status") and menu()["caseKey"] == "F12")
        assert ext.Bindings() == (119, 88) and menu()["bindings"] == 3
        print("PASS pick a separate key for selection case")
        control("close-case")
        before = config.read_bytes()
        control("word-key")
        shot("word-conflict")
        control("word-F12-in-use")
        tap(1)
        assert {"hotkey=Pause", "case_key=F12"}.issubset(cmd("status").split())
        assert ext.Bindings() == (119, 88) and config.read_bytes() == before
        print("PASS each shortcut picker protects the other action's key")
        control("rules")
        wait(lambda: "mode=off" in cmd("status"))
        control("rule-with-note")
        type_keys(HELLO)
        control("system")
        shot("discard-navigation")
        assert "mode=off" in cmd("status") and config.read_bytes() == before
        control("discard")
        wait(lambda: "mode=global" in cmd("status"))
        assert ui.poll() is None and config.read_bytes() == before
        print("PASS switching pages can save, keep or discard a draft")
        control("rules")
        wait(lambda: "mode=off" in cmd("status"))
        control("rule-with-note")
        type_keys(HELLO)
        frame = state()
        click((frame["x"] + 782, frame["y"] + 17))  # Close in the title bar.
        shot("confirm-discard")
        assert ui.poll() is None and config.read_bytes() == before
        control("discard")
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
        assert cmd("language", "de") == "OK language=de"
        assert "can_word=true" in cmd("status") and ext.Context()[0] == "us"
        type_keys([42, 42])
        expect("manual correction skips German and overrides Keep", "привет ", "ru+mac")
        assert cmd("language", "en") == "OK language=en"
        assert "can_undo=true" in cmd("status") and ext.Context()[0] == "ru+mac"
        wait(lambda: menu()["caseKey"] == "F12" and ext.Bindings()[1] == 88)
        select_left(7)
        tap(88)
        expect("case preserves the keyboard", "ПРИВЕТ ", "ru+mac")
        assert cmd("language", "auto") == "OK language=auto"
        type_keys([54, 54])
        expect("case undo", "привет ", "ru+mac")
        print("PASS UI language changes preserve the last word, keyboard and undo")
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
            pump(0.7)
            control("rules")
            shot("offer")
            control("review")
            shot("review")
            assert cmd("language", "de") == "OK language=de"
            wait(lambda: "Vorschlag" in menu()["settings"], 6)
            wait_language("de")
            shot("review-de")
            assert "offer=0 " not in cmd("status")
            assert cmd("language", "auto") == "OK language=auto"
            wait(lambda: "Настройки" in menu()["settings"], 6)
            wait_language("ru")
            assert config.read_text() == before
            control("accept")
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
            pump(0.7)
            control("apps")
            shot("apps")
            # The system owns layout changes at first. Enabling the option
            # becomes possible only after GNOME gives up per-window mode.
            assert "memory=system" in cmd("status")
            control("remember")
            control("save")
            assert config.read_text() == before
            probe.PerWindow(False)
            wait(lambda: "memory=off" in cmd("status"))
            pump(2.2)  # Allow the next settings poll to reflect system ownership.
            control("remember")
            shot("remember")
            control("pick-app")
            control("correction")
            shot("leave-picker")
            control("save-and-leave")
            wait(lambda: "memory=on" in cmd("status") and "mode=global" in cmd("status"))
            print("PASS saving a draft while leaving Apps cancels the active picker immediately")
            assert tomllib.loads(config.read_text())["apps"]["remember_layout"] is True
            probe.PerWindow(True)
            wait(lambda: "memory=system" in cmd("status"))
            control("apps")
            wait(lambda: "mode=off" in cmd("status"))
            control("remember")
            keyboard.stroke(29, 1)
            tap(31)  # Ctrl+S
            keyboard.stroke(29, 0)
            wait(lambda: "remember_layout" not in config.read_text() and "mode=global" in cmd("status"))
            print("PASS Ctrl+S saves a draft in the settings window")
            before = config.read_text()
            print("PASS app layout setting can yield to GNOME and be turned off")
            control("apps")
            wait(lambda: "mode=off" in cmd("status"))
            control("pick-app")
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
            control("save")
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
        if os.getenv("KBD_TEST_SETTINGS"):
            assert cmd("language", "de") == "OK language=de"
            cmd("quit")
            assert daemon.wait(timeout=4) == 0
            daemon = start_daemon()
            assert "language=de lang=de" in cmd("status")
            wait(lambda: menu()["settings"] == "Einstellungen", 6)
            assert cmd("language", "auto") == "OK language=auto"
            assert "language=auto lang=ru" in cmd("status")
            print("PASS saved German survives restart and System restores the session language")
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
    check_login_changes()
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
