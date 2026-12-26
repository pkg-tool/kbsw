# kbsw roadmap

**9.4.0.** A US, German and Russian setup can correct English
and Russian directly, leave German available to the system and preserve a
two-layout setup without new configuration. A check mark records implemented
behaviour. See [the user guide](README.md), [design notes](DESIGN.md) and
[verification details](TESTING.md) for platform limits and evidence.

### Verification and decisions

- [ ] **Confirm real typing on Apple Silicon and Intel.** Follow the
  [Mac checklist](TESTING.md#on-a-physical-mac). This covers permission
  prompts, physical keys, focus changes and editing in other applications.
- [x] **Check the Mac packages on both architectures.** The native tests
  run Quartz events through an AppKit editor. The hosted suite also checks
  all six system layout changes among ABC, German and Russian, decodes Y
  and Shift+Y from each active key map and verifies the original layout
  list and active source after cleanup. Adding and removing a keyboard
  invalidates a stale snapshot. The package tests open Settings, check
  pause and restart actions in both menu languages and run diagnostics
  from each compatible read-only disk image.
- [x] **Keep the last word usable during rapid corrections.** Test repeated
  double Shift, F12 and Pause through a full cycle and back one step.
  Include clicks on a slow GNOME menu, a delayed source switch, shortcut
  conflicts, multiple Caps Lock taps and a change of editor field.
- [x] **Skip input received before the service is ready.** A startup or a
  settings reload can span a change of field. Keep key releases in sync
  and check that a fresh shortcut cannot rewrite buffered text in a new field.
- [x] **Explain changes to the keyboard list.** Release shortcuts, show a
  restart action and keep a paused session paused until the user resumes it.
- **GNOME Wayland requires the extension for three or more sources and
  for older versions of Shell.** The
  [experiment](#1b-experiment-on-gnome-wayland-without-the-extension)
  found cases where IBus reported a layout before the compositor applied
  it. Recheck the four-layout indicator when GNOME changes.
- **Per-app layout memory is opt-in.** It runs where GNOME can reject
  stale requests immediately. X11 and IBus alone lack that safeguard.
  macOS and GNOME per-window switching retain control where enabled.
- **Automatic correction waits for a word boundary.** The offline trial
  failed both accuracy criteria. A new model must meet them before it
  can be evaluated during live typing.

### Earlier release

- [x] **Correct the layout of a selection** shipped in 9.3.0. With US and
  Russian, select `ghbdtn` in `hello ghbdtn hello` and use the configured
  shortcut to get `hello привет hello`. Keep this as a regression test.

## Delivery order

| Order | User-visible result | Depends on | Main risk |
| --- | --- | --- | --- |
| 1 | Confirm switches with three or more layouts | Existing desktop integrations | Editing under the wrong keymap |
| 2 | Choose layouts for manual and automatic correction | 1a | An intermediate layout makes a correction look ineffective |
| 3 | Protect an exact word | Existing automatic correction | A neighbouring word pulls it into a longer edit |
| 4 | Get an offer after two undos | 3 | Counting manual edits or saving text without consent |
| 5 | Protect a prefix or choose a target layout | 2 and 3 | Conflicting rules or a missing layout |
| 6 | Change the case of a selection | Selection checks and a second shortcut | Shortcut conflicts and unsafe undo |
| 7 | Choose a correction mode for each app | App IDs and focus events | Processing an excluded field |
| 8 | Remember the layout for each app | 1a, 7 and system preferences | Switching after typing starts |
| 9 | Try earlier correction | 2, 3, 5 and 7 for live edits | Corrupting a word still being typed |
| 10 | Read all project materials in English | Stable behaviour and terminology | Outdated setup steps or untranslated instructions |

The delivery order above doubles as a regression checklist. Steps
1a and 3 were independent. Steps 4 and 5 share one editor. Steps 7 and 8
share the same foreground notifications. The experiment in 1b remains
separate from direct switching.

## 1. Verify switches with three or more layouts

- [x] **Confirm the active source before editing.** In Settings and
  `kbd53 doctor` show the integration in use, the current source, the
  ordered list from `kbd53 layouts`, keyboard variants, dictionary coverage
  and a specific remedy even when the daemon cannot start. For GNOME
  Wayland with three or more sources, offer extension setup and a restart.

### 1a. Confirm direct switching

| Desktop | Current path | Evidence and limits |
| --- | --- | --- |
| GNOME Wayland with the extension | Activate an XKB source by full ID | GTK and Chromium exercise all 6 directed transitions among three keyboards and all 12 among four on GNOME 46 and 50.1. The GNOME 50.1 indicator can still log errors with four sources. |
| GNOME Wayland without the extension | One system shortcut and an IBus readback | Requires exactly two usable XKB sources and a version of Shell that reports the active XKB layout. A third entry, even an unsupported input method, prevents startup. |
| Native X11 | Select an XKB group directly | Three-layout cycling and all twelve directed transitions across four groups passed in GTK. [XKB supports up to four groups](https://www.x.org/releases/current/doc/libX11/XKB/xkblib.html). |
| macOS | Select an enabled keyboard layout by [input source ID](https://developer.apple.com/documentation/appkit/nstextinputcontext/keyboardinputsources) | The native tests exercise all six directions on three real TIS layouts and confirm each ID. Verify physical typing separately. |

GNOME 50.1 can restore a different keyboard when IBus first becomes ready.
The extension defers edits during startup, for up to ten seconds if IBus
is installed but unavailable. A later source rebuild invalidates old edits.
The four-keyboard indicator problem also occurred without kbsw.
[GNOME groups layouts into keymaps](https://raw.githubusercontent.com/GNOME/gnome-shell/50.1/js/misc/keyboardManager.js).
Keep testing transitions across that boundary.

- Keep direct activation wherever available. After a hardware toggle,
  confirm the observed source before decoding more input. Remove the
  assumption in `observe_toggle` that a toggle always advances one index
  when several choices exist. Preserve the word's original keys
  when the caret is unchanged. Cancel on uncertain focus or source.
- Use full XKB names including variants or full macOS identifiers for saved
  choices. Detect stale lists and clear pending work. Prompt for a restart
  if the backend cannot refresh safely. Never reuse a previous numeric
  index for a different source.
- **Acceptance.** Exercise every directed switch on three and four layouts
  in Chromium and GTK. Compare startup with a settled desktop.
  Check the first physical key after each switch, actual field contents,
  active source, selection, immediate typing, rapid toggles and undo.
  Include `Y → Z → Н → Y` on US, German and Russian. Require stable text and
  source before claiming support for four layouts on GNOME 50.1. On Mac add
  a third source in the simulated desktop, then repeat with ABC, German
  and Russian on Apple Silicon. Keep unsupported input methods out of edits.

### 1b. Experiment on GNOME Wayland without the extension

- [x] **Evaluate the available confirmation signals.** Keep the extension
  requirement for three or more sources. The
  [GNOME chooser uses recent sources](https://raw.githubusercontent.com/GNOME/gnome-shell/50.0/js/ui/status/keyboard.js).
  Separate taps alternated US and German. Selecting an IBus engine directly
  could report Russian while Chromium still typed `y`.

On GNOME 50.1, the existing cyclic XKB binding produced the expected first
character in 120 of 120 three-source and 160 of 160 four-source trials in
Chromium and GTK. In 35 of 80 sampled four-source transitions, IBus and the
most recently used keyboard agreed before Shell reported the change as
applied. Xwayland could retain the last X11 window's layout. A test with
deliberately mismatched per-window state confirmed that both indicators
could agree on US while native apps typed German.

On GNOME 46 with just two sources, Chromium typed `ghbdtn` and `привет`
from the same keys while IBus reported US in both cases. The running Shell
must support XKB reporting for the fallback to start. Settings offers to
enable the extension where needed and preserves existing shortcuts. Tests
also cover repeat installation and disabling after a change of sources.

## 2. Choose which layouts participate in correction

- [x] **Add a Layouts page.** Let people choose a single pair for both
  manual and automatic correction. Preview both outcomes on a sample word.
  Offer separate controls under **Advanced**. Preserve existing settings
  on upgrade and leave the system keyboard list untouched.

1. **Manual correction.** Default to all compatible layouts. Allow users
   to uncheck unused layouts, preserving desktop order and at least two
   choices. Apply this to the word shortcut, selection and cycling. When
   the original layout is outside an explicit subset, skip the edit and
   explain why. Keep explicit keyboard switching and phrase conversion
   independent. Undo may restore a layout outside the subset only while
   the original context and source are still valid.
2. **Automatic correction.** Expose the existing bidirectional
   `layouts.pairs` filter separately. An empty list means all pairs.
   Preserve legacy base-name matches, where `ru` also matches `ru+mac`.
   Add an exact-variant choice so users can select only standard Russian.
   Show which pairs are effective. A missing source must never expand a
   restricted list to all layouts. Explain that selecting a working pair
   cannot lift the GNOME shortcut limit. Keep global auto off if it was off.
3. **Ambiguity.** Keep automatic correction conservative. Accept the first
   equivalent variant only if language, text and separator agree. Show
   missing dictionaries. Leave ambiguous words for manual correction.
   For a selection, prefer the active source if it can type the whole range.
   Only if it cannot, compare the other candidates. If they imply different
   physical keys, leave the selection intact and show a hint to choose the
   source layout without taking focus. Never fall back to the previous word.

**Acceptance.** With `us → de → ru` and cycling off, the 9.3.0 word command
can recognise `ghbdtn` as `привет`. A selection advances to German and looks
unchanged. With the manual subset `us → ru`, one shortcut must produce
`привет` in both cases. Keep German selectable in the OS. With all three
enabled and cycling on, preserve identical intermediate text, spacing,
punctuation and one-step undo. Test a rapid full cycle and a missing source.

With `us`, `ru` and `ru+mac`, type `ghbdtn` then Shift+7. Russian variants
disagree on the separator, so leave `ghbdtn&` intact. Restrict auto to
`us ↔ ru+mac` and expect `привет.`. With exact `us ↔ ru`, expect `привет?`.
Test the reverse direction, a disabled pair, and a third layout where the
comma key types a letter. For selected `Y`, US and German each identify
a key when active. With Russian active, leave the ambiguous selection alone.

## 3. Protect an exact word

- [x] **Let users manage correction rules.** Start with a **Rules** list
  in Settings. Add, edit, disable, re-enable and delete an exact **Keep**
  rule. Apply changes without restarting. An empty list keeps today's behaviour.

Split this feature into three reviews.

1. **Configuration.** Add optional `rules.entries` alongside
   `rules.dictionaries` in `kbd53-config`. Reject empty patterns, whitespace,
   control characters and duplicate matches. Report invalid TOML by field
   and location without quoting lines that may contain private words.
2. **Correction.** In `kbd53-core` match the typed spelling across source
   layouts, ignoring case and only the punctuation identified as a boundary.
   Check **Keep** before dictionary decisions. In `kbd53-app` stop at a
   protected word when combining edits, including short words on either
   side and queued corrections. Leave manual correction and cycling available.
3. **Settings.** Have the shared UI use the atomic settings writer and
   request `RELOAD`. Preserve comments, custom paths, symlinks and unrelated
   preferences. Check for changes on disk before overwriting a rule.
   Report save and reload failures separately. Keep the last working rules
   active on validation failure.

**Acceptance.** Protect `ghbdtn`. Typing `Ghbdtn!` leaves it intact. The
word shortcut still converts `ghbdtn` to `привет`. After disabling the rule,
automatic correction works again. Type `z [jxe` and a space. Expect `я хочу`
by default and `z хочу` with only `z` protected. Preserve the final space.
Test both word orders at speed and a malformed rule with a unique test word
that must stay out of diagnostics.

## 4. Offer an exception after two undos

- [x] **Suggest an exception after two undos.** Add an opt-in switch under
  **Rules**. When enabled, show a quiet indicator in the tray and Settings.
  Opening the suggestion in Settings reveals the word and offers **Keep
  this word** or **Dismiss**. Never steal focus.

1. Carry the edit origin and word boundaries through `AutoEdit` to `Undo`.
   Count separate, successful kbsw undos for the same original word and
   layout pair, including the direction. Ignore case and separators. Exclude
   editor undo, manual actions, cycles, layout-only switches, failed edits
   and combined phrases such as `z [jxe`.
2. Keep up to 64 counters in memory, keyed by session-local fingerprints.
   Retain the reviewable word only for one pending offer. Expire it after
   five minutes. Suppress dismissed offers while their counter remains.
   Clear offers and counters on opt-out, pause, rule changes or restart.
   Focus changes still clear editable history. Reviewing an offer cannot
   edit a document.
3. Put only an opaque offer ID in status. Keep words out of notifications,
   command arguments and logs. Accept or dismiss by ID and reject stale
   replies. Only acceptance saves an exact **Keep** rule. Reuse a disabled
   entry if present and show any wider effect across source layouts.

**Acceptance.** Enable suggestions and undo the same automatic correction
on two occasions. Expect one offer. One automatic and one manual undo
produce none. Dismiss, restart and verify the file is unchanged. In a
separate run, accept once, retry the same ID, restart and verify exactly
one editable rule survives. With suggestions off, retain no counters.

## 5. Extend the rule editor

- [x] **Match prefixes and choose a layout.** Add **Starts with** and
  **Use layout**. Preview the winning rule on a sample word in Settings.

- Resolve rules only at a word boundary. Any matching **Keep** wins.
  Among layout rules, prefer an exact match, then the longest prefix.
  Reject ties. Warn when a protected prefix overrides a more specific
  layout rule. If an undo suggestion would replace an existing exact
  target, show that change before asking the user to accept it.
- A layout rule may override a dictionary decision. Its target must be
  allowed by the automatic pair filter, even if the manual list differs.
  Respect automatic mode, retyping preferences, field restrictions and key
  mapping checks. Store the full XKB variant or macOS input source ID.
  If the target is missing or ambiguous, leave the word alone and flag it.
- Defer regular expressions, synchronisation and exceptions scoped to one app.

**Acceptance.** Protect the prefix `ghb` and target Russian for `ghbdtn`.
Expect a warning and unchanged text. Disable protection and verify the
target wins even if a dictionary recognises the source. Test overlapping
prefixes, an active target, a removed variant and a forbidden layout pair.
Reordering rules or layouts must preserve the outcome.

## 6. Change case without switching layouts

- [x] **Change the case of a selection.** Offer a separate shortcut, unbound
  by default. Reject conflicts with correction and undo. Convert uppercase
  text to lowercase and other text with cased letters to uppercase.

- Offer an unused F12 or Pause (F15 where available on Mac). Reserve
  the case key independently and leave its Shift combination free. On
  Mac also offer a double tap of right Option for keyboards without
  available function keys. Keep the CLI command available without a binding.
- Reuse the explicit selection gesture, one editable line, 256 Unicode
  scalars, second range check and replacement with zero Backspaces. Never
  fall back to the previous word. Leave the layout and clipboard untouched.
- Check that the active layout can type both the result and the original for
  undo. Skip an unsafe conversion, including an expansion beyond the limit.
  For X11, Xwayland and older GNOME sessions, check the timing of both
  directions before editing. Keep the selection active if a shorter
  phrase is needed.
  Count the replacement's Unicode scalars for undo. Require a fresh
  selection before the next case change. Defer title case.

**Acceptance.** Check `Привет` → `ПРИВЕТ`, `HELLO!` → `hello!`, mixed case,
`ё` and `ß` → `SS` where supported. Undo restores the exact original.
An empty, stale, unsupported or protected selection causes no injection.

## 7. Choose a mode per app

- [x] **Set a correction mode for each app.** Let users pick an app by
  focusing it once after clicking **Choose app**. Show the detected ID for
  confirmation and explain the effective mode. Apply the same decision to
  keystrokes, pending edits, shortcuts, tray actions and CLI commands.

| Mode | Automatic edits | Manual correction and undo | History |
| --- | --- | --- | --- |
| Follow global (default) | Follow the global switch | Available | Current context only |
| Manual only | Off | Available, including selection | Current context only |
| Off | Off | Off | Clear on entry and collect nothing |

- Observe GNOME focus notifications, X11 active-window changes and macOS
  workspace events even with empty history. The existing idle focus check
  can miss the first keystroke. Reuse these events in step 8.
- Pause, restricted contexts and existing `apps.blocklist` exclusions take
  precedence. For **Off**, cancel pending actions, skip selection reads and
  release reserved shortcuts. Invalidate history on observed context changes
  even within one app. Use focus events to update shortcuts before a key
  arrives. Recheck the mode just before applying an edit.
- Use the GTK application ID or window class through the GNOME extension,
  `WM_CLASS` on native X11 and the bundle ID on macOS. Never infer identity
  from titles. GNOME Wayland with IBus alone currently provides no app ID
  or dependable protected-field flag. Explain the limitation, disable adding
  app profiles there and let users remove existing restrictions.
- If an otherwise usable context lacks an ID, apply the most restrictive
  configured mode. An exclusion means **Off**. With only manual overrides,
  use **Manual only**. With no overrides, follow global settings. Explain
  any resulting restriction in the tray and Settings. Skip layout memory.

**Acceptance.** Switch between three windows in different modes, then
between two fields in the same app. Test a queued edit and an undo across
each transition. Verify that no text from an excluded field can reappear.
Repeat with a missing ID and a legacy blocklist. On entry to **Off** verify
the app receives F12 immediately. On exit verify kbsw can reserve it again.

## 8. Restore the last layout for an app

**Available on GNOME Wayland with the extension.** The option requires
only XKB keyboards and per-window switching off. It is unavailable on X11,
IBus alone and macOS. The [system setting on Mac](https://support.apple.com/guide/mac-help/mchl84525d76/mac)
can select an input source per document. The application does not override it.

- [x] **Remember the layout for each app.** Offer a separate opt-in for
  apps in **Follow global** or **Manual only**. Keep the last confirmed
  layout for each app in memory until exit. Use the same full identifiers
  as the Layouts page. Never restore a word or undo record with a layout.

- Restore at most once when returning from another app. Recheck focus, held
  keys and physical input before switching. Abandon the attempt on typing,
  a manual switch or lost focus. A temporary layout used to inject a
  correction must never become the remembered preference.
- Yield to GNOME's `org.gnome.desktop.input-sources per-window` setting and
  system document switching on macOS. Skip missing sources, IMEs, restricted
  fields and excluded apps. Where timing or system ownership cannot be
  established, leave restoration unavailable and explain why.

**Acceptance.** Return from a Russian chat to an English terminal and back.
Test immediate typing, rapid app changes, a manual override, layout removal
and GNOME per-window switching both on and off. Expect no late switch,
duplicate switch, injected text or history carried between windows.

## 9. Evaluate early correction

- [x] **Evaluate earlier correction offline.** The [replay](TESTING.md#offline-experiment-on-early-correction)
  corrected at most 12 of 257 wrong-layout words two keys early on the
  independent set. That variant caused four additional false corrections.
  Keep the live detector unchanged until a new trial meets the criteria.

1. Replay synthetic typing and held-out examples against the current
   word-boundary detector. Include valid words, wrong-layout words, names,
   code, URLs and ambiguous prefixes. Measure false changes, time gained
   before the boundary, added latency per key and prefix index memory.
2. Try a minimum of four letters and a short pause. Require a unique,
   high-confidence target. Wait for a boundary if a rule could still match,
   the input is ambiguous, retyping is disabled or the keyboard would switch
   back immediately. Cancel on fresh input. Never synthesize a space to
   reuse the completed-word detector.
3. Test an opt-in prototype with continuing input, Backspace, undo, delayed
   layout confirmation and interrupted edits. Immediate undo must restore
   the original prefix and source layout. After more typing, reject stale
   undo. Prevent a second correction of the same word at its boundary.

**Proposed release criteria.** On the held-out set, correct at least 10% of
wrong-layout words two keystrokes or more before the boundary with no new
false corrections. Keep the 95th percentile of added lookup time below 1 ms.
Require zero lost or duplicate characters and zero stuck modifiers in desktop
stress tests. Report sample sizes, timings and memory use. If any check
fails, ship only word-boundary correction.

## 10. Translate the remaining project materials into English

**Delivered with the new settings pages.**

- [x] Translate the README, testing and troubleshooting guides, sample
  configuration and install instructions. Keep typing examples in the
  language that demonstrates each correction.
- [x] Offer English and Russian for Settings, menus, commands, setup and
  diagnostics on both systems. Follow system preferences by default.
  Change the language in Settings or with `kbd53 language auto|en|ru`.
  Keyboard layouts and correction dictionaries stay independent.

**Acceptance.** Follow the English instructions from a clean installation
through a first correction and undo on both systems. Check internal links,
CLI examples, packaged documentation and the wording in Settings.

## Verification for every change

- Extend `real_words`, `short_prefix`, pipeline tests and macOS scenarios
  where relevant. Run `make verify` and targeted `cargo-mutants` checks on
  changed decision paths. Review surviving mutations.
- Follow the [desktop checks](TESTING.md) on GNOME Wayland with and without
  the extension, Xwayland and native X11. Test unsupported paths explicitly.
  Repeat on a physical Mac with real permissions and keyboard input. This
  remains a gap in 9.4.0 coverage. Record it separately from CI package tests.
- Check pause, protected fields, focus changes, held keys and the configured
  correction and undo shortcuts. Keep typed and selected text, rule contents
  and suggestions out of diagnostics, including configuration errors.
- Test upgrading from 9.3.0. Omit unused settings and document how to remove
  new keys before downgrading, since older builds reject unknown settings.
  Update the user guide, test instructions and release notes for each change.
