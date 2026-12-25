# kbsw roadmap

These are proposed improvements for Linux and macOS. The [README](README.md)
describes what ships today.

## High priority

- [ ] **Suggest an exception after two undos.** When someone undoes the same
  automatic correction twice, offer to leave that word unchanged next time.
  Count repeats in memory. Save the exception locally only if the user accepts.
  Undoing a manual conversion should never trigger the prompt.

- [x] **Correct the layout of a selection.** Select `ghbdtn` in an existing
  sentence and use the configured shortcut to replace just that word with
  `привет`. Preserve the clipboard and cancel the edit if focus changes.

- [ ] **Change the case of a selection.** Offer a separate action that
  changes capitalization while keeping the current keyboard layout.

- [ ] **Let users manage correction rules.** Match exact words or prefixes.
  A rule can protect a project name from automatic correction or specify
  which layout to use for a particular word. Let users edit, disable and
  remove rules in Settings, including exceptions added after an undo.

## Medium priority

- [ ] **Remember the layout for each app.** Restore the last layout when
  switching back to an app, so a terminal can stay in English while a chat
  app uses Russian. Respect the operating system's own layout preferences
  and skip layouts that are no longer available.

- [ ] **Set a correction mode for each app.** Let each app follow the global
  settings, allow only manual correction, or disable all processing.
  In manual mode the configured shortcut still works.
  Fully excluded apps must stay out of the input history.

- [ ] **Offer correction before the end of a word.** Make this opt-in.
  Switch early only when the typed prefix points to one layout with high
  confidence. Wait for a word boundary when the prefix is ambiguous. Test
  fast typing and undo to catch dropped or duplicated characters.

## Verification

Test each change on Linux and macOS using the [desktop checks](TESTING.md).
Keep protected fields and fully excluded apps out of all correction paths.
Never write typed text to diagnostic logs.
