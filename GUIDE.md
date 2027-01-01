# kbd53 user guide

[Overview](README.md) · [Downloads](https://github.com/pkg-tool/kbsw/releases/latest) · [Release notes (9.7.5)](releases/9.7.5.md) · [Testing](TESTING.md) · [Design](DESIGN.md) · [Roadmap](ROADMAP.md)

This guide covers **9.7.5** and uses the English labels. The
[interface](#interface-language) is also available in German and Russian.

[Try a correction](#try-a-correction) · [Shortcuts](#everyday-use) · [Layouts and rules](#choose-layouts-rules-and-applications) · [Build](#build-from-source) · [Troubleshooting](#troubleshooting) · [Uninstall](#upgrades-and-removal)

| System | Package | Input support |
| --- | --- | --- |
| [Linux x86-64](#install-on-linux) | Debian package or [portable archive](#portable-linux-archive) | GNOME Wayland and native X11. For Ubuntu 24.04 or later use the glibc 2.39 build. |
| [macOS 12 or later](#install-on-macos) | Apple Silicon `arm64` or Intel `universal`, DMG or ZIP | Experimental. The Mac app uses native keyboard layouts, Accessibility and a menu bar item. Physical input still needs testing on a Mac. |

## Install on Linux

Download the `.deb` and `SHA256SUMS` from the same release or
[build from source](#build-from-source). Run these commands in the download
directory, adjusting the version to match your package. Check for `OK` next
to the package you intend to install.

```sh
sha256sum --check --ignore-missing SHA256SUMS
sudo apt install ./kbd53_9.7.5_amd64.deb
```

1. Add at least two XKB keyboards in system settings, for example English (US)
   and Russian (Macintosh).
2. Run `kbd53 configure` as your regular user. It checks keyboard access,
   requests `sudo` if needed and enables the extension on GNOME. **System → Set up**
   in Settings runs the same command in a terminal. If prompted, sign out
   completely and sign in again.
3. Open **kbd53** from the application menu. If the GNOME extension is
   still off, click **Enable…**, review what it does and click **Enable**.
   The extension adds an arrow indicator to the top bar, identifies the active
   app and supports three or more layouts on GNOME Wayland. **On Ubuntu
   24.04 with GNOME 46, enable it even for two keyboards.** Settings
   explains when the [fallback](#troubleshooting) is available.
4. Click **Start** and [try a correction](#try-a-correction). Turn on
   **System → Launch at login** for automatic startup. Closing Settings leaves the
   service running.

**Keyboard access matters.** kbd53 reads keyboard events and uses
`/dev/uinput` for corrections. If `configure` adds your user to the `input`
group, other processes under that account can read keyboard events too,
including password keystrokes. Run the service as your regular user.
The GNOME extension skips password, PIN and private fields when the
application reports them. On X11 and GNOME without the extension, field
information can be missing. **Pause kbd53 before entering sensitive data.**

On Linux, use the default seat (`seat0`) with one graphical login per user.
When logind reports a locked, inactive or remote session, kbd53 closes the
input devices. A second graphical login for the same account also stops
corrections. Close the other login and type a fresh word to resume.
Commands from another login cannot control the running service.
A reported session change clears the previous word, undo, selection history,
suggestions and remembered app layouts, even if you return to the same field.
If logind removes your login or restarts, stop the service and start it
again in the active local desktop. An app connected to a remote computer
can still run in a local session. Use **Apps → Disabled** for such an app.
Where GNOME runs without logind, only the desktop's own protection and
the local account check are available.

### Portable Linux archive

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf kbd53-9.7.5-linux-x86_64.tar.gz
cd kbd53-9.7.5-linux-x86_64
./bin/kbd53 configure
./bin/kbd53-ui
```

If a new login is required, run the last command after signing back in.
Use `./bin/kbd53` for CLI commands. Keep the directory in place while
you use its extension or login entry. On Ubuntu, install any missing
runtime libraries with

```sh
sudo apt install libdbus-1-3 libxkbcommon0 libxkbcommon-x11-0 xkb-data libgl1 libegl1 \
  libwayland-client0 libx11-6 libxi6 libxrandr2 libxcursor1
```

The X11 tray icon needs a StatusNotifier host, `python3-gi`, `gir1.2-gtk-3.0`
and `gir1.2-ayatanaappindicator3-0.1`. Its menu shows the current shortcuts.
Use the keyboard to correct text without moving focus.

## Install on macOS

1. Open the DMG or unpack the ZIP and move `kbd53.app` to **Applications**.
   The build has an ad hoc signature and lacks Developer ID signing and
   [Apple notarization](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution/).
   macOS may block a downloaded copy. Check the download against the
   release checksum. If you trust the source and macOS cannot verify
   the developer, see [Apple's guide to opening downloaded apps](https://support.apple.com/en-us/102445).
2. In Keyboard settings add at least two keyboard layouts, for example
   **ABC** and **Russian**. Open `kbd53.app` from **Applications**.
3. Under **Permissions & startup**, click **Allow** beside **Input Monitoring**.
   Give kbd53 access to keyboard events in the macOS privacy settings.
4. Click **Allow** beside **Accessibility** so kbd53 can check the focused
   field and edit text. **Open** takes you to the relevant privacy settings.
5. If **Send corrections** appears, click **Allow** there too. This lets
   kbd53 send keystrokes to the active field. Relaunch if macOS asks.
6. The service starts when access is ready. If it shows **Stopped**, click
   **Start**. [Try a correction](#try-a-correction), then close Settings
   to leave kbd53 in the menu bar. Enable **System → Launch at login** if desired.

Use ordinary keyboard layouts. The app skips unsupported input methods,
Secure Input, detected protected fields, uncertain focus and typing with
Caps Lock enabled. Field detection depends on the foreground app and can
miss sensitive fields. **Pause kbd53 before entering sensitive data.** If
a function key runs a system command, check its binding or try the Fn key.

A reported change of user, sleep or loss of input permissions resets the
editing history. The service rechecks the field and keyboard before each
batch. macOS may not report a brief screen lock as a change of user.

To use the CLI from this guide, add the app's executable directory to your
current terminal session.

```sh
export PATH="/Applications/kbd53.app/Contents/MacOS:$PATH"
kbd53 doctor
kbd53 layouts
```

Before updating, choose **Quit kbd53** from the menu bar. Closing Settings
keeps the app running. If access still fails after an update, quit kbd53
again, remove the old entries under **Input Monitoring** and **Accessibility**,
add `/Applications/kbd53.app` again and reopen it. Before removing the app,
turn off **Launch at login** and revoke both permissions in System Settings.

With just one keyboard enabled, **Layouts** and `kbd53 doctor` can still
show its ID and whether it is active. Enable another keyboard and start
the service to use correction. If an input method is active, switch to a
regular keyboard layout first.

## Try a correction

Open **Correction**. The first panel lets you type through the actual
keyboard service. It suggests an example that works with the active layout
and your correction settings. The two keycaps show the same physical key.
For an English and Russian pair, try the following steps.

1. Turn **Auto-correct** on, select English (US) or ABC and click the
   field under **Try it here**.
2. Type `ghbdtn` and press Space. You should see `привет` followed by a
   space, with Russian active.
3. Keep the cursor in the field. Press **Shift+Pause** on Linux or tap
   **right Shift twice** on macOS. Undo restores `ghbdtn` and English.
   If you changed the shortcut, follow the undo hint above the field.
   Click **Clear** to empty it and try again.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/settings-dark.png">
  <img src="docs/settings-light.png" width="800" alt="Correction in kbd53 on Linux. Try ghbdtn to get привет. The shortcut list shows Pause to correct and Shift plus Pause to undo.">
</picture>

For a manual test, turn **Auto-correct** off. Type the word and follow the
prompt above the field. With the default Linux shortcuts, the **Pause** key
fixes the word. The **Pause** button in the window suspends the service.

The arrows in the GNOME panel show automatic correction. One arrow above
three keys means manual mode. Two bars indicate that correction is paused
or unavailable. Open the menu for the current status and shortcuts.

Use the sidebar to go straight to **Layouts**, **Rules**, **Apps** or
**System**. A narrow window puts these sections across the top. The
**System** page contains the interface language, startup, permissions,
diagnostics and the option to stop the service. Closing the window keeps
the service running.

## Interface language

Open **System → Interface language** or use the globe at the bottom of the
sidebar on another page. Choose
**Deutsch**, **English** or **Русский**. The first entry, **System**, shows
the language kbd53 will use automatically. All language names stay in their
own language, so you can switch back even if you pick the wrong one.
Use Tab to reach the list and Enter or Space to open it and select an entry.

Settings, the GNOME menu, the X11 tray and the Mac menu bar follow the new
choice. You can keep editing a rule while you change languages from a terminal.
Your keyboards, dictionaries, shortcuts, last word and available undo stay
the same. An open diagnostic report keeps its original text. Run it again to
read it in the new language. System permission prompts use the OS language.

| To use | With the service running | In `[general]` |
| --- | --- | --- |
| System preference | `kbd53 language auto` | Omit `language`, or set `language = "auto"` |
| German | `kbd53 language de` | `language = "de"` |
| English | `kbd53 language en` | `language = "en"` |
| Russian | `kbd53 language ru` | `language = "ru"` |

**System** removes the saved override. If the service is stopped, use Settings
to save a choice for the next start. With `kbd53 status`, `language=auto lang=de`
means that the service follows the system and is currently using German.

macOS supplies its preferred languages in order. Linux uses the first nonempty
value of `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` or `LANG`. Regional forms such as
`de_AT.UTF-8` select German. A list such as `fr:ru:de` selects Russian.
When none of the entries match, kbd53 uses English.

To contribute another language, see [Adding a translation](DESIGN.md#adding-a-translation).

## Everyday use

| Action | Linux default | macOS default |
| --- | --- | --- |
| Correct a selection or the last word | Pause | Double left Shift |
| Undo the last correction | Shift+Pause | Double right Shift |
| Change case in a selection | Unassigned | Unassigned |

- **Auto-correct** enables automatic correction at a space or punctuation
  mark. By default the detector looks for unambiguous words of at least
  three letters. A short neighbour can be corrected too, as in `z [jxe` →
  `я хочу`. During fast typing, kbd53 can wait briefly and correct two
  words together. Pressing Enter or moving the caret during that wait
  cancels the correction. Turn automatic correction off to work manually.
- **[Short words (EN → RU)](#short-words)** can include a conjunction or
  preposition in the same correction. The option starts off.
- In **Correction → Fix word or selection**, choose **2× Left Shift**,
  F12 or Pause (F15 on Mac). The next row shows the matching undo command.
  Use the arrow keys to browse available choices, Enter to select one or
  Escape to close the menu.
  Shift plus the chosen function key undoes a change. `kbd53 hotkey off`
  disables the built-in word shortcut. Enable **Cycle layouts**
  or run `kbd53 cycle on` to repeat the same gesture on the same word.
  For example, `ghbdtn → привет → ghbdtn`. Undo restores one step and ends
  the cycle. Even if you press twice in quick succession, Undo brings back
  the intermediate word. With `kbd53 cycle off` each word is corrected once.
- You can correct the last word before or after a space, even after a long
  pause or two accidental Caps Lock taps. After 15 seconds of inactivity
  kbd53 forgets the phrase and retains the last word. Enter, Tab, moving
  the caret, selecting, clicking elsewhere, editor commands and observed
  focus changes clear the old context. Going back never restores a word.
  Autocomplete, a caret moved by the editor or a silent field change
  can go undetected. If the caret has moved, select the word to fix it.
- To start over in a text field, press Ctrl+A then Backspace on Linux,
  or Command+A then Delete on Mac. The first new word can be corrected
  immediately. In a terminal or editor with different shortcuts, choose
  **Manual only** or **Disabled** in **Apps** if your desktop can
  identify the app. Otherwise, pause kbd53 while using that editor.
- Use the GNOME menu to correct or undo at the caret. For global system
  shortcuts, bind `kbd53 word`, `kbd53 case`, `kbd53 convert` (recent phrase)
  or `kbd53 undo`. Keep the editor focused. Opening a terminal to issue a
  command changes the context.
- `kbd53 pause` clears input history and releases reserved shortcuts.
  `kbd53 resume` restores operation. Stop the Linux service with `kbd53 quit`.

### Short words

Turn on **Correction → Short words (EN → RU)** with **Auto-correct** enabled,
or run `kbd53 short-words on`. This adds seven English key positions for
Russian words of one letter, in both cases. The keys `b f d c r j e` produce
`и а в с к о у` on a standard Russian keyboard.

Start in an empty field with English active. Type the keys below, including
the last Space. The first space stays visible while you type the next word.

| Keys | Result | Reason |
| --- | --- | --- |
| `b ` | `b ` | A single letter needs more evidence. Your word shortcut can fix it now. |
| `b ghbdtn ` | `и привет ` | The dictionary confirms `привет`. |
| `F rfr ` | `А как ` | The capital letter is preserved. |
| `f ns ` | `f ns ` | Both words are short. |
| `b z yt [jxe ` | `и я не хочу ` | A conjunction can introduce other short words. |
| `ghbdtn b vbh ` | `привет и мир ` | During fast typing, two confirmed words can include the letter between them. |
| `plan b ghbdtn ` | `plan b привет ` | A label after an English word stays intact. |

Undo restores the whole correction, including spaces and the previous
keyboard. With cycling enabled, the next word shortcut affects just the
last word. If the first word was already corrected when you typed the
next one, each correction has its own scope.

The extra rule needs a continuous stretch of typing and one ordinary space
between words. A pause of more than two seconds, a double space, a change
of focus or moving the caret can prevent it. On GNOME Wayland, install the
matching extension for the best coverage. On a Mac the app checks the
Accessibility caret. Where positions are unavailable, including X11 and
GNOME without the extension, an initial letter is left alone unless kbd53
observed Select All followed by Backspace (Delete on Mac). The test field
in Settings can confirm its own empty state on desktops that identify
the app. In other fields, the next full word and the manual shortcut
still work.

A literal `b` at the start of a field can look exactly like a conjunction.
If you often type labels, keep the option off or add a **Keep** rule for
that letter. A change made silently by the editor may go undetected.
Use `kbd53 short-words off` to return to the default.

### When typing code or commands

Auto-correction skips the value in common forms such as `x = ghbdtn`,
`name = "ghbdtn"`, `{"id": "ghbdtn"}`, `git add ghbdtn` and
`SELECT * FROM ghbdtn`. It can still correct the next word. Use your
word shortcut to change the value deliberately. Explicit rules take
priority. Ordinary quotes or a single keyword can also appear in prose,
so `"ghbdtn"` and `select ghbdtn` can still change. For whole files,
terminals and longer commands choose **Manual only** or **Disabled** in
**Apps**.

### Edit selected text

In `hello ghbdtn hello`, highlight `ghbdtn` and use your word shortcut.
The result is `hello привет hello`. Selection takes priority over history.
The app prefers the active layout if it can type the whole selection.
If several other layouts imply different physical keys, choose the source
layout and select again.

Under **Correction → Change selection case**, choose a free F12 or Pause (F15 on Mac), for example
`kbd53 case-key F12`. If both function keys are busy on Mac, choose
**2× Right Option** (`kbd53 case-key DoubleRightOption`). Use this only
if you do not already use that gesture for Dictation or another shortcut.

Select text and use the case shortcut to change `Привет` to `ПРИВЕТ` or `HELLO!` to
`hello!` without switching layouts. The active keyboard must be able to
type both versions. Select again before another change. Use the normal
undo shortcut to restore the exact original. `kbd53 case-key off` releases
the case shortcut.

Use a single editable line of up to 256 Unicode characters. The application
must expose its selection. kbd53 checks the range again before typing over
it and leaves the copy-and-paste clipboard alone. macOS uses Accessibility.
GNOME can use the field's selection. X11 uses PRIMARY, and the GNOME
fallback without the extension requires Xwayland. GTK selections made in
reverse may require an already running AT-SPI service. Stale PRIMARY data
can cause an edit to be skipped. Linux cannot always detect read-only text.
Avoid terminal selections and multi-cursor editing.

On X11, Xwayland and older GNOME Wayland sessions, an editor can apply
Backspace or Space late.
kbd53 spaces out those edits and checks the time needed in both directions
before switching. If it asks you to **select less text**, the original
selection is still highlighted. Try a shorter phrase and let the edit
finish before typing. For long passages in Chromium on GNOME Wayland,
use the browser's native Wayland mode when available.

If a correction stops partway through, check the text before continuing.
kbd53 cannot reliably tell how much the editor accepted. It skips the
unfinished word until a space and never tries to erase a partial edit in
another field. If only the return to your previous layout failed, check
the keyboard indicator. You can still undo a completed correction in the
same field.

## Choose layouts, rules and applications

The **Active** badge follows the system keyboard while **Layouts** is
open. Switching keyboards leaves your unsaved changes and preview text in
place. The preview uses its own source selector.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/layouts-dark.png">
  <img src="docs/layouts-light.png" width="800" alt="Layouts on GNOME. Russian is active and the preview shows руддщ becoming hello in English.">
</picture>

**Layouts** shows the desktop order, variants and dictionary coverage.
With US, German and Russian enabled, cycling can produce `Y → Z → Н → Y`.
Some adjacent layouts produce identical text. To go straight from US to
Russian, select that pair. German stays available in system settings.
Click **Set manual and automatic fixes separately** to edit each list. Use the
preview to see both results without editing a document.

- **Manual** applies to the last word, selection and cycling. Choose at
  least two full IDs from `kbd53 layouts`, or leave the list empty for all
  compatible layouts. Explicit switching and phrase conversion remain
  separate. `kbd53 switch 1` uses the index printed by the service.
- **Automatic** pairs work both ways. An empty list allows every pair.
  A legacy `ru` selector includes Russian variants. `=ru` selects only the
  standard keyboard. When variants disagree on the letter or separator,
  the detector can leave a word alone.

**Identical spellings.** When both the word and its separator would stay
the same, a dictionary match leaves the current keyboard active. Type
`also` and Space on DE and the next German Z still gives `z`. A rule or a
manual correction can switch keyboards without changing any letters. Undo
restores the previous keyboard once, even with cycling or retyping off.

After changing the system layout list, its order or XKB options, open
Settings. If you see **Keyboard layouts changed**, click **Restart**.
On Mac you can also choose **Restart service** from the menu bar.
Resume first if paused. While a restart is needed, kbd53 releases its
shortcuts and leaves your text alone. Restarting clears the last word
and undo history. Select an existing word to correct it again.
With an older service, choose **System → Stop**, confirm and click **Start**
to refresh the list.

In **Rules**, choose **Keep unchanged** or a destination layout for a
word or prefix. Matching ignores case. Any matching **Keep unchanged**
rule wins. Among destination rules, an exact match wins, followed by the
longest matching prefix. An exact destination rule can override a dictionary
entry and the minimum word length. A missing destination or excluded pair
leaves the text unchanged. The preview includes a valid draft. Click
**Save**, press Ctrl+S on Linux or press Command+S on macOS to apply changes.
The current valid word is included. Use **Add** to keep entering rules
before saving. When you change sections with a draft open, you can save,
discard or stay. Escape keeps the draft. If someone edited the same
settings on disk, the draft stays open for review.

**Suggest exceptions after two undos** is off by default. When enabled,
undo the same automatic single-word correction twice with kbd53 to receive
an offer in the menu and Settings. Review it in **Rules**. Acceptance saves
an exact **Keep unchanged** rule across layouts. Dismissal leaves the file
alone. The pending spelling expires after five minutes. Manual edits,
combined phrases and the editor's own Undo command do not count.

In **Apps**, click **Pick app**, focus the application once and return to
Settings to confirm its ID and mode.

| Mode | Automatic correction | Manual correction and undo |
| --- | --- | --- |
| Default mode | Follows **Auto-correct** | Available |
| Manual only | Off | Available |
| Disabled | Off | Off, with no input history |

When the desktop provides no app ID, the strongest configured restriction
applies. GNOME Wayland without the extension cannot identify apps. A
blocklist then disables correction everywhere.

**Remember each app’s layout** requires GNOME Wayland, the updated
extension, XKB sources only and [per-window switching](https://help.gnome.org/gnome-help/keyboard-layouts.html)
turned off. It remembers up to 64 app and layout IDs in memory. New input,
a held key or a manual switch cancels an attempt. On X11 another client can
change the layout during a switch, so kbd53 leaves layout memory to the
desktop. On macOS use the system's
[document input source setting](https://support.apple.com/guide/mac-help/mchl84525d76/mac).

## Configuration, privacy and dictionaries

Edit `~/.config/kbd53/config.toml`, then run `kbd53 reload`. See the
[annotated example](examples/config.toml), also installed under
`/usr/share/doc/kbd53/` by the Debian package. This Linux example sets
the interface to English, limits corrections to US and Russian (Macintosh)
and protects the literal spelling `ghbdtn`.

```toml
[general]
language = "en"

[layouts]
manual = ["us", "ru+mac"]
pairs = [["=us", "=ru+mac"]]

[[rules.entries]]
pattern = "ghbdtn"
```

Processing is local. The service holds recent input in memory. It requests
selected text only on a manual gesture. Typed words and selections stay
out of logs and network requests. Saved rules and app IDs live in the
configuration file. With suggestions enabled, one spelling may be available
to a client with access to the private control socket. Status contains an
opaque offer ID. See [data handling](DESIGN.md#controls-and-privacy).

The built-in lists cover English, Russian and German. Packages also include
English and Russian Hunspell dictionaries from
[wooorm/dictionaries](https://github.com/wooorm/dictionaries), read with
[Spellbook](https://docs.rs/spellbook/latest/spellbook/). `make install-dicts`
installs all three dictionaries for the current user. Add custom UTF-8 words
one per line in `~/.local/share/kbd53/dicts/en.txt` or `ru.txt` and reload.
Dictionary licenses accompany the files. Rust dependency notices are in
`share/doc/kbd53/THIRD-PARTY-NOTICES` on Linux and `Contents/Resources/` on Mac.

## Build from source

Use the repository root or unpack `kbd53-9.7.5-source.tar.gz`. The project
requires Rust and Cargo 1.85 or later, Make, Bash and Python 3.11+. Cargo uses
`Cargo.lock`. Packaging downloads two dictionaries and checks their SHA-256
digests. An installed copy can run offline.

| Command | Output in `dist/` |
| --- | --- |
| `make linux` | Debian package, portable Linux archive, source archive and checksums |
| `make archive` | Linux archives without `dpkg-deb` |
| `make macos` | Universal ZIP for Apple Silicon and Intel |
| `make macos MACOS_ARCH=arm64` or `MACOS_ARCH=x86_64` | Single-architecture ZIP |
| `make macos-dmg MACOS_ARCH=arm64` or `make macos-dmg` | ZIP and verified DMG on macOS |
| `make package PLATFORM=all LINUX_GLIBC=2.39` | Linux packages, Universal Mac ZIP and checksums from a Linux host |
| `make package-offline PLATFORM=all LINUX_GLIBC=2.39` | Same output using a populated Cargo cache, build tools and `target/dict-cache/` |

For development use `make build PLATFORM=linux` or `make release PLATFORM=macos`.
The equivalent script accepts `--linux`, `--macos`, `--all`, `--arch`,
`--package`, `--offline`, `--output` and `--glibc`. For example, run
`./scripts/build-release.sh --all --package --glibc 2.39 --offline --output dist`.
Set `SOURCE_DATE_EPOCH` to a Unix timestamp for repeatable packaging.
It defaults to the modification time of `Cargo.toml`. Override the Debian
maintainer with `DEB_MAINTAINER`.

### Linux build

On x86-64 Ubuntu with [Rust](https://rustup.rs/) installed, run

```sh
sudo apt install build-essential pkg-config libdbus-1-dev libxkbcommon-dev xkb-data \
  binutils dpkg python3 ca-certificates
make linux
make check-package PLATFORM=linux
```

To target Ubuntu 24.04 from a newer distribution, use Zig 0.15.2 and
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) 0.23.0.
Installing them locally in `target/tools/` requires Rust 1.88 or later and
`python3-pip`. Skip the first command if they are already on `PATH`.

```sh
make install-zigbuild
make linux LINUX_GLIBC=2.39
```

### Mac build

Install Xcode Command Line Tools on a Mac, then run

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
make macos
make check-macos
make macos-dmg MACOS_ARCH=arm64
```

A single-architecture build needs only its Rust target. On Mac the development
commands use the host architecture and `make ui` opens the app through Launch
Services. A DMG requires Apple's `hdiutil`.

**Cross-compiling from Linux** requires Clang, LLD, `llvm-ar`, `llvm-lipo`
and a local Mac SDK with AppKit. Install the LLVM tools on Ubuntu with
`sudo apt install clang lld llvm` and set `LLVM_BIN` for a custom location.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
export SDKROOT=/path/to/MacOSX.sdk
make install-rcodesign
make macos
make check-macos
```

The scripts also detect the SwiftPM Darwin SDK at
`~/.swiftpm/swift-sdks/darwin.artifactbundle/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk`.
With that installation, omit `SDKROOT`. The SDK stays on the build host.
The scripts link each slice with `ld64.lld`, merge with `llvm-lipo` and sign
with `rcodesign`. Linux checks package contents and signatures. See
[Mac testing](TESTING.md#macos-checks) for native checks and permission tests.

## Troubleshooting

1. In a graphical session run `kbd53 doctor` and `kbd53 status`. Check the
   integration, layout order, enabled dictionaries and per-app mode. On Linux
   check access to the keyboard and `/dev/uinput`. On Mac check permission
   to monitor input, read the focused field and send edits in Settings.
2. Try `kbd53 resume` and `kbd53 auto on`, then try the manual shortcut.
   If Settings reports a shortcut conflict, try double Shift for words
   or choose another free key. The word key needs its Shift combination
   for Undo. You can also bind `kbd53 word`, `kbd53 undo` and `kbd53 case`
   to system shortcuts. On Mac, check the foreground app too. Its shortcuts
   can be absent from the system list.
3. On GNOME run `kbd53 extension --status`. For `OK off` run `kbd53 extension`.
   Follow any sign-out prompt and restart kbd53. Enable user extensions in
   GNOME if globally disabled. The extension targets GNOME Shell 45–50.
4. On GNOME Wayland, running without the extension needs exactly two XKB
   sources, IBus and a supported shortcut such as Super+Space. It also needs
   GNOME Shell 48.8 or later on the 48 branch, 49.3 or later on the 49
   branch, or 50 and above. Older releases can report English while you
   type Russian. If kbd53 cannot verify the running version, enable the
   extension. Three or more sources always require it on GNOME Wayland.
5. Native X11 supports up to four groups. Other Wayland compositors and
   IMEs are unsupported. With Kanata, kbd53 uses the remapped virtual
   keyboard. Devices reporting both keyboard and mouse events work.

For a Linux debug log, stop the running service and start it in a terminal.

```sh
RUST_LOG=warn,kbd53d=debug,kbd53_app=debug,kbd53_linux=debug kbd53d
```

Review device names and paths before sharing diagnostics. For development
checks, including `make verify`, mutation tests and isolated Chromium and
GTK desktops, see [TESTING.md](TESTING.md).

## Upgrades and removal

Settings from 9.3.0 through 9.7.3 work without migration. If you still see
the old icon or language after updating the GNOME extension, sign out and
back in.

**Going back to 9.6.0 or earlier** after enabling short words requires
`kbd53 short-words off` while the new service is running. This removes
`short_words` from `[general]`. If you already downgraded, remove that key
from the profile before launching the older version.

**Going back to 9.4.0** with German selected requires one step first. Choose
**System** in Settings or run `kbd53 language auto` while 9.7.5 is running.
If you have already downgraded, remove `language = "de"` from `[general]`.

**Going back to 9.3.0 or earlier** also requires removing newer settings.
Back up your file before editing. Restore a compatible backup or remove `general.language`,
`general.case_hotkey`, `layouts.manual`, `rules.entries`,
`rules.suggest_exceptions`, `apps.manual_only` and `apps.remember_layout`.
Replace `=` selectors in `layouts.pairs` with
compatible legacy selectors. They may also match variants. For versions
before 9.1, remove `general.cycle_word`.

**On Linux**, stop the service with `kbd53 quit` and close Settings.
After installing an update run `kbd53 configure` from the new installation.
It updates a standard login entry. For a custom file, use
`kbd53 --config /path/to/config.toml autostart on`. When moving from a
portable copy to the Debian package, use `/usr/bin/kbd53 configure`. It
checks both copies of the extension and leaves modified files in place.
Sign out and back in after replacing the extension. Run `kbd53 version`
to check the running service.

Before uninstalling, run the applicable commands while the files are in place.

```sh
kbd53 quit
kbd53 autostart off
kbd53 extension --disable
```

Skip `quit` if already stopped, and skip the last command outside GNOME.
Only an unmodified user extension is removed automatically. The system
extension is removed with the package. Check whether other programs such
as Kanata need the device permissions before revoking them.

- If `configure` installed the udev rule, compare it with the packaged copy
  using `cmp /etc/udev/rules.d/99-kbd53-uinput.rules /usr/share/doc/kbd53/99-kbd53-uinput.rules`.
  For the portable archive, the reference is under `./share/doc/kbd53/`.
  Only if they match and the rule is unused, run
  `sudo rm -- /etc/udev/rules.d/99-kbd53-uinput.rules` followed by
  `sudo udevadm control --reload`.
- If the user joined `input` solely for kbd53, use
  `sudo gpasswd -d "$(id -un)" input`. Reboot for permission changes to apply.

Use `sudo apt remove kbd53` or delete the portable directory. Personal
settings and dictionaries remain in `~/.config/kbd53` and `~/.local/share/kbd53`.

## License

Copyright © 2026 `pkg <pkg@example.com>`. The project uses
[MIT + NO CLAUDE (MITNC-1.0)](LICENSE). See section 2 for the Anthropic
exclusion and section 2(c) for independent users. Third-party libraries
and dictionaries retain their own licenses.
