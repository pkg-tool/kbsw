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
desktop to confirm the layout and checks the context again. Linux uses
uinput and macOS uses Quartz to send Backspace and the replacement.

The service does not read the field contents. An application can silently
change text, move the caret within the same field or intercept input after
the checks. The service cannot detect every such change. Diagnostic logs
omit typed text and the undo history stays in memory.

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
- macOS maps Quartz events to the same physical key positions. TIS and
  UCKeyTranslate supply layout data. Secure input, protected fields, IMEs,
  unsupported keys and typing with Caps Lock active interrupt tracking.
  Accessibility identifies the focused window and field. AppKit and TIS run
  on the main queue. Synthetic events carry a marker to avoid feedback.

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
