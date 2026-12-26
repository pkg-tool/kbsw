// The daemon can also request the current selection on a manual shortcut.
// Neither surrounding text nor keystrokes are sent over the bus.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import IBus from 'gi://IBus';
import * as IBusManager from 'resource:///org/gnome/shell/misc/ibusManager.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as Keyboard from 'resource:///org/gnome/shell/ui/status/keyboard.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const HINTS = {
    ru: new Map([
        ['excluded', 'Исходная раскладка отключена для ручного исправления'],
        ['ambiguous', 'Выберите исходную раскладку и выделите текст снова'],
        ['word-unavailable', 'Клавиша исправления недоступна. Выберите другую в настройках'],
        ['case-unavailable', 'Клавиша регистра недоступна. Выберите другую в настройках'],
        ['restricted', 'Здесь исправления недоступны. Перейдите в обычное поле ввода'],
        ['layouts-changed', 'Раскладки изменились. Перезапустите службу в настройках'],
        ['case-layout', 'Выберите раскладку выделенного текста'],
        ['shorter-selection', 'Для надёжной замены в X11 выделите меньше текста'],
        ['app-off', 'В этом приложении исправления отключены'],
        ['app-manual', 'В этом приложении доступно только ручное исправление'],
        ['unknown-off', 'Приложение не определено. Исправления отключены'],
        ['unknown-manual', 'Приложение не определено. Доступно ручное исправление'],
    ]),
    en: new Map([
        ['excluded', 'Source layout is excluded from manual fixes'],
        ['ambiguous', 'Choose the source layout and select the text again'],
        ['word-unavailable', 'Fix key unavailable. Choose another key in Settings'],
        ['case-unavailable', 'Case key unavailable. Choose another key in Settings'],
        ['restricted', 'Fixes unavailable here. Focus a regular text field'],
        ['layouts-changed', 'Layouts changed. Restart the service in Settings'],
        ['case-layout', 'Choose the layout for the selected text'],
        ['shorter-selection', 'Select less text to replace it safely on X11'],
        ['app-off', 'Fixes are disabled in this app'],
        ['app-manual', 'Only manual fixes are allowed in this app'],
        ['unknown-off', 'App not identified. Fixes are disabled'],
        ['unknown-manual', 'App not identified. Manual fixes only'],
    ]),
};

function preferEnglish() {
    for (const locale of GLib.get_language_names()) {
        const language = locale.trim().split(/[-_.@]/, 1)[0].toLowerCase();
        if (language === 'ru')
            return false;
        if (language === 'en')
            return true;
    }
    return true;
}

const KEY_CODES = new Map([['Pause', 119], ['F12', 88]]);
const KEY_NAMES = new Map([...KEY_CODES].map(([key, code]) => [code, key]));

function privateField() {
    const purpose = Main.inputMethod?._purpose;
    const hints = Main.inputMethod?._hints ?? 0;
    return purpose === IBus.InputPurpose.PASSWORD || purpose === IBus.InputPurpose.PIN ||
        (hints & (IBus.InputHints.PRIVATE | IBus.InputHints.HIDDEN_TEXT)) !== 0;
}

const iface = `<node>
  <interface name="org.gnome.Shell.Extensions.Kbd53">
    <signal name="FocusChanged"/>
    <method name="Context">
      <arg type="s" direction="out" name="source"/>
      <arg type="t" direction="out" name="window"/>
      <arg type="s" direction="out" name="app"/>
      <arg type="b" direction="out" name="allowed"/>
    </method>
    <method name="OnPanel">
      <arg type="b" direction="out" name="inside"/>
    </method>
    <method name="OnPanelAt">
      <arg type="t" direction="in" name="pressed"/>
      <arg type="b" direction="out" name="inside"/>
    </method>
    <method name="Bindings">
      <arg type="u" direction="out" name="word"/>
      <arg type="u" direction="out" name="caseKey"/>
    </method>
    <method name="LayoutSettings">
      <arg type="a(ss)" direction="out" name="sources"/>
      <arg type="as" direction="out" name="options"/>
    </method>
    <method name="LayoutMemory">
      <arg type="s" direction="out" name="mode"/>
    </method>
    <method name="Restore">
      <arg type="t" direction="in" name="window"/>
      <arg type="s" direction="in" name="expected"/>
      <arg type="s" direction="in" name="target"/>
      <arg type="b" direction="out" name="accepted"/>
    </method>
    <method name="ClientIsX11">
      <arg type="b" direction="out" name="x11"/>
    </method>
    <method name="Selection">
      <arg type="t" direction="in" name="window"/>
      <arg type="t" direction="in" name="startUs"/>
      <arg type="t" direction="in" name="endUs"/>
      <arg type="b" direction="in" name="pointer"/>
      <arg type="b" direction="out" name="x11"/>
      <arg type="t" direction="out" name="token"/>
      <arg type="s" direction="out" name="text"/>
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
        // Shell may launch IBus after the first XKB window appears. Some
        // XKB-only sessions have the executable but no working service.
        // A missing service must not disable the switcher indefinitely.
        this._startupUntil = GLib.find_program_in_path('ibus-daemon')
            ? GLib.get_monotonic_time() + 10_000_000 : 0;
        this._inputTime = 0;
        this._inputChanged = Main.inputMethod.connect('surrounding-text-set', () => {
            this._inputTime = GLib.get_monotonic_time();
        });
        this._primaryTime = 0;
        this._selection = global.display.get_selection();
        this._ownerChanged = this._selection.connect('owner-changed', (_selection, type, owner) => {
            if (type === Meta.SelectionType.SELECTION_PRIMARY)
                this._primaryTime = owner ? GLib.get_monotonic_time() : 0;
        });
        // A trip to another window and back can leave the same window ID.
        // Give each focus interval its own token, even between key events.
        this._focusToken = GLib.get_monotonic_time();
        this._restore = null;
        this._sourceChanged = this._manager.connect('current-source-changed', () => {
            // A manual switch away and back still wins over restoration.
            this._restore = null;
        });
        this._sourcesChanged = this._manager.connect('sources-changed', () => {
            // IBus can rebuild this list without changing GSettings.
            this._restore = null;
            this._focusToken++;
        });
        this._inputSettings = new Gio.Settings({schema_id: 'org.gnome.desktop.input-sources'});
        this._settingsChanged = this._inputSettings.connect('changed', (_settings, key) => {
            // Cancel an Activate/Selection request made before the change.
            if (key === 'sources' || key === 'xkb-options') {
                this._restore = null;
                this._focusToken++;
                if (this._watchedOwner)
                    this._command('layouts');
            } else if (key === 'per-window') {
                this._restore = null;
                if (this._watchedOwner)
                    this._service.emit_signal('FocusChanged', null);
            }
        });
        this._windowId = global.display.focus_window?.get_stable_sequence();
        this._focusChanged = global.display.connect('notify::focus-window', () => {
            this._restore = null;
            const time = GLib.get_monotonic_time();
            const id = global.display.focus_window?.get_stable_sequence();
            // Opening the panel can temporarily clear focus. Keep the
            // editor's token for Word and Undo until another window wins.
            if (id === undefined || id === this._windowId)
                return;
            this._windowId = id;
            this._focusToken++;
            this._inputFocus = null;
            if (this._remember && this._daemonOwner && !this._paused && !this._inputSettings.get_boolean('per-window')) {
                const userTime = this._lastUserTime();
                const source = this._manager.currentSource;
                if (userTime && source?.type === 'xkb')
                    this._restore = {id, time, userTime, source: source.id};
            }
            // Change shortcut ownership immediately, including when a
            // restore must wait for the new client's input field.
            if (this._watchedOwner)
                this._service.emit_signal('FocusChanged', null);
        });
        // A client may reuse one Clutter input object across fields. Shell
        // reports focus-out for both real and dummy IBus contexts, but only
        // real ones produce focus-in. Count the first loss, including a move
        // to a non-editable control. Preserve the word while our menu is open.
        this._ibus = IBusManager.getIBusManager?.();
        this._ibusFocused = !!Main.inputMethod?.currentFocus;
        this._fieldIn = this._ibus?.connect('focus-in', () => {
            this._ibusFocused = true;
        });
        this._fieldOut = this._ibus?.connect('focus-out', () => {
            if (!this._ibusFocused)
                return;
            this._ibusFocused = false;
            if (this._button?.menu.isOpen)
                return;
            this._fieldChanged();
        });
        // XKB-only sessions may have no IBus panel. Clutter still reports
        // entering or leaving a private field, even when Tab cleared the
        // previous word before the client published its new input purpose.
        let sensitive = privateField();
        const checkPrivacy = () => {
            const current = privateField();
            if (sensitive === current)
                return;
            sensitive = current;
            this._fieldChanged();
        };
        this._purposeChanged = Main.inputMethod.connect('notify::content-purpose', checkPrivacy);
        this._hintsChanged = Main.inputMethod.connect('notify::content-hints', checkPrivacy);
        this._bin = '/usr/bin';
        const location = this.dir.get_child('bin-dir');
        if (location.query_exists(null)) {
            const [, bytes] = location.load_contents(null);
            this._bin = new TextDecoder().decode(bytes).trim();
        }
        this._button = new PanelMenu.Button(0.5, 'kbd53');
        this._icon = new St.Icon({icon_name: 'input-keyboard-symbolic',
            style_class: 'system-status-icon'});
        this._badge = new St.Label({text: '•', y_align: Clutter.ActorAlign.CENTER,
            style: 'font-weight: bold; padding-left: 2px;'});
        this._badge.visible = false;
        const box = new St.BoxLayout();
        box.add_child(this._icon);
        box.add_child(this._badge);
        this._button.add_child(box);
        const menu = this._button.menu;
        this._title = new PopupMenu.PopupMenuItem('kbd53', {reactive: false});
        menu.addMenuItem(this._title);
        this._restartHint = new PopupMenu.PopupMenuItem(
            'Для проверки полей паролей перезапустите kbd53', {reactive: false});
        menu.addMenuItem(this._restartHint);
        this._hint = new PopupMenu.PopupMenuItem('', {reactive: false});
        this._hint.visible = false;
        menu.addMenuItem(this._hint);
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
        this._settings = menu.addAction('Настройки', () => this._open('kbd53-ui'));
        this._quit = menu.addAction('Остановить kbd53', () => this._command('quit'));
        menu.connect('open-state-changed', (_, open) => {
            if (open) {
                this._nextEdit = null;
                this._refresh();
            }
        });
        menu.connect('menu-closed', () => this._afterClose());
        this._panelClick = 0;
        this._panelEvent = null;
        for (const actor of [this._button, menu.actor]) {
            actor.connect('captured-event', (_, event) => {
                if ([Clutter.EventType.BUTTON_PRESS, Clutter.EventType.TOUCH_BEGIN].includes(event.type())) {
                    this._panelClick = GLib.get_monotonic_time();
                    this._panelEvent = event.get_time() || Math.trunc(this._panelClick / 1000);
                }
                return Clutter.EVENT_PROPAGATE;
            });
        }
        Main.panel.addToStatusArea(this.uuid, this._button);
        this._service = Gio.DBusExportedObject.wrapJSObject(iface, this);
        this._service.export(Gio.DBus.session, '/org/gnome/Shell/Extensions/Kbd53');
        this._generation = 0;
        this._english = preferEnglish();
        this._bindings = new Map();
        this._render('');
        const daemon = 'org.kbd53.Daemon';
        this._watch = Gio.bus_watch_name(Gio.BusType.SESSION, daemon, Gio.BusNameWatcherFlags.NONE,
            (_bus, _name, owner) => {
                this._watchDaemon(owner);
                // Focus may have moved while the daemon was starting,
                // before it could claim its name and receive notifications.
                this._service.emit_signal('FocusChanged', null);
                this._refresh();
            }, () => {
                this._restore = null;
                this._watchedOwner = null;
                this._daemonOwner = null;
                this._generation++;
                if (this._button)
                    this._render('');
            });
        this._subscription = Gio.DBus.session.signal_subscribe(daemon,
            'org.gnome.Shell.Extensions.Kbd53', 'Changed', '/org/gnome/Shell/Extensions/Kbd53',
            null, Gio.DBusSignalFlags.NONE, (_bus, sender, _path, _iface, _name, args) => {
                if (this._daemonOwner && sender === this._daemonOwner &&
                    args.get_type_string() === '(uu)') {
                    const [word, caseKey] = args.deepUnpack();
                    this._bindHotkeys(KEY_NAMES.get(word), KEY_NAMES.get(caseKey));
                }
                this._refresh();
            });
    }

    disable() {
        Main.inputMethod.disconnect(this._inputChanged);
        Main.inputMethod.disconnect(this._purposeChanged);
        Main.inputMethod.disconnect(this._hintsChanged);
        this._selection.disconnect(this._ownerChanged);
        this._selection = null;
        global.display.disconnect(this._focusChanged);
        this._ibus?.disconnect(this._fieldIn);
        this._ibus?.disconnect(this._fieldOut);
        this._ibus = null;
        this._manager.disconnect(this._sourceChanged);
        this._manager.disconnect(this._sourcesChanged);
        this._inputSettings.disconnect(this._settingsChanged);
        this._inputSettings = null;
        this._restore = null;
        this._watchedOwner = null;
        this._daemonOwner = null;
        this._inputFocus = null;
        Gio.bus_unwatch_name(this._watch);
        Gio.DBus.session.signal_unsubscribe(this._subscription);
        this._bindHotkeys();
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

    _fieldChanged() {
        this._focusToken++;
        if (this._watchedOwner)
            this._service.emit_signal('FocusChanged', null);
    }

    _executable(name) {
        return GLib.build_filenamev([this._bin, name]);
    }

    _watchDaemon(owner) {
        // A different session client can claim the name while kbd53 is
        // stopped. Only the installed daemon may request a selection or restore.
        this._restore = null;
        this._watchedOwner = owner;
        this._daemonOwner = null;
        Gio.DBus.session.call('org.freedesktop.DBus', '/org/freedesktop/DBus',
            'org.freedesktop.DBus', 'GetConnectionUnixProcessID',
            new GLib.Variant('(s)', [owner]), GLib.VariantType.new('(u)'),
            Gio.DBusCallFlags.NONE, 1000, null, (bus, result) => {
                try {
                    const [pid] = bus.call_finish(result).deepUnpack();
                    if (owner === this._watchedOwner &&
                        GLib.file_read_link(`/proc/${pid}/exe`) === this._executable('kbd53d'))
                        this._daemonOwner = owner;
                } catch {
                    // The owner may have disconnected during the lookup.
                }
            });
    }

    _open(name) {
        try {
            return Gio.Subprocess.new([this._executable(name)], Gio.SubprocessFlags.NONE);
        } catch (e) {
            Main.notify('kbd53', e.message);
            return null;
        }
    }

    _t(ru, en) {
        return this._english ? en : ru;
    }

    _startDaemon() {
        const daemon = this._open('kbd53d');
        if (!daemon)
            return;
        daemon.wait_async(null, (proc, res) => {
            proc.wait_finish(res);
            if (this._button && !proc.get_successful())
                Main.notify('kbd53', this._t(
                    'Не удалось запустить. Откройте настройки и выберите «Диагностика».',
                    'Could not start. Open Settings and select Diagnostics.'));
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

    _bindHotkeys(word, caseKey) {
        const wanted = new Map([['word', word], ['case', caseKey === word ? null : caseKey]]);
        // Release changed roles before claiming either key. A swap can
        // otherwise conflict with our own previous assignment.
        for (const [role, binding] of this._bindings) {
            if (wanted.get(role) === binding.key)
                continue;
            for (const action of binding.actions)
                global.display.ungrab_accelerator(action);
            this._bindings.delete(role);
        }
        for (const [role, key] of wanted) {
            if (!KEY_CODES.has(key) || this._bindings.has(role))
                continue;
            // The daemon reads the physical key. Keep it out of the editor
            // only when the entire binding is available, including undo.
            const actions = [];
            try {
                for (const accelerator of role === 'word' ? [key, '<Shift>' + key] : [key]) {
                    const action = global.display.grab_accelerator(accelerator, Meta.KeyBindingFlags.NONE);
                    if (action === Meta.KeyBindingAction.NONE)
                        throw new Error('shortcut in use');
                    actions.push(action);
                    Main.wm.allowKeybinding(Meta.external_binding_name_for_action(action), Shell.ActionMode.NORMAL);
                }
                this._bindings.set(role, {key, actions});
            } catch {
                for (const action of actions)
                    global.display.ungrab_accelerator(action);
                console.warn(`kbd53 could not reserve ${key}`);
            }
        }
    }

    Bindings() {
        const code = role => KEY_CODES.get(this._bindings.get(role)?.key) ?? 0;
        return [code('word'), code('case')];
    }

    _command(...args) {
        const status = args[0] === 'status';
        const probe = args[0] === 'layouts';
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
                    // This probe updates the status hint and shortcut grabs.
                    // Keep the result in the menu without a desktop popup.
                    if (probe) {
                        this._refresh();
                        return;
                    }
                    if (!source.get_successful())
                        Main.notify('kbd53', err.trim() || this._t(
                            'Не удалось выполнить команду',
                            'Could not run command'));
                    else if (out.startsWith('OK nothing'))
                        Main.notify('kbd53', this._t(
                            'У курсора уже нет доступного исправления.',
                            'Nothing to fix at the cursor.'));
                } catch (e) {
                    if (!status && !probe)
                        Main.notify('kbd53', e.message);
                }
                if (!status)
                    this._refresh();
            });
        } catch (e) {
            if (!status && !probe)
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
        if (running) {
            const lang = field('lang');
            if (lang === 'en')
                this._english = true;
            else if (lang === 'ru')
                this._english = false;
        }
        const integrated = field('panel') === 'true';
        this._restartHint.label.text = this._t(
            'Для проверки полей паролей перезапустите kbd53',
            'Restart kbd53 to check password fields');
        this._restartHint.visible = running && !integrated;
        const automatic = field('auto') === 'true';
        this._paused = field('paused') === 'true';
        this._remember = field('memory') === 'on';
        const enabled = field('mode') !== 'off' && field('blocked') !== 'true';
        const autoHere = automatic && field('mode') !== 'manual';
        const mode = this._paused ? this._t('Пауза', 'Paused')
            : field('hint') === 'layouts-changed' ? this._t('Нужен перезапуск', 'Restart needed')
            : !enabled ? this._t('Отключено', 'Disabled')
                : autoHere ? this._t('Авто', 'Auto') : this._t('Вручную', 'Manual');
        const count = field('corrections');
        this._title.label.text = running
            ? (this._english
                ? `kbd53  ·  ${mode}  ·  Corrections ${count}`
                : `kbd53  ·  ${mode}  ·  Исправлений ${count}`)
            : this._t('kbd53  ·  Остановлен', 'kbd53  ·  Stopped');
        this._icon.icon_name = this._paused || !enabled ? 'media-playback-pause-symbolic' :
            (autoHere ? 'input-keyboard-symbolic' : 'document-edit-symbolic');
        this._icon.opacity = running ? 255 : 128;
        this._start.label.text = this._t('Запустить kbd53', 'Start kbd53');
        this._start.visible = !running;
        for (const item of [this._auto, this._word, this._undo, this._pause, this._quit])
            item.visible = running;
        this._auto.label.text = this._t('Автоисправление', 'Auto-correct');
        this._syncing = true;
        this._auto.setToggleState(automatic);
        this._syncing = false;
        this._pause.label.text = this._paused
            ? this._t('Продолжить', 'Resume')
            : this._t('Приостановить', 'Pause');
        this._quit.label.text = this._t('Остановить kbd53', 'Stop kbd53');
        const active = running && !this._paused && field('shortcuts') !== 'false';
        const word = active ? field('hotkey') : null;
        const caseKey = active ? field('case_key') : null;
        this._bindHotkeys(word, caseKey);
        // STATUS was produced before this refresh changed the grabs.
        // Show only combinations we actually own after the attempt.
        const wordBusy = KEY_CODES.has(word) && !this._bindings.has('word');
        const caseBusy = KEY_CODES.has(caseKey) && !this._bindings.has('case');
        const key = wordBusy ? null : word;
        const hotkey = key && key.toLowerCase() !== 'off' ? key : '';
        const wordKey = key === 'DoubleShift' ? this._t('2× левый Shift', '2× Left Shift') : hotkey;
        const undoKey = key === 'DoubleShift'
            ? this._t('2× правый Shift', '2× Right Shift')
            : hotkey && 'Shift+' + hotkey;
        this._word.label.text = this._t('Исправить последнее слово', 'Fix last word') +
            (wordKey ? '    ' + wordKey : '');
        this._undo.label.text = this._t('Отменить исправление', 'Undo fix') +
            (undoKey ? '    ' + undoKey : '');
        const rawOffer = running ? (field('offer') ?? '') : '';
        const hasOffer = /^\d{1,20}$/.test(rawOffer) && BigInt(rawOffer) > 0n &&
            BigInt(rawOffer) <= 0xffffffffffffffffn;
        const hints = this._english ? HINTS.en : HINTS.ru;
        let hint = field('hint');
        if (hint === 'word-unavailable' || hint === 'case-unavailable')
            hint = null;
        if ((!hint || hint === 'none') && (wordBusy || caseBusy))
            hint = wordBusy ? 'word-unavailable' : 'case-unavailable';
        const hintText = running && this._paused && hint === 'layouts-changed'
            ? this._t('Раскладки изменились. Сначала снимите паузу.', 'Layouts changed. Resume before restarting.')
            : running ? (hints.get(hint) ?? '') : '';
        this._hint.label.text = hintText;
        this._hint.visible = !!hintText;
        this._badge.visible = hasOffer;
        this._settings.label.text = hasOffer
            ? this._t(
                'Настройки · есть предложение в «Правила»',
                'Settings · suggestion in Rules')
            : this._t('Настройки', 'Settings');
        this._button.accessible_name = hasOffer
            ? `${this._title.label.text} · ${this._t('есть предложение в «Правила»', 'suggestion in Rules')}`
            : this._title.label.text;
        // Changing a hovered item's sensitivity can move GNOME's keyboard
        // focus to a sibling, even if the whole popup is already hidden.
        if (this._button.menu.isOpen) {
            this._word.setSensitive(integrated && !this._paused && field('can_word') === 'true');
            this._undo.setSensitive(integrated && !this._paused && field('can_undo') === 'true');
        }
    }

    OnPanelAt(pressed) {
        const now = GLib.get_monotonic_time();
        const age = now - pressed;
        if (!pressed || age < 0 || age > 400000)
            return false;
        // A fresh evdev request can precede Clutter capture. Once the
        // pointer may have moved, require a matching captured event.
        if (age < 50000)
            return this.OnPanel();
        // Clutter timestamps wrap at 32 bits of monotonic milliseconds.
        return this._panelEvent !== null && now - this._panelClick < 450000 &&
            Math.abs((Math.trunc(pressed / 1000) - this._panelEvent) | 0) < 50;
    }

    OnPanel() {
        if (this._button.menu.isOpen || this._deferred || this._nextEdit)
            return true;
        const [x, y] = global.get_pointer();
        const actor = global.stage.get_actor_at_pos(Clutter.PickMode.ALL, x, y);
        return (actor && (this._button.contains(actor) || this._button.menu.actor.contains(actor))) ||
            GLib.get_monotonic_time() - this._panelClick < 50000;
    }

    LayoutSettings() {
        // Keep the configured order and variants. A normal switch updates
        // mru-sources, which is deliberately not part of this snapshot.
        return [this._inputSettings.get_value('sources').deepUnpack(),
            this._inputSettings.get_strv('xkb-options')];
    }

    _lastUserTime() {
        try {
            const time = global.display.get_last_user_time?.();
            return Number.isInteger(time) && time >= 0 && time <= 0xffffffff ? time : null;
        } catch {
            return null;
        }
    }

    LayoutMemory() {
        if (this._inputSettings.get_boolean('per-window'))
            return 'system';
        // Shell 50 no longer exposes Meta.is_wayland_compositor().
        const wayland = Meta.is_wayland_compositor?.() ?? (GLib.getenv('XDG_SESSION_TYPE') === 'wayland');
        if (!wayland || this._lastUserTime() === null || this._manager.currentSource?.type !== 'xkb')
            return 'unavailable';
        // An unavailable IME may be missing from Shell's live list. Only
        // accept a one-to-one match with the configured XKB source IDs.
        const configured = this._inputSettings.get_value('sources').deepUnpack();
        const sources = Object.values(this._manager.inputSources ?? {});
        const ids = new Set(sources.filter(s => s.type === 'xkb').map(s => s.id));
        if (configured.length < 2 || configured.length !== sources.length ||
            !configured.every(([type, id]) => type === 'xkb' && id && ids.delete(id)))
            return 'unavailable';
        return 'available';
    }

    RestoreAsync([expectedWindow, expected, target], invocation) {
        const reply = accepted => invocation.return_value(new GLib.Variant('(b)', [accepted]));
        if (!this._daemonOwner || invocation.get_sender() !== this._daemonOwner)
            return reply(false);
        // Consume even a declined attempt. Nothing may retry it after
        // typing, a manual switch or a subsequent return to this window.
        const activation = this._restore;
        this._restore = null;
        if (!activation || this._paused || !expected || expected === target ||
            activation.source !== expected || this.LayoutMemory() !== 'available' ||
            global.display.focus_window?.get_stable_sequence() !== activation.id)
            return reply(false);
        const [current, window, app, allowed] = this.Context();
        if (!allowed || !app || !window || window !== expectedWindow || current !== expected)
            return reply(false);
        const source = Object.values(this._manager.inputSources).find(
            s => s.type === 'xkb' && s.id === target);
        const elapsed = GLib.get_monotonic_time() - activation.time;
        if (!source || elapsed < 0 || elapsed >= 100000 || this._lastUserTime() !== activation.userTime)
            return reply(false);
        // Match Shell's own window restore. Don't persist a new manual MRU.
        source.activate(false);
        return reply(true);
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
        // Shell 46 returns the stage itself when no Shell widget owns focus.
        // Newer versions return null. An actual Shell widget must still block.
        const focus = global.stage.get_key_focus();
        // On IBus startup Shell rebuilds the source list and reactivates
        // its saved MRU, even after a successful XKB switch. A later
        // reconnect still invalidates pending edits via sources-changed.
        const settled = manager._ibusReady !== false ||
            GLib.get_monotonic_time() >= this._startupUntil;
        const allowed = settled && !!window && !Main.sessionMode.isLocked &&
            !Main.sessionMode.isGreeter && !Main.overview.visible &&
            !Main.modalCount && (!focus || focus === global.stage) &&
            !keyboard?.isLocked?.() && !privateField();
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

    ClientIsX11() {
        return global.display.focus_window?.get_client_type() === Meta.WindowClientType.X11;
    }

    SelectionAsync([expectedWindow, startUs, endUs, pointer], invocation) {
        const reject = () => invocation.return_dbus_error(
            'org.gnome.Shell.Extensions.Kbd53.Unavailable', 'Selection unavailable');
        const reply = (token, text, x11 = false) =>
            invocation.return_value(new GLib.Variant('(bts)', [x11, token, text]));
        if (!this._daemonOwner || invocation.get_sender() !== this._daemonOwner || this._paused)
            return reject();
        const [source, window, , allowed] = this.Context();
        if (!allowed || !source || !window || window !== expectedWindow)
            return reject();
        const backend = global.stage.context?.get_backend() ?? Clutter.get_default_backend();
        if (backend.get_default_seat().get_keymap().get_caps_lock_state())
            return reject();
        if (this.ClientIsX11())
            return reply(0, '', true);
        const input = Main.inputMethod;
        if (!input.currentFocus)
            return reply(0, '');
        const recent = (stamp, start = startUs) =>
            stamp && stamp >= start - 5000 && stamp <= endUs + 250000;
        const fromInput = (primaryToken = 0) => {
            // The input method can keep an earlier, shorter range when
            // Select All extends a selection without changing its owner.
            if (!recent(this._inputTime, pointer ? startUs : endUs))
                return reply(primaryToken, '');
            const [text, cursor, anchor] = input.getSurroundingText();
            if (cursor === anchor)
                return reply(primaryToken, '');
            const start = Math.min(cursor, anchor);
            const end = Math.max(cursor, anchor);
            if (!Number.isInteger(start) || !Number.isInteger(end) || start < 0 ||
                end - start > 256 || typeof text !== 'string')
                return reject();
            // Clutter offsets count Unicode code points, JS indexes UTF-16.
            const chars = Array.from(text);
            if (end > chars.length)
                return reject();
            return reply(2 * start, chars.slice(start, end).join(''));
        };

        // GTK can keep a previous nonempty IM range after Select All or
        // double-click. Prefer the offer published by this gesture. Reverse
        // selections in some GTK versions have an empty PRIMARY instead.
        const stamp = this._primaryTime;
        if (!recent(stamp))
            return fromInput();
        const type = Meta.SelectionType.SELECTION_PRIMARY;
        const mime = this._selection.get_mimetypes(type)?.find(t =>
            t.toLowerCase().replace(/\s/g, '') === 'text/plain;charset=utf-8' || t === 'UTF8_STRING');
        if (!mime)
            return fromInput();
        const stream = Gio.MemoryOutputStream.new_resizable();
        const cancel = new Gio.Cancellable();
        const timeout = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
            cancel.cancel();
            return GLib.SOURCE_REMOVE;
        });
        this._selection.transfer_async(type, mime, 1025, stream, cancel, (selection, res) => {
            if (!cancel.is_cancelled())
                GLib.Source.remove(timeout);
            try {
                if (!selection.transfer_finish(res) || !this._selection ||
                    this._primaryTime !== stamp || invocation.get_sender() !== this._daemonOwner)
                    return reject();
                const [, current, , safe] = this.Context();
                if (!safe || !input.currentFocus || current !== window || stream.get_data_size() > 1024)
                    return reject();
                stream.close(null);
                // A fresh empty offer with no IM range permits the daemon
                // to check GTK's active editable range via AT-SPI.
                if (!stream.get_data_size())
                    return fromInput(2 * stamp + 1);
                const bytes = stream.steal_as_bytes().get_data();
                const text = new TextDecoder('utf-8', {fatal: true}).decode(bytes);
                if (text.includes('\0') || Array.from(text).length > 256)
                    return reject();
                return reply(2 * stamp + 1, text);
            } catch {
                return reject();
            }
        });
    }

    Activate(id, expectedWindow) {
        const [current, window, , allowed] = this.Context();
        if (!allowed || window !== expectedWindow || !current)
            return false;
        const target = Object.values(this._manager.inputSources).find(
            source => source.type === 'xkb' && source.id === id);
        if (!target)
            return false;
        this._restore = null;
        if (id !== current)
            target.activate(true);
        return true;
    }
}
