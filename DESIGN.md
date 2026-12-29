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

The service listens for session transitions separately from focus. A
bounded channel coalesces notifications. A pending notification blocks
edits and the focus generation interrupts writes already in progress.
On receipt the service drops pending actions, held keys, selection,
history, suggestions and per-app layout memory, then samples focus again.
Keys and editing commands queued before this reset cannot act on newer
text. An exception offer from the previous session cannot be reviewed
or accepted. A failed focus read leaves the service blocked.

## Choosing a layout

At startup the service snapshots usable key maps in desktop order. Saved
layouts use full XKB names such as `ru+mac` or macOS source IDs. Numeric
indices last one session. A desktop-reported name must identify exactly
one keyboard before the service can use it for an edit or restore a saved
layout. Restart after changing the desktop source list.

The [correction policy](crates/kbd53-app/src/correction.rs) supplies the
same pair filters, keyboard order, key encoding and word boundaries to the
service and the Settings preview. Both automatic and manual commands
read the detector’s dictionary snapshot. The service also checks the live
field and the platform’s ability to type each replacement.

- **Automatic correction** runs at a space or punctuation boundary.
  `layouts.pairs` limits both directions. A base code such as `ru` includes
  variants, while `=ru` selects the exact ID. An empty list allows all pairs.
  The detector considers alternative punctuation readings because the US
  comma key can type Russian `б`. It checks local word lists and Hunspell
  dictionaries through Spellbook. A recognized source word blocks dictionary
  correction. Multiple targets must agree on language, text and separator.
  If the replacement suffix and final separator both match the original,
  dictionary evidence alone cannot change the active keyboard.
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

## Short words at a space

Ordinary detection still evaluates the completed word. Its default minimum
length is three. A small list of common short words can accompany a confirmed
correction, including `z yt [jxe` → `я не хочу`. A lone `z` after a recognized
English word of at least two letters may be a label. Leave it as typed.

`general.short_words` adds an opt-in English-to-Russian exception for seven
one-letter words. Check the original and mapped characters, their case, the
physical strokes, ordinary spaces, dictionaries and explicit rules. A
conjunction may precede a preposition or the existing short-word chain.
Only a complete dictionary reading of at least three letters can authorize
the extension. A forced layout is insufficient. The exception must cover
either the entire beginning of a field or the gap between two confirmed
words. Never use it to predict a trailing letter.

When typing overlaps a pending correction, a possible connector keeps the
left word in memory without scheduling a write. The next complete word
must agree on the target. An interruption discards the plan. A pause longer
than the smaller of two seconds and `idle_reset_ms` limits how far a new
automatic correction can reach without losing the manual shortcut.

Clearing history does not prove that the caret is at a word boundary.
Track a cleared field separately from a space inserted by a successful
edit. Enter can submit a form. An undo ending with a space does not
establish a fresh field. When the input method cannot report a position,
look for an observed Select All followed by Backspace. The test field
in Settings can report its own empty state. Accept that hint only in the
identified, focused Settings app before typing starts. A real caret
mismatch still takes precedence. Two matching full words can justify a
connector without a known start.

Check the range after the final space settles, before requesting a layout
change. GNOME Shell uses cached caret and anchor offsets and counts
consecutive one-position advances. A repeated offset can indicate an
editor replacement even if the final length agrees. Only two booleans
return over D-Bus. On macOS, Accessibility reports the number of ranges
and a UTF-16 caret position. Neither platform requests the field contents.
If the range only covers the last independent correction, drop the prefix.
An even shorter range, a known selection, a restricted field or a failed
safety check vetoes the entire edit.
An editor can still make an undetectable change between observations.

Undo uses the original text of the final approved range. Only the last
word is eligible to cycle. A combined edit never offers a word exception.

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
the original case. On X11 the service checks the selection owner, focus
and acquisition timestamp on both sides of accessibility verification.
A new selection in the same window can invalidate the request.

## Applying an edit

The service drops text and gestures queued before startup or a successful
configuration reload finished. It also rejects events over 750 ms old.
This keeps a fresh shortcut from replaying letters typed in another window
while dictionaries were loading. Discarded events still update held keys.
After losing part of a word the service waits for a new word boundary.

Shortcuts wait for key release. The service uses the shorter of the gap
before Space and the estimated gap after it. A short Space after a held
letter can otherwise look like a pause. The input queue and desktop calls
can consume part of this gap. The service subtracts that time when deciding
whether it can start a switch. It measures the wait from the actual release.
Even slow typists can press the next letter immediately after Space. Direct
switching allows 80 ms for that letter. System shortcuts with IBus and
asynchronous Unicode input need 100 ms. When less than 130 ms remain
for direct delivery (180 ms for asynchronous delivery), the service waits
for a break instead. In that case it waits at least 130 or 180 ms and
allows 30 ms past the predicted next press. These delays apply only to
automatic edits. A change of pace can still bring a letter into the middle
of a rewrite. The desktop and the service use independent input queues.
Consecutive words can share an edit when the target and
recorded keys agree. Cycling waits for a 40 ms gap after key release so
rapid presses can share one rewrite. If another press arrives during a
layout switch, before typing starts, a repeated shortcut can continue from
the original keyboard. A selection is checked again. Navigation or typing
cancels the queued action. Undo restores the preceding step and ends the cycle.

For automatic correction, the [literal guard](crates/kbd53-app/src/correction.rs)
checks only the current word and the preceding tokens in the bounded
sentence buffer. It recognizes paired backticks, an ASCII assignment,
a single-token quoted JSON key, `git add` and `SELECT * FROM`. The guard
runs after explicit rules. No file or surrounding document is read for it.

Before erasing text, the service verifies the target key map, desktop sources,
focus, restrictions, held keys and input counter. It waits for confirmation
of a switch and rechecks the context. For a selection it compares the token
and text on a second read, then types over the highlight with zero Backspaces.
A manual correction, an explicit rule or disabled retyping can change only
the layout. A completed change records the previous keyboard for one undo,
independent of cycling. It creates no exception suggestion. Cycling also
collapses a highlight so later steps have a known caret.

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
events and checks the field and layout even after an erase-only pass.
The extension identifies the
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
keystrokes. Linux also samples the current field and keyboard before
continuing a split write. A partial write closes the virtual keyboard
and the next one gets time to register. The editor keeps any text
already sent. The service discards undo, reports `edit-interrupted`
and ignores the unfinished word up to a separator.

Undo cancels pending automatic work. An unavailable input method before
any switch or write permits a manual retry only after rechecking the
source, focus, layout list and queues. A failed return to the original
keyboard after a completed edit uses the same checks to preserve undo.
The service reports `layout-retained` if the correction source is still active.
An application can silently move the caret or intercept events after the checks.

## Desktop integration

- Linux reads evdev without grabbing devices and excludes its own virtual
  keyboard. libxkbcommon builds key maps. After a hardware toggle the
  service lets the desktop settle before checking the active layout.
- When logind is available, the service resolves the caller's login to a
  concrete session path and watches that path and the manager on a separate
  system bus connection. It checks sender, path and interface, including
  the owner of the logind name. Either edge of a lock, activity or sleep
  transition invalidates the old context. The service also checks Active,
  LockedHint and Remote before allowing input. A removed login or replaced
  logind owner requires a fresh service start.
- [Login identity](crates/kbd53-linux/src/window/identity.rs) uses
  [logind](https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html)
  to verify the user, graphical session, class and `seat0`. A second
  graphical login for this user prevents startup or revokes access.
  The device worker wakes on a change of generation and drops its queue,
  held keys and evdev descriptors. It checks the device seat on discovery
  and reconciliation. The output path checks the grant for every write.
  Without logind the GNOME integration lacks this per-login guarantee.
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
  Session activation, resignation, sleep and wake use a separate workspace
  observer. Each batch of up to 32 events checks console state, permissions,
  Secure Input, active field and source, then modifiers and physical input.
  Within a batch the input and focus counters are checked before every
  key-down and key-up pair. A timed-out focus or source operation that is
  still queued is cancelled. A running operation must finish before the
  caller releases its buffers. A failed Accessibility subscription can
  retry after one second even if the foreground application stays the same.
  A short screen lock can escape observation if the OS reports none of
  these changes.
  The Backspace key carries the deletion character AppKit expects.

Optional layout memory keeps up to 64 app and source ID pairs in RAM.
It requires GNOME Wayland, the updated extension, only XKB sources and
`per-window=false`. On a change of app the service and Shell recheck focus,
source and user activity within 100 ms. Restoration never retries or injects
keys. Enabling GNOME per-window switching clears the cache and hands control
to GNOME. macOS manages source changes between documents itself.

## Settings window

The shared egui window uses a sidebar at 700 points and wider. Below that
width the five sections become labelled tabs. Editors keep Save and Reload
above the scroll area. Switching sections triggers the same draft guard as
closing the window. A successful save continues to the requested destination.
An error keeps the draft available for review. Starting a confirmation
also cancels any in-flight app picker. Save and Reload inspect the draft
after processing the current frame’s input. The Mac menu bar uses the same
draft guard on Quit and reports a failed stop before allowing another try.

The service computes the live input example from a fixed table. It checks
the active source and replays a candidate through the current word planner
or automatic detector. The cache key includes the source, effective mode
and cycle setting. Reloading layouts, rules or dictionaries invalidates the
cache. The status field `example` carries a short identifier. Unknown tokens
and old services result in a generic test field. User input never becomes
an illustration. The sample is cleared together with its widget undo state
when the user clears it, changes sections or hides Settings on a Mac.

Layouts and Rules have their own preview. The editor distinguishes a
suggestion from a typed word or an explicitly chosen rule. The preview
uses the unsaved draft and does not inject keys. Display names are
localized. Layout IDs remain unchanged in matching, the CLI and the profile.

Linux listens for the desktop's color scheme on the existing session bus.
If the settings portal is unavailable, the window uses the toolkit default.
The window provides AccessKit with names for custom controls, values for
pickers and the localized window title. Under Linux the active choice is
also exposed in the AT-SPI description. See the [design study](UX-RESEARCH.md)
for reference material and test criteria.

## Controls and privacy

The [runtime](crates/kbd53-app/src/pipeline/runtime.rs) subscribes to
desktop changes before sampling focus. On shutdown or input failure it
releases shortcuts and waits for the input worker before letting go of
the socket. The [command handler](crates/kbd53-app/src/pipeline/commands.rs)
applies a preference only after the configuration write succeeds.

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
On Linux the listener reads [SO_PEERCRED](https://man7.org/linux/man-pages/man7/unix.7.html)
and checks the UID and PID before dispatching commands. A client with a
logind session must match the service login. Processes launched outside
a session scope by the user manager need a unique graphical login for
the same user. A failed lookup refuses the request.

Settings, the daemon, menus and commands share a language preference.
The default follows system language preferences on macOS. On Linux the
first nonempty value of `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` or `LANG`
supplies a colon-separated list. Try the full tag and then its parents for
each preference, ignoring case, encoding and locale modifiers. Use English
when no entry matches. An explicit `de`, `en` or `ru` in the profile overrides
the system. Each process caches system preferences at launch.

The service reports both the saved choice (`language=auto`, for example)
and its effective language (`lang=de`). The optional `system_lang` field
previews the System choice when an override is active. The Settings window
follows the service even in a different environment. Changing the
language through Settings or `LANGUAGE <code>` persists the preference before
publishing it. The operation leaves the input buffer, layouts, dictionaries,
suggestions and undo state intact. Views translate status codes at render
time. Commands use their own profile and keep machine-readable tokens stable.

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

## Adding a translation

1. Copy [en.toml](crates/kbd53-i18n/locales/en.toml) in the same directory.
   Name the file after the language tag, for example `fr.toml` or `pt-BR.toml`.
   Use a unique Rust enum variant such as `French` for `variant` and an
   autonym such as `Français` for `native_name`. The latter appears in every
   language. The file name becomes the profile and command code.
2. Translate the values in `[messages]`. Keep each key and every named
   argument, including braces. Move arguments to suit the language.
   Keep the examples, command names, field names and keyboard identifiers
   literal. Use whole sentences and counter labels that read naturally at
   zero, one and several items. Menu entries starting with `panel_` must
   fit on a single line. End the desktop keyword list with a semicolon.
3. Run `python3 scripts/sync-menus.py`. Include the generated changes to
   the GNOME extension, X11 indicator and desktop entry with the catalog.
   The Mac package reads the language list from the same directory. AppKit
   receives the current UTF-8 labels from Rust.
4. Run `python3 tests/test_localization.py` and `make verify`. Check the
   language picker, keyboard focus, mixed scripts, long names and diagnostics
   in both apps. See [the test checklist](TESTING.md#interface-languages).
   Before enabling a new script, verify fonts, shaping, line breaking,
   selection and text direction. A language that needs plural forms or a
   mirrored interface requires additional support.

The Rust build script rejects missing, extra, empty or malformed translations
and mismatched arguments. It generates `text::` functions with arguments
ordered alphabetically by placeholder name. A static label returns a borrowed
string. Formatting allocates only when arguments are present. No catalog
files are read at runtime. The Linux helpers try their own system preferences
and then English if the service omits the language or reports an unknown tag.
