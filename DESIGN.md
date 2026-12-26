# How kbd53 works

## What the switcher remembers

The service processes input, desktop notifications and commands in order.
It holds a bounded phrase, the last word, a pending edit and one undo record.
A separate reader counts physical presses and clicks while the desktop is busy.

- After 15 seconds of inactivity or a layout change, the service drops the
  phrase and pending automatic work. The last word keeps its physical keys,
  original layout, visible text and trailing separators. Single-word undo
  can survive idle time. Multiword undo expires after 15 seconds.
- A focus change, navigation, selection gesture, click, Tab, Enter, editor
  command or lost input clears edit history. Backspace can shorten an
  unfinished word. Deleting across its boundary ends tracking. If the
  beginning of a word is missing after deletion or buffer overflow, tracking
  resumes at the next boundary. Trimming a long phrase preserves whole words.
  After Select All and Backspace in the same field, tracking resumes at
  the first new letter. The desktop defines Select All as Ctrl+A on Linux
  and Command+A on macOS. A change of focus invalidates the gesture.
  In a recognized terminal, Ctrl+A can move the caret within a command.
  The service ignores selection gestures there.
- App rules use the GTK application ID or window class on Linux and the
  bundle ID on macOS. **Global** follows the automatic setting.
  **Manual only** allows explicit commands and undo. **Off** releases
  shortcuts and disables history. Unknown IDs inherit the strictest mode.
  Pausing clears history, suggestions and remembered layouts.
- The main settings page has a live typing sample. While a secondary page
  has focus, the UI asks the service to leave its inputs untouched. The
  service checks the settings app ID, or the input context on IBus alone.
  The guard expires after five seconds unless the UI renews it.

## Choosing a layout

At startup the service snapshots usable key maps in desktop order. Saved
layouts use full XKB names such as `ru+mac` or macOS source IDs. Numeric
indices last one session. Restart after changing the desktop source list.

- **Automatic correction** runs at a space or punctuation boundary.
  `layouts.pairs` limits both directions. A base code such as `ru` includes
  variants, while `=ru` selects the exact ID. An empty list allows all pairs.
  The detector considers alternative punctuation readings because the US
  comma key can type Russian `б`. It checks local word lists and Hunspell
  dictionaries through Spellbook. A recognized source word blocks dictionary
  correction. Multiple targets must agree on language, text and separator.
- **Rules** match the typed spelling case-insensitively before dictionary
  lookup. Any matching **Keep** vetoes an automatic edit. **Use layout**
  favors an exact match, then the longest prefix. A tie between different
  targets cancels the edit. The target must be unique, available, different
  from the source and allowed by the pair filter. Only an exact rule can
  override the minimum length. Checks for identifiers, unsafe separators
  and unmapped keys still apply.
- **Manual word correction** prefers a dictionary match, then the next
  layout in desktop order. **Cycling** follows that order using the original
  keys at every step. `layouts.manual` filters word correction, cycling and
  selection by exact ID. An empty list includes all sources. The original
  source and at least one alternative must be available. Phrase conversion
  and explicit layout switches use the full list.

## Selection and case

For a pointer gesture, Shift with navigation or Select All, the service
records timing and focus. Tab and Ctrl+D clear this state because they can
change the field or add cursors. A focus notification during a click clears
all text history. Between eligible fields, the button press time survives
until release so the new field can confirm a fresh selection. Only a word
or case command requests text.
A missing or invalid range ends the request without editing a previous word.

Selections must fit on one line within 256 Unicode characters. Layout
correction requires letters. If the active layout can encode the entire
range, it determines the keys. Otherwise all viable sources must agree on
the keys. Correction advances to the next compatible layout even with
cycling off. **Change case** uppercases a selection or lowercases uppercase
text. Both forms must be typeable on the active keyboard. Word undo restores
the original case.

## Applying an edit

The service drops text and gestures queued before startup or a successful
configuration reload finished. It also rejects events over 750 ms old.
This keeps a fresh shortcut from replaying letters typed in another window
while dictionaries were loading. Discarded events still update held keys.
After losing part of a word the service waits for a new word boundary.

Shortcuts wait for key release. The service uses the shorter of the gap
before Space and the estimated gap after it. A short Space after a held
letter can otherwise look like a pause. Direct switching waits 130 ms
when this gap is under 40 ms and starts immediately otherwise. Switching
with a system shortcut and IBus, or committing non-ASCII text through an
asynchronous input method, waits 180 ms for gaps under 180 ms and 100 ms
otherwise. These delays apply only to automatic edits.
Consecutive words can share an edit when the target and
recorded keys agree. Cycling waits for a 40 ms gap after key release so
rapid presses can share one rewrite. If another press arrives during a
layout switch, before typing starts, a repeated shortcut can continue from
the original keyboard. A selection is checked again. Navigation or typing
cancels the queued action. Undo restores the preceding step and ends the cycle.

Before erasing text, the service verifies the target key map, desktop sources,
focus, restrictions, held keys and input counter. It waits for confirmation
of a switch and rechecks the context. For a selection it compares the token
and text on a second read, then types over the highlight with zero Backspaces.
Identical text can require just a layout switch. Cycling also collapses a
highlight so later steps have a known caret.

When a keyboard snapshot changes, the service clears edit history and
per-app layout memory, releases reserved shortcuts and reports
`hint=layouts-changed`. A temporary failure to query the desktop alone
does not request a restart. macOS, X11 and the GNOME Shell snapshot can
confirm when the original list and maps match again. With a dconf or
keyfile change alone, the service requires a restart.

Linux uses uinput and macOS uses Quartz. Up to 60 Linux input events can
share a write, including Backspaces. Larger writes use batches of up to
24 events. A separate erase pass longer than 15 characters sends four
Backspaces per batch with a 3 ms pause between batches.

On X11, Xwayland and older GNOME Wayland sessions, GTK can deliver
Unicode text before a previous Backspace or space. Before each transition
from a direct key to a non-ASCII character, kbd53 allows 50 ms for pending
events and checks the field and layout between words. The extension identifies the
active window type. An older extension gets the same delay until sign-in.
On GNOME 46 with IBus we observed this reordering even in a native GTK 4
entry without an X server. The service uses the same conservative timing
when the startup probe cannot confirm that Shell mirrors XKB to IBus.
With IBus alone, X focus on Mutter's own window identifies a native
Wayland client for timing purposes only.

Before switching, the service estimates the scheduled pauses for the
edit and its undo, including a separate erase pass. It allows for
cycling back at the caret even if the first edit replaces a selection.
If either estimate exceeds 750 ms, the service keeps the highlight and
suggests selecting less text. This bounds scheduled delays. An X server
or compositor reply cannot confirm when a busy editor applied a key.

Both platforms check for fresh input between batches of complete
keystrokes. Once writing starts, an interruption stops further output
and discards undo. The editor keeps any text already sent.
An application can silently move the caret or intercept events after the checks.

## Desktop integration

- Linux reads evdev without grabbing devices and excludes its own virtual
  keyboard. libxkbcommon builds key maps. After a hardware toggle the
  service lets the desktop settle before checking the active layout.
- The GNOME Shell extension reports the committed source, focus token, app
  and field restrictions via D-Bus. For selection requests it verifies the
  daemon executable and caller. A fresh PRIMARY offer takes precedence over
  a potentially stale input method range. Shell can also extract the slice
  between cursor and anchor. Only the selected text reaches the daemon.
  While IBus starts, Shell can replace the active keyboard. The extension
  defers edits until IBus is ready, for up to ten seconds if it is installed.
  Subsequent changes to the set of sources invalidate pending edits.
  IBus focus loss and changes to Clutter's private input flags invalidate
  the old field even when the window stays the same. The kbd53 menu can
  temporarily take focus. Slow clicks are matched to the time of a captured
  panel event. Background focus checks allow up to 400 ms for menu opening.
  The context checks before editing retain the 150 ms deadline.
- GNOME Wayland without the extension requires exactly two XKB sources.
  kbd53 checks the running Shell version over D-Bus. Earlier Shell releases
  [kept IBus on the US engine](https://github.com/GNOME/gnome-shell/blob/46.0/js/ui/status/keyboard.js)
  across XKB layout changes. The fallback needs the XKB reporting in
  [48.8](https://github.com/GNOME/gnome-shell/blob/48.8/js/ui/status/keyboard.js),
  [49.3](https://github.com/GNOME/gnome-shell/blob/49.3/js/ui/status/keyboard.js)
  or a later release on either branch, or 50 and above.
  It uses a system shortcut with IBus readback. A transient match can
  precede the keymap change in the editor. The service rechecks the
  target across a 17 ms interval. An IBus context can span
  several fields. A ContentType notification from the IBus owner advances
  the focus token even if the context ID stays the same. The notification
  can invalidate stale edits but cannot prove which field has focus.
  App IDs and reliable protected-field detection are unavailable.
  XFixes tracks PRIMARY ownership through Xwayland without fetching text.
- GNOME on X11 also prefers the extension when available. The native X11
  backend switches XKB groups directly. For X11 and extension-backed
  Xwayland selections the PRIMARY owner must belong to the focused client.
  Its acquisition time must match the gesture. Transfers have time and size
  limits. An existing AT-SPI bus can confirm an editable GTK range or recover
  a backward selection. An incomplete scan of a live registry blocks the edit.
  Known terminals are excluded from selection edits. PRIMARY can outlive
  a highlight and cannot establish editability.
- macOS maps Quartz events to physical key positions and marks synthetic
  events to prevent feedback. TIS and UCKeyTranslate supply layout data.
  Secure input, protected fields, unsupported sources, IMEs and typing with
  Caps Lock active interrupt tracking. Accessibility checks the external
  window, writable field and selected UTF-16 range. AppKit and TIS run on
  the main queue. A workspace observer tracks application changes. An
  Accessibility observer follows the active app's focused window and field.
  Focus events invalidate pending edits even when the keyboard stays idle.
  Each batch of synthetic input checks the focus generation and user input.
  The Backspace key carries the deletion character AppKit expects.

Optional layout memory keeps up to 64 app and source ID pairs in RAM.
It requires GNOME Wayland, the updated extension, only XKB sources and
`per-window=false`. On a change of app the service and Shell recheck focus,
source and user activity within 100 ms. Restoration never retries or injects
keys. Enabling GNOME per-window switching clears the cache and hands control
to GNOME. macOS manages source changes between documents itself.

## Controls and privacy

Linux runs `kbd53d` separately. On macOS the service runs inside `kbd53.app`
so permissions belong to the app. The settings window uses eframe and egui.
GNOME Shell, AppIndicator and NSStatusItem provide desktop controls.
The word key and its Shift combination are reserved together. The case
key needs only its unmodified binding. GNOME Shell and X11 report which
bindings succeeded. IBus alone cannot reserve them. The macOS event tap
leaves enabled system shortcuts alone when the system list is available.
It cannot enumerate bindings in other apps. A conflict with one command
leaves the other available.

Double Shift for correction and undo and the optional double right Option
for case on macOS share a tap detector. It keeps one pending tap and treats
another key, a pointer event or a context reset as an interruption. Each
press and the gap between taps may last up to 330 ms. Modifier events pass
through to the OS, so the user must choose an unused gesture.

The CLI uses a mode 0600 Unix socket in `XDG_RUNTIME_DIR` on Linux. macOS
and the Linux fallback use a private directory under `/tmp`.

Settings, the daemon, menus and commands share a language preference.
The default follows system language preferences on macOS. On Linux the
first nonempty value of `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` or `LANG`
supplies the language list. The first supported language wins, with English
as the fallback. An explicit `ru` or `en` in the configuration overrides it.
This setting has no effect on text detection or the order of keyboards.

The Linux tray helper sends commands and polls the service on one worker.
GTK applies the replies on its main loop. During selection checks the service
can query every GTK process through AT-SPI, including the tray itself. Keeping
the loop responsive prevents the two processes from waiting on each other.

With suggestions enabled, undoing the same automatic single-word correction
twice in kbd53 can trigger an offer. The service tracks up to 64 fingerprints
of spelling and layout direction. A single offer holds the proposed word for
up to five minutes. Status exposes its ID. A socket client can request the
word for review. Only acceptance saves an exact **Keep** rule. Corrections
use no clipboard or network. Diagnostics omit typed and selected text,
rule patterns and suggested words.

See the [user guide](README.md) and [verification instructions](TESTING.md).
