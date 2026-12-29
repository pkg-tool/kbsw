"""Verify the packaged daemon against real GTK entries, XTest and XKB in Xvfb."""

import ctypes as C
import os
from pathlib import Path
import signal
import socket
import subprocess
import time

import dbus.mainloop.glib
import dbus.service
import gi

from driver import (GHBDTN, HELLO, SPACE, Keyboard, check_login_peer, cmd, launch,
                    session_control, start_daemon, type_with_keyboard_closed, wait_keyboard_access)
from hotplug import check_hotplug


if not __debug__ or not (
    os.environ.get("KBD53_ISOLATED") == "1"
    and os.environ.get("DISPLAY") == ":73"
    and os.environ.get("XDG_SESSION_TYPE") == "x11"
    and os.environ.get("DBUS_SYSTEM_BUS_ADDRESS") == "unix:path=/tmp/kbd53-test/local-system"
):
    raise SystemExit("Run via scripts/test-desktop.sh in its isolated X11 namespace")

# This editor and the GTK tray process participate in accessibility queries.
os.environ.pop("NO_AT_BRIDGE", None)
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
gi.require_version("GdkX11", "3.0")
from gi.repository import Gdk, GdkX11, GLib, Gtk


class Tray(dbus.service.Object):
    """Act as an X11 panel and activate the real indicator's D-Bus menu."""

    def __init__(self):
        self.bus = dbus.SessionBus()
        self.name = dbus.service.BusName("org.kde.StatusNotifierWatcher", self.bus)
        self.item = None
        super().__init__(self.bus, "/StatusNotifierWatcher")

    @dbus.service.method("org.kde.StatusNotifierWatcher", in_signature="s", out_signature="",
                         sender_keyword="sender")
    def RegisterStatusNotifierItem(self, address, sender=None):
        self.item = (sender, address) if address.startswith("/") else (address, "/StatusNotifierItem")

    def menu(self, keyboard):
        for _ in range(60):
            if self.item:
                break
            keyboard.pump(0.05)
        assert self.item, "The packaged indicator did not register"
        service, path = self.item
        props = dbus.Interface(self.bus.get_object(service, path), "org.freedesktop.DBus.Properties")
        status = props.GetAll("org.kde.StatusNotifierItem")
        assert status["Status"] == "Active" and status["Title"] == "kbd53", status
        return dbus.Interface(self.bus.get_object(service, status["Menu"]), "com.canonical.dbusmenu")

    def check(self, keyboard):
        menu = self.menu(keyboard)
        print("PASS X11 indicator registered with the panel")
        for pref, label, warning, code in [
                ("de", "Autokorrektur deaktivieren", "Passwortfelder werden nicht erkannt", "de"),
                ("en", "Disable auto-correct", "Password fields are not detected", "en"),
                ("auto", "Отключить автоисправление", "Поля паролей не распознаются", "ru")]:
            assert cmd("language", pref) == f"OK language={pref}"
            assert f"language={pref} lang={code}" in cmd("status")
            for _ in range(60):
                keyboard.pump(0.06)
                _, (_, _, rows) = menu.GetLayout(0, -1, ["label"])
                labels = [row.get("label") for _, row, _ in rows]
                if label in labels and warning in labels:
                    break
            else:
                raise AssertionError((label, warning, labels))
            print("PASS X11 tray language, actions and password warning", pref)
        for action, expected in [("Отключить автоисправление", "auto=false"),
                                 ("Включить автоисправление", "auto=true"),
                                 ("Приостановить", "paused=true"),
                                 ("Продолжить", "paused=false")]:
            _, (_, _, rows) = menu.GetLayout(0, -1, ["label"])
            labels = {row.get("label"): index for index, row, _ in rows}
            menu.Event(labels[action], "clicked", dbus.Int32(0, variant_level=1), 0)
            keyboard.pump(0.15)
            assert expected in cmd("status")
            print("PASS X11 tray", action, expected)

    def check_pending_status(self, keyboard):
        # A selection check can query the GTK tray through AT-SPI while
        # that tray is waiting for STATUS. Hold the reply until GTK answers.
        self.item = None
        path = str(Path(os.environ["XDG_RUNTIME_DIR"]) / "slow-service.sock")
        with socket.socket(socket.AF_UNIX) as server:
            server.bind(path)
            server.listen(1)
            server.settimeout(5)
            indicator = launch("tray-check", ["kbd53-indicator", "--socket", path])
            try:
                with server.accept()[0] as initial:
                    initial.settimeout(1)
                    assert initial.recv(7, socket.MSG_WAITALL) == b"STATUS\n"
                    initial.sendall(b"OK paused=false auto=true hotkey=Pause\n")
                menu = self.menu(keyboard)
                with server.accept()[0] as pending:
                    pending.settimeout(1)
                    assert pending.recv(7, socket.MSG_WAITALL) == b"STATUS\n"
                    _, (_, _, rows) = menu.GetLayout(0, -1, ["label"], timeout=0.4)
                    assert "Приостановить" in [row.get("label") for _, row, _ in rows]
                    pending.sendall(b"OK paused=true auto=true hotkey=Pause\n")
                keyboard.pump(0.15)
                _, (_, _, rows) = menu.GetLayout(0, -1, ["label"])
                assert "Продолжить" in [row.get("label") for _, row, _ in rows]
                print("PASS GTK tray answers while STATUS is pending and applies the reply")
            finally:
                indicator.terminate()
                indicator.wait(timeout=3)


class ClassHint(C.Structure):
    _fields_ = [("instance", C.c_char_p), ("name", C.c_char_p)]


x11 = C.CDLL("libX11.so.6")
xtest = C.CDLL("libXtst.so.6")
x11.XOpenDisplay.argtypes = [C.c_char_p]
x11.XOpenDisplay.restype = C.c_void_p
x11.XCloseDisplay.argtypes = [C.c_void_p]
x11.XSync.argtypes = [C.c_void_p, C.c_int]
x11.XDefaultRootWindow.argtypes = [C.c_void_p]
x11.XDefaultRootWindow.restype = C.c_ulong
x11.XGrabKey.argtypes = [C.c_void_p, C.c_int, C.c_uint, C.c_ulong, C.c_int, C.c_int, C.c_int]
x11.XUngrabKey.argtypes = [C.c_void_p, C.c_int, C.c_uint, C.c_ulong]
x11.XSetClassHint.argtypes = [C.c_void_p, C.c_ulong, C.POINTER(ClassHint)]
x11.XSetInputFocus.argtypes = [C.c_void_p, C.c_ulong, C.c_int, C.c_ulong]
x11.XkbGetState.argtypes = [C.c_void_p, C.c_uint, C.c_void_p]
x11.XkbLockGroup.argtypes = [C.c_void_p, C.c_uint, C.c_uint]
xtest.XTestFakeKeyEvent.argtypes = [C.c_void_p, C.c_uint, C.c_int, C.c_ulong]
xtest.XTestFakeMotionEvent.argtypes = [C.c_void_p, C.c_int, C.c_int, C.c_int, C.c_ulong]
xtest.XTestFakeButtonEvent.argtypes = [C.c_void_p, C.c_uint, C.c_int, C.c_ulong]

US, RU = 0, 1
PAUSE, CAPS, F12 = 119, 58, 88
LEFT_SHIFT, RIGHT_SHIFT = 42, 54


def iterate():
    while Gtk.events_pending():
        Gtk.main_iteration_do(False)


class GtkKeyboard(Keyboard):
    def wait_output(self, timeout):
        # The editor answers X11 selection requests and AT-SPI calls in
        # this thread. Service both while waiting for the virtual keyboard.
        loop = GLib.MainLoop()

        def wake(*_):
            loop.quit()
            return GLib.SOURCE_CONTINUE

        watch = GLib.io_add_watch(self.output, GLib.PRIORITY_DEFAULT, GLib.IO_IN, wake)
        timer = GLib.timeout_add(max(1, round(timeout * 1000)), wake)
        try:
            loop.run()
        finally:
            GLib.source_remove(timer)
            GLib.source_remove(watch)
        return super().wait_output(0)


class Editors:
    def __init__(self, display):
        self.display = display
        self.keyboard = GtkKeyboard(self.keys, iterate)
        self.shortcuts = []
        Gtk.Settings.get_default().set_property("gtk-entry-select-on-focus", False)
        self.windows = [self.editor(i) for i in range(3)]
        self.focus(0)

    def editor(self, index):
        window = Gtk.Window(title=f"Editor {index}")
        window.move(5, index * 110)
        entry = Gtk.Entry()
        entry.connect("key-press-event", self.observe_shortcut)
        window.add(entry)
        window.show_all()
        window.get_display().sync()
        # Windows 0 and 2 have identical application IDs but independent carets.
        xid = GdkX11.X11Window.get_xid(window.get_window())
        hint = ClassHint(b"editor", f"IsolatedEditor{index % 2}".encode())
        x11.XSetClassHint(self.display, xid, C.byref(hint))
        return window, entry, xid

    def observe_shortcut(self, _, event):
        code = event.hardware_keycode - 8
        if code in (PAUSE, F12):
            self.shortcuts.append(code)
        return False

    def keys(self, transitions):
        for code, value in transitions:
            # Xorg's evdev map starts eight slots above the Linux keycodes.
            if not xtest.XTestFakeKeyEvent(self.display, code + 8, value, 0):
                raise RuntimeError(f"XTest rejected key {code}")
        x11.XSync(self.display, False)

    def group(self):
        # XkbStateRec starts with the effective group byte. Query the core keyboard.
        state = C.create_string_buffer(64)
        if x11.XkbGetState(self.display, 0x0100, state) != 0:
            raise RuntimeError("XkbGetState failed")
        return state.raw[0]

    def focus(self, index):
        self.active = index
        _, entry, xid = self.windows[index]
        entry.grab_focus()
        x11.XSetInputFocus(self.display, xid, 2, 0)
        x11.XSync(self.display, False)
        self.keyboard.pump(0.11)
        assert entry.has_focus(), index

    def text(self, index=None):
        return self.windows[self.active if index is None else index][1].get_text()

    def clear(self):
        self.keyboard.tap(1)  # Escape resets the daemon's input history.
        self.windows[self.active][1].set_text("")
        cmd("switch", str(US))
        self.keyboard.pump(0.07)
        assert self.group() == US

    def expect(self, label, text, group):
        deadline = time.monotonic() + 0.8
        while time.monotonic() < deadline:
            self.keyboard.pump(0.025)
            if (self.text(), self.group()) == (text, group):
                break
        self.keyboard.pump(0.08)  # Include any delayed edits.
        actual = self.text(), self.group()
        assert actual == (text, group), (label, self.active, actual, text, group, cmd("status"))
        print("PASS", label, repr(text), "window", self.active, "group", group)


def check_short_words(ui):
    keyboard = ui.keyboard
    b = 48

    def fresh_entry():
        # Escape clears history but cannot prove the caret is at the start
        # on X11. Select and delete an actual character in the GTK entry.
        ui.clear()
        keyboard.tap(45)  # x
        keyboard.stroke(29, 1)
        keyboard.tap(30)  # Ctrl+A
        keyboard.stroke(29, 0)
        keyboard.tap(14)  # Backspace
        assert ui.text() == ""

    assert {"auto=true", "short_words=false", "hotkey=Pause"}.issubset(cmd("status").split())
    fresh_entry()
    keyboard.type_keys([b, SPACE] + GHBDTN + [SPACE])
    ui.expect("X11 short words are opt-in", "b привет ", RU)
    assert cmd("short-words", "on") == "OK short_words=true"
    try:
        for word, prefix, last in [
            ("quiz", [16, 22, 23], 44),
            ("web", [17, 18], b),
            ("pdf", [25, 32], 33),
        ]:
            fresh_entry()
            # Home and End leave the caret in the same place but invalidate
            # the evidence that the final letter begins a separate word.
            keyboard.type_keys(prefix + [102, 107, last, SPACE] + GHBDTN + [SPACE])
            ui.expect("X11 preserves the word across Home and End", word + " привет ", RU)

        fresh_entry()
        keyboard.type_keys([b, SPACE])
        ui.expect("X11 a space alone does not confirm b", "b ", US)
        keyboard.type_keys(GHBDTN + [SPACE])
        ui.expect("X11 the next word confirms b", "и привет ", RU)
        keyboard.shift_tap(PAUSE)
        ui.expect("X11 undo restores both words", "b ghbdtn ", US)

        fresh_entry()
        for code in GHBDTN + [SPACE, b, SPACE, 47, 48, 35, SPACE]:  # ghbdtn b vbh
            keyboard.stroke(code, 1)
            keyboard.pump(0.008)
            keyboard.stroke(code, 0)
            keyboard.pump(0.011)
        ui.expect("X11 fast phrase with a short word", "привет и мир ", RU)

        fresh_entry()
        keyboard.type_keys([b, PAUSE])
        ui.expect("X11 manual correction of an isolated b", "и", RU)
    finally:
        assert cmd("short-words", "off") == "OK short_words=false"


def exercise(ui, daemon):
    keyboard = ui.keyboard
    type_keys = keyboard.type_keys
    print("READY", cmd("version"), cmd("layouts"), cmd("status"))
    cmd("switch", str(US))
    type_keys(GHBDTN + [SPACE])
    ui.expect("automatic English to Russian", "привет ", RU)
    type_keys(HELLO + [SPACE])
    ui.expect("automatic Russian to English", "привет hello ", US)
    keyboard.shift_tap(PAUSE)
    ui.expect("Shift+Pause undoes auto", "привет руддщ ", RU)

    check_short_words(ui)
    ui.clear()
    cmd("auto", "off")
    type_keys(HELLO + [SPACE] + GHBDTN + [SPACE])
    ui.expect("manual mode preserves typing", "hello ghbdtn ", US)
    assert cmd("language", "en") == "OK language=en"
    keyboard.tap(PAUSE)
    ui.expect("Pause corrects last word only", "hello привет ", RU)
    keyboard.tap(PAUSE)
    ui.expect("Repeated Pause with cycling off leaves the text alone", "hello привет ", RU)
    assert cmd("language", "auto") == "OK language=auto"
    cmd("undo")
    ui.expect("CLI undo restores last word", "hello ghbdtn ", US)
    print("PASS Changing UI language preserves word history and undo")
    ui.clear()
    cmd("cycle", "on")
    type_keys(GHBDTN)
    cmd("word")
    ui.expect("CLI corrects word before a separator", "привет", RU)
    keyboard.tap(PAUSE)
    ui.expect("Pause continues the cycle started by the CLI", "ghbdtn", US)
    keyboard.tap(PAUSE)
    ui.expect("Repeated Pause cycles the same word again", "привет", RU)

    before = keyboard.injected
    ui.focus(1)
    keyboard.tap(PAUSE)
    ui.expect("Pause in new window leaves it empty", "", RU)
    cmd("undo")
    ui.expect("Undo after focus change leaves other window alone", "", RU)
    assert keyboard.injected == before and ui.text(0) == "привет"
    cmd("cycle", "off")

    ui.clear()
    cmd("auto", "on")
    type_keys(GHBDTN[:3])
    ui.expect("prefix in second editor", "ghb", US)
    ui.focus(0)
    type_keys(GHBDTN[3:] + [SPACE])
    ui.expect("no joining input from different editors", "приветdtn ", US)
    assert ui.text(1) == "ghb"

    ui.clear()
    keyboard.shift_tap(GHBDTN[0])
    type_keys(GHBDTN[1:])
    keyboard.shift_tap(2)  # !
    ui.expect("Shift and exclamation mark", "Привет!", RU)
    ui.clear()
    type_keys(GHBDTN[:3] + [22, 14] + GHBDTN[3:] + [SPACE])  # U, Backspace
    ui.expect("Backspace within a word", "привет ", RU)
    cmd("pause")
    type_keys(HELLO + [SPACE])
    ui.expect("pause blocks correction", "привет руддщ ", RU)
    cmd("resume")
    ui.clear()
    keyboard.tap(CAPS)
    keyboard.pump(0.35)
    assert ui.group() == RU
    type_keys(HELLO + [SPACE])
    ui.expect("manual Caps toggle and correction", "hello ", US)

    ui.clear()
    type_keys(GHBDTN[:3])
    ui.focus(2)
    type_keys(GHBDTN[3:] + [SPACE])
    ui.expect("identical WM_CLASS, separate history", "dtn ", US)
    assert ui.text(0) == "ghb" and "IsolatedEditor0" in cmd("status")

    ui.clear()
    check_hotplug(ui, daemon)
    login = session_control()
    for mode in ("LockedHint", "Active", "Remote", "PreparingForSleep", "SecondLogin"):
        wait_keyboard_access(daemon, keyboard, True)
        login.Change(mode, mode != "Active")
        try:
            keyboard.wait_status("blocked=true", "can_word=false", "can_undo=false")
            if mode == "SecondLogin":
                check_login_peer(login, second=True)
            before = keyboard.injected
            type_with_keyboard_closed(daemon, keyboard, GHBDTN + [SPACE])
            ui.expect(f"{mode} session blocks correction", "ghbdtn ", US)
            assert keyboard.injected == before and "blocked=true" in cmd("status")
        finally:
            login.Change(mode, mode == "Active")
        keyboard.wait_status("blocked=false", "can_word=false", "can_undo=false")
        wait_keyboard_access(daemon, keyboard, True)
        keyboard.tap(PAUSE)
        ui.expect(f"{mode} session forgets blocked keys", "ghbdtn ", US)
        assert keyboard.injected == before
        print(f"PASS X11 {mode} closes evdev, consumes no input and reopens cleanly")
        ui.clear()
        type_keys(GHBDTN)
        keyboard.wait_status("can_word=true")
        if mode == "SecondLogin":
            check_login_peer(login, second=False)
            keyboard.wait_status("can_word=true")
        login.Pulse(mode)
        keyboard.wait_status("blocked=false", "can_word=false")
        wait_keyboard_access(daemon, keyboard, True)
        keyboard.tap(PAUSE)
        ui.expect(f"brief {mode} invalidates the last word", "ghbdtn", US)
        ui.clear()
    cmd("cycle", "on")
    type_keys(GHBDTN + [SPACE])
    ui.expect("auto resumes after session reactivation", "привет ", RU)
    assert "can_word=true" in cmd("status")
    keyboard.tap(PAUSE)
    ui.expect("Pause cycles the last auto-corrected word", "ghbdtn ", US)
    cmd("cycle", "off")

    ui.clear()
    cmd("auto", "off")
    cmd("hotkey", "DoubleShift")
    type_keys(GHBDTN + [LEFT_SHIFT, LEFT_SHIFT])
    ui.expect("double left Shift corrects", "привет", RU)
    type_keys([RIGHT_SHIFT, RIGHT_SHIFT])
    ui.expect("double right Shift undoes", "ghbdtn", US)
    ui.clear()
    type_keys(GHBDTN + [SPACE, CAPS, CAPS, LEFT_SHIFT, LEFT_SHIFT])
    ui.expect("double Shift after two Caps layout toggles", "привет ", RU)
    type_keys([CAPS, CAPS, RIGHT_SHIFT, RIGHT_SHIFT])
    ui.expect("undo after two Caps layout toggles", "ghbdtn ", US)
    ui.clear()
    type_keys(GHBDTN[:3] + [22, CAPS, CAPS, 14] + GHBDTN[3:] + [LEFT_SHIFT, LEFT_SHIFT])
    ui.expect("fix a typo inside a word after two Caps taps", "привет", RU)
    ui.clear()
    type_keys(GHBDTN)
    previous = ui.active
    before = keyboard.injected
    ui.focus(1)
    keyboard.pump(2.15)  # No click or keyboard input while focus is away.
    ui.focus(previous)
    type_keys([LEFT_SHIFT, LEFT_SHIFT])
    ui.expect("leaving and returning without typing invalidates the word", "ghbdtn", US)
    assert keyboard.injected == before and "can_word=false" in cmd("status")
    ui.clear()
    type_keys(GHBDTN + [SPACE])
    keyboard.pump(16)  # Let the 15-second phrase history expire.
    assert "can_word=true" in cmd("status")
    type_keys([LEFT_SHIFT, LEFT_SHIFT])
    ui.expect("double Shift still works after a long pause", "привет ", RU)
    ui.clear()
    cmd("hotkey", "F12")
    type_keys(GHBDTN + [F12])
    ui.expect("F12 corrects", "привет", RU)
    keyboard.shift_tap(F12)
    ui.expect("Shift+F12 undoes", "ghbdtn", US)
    selected_word(ui)
    assert not ui.shortcuts, f"Application also received shortcuts {ui.shortcuts}"
    print("PASS X11 correction and undo keys stay out of the editor")
    selected_case(ui)
    cmd("pause")
    type_keys([F12])
    cmd("resume")
    type_keys([PAUSE])
    cmd("hotkey", "off")
    type_keys([F12])
    assert ui.shortcuts == [F12, PAUSE, F12], ui.shortcuts
    print("PASS X11 shortcut released on pause, change and disable")
    assert keyboard.injected > 0


def selected_case(ui):
    """The case key is independent, its Shift combination belongs to GTK."""
    keyboard = ui.keyboard
    _, entry, _ = ui.windows[ui.active]
    clipboard = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
    clipboard.set_text("unchanged", -1)

    def select_all(value):
        entry.set_text(value)
        keyboard.stroke(29, 1)
        keyboard.tap(30)
        keyboard.stroke(29, 0)
        keyboard.pump(0.06)
        assert entry.get_selection_bounds() == (0, len(value))

    # A different X client owns Pause with Lock. Bare Pause is acquired
    # first, so a failed multi-mask grab must roll that part back as well.
    root = x11.XDefaultRootWindow(ui.display)
    lock_mask = 2
    x11.XGrabKey(ui.display, PAUSE + 8, lock_mask, root, False, 1, 1)
    x11.XSync(ui.display, False)
    try:
        assert cmd("hotkey", "Pause") == "OK hotkey=Pause"
        assert {"word_available=false", "hint=word-unavailable"}.issubset(cmd("status").split())
        ui.clear()
        keyboard.type_keys(GHBDTN)
        before = keyboard.injected
        keyboard.tap(PAUSE)
        keyboard.shift_tap(PAUSE)
        ui.expect("busy word and undo keys leave the editor in control", "ghbdtn", US)
        assert keyboard.injected == before and ui.shortcuts == [PAUSE, PAUSE]
        assert "can_word=false" in cmd("status")
        ui.shortcuts.clear()
        assert cmd("hotkey", "F12") == "OK hotkey=F12"
        assert cmd("case-key", "Pause") == "OK case_key=Pause"
        assert {"word_available=true", "case_available=false", "hint=case-unavailable"}.issubset(cmd("status").split())
        select_all("hello")
        before = keyboard.injected
        keyboard.tap(PAUSE)
        ui.expect("busy case key leaves the selection untouched", "hello", US)
        assert keyboard.injected == before and ui.shortcuts == [PAUSE]
        assert "hint=case-unavailable" in cmd("status")
        assert cmd("case-key", "off") == "OK case_key=off"
    finally:
        x11.XUngrabKey(ui.display, PAUSE + 8, lock_mask, root)
        x11.XSync(ui.display, False)
    ui.shortcuts.clear()
    assert cmd("case-key", "Pause") == "OK case_key=Pause"
    assert {"word_available=true", "case_available=true", "hint=none"}.issubset(cmd("status").split())
    for action, key in [("case-key", "F12"), ("hotkey", "Pause")]:
        conflict = subprocess.run(["kbd53", action, key], capture_output=True, timeout=4)
        assert conflict.returncode != 0
    status = cmd("status")
    assert "hotkey=F12" in status and "case_key=Pause" in status

    ui.clear()
    keyboard.type_keys(HELLO)
    before = keyboard.injected
    keyboard.tap(PAUSE)
    ui.expect("case never falls back to the last word", "hello", US)
    assert keyboard.injected == before
    ui.clear()
    cmd("switch", str(RU))
    select_all("Привет ё")
    keyboard.tap(PAUSE)
    ui.expect("Pause changes case in Russian", "ПРИВЕТ Ё", RU)
    keyboard.shift_tap(F12)
    ui.expect("Shift+F12 restores the original mixed case", "Привет ё", RU)
    assert not ui.shortcuts
    keyboard.shift_tap(PAUSE)
    assert ui.shortcuts == [PAUSE]
    cmd("pause")
    keyboard.type_keys([F12, PAUSE])
    keyboard.shift_tap(F12)
    assert ui.shortcuts == [PAUSE, F12, PAUSE, F12]
    cmd("resume")
    ui.shortcuts.clear()
    assert cmd("case-key", "off") == "OK case_key=off"
    cmd("hotkey", "Pause")
    assert cmd("case-key", "F12") == "OK case_key=F12"
    ui.clear()
    select_all("HELLO!")
    keyboard.tap(F12)
    ui.expect("F12 changes uppercase to lowercase", "hello!", US)
    keyboard.shift_tap(PAUSE)
    ui.expect("Shift+Pause undoes the case change", "HELLO!", US)
    keyboard.shift_tap(F12)
    assert ui.shortcuts == [F12]
    assert clipboard.wait_for_text() == "unchanged"
    ui.shortcuts.clear()
    cmd("case-key", "off")
    cmd("hotkey", "F12")
    ui.clear()
    print("PASS independent case key, conflicts, pause, reassignment and free Shift combination")


def selected_word(ui):
    """Only PRIMARY selected by the focused editor may be replaced."""
    keyboard = ui.keyboard
    _, entry, _ = ui.windows[ui.active]
    clipboard = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
    clipboard.set_text("unrelated clipboard", -1)
    ui.clear()
    cmd("cycle", "on")
    # The daemon never saw the original text being typed.
    original = "left ghbdtn right"
    corrected = "left привет right"
    entry.set_text(original)
    entry.set_position(5)
    keyboard.stroke(LEFT_SHIFT, 1)
    keyboard.type_keys([106] * 6)  # Shift+Right
    keyboard.stroke(LEFT_SHIFT, 0)
    keyboard.pump(0.06)
    assert entry.get_selection_bounds() == (5, 11)
    before = keyboard.injected
    keyboard.tap(F12)
    ui.expect("F12 replaces only a previously selected word", corrected, RU)
    assert keyboard.injected - before == 12  # Six presses and releases, no Backspace.
    keyboard.tap(F12)
    ui.expect("F12 cycles the replacement at the same caret", original, US)
    keyboard.shift_tap(F12)
    ui.expect("Shift+F12 undoes the cycle inside a line", corrected, RU)
    assert clipboard.wait_for_text() == "unrelated clipboard"
    print("PASS correcting PRIMARY leaves CLIPBOARD intact")
    cmd("cycle", "off")

    ui.clear()
    entry.set_text(original)
    keyboard.pump(0.05)
    # Double-click the middle of the rendered line. The selected word
    # predates any daemon input, and cycling is disabled for this test.
    left, top = entry.get_window().get_origin()[-2:]
    x, y = entry.get_layout_offsets()
    width, height = entry.get_layout().get_pixel_size()
    xtest.XTestFakeMotionEvent(ui.display, -1, left + x + width // 2, top + y + height // 2, 0)
    for pressed in (1, 0, 1, 0):
        xtest.XTestFakeButtonEvent(ui.display, 1, pressed, 0)
        x11.XSync(ui.display, False)
        keyboard.event(272, pressed)  # BTN_LEFT
        keyboard.pump(0.025)
    assert entry.get_selection_bounds() == (5, 11)
    keyboard.tap(F12)
    ui.expect("F12 corrects the double-clicked word with cycling off", corrected, RU)
    keyboard.shift_tap(F12)
    ui.expect("Shift+F12 restores the original selection text", original, US)
    assert clipboard.wait_for_text() == "unrelated clipboard"

    ui.clear()
    entry.set_text("keep this")
    entry.set_position(0)
    primary = Gtk.Clipboard.get(Gdk.SELECTION_PRIMARY)
    primary.set_text("ghbdtn", -1)
    keyboard.pump(0.03)
    keyboard.shift_tap(105)  # Shift+Left at the start cannot select anything.
    assert not entry.get_selection_bounds() and primary.wait_for_text() == "ghbdtn"
    before = keyboard.injected
    keyboard.tap(F12)
    ui.expect("an old PRIMARY in the same client is ignored", "keep this", US)
    assert keyboard.injected == before
    primary.clear()

    for text, hidden in [("q" * 257, False), ("я" * 257, False), ("ghbdtn", True)]:
        ui.clear()
        entry.set_visibility(not hidden)
        entry.set_text(text)
        keyboard.stroke(29, 1)
        keyboard.tap(30)  # Ctrl+A
        keyboard.stroke(29, 0)
        keyboard.pump(0.05)
        assert entry.get_selection_bounds() == (0, len(text))
        keyboard.tap(F12)
        keyboard.pump(0.25)
        assert entry.get_text() == text and ui.group() == US and keyboard.injected == before
    entry.set_visibility(True)
    ui.clear()
    print("PASS oversized and masked selections are left alone")
    entry.set_text("left руддщ right")
    entry.set_position(10)
    keyboard.stroke(LEFT_SHIFT, 1)
    keyboard.type_keys([105] * 5)
    keyboard.stroke(LEFT_SHIFT, 0)
    keyboard.pump(0.06)
    assert entry.get_selection_bounds() == (5, 10)
    keyboard.tap(F12)
    ui.expect("X11 reverse selection with target already active", "left hello right", US)
    keyboard.shift_tap(F12)
    ui.expect("X11 undo restores original text and keyboard", "left руддщ right", US)
    ui.clear()
    entry.set_text("ghbdtn")
    entry.set_editable(False)
    keyboard.stroke(29, 1)
    keyboard.tap(30)
    keyboard.stroke(29, 0)
    keyboard.pump(0.06)
    assert entry.get_selection_bounds() == (0, 6)
    before = keyboard.injected
    keyboard.tap(F12)
    keyboard.pump(0.35)
    ui.expect("read-only GTK selection stays intact", "ghbdtn", US)
    assert keyboard.injected == before
    stalled_background_editor(ui, entry)
    entry.set_editable(True)
    ui.clear()


def stalled_background_editor(ui, entry):
    """A later AT-SPI timeout must not make a read-only selection writable."""
    keyboard = ui.keyboard
    bus = dbus.SessionBus()
    launcher = bus.get_object("org.a11y.Bus", "/org/a11y/bus", introspect=False)
    address = launcher.GetAddress(dbus_interface="org.a11y.Bus")
    access = dbus.bus.BusConnection(address)
    registry = access.get_object("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root",
                                 introspect=False)
    daemon = access.get_object("org.freedesktop.DBus", "/org/freedesktop/DBus", introspect=False)
    helper = launch("background", ["python3", __file__], KBD_TEST_BACKGROUND="1")
    try:
        for _ in range(60):
            keyboard.pump(0.05)
            assert helper.poll() is None, "Background editor exited, see background.log"
            apps = registry.GetChildren(dbus_interface="org.a11y.atspi.Accessible")
            if any(daemon.GetConnectionUnixProcessID(name, dbus_interface="org.freedesktop.DBus")
                   == helper.pid for name, _ in apps):
                break
        else:
            raise TimeoutError("The background editor did not register with AT-SPI")
        ui.focus(ui.active)
        helper.send_signal(signal.SIGSTOP)
        try:
            keyboard.tap(102)  # Home, then create a fresh PRIMARY.
            keyboard.stroke(29, 1)
            keyboard.tap(30)
            keyboard.stroke(29, 0)
            keyboard.pump(0.06)
            assert entry.get_selection_bounds() == (0, 6)
            before = keyboard.injected
            keyboard.tap(F12)
            keyboard.pump(0.4)
            ui.expect("stalled background GTK cannot bypass read-only", "ghbdtn", US)
            assert keyboard.injected == before
        finally:
            helper.send_signal(signal.SIGCONT)
    finally:
        helper.terminate()
        helper.wait(timeout=4)


def three_layouts(ui):
    # A dict hit in Russian must not jump over German. The same bytes
    # in two adjacent layouts must not cause a delete/retype round trip.
    keyboard = ui.keyboard
    assert cmd("layouts") == "OK 0=us,1=de,2=ru"
    cmd("auto", "off")
    cmd("hotkey", "F12")
    cmd("cycle", "on")
    ui.clear()
    _, entry, _ = ui.windows[ui.active]
    entry.set_text("Ghbdtn")
    keyboard.tap(CAPS)
    keyboard.stroke(29, 1)
    keyboard.tap(30)
    keyboard.stroke(29, 0)
    keyboard.pump(0.06)
    assert entry.get_selection_bounds() == (0, 6)
    before = keyboard.injected
    keyboard.tap(F12)
    ui.expect("actual Caps Lock cannot invert selection case", "Ghbdtn", US)
    assert keyboard.injected == before
    keyboard.tap(CAPS)
    ui.clear()
    entry.set_text("ghbdtn")
    keyboard.stroke(29, 1)
    keyboard.tap(30)
    keyboard.stroke(29, 0)
    keyboard.pump(0.06)
    assert entry.get_selection_bounds() == (0, 6)
    before = keyboard.injected
    keyboard.tap(F12)
    # Identical glyphs and an early group switch can precede the second
    # selection check. Wait for the six actual keystrokes to arrive.
    deadline = time.monotonic() + 0.8
    while keyboard.injected == before and time.monotonic() < deadline:
        keyboard.pump(0.02)
    ui.expect("selected word first advances to German", "ghbdtn", 1)
    assert keyboard.injected - before == 12
    assert not entry.get_selection_bounds()
    keyboard.tap(F12)
    ui.expect("selected word then advances to Russian", "привет", 2)
    keyboard.shift_tap(F12)
    ui.expect("undo selected word returns to German", "ghbdtn", 1)
    ui.clear()
    keyboard.type_keys([21, CAPS, CAPS, F12])  # Plain Caps Lock, no XKB group binding.
    ui.expect("F12 after plain Caps Lock on and off", "z", 1)
    ui.clear()
    keyboard.type_keys(GHBDTN)
    before = keyboard.injected
    keyboard.tap(F12)
    ui.expect("F12 selects German without rewriting identical text", "ghbdtn", 1)
    assert keyboard.injected == before
    keyboard.tap(F12)
    ui.expect("F12 advances to Russian", "привет", 2)
    keyboard.tap(F12)
    ui.expect("F12 wraps to US", "ghbdtn", 0)
    ui.clear()
    keyboard.shift_tap(21)  # Y on US, Z on German, Н on Russian
    keyboard.type_keys([SPACE, F12])
    ui.expect("German letter and space", "Z ", 1)
    keyboard.tap(F12)
    ui.expect("Russian letter and space", "Н ", 2)
    keyboard.tap(F12)
    ui.expect("Original case and space after a full cycle", "Y ", 0)
    keyboard.shift_tap(F12)
    ui.expect("Shift+F12 reverses one step in a three-layout cycle", "Н ", 2)
    ui.clear()
    keyboard.type_keys([16, 44, 51, 44, 45, SPACE, F12])  # qz,zx
    ui.expect("An unknown word stays whole in German", "qy,yx ", 1)
    keyboard.tap(F12)
    ui.expect("The comma key is a letter in the third layout", "йябяч ", 2)
    keyboard.tap(F12)
    ui.expect("A comma in the original word survives a full cycle", "qz,zx ", 0)
    ui.clear()
    keyboard.type_keys(GHBDTN + [F12, F12, F12])
    ui.expect("Three quick F12 presses complete one cycle", "ghbdtn", 0)
    assert "can_word=true" in cmd("status")
    keyboard.type_keys([F12, F12])
    ui.expect("Two quick F12 presses advance two layouts", "привет", 2)


def reload_rules(config_file, entries):
    config_file.parent.mkdir(parents=True, exist_ok=True)
    blocks = []
    for entry in entries:
        lines = ["[[rules.entries]]"]
        for key, value in entry.items():
            encoded = f'"{value}"' if isinstance(value, str) else str(value).lower()
            lines.append(f"{key} = {encoded}")
        blocks.append("\n".join(lines))
    body = '[general]\nauto = true\nhotkey = "F12"\n\n' + "\n\n".join(blocks) + "\n"
    config_file.write_text(body)
    assert cmd("reload") == "OK reloaded"


def check_rules(ui):
    keyboard = ui.keyboard
    config_file = Path(os.environ["XDG_CONFIG_HOME"]) / "kbd53/config.toml"
    try:
        for entries, keys, label, expected, group in [
            ([{"pattern": "ghbdtn"}], GHBDTN + [SPACE], "exact Keep rule blocks auto correction", "ghbdtn ", 0),
            ([{"pattern": "ghbdtn", "enabled": False}], GHBDTN + [SPACE], "disabled Keep rule allows auto correction", "привет ", 2),
            ([{"pattern": "hello", "target": "ru"}], HELLO + [SPACE], "target rule overrides English dictionary", "руддщ ", 2),
            (
                [{"pattern": "hel", "prefix": True}, {"pattern": "hello", "target": "ru"}],
                HELLO + [SPACE],
                "Keep prefix overrides exact target rule",
                "hello ",
                0,
            ),
        ]:
            reload_rules(config_file, entries)
            ui.clear()
            keyboard.type_keys(keys)
            ui.expect(label, expected, group)
            if label == "exact Keep rule blocks auto correction":
                keyboard.tap(F12)
                ui.expect("manual shortcut overrides Keep rule", "привет ", 2)
    finally:
        config_file.unlink(missing_ok=True)


def four_layouts(ui):
    keyboard = ui.keyboard
    ui.focus(0)
    assert cmd("layouts") == "OK 0=us,1=de,2=ru,3=fr"
    cmd("auto", "off")
    cmd("hotkey", "F12")
    cmd("cycle", "on")
    ui.clear()
    keyboard.shift_tap(21)
    # French AZERTY and US share 'Y'; cycling must still preserve both slots.
    for index, letter in [(1, "Z"), (2, "Н"), (3, "Y"), (0, "Y")]:
        keyboard.tap(F12)
        ui.expect("four-way cycle", letter, index)
    keyboard.shift_tap(F12)
    ui.expect("undo to identical glyph in fourth layout", "Y", 3)
    keyboard.tap(30)
    ui.expect("French physical A key after undo", "Yq", 3)
    for source in range(4):
        for target in range(4):
            if source == target:
                continue
            assert cmd("switch", str(source)) == "OK switched"
            assert ui.group() == source
            keyboard.tap(1)
            ui.windows[ui.active][1].set_text("")
            assert cmd("switch", str(target)) == "OK switched"
            keyboard.type_keys([21, 30])
            ui.expect(
                f"direct {source} to {target}",
                ["ya", "za", "нф", "yq"][target],
                target,
            )
    ui.clear()
    cmd("auto", "on")
    keyboard.type_keys(GHBDTN + [SPACE])
    ui.expect("four layouts auto US to RU", "привет ", 2)
    keyboard.shift_tap(F12)
    ui.expect("four layouts undo", "ghbdtn ", 0)
    check_rules(ui)


def editor_context(ui):
    """Keep the same XID and text view while switching document buffers."""
    keyboard = ui.keyboard
    win = Gtk.Window(title="Editor")
    view = Gtk.TextView()
    win.add(view)
    win.set_default_size(360, 110)
    docs = [view.get_buffer(), Gtk.TextBuffer()]
    for doc, initial in zip(docs, ["first line\n", "another document"]):
        doc.set_text(initial)
        doc.place_cursor(doc.get_end_iter())

    def switch_document(_, event):
        if event.hardware_keycode - 8 == 109 and event.state & Gdk.ModifierType.CONTROL_MASK:
            view.set_buffer(docs[1] if view.get_buffer() == docs[0] else docs[0])
            return True
        return False

    def contents():
        return [doc.get_text(*doc.get_bounds(), False) for doc in docs]

    win.connect("key-press-event", switch_document)
    win.show_all()
    view.grab_focus()
    win.get_display().sync()
    keyboard.pump(0.1)
    xid = GdkX11.X11Window.get_xid(win.get_window())
    hint = ClassHint(b"editor", b"IsolatedEditor0")
    x11.XSetClassHint(ui.display, xid, C.byref(hint))
    x11.XSetInputFocus(ui.display, xid, 2, 0)
    x11.XSync(ui.display, False)
    keyboard.pump(0.1)
    assert view.has_focus(), (win.is_active(), win.get_focus(), view.get_mapped())
    cmd("auto", "off")
    cmd("cycle", "on")
    cmd("hotkey", "DoubleShift")
    cmd("switch", str(US))
    before = keyboard.injected
    for key in [103, 104, 109, 102]:  # Up, Page Up, Page Down, Home
        docs[0].set_text("first line\n")
        docs[0].place_cursor(docs[0].get_end_iter())
        keyboard.type_keys(GHBDTN + [CAPS, CAPS, key, LEFT_SHIFT, LEFT_SHIFT])
        keyboard.pump(0.1)
        assert contents() == ["first line\nghbdtn", "another document"], contents()
        assert keyboard.injected == before and "can_word=false" in cmd("status")
    print("PASS line and page navigation invalidate the word without changing either document")
    keyboard.type_keys([107, SPACE] + GHBDTN + [CAPS, CAPS])  # End
    assert "can_word=true" in cmd("status")
    for target in [1, 0]:
        keyboard.stroke(29, 1)
        keyboard.tap(109)  # Ctrl+PageDown switches documents in this editor.
        keyboard.stroke(29, 0)
        keyboard.type_keys([LEFT_SHIFT, LEFT_SHIFT])
        keyboard.pump(0.1)
        assert view.get_buffer() == docs[target]
        assert contents() == ["first line\nghbdtn ghbdtn", "another document"], contents()
        assert keyboard.injected == before and "can_word=false" in cmd("status")
    print("PASS changing documents and returning in the same editor drops the old word")
    keyboard.type_keys([28] + GHBDTN + [LEFT_SHIFT, LEFT_SHIFT])
    keyboard.pump(0.2)
    assert contents() == ["first line\nghbdtn ghbdtn\nпривет", "another document"], contents()
    print("PASS new line accepts a fresh correction and keeps the previous lines")
    win.destroy()
    ui.focus(0)


def check_layout_ownership(ui, config_file):
    """Even bare Xvfb lets another X client change the group after focus moves."""
    config_file.write_text('[general]\nauto = false\n[apps]\nremember_layout = true\n')
    assert cmd("reload") == "OK reloaded"
    assert "memory=unavailable" in cmd("status").split()
    keyboard = ui.keyboard
    before = keyboard.injected
    for editor, group, letter in [(0, US, "y"), (1, RU, "н")]:
        ui.focus(editor)
        ui.clear()
        cmd("switch", str(group))
        keyboard.tap(21)
        ui.expect("explicit XKB switch with layout memory requested", letter, group)

    ui.focus(0)
    keyboard.tap(21)
    ui.expect("kbd53 leaves the global XKB group alone on return", "yн", RU)

    # Queue a US layout request for editor 0 on an independent connection.
    # Delay the flush until editor 1 has focus and has received its first key.
    manager = x11.XOpenDisplay(None)
    assert manager
    try:
        assert x11.XkbLockGroup(manager, 0x0100, US)
        ui.focus(1)
        keyboard.tap(21)
        ui.expect("first key before the pending XKB request", "нн", RU)
        x11.XSync(manager, False)
        keyboard.tap(21)
        ui.expect("XKB accepts a stale group lock across focus and typing", "ннy", US)
        assert keyboard.injected == before
    finally:
        x11.XCloseDisplay(manager)


def check_app_profiles(ui):
    """Verify per-app manual and blocklist profiles, grabs and fast focus return."""
    keyboard = ui.keyboard
    config_file = Path(os.environ["XDG_CONFIG_HOME"]) / "kbd53/config.toml"
    previous = config_file.read_text() if config_file.exists() else None

    wait_status = keyboard.wait_status

    win = Gtk.Window(title="Global editor")
    win.move(5, 330)
    entry = Gtk.Entry()
    entry.connect("key-press-event", ui.observe_shortcut)
    win.add(entry)
    win.show_all()
    win.get_display().sync()
    xid = GdkX11.X11Window.get_xid(win.get_window())
    hint = ClassHint(b"editor", b"IsolatedEditor2")
    x11.XSetClassHint(ui.display, xid, C.byref(hint))
    x11.XSync(ui.display, False)
    global_idx = len(ui.windows)
    ui.windows.append((win, entry, xid))

    try:
        config_file.parent.mkdir(parents=True, exist_ok=True)
        config_file.write_text(
            '[general]\n'
            'auto = true\n'
            'hotkey = "F12"\n\n'
            '[apps]\n'
            'manual_only = ["IsolatedEditor0"]\n'
            'blocklist = ["IsolatedEditor1"]\n'
        )
        assert cmd("reload") == "OK reloaded"
        ui.shortcuts.clear()

        # Global window: auto-correction and F12/Shift+F12 work; F12 stays reserved.
        ui.focus(global_idx)
        wait_status("mode=global", "shortcuts=true", "app_ids=true")
        ui.clear()
        keyboard.type_keys(GHBDTN + [SPACE])
        ui.expect("global profile auto-corrects", "привет ", RU)
        keyboard.shift_tap(F12)
        ui.expect("global profile undo restores text", "ghbdtn ", US)
        assert not ui.shortcuts, ui.shortcuts

        # Manual-only window: typing is left alone, while F12 and Shift+F12 still work.
        ui.focus(0)
        wait_status("mode=manual", "shortcuts=true", "app_ids=true")
        ui.clear()
        keyboard.type_keys(GHBDTN + [SPACE])
        ui.expect("manual_only skips auto correction", "ghbdtn ", US)
        wait_status("can_word=true")
        keyboard.tap(F12)
        ui.expect("manual_only allows F12 correction", "привет ", RU)
        keyboard.shift_tap(F12)
        ui.expect("manual_only allows Shift+F12 undo", "ghbdtn ", US)
        assert not ui.shortcuts, ui.shortcuts

        # Off (blocklist) window: F12 reaches the app before the first letter,
        # auto-correction is off, and CLI word/undo cannot touch the text.
        ui.focus(1)
        wait_status("mode=off", "shortcuts=false", "app_ids=true")
        ui.shortcuts.clear()
        keyboard.tap(1)
        ui.windows[1][1].set_text("")
        assert ui.group() == US
        keyboard.tap(F12)
        keyboard.pump(0.08)
        assert ui.shortcuts == [F12], ui.shortcuts
        print("PASS blocklist passes F12 through before the first letter")
        keyboard.type_keys(GHBDTN + [SPACE])
        ui.expect("blocklist skips auto correction", "ghbdtn ", US)
        before = keyboard.injected
        for action in ("word", "undo"):
            reply = subprocess.run(["kbd53", action], capture_output=True, text=True, timeout=4)
            assert reply.returncode != 0, (action, reply.stdout, reply.stderr)
        ui.expect("blocklist CLI word/undo leave text intact", "ghbdtn ", US)
        assert keyboard.injected == before

        # Returning from Off to global re-reserves F12.
        ui.focus(global_idx)
        wait_status("mode=global", "shortcuts=true", "app_ids=true")
        ui.shortcuts.clear()
        ui.clear()
        keyboard.type_keys(GHBDTN + [F12])
        ui.expect("returning from Off reserves F12 again", "привет", RU)
        assert not ui.shortcuts, ui.shortcuts
        keyboard.shift_tap(F12)
        ui.expect("returning from Off restores undo", "ghbdtn", US)
        assert not ui.shortcuts, ui.shortcuts

        # Fast A -> B -> A without typing (well below the 1s poll timer) drops the word.
        ui.focus(0)
        wait_status("mode=manual", "shortcuts=true", "app_ids=true")
        ui.clear()
        keyboard.type_keys(GHBDTN)
        wait_status("can_word=true")
        before = keyboard.injected
        window_a_xid = ui.windows[0][2]
        x11.XSetInputFocus(ui.display, xid, 2, 0)
        x11.XSync(ui.display, False)
        x11.XSetInputFocus(ui.display, window_a_xid, 2, 0)
        x11.XSync(ui.display, False)
        ui.windows[0][1].grab_focus()
        keyboard.pump(0.11)
        assert ui.windows[0][1].has_focus()
        wait_status("can_word=false")
        keyboard.tap(F12)
        ui.expect("fast A-B-A focus return forgets the word", "ghbdtn", US)
        assert keyboard.injected == before
        check_layout_ownership(ui, config_file)
    finally:
        if previous is None:
            config_file.unlink(missing_ok=True)
        else:
            config_file.write_text(previous)
        assert cmd("reload") == "OK reloaded"
        ui.shortcuts.clear()
        ui.focus(0)
        ui.windows.pop()
        win.destroy()


def check_settings():
    settings = launch("settings", ["kbd53-ui"])
    try:
        bus = dbus.SessionBus()
        for _ in range(100):
            assert settings.poll() is None, "Settings exited, see settings.log"
            if bus.name_has_owner("io.github.kbd53.ui"):
                time.sleep(0.35)
                assert settings.poll() is None
                subprocess.run(["kbd53-ui"], check=True, timeout=4)
                assert settings.poll() is None
                print("PASS X11 Rust settings start before the daemon and reuse the same window")
                return
            time.sleep(0.05)
        raise TimeoutError("Settings did not register on the session bus")
    finally:
        if settings.poll() is None:
            settings.terminate()
        settings.wait(timeout=4)


def check_invalid_login_startup(login):
    for mode in ("OtherSeat", "Console", "SecondLogin"):
        login.Change(mode, True)
        try:
            result = subprocess.run(
                ["kbd53d"], env={**os.environ, "LD_PRELOAD": "/test-devices.so", "LANGUAGE": "en"},
                text=True, capture_output=True, timeout=4)
            assert result.returncode == 1 and "logind" in result.stderr, (mode, result)
            assert not (Path(os.environ["XDG_RUNTIME_DIR"]) / "kbd53.sock").exists()
            print(f"PASS X11 refuses {mode} before starting the input service")
        finally:
            login.Change(mode, False)


def main():
    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    display = x11.XOpenDisplay(None)
    if not display:
        raise RuntimeError("Cannot connect to Xvfb")
    try:
        check_settings()
        ui = Editors(display)
        report = subprocess.check_output(
            ["kbd53", "doctor"], env={**os.environ, "LD_PRELOAD": "/test-devices.so"},
            text=True, timeout=5)
        assert "Проверка полей паролей недоступна" in report and report.count("Hunspell") >= 2
        english = subprocess.check_output(
            ["kbd53", "doctor"],
            env={**os.environ, "LD_PRELOAD": "/test-devices.so", "LANGUAGE": "en"},
            text=True, timeout=5)
        assert "Password field detection is unavailable" in english and english.count("Hunspell") >= 2
        print("PASS X11 diagnostics report unprotected input and both dictionaries")
        login = session_control()
        check_invalid_login_startup(login)
        login.FailFirstQueries()
        login.Change("Unscoped", True)
        daemon = start_daemon()
        try:
            ui.keyboard.wait_status("blocked=false")
            wait_keyboard_access(daemon, ui.keyboard, True)
            print("PASS unscoped service and client share the single graphical login")
            login.Change("Unscoped", False)
            print("PASS transient login and subscription failures recover at startup")
            # Login may start the daemon before the desktop panel.
            ui.keyboard.pump(0.4)
            tray = Tray()
            tray.check(ui.keyboard)
            exercise(ui, daemon)
            editor_context(ui)
            check_app_profiles(ui)
            cmd("quit")
            assert daemon.wait(timeout=3) == 0
        finally:
            if daemon.poll() is None:
                daemon.terminate()
                daemon.wait(timeout=3)
        # Re-read the new XKB groups in a fresh daemon while keeping the
        # same GTK editor and the same isolated X server.
        for xkb_layouts, check, lose in [
            ("us,de,ru", three_layouts, "Reacquire"),
            ("us,de,ru,fr", four_layouts, "Remove"),
        ]:
            subprocess.run(["setxkbmap", "-layout", xkb_layouts, "-option", ""], check=True)
            ui.keyboard.pump(0.2)
            login.Change("PreparingForSleep", True)
            daemon = start_daemon()
            try:
                ui.keyboard.wait_status("blocked=true")
                wait_keyboard_access(daemon, ui.keyboard, False)
                login.Change("PreparingForSleep", False)
                ui.keyboard.wait_status("blocked=false")
                wait_keyboard_access(daemon, ui.keyboard, True)
                print("PASS service starting during sleep waits for wake")
                check(ui)
                ui.clear()
                ui.keyboard.type_keys(GHBDTN)
                ui.keyboard.wait_status("can_word=true")
                getattr(login, lose)()
                ui.keyboard.wait_status("blocked=true", "can_word=false")
                wait_keyboard_access(daemon, ui.keyboard, False)
                before = ui.keyboard.injected
                ui.keyboard.tap(F12)
                ui.keyboard.tap(SPACE)
                ui.expect(f"{lose} cannot reuse the previous login", "ghbdtn ", US)
                assert ui.keyboard.injected == before
                cmd("quit")
                assert daemon.wait(timeout=3) == 0
            finally:
                if daemon.poll() is None:
                    daemon.terminate()
                    daemon.wait(timeout=3)
        tray.check_pending_status(ui.keyboard)
    finally:
        x11.XCloseDisplay(display)


if __name__ == "__main__":
    if os.getenv("KBD_TEST_BACKGROUND"):
        window = Gtk.Window(title="Background editor")
        window.set_accept_focus(False)
        window.add(Gtk.Entry())
        window.show_all()
        Gtk.main()
    else:
        main()
