"""One text entry and one password control in an isolated GTK window."""
import json
import os

import gi

assert os.getenv("KBD53_ISOLATED") == "1"
gi.require_version("Gtk", "4.0")
from gi.repository import Gdk, Gtk


def build(app):
    window = Gtk.ApplicationWindow(application=app, title='kbd53 · ""', default_width=425)
    window.set_decorated(False)  # Keep the drag coordinates independent of titlebar themes.
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=15)
    window.set_child(box)
    entry = Gtk.Entry(placeholder_text="Текст")
    def received(_controller, key, _code, _mods):
        if key == Gdk.KEY_F12:
            print("F12 delivered", flush=True)
        return False

    keys = Gtk.EventControllerKey()
    keys.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
    keys.connect("key-pressed", received)
    window.add_controller(keys)
    private = Gtk.PasswordEntry(placeholder_text="Приватное поле")
    readonly = Gtk.Entry(text="ghbdtn", editable=False)
    focus = Gtk.EventControllerFocus()
    focus.connect("enter", lambda *_: window.set_title("read-only"))
    readonly.add_controller(focus)
    for item in (entry, private, readonly):
        box.append(item)
    entry.connect("changed", lambda e: window.set_title("kbd53 · " + json.dumps(e.get_text())))

    def verify(e):
        window.set_title("protected-ok" if e.get_text() == "ghbdtn " else "protected")

    private.connect("changed", verify)
    window.present()
    entry.grab_focus()


app = Gtk.Application(application_id="org.kbd53.TestInput")
app.connect("activate", build)
app.run()
