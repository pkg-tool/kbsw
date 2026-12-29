// Test-only Shell extension, registered in the throwaway home by inside.sh.
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as Keyboard from 'resource:///org/gnome/shell/ui/status/keyboard.js';
import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import Clutter from 'gi://Clutter';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';

const iface = `<node><interface name="org.gnome.Shell.Extensions.Kbd53Test">
<method name="Keys"><arg type="a(ub)" direction="in"/></method>
<method name="Move"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
<method name="Click"><arg type="b" direction="in"/></method>
<method name="Info"><arg type="s" direction="out"/></method>
<method name="Panel"><arg type="s" direction="out"/></method>
<method name="DelayNextOpen"/>
<method name="HoldUndo"><arg type="b" direction="in"/></method>
<method name="PerWindow"><arg type="b" direction="in"/></method>
<method name="AddGerman"/>
<method name="Focus"><arg type="u" direction="in"/></method>
<method name="Shot"><arg type="s" direction="in"/></method>
</interface></node>`;

function center(actor) {
    const [x, y] = actor.get_transformed_position();
    const [w, h] = actor.get_transformed_size();
    return [Math.round(x + w / 2), Math.round(y + h / 2)];
}

function shortcutInfo(item) {
    const key = item.shortcut;
    const info = {label: item.label.text, key: key.text, visible: key.visible, name: item.accessible_name};
    // Measure both children in row coordinates, independent of popup animation.
    if (key.mapped) {
        const {x1, x2} = key.get_allocation_box();
        info.bounds = [item.label.get_allocation_box().x2, x1, x2];
    }
    return info;
}

export default class Fixture extends Extension {
    enable() {
        if (GLib.getenv('KBD53_ISOLATED') !== '1' || GLib.getenv('HOME') !== '/tmp/kbd53-test')
            throw Error('private GNOME required');
        const backend = global.stage.context?.get_backend() ?? Clutter.get_default_backend();
        const seat = backend.get_default_seat();
        this._test = Gio.DBusExportedObject.wrapJSObject(iface, this);
        this._test.export(Gio.DBus.session, '/org/gnome/Shell/Extensions/Kbd53Test');
        this.key = seat.create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
        this.ptr = seat.create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE);
        this.timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 450, () => {
            Main.overview.hide();
            this.timer = 0;
            return GLib.SOURCE_REMOVE;
        });
    }

    disable() {
        this.HoldUndo(false);
        if (this.timer)
            GLib.Source.remove(this.timer);
        this._test?.unexport();
        this._test = this.key = this.ptr = null;
    }

    Keys(events) {
        for (const [k, down] of events) {
            const state = down ? Clutter.KeyState.PRESSED : Clutter.KeyState.RELEASED;
            this.key.notify_key(GLib.get_monotonic_time(), k, state);
        }
        // The IBus test queues Caps, Caps, Shift, Shift in one call. Hold
        // this compositor frame while its two group changes are pending.
        if (events.length === 8 && events[0][0] === 58 && events[2][0] === 58)
            GLib.usleep(14000);
    }

    Move(x, y) {
        this.ptr.notify_absolute_motion(GLib.get_monotonic_time(), x, y);
    }

    Click(down) {
        const state = down ? Clutter.ButtonState.PRESSED : Clutter.ButtonState.RELEASED;
        this.ptr.notify_button(GLib.get_monotonic_time(), 1, state);
    }

    PerWindow(enabled) {
        const settings = new Gio.Settings({schema_id: 'org.gnome.desktop.input-sources'});
        settings.set_boolean('per-window', enabled);
    }

    AddGerman() {
        // Change the list inside Shell. A keyfile backend in an isolated
        // container can lack the file monitor for external gsettings writes.
        const settings = new Gio.Settings({schema_id: 'org.gnome.desktop.input-sources'});
        const sources = settings.get_value('sources').deepUnpack();
        sources.push(['xkb', 'de']);
        settings.set_value('sources', new GLib.Variant('a(ss)', sources));
        Gio.Settings.sync();
    }

    Focus(id) {
        for (const actor of global.get_window_actors()) {
            const window = actor.meta_window;
            if (window.get_stable_sequence() === id) {
                window.activate(global.get_current_time());
                return;
            }
        }
        throw Error('missing test window');
    }

    Info() {
        const window = global.display.focus_window;
        const rect = window?.get_frame_rect();
        const focus = global.stage.get_key_focus();
        return JSON.stringify({title: window?.get_title(), wm: window?.get_wm_class(),
            id: window?.get_stable_sequence(),
            display: GLib.getenv('DISPLAY'), auth: GLib.getenv('XAUTHORITY'),
            layout: Keyboard.getInputSourceManager().currentSource?.id,
            inputReady: !GLib.find_program_in_path('ibus-daemon') ||
                Keyboard.getInputSourceManager()._ibusReady !== false,
            x: rect?.x, y: rect?.y, overview: Main.overview.visible, modal: Main.modalCount,
            focus: focus?.constructor.name, stageOwnsFocus: focus === global.stage,
            locked: Main.sessionMode.isLocked, greeter: Main.sessionMode.isGreeter,
            purpose: Main.inputMethod?._purpose, hints: Main.inputMethod?._hints});
    }

    HoldUndo(hold) {
        if (this.undoAction)
            global.display.ungrab_accelerator(this.undoAction);
        this.undoAction = 0;
        if (hold) {
            this.undoAction = global.display.grab_accelerator('<Shift>Pause', Meta.KeyBindingFlags.NONE);
            if (this.undoAction === Meta.KeyBindingAction.NONE)
                throw Error('failed to reserve Shift+Pause for fixture');
        }
    }

    DelayNextOpen() {
        const menu = Main.extensionManager.lookup('kbd53@kbd53.local').stateObj._button.menu;
        const id = menu.connect('open-state-changed', (_, open) => {
            if (open) {
                menu.disconnect(id);
                GLib.usleep(200000);
            }
        });
    }

    Panel() {
        const e = Main.extensionManager.lookup('kbd53@kbd53.local')?.stateObj;
        const b = e?._button;
        if (!b)
            return 'null';
        const bindings = [...e._bindings.values()].reduce((n, item) => n + item.actions.length, 0);
        return JSON.stringify({open: b.menu.isOpen, bindings, icon: center(e._icon), mode: e._icon.mode,
            key: e._bindings.get('word')?.key ?? '', caseKey: e._bindings.get('case')?.key ?? '',
            button: center(b), word: center(e._word), undo: center(e._undo), auto: center(e._auto),
            pause: center(e._pause), title: e._title.label.text, hint: e._hint.label.text,
            settings: e._settings.label.text, correction: e._word.label.text, autoLabel: e._auto.label.text,
            shortcuts: [shortcutInfo(e._word), shortcutInfo(e._undo)],
            wordOn: e._word.sensitive, undoOn: e._undo.sensitive, active: e._auto.state});
    }

    Shot(name) {
        if (!/^[a-z-]+$/.test(name))
            throw Error('invalid screenshot name');
        const stream = Gio.File.new_for_path('/results/' + name + '.png')
            .replace(null, false, Gio.FileCreateFlags.NONE, null);
        const shot = new Shell.Screenshot();
        // The README uses the settings window without the surrounding desktop.
        const frame = global.display.focus_window?.get_frame_rect();
        const capture = frame && (name === 'settings-dark' || name === 'settings-light')
            ? shot.screenshot_area(frame.x, frame.y, frame.width, frame.height, stream)
            : shot.screenshot(false, stream);
        capture.then(() => stream.close(null))
            .catch(e => console.log('Screenshot error', e.message));
    }
}
