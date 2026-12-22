"""Simulate seat activity on the private bus, including lock and logout."""
import os

import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

assert os.environ["DBUS_SYSTEM_BUS_ADDRESS"] == "unix:path=/tmp/kbd53-test/local-system"
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()
name = dbus.service.BusName("org.freedesktop.login1", bus)


class Logind(dbus.service.Object):
    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, interface, prop):
        assert interface == "org.freedesktop.login1.Session"
        active = not os.path.exists("/tmp/inactive")
        locked = os.path.exists("/tmp/locked")
        return dbus.Boolean({"Active": active, "LockedHint": locked}[prop], variant_level=1)


session = Logind(bus, "/org/freedesktop/login1/session/auto")
GLib.MainLoop().run()
