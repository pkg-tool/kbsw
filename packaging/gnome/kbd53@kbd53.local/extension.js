// The bridge exposes only layout and focus metadata. It never sees keystrokes.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import IBus from 'gi://IBus';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as Keyboard from 'resource:///org/gnome/shell/ui/status/keyboard.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const iface = `<node>
  <interface name="org.gnome.Shell.Extensions.Kbd53">
    <method name="Context">
      <arg type="s" direction="out" name="source"/>
      <arg type="t" direction="out" name="window"/>
      <arg type="s" direction="out" name="app"/>
      <arg type="b" direction="out" name="allowed"/>
    </method>
    <method name="OnPanel">
      <arg type="b" direction="out" name="inside"/>
    </method>
    <method name="Activate">
      <arg type="s" direction="in" name="source"/>
      <arg type="t" direction="in" name="window"/>
      <arg type="b" direction="out" name="accepted"/>
    </method>
  </interface>
</node>`;

export default class Kbd53 extends Extension {
    enable() {
        this._manager = Keyboard.getInputSourceManager();
        // A trip to another window and back can leave the same window ID.
        // Give each focus interval its own token, even between key events.
        this._focusToken = GLib.get_monotonic_time();
        this._windowId = global.display.focus_window?.get_stable_sequence();
        this._focusChanged = global.display.connect('notify::focus-window', () => {
            const id = global.display.focus_window?.get_stable_sequence();
            if (id === undefined || id === this._windowId)
                return;
            this._windowId = id;
            this._focusToken++;
            this._inputFocus = null;
        });
        this._bin = '/usr/bin';
        const location = this.dir.get_child('bin-dir');
        if (location.query_exists(null)) {
            const [, bytes] = location.load_contents(null);
            this._bin = new TextDecoder().decode(bytes).trim();
        }
        this._button = new PanelMenu.Button(0.5, 'kbd53');
        this._icon = new St.Icon({icon_name: 'input-keyboard-symbolic',
            style_class: 'system-status-icon'});
        this._button.add_child(this._icon);
        const menu = this._button.menu;
        this._title = new PopupMenu.PopupMenuItem('kbd53', {reactive: false});
        menu.addMenuItem(this._title);
        this._restartHint = new PopupMenu.PopupMenuItem(
            'Для проверки полей паролей перезапустите kbd53', {reactive: false});
        menu.addMenuItem(this._restartHint);
        this._start = menu.addAction('Запустить kbd53', () => this._startDaemon());
        this._auto = new PopupMenu.PopupSwitchMenuItem('Автоисправление', false);
        this._auto.connect('toggled', (_, enabled) => {
            if (!this._syncing)
                this._command('auto', enabled ? 'on' : 'off');
        });
        menu.addMenuItem(this._auto);
        this._word = menu.addAction('Исправить последнее слово', () => this._nextEdit = 'word');
        this._undo = menu.addAction('Отменить исправление', () => this._nextEdit = 'undo');
        this._pause = menu.addAction('Приостановить', () => this._command(this._paused ? 'resume' : 'pause'));
        menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        menu.addAction('Настройки', () => this._open('kbd53-ui'));
        this._quit = menu.addAction('Остановить kbd53', () => this._command('quit'));
        menu.connect('open-state-changed', (_, open) => {
            if (open) {
                this._nextEdit = null;
                this._refresh();
            }
        });
        menu.connect('menu-closed', () => this._afterClose());
        this._panelClick = 0;
        for (const actor of [this._button, menu.actor]) {
            actor.connect('captured-event', (_, event) => {
                if ([Clutter.EventType.BUTTON_PRESS, Clutter.EventType.TOUCH_BEGIN].includes(event.type()))
                    this._panelClick = GLib.get_monotonic_time();
                return Clutter.EVENT_PROPAGATE;
            });
        }
        Main.panel.addToStatusArea(this.uuid, this._button);
        this._service = Gio.DBusExportedObject.wrapJSObject(iface, this);
        this._service.export(Gio.DBus.session, '/org/gnome/Shell/Extensions/Kbd53');
        this._generation = 0;
        this._actions = [];
        this._render('');
        const daemon = 'org.kbd53.Daemon';
        this._watch = Gio.bus_watch_name(Gio.BusType.SESSION, daemon, Gio.BusNameWatcherFlags.NONE,
            () => this._refresh(), () => {
                this._generation++;
                if (this._button)
                    this._render('');
            });
        this._subscription = Gio.DBus.session.signal_subscribe(daemon,
            'org.gnome.Shell.Extensions.Kbd53', 'Changed', '/org/gnome/Shell/Extensions/Kbd53',
            null, Gio.DBusSignalFlags.NONE, () => this._refresh());
    }

    disable() {
        global.display.disconnect(this._focusChanged);
        this._inputFocus = null;
        Gio.bus_unwatch_name(this._watch);
        Gio.DBus.session.signal_unsubscribe(this._subscription);
        this._bindHotkey('');
        this._nextEdit = null;
        if (this._deferred)
            GLib.Source.remove(this._deferred);
        this._deferred = 0;
        this._button?.destroy();
        this._button = null;
        this._service?.unexport();
        this._service = null;
        this._manager = null;
    }

    _executable(name) {
        return GLib.build_filenamev([this._bin, name]);
    }

    _open(name) {
        try {
            return Gio.Subprocess.new([this._executable(name)], Gio.SubprocessFlags.NONE);
        } catch (e) {
            Main.notify('kbd53', e.message);
            return null;
        }
    }

    _startDaemon() {
        const daemon = this._open('kbd53d');
        if (!daemon)
            return;
        daemon.wait_async(null, (proc, res) => {
            proc.wait_finish(res);
            if (this._button && !proc.get_successful())
                Main.notify('kbd53', 'Не удалось запустить. Откройте настройки и выберите «Диагностика».');
        });
    }

    _afterClose() {
        // The popup can still own keyboard focus after its modal grab ends.
        // Release only our own hidden actors and never focus another window.
        if (this._deferred)
            GLib.Source.remove(this._deferred);
        this._deferred = GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
            this._deferred = 0;
            const command = this._nextEdit;
            this._nextEdit = null;
            if (!this._button || this._button.menu.isOpen || Main.modalCount)
                return GLib.SOURCE_REMOVE;
            const focus = global.stage.get_key_focus();
            if (focus && (this._button.contains(focus) || this._button.menu.actor.contains(focus)))
                global.stage.set_key_focus(null);
            if (command)
                this._command(command);
            return GLib.SOURCE_REMOVE;
        });
    }

    _bindHotkey(key) {
        if (key === this._boundKey)
            return;
        for (const action of this._actions)
            global.display.ungrab_accelerator(action);
        this._actions = [];
        this._boundKey = key;
        if (!key)
            return;
        // The daemon already handles the physical key. Prevent applications
        // from also handling the same shortcut (e.g. F12 in Chromium).
        for (const accelerator of [key, '<Shift>' + key]) {
            const action = global.display.grab_accelerator(accelerator, Meta.KeyBindingFlags.NONE);
            if (action !== Meta.KeyBindingAction.NONE) {
                Main.wm.allowKeybinding(Meta.external_binding_name_for_action(action), Shell.ActionMode.NORMAL);
                this._actions.push(action);
            }
        }
    }

    _command(...args) {
        const status = args[0] === 'status';
        const button = this._button;
        const generation = status && ++this._generation;
        try {
            const proc = Gio.Subprocess.new([this._executable('kbd53'), ...args],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE);
            proc.communicate_utf8_async(null, null, (source, res) => {
                if (button !== this._button || (status && generation !== this._generation))
                    return;
                try {
                    const [, out, err] = source.communicate_utf8_finish(res);
                    if (status) {
                        this._render(source.get_successful() ? out : '');
                        return;
                    }
                    if (!source.get_successful())
                        Main.notify('kbd53', err.trim() || 'Не удалось выполнить команду');
                    else if (out.startsWith('OK nothing'))
                        Main.notify('kbd53', 'У курсора уже нет доступного исправления.');
                } catch (e) {
                    if (!status)
                        Main.notify('kbd53', e.message);
                }
                if (!status)
                    this._refresh();
            });
        } catch (e) {
            if (!status)
                Main.notify('kbd53', e.message);
        }
    }

    _refresh() {
        if (this._button)
            this._command('status');
    }

    _render(status) {
        const running = status.startsWith('OK ');
        // Quoted application names may themselves contain " key=value".
        const fields = new Map();
        for (const [, name, value] of status.matchAll(/(\w+)=(Some\("(?:\\.|[^"\\])*"\)|\S+)/g))
            fields.set(name, value);
        const field = name => fields.get(name);
        const integrated = field('panel') === 'true';
        this._restartHint.visible = running && !integrated;
        const automatic = field('auto') === 'true';
        this._paused = field('paused') === 'true';
        const mode = this._paused ? 'Пауза' : (automatic ? 'Авто' : 'Вручную');
        this._title.label.text = running ? `kbd53  ·  ${mode}  ·  Исправлений ${field('corrections')}` : 'kbd53  ·  Остановлен';
        this._button.accessible_name = this._title.label.text;
        this._icon.icon_name = this._paused ? 'media-playback-pause-symbolic' :
            (automatic ? 'input-keyboard-symbolic' : 'document-edit-symbolic');
        this._icon.opacity = running ? 255 : 128;
        this._start.visible = !running;
        for (const item of [this._auto, this._word, this._undo, this._pause, this._quit])
            item.visible = running;
        this._syncing = true;
        this._auto.setToggleState(automatic);
        this._syncing = false;
        this._pause.label.text = this._paused ? 'Продолжить' : 'Приостановить';
        const key = field('hotkey');
        this._bindHotkey(running && !this._paused && ['Pause', 'F12'].includes(key) ? key : '');
        const hotkey = key && key.toLowerCase() !== 'off' ? key : '';
        const wordKey = key === 'DoubleShift' ? '2× левый Shift' : hotkey;
        const undoKey = key === 'DoubleShift' ? '2× правый Shift' : hotkey && 'Shift+' + hotkey;
        this._word.label.text = 'Исправить последнее слово' + (wordKey ? '    ' + wordKey : '');
        this._undo.label.text = 'Отменить исправление' + (undoKey ? '    ' + undoKey : '');
        // Changing a hovered item's sensitivity can move GNOME's keyboard
        // focus to a sibling, even if the whole popup is already hidden.
        if (this._button.menu.isOpen) {
            this._word.setSensitive(integrated && !this._paused && field('can_word') === 'true');
            this._undo.setSensitive(integrated && !this._paused && field('can_undo') === 'true');
        }
    }

    OnPanel() {
        if (this._button.menu.isOpen || this._deferred || this._nextEdit)
            return true;
        const [x, y] = global.get_pointer();
        const actor = global.stage.get_actor_at_pos(Clutter.PickMode.ALL, x, y);
        return (actor && (this._button.contains(actor) || this._button.menu.actor.contains(actor))) ||
            GLib.get_monotonic_time() - this._panelClick < 50000;
    }

    Context() {
        const window = global.display.focus_window;
        const manager = this._manager;
        const source = manager.currentSource;
        const keyboard = manager.keyboardManager;
        // Mutter 50 applies group changes asynchronously. Wait for the
        // keyboard manager's committed layout before reporting success.
        const applied = keyboard?.currentLayout;
        const ready = source?.type === 'xkb' &&
            (!keyboard || !('currentLayout' in keyboard) || applied?.id === source.id) &&
            !keyboard?.isExternal?.();
        const purpose = Main.inputMethod?._purpose;
        const hints = Main.inputMethod?._hints ?? 0;
        const sensitive = purpose === IBus.InputPurpose.PASSWORD ||
            purpose === IBus.InputPurpose.PIN ||
            (hints & (IBus.InputHints.PRIVATE | IBus.InputHints.HIDDEN_TEXT)) !== 0;
        // Shell 46 returns the stage itself when no Shell widget owns focus.
        // Newer versions return null. An actual Shell widget must still block.
        const focus = global.stage.get_key_focus();
        const allowed = !!window && !Main.sessionMode.isLocked &&
            !Main.sessionMode.isGreeter && !Main.overview.visible &&
            !Main.modalCount && (!focus || focus === global.stage) &&
            !keyboard?.isLocked?.() && !sensitive;
        const app = window?.get_gtk_application_id() ?? window?.get_wm_class() ?? '';
        // Some clients expose separate input objects for individual fields.
        // Comparing identity requires neither surrounding text nor a title.
        if (allowed) {
            const input = Main.inputMethod?.currentFocus ?? null;
            if (input && input !== this._inputFocus) {
                this._inputFocus = input;
                this._focusToken++;
            }
        }
        return [ready ? source.id : '', window ? this._focusToken : 0, app, allowed];
    }

    Activate(id, expectedWindow) {
        const [current, window, , allowed] = this.Context();
        if (!allowed || window !== expectedWindow || !current)
            return false;
        const target = Object.values(this._manager.inputSources).find(
            source => source.type === 'xkb' && source.id === id);
        if (!target)
            return false;
        if (id !== current)
            target.activate(true);
        return true;
    }
}
