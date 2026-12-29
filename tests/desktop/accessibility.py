"""Probe the AT-SPI tree of the settings PID in the private Wayland test."""
import os

import dbus

from driver import cmd

# Stable AT-SPI role IDs. No additional GI bindings required.
CHECK_BOX, COMBO_BOX, FRAME, TOGGLE_BUTTON, ENTRY = 7, 11, 23, 62, 79
ACCESSIBLE = "org.a11y.atspi.Accessible"
PROPERTIES = "org.freedesktop.DBus.Properties"
ROOT = "/org/a11y/atspi/accessible/root"


def check_accessibility(bus, ui, wait):
    assert os.environ["DBUS_SYSTEM_BUS_ADDRESS"] == "unix:path=/tmp/kbd53-test/local-system"
    launcher = bus.get_object("org.a11y.Bus", "/org/a11y/bus", introspect=False)
    status = dbus.Interface(launcher, PROPERTIES)
    original = status.Get("org.a11y.Status", "IsEnabled")
    try:
        # Activate AT-SPI after the app starts. Leave ScreenReaderEnabled alone.
        status.Set("org.a11y.Status", "IsEnabled", dbus.Boolean(True, variant_level=1))
        conn = dbus.bus.BusConnection(launcher.GetAddress(dbus_interface="org.a11y.Bus"))

        def obj(name, path):
            return conn.get_object(name, path, introspect=False)

        registry = dbus.Interface(obj("org.a11y.atspi.Registry", ROOT), ACCESSIBLE)
        daemon = dbus.Interface(obj("org.freedesktop.DBus", "/org/freedesktop/DBus"), "org.freedesktop.DBus")

        def tree(name, path):
            node = obj(name, path)
            interface = dbus.Interface(node, ACCESSIBLE)
            role = interface.GetRole()
            if role in (CHECK_BOX, COMBO_BOX, FRAME, TOGGLE_BUTTON, ENTRY):
                label = dbus.Interface(node, PROPERTIES).Get(ACCESSIBLE, "Name")
                yield (role, label), node
            for child in interface.GetChildren():
                yield from tree(*child)

        nodes = {}

        def ready(role, label, value=None):
            try:
                for name, path in registry.GetChildren():
                    if daemon.GetConnectionUnixProcessID(name) != ui.pid:
                        continue
                    nodes.clear()
                    nodes.update(tree(name, path))
                    node = nodes.get((role, label))
                    return node and (value is None or
                                     dbus.Interface(node, PROPERTIES).Get(ACCESSIBLE, "Description") == value)
            except dbus.DBusException as exc:
                # A page may refresh between GetChildren and GetRole.
                if exc.get_dbus_name() != "org.freedesktop.DBus.Error.UnknownObject":
                    raise
            return False

        def activate(label):
            node = nodes[TOGGLE_BUTTON, label]
            assert node.DoAction(dbus.Int32(0), dbus_interface="org.a11y.atspi.Action")

        for lang, title, entry, automatic, short_words, picker, selected in (
            ("ru", "Настройки kbd53", "Проверка ввода", "Автоисправление",
             "Короткие слова (EN → RU)", "Язык интерфейса", "Русский"),
            ("de", "kbd53-Einstellungen", "Hier ausprobieren", "Autokorrektur",
             "Kurze Wörter (EN → RU)", "Sprache der Oberfläche", "Deutsch"),
            ("en", "kbd53 Settings", "Try it here", "Auto-correct",
             "Short words (EN → RU)", "Interface language", "English"),
            ("auto", "Настройки kbd53", "Проверка ввода", "Автоисправление",
             "Короткие слова (EN → RU)", "Язык интерфейса", "Авто · Русский"),
        ):
            assert cmd("language", lang) == "OK language=" + lang
            # Each node is a separate D-Bus round trip. A language update
            # can land between reading the window and its last child.
            required = {(FRAME, title), (CHECK_BOX, automatic), (CHECK_BOX, short_words), (ENTRY, entry)}
            wait(lambda: ready(COMBO_BOX, picker, selected) and required.issubset(nodes), 5)
            assert "org.a11y.atspi.Text" in nodes[ENTRY, entry].GetInterfaces(dbus_interface=ACCESSIBLE)
            print("PASS AT-SPI window, entry, checkboxes and language picker", lang, selected)

        activate("Правила")
        required = {(COMBO_BOX, "Тип совпадения"), (COMBO_BOX, "Действие правила"),
                    (TOGGLE_BUTTON, "Исправление")}
        wait(lambda: ready(ENTRY, "Введите слово") and required.issubset(nodes), 4)
        activate("Исправление")
        wait(lambda: ready(ENTRY, "Проверка ввода"), 4)
        print("PASS AT-SPI Action.DoAction opened the rules editor and returned to Correction")
    finally:
        status.Set("org.a11y.Status", "IsEnabled", original)
