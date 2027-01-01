# kbd53 · Keyboard layout correction

Typed `ghbdtn` instead of `привет`? Press **Space**. kbd53 fixes the word,
keeps the space and switches to Russian so you can keep typing. It works
in reverse too, turning `руддщ` into `hello`.

**[Download for Linux and macOS](https://github.com/pkg-tool/kbsw/releases/latest)** · [9.7.5](releases/9.7.5.md) · [User guide](GUIDE.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/how-it-works-dark.svg">
  <img src="docs/how-it-works-light.svg" width="840" alt="Type ghbdtn on the US keyboard. Space changes it to привет and activates Russian. Undo restores ghbdtn and the US keyboard.">
</picture>

## Try a correction

Enable at least two layouts in system settings. Test them in **Correction → Try it here**.
To fix a whole phrase, select it and use the same shortcut as for the last word.

| Installation | Fix word or selection | Undo |
| --- | --- | --- |
| <a name="install-on-linux"></a>[Linux](GUIDE.md#install-on-linux) · GNOME Wayland or X11 | <kbd>Pause</kbd> | <kbd>Shift</kbd> + <kbd>Pause</kbd> |
| <a name="install-on-macos"></a>[macOS 12+](GUIDE.md#install-on-macos) · Apple Silicon or Intel, experimental | Tap left <kbd>Shift</kbd> twice | Tap right <kbd>Shift</kbd> twice |

<p align="center">
<a href="GUIDE.md#try-a-correction"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/settings-dark.png">
  <img src="docs/settings-light.png" width="400" alt="Correction on GNOME after typing ghbdtn. The field shows привет and the shortcut to undo.">
</picture></a>
<a href="GUIDE.md#choose-layouts-rules-and-applications"><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/layouts-dark.png">
  <img src="docs/layouts-light.png" width="400" alt="Layouts on GNOME with English, German and Russian enabled. Russian is active and the preview shows руддщ becoming hello.">
</picture></a>
</p>

<a name="short-words"></a>Choose [which layouts to use](GUIDE.md#choose-layouts-rules-and-applications),
include [short words](GUIDE.md#short-words) or turn off automatic fixes.
The interface supports English, Deutsch and Русский.

**[Privacy](GUIDE.md#configuration-privacy-and-dictionaries)** · Corrections run locally.
kbd53 needs keyboard access. Some apps don’t report protected fields,
so pause before typing sensitive data.

[Build from source](GUIDE.md#build-from-source) · [Troubleshooting](GUIDE.md#troubleshooting) · [Tests](TESTING.md) · [Roadmap](ROADMAP.md) · [MITNC-1.0](LICENSE)
