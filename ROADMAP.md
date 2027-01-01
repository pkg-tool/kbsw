# kbsw roadmap

## 9.7.5 · Live active layout in Settings

[Release notes](releases/9.7.5.md) · [Verification](TESTING.md#live-layout-status-in-975)

- [x] Update the **Active** badge on the open **Layouts** page on macOS and
  Linux. Preserve drafts and preview text when the keyboard changes, even
  with the service stopped.

## 9.7.4 · Service replies on macOS

[Release notes](releases/9.7.4.md) · [Verification](TESTING.md#local-service-replies-in-974)

- [x] Preserve a complete response when the service closes the connection
  immediately. Reject partial replies and bound the whole read.

## 9.7.3 · Correction and settings reliability

[Release notes](releases/9.7.3.md) · [Verification](TESTING.md#results-for-973)

- [x] Give Settings and the service one correction policy. Reject ambiguous
  desktop source IDs and recheck X11 selections after accessibility queries.
- [x] Use the same startup state for input tests and the service. Release
  shortcut reservations when the input worker fails.
- [x] Protect drafts during Save, Reload and Quit. Preserve the last known
  shortcut preferences when an older service omits fields.
- [x] Share one workspace version reader across packaging tools. Verify both
  macOS bundle versions and include the release notes in Linux packages.

## 9.7.2 · Session and editing stability

[Release notes](releases/9.7.2.md) · [Verification](TESTING.md#input-recovery-and-technical-text)

- [x] On Linux with logind, limit keyboard access to the default seat and
  verify the login of local control clients. A second graphical login for
  the same user suspends input. Check closed device files during the block.
- [x] Recover after keyboard disconnect, a broken event stream or a failed
  virtual keyboard write. Discard old input and require a fresh boundary.
- [x] Check the field and source after erasure and between batches. Stop
  on interruption and keep a completed correction available for undo
  when only restoring the previous keyboard failed.
- [x] Protect common assignment, JSON, command and SQL values without
  disabling prose correction or explicit rules.
- [x] On Mac, cancel stale queued focus operations, retry a failed focus
  subscription and stop between complete key pairs.
- [ ] Verify login switching, suspend, physical unplug and consent changes
  with real keyboards. Repeat the [Mac checks](TESTING.md#on-a-physical-mac)
  in TextEdit. Keep other seats and unsupported desktops out of scope.

The stability pass covers parts of P0.1 and P1.2. The proposal below
keeps future controls, diagnostics and additional platforms separate.

## 9.7.1 · Stability fixes

[Release notes](releases/9.7.1.md) · [Regression tests](TESTING.md#session-and-undo-regressions)

- [x] Keep the current keyboard when a dictionary match leaves the
  replacement and its separator unchanged. Preserve manual corrections
  and explicit target rules.
- [x] Undo a completed keyboard change once when the letters stay the
  same, including with cycling off or retyping disabled.
- [x] Expire pending input, commands, undo, suggestions and layout memory
  on a reported session change. Discard delayed typing from a pause.
- [x] Observe the specific logind session, block reported remote or
  inactive logins, and handle brief lock and sleep notifications.
- [x] On Mac, invalidate the old context on observed session or access
  changes and recheck permissions, field and keyboard between batches.
- [ ] Verify on physical machines. Include a plain screen lock, user
  switching, unplug, suspend and a second login by the same user. Test
  TextEdit with Accessibility changes during a long correction.

## 10.5.17 proposal

**Linux and macOS · 27 December 2026.** The version is a planning label.
The original measurements use the local 9.7.0 package. See the
[9.7.1 comparison](TESTING.md#session-and-undo-regressions) for changes.
No release date is set.

**Goal.** Type a message without watching the layout indicator. If a fix is
wrong, one undo restores both the text and the next key. Moving to a different
field must never give the old correction a new destination.

[Desktop evidence](TESTING.md#layout-and-literal-study) ·
[Platform limits](#platform-decisions) · [Deferred work](#what-can-wait) ·
[Release checks](#release-checks)

### What changes for the user

**P0 is the proposed minimum.** Verify these four changes before merging
a release to `master`. The [release workflow](TESTING.md#automated-releases)
publishes Linux and Mac together. It does not enforce physical desktop
checks. P1 items can follow independently.

| Order | User outcome | Acceptance test |
| --- | --- | --- |
| P0.1 | Corrections stay in the right field and login session. | Change field, user or seat, lock, suspend or revoke access during typing and while idle. No pending edit, selection request, old word or undo crosses the change. |
| P0.2 | The next key stays predictable after an ambiguous word. | Type `also` and Space on DE. The German Z position (US Y) still gives `z`. With an explicit rule to switch to US, one undo restores DE even with cycling off. |
| P0.3 | Users can protect an app from the menu. | Choose **Manual only** or **Disabled** for an identified app. Manual only preserves all 16 test literals and still lets the user fix a word. Disabled retains no word. |
| P0.4 | A skipped fix has a clear reason and a next step. | Distinguish pause, app policy, reported private field, unverified focus, limited field detection, unsupported keyboard, changed source list and missing access. Show the assigned gesture or recovery action only where it works. |
| P1.1 | The layout preview explains both the spelling and the next keyboard. | Show missing or limited dictionaries, recognized source, tied targets, Keep, excluded pair and literal. Preview a US↔RU restriction while leaving DE available manually. |
| P1.2 | More code stays intact even in a chat. | Preserve explicit SQL and assignment examples while keeping the 13 protected literals, `ghbdtn` and `ghbdtn!` working. Compare against new mixed prose before enabling a rule by default. |
| P1.3 | Support requests need no typing history. | Preview a local diagnostic summary before saving. Synthetic names, paths, words and other private test values must be absent. |

### Why these come first

In the 9.7.0 [simulated login tests](TESTING.md#simulated-login-signals), the
service blocked corrections while locked or inactive. After six of eight
brief transitions in the run with D-Bus signals, the old word was still
available to the shortcut. A pending exception offer survived both
conditions. A session marked remote still accepted edits.

In the 9.7.0 [isolated Chromium trials](TESTING.md#layout-and-literal-study), 6 of 14
deliberately chosen German words left the text intact but switched DE to US.
The next key produced `y`. With the optional German dictionary the count
fell to zero. With cycling off, the usual undo recovered **none** of the
six layout-only changes. With cycling on, it recovered **all six**.

The same trial preserved 13 of 16 technical literals. It changed
`git add ghbdtn`, `select ghbdtn` and `"ghbdtn"`. A quoted word can also
be prose. Restricting auto pairs to US↔RU kept DE stable but still changed
`git add ghbdtn`. **Manual only** protected all 16 and still allowed
correction and undo in the test editor. These small, constructed sets
identify regressions to test. They cannot estimate everyday accuracy.

9.7.0 already has [per-app modes, exact and prefix rules, pair filters and
manual cycling](GUIDE.md#choose-layouts-rules-and-applications), reversible
selection edits, an optional exception after two undos and EN/DE/RU menus.
Keep those controls and leave [short words](GUIDE.md#short-words)
opt-in. The same `b ghbdtn` can mean a literal label
followed by a Russian word or a phrase beginning with `и`.

### Implementation rules

1. **Check the context.** An unexpected caret move, field or document
   change, unsupported keyboard or changed set of keymaps clears pending
   edits, word, selection and undo. On a confirmed layout toggle at the
   same caret, cancel automatic work but preserve the last word with its
   original keys. Manual undo restores the keyboard active just before
   correction. Test a long pause and two stray Caps Lock taps with every
   shortcut. On lock, session loss or lost access, also clear held gestures,
   temporary layout memory, offers and cached review text. Preserve saved
   preferences. Recheck before each batch. If a batch has already reached
   the editor, stop and report an interrupted edit. Never send compensating
   Backspaces into a new field.
2. **Require a reason to change keyboards.** When both layouts produce
   the same text, keep the current layout by default if the only evidence
   is a dictionary hit on the other side. This trades an occasional useful
   switch such as US→DE on `haus` for predictable typing. Respect explicit
   targets, Keep rules, allowed pairs and manual cycling. Verify one undo,
   no retyping and no second undo for a deliberate layout-only change.
   Include `allow_retype=false`. Show the active dictionaries. Keep
   [German Hunspell](https://github.com/wooorm/dictionaries/tree/main/dictionaries/de)
   optional pending review of its distribution terms and broader tests.
3. **Bind the menu action to the intended app.** Capture its ID before
   opening Settings. Confirm the ID and mode before saving. Never retarget
   to Settings or to a different app that happens to gain focus. Recommend
   **Disabled** for terminals and password managers. Manual only still needs
   recent input. Without an app ID, offer global pause and explain the
   limitation. Never infer identity from a title.
4. **Protect observable literals.** Work with bounded recent input in the
   same field. Preserve existing URL, email, path, identifier, flag,
   backtick and regex cases. Add tests for `name = "ghbdtn"` and
   `select * from ghbdtn`. Do not fetch a document to classify it or
   assume a keyword alone identifies a language.
5. **Keep diagnostics local.** Use a fixed set of reason codes and aggregate
   counts. The optional report can include build, desktop family, backend,
   capability flags and permission results. Exclude text, key codes, event
   times, hashes of words, clipboard, app IDs, paths, rule values and window
   titles. Test with unique dummy values.

### Platform decisions

Keep the [native adapters](DESIGN.md#desktop-integration) and one shared
Rust correction policy. Each adapter reports what it can verify. Block
manual commands, selection reads, layout changes and automatic edits for
known private fields, lost sessions, unverified focus or revoked access.
Where a backend lacks field-type information, disclose that limit before
enabling automatic fixes. A pause clears tracking. Stopping the service
closes its devices. Neither revokes Linux group membership.

| Environment | Scope and evidence required |
| --- | --- |
| GNOME Wayland with the extension | Primary Linux path. Test reported private fields, moving focus within a window, lost Shell connection and two to four XKB sources in GTK and Chromium. Retest Xwayland separately. |
| GNOME Wayland without the extension | Keep the restricted two-source fallback and its [version and shortcut checks](DESIGN.md#desktop-integration). No reliable app ID or private-field detection. A safe refusal on GNOME 46 counts as refusal only. |
| Native X11 | Retain direct XKB switching. Reject a stale PRIMARY selection and unsupported terminal selections. Editability and password detection can be incomplete. Never use X11 as a global view of Wayland. |
| macOS | Keep Quartz, Accessibility and native input source IDs. Show input monitoring, Accessibility and event posting capabilities independently. Keep experimental status pending the installed-app tests below. |
| KDE Plasma Wayland | Research only. First read the available KWin layouts and observe focus. Prove variant identity, permission handling, co-existence with the active IME and safe refusal before testing edits. No support claim for KDE, Sway or Hyprland. |

**Session boundaries.** On Linux, match the process and IPC endpoint to
one local, active graphical login and seat. Refuse an ambiguous second
login. A user service and a socket path alone cannot do this because
[simultaneous logins share a runtime directory](https://www.freedesktop.org/software/systemd/man/latest/pam_systemd.html).
Subscribe to [logind session changes](https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html)
and compositor signals. Invalidate outstanding work on either edge of a
lock or session change, even if the current flags match again before the
next key. Block reported remote logins. A local desktop can still host a
remote client. Test VT switches, unplug, suspend, another user, a second
login by the same user and connection loss. Close input devices while the
session is inactive and revalidate before reopening. Never take control
from the compositor.

**Mac permissions.** Use [workspace notifications](https://developer.apple.com/documentation/appkit/nsworkspace)
and recheck [input access](https://developer.apple.com/videos/play/wwdc2019/701/),
the active input source and focus after wake or session activation.
[Secure Event Input](https://developer.apple.com/library/archive/technotes/tn2150/_index.html)
can prevent observation of keys. kbd53 should also refuse manual edits and
clipboard workarounds while protection is active.

**Wayland and composition.** [Text input v3](https://wayland.app/protocols/text-input-unstable-v3)
depends on the focused client. Surrounding text can be absent.
[Input method v2](https://wayland.app/protocols/input-method-unstable-v2)
admits one method per seat. [Fcitx documents different integration paths](https://fcitx-im.org/wiki/Using_Fcitx_5_on_Wayland)
for GNOME and Plasma. Start the KDE investigation with
[KWin's layout interface](https://github.com/KDE/kwin/blob/master/src/keyboard_layout.cpp)
and verify the first typed key after every switch. If the editor, keyboard
variant or composition state is uncertain, skip the operation that depends
on it. Cancel context on observed [Compose and dead keys](https://xkbcommon.org/doc/current/group__compose.html),
unsupported AltGr levels and IME preedit. A future IME integration must
honour focus, activation, serials and UTF-8 byte offsets. Never replace
another input method silently.

**Installation.** Keep one XDG startup path on Linux. An optional
[systemd user unit](https://www.freedesktop.org/software/systemd/man/latest/systemd.special.html)
requires session binding and duplicate startup tests.
[PrivateDevices](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html)
hides the physical devices used today. [Flatpak's input permission](https://docs.flatpak.org/en/latest/sandbox-permissions.html)
covers `/dev/input`. The [virtual keyboard](https://docs.kernel.org/input/uinput.html)
uses a separate device. [libinput](https://wayland.freedesktop.org/libinput/doc/latest/what-is-libinput.html)
reports device events. It cannot establish field identity. Keep Linux
packages explicit about these permissions. For ordinary Mac downloads,
[Developer ID and notarization](https://support.apple.com/en-us/102445)
need a signing identity and an installation test. The existing ad hoc
packages stay labelled accordingly.

### What can wait

| Candidate | Decision and reason to revisit |
| --- | --- |
| N-grams, byte models, morphology and earlier edits | Hunspell already handles inflected forms. Keep corrections at boundaries. The [early correction control](TESTING.md#independent-control) gained two keys or more on 12 of 257 mistakes but introduced four false changes in the Open model. Compare a future offline candidate against the packaged dictionaries on unseen prose, names and literals. Require fewer wrong decisions without extra false edits or switches. |
| More layouts, transliteration, phonetic and custom maps | Keep explicit pairs, full source IDs and manual order. A layout with reversible plain and Shift mappings can be tested today. Prototype higher levels separately. Transliteration and free-form IME output need their own reversible edit model. |
| Learning, profiles and policies | Keep user-approved rules that can be removed individually. Defer decaying weights, Wi-Fi, VPN, display or schedule triggers. Gather a concrete deployment case before adding locked configuration, allowlists or MDM. [Apple's policy schema](https://github.com/apple/device-management/blob/release/mdm/profiles/com.apple.TCC.configuration-profile-policy.yaml) limits what a profile can grant for input monitoring. |
| Selection tools and plugins | Keep bounded plain-text selection correction and case toggle. Evaluate Title, camel and snake case only with a defined [Unicode segmentation policy](https://www.unicode.org/reports/tr29/) and reversible tests. Leave rich formatting, snippets, typography, `ё` substitution, unit conversion, environment and clipboard templates and executable extensions outside the input service. |
| Monitoring and configuration | Keep validated TOML, explicit reload and the current preview. Prefer local counts and an opt-in diagnostic export. Defer raw event recording, live HUD, cloud metrics, multiple config formats, automatic merges and file watching. No background text collection. |
| Updates and model packs | Keep pinned offline dictionaries, package checksums and CI. A separate updater or downloadable pack needs signed metadata, expiry, version checks and a tested recovery process. See [TUF metadata](https://theupdateframework.io/docs/metadata/). Defer canary and LTS channels, delta downloads and automatic rollback. |
| Additional UI | Keep correction quiet and give each status a text label. Test keyboard navigation and screen readers before adding sounds or more languages. Keep a single place for per-app policy. [UASwitcher](https://github.com/deimoc/UASwitcher) and [Espanso](https://espanso.org/docs/configuration/app-specific-configurations/) document app exclusions as a way to control unwanted changes. |

### Release checks

- **Linux.** Run the [isolated desktop matrix](TESTING.md#isolated-linux-desktops)
  on the actual packages. Include a physical login and seat test because
  the test session service is simulated. Inspect field contents, source,
  next physical key, undo and duplicate synthetic events. Require zero
  unauthorized writes or layout changes in denied contexts.
- **Mac.** Run the [physical Mac checklist](TESTING.md#on-a-physical-mac)
  on Apple Silicon with the installed build. Cover TextEdit, a browser,
  a dummy secure field, revoking and restoring access, fast user switching,
  wake, selection, undo and VoiceOver. Verify Intel separately before claiming
  native Intel coverage. CI packaging cannot establish these outcomes.
- **Both.** Simulate permission or session loss between two write batches.
  Require no later batch, no stale undo and no new correction until focus,
  keyboard and permissions are revalidated. Test a 9.7.0 → candidate →
  9.7.0 profile round trip. If the schema changes, offer an explicit private
  backup before migration. Never overwrite another editor’s changes.
  Test the configured shortcut, selection, cycling and undo
  in EN, DE and RU. Check keyboard-only first use and screen-reader labels.
  Compare correct fixes, wrong edits, unwanted layout-only switches and
  missed fixes separately. Include mixed prose and code, a terminal, an IDE
  and a messenger. Document unsupported combinations. Measure time to
  settled text and keyboard separately from dictionary lookup.
  Keep [the existing verification work](#verification-for-every-change).

The sections below record earlier work and remaining checks. The numbered
9.x delivery order is a regression checklist.

## 9.7.0 · Short words and phrase boundaries

[User guide](GUIDE.md#short-words) · [Design](DESIGN.md#short-words-at-a-space) ·
[Verification](TESTING.md#short-words-and-phrase-boundaries)

- [x] Preserve word endings after navigation. Distinguish an empty history
  from an observed start of input. Protect source labels such as `plan Z`.
- [x] Offer an English-to-Russian option for short conjunctions and
  prepositions in Settings and the CLI. Keep it off by default.
- [x] Wait for the next dictionary word. Require two complete words around
  a connector in a pending phrase. Restore the entire edit with one undo.
- [x] Check navigation, programmatic edits, rule exclusions, keyboard
  variants, changing the setting, manual correction and cycling.
- [ ] Verify native caret handling and keyboard input in TextEdit on Mac.
  Include apps that implement multiple selections or hide the caret.
- [ ] Before considering a different default, test mixed-language labels
  and short phrases on independent data. A user typing the literal
  label `b` can produce exactly the same keys as the conjunction `и`.

## 9.6.0 · Settings and the first correction

[Design study](UX-RESEARCH.md) · [User guide](GUIDE.md#try-a-correction) ·
[Verification](TESTING.md#settings-window)

- [x] Put a real input test, the active mode and the matching undo gesture
  on the first screen. Show only examples the current policy can reproduce.
- [x] Keep all five destinations reachable at small sizes, separate service
  controls from typing preferences and preserve drafts across navigation.
- [x] Distinguish a sequence from a chord, explain occupied keys and give
  keyboard users a safe way to dismiss menus and confirmations.
- [x] Use the same names for layout variants in pickers and previews. Let
  users replace the sample and keep their input when the pair changes.
- [x] Verify light and dark states, German, English and Russian, the GNOME
  indicator and live Linux accessibility actions in isolated desktops.
- [ ] On a physical Mac, verify VoiceOver, initial permission prompts and
  the correction and undo gestures in a real editor.
- [ ] Observe first-time users trying a correction without guidance. Check
  whether they discover the assigned shortcut and recover from a wrong fix.

## 9.5.0 · Interface localization

**First milestone** — Russian, German and English on Linux and macOS.
Someone using a German desktop with US and Russian keyboards should see
German instructions, type `ghbdtn` and a space and get `привет`. Switching the interface
to English must leave the keyboards, dictionaries, rules and shortcuts alone.

See [how to choose a language](GUIDE.md#interface-language),
[how to contribute one](DESIGN.md#adding-a-translation) and
[how to verify it](TESTING.md#interface-languages).

### Work in delivery order

- [x] **1. Define how to choose a language.** Accept `auto` (the default),
  `ru`, `de` and `en` in profiles and commands. An explicit choice takes
  priority over the system. Returning to System removes the override.

  Linux keeps the first nonempty value of `LANGUAGE`, `LC_ALL`,
  `LC_MESSAGES` or `LANG`. macOS uses the ordered system preferences, including
  launches from Finder. For each preference try the most specific supported
  tag, then its parent, then the next preference. Fall back to English after
  exhausting the list. Reject unsupported explicit values without overwriting
  the profile. Test `de_DE.UTF-8`, `de-AT`, `de_CH`, `fr:ru:de`, `C`, `POSIX`
  and an empty list. With `LANGUAGE=de:ru` and `LC_ALL=C`, German wins.

- [x] **2. Give translators one source of text.** Replace the English flag
  and inline string pairs in `kbd53-i18n` with a registry and UTF-8 TOML
  catalogs keyed by meaning. Start by moving English and Russian without
  changing their behaviour. Compile static Rust messages and check named
  arguments at build time. Generate the Linux menu strings from the same
  catalogs. Check for missing, extra or empty messages, mismatched arguments
  and stale generated files. Fall back to the English message if a translation
  is unavailable at runtime. Never display a raw key. Keep builds offline
  and avoid disk access in the input loop. Use complete messages and neutral
  counter labels. Give built-in dictionaries a translated label directly
  instead of editing the text of a diagnostic after formatting.

- [x] **3. Keep every window in sync.** Distinguish the saved preference
  (`language=auto`) from the service's effective language (`lang=de`).
  Add a keyboard-accessible selector with System and its resolved language,
  **Deutsch**, **English** and **Русский**. Update views, previews, hints and
  menus on the next status refresh, even if only the effective language
  changed. Render status codes in the current language. Keep previous command
  output intact and use the new language for the next command.
  Preserve the open page, draft, cursor, selection, confirmation dialog,
  pending suggestion and any still-valid undo. A language change alone
  must never switch a keyboard or clear word history. Handle stopped or
  older services and failed saves without showing a false success. Settings
  can save while stopped. If `kbd53 language de` cannot reach the service,
  leave the profile alone and explain how to open Settings.

- [x] **4. Complete all user-facing surfaces.** Use the same terminology
  for each action. Keep identifiers, commands, shortcuts, paths, input
  examples and machine-readable replies intact. Keep private text out of
  diagnostics. System-owned permission prompts follow the operating system.

  | Surface | Include in the first milestone |
  | --- | --- |
  | Settings | Input test, layouts, rules, apps, case, prompts, tooltips, paused states, errors and expired suggestions |
  | Linux | GNOME menu and notifications, X11 indicator, password warnings, launcher metadata and setup with the selected profile |
  | macOS | Menu bar, permission guidance, startup, restart and diagnostics. Pass labels from Rust to AppKit and declare the three languages with English as the bundle fallback |
  | Commands | Help, service startup, setup, extension management, diagnostics and actionable error text |

  Generate the GNOME extension before computing its installation checksums.
  Keep ownership checks intact. Test the transition while the previous
  extension is still loaded. Pass the selected `--config` path through to
  setup even when it contains spaces.
  Document how to reset `de` to `auto` before downgrading to 9.4.0.

- [x] **5. Review the German interface in context.** Use concise labels
  such as *Autokorrektur*, *Nur manuell* and *Rückgängig*. Distinguish
  *Sprache* from *Tastaturbelegung*. Verify umlauts, ß, shortcuts, long
  layout names and counters at 0, 1, 2, 5 and 21. Check all three languages
  at 456 × 410 and 516 × 632 at 100%, 125% and 150% scaling. Keep every
  action reachable by keyboard, with wrapping or scrolling where needed.

- [ ] **6. Verify the packages and document how to add a language.** Run
  catalog checks, `make verify` and targeted mutation tests. Exercise
  `ru → de → en → auto` from Settings and the CLI, including an unsaved
  rule, a paused service and a restart. Verify GNOME Wayland with and
  without the extension, X11, the Linux packages and native Mac menus on
  Apple Silicon and Intel. Check clean installs, migration from 9.4.0 and
  returning to 9.4.0 after resetting the language.
  Record screenshots, results and any hardware gaps in the test report.
  Update the user guide, sample settings and contributor instructions.

  - [x] Test Linux, profile migration, the shared settings window and
    service. Check the user and contributor guides and the sample profile.
  - [x] Cross-build the Mac app and link both native test suites. Verify
    bundle metadata, signatures and the simulated keyboard workflow.
  - [ ] Run the packaged window and menu checks on Apple Silicon and Intel.
    Test prompts, real input and focus changes on a physical Mac.

### Adding more languages

A fourth language using an existing script should need a catalog, its
language metadata and review in the app. Prove this with a test-only
expanded locale. The `en-XA` exercise covers build validation, the settings
picker, commands, profiles and generated menus in a disposable copy.
Keep the test locale out of the public selector. Before shipping
additional scripts, test regional and script variants, plural rules, number
formats, font coverage, shaping, line breaks, bidirectional text and mirrored
controls. Verify caret movement and selection with mixed-script samples.
Enable each language once its translations and rendering pass review.

## 9.4.0

A US, German and Russian setup can correct English
and Russian directly, leave German available to the system and preserve a
two-layout setup without new configuration. A check mark records implemented
behaviour. See [the user guide](GUIDE.md), [design notes](DESIGN.md) and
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
