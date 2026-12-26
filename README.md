# kbsw · Keyboard layout correction for Linux and macOS

[Downloads](https://github.com/pkg-tool/kbsw/releases/latest) · [Build status](https://github.com/pkg-tool/kbsw/actions/workflows/release.yml) · [Testing](TESTING.md) · [Design](DESIGN.md) · [Roadmap](ROADMAP.md)

Type `ghbdtn` and press Space. With US English and Russian enabled, **kbd53**
replaces the word with `привет`, keeps the space and switches to Russian.
In the other direction, `руддщ` becomes `hello`. You can also fix an older
word by selecting it and pressing your correction shortcut.

This guide covers **9.4.0**. Check the version on the download page before
using the new settings. The [release notes](releases/9.4.0.md) describe
the changes from 9.3.0. Linux and macOS share the same Settings window.
The [interface language](#interface-language) can be English or Russian.
This guide uses the English labels.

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
sudo apt install ./kbd53_9.4.0_amd64.deb
```

1. Add at least two XKB keyboards in system settings, for example English (US)
   and Russian (Macintosh).
2. Run `kbd53 configure` as your regular user. It checks keyboard access,
   requests `sudo` if needed and enables the extension on GNOME. **Set up**
   in Settings runs the same command in a terminal. If prompted, sign out
   completely and sign in again.
3. Open **kbd53** from the application menu. If the GNOME extension is
   still off, click **Enable…**, review what it does and click **Enable**.
   The extension adds a keyboard icon to the top bar, identifies the active
   app and supports three or more layouts on GNOME Wayland. **On Ubuntu
   24.04 with GNOME 46, enable it even for two keyboards.** Settings
   explains when the [fallback](#troubleshooting) is available.
4. Click **Start** and [try a correction](#try-a-correction). Turn on
   **Launch at login** for automatic startup. Closing Settings leaves the
   service running.

**Keyboard access matters.** kbd53 reads keyboard events and uses
`/dev/uinput` for corrections. If `configure` adds your user to the `input`
group, other processes under that account can read keyboard events too,
including password keystrokes. Run the service as your regular user.
The GNOME extension skips password, PIN and private fields when the
application reports them. On X11 and GNOME without the extension, field
information can be missing. **Pause kbd53 before entering sensitive data.**

### Portable Linux archive

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf kbd53-9.4.0-linux-x86_64.tar.gz
cd kbd53-9.4.0-linux-x86_64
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
   to leave kbd53 in the menu bar. Enable **Launch at login** if desired.

Use ordinary keyboard layouts. The app skips unsupported input methods,
Secure Input, detected protected fields, uncertain focus and typing with
Caps Lock enabled. Field detection depends on the foreground app and can
miss sensitive fields. **Pause kbd53 before entering sensitive data.** If
a function key runs a system command, check its binding or try the Fn key.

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

1. In Settings, check that **Auto-correct** is on. Choose English (US)
   or ABC as the active keyboard and click **Input test**.
2. Type `ghbdtn` and press Space. You should see `привет` followed by a
   space, with Russian active.
3. Keep the cursor in the field. Press **Shift+Pause** on Linux or tap
   **right Shift twice** on macOS. Undo restores `ghbdtn` and English.
   If you changed the shortcut, use the undo hint beside **Input test**.
   **Clear** empties the field and puts the cursor back for another try.

## Interface language

Choose **System**, **Русский** or **English** in Settings. The GNOME menu,
X11 tray and Mac menu bar follow your choice. With the service running,
use `kbd53 language auto`, `kbd53 language ru` or `kbd53 language en` to
save the same choice. Keyboard layouts and dictionaries stay unchanged.

In `[general]`, `language` accepts `"auto"` (default), `"ru"` or `"en"`.
Choosing **System** removes this optional key. In automatic mode kbd53
uses the preferred languages from `NSLocale` on macOS. On Linux it reads
the first nonempty value of `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` or `LANG`,
in that order. It uses the first English or Russian entry in the list
and falls back to English if neither appears.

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
- Choose **Double Shift**, F12 or Pause (F15 on Mac) for word correction.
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

### Edit selected text

In `hello ghbdtn hello`, highlight `ghbdtn` and use your word shortcut.
The result is `hello привет hello`. Selection takes priority over history.
The app prefers the active layout if it can type the whole selection.
If several other layouts imply different physical keys, choose the source
layout and select again.

Under **Case…**, choose a free F12 or Pause (F15 on Mac), for example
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

## Choose layouts, rules and applications

**Layouts** shows the desktop order, variants and dictionary coverage.
With US, German and Russian enabled, cycling can produce `Y → Z → Н → Y`.
Some adjacent layouts produce identical text. To go straight from US to
Russian, select that pair. German stays available in system settings.
Click **Configure manual and auto separately** to edit each list. Use the
preview to see both results without editing a document.

- **Manual** applies to the last word, selection and cycling. Choose at
  least two full IDs from `kbd53 layouts`, or leave the list empty for all
  compatible layouts. Explicit switching and phrase conversion remain
  separate. `kbd53 switch 1` uses the index printed by the service.
- **Automatic** pairs work both ways. An empty list allows every pair.
  A legacy `ru` selector includes Russian variants. `=ru` selects only the
  standard keyboard. When variants disagree on the letter or separator,
  the detector can leave a word alone.

After changing the system layout list, its order or XKB options, open
Settings. If you see **Keyboard layouts changed**, click **Restart**.
On Mac you can also choose **Restart service** from the menu bar.
Resume first if paused. While a restart is needed, kbd53 releases its
shortcuts and leaves your text alone. Restarting clears the last word
and undo history. Select an existing word to correct it again.
With an older service, use **Stop service** and **Start** to refresh the list.

In **Rules**, choose **Keep unchanged** or a destination layout for a
word or prefix. Matching ignores case. Any matching **Keep unchanged**
rule wins. Among destination rules, an exact match wins, followed by the
longest matching prefix. An exact destination rule can override a dictionary
entry and the minimum word length. A missing destination or excluded pair
leaves the text unchanged. The preview includes a valid draft. Click
**Save** to apply changes. If someone edited the same settings on disk,
the draft stays open for review.

**Suggest an exception after two undos** is off by default. When enabled,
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

**Remember layout until kbd53 exits** requires GNOME Wayland, the updated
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

Use the repository root or unpack `kbd53-9.4.0-source.tar.gz`. The project
requires Rust and Cargo 1.85 or later, Make, Bash and Python 3. Cargo uses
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

Settings from 9.3.0 work without migration. Back up your file before editing.
Before downgrading, restore the backup or remove `general.language`,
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
