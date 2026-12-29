"""Exercise logind lookups and signals on the isolated desktop's private bus."""
import os
import time

import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

assert os.environ["DBUS_SYSTEM_BUS_ADDRESS"] == "unix:path=/tmp/kbd53-test/local-system"
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()
ROOT = "/org/freedesktop/login1"
PATH = ROOT + "/session/c1"
MANAGER = "org.freedesktop.login1.Manager"
SESSION = "org.freedesktop.login1.Session"
PROPERTIES = "org.freedesktop.DBus.Properties"
TEST = "org.kbd53.TestLogin"
SECOND = ROOT + "/session/c2"
state = {"Active": True, "LockedHint": False, "Remote": False, "PreparingForSleep": False,
         "SecondLogin": False, "OtherSeat": False, "Console": False, "Unscoped": False}
processes = {}
fail_once = set()


def seat():
    return "seat1" if state["OtherSeat"] else "seat0"


def kind():
    return "tty" if state["Console"] else os.environ["XDG_SESSION_TYPE"]


class Session(dbus.service.Object):
    @dbus.service.method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, interface, prop):
        assert interface == SESSION
        if prop == "Id":
            if prop in fail_once:
                fail_once.remove(prop)
                time.sleep(0.20)  # Simulate a slow first lookup at login.
            return dbus.String("c2" if self is second else "c1", variant_level=1)
        if prop == "Type":
            return dbus.String(kind(), variant_level=1)
        if prop == "Class":
            return dbus.String("user", variant_level=1)
        assert prop in ("Active", "LockedHint", "Remote")
        return dbus.Boolean(state[prop], variant_level=1)

    @dbus.service.signal(PROPERTIES, signature="sa{sv}as")
    def PropertiesChanged(self, interface, changed, invalidated):
        pass


class Manager(dbus.service.Object):
    @dbus.service.method(MANAGER, in_signature="s", out_signature="o")
    def GetSession(self, session_id):
        if session_id == "c2" and state["SecondLogin"]:
            return SECOND
        assert session_id == "c1"
        return PATH

    @dbus.service.method(MANAGER, in_signature="u", out_signature="o")
    def GetSessionByPID(self, pid):
        session_id = processes.get(pid, "" if state["Unscoped"] else "c1")
        if not session_id:
            raise dbus.exceptions.DBusException(
                "No session scope", name="org.freedesktop.login1.NoSessionForPID")
        return SECOND if session_id == "c2" else PATH

    @dbus.service.method(MANAGER, in_signature="", out_signature="a(susso)")
    def ListSessions(self):
        rows = [("c1", os.getuid(), "test", seat(), PATH)]
        if state["SecondLogin"]:
            rows.append(("c2", os.getuid(), "test", "seat0", SECOND))
        return rows

    @dbus.service.method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, interface, prop):
        assert interface == MANAGER and prop == "PreparingForSleep"
        if prop in fail_once:
            fail_once.remove(prop)
            raise dbus.exceptions.DBusException(
                "Transient startup failure", name="org.freedesktop.DBus.Error.NoReply")
        return dbus.Boolean(state[prop], variant_level=1)

    @dbus.service.signal(MANAGER, signature="b")
    def PrepareForSleep(self, sleeping):
        pass

    @dbus.service.signal(MANAGER, signature="so")
    def SessionRemoved(self, session_id, path):
        pass

    @dbus.service.signal(MANAGER, signature="so")
    def SessionNew(self, session_id, path):
        pass

    @dbus.service.method(TEST, in_signature="us", out_signature="")
    def SetProcess(self, pid, session_id):
        assert pid > 0 and session_id in ("", "c1", "c2")
        processes[pid] = session_id

    @dbus.service.method(TEST, in_signature="", out_signature="")
    def Remove(self):
        # Leave the old path answering queries to detect accidental re-use.
        self.SessionRemoved("c1", PATH)

    @dbus.service.method(TEST, in_signature="", out_signature="")
    def Reacquire(self):
        # A loss of the well-known name must still invalidate the login
        # when both the unique connection and the session path survive.
        bus.release_name("org.freedesktop.login1")
        bus.request_name("org.freedesktop.login1")

    @dbus.service.method(TEST, in_signature="", out_signature="")
    def FailFirstQueries(self):
        fail_once.update(("Id", "PreparingForSleep"))

    @dbus.service.method(TEST, in_signature="sb", out_signature="")
    def Change(self, key, value):
        assert key in state
        state[key] = bool(value)
        if key == "PreparingForSleep":
            self.PrepareForSleep(value)
        elif key == "SecondLogin":
            if value:
                self.SessionNew("c2", SECOND)
            else:
                self.SessionRemoved("c2", SECOND)
        elif key == "OtherSeat":
            session.PropertiesChanged(SESSION, {}, ["Seat"])
        elif key == "Console":
            session.PropertiesChanged(SESSION, {"Type": dbus.String(kind())}, [])
        elif key == "Unscoped":
            pass
        else:
            session.PropertiesChanged(SESSION, {key: dbus.Boolean(value)}, [])

    @dbus.service.method(TEST, in_signature="s", out_signature="")
    def Pulse(self, key):
        # Both signals are emitted in one call. A poll always sees the old state.
        before = state[key]
        self.Change(key, not before)
        self.Change(key, before)


manager = Manager(bus, ROOT)
auto = Session(bus, ROOT + "/session/auto")
session = Session(bus, PATH)
second = Session(bus, SECOND)
name = dbus.service.BusName("org.freedesktop.login1", bus)
GLib.MainLoop().run()
