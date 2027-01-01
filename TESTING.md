# Testing kbd53 9.7.5

Run commands from the repository root. Start with [build and package checks](#build-and-package-checks).
For input handling, use the [isolated Linux desktops](#isolated-linux-desktops)
and the [physical Mac checklist](#on-a-physical-mac). Record the package digest,
OS and desktop versions, input sources in order, and any failures. Use dummy
text throughout.

## Automated releases

[Build and release](.github/workflows/release.yml) runs on branch pushes and pull requests.
Ubuntu 24.04 checks formatting, runs Clippy, workspace tests and publication tests,
then builds and checks the Debian package, portable archive and source bundle.
The publication build, ordinary branches and pull requests run on Intel.
Pushing an `arm64/*` branch selects an Apple Silicon runner for the same
suite. It cannot publish a release. Each Mac runs native tests and builds
Apple Silicon and Universal packages with Xcode. The job mounts both
disk images read-only, checks the
signatures and compares the apps with the ZIPs. On a compatible CPU it runs
both executables, checks the system keyboard list and diagnostics in a
temporary profile, and opens the native settings window. Permission prompts
and physical keyboard input still need a desktop test. The desktop suites
and mutation tests run separately from this workflow.

After both jobs pass on the current tip of `master` in `pkg-tool/kbsw`, GitHub
Actions publishes the stable version from `[workspace.package]` in `Cargo.toml`.
Keep `Cargo.lock` in sync when changing versions. No manual tag, upload or
personal token is required. Only the release job receives write access.
It checks GitHub's SHA-256 digests for all seven packages and `SHA256SUMS` before
making the draft public. Repeating a build preserves the published files. A
later successful run can finish an interrupted draft owned by the workflow.

Add English highlights to `releases/<version>.md` for each release. See
[the 9.3.0 notes](releases/9.3.0.md) for an example. The publisher appends
versioned links to all downloads, installation instructions and macOS permission
notes. Missing or blank highlights stop publication before the workflow
creates or updates a draft.

Run `python3 tests/test_release.py` with Python 3.11+ to test publication offline.
On macOS, `make macos-dmg MACOS_ARCH=arm64` builds an Apple Silicon image.
Use `make macos-dmg` for Universal. The app has an ad hoc signature and no
Developer ID or Apple notarization.

## Build and package checks

The application and regular tests require Rust 1.85+ and the [build dependencies](GUIDE.md#build-from-source).
Install Clippy and rustfmt for a full check. If cargo-mutants is missing,
`make install-mutants` builds version 27.1.0 in `target/tools` with Rust 1.88+.

```sh
make verify
make package PLATFORM=linux LINUX_GLIBC=2.39
make check-package PLATFORM=linux
```

`make verify` runs Clippy with warnings treated as errors, workspace tests,
catalog checks, mutation tests for the correction core and interface language
selection, and a rustfmt check. Use `make test` for a quick workspace run.
Service tests need local Unix sockets.

The Linux example uses Zig and cargo-zigbuild. Omit `LINUX_GLIBC=2.39` for a
native build. See [macOS checks](#macos-checks) for Mac packages.

Run `make check-package` as a regular user. Install the dependencies listed
in the package's `Depends` field, plus `fakeroot` and `desktop-file-utils`.
The script verifies checksums, package contents, license notices, the desktop
entry and dictionaries. It scans executables for embedded home directory
paths and installs and purges the package in a temporary tree with a private
dpkg database. Set
`KBD_TEST_PREVIOUS_DEB` to a trusted older package to test an upgrade.
The host's groups, device permissions and desktop settings stay unchanged.

To check reproducibility, extract `dist/kbd53-9.7.5-source.tar.gz` into an empty
directory. Repeat `make package` with the same `PLATFORM`, `LINUX_GLIBC` and
`MACOS_ARCH` and compare `dist/SHA256SUMS` with the original. Match the compiler,
system libraries and packaging tools. Set the same `SOURCE_DATE_EPOCH` when
comparing separate Git checkouts. With Cargo and dictionary caches populated,
repeat the build using `make package-offline`. To use an external dictionary
archive cache after `make release`, run `scripts/package-linux.sh --cache DIR`.

## Settings window

Read the [design study](UX-RESEARCH.md) for user tasks and tradeoffs.
Run the widget tests and the service examples on a development machine
without sending input to a desktop.

```sh
cargo test --locked -p kbd53-ui view::
cargo test --locked -p kbd53-ui editor::tests
cargo test --locked -p kbd53-app input_examples
cargo test --locked -p kbd53-app sources::preview
```

The checks cover the following interactions.

- Open the word-key menu with Enter or Space, move up and down past a busy
  key, wrap at both ends, confirm and cancel. Check that the selected row
  retains its highlight and check mark when focus moves. Close the case and
  Stop dialogs with the keyboard. Focus returns to the opener.
- At 456 × 410, open the language picker. Use Home then Shift+Tab and End
  then Tab. Both must close the popup and focus the picker without changing
  the launch-at-login setting. Escape and a completed language change must
  also return focus. Continue to Stop and check its entire focus outline.
  Repeat with a pointer. A real click uses a separate egui input path.
- Enter a valid rule, try Ctrl+S or Command+S, then repeat with a blank
  editor, invalid input and a confirmation on top. Leave the app picker with
  a draft. A late reply must leave that draft intact.
- Check examples for US, German and Russian sources against real correction
  plans. Changing a pair should update a suggestion and preserve a typed
  word or an intentionally cleared field.
- Check names, selected values, checked state, focus and activation with
  AccessKit enabled. Check the contrast of the main text colors, controls
  and both ends of the example gradient in both themes. These tests cover
  individual colors and interactions. They do not measure screen reader
  speech or substitute for visual review.

On an [isolated desktop](#isolated-linux-desktops), inspect the window at
the default 800 × 640 points and after switching to a narrow window. In the
**wayland** suite check the three indicator images, shortcut alignment,
correction field, undo prompt and Clear. In **wayland-settings** compare
`light-ru.png` and `dark-ru.png`, then repeat in German and English.
The test uses the real desktop portal when
present and sends a fixture signal on a private bus on minimal images.
The AT-SPI test enables accessibility inside the test session and checks
the app by process ID. It verifies control names across language changes
and navigates to Rules and back with native accessibility actions.

## Interface languages

After [adding a translation](DESIGN.md#adding-a-translation), run the
following checks from the repository root with Python 3.11 or newer.

```sh
python3 scripts/sync-menus.py --check
python3 tests/test_localization.py
cargo test --locked -p kbd53-i18n
cargo test --locked -p kbd53 --test language
cargo test --locked -p kbd53-ui localized_window_and_keyboard_picker
./scripts/test-mutants.sh -p kbd53-i18n
```

The Python checks generate an expanded test locale in a temporary directory.
They also verify the desktop entry, GTK indicator and GNOME panel against
the catalogs, including punctuation, umlauts, ß and reordered fields.
The Rust build rejects incomplete translations. The window test uses real
egui input without a desktop session. It checks Tab, Enter and Space at
456 × 410, 516 × 632, 699 × 640, 700 × 410 and 800 × 640 points, including
both sides of the sidebar breakpoint. The cases use 1×, 1.25× and 1.5×
scaling, a long layout name and correction counts of 0, 1, 2, 5 and 21.

On a test desktop, run `kbd53-ui --check-ui` to draw each page and dialog
in each language without starting the service. In `wayland-settings`, check
the saved choice, the effective language, the Shell menu and CLI help for
Russian, German, English and System. Change languages with a paused service,
an open draft, an available undo and a pending suggestion. Use the screenshots
in the test's results directory to review alignment and wrapping.

To test a downgrade in an isolated profile, start 9.4.0 with each of
`ru`, `en`, `auto` and an absent language. Upgrade, select German and restart.
Ensure `kbd53 status` includes `language=de lang=de`. Run
`kbd53 language auto`, verify the key has been removed and open the same
profile in 9.4.0. Compare keyboard IDs, rules, shortcuts and comments.
A previously loaded GNOME menu can keep its old language until the next
login. Do not overwrite locally modified extensions.

## Short words and phrase boundaries

Use the [examples](GUIDE.md#short-words) with one ordinary space after
the last word. Test with the shipped dictionaries and the package's own
extension. Use a disposable profile for the desktop tests.

```sh
cargo test --locked -p kbd53-core --test short_words
cargo test --locked -p kbd53-app --lib short_words
cargo test --locked -p kbd53-macos --lib quartz
```

In the [isolated desktop suites](#isolated-linux-desktops), check the text,
the keyboard and the scope of undo. The expected cases include the following.

| Input or event | Expected result |
| --- | --- |
| Default settings, `b ghbdtn ` | `b привет ` |
| Enable **Short words (EN → RU)**, type `b `, wait briefly | No injection or change of keyboard |
| Finish `ghbdtn ` in that field | `и привет ` in Russian. One undo restores `b ghbdtn ` and English. |
| Type `ghbdtn b vbh ` without pausing | `привет и мир `. Cycling changes only the last word. |
| Type `qui`, press Home and End, finish with `z ghbdtn ` | `quiz привет `. Repeat for `web` and `pdf`. |
| Type `plan Z ghbdtn `, `b  ghbdtn ` or `f ns ` | Preserve the label, extra space or unconfirmed short pair. |
| Replace `b ` in the input handler with `h ` or `job ` | Preserve the editor change. Only the next word is eligible. |
| Replace the whole phrase with `ok ` or `b planet ` on the final space | Keep the editor's replacement, send no keys and offer no undo. |

The GNOME suite uses local page handlers for these editor changes. The test
field in Settings checks the size of the actual edit and the following cycle.
The Rust tests cover a pause before Backspace, selection and navigation,
disabled pairs, Keep rules, forced words and a queued keystroke. X11 and
Xwayland also exercise the fallback without a reported caret position.

## Mutation testing

[cargo-mutants](https://github.com/sourcefrog/cargo-mutants) changes one piece
of code at a time in a copy of the project and runs the tests. For each
survivor, check whether the change affects observable behavior and which test
would expose it.

```sh
make mutants
./scripts/test-mutants.sh -p kbd53-core -f crates/kbd53-core/src/rules.rs
./scripts/test-mutants.sh -p kbd53-macos -f crates/kbd53-macos/src/keys.rs
```

To check service and configuration changes relative to the last commit, run
the following in a working tree with changes to those files.

```sh
mkdir -p target/verification
git diff HEAD -- crates/kbd53-app/src crates/kbd53-config/src > target/verification/app.diff
./scripts/test-mutants.sh -p kbd53-app -p kbd53-config --in-diff target/verification/app.diff
```

The default scope covers `kbd53-core` and `kbd53-i18n`. The script forwards explicit
arguments to cargo-mutants, so include the package when narrowing the scope.
Set `CARGO_MUTANTS_JOBS=3` to use three workers. The script uses a temporary
home directory and clears desktop environment variables. Find `missed.txt`,
`caught.txt`, `unviable.txt`, `timeout.txt` and `outcomes.json` in
`target/verification/mutants.out/` after a run.

### Live layout status in 9.7.5

Run `cargo test --locked -p kbd53-ui` to cover active-badge syncing from
`STATUS`, clearing on unavailable or ambiguous layouts, stopped-service
active-layout polling on Linux, preserving drafts and confirmation modals
across enabled-list refreshes, and ensuring idle polls do not re-read the OS
registry. On macOS, `--check-ui` exercises `selectedSourceChanged:` through
the menu callback and verifies the queued action order (`Quit`,
`LayoutChanged`, then `Refresh` and `Restart` when restarting).

The focused mutation check exposed three gaps in the original tests. The
regressions cover a removed preview keyboard and repeated registry reads
for an unavailable or newly added input source. All 41 compilable mutations
were caught on the second run. Eight generated changes could not compile
because `LayoutId` does not implement `Default`.

```sh
./scripts/test-mutants.sh -p kbd53-ui \
  -f bin/kbd53-ui/src/editor.rs -f bin/kbd53-ui/src/control/layouts.rs \
  -F '::(sync_active_layout|set_active|poll_with|apply_layouts)' -j 2
```

### Local service replies in 9.7.4

Run `cargo test --locked -p kbd53-app --lib ipc::`. A fast peer may close
before the first read. Check a multi-chunk reply buffered before close,
an incomplete line at EOF and a partial command from a stalled peer.
Waiting uses one deadline for the entire message. The tests also check
that waiting leaves the read timeout untouched. On macOS, changing a
socket option after shutdown can fail even with a complete reply pending.
See [XNU socket options](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/uipc_socket.c#L4491-L4497).

The boundary tests cover an exact byte limit, a multibyte character
crossing that limit, and a pending connection when shutdown is already
signalled. These four isolated tests caught 18 mutations. One other
mutation failed to compile. Running the listener tests in isolation
also avoids hanging unrelated tests when a mutant ignores shutdown.

```sh
./scripts/test-mutants.sh -p kbd53-app -f crates/kbd53-app/src/ipc.rs \
  -F 'read_chunk|read_line|\bready\b' --cargo-test-arg=--lib --cargo-test-arg=-- \
  --cargo-test-arg=ipc::tests::buffered_reply --cargo-test-arg=ipc::tests::line_limit \
  --cargo-test-arg=ipc::tests::incomplete_messages --cargo-test-arg=ipc::tests::shutdown_wins
```

### Results for 9.7.3

The first pass exposed seven gaps, including repeated cycle commands,
holding a letter, completed-word counts, sharing the detector’s lexicons
and three escape sequences in keyboard IDs. The new tests exercise both
unchanged and changed settings. With US, German and Russian enabled, the
first manual step can keep the same spelling and move to German. The next
step must still reach Russian.

| Scope | Caught | Missed | Did not compile |
| --- | ---: | ---: | ---: |
| Core and interface languages | 399 | 0 | 36 |
| Key handling and word tracking | 73 | 0 | 1 |
| Correction policy, layout resolution and preferences | 30 | 0 | 5 |
| IBus field changes and X11 selection verification | 18 | 0 | 1 |
| Status parsing, cached preferences and leaving the editor | 16 | 0 | 0 |

Run `make mutants` for the first row. Reproduce the targeted checks with
cargo-mutants 27.1.0 from the project root.

```sh
./scripts/test-mutants.sh -p kbd53-app --cargo-test-arg=--lib \
  -f crates/kbd53-app/src/pipeline.rs \
  -F '::on_key|::on_release|::on_layout_key|::on_press|::on_text_key|::on_backspace|::buffer_key'
./scripts/test-mutants.sh -p kbd53-app --cargo-test-arg=--lib \
  -f crates/kbd53-app/src/correction.rs -f crates/kbd53-app/src/pipeline/commands.rs \
  -f crates/kbd53-app/src/sources.rs \
  -F 'manual_layouts|cycle_layouts|is_literal|matches_token|target_layout|set_preference|run_edit'
./scripts/test-mutants.sh -p kbd53-linux --cargo-test-arg=--lib \
  -f crates/kbd53-linux/src/layout/gnome/field.rs -f crates/kbd53-linux/src/layout/primary.rs \
  -F '::changed|::verified_text|valid_selection'
./scripts/test-mutants.sh -p kbd53-ui \
  -f bin/kbd53-ui/src/control.rs -f bin/kbd53-ui/src/editor.rs \
  -F 'status_identifier|confirm_leave|::set_status|::leave_editor'
```

### Results for 9.7.2

Mutations of the [technical text guard](crates/kbd53-app/src/correction.rs)
exposed two missing prose controls. In particular, `* from ghbdtn` alone
must not trigger the SQL guard. All 18 mutations were caught after adding
the controls. Run `scripts/test-mutants.sh -p kbd53-app -f crates/kbd53-app/src/correction.rs -F "is_literal|matches_token"`.

A second pass exercised login grants, peer credentials, cancellation,
undo and batch delivery on Linux and the portable Mac delivery code.
It exposed an unchecked pacing interval and a timeout in a mutated
Linux output loop. The Mac test now checks the delay between batches.
The Linux writer can only split a nonfinal packet. In the repeated run,
123 of 126 mutations were caught and two could not compile. Changing
bitwise OR to XOR in `next` is equivalent because the generation always
has its low bit clear before the permission bit is set.

### Results for 9.7.1

The core and localization suite caught 398 mutations. Another 36 did
not compile. A focused pass on login notifications, the queue and
layout-only undo exposed two missing checks. A failed focus lookup
after wake must release shortcuts. A logind owner change must match
both the bus name and the previous owner.

Extending the run to complete functions exposed ten more missing
assertions. These included the active layout shown in Settings, the
shortcut state on resume, the selection-only case command and the limit
on reusing letters typed before enabling automatic correction. With the
new tests the expanded run caught 95 mutations. Two did not compile.
No mutations survived either final run.

To repeat the service checks, use

```sh
./scripts/test-mutants.sh -p kbd53-app -p kbd53-linux -j 4 \
  -f crates/kbd53-app/src/pipeline.rs -f crates/kbd53-app/src/pipeline/edit.rs \
  -f crates/kbd53-linux/src/window/mod.rs \
  --re 'reset_session|discard_session_input|stale_session|Login::event|Login::matches|State::disconnected| in retry$|OrchState::handle_ipc|in guarded_edit$|in replace$|in apply_switch$|Undo::'
```

### Results for 9.7.0

The default core and localization run caught 395 mutations. Another 36
did not compile. To exercise the service's phrase logic separately, run

```sh
./scripts/test-mutants.sh -p kbd53-app \
  --re 'can_bridge|plan_switch|apply_switch|limit_short_history|observe_empty_sample' -j 4
```

The focused run caught 75 mutations and one did not compile. None survived
the final runs. Earlier passes revealed gaps around the two-second boundary,
pending words with a forced target, the maximum edit length and queries
for an ordinary word that needs no caret check. The new tests also distinguish
returning to a new field from reusing an app's remembered layout.

### Results for 9.6.0

The default core and localization run caught 344 changes. Another 35 did
not compile. A separate Linux run covered settings, input examples and the
service's choice of a valid test word. Earlier passes revealed weak tests
for Russian counts, left and right Shift, navigation between menu items,
the manual-only case and whether a target can replay the trailing space.
The revised tests check the visible labels, focus, highlighted row, actual
service request and the planner's result.

The focused run caught 128 mutations, five did not compile and one survived.
It changes `>` to `>=` when deciding which side of the control has room for
the shortcut menu. At exactly 202 points of space below it, the menu can fit
on either side at the tested sizes. The tests check visibility, alignment
and typical placements. They allow both choices at this boundary.

The separate automatic timing run caught nine mutations. Two did not
compile. It covers the key gap, time already spent in the desktop queue
and the delay before switching. The desktop tests also verify the
resulting text in Chromium.

```sh
./scripts/test-mutants.sh -p kbd53-ui -p kbd53-app \
  -f 'bin/kbd53-ui/src/view*.rs' -f 'bin/kbd53-ui/src/view/**/*.rs' \
  -f 'bin/kbd53-ui/src/editor.rs' -f 'crates/kbd53-app/src/sources*.rs' \
  -f 'crates/kbd53-app/src/sources/preview.rs' \
  -F 'session_status|word_menu| in (browse|choose|reveal)$|toggle_row|toggle_pair|Editor::(suggest_sample|sample_changed|preview_rule_pattern)|example_id|suggested_example|layout_title|cancel_picker|restore_focus|inactive_hint|undo_hint|Binding::pieces' \
  --test-package kbd53-ui --test-package kbd53-app
./scripts/test-mutants.sh -p kbd53-app -f 'crates/kbd53-app/src/pipeline.rs' \
  -F 'auto_delay|schedule_after_release'
```

### Results for 9.5.0

On Linux x86-64, `make verify` tested 379 mutations across the core and
localization crates. The tests caught 344, and the compiler rejected 35.
All 28 mutations in `kbd53-i18n` were caught. An earlier run exposed a
missing check for a profile parser that always returned System. A regression
test now checks that each profile value resolves to the same code as the CLI.

An additional UI run caught 15 of 18 mutations. Three only change macOS
code excluded from Linux builds. They remove the event loop builder or
one of two fields in the AppKit menu test fixture. Verify these on macOS.

```sh
./scripts/test-mutants.sh -p kbd53-ui -F 'language|State::set_status|language_picker'
```

### Results for 9.4.0

The following runs used cargo-mutants on Linux x86-64. The app rows cover
specific decisions. These mutation tests exclude native window system
calls and drawing the GUI.

| Scope | Total | Caught | Missed | Failed to compile | Timed out |
| --- | ---: | ---: | ---: | ---: | ---: |
| Full core | 351 | 316 | 0 | 35 | 0 |
| Configuration and saving | 163 | 160 | 0 | 3 | 0 |
| Layout diagnostics and dictionary coverage | 32 | 29 | 0 | 3 | 0 |
| Exception offers, preview, app policies and layout memory | 256 | 250 | 0 | 6 | 0 |
| Edit checks, delivery, selection, case, modifier taps, layout changes and history | 158 | 155 | 0 | 3 | 0 |
| Queued shortcuts, automatic timing and deadlines | 37 | 36 | 0 | 1 | 0 |
| Physical key press and release handling | 55 | 54 | 0 | 1 | 0 |
| Keystrokes buffered during startup and reload | 20 | 20 | 0 | 0 | 0 |
| Shortcut status and layout confirmation | 36 | 35 | 0 | 1 | 0 |
| Language and system locale | 22 | 22 | 0 | 0 | 0 |
| Settings shortcuts, hints and restrictions | 71 | 67 | 0 | 4 | 0 |
| Settings drafts, input test and app guidance | 53 | 51 | 1 | 1 | 0 |
| Linux startup hints and input group checks | 6 | 3 | 2 | 1 | 0 |
| IBus field notifications and tokens | 24 | 23 | 1 | 0 | 0 |
| GNOME shortcut reservations and focus without app IDs | 8 | 8 | 0 | 0 | 0 |
| GNOME version checks, setup and X11 client handling | 15 | 15 | 0 | 0 | 0 |
| Linux replacement batches | 17 | 16 | 0 | 1 | 0 |
| Mac physical keys and shortcut handling | 109 | 98 | 7 | 4 | 0 |
| Mac layout lookup and setup guidance | 9 | 8 | 0 | 1 | 0 |

Reviewing the survivors exposed real failures. A truncated word in a long
line or after Backspace could contribute its last letter to a subsequent
edit. For example, the service could replace the final `z` in `aaz ghbdtn`
with `я`. The new tests cover both causes, manual correction and queued
words. Configuration tests also caught silent fallback to defaults on an
unreadable file. Additional tests exercise held keys, delayed focus signals
and a double Shift measured from the first release.

The startup tests deliver keys from before service initialization, during
a reload and across a 750 ms queue delay. One surviving change would have
blocked the first complete word after an old modifier press. The test now
checks the next correction as well as the release of that modifier.

Seven Mac keyboard mutations and one IBus token mutation change bitwise OR
to XOR. The operands occupy disjoint bits so both operations give identical
results. A new Caps Lock chord test caught all three substitutions of AND
for OR. Another survivor disables a macOS-only Settings hint on Linux.
The native Mac suite checks that hint. Two mutations replace the return
value of the startup hint that probes real input devices. The Linux unit
tests cover the underlying decisions with simulated errors. The device
probe itself remains a gap in mutation coverage.

```sh
./scripts/test-mutants.sh -p kbd53-config
./scripts/test-mutants.sh -p kbd53-i18n
./scripts/test-mutants.sh -p kbd53-ui \
  -f bin/kbd53-ui/src/control.rs \
  -F 'case_keys|case_shortcut_hint|parse_key|Status::parse|Status::layout|Status::allows_fixes|Status::mode_title'
./scripts/test-mutants.sh -p kbd53-ui \
  -f bin/kbd53-ui/src/editor.rs \
  -f bin/kbd53-ui/src/view/options/rules.rs \
  -f bin/kbd53-ui/src/view/options/apps.rs \
  -f bin/kbd53-ui/src/view/sample.rs \
  -F '(Editor::dirty|Editor::confirm_leave|Editor::has_rule_draft|Editor::changed|Editor::save|Editor::pick|Editor::invalidate|memory_note|hint)'
./scripts/test-mutants.sh -p kbd53-macos \
  -f crates/kbd53-macos/src/desktop.rs \
  -F '(SourceInfo::new|source_at|setup_hint)'
./scripts/test-mutants.sh -p kbd53-app \
  -f crates/kbd53-app/src/sources.rs
./scripts/test-mutants.sh -p kbd53-app \
  -f crates/kbd53-app/src/pipeline/suggestions.rs \
  -f crates/kbd53-app/src/sources/preview.rs \
  -f crates/kbd53-app/src/pipeline/apps.rs \
  -f crates/kbd53-app/src/pipeline/memory.rs
./scripts/test-mutants.sh -p kbd53-app \
  -f crates/kbd53-app/src/pipeline.rs \
  -f crates/kbd53-app/src/pipeline/edit.rs \
  -F '(change_case|guarded_edit|deliver_text|unicode_starts|fits_delivery|write_change|LastWord::advance|apply_word_from|check_caret|plan_switch|manual_enabled|observe_layout|observe_toggle|manual_layouts|selected|selection_target|track_modifier_tap|case_modifier|OrchState::remember|OrchState::keep_last_word|sync_layout_context)'
./scripts/test-mutants.sh -p kbd53-app \
  -f crates/kbd53-app/src/pipeline.rs \
  -f crates/kbd53-app/src/pipeline/edit.rs \
  -F '(::queue_shortcut|::finish_pending|Pending::expired|auto_delay|schedule_after_release|AutoEdit::needs_unicode)'
./scripts/test-mutants.sh -p kbd53-app \
  -f crates/kbd53-app/src/pipeline.rs -F '::on_key'
./scripts/test-mutants.sh -p kbd53-app \
  -f crates/kbd53-app/src/pipeline.rs \
  -F '(::receive_key|::discard_queued_key)'
./scripts/test-mutants.sh -p kbd53-app \
  -f crates/kbd53-app/src/pipeline.rs \
  -f crates/kbd53-app/src/pipeline/edit.rs \
  -F '(::set_layouts_changed|::check_layouts|::unavailable_shortcuts|::shortcut_keys|::status_hint|::refresh_context|confirm_layout|confirm_toggle_burst)'
./scripts/test-mutants.sh -p kbd53-app \
  -f crates/kbd53-app/src/setup.rs \
  -F '(failure_hint|::failure_hint|input_group)'
./scripts/test-mutants.sh -p kbd53-linux \
  -f crates/kbd53-linux/src/layout/gnome/field.rs \
  -F '(Field::changed|Field::token|\bid\b|fallback)'
./scripts/test-mutants.sh -p kbd53-linux \
  -f crates/kbd53-linux/src/layout/gnome.rs \
  -F '(shell_bindings|anonymous_focus)'
./scripts/test-mutants.sh -p kbd53-linux \
  -f crates/kbd53-linux/src/layout/gnome.rs \
  -F '(mirrors_xkb|SourceInfo::needs_extension|client_delay)'
./scripts/test-mutants.sh -p kbd53-linux \
  -f crates/kbd53-linux/src/uinput.rs \
  -F '(send|pacing|erase_delay|replacement_events)'
```

### Historical results

The first two runs covered `buffer.rs`, `detector.rs` and `rules.rs`.
Full core totals exclude the service, GUI and compositor.

| Scope | Total | Caught | Missed | Failed to compile | Timed out |
| --- | ---: | ---: | ---: | ---: | ---: |
| Three core files with the original tests | 145 | 112 | 25 | 8 | 0 |
| Same files after seven more tests | 145 | 132 | 5 | 8 | 0 |
| Full core before cycling | 249 | 233 | 0 | 16 | 0 |
| Cycling in `rules.rs` before the word span test | 132 | 114 | 6 | 12 | 0 |
| Full core with cycling and the word span test | 275 | 251 | 0 | 24 | 0 |
| Mac key handling before the repeated Shift test | 61 | 54 | 3 | 4 | 0 |
| Same code with the repeated Shift test | 61 | 57 | 0 | 4 | 0 |

- A change from `>` to `>=` exposed a missing timeout check. Tests now press
  Backspace exactly at the idle timeout and just after it. Other additions cover
  punctuation between `us` and `ru+mac`, manual correction of only the suffix in
  `test,qzz`, ambiguous words and short words in a phrase. Some equivalent
  branches led to simpler conditions.
- Six survivors in `cycle_word_units` led to checks of the exact key ranges for
  `qz,zx`, `test,qzz` and `qzz,vbh`, including spaces and each step of a
  three-layout cycle.
- The first separate service and configuration run missed 12 mutations. Tests
  added Unix socket commands, checks for available menu actions and undo of the
  last queued step across three layouts. The follow-up caught all 66 compilable
  changes in the affected lines. Five more failed to compile.
- Three Mac mutations exposed a gap when the keyboard reports a shared Shift
  flag. Tests now distinguish release from an immediate second press on each
  side. These tests also run on Linux.
- Selection tests gained cases for interrupted touchpad taps, focus changes
  during Caps Lock, the zero-Backspace guard and selections far into a document.
  A Linux run on changes in `rules.rs`, `pipeline.rs`, `pipeline/edit.rs` and
  macOS `desktop.rs` caught 85 of 91 mutations. Four failed to compile. Two
  survived in the native macOS observer, which Linux test binaries exclude.
  The focus guard and UTF-16 range checks run on both systems.

## What differs between Linux and macOS

| Check | Linux | macOS |
| --- | --- | --- |
| Input and permissions | evdev reads keys and uinput sends edits. Check device access after a fresh login. | Quartz needs Input Monitoring and Accessibility. Reopen the app if prompted. |
| Layout order | GNOME with the extension selects XKB sources by ID. The IBus fallback requires exactly two XKB sources. Native X11 supports up to four XKB groups. | The Text Input Sources (TIS) API lists enabled layouts by input source ID. Unsupported sources can leave gaps in the list of indices. |
| App identity | The Shell extension reports an app ID or window class. X11 uses `WM_CLASS`. IBus alone cannot identify the app. | The foreground app supplies its bundle identifier. |
| Word and undo | Pause and Shift+Pause by default. F12 and double Shift are alternatives. Check shortcut reservation on native X11 and with the Shell extension. | Double left Shift and double right Shift by default. F12 and F15 are alternatives. Check system function key assignments. |
| Selection | The extension uses the focused field. X11 uses PRIMARY and the IBus fallback needs Xwayland for PRIMARY. GTK can also use AT-SPI. | Accessibility supplies the selection and its range in an editable field. |
| Restore a layout on focus | Optional on GNOME Wayland with the updated extension, XKB sources only and `per-window=false`. Unavailable on native X11 and with IBus alone. | macOS manages source changes between documents. kbd53 leaves restoration to the OS. |

With app rules in place, an unknown ID takes the strictest configured mode.
Off takes precedence over Manual only. Field protection depends on what the
desktop and app expose. Use a dummy password for checks and pause kbd53 before
typing sensitive data.

## macOS checks

For cross-building on Linux, prepare the local SDK and tools in the
[build instructions](GUIDE.md#build-from-source). With Cargo and dictionary caches ready,
build and check both platforms in one pass.

```sh
make package-offline PLATFORM=all LINUX_GLIBC=2.39
make check-package PLATFORM=all
```

Use `make check-macos` for the Mac ZIP alone. For a single architecture, pass
the same `MACOS_ARCH=arm64` or `MACOS_ARCH=x86_64` used for the build.

- [The archive checker](scripts/test-macos.py) verifies ZIP paths and file
  modes, Info.plist, the icon, licenses and dictionaries. It checks Mach-O
  architectures, system libraries, the minimum OS version, CodeDirectory page
  hashes, links to Info.plist and CodeResources, and nested resource hashes.
  See [Apple's guide to code signing hashes](https://developer.apple.com/documentation/technotes/tn3126-inside-code-signing-hashes).
  These checks detect packaging errors. Verify provenance against a trusted checksum.
- On a Mac, `make check-macos` also runs [the native checker](scripts/test-macos-native.sh).
  It unpacks the trusted archive in a temporary directory, runs `plutil` and
  `codesign --verify --deep --strict`, then starts both executables with
  `--version` on a compatible CPU. [Native checks](scripts/test-macos-doctor.py)
  run the packaged CLI against a private socket and exercise TIS, malformed
  preferences and redaction. The `--check-ui` run creates the AppKit window
  and status menu and draws the main page, Layouts, Rules, Apps and the case
  shortcut dialog in every supported language without starting the service or
  requesting keyboard access. It checks Pause and Resume, the restart
  action with and without permissions and the layout-change notice in
  each language. Restart goes to a private test channel. The same checks
  run from a compatible read-only DMG. They require a graphical login session.
- `cargo test --locked -p kbd53-macos` covers physical key maps, modifiers and
  login restrictions. A [simulated Quartz desktop](crates/kbd53-macos/src/scenario.rs)
  runs the service through IME startup, three layouts with gaps in their IDs,
  rules, manual subsets, app modes, selection, case, undo, protected fields
  and shutdown. It runs on Linux too. A Mac with a graphical session can
  additionally check Quartz events in memory without posting them.

For the native checks on macOS, sign in to a graphical session and run

```sh
KBD53_REQUIRE_QUARTZ=1 cargo test --locked --workspace --exclude kbd53-linux \
  --features kbd53-macos/native-check
```

The native test harness runs on the main thread. A private notification
center exercises wake, session activation and observer teardown. The test
also checks permission and Secure Input transitions. It loads the ABC, German
and Russian system keymaps without changing the enabled layouts. It checks
system shortcut filtering for F12, F15 and their Shift combinations.
Quartz events are sent to an offscreen AppKit text view. All six layout
directions, a highlighted word, an emoji before the caret, multi-character
case changes and undo are checked against the exact text and caret.
These tests exercise AppKit locally without posting to another application.

The [build workflow](.github/workflows/release.yml) opts into one additional
test on disposable GitHub-hosted Macs. With `KBD53_CI_LAYOUTS=1` the harness
temporarily enables any missing ABC, German and Russian keyboards. The app's
TIS selection code switches between each pair in both directions. Each
step checks the active source ID, index and key maps. Immediately after
the switch, the test reads the effective keyboard layout again. It uses
`UCKeyTranslate` on Y and Shift+Y and expects `yY`, `zZ` and `нН` in the
respective layouts. This does not require a physical key. Cleanup restores the
original source, disables only the keyboards the test added and checks the
enabled IDs. If a keyboard was added, both the addition and its removal
must invalidate the old snapshot. A switch using it must leave the active
source untouched. This mode refuses to run on a local login or a self-hosted
runner.

To compile the tests on Linux without executing Mach-O files, run this in Bash.

```bash
for target in aarch64-apple-darwin x86_64-apple-darwin
do
  (
    source scripts/macos-env.sh
    macos_env "$target"
    cargo clippy --locked --workspace --exclude kbd53-linux --all-targets \
      --features kbd53-macos/native-check --target "$target" -- -D warnings
    cargo test --locked --workspace --exclude kbd53-linux \
      --features kbd53-macos/native-check --target "$target" --no-run
  )
done
```

### On a physical Mac

These are manual acceptance steps. Use a separate account and an empty
TextEdit document. Test on Apple Silicon and repeat the Universal build on
Intel when available. Record each result separately from CI and simulation.

For 9.7.5, also leave **Settings → Layouts** open with no clicks and switch
between enabled OS keyboards (both with the service running and stopped),
add or remove a source, and check that unsaved edits and typed preview
samples survive.

For 9.7.4, repeat the [session and undo tests](#session-and-undo-regressions)
in TextEdit. Try user switching, sleep, a simple screen lock without sleep
and a permission change separately. Test the same document after return
and a second field in the same app. Check a multi-batch replacement
under load with only dummy text. Record any partial write and the last
confirmed field. A screen lock may generate no observed session transition.
Never use a real password for these checks.

1. Move `kbd53.app` to Applications and open it. The service should stay
   stopped until you grant **Input Monitoring** and **Accessibility**.
   If **Send corrections** still needs access, grant it too. Choose **Quit
   kbd53** and reopen the app if macOS asks for a restart. Closing Settings
   leaves the menu bar app running. Check that the service starts.
2. Start with ABC and Russian. With automatic correction on, type `ghbdtn` and
   Space in the test field. Expect `привет` followed by a space and Russian
   active. In TextEdit, type `руддщ` and Space. Expect `hello`, one space and ABC.
   With **Short words (EN → RU)** enabled, try the [short-word cases](#short-words-and-phrase-boundaries)
   in a new TextEdit document and after Command+A, Delete. Check both the
   visible spaces and the source after undo. Repeat navigation using the
   beginning and end of the line. In an editor reporting multiple selections
   or a protected field, verify that no automatic phrase is sent. Turn the
   option off and repeat the default case before testing other sources.
3. Add German to obtain ABC, German and Russian. Check that the menu bar
   reports **Keyboard layouts changed** and no longer advertises shortcuts.
   Try **Restart service** after resuming. Read the actual order and indices with
   `/Applications/kbd53.app/Contents/MacOS/kbd53 layouts`. Try every ordered
   pair of different sources, six switches in all, using `switch INDEX` with
   the same executable. Check the first physical Y key in the destination
   and the macOS indicator. Expect `y`, `z` and `н` respectively. To keep the
   editor focused during the switch, run
   `sleep 3 && /Applications/kbd53.app/Contents/MacOS/kbd53 switch INDEX`
   with the destination index and return to TextEdit within three seconds.
4. Disable automatic correction, enable cycling and start in ABC. Type `Y` and
   two spaces. For ABC → German → Russian order, double-tap left Shift three
   times to get `Z`, `Н` and `Y`. Both spaces must survive each step. Double-tap
   right Shift to return to `Н` and Russian. Repeat with F12 and Shift+F12,
   then F15 and Shift+F15 if available. Some keyboards require Fn. Try two
   rapid commands from ABC. Expect Russian `Н` and Undo to German `Z`.
   Check for a warning if the word key or its Shift combination is in the
   enabled macOS system shortcut list. Leave that key to the system.
5. Limit manual correction to ABC and Russian. German should remain selectable
   in macOS. In `hello ghbdtn hello` select only `ghbdtn` and correct it.
   Expect `hello привет hello`. Undo, then repeat with a drag and with Shift
   and the arrow keys. Check both neighbors and the clipboard each time.
6. Try F12 for word correction and F15 for case if both are free. Also try
   double Shift for words and double right Option for case if the latter
   gesture is free. Check Dictation settings first. With Russian active, select
   `Привет ё` and press the case key. Expect `ПРИВЕТ Ё` with Russian still
   active. Use the **word undo** shortcut to recover the exact mixed case.
   Select `HELLO!` under ABC and expect `hello!`. Deselect and press the case
   key again. The previous word must stay unchanged. A single Option tap,
   double left Option, or Option with a letter must never trigger the command.
7. Enable automatic correction globally. Choose three apps with editable
   fields. Leave one on Global, use the app picker to set a second to Manual
   only and a third to Off. Verify each bundle ID before saving. In Global,
   `ghbdtn` and Space should correct automatically. In Manual only, expect the
   original text until you correct the word or selection and try undo. In Off,
   press both shortcut keys before typing. They should reach the app, and
   typing should create no correction history. Return to Global and check
   that shortcuts and automatic correction work on fresh input.
8. Change fields, move the caret and switch away and back. Neither correction
   nor undo should reach old text. Repeat across pause and resume, a dummy
   password field and an unsupported input method. Return to ABC and check a
   fresh word. Check that kbd53 leaves document source switching to macOS.
9. Close the window and reopen it from the menu bar and Finder. Confirm there
   is one instance. Stop and restart the service, check saved preferences,
   then enable and disable launch at login. Enter an unsaved rule and
   minimize Settings. Choose Quit from the menu bar, then Stay. Check that
   the draft is still present. Repeat and choose Save. Check that the
   service socket disappears and that the rule survives the next launch.
   Repeat with Discard and check that the discarded rule stays absent.

## Linux package dictionaries

```sh
work=$(mktemp -d)
dpkg-deb -x dist/kbd53_9.7.5_amd64.deb "$work"
KBD53_TEST_DICTS="$work/usr/share/kbd53/dicts" \
  cargo test --locked -p kbd53-app --test real_words -- --nocapture
```

The test replays physical keys on `us` and `ru+mac` in both directions. It
checks manual correction, cycling back to the original, automatic correction
and preservation of correctly typed words. Each word runs on its own and with
a comma, period, exclamation mark and question mark. The terminal summary
covers the built-in words of at least three letters without punctuation.
Use it to spot regressions. Real typing accuracy needs an independent sample.

## Linux device permissions

After `make release`, run `scripts/test-permissions.sh` as a regular user.
For a Zig build, run
`scripts/test-permissions.sh target/x86_64-unknown-linux-gnu/release/kbd53`.
Bubblewrap supplies private `/etc` and `/dev` trees. Test commands stand in for
`sudo` and `id`. The script checks the udev rule contents and file mode,
repeated setup while waiting for a new login and refusal to overwrite a
modified rule. Host groups, kernel modules and devices stay unchanged.

## Isolated Linux desktops

Run [the desktop wrapper](scripts/test-desktop.sh) as a regular user. It
extracts the package into a private session. Use the wrapper for all files
under `tests/desktop`.

- All suites need Linux user namespaces, Bubblewrap, GCC, D-Bus, the package
  dependencies, XKB utilities, `at-spi2-core` and Python 3 with dbus and
  PyGObject with GdkPixbuf 2.0.
- Wayland uses GNOME Shell 46 or 50 with a virtual monitor, GJS, GTK 4,
  Chromium, `dconf-service` and `dconf-gsettings-backend`. Set
  `KBD_TEST_BROWSER` to the directory containing `chrome` or
  `chromium` if it differs from `/usr/lib/chromium`. The IBus suite also needs
  `ibus`, `ibus-daemon` and Xwayland. For `wayland-x11` install Xwayland
  and the GTK IBus modules, including `ibus-gtk3`, to exercise asynchronous
  delivery to Chromium.
- Native X11 needs Xvfb, xauth, xdpyinfo, setxkbmap, libXtst, GTK 3 and
  Ayatana AppIndicator with Python bindings. Set `KBD_TEST_XVFB` to override
  the Xvfb executable path.

```sh
scripts/test-desktop.sh wayland
scripts/test-desktop.sh wayland-ibus
scripts/test-desktop.sh wayland-x11
scripts/test-desktop.sh wayland-three
scripts/test-desktop.sh wayland-four
scripts/test-desktop.sh wayland-settings
scripts/test-desktop.sh wayland-memory
scripts/test-desktop.sh x11
KBD_TEST_PACKAGE="$PWD/dist/kbd53-9.7.5-linux-x86_64.tar.gz" \
  scripts/test-desktop.sh wayland
```

By default the wrapper picks the `.deb` for the version in `Cargo.toml`.
Its files appear under a private `/usr`, including the system GNOME extension.
With the extension enabled, the GNOME tests simulate a previous portable
installation and check that setup removes the user copy that would
otherwise hide the system extension.
The portable archive appears under `/opt/kbd53` and uses a disposable profile
for the extension. Set `KBD_TEST_PACKAGE` to either package for any suite.

The private GNOME 46 session has no systemd user unit or cgroup mount.
In the two suites that start Xwayland, [the test shim](tests/desktop/unmanaged.c)
reports the missing unit to Mutter so Xwayland can start. The shim is
limited to the test environment and is absent from application packages.

| Suite | What to check |
| --- | --- |
| `wayland` | Native Chromium with the extension and no X server. Check rapid typing, overlapping keys, Caps Lock, double Shift, Tab, Shift+Tab, Enter, silent field changes where reported, and a 200 ms delay opening the GNOME menu. Check the input test, a protected GTK field, a restart after adding a layout, autostart migration and disabling the extension. |
| `wayland-ibus` | With the extension disabled and two XKB sources, check Chromium on native Wayland and Xwayland, GTK 4 selections, input purpose and a third-source warning. On older Shell versions check the explicit startup refusal and unmodified input in both layouts. On both paths test enabling and disabling the extension with a separate keyfile, including preservation of sources and shortcuts. |
| `wayland-x11` | Chromium through Xwayland with the extension enabled. Check a selected word and phrase, cycling, case, undo, spaces and 16 typing rhythms. Verify that a slow edit keeps the highlight and the keyboard unchanged. |
| `wayland-three` | All six switches among `us`, `de` and `ru+mac`. The physical Y key gives `y`, `z` or `н`. Check identical text on a German step, undo, manual subsets, missing IDs and ambiguous selections. |
| `wayland-four` | All twelve switches among `us`, `de`, `ru` and `ru+mac`. Y followed by Shift+7 gives `y&`, `z/`, `н?` or `н.`. Check that ambiguous `ghbdtn&` survives until a specific Russian variant is allowed. |
| `wayland-settings` | Switch themes and interface languages, query AT-SPI, edit, pause and restart. Choose two of three sources, protect a word, close and recover a draft, assign a separate case key and undo two automatic corrections. Verify that only accepting the suggestion saves it. Check the app picker, Manual only, Off and release of F12 before the first letter. |
| `wayland-memory` | Learn different layouts in Chromium and GTK. Check the first key after focus, immediate typing, a held key, explicit switches, pause and handover to GNOME. Restoration must inject zero keys and carry no word or undo history. |
| `x11` | Native XKB in Xvfb with GTK 3. Check focus across three windows, session lock, app modes, StatusNotifierWatcher menu commands, Pause, F12, case binding conflicts, three-group cycling and all twelve switches across `us,de,ru,fr`. |

The three-source suite also checks rapid repeats of double left Shift, F12
and Pause. Each should take a US `Y` directly to a Russian `Н`. Undo must
restore the intermediate German `Z`. The two-source suite checks a full
turn followed by undo even when the displayed text appears unchanged.
The three- and four-source suites check GTK near startup and Chromium once
the session settles. Compare the typed characters and active layout after
every step, even when two layouts produce the same text. In an earlier GNOME
50.1 run with four sources, a Russian keystroke was followed by a US status.
A repeat passed all twelve switches but logged indicator errors. Those errors
also appeared when switching outside kbd53. Keep startup and steady-state
results separate when investigating a failure.

Layout memory defaults to off. The `wayland-memory` suite sets
`remember_layout = true` in `[apps]` and `per-window=false` in the
`org.gnome.desktop.input-sources` schema. It requires the updated GNOME Shell
extension and XKB sources only. Expect `memory=on` when active. With
per-window switching enabled, expect `memory=system` and the previous app
choices to be cleared. If typing races a focus change, the character must
match the final layout. A held key or explicit switch must prevent a late retry.

The X11 suite also holds a tray status reply on a private socket. It reads
the live D-Bus menu while that reply is pending, then sends a new status
and checks that the menu changes. A blocked GTK loop can prevent AT-SPI
from verifying a selection in another app.

Selection checks replace a word in the middle of a sentence using the keyboard,
a double-click and a drag. They compare neighbors, case, injected key counts,
active layout, cycling and undo. Clicking away or navigating should invalidate
the selection. GNOME also rejects requests from another session client.
X11 keeps CLIPBOARD intact, rejects stale PRIMARY and masked or oversized
selections, and checks the AT-SPI timeout with an unresponsive read-only GTK
process. Other cases change focus without typing, wait beyond the phrase
timeout or switch documents in one text view.

On older GNOME and Xwayland, compare the final text in the editor even
when the reported layout and event counts are correct. GTK and IBus can process
a direct key after a later Unicode commit. In Chromium on Ubuntu 24.04 this
could move a space or leave part of the old word after undo. Test a long
selection with many short words and the reverse direction. Both must fit
the delay budget. For a refused edit, verify zero injected keys and confirm
that typing one letter still replaces the entire selection. Check a single
long word separately. Busy editors can still queue events past the delay.

For the 9.6.0 input timing regression, include a 32 ms hold with a 45 ms
gap, then a 50 ms hold with a 60 ms gap that drops to 30 ms after Space.
Also test the changes from 120 to 22 ms, 150 to 55 ms and 180 to 25 ms. On a busy
GNOME desktop an early build switched to Russian while the next letter
arrived. The first word could stay unchanged, or a new letter could
interleave with the rewrite. Check every character and both spaces.
Replay a 12 ms release delay in a 140 ms gap with
`cargo test -p kbd53-app a_late_space_release` to check that the remaining
128 ms trigger a wait until 170 ms after release. Starting exactly at
130 ms could race the next key. Run
`cargo test -p kbd53-app a_new_press_during` to check that input arriving
during an actual switch still prevents every Backspace and clears undo.
This safety check takes precedence over completing a replacement.

For the 9.4.0 timing check on Ubuntu 24.04, repeat `ghbdtn vbh ` six times,
select the line and correct it. Change case, undo case, convert to English
and undo that conversion. Nine rounds passed all 45 comparisons with a
separate input relay. Repeating the pair eleven times must leave the
selection untouched. In a native Wayland window on GNOME 50.1 without the
extension, a short correction still sends deletion and replacement in one
write even when Xwayland is running.

On GNOME 46 with IBus, repeat the check in a native GTK 4 entry with
`GTK_IM_MODULE=wayland` and no X server. Clear it with Ctrl+A and
Backspace, type `ghbdtn` and press Space. The field must contain
`привет `, including its trailing space. Verify that undo brings back
only `ghbdtn `. The Mac scenario uses Command+A and Delete. Repeat with
Super+A on Linux or Control+A on Mac. Neither signals Select All. After
these commands, a partial selection or a field change, an unknown prefix
must still block automatic replacement.
Check that recognized terminal windows never trigger a selection read
and that ordinary manual word correction still works at the next word.

Each run has its own home, D-Bus, display, input devices and session lock state.
[The device adapter](tests/desktop/devices.c) handles evdev and uinput requests
on pipes. Synthetic events go through Clutter or XTest. The virtual keyboard
has both keyboard and mouse udev flags, REL_X and REL_Y axes and a virtual
sysfs path. This reproduces a combined Kanata device that a mouse filter could
otherwise discard.

Bubblewrap isolates the session from the network, physical keyboard and
regular browser profile. Chromium runs with its internal sandbox disabled
inside that environment and opens only a local test page.
The wrapper prints the run directory before startup. Check `results/result.log`,
`results/setup.log` and `results/package.sha256`. GNOME runs also save screenshots
and `results/gnome.log`. Verify physical devices, udev access after login and
desktop-specific shortcut conflicts separately on a test machine.

## Input recovery and technical text

For 9.7.4, run `scripts/test-desktop.sh wayland` and repeat with `x11`.
Use the isolated [login service](tests/desktop/session.py) for sustained
and brief login changes. The test checks the daemon's open evdev files and
the number of unread bytes during restrictions. Simulate a second graphical
login. A client with a different login must fail to read status, correct
the word or stop the service. A client outside a session scope needs a
single graphical login. Start X11 once each with a wrong seat, a console
session and two graphical logins. Each must refuse startup.

The [X11 recovery fixture](tests/desktop/hotplug.py) exchanges two private
FIFOs while Shift is held and again after `SYN_DROPPED`. It sends a partial
frame and fills the virtual output pipe. Verify new input succeeds without
a service restart. These are isolated simulations of physical device loss.

The [delivery tests](crates/kbd53-app/src/pipeline/tests/delivery.rs)
exercise silent field changes immediately after Backspace, an interrupted
write with no new physical input, undo during a queued edit and a refused
layout restore. Retry undo only when no text was sent and the context still
matches. On Mac also exercise the offscreen AppKit checks and the private
queue timeout. Native execution requires a graphical Mac.

In isolated Chromium with US and Russian (Macintosh), 24 technical inputs
were preserved with zero injected keys. This included all 13 previously
protected examples below, `git add ghbdtn`, `x = ghbdtn`, `name = "ghbdtn"`,
`{"id": "ghbdtn"}` and `SELECT * FROM ghbdtn`. The next `vbh` became `мир`.
Manual correction and Undo worked on the assignment, Git and SQL examples.
Standalone quotes and `select ghbdtn` still allow prose correction.
Test [the guard separately](crates/kbd53-app/src/pipeline/tests/literals.rs)
with both standard Russian and Russian (Macintosh).

For an independent check, start GNOME Text Editor in the private session
and save a scratch file after automatic correction, Double Shift following
two Caps taps, cycling, a line break, a selection and an assignment. Also
verify that the previous word is unavailable after creating a new tab.

## Session and undo regressions

Use the [isolated desktops](#isolated-linux-desktops). On Wayland, run the
default suite and `wayland-three`. On X11 run `x11`. The private
[logind fixture](tests/desktop/session.py) publishes the automatic alias
and the concrete session path. Only the concrete path emits property
changes. Its control interface exists solely on the test bus.

- While typing in the same editor, toggle LockedHint, Active, Remote and
  PreparingForSleep. Test both a sustained restriction and a round trip
  during a single D-Bus method call. Polling alone cannot observe that
  round trip. Check the real field, active keyboard and synthetic events.
  The previous word, undo and any pending offer must disappear. No
  correction may use keys typed during the restriction. Fresh input works.
- X11 also delays the first login lookup, fails the first sleep query
  and launches the service while sleep is pending. The transient failures
  should recover. Dropping the logind name or removing the session must
  block the old service even when the path still answers.
- With US, DE and RU, type `also` and Space on DE, then the physical US Y
  key. Expect `also z`. Force a switch using an exact rule, then undo
  twice. Check the keyboard after each step. Repeat without the rule
  using US `ghbdtn` with `allow_retype = false`. Neither case may inject
  text. The second undo must have no effect.
- Run the backlog tests for keys and socket commands received before a
  session change. Also queue keys while paused and process them after
  resume. They must never become the next word.

The following comparison repeats the selected Chromium trials from the
[9.7.0 study](#layout-and-literal-study) on the same isolated GNOME desktop.
Each fraction counts trials with the named outcome.

| Outcome | 9.7.0 | 9.7.1 |
| --- | ---: | ---: |
| German Z still types `z`, bundled dictionaries | 8/14 | 14/14 |
| German Z still types `z`, additional DE dictionary | 14/14 | 14/14 |
| First undo restores the keyboard after a forced layout change or with retyping disabled | 3/12 | 12/12 |
| Old word remains usable after a 220 ms lock or inactivity with both signals | 6/8 | 0/8 |
| Old word remains usable after a 1.5 s lock or inactivity | 0/2 | 0/2 |

The explicit-rule and no-retyping cases cover all three Linux shortcuts,
each with cycling on and off. No test wrote text for a layout-only change.
A simulated remote login blocked both automatic and manual edits.
These checks do not switch real users, put hardware to sleep or exercise
the macOS event tap.

## Layout and literal study

This baseline informs the [10.5.17 proposal](ROADMAP.md#10517-proposal).
It describes the unmodified local 9.7.0 Linux package on 27 December 2026.
The tests deliberately seek collisions. The fractions below describe only
these cases. They are unsuitable as estimates of user error rates.

**Setup.** Ubuntu 26.04, GNOME Shell 50.1 with the bundled extension,
Chromium 147.0.7727.55 on native Wayland. The AMD64 Debian package had
SHA-256 `56bef3dbe4ad841e092705d02a57feb31364104049408c347780a924b89d8288`.
These were separate experiments using temporary copies of the
[isolated desktop fixture](#isolated-linux-desktops). The standard suite now includes
selected regression cases. The 1,292 pass records from the earlier 18 desktop runs
include repeated cases on different systems and exclude these experiments.

Use a fresh profile and the local test page for each configuration.
Send physical keys through the synthetic keyboard, including Shift for
punctuation. Use the driver's normal tap timing, approximately 40 ms per
unshifted key. Clear the page and select the starting layout before each
trial. Check the actual field, active source and synthetic output after
at least 430 ms. Run once with automatic correction off to check that the
fixture types the intended literal. Repeat with it on, short words off
and no user rules. No command, query or URL was executed.

### Same text, different next key

With `us,de,ru+mac` in that order, start in DE. Type each word and a
space, then press the physical key marked Z on a German keyboard. The
same position produces Y on US. Lowercase input is intentional.

| German words | Bundled dictionaries | With optional German Hunspell | Auto pairs limited to US↔RU |
| --- | --- | --- | --- |
| `also fast bald hell rot nun` | All 6 switched to US and typed `y` | All 6 stayed on DE and typed `z` | All 6 stayed on DE and typed `z` |
| `nie war was hat die gut und hier` | All 8 stayed on DE and typed `z` | Same | Same |

The spelling before the probe key was identical in all 14 cases.
The six switches produced no retyping events. The package supplied English
and Russian Hunspell dictionaries and a small built-in German list.
For the comparison, use `scripts/fetch-dicts.sh --dest <temporary-dir> de`
and expose its verified `dictionary-de-3.0.0` to the isolated profile only.
Check the loaded source. For the pair test, set `layouts.pairs` to
`[["=us", "=ru+mac"]]` with the bundled data. `ghbdtn` and Space still
produced `привет ` and undo restored the US input.

Repeat each of the six switches, this time pressing the assigned undo
gesture **before** the probe key. With Double Shift assigned and cycling
off, `can_undo=false` and double right Shift left US active in all six.
With cycling on, `can_undo=true` and all six returned to DE. The next
key confirmed the layout. In 9.7.0, `write_change` in
`crates/kbd53-app/src/pipeline/edit.rs` cleared history for unchanged text.
`replace` recorded undo only for a changed string or a captured cycle. Keep manual and explicit
layout changes separate when testing a fix.

To keep a positive layout-only test after changing the dictionary policy,
add an exact rule with `pattern = "also"` and `target = "us"`. Type on DE
and try undo twice before the probe key. Separately, remove that rule,
set `detection.allow_retype = false` and type `ghbdtn` and Space on US.
Here are the 9.7.0 results across Double Shift, Pause and F12 bindings.

| Trigger | Cycling | First undo restored the starting keyboard | Next key |
| --- | --- | --- | --- |
| Exact rule | Off | 0/3 | `y` |
| Exact rule | On | 3/3 | `z` |
| Retyping disabled | Off and on | 0/6 | `н` |

No trial retyped the text or changed the source on the second undo.
See the [9.7.1 results](#session-and-undo-regressions) for the repeated trial.

### Literal boundaries

Start with US and send a final space after each string. The same results
held with two sources (`us,ru+mac`), with DE inserted between them and
with the extra German dictionary in the three-source configuration.

| Result with auto-correction on | Input before the final space |
| --- | --- |
| Preserved all 5 addresses and paths | `ghbdtn.invalid`, `https://example.invalid/ghbdtn`, `ghbdtn@example.invalid`, `ghbdtn.txt`, `/tmp/ghbdtn` |
| Preserved all 5 identifiers and options | `ghbdtn_test`, `ghbdtn-test`, `ghbdtn42`, `x=ghbdtn`, `--name=ghbdtn` |
| Preserved all 3 structured literals | `/^ghbdtn$/`, `` `ghbdtn` ``, `{"id":"ghbdtn"}` |
| Changed `ghbdtn` to `привет` and switched to `ru+mac` | `git add ghbdtn`, `select ghbdtn`, `"ghbdtn"` |
| Three prose controls | `ghbdtn` → `привет`, `ghbdtn!` → `привет!`, `hello` stayed on US |

The two-source trial also repeated 12 split inputs with no extra delay
and with 650 ms between parts. No result changed between those timings.
For example, `ghbdtn.` followed by `txt ` stayed a filename. With a space
alone it became `привет. `. Both `select * from ghbdtn` and
`name = "ghbdtn"` changed. One pause cannot classify the field.

Limiting automatic pairs to US↔RU still changed `git add ghbdtn`.
In the same test app, **Manual only** kept all 16 literals and the three
controls intact. With manual sources set to US and RU, the word shortcut
after `git add ghbdtn ` and the selection shortcut on `ghbdtn` in
`select ghbdtn` changed just that word. Undo restored the text and US.
**Disabled** prevented the word gesture and automatic correction.
These are Chromium textarea checks. Real terminals, IDEs, other desktops
and macOS still require separate tests.

### Simulated login signals

The 9.7.0 experiment used the GNOME extension and a private login service
with a boolean `Remote` property. Leave the local page in focus. Enable suggestions
and perform `vbh` → `мир` followed by undo twice. Check only whether the
status offer ID is nonzero. Do not fetch the suggested word.

| Mock login state during `ghbdtn` and Space | Field and keyboard | Pending offer |
| --- | --- | --- |
| `Active=true`, `LockedHint=true` | `ghbdtn `, US, no injection | Present |
| `Active=false`, `LockedHint=false` | `ghbdtn `, US, no injection | Present |
| `Active=true`, unlocked, `Remote=true` | `привет `, RU | Present |
| Explicit pause after restoring the local flags | Corrections blocked | Cleared |

The lock and inactivity trials produced no stale manual fix on return
after typing while blocked. A fresh word worked after resume. The 9.7.0 service
tested `Active` and `LockedHint` in
`crates/kbd53-linux/src/window/mod.rs`.

**No keys during the transition.** Type `ghbdtn` without Space, then
toggle a mock property while the editor stays focused. Restore it, wait
1.37 seconds and press double left Shift. Count cases where the old word
was **still converted after return**. The target for each row is zero.

| Change and duration | Property queries only | Also emitted `PropertiesChanged` |
| --- | --- | --- |
| Lock, 220 ms | 3/4 | 3/4 |
| Inactive, 220 ms | 3/4 | 3/4 |
| Lock, 1.5 s | 0/1 | 0/1 |
| Inactive, 1.5 s | 0/1 | 0/1 |

The second fixture emitted 20 D-Bus notifications, one at each edge.
The one-second idle check in 9.7.0 could miss a complete transition.
The short counts depend on poll timing. For a regression test, drive
both edges deterministically between polls and check that word, undo,
pending offer and queued edit are gone before the next gesture.

The mock changed properties on a private bus. It did not switch physical
users, create a remote connection or ask Shell to display a lock screen.
Real logins and device access require their own validation.

## Offline experiment on early correction

**The release still waits for a word boundary.** On the independent control
set, the best coverage was 12 of 257 wrong-layout words at least two keys
early, with four new false edits. The [release criteria](ROADMAP.md#9-evaluate-early-correction)
require at least 10% (26 words here), zero new false edits and a 95th
percentile lookup time below 1 ms.

Run the [replay](crates/kbd53-app/examples/early_correction.rs) on Linux with
XKB data and cached build dependencies. It uses the `us` and `ru` maps and
the bundled word lists. It reads no user input, starts no daemon and injects
no keys.

```sh
cargo test --offline --locked -p kbd53-app --example early_correction
cargo run --release --offline --locked -p kbd53-app --example early_correction
```

The baseline runs the normal detector on simulated word boundaries. Each
early model sees only the keys typed so far. It needs at least four letters,
no matching source prefix, no possible rule match and one allowed target
layout. A fresh key cancels the 150 ms timer. Gaps are 80 ms, with a 200 ms
gap every fifth key, staggered by token. Each token starts with a fresh
buffer. The replay assumes a perfect switch and at most one edit per token.

### Initial measurements

The original model required a single dictionary completion. It corrected
44 of 542 synthetic mistakes and 7 of 98 held-out mistakes at least two
keys early. It also changed `руддщДанные` and `руддщ_тест` before the next
key revealed an identifier. A regression test reproduces those counts.

### Independent control

The second experiment used the original examples for development and froze
a [new control set](crates/kbd53-app/examples/early_correction/control.rs)
before measurement. Removing repeats and overlaps with the original examples
by lowercase spelling left 257 prose words and 57 literals, including names,
code and URLs. Prose and dictionary words run once per layout. Literals run
only as written. The synthetic and control sets can share dictionary words.

Both [new models](crates/kbd53-app/examples/early_correction/evidence.rs)
wait if the target prefix is already a word. Strict requires one completion
with at least two letters left. Open accepts several completions if at least
half have two or more letters left. For unknown prefixes, both require every
adjacent letter pair to occur in the target dictionary and none in the source.
At least half the occurrences of the last pair must have two more letters.

Three Linux x86-64 release runs reproduced the following counts. Edit pairs
show correct fixes followed by false edits. New false edits count tokens
the baseline preserved or fixed correctly. Coverage uses all wrong-layout
tokens, including short ones. Lead is the median simulated time gained on
correct early actions.

| Set (wrong / preserve) | Model | Boundary | Early or boundary | New false | At least two keys early | Lead, ms | Lookup p95, ns |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Synthetic (542 / 542) | Original | 499 / 0 | 499 / 0 | 0 | 44 (8.12%) | 130 | 433–437 |
| Synthetic | Strict | 499 / 0 | 499 / 0 | 0 | 44 (8.12%) | 290 | 462–464 |
| Synthetic | Open | 499 / 0 | 499 / 0 | 0 | 74 (13.65%) | 290 | 355–461 |
| Original (98 / 136) | Original | 56 / 1 | 57 / 3 | 2 | 7 (7.14%) | 130 | 520–524 |
| Original | Strict | 56 / 1 | 58 / 1 | 0 | 8 (8.16%) | 290 | 692–704 |
| Original | Open | 56 / 1 | 61 / 4 | 3 | 14 (14.29%) | 290 | 535–704 |
| Control (257 / 314) | Original | 66 / 1 | 73 / 6 | 5 | 5 (1.95%) | 130 | 518–524 |
| Control | Strict | 66 / 1 | 78 / 4 | 3 | 11 (4.28%) | 210 | 752–758 |
| Control | Open | 66 / 1 | 79 / 5 | 4 | 12 (4.67%) | 290 | 569–746 |

Lookup timing excludes scheduling, layout activation and text delivery.
The original index retained 1,197 entries in 28,760 bytes. Each new model
retained 1,751 in 42,056 bytes. These counts exclude shared strings,
temporary storage and allocator overhead.

All five placements of the long gap failed the accuracy criteria on the
control set. A separate stress check replayed each wrong-layout word with
identical keys and pauses, then appended `_1` to the source spelling. For
example, `программа` and the literal `ghjuhfvvf_1` can both start with
`ghju` and a 200 ms pause. The baseline preserved all 257 paired identifiers.
Original changed 23, Strict 13 and Open 14. These constructed examples show
why a pause alone cannot establish intent. A future candidate would also
need desktop tests for lost or duplicated characters and stuck modifiers.
