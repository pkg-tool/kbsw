"""Verify the packaged daemon against real GTK entries, XTest and XKB in Xvfb."""

import ctypes as C
import os
from pathlib import Path
import subprocess
import time

import dbus.mainloop.glib
import dbus.service
import gi

from driver import GHBDTN, HELLO, SPACE, Keyboard, cmd, launch, start_daemon


if not __debug__ or not (
    os.environ.get("KBD53_ISOLATED") == "1"
    and os.environ.get("DISPLAY") == ":73"
    and os.environ.get("XDG_SESSION_TYPE") == "x11"
    and os.environ.get("DBUS_SYSTEM_BUS_ADDRESS") == "unix:path=/tmp/kbd53-test/local-system"
):
    raise SystemExit("Run via scripts/test-desktop.sh in its isolated X11 namespace")

gi.require_version("Gtk", "3.0")
gi.require_version("GdkX11", "3.0")
from gi.repository import GdkX11, Gtk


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

    def check(self, keyboard):
        for _ in range(60):
            if self.item:
                break
            keyboard.pump(0.05)
        assert self.item, "The packaged indicator did not register"
        service, path = self.item
        props = dbus.Interface(self.bus.get_object(service, path), "org.freedesktop.DBus.Properties")
        status = props.GetAll("org.kde.StatusNotifierItem")
        assert status["Status"] == "Active" and status["Title"] == "kbd53", status
        menu = dbus.Interface(self.bus.get_object(service, status["Menu"]), "com.canonical.dbusmenu")
        print("PASS X11 indicator registered with the panel")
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


class ClassHint(C.Structure):
    _fields_ = [("instance", C.c_char_p), ("name", C.c_char_p)]


x11 = C.CDLL("libX11.so.6")
xtest = C.CDLL("libXtst.so.6")
x11.XOpenDisplay.argtypes = [C.c_char_p]
x11.XOpenDisplay.restype = C.c_void_p
x11.XCloseDisplay.argtypes = [C.c_void_p]
x11.XSync.argtypes = [C.c_void_p, C.c_int]
x11.XSetClassHint.argtypes = [C.c_void_p, C.c_ulong, C.POINTER(ClassHint)]
x11.XSetInputFocus.argtypes = [C.c_void_p, C.c_ulong, C.c_int, C.c_ulong]
x11.XkbGetState.argtypes = [C.c_void_p, C.c_uint, C.c_void_p]
xtest.XTestFakeKeyEvent.argtypes = [C.c_void_p, C.c_uint, C.c_int, C.c_ulong]

US, RU = 0, 1
PAUSE, CAPS, F12 = 119, 58, 88
LEFT_SHIFT, RIGHT_SHIFT = 42, 54


def iterate():
    while Gtk.events_pending():
        Gtk.main_iteration_do(False)


class Editors:
    def __init__(self, display):
        self.display = display
        self.keyboard = Keyboard(self.keys, iterate)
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


def exercise(ui):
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

    ui.clear()
    cmd("auto", "off")
    type_keys(HELLO + [SPACE] + GHBDTN + [SPACE])
    ui.expect("manual mode preserves typing", "hello ghbdtn ", US)
    keyboard.tap(PAUSE)
    ui.expect("Pause corrects last word only", "hello привет ", RU)
    cmd("undo")
    ui.expect("CLI undo restores last word", "hello ghbdtn ", US)
    ui.clear()
    type_keys(GHBDTN)
    cmd("word")
    ui.expect("CLI corrects word before a separator", "привет", RU)

    before = keyboard.injected
    ui.focus(1)
    keyboard.tap(PAUSE)
    ui.expect("Pause in new window leaves it empty", "", RU)
    cmd("undo")
    ui.expect("Undo after focus change leaves other window alone", "", RU)
    assert keyboard.injected == before and ui.text(0) == "привет"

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
    for mode in ("locked", "inactive"):
        marker = Path("/tmp") / mode
        marker.touch(exist_ok=False)
        try:
            before = keyboard.injected
            type_keys(GHBDTN + [SPACE])
            ui.expect(f"{mode} session blocks correction", "ghbdtn ", US)
            assert keyboard.injected == before and "blocked=true" in cmd("status")
        finally:
            marker.unlink()
        keyboard.pump(0.16)
        ui.clear()
    type_keys(GHBDTN + [SPACE])
    ui.expect("auto resumes after session reactivation", "привет ", RU)

    ui.clear()
    cmd("auto", "off")
    cmd("hotkey", "DoubleShift")
    type_keys(GHBDTN + [LEFT_SHIFT, LEFT_SHIFT])
    ui.expect("double left Shift corrects", "привет", RU)
    type_keys([RIGHT_SHIFT, RIGHT_SHIFT])
    ui.expect("double right Shift undoes", "ghbdtn", US)
    ui.clear()
    cmd("hotkey", "F12")
    type_keys(GHBDTN + [F12])
    ui.expect("F12 corrects", "привет", RU)
    keyboard.shift_tap(F12)
    ui.expect("Shift+F12 undoes", "ghbdtn", US)
    assert not ui.shortcuts, f"Application also received shortcuts {ui.shortcuts}"
    print("PASS X11 correction and undo keys stay out of the editor")
    cmd("pause")
    type_keys([F12])
    cmd("resume")
    type_keys([PAUSE])
    cmd("hotkey", "off")
    type_keys([F12])
    assert ui.shortcuts == [F12, PAUSE, F12], ui.shortcuts
    print("PASS X11 shortcut released on pause, change and disable")
    assert keyboard.injected > 0


def check_settings():
    settings = launch("settings", ["kbd53-ui"])
    try:
        bus = dbus.SessionBus()
        for _ in range(100):
            assert settings.poll() is None, "Settings exited, see settings.log"
            if bus.name_has_owner("io.github.kbd53.ui"):
                time.sleep(0.35)
                assert settings.poll() is None
                print("PASS X11 GTK 4 settings start before the daemon")
                return
            time.sleep(0.05)
        raise TimeoutError("Settings did not register on the session bus")
    finally:
        if settings.poll() is None:
            settings.terminate()
        settings.wait(timeout=4)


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
        print("PASS X11 diagnostics report unprotected input and both dictionaries")
        daemon = start_daemon()
        try:
            # Login may start the daemon before the desktop panel.
            ui.keyboard.pump(0.4)
            tray = Tray()
            tray.check(ui.keyboard)
            exercise(ui)
            cmd("quit")
            assert daemon.wait(timeout=3) == 0
        finally:
            if daemon.poll() is None:
                daemon.terminate()
                daemon.wait(timeout=3)
    finally:
        x11.XCloseDisplay(display)


if __name__ == "__main__":
    main()
