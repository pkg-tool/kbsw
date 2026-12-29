#!/usr/bin/env python3
"""Exercise TIS, diagnostics and the native settings window without a daemon."""

import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


PROFILE = """\
[general]
language = "ru"
hotkey = "DoubleShift"
case_hotkey = "F15"
cycle_word = true
[layouts]
manual = ["com.apple.keylayout.ABC", "com.apple.keylayout.Russian"]
pairs = [["=com.apple.keylayout.ABC", "=com.apple.keylayout.Russian"]]
[apps]
remember_layout = true
manual_only = ["org.example.Kbd53PrivateApp"]
[ipc]
socket = "fallback.sock"
[rules]
suggest_exceptions = true
[[rules.entries]]
pattern = "Kbd53PrivateWord"
target = "Kbd53PrivateTarget"
"""


def environment(home):
    env = os.environ.copy()
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_DATA_DIRS", "XDG_RUNTIME_DIR"):
        env[key] = str(home)
    return env


def doctor(binary, home, profile):
    settings = home / "config.toml"
    settings.write_text(profile, encoding="utf-8")
    # A relative path in the private cwd also avoids the short Darwin socket path limit.
    command = [binary, "--config", settings, "--socket", "private.sock", "doctor"]
    try:
        run = subprocess.run(
            command, env=environment(home), cwd=home, capture_output=True, encoding="utf-8", timeout=15
        )
    except subprocess.TimeoutExpired:
        sys.exit("FAIL kbd53 doctor timed out")
    # Never print raw diagnostics. Even a parse error could include a private spelling.
    if "kbd53private" in (run.stdout + run.stderr).lower():
        sys.exit("FAIL kbd53 doctor disclosed a private rule or app ID")
    if run.returncode != 1:
        sys.exit(f"FAIL unexpected kbd53 doctor exit code {run.returncode}")
    if settings.read_text(encoding="utf-8") != profile:
        sys.exit("FAIL kbd53 doctor modified its configuration")
    return run.stdout, run.stderr


def check(binary, home):
    # Independent anchors catch untranslated output even if a catalog entry
    # exists. Only the interface language changes between these queries.
    cases = {
        "de": ("Dienst nicht erreichbar", "Paare für die Autokorrektur",
               "Reihenfolge der Belegungen", "Fügen Sie mindestens zwei Eingabequellen hinzu"),
        "en": ("Service unavailable", "Auto-correction pairs",
               "Layout order", "Add at least two input sources"),
        "ru": ("Служба не отвечает", "Автоисправление (пары)",
               "Порядок", "Добавьте хотя бы две раскладки"),
    }
    layouts = None
    for code, (offline, pairs, order, setup) in cases.items():
        profile = PROFILE.replace('language = "ru"', f'language = "{code}"')
        output, _ = doctor(binary, home, profile)
        if f"{offline} (private.sock)" not in output or pairs not in output:
            sys.exit(f"FAIL doctor did not report the configured pairs and private socket ({code})")
        if any(other[0] in output for key, other in cases.items() if key != code):
            sys.exit(f"FAIL mixed diagnostic languages ({code})")
        result = re.search(rf"^{re.escape(order)} \(([1-9][0-9]*)\): (.+)\.$", output, re.MULTILINE)
        if not result:
            sys.exit(f"FAIL doctor did not enumerate any usable TIS keyboard layouts ({code})")
        if layouts is not None and result.groups() != layouts:
            sys.exit(f"FAIL changing the interface language changed the TIS layout list ({code})")
        layouts = result.groups()
        if layouts[0] == "1" and setup not in output:
            sys.exit(f"FAIL missing setup guidance for a single input source ({code})")
        print(f"PASS kbd53 doctor read {layouts[0]} TIS layouts ({code})")

    conflict = PROFILE.replace('"DoubleShift"', '"F15"')
    malformed = PROFILE.replace('"Kbd53PrivateWord"', '"Kbd53PrivateWord')
    # A conflict preserves the readable Russian preference. With malformed
    # TOML the system language applies, even outside an English CI machine.
    for profile, reasons in [
        (conflict, ("Назначьте разные клавиши для general.hotkey и general.case_hotkey",)),
        (malformed, ("failed to parse config", "Не удалось разобрать файл настроек",
                     "Fehler beim Einlesen der Konfigurationsdatei")),
    ]:
        output, error = doctor(binary, home, profile)
        if output or not any(reason in error for reason in reasons):
            sys.exit("FAIL doctor did not reject invalid preferences before the desktop query")
    print("PASS kbd53 doctor protected private settings")
    try:
        ui = subprocess.run(
            [binary.with_name("kbd53-ui"), "--check-ui"],
            env=environment(home), cwd=home, capture_output=True, timeout=30
        )
    except subprocess.TimeoutExpired:
        sys.exit("FAIL kbd53-ui did not finish its native window check")
    if ui.returncode or b"PASS kbd53-ui rendered all settings pages" not in ui.stdout:
        sys.exit(f"FAIL native window check on macOS (exit {ui.returncode})")
    for code in cases:
        if f"PASS kbd53-ui rendered all settings pages ({code})".encode() not in ui.stdout.splitlines():
            sys.exit(f"FAIL settings were not checked ({code})")
        message = f"PASS AppKit menu refresh, pause and restart ({code})"
        if message.encode() not in ui.stdout.splitlines():
            sys.exit(f"FAIL native menu actions were not checked ({code})")
        print(message)
    print("PASS kbd53-ui rendered all settings pages on macOS")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        check(Path(sys.argv[1]).resolve(), Path(work).resolve())
