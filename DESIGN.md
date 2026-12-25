# How kbd53 works

## What the switcher remembers

The service owns the input history, pending edit and one undo record. It
processes keyboard events, commands and signals in order. A separate input
reader counts physical presses and clicks even while the desktop is busy.

- **Automatic correction** uses recent keystrokes and local dictionaries.
  A comma on a US keyboard can stand for the Russian letter «б». The core
  checks possible word boundaries against both layouts. It uses word lists
  and Hunspell dictionaries through Spellbook on Linux and macOS.
- **Manual correction** keeps the last word next to the caret. After 15
  seconds of inactivity or a layout switch the service discards the phrase
  and cancels pending automatic work. It retains the word's physical keys,
  original layout, visible text and trailing separators. For example, two
  Caps Lock taps followed by the configured shortcut still fix `ghbdtn`.
- **Selected text** takes priority when the user explicitly highlights a
  range and invokes the word shortcut. A click, drag or selection key clears
  the old history. Only the gesture times and focus are tracked until the
  shortcut arrives. The service accepts a single line of up to 256 Unicode
  characters with letters, all representable by one source layout. It tries
  the current layout first, then the other configured sources in order.
  The resulting physical keys advance to the next compatible layout even
  with cycling disabled. A selection made automatically by Tab is ignored.
  Ctrl+D has editor-specific meanings and can add multiple cursors, so it
  invalidates the remembered range.
- **Cycling** uses the original keys for each step, including when a letter
  becomes punctuation. Several queued gestures need a single rewrite.
  Undo returns to the preceding step and ends the cycle. A single-word undo
  can survive a pause. Multiword undo expires with the phrase.
- **Context changes** invalidate the word, pending work and undo. These
  include observed focus changes, cursor movement, selection, ordinary
  clicks, Enter, Tab, editor commands and lost input. A deletion within an
  unfinished word can be tracked. Deleting across its boundary ends tracking.
  Returning to a field or document never restores discarded history.

## Applying an edit

Manual shortcuts wait for all keys to be released. During fast typing an
automatic edit waits a further 48–100 ms. Consecutive words that need the
same layout can share one correction if the recorded strokes still match.

Before erasing text, kbd53 checks the focus, held keys, input counter and
whether the target layout can type the replacement. It waits for the
desktop to confirm the layout and checks the context again. For a selection,
it also compares the range identity and text with a second reading, then
types directly over the highlight with zero Backspaces. A stale selection
cancels the command. Cycling and undo use the new caret after replacement.
With cycling disabled, an identical result only switches the keyboard.
Linux injects input through uinput and macOS uses Quartz. Both check for
new physical input between batches of complete keystrokes. An interruption
stops further typing and discards undo. The editor keeps any text already sent.

Automatic correction uses keystrokes alone. Manual selection requests return
only the selected text. The service never copies or pastes through CLIPBOARD.
An application can silently move the caret or intercept input after the
checks. Diagnostic logs omit typed and selected text. Undo stays in memory.

## Desktop integration

- Linux reads physical events from evdev without grabbing devices. It
  excludes its own virtual keyboard. libxkbcommon builds key maps from the
  configured XKB names and variants.
- The GNOME extension reports the current source, a focus token, application
  and field restrictions via D-Bus. Its own menu can invoke a correction
  without losing the word. With the extension disabled, GNOME uses a system
  shortcut and IBus. When available, the IBus context ID helps detect focus
  changes. Some clients reuse one ID for several fields. X11 uses XKB and
  the focused window ID. The service also samples focus while idle.
- The GNOME extension checks the caller's unique D-Bus name and the
  installed daemon executable. A fresh PRIMARY offer takes precedence
  because GTK may leave an older range in the input method after Select All.
  A recent cursor and anchor can also identify the range. Gesture times use
  the same monotonic clock in the daemon and the Shell.
- Without the extension, the Xwayland bridge provides PRIMARY. XFixes
  reports ownership changes without reading text. The daemon ignores the
  fallback IBus context used when no client has input focus.
- Native X11 checks the owner's client ID against the focused window and
  asks the owner for its acquisition time. The GNOME extension routes X11
  clients through the same checks. All PRIMARY transfers reject stale
  ownership and bound the UTF-8 response. PRIMARY can outlive a highlight,
  and a shared bridge cannot identify individual editor fields.
- On Linux a bounded check through an existing AT-SPI bus can confirm the
  range in a focused editable GTK control, reject read-only or protected
  fields and recover a backwards selection when GTK returns an empty offer.
  An incomplete scan of a live accessibility registry cancels the command.
  Where no such metadata exists, PRIMARY alone cannot prove editability.
  Recognized terminal applications are excluded from selection edits.
- macOS maps Quartz events to the same physical key positions. TIS and
  UCKeyTranslate supply layout data. Secure input, protected fields, IMEs,
  unsupported keys and typing with Caps Lock active interrupt tracking.
  Accessibility identifies the focused window and field and reads the
  selected UTF-16 range on demand in external fields that report a writable
  value. AppKit and TIS run on the main queue. Synthetic events carry a
  marker to avoid feedback.

## Controls

The Rust settings window uses eframe, egui and OpenGL. GNOME Shell,
AppIndicator and NSStatusItem provide desktop controls. Linux runs a
separate kbd53d process. On macOS the service runs inside kbd53.app so
permissions apply to that app. Shutdown releases shortcuts and stops the
input reader.

The CLI communicates over a private Unix socket in XDG_RUNTIME_DIR on Linux
or a mode 0700 directory under /tmp on macOS. AUTO, CYCLE and HOTKEY persist
preferences in the shared configuration file.

See the [user guide](README.md) and [verification instructions](TESTING.md).
