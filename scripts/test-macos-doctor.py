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
    # With no listener, doctor returns failure even after a successful TIS query.
    output, _ = doctor(binary, home, PROFILE)
    if "Служба не отвечает (private.sock)" not in output or "Автоисправление (пары)" not in output:
        sys.exit("FAIL doctor did not report the configured pairs and private socket")
    order = re.search(r"^Порядок \(([1-9][0-9]*)\): .+\.$", output, re.MULTILINE)
    if not order:
        sys.exit("FAIL doctor did not enumerate any usable TIS keyboard layouts")
    count = int(order.group(1))
    if count == 1 and "Добавьте хотя бы две раскладки" not in output:
        sys.exit("FAIL doctor did not explain how to enable a second input source")
    english, _ = doctor(binary, home, PROFILE.replace('language = "ru"', 'language = "en"'))
    if ("Service unavailable (private.sock)" not in english or "Auto-correction pairs" not in english
            or f"Layout order ({count}):" not in english or "Служба" in english):
        sys.exit("FAIL English diagnostics did not match the same TIS layouts and service")
    if count == 1 and "Add at least two input sources" not in english:
        sys.exit("FAIL English setup instructions for a single input source are missing")

    conflict = PROFILE.replace('"DoubleShift"', '"F15"')
    malformed = PROFILE.replace('"Kbd53PrivateWord"', '"Kbd53PrivateWord')
    for profile, reason in [
        (conflict, "general.hotkey and general.case_hotkey"),
        (malformed, "failed to parse config"),
    ]:
        output, error = doctor(binary, home, profile)
        if output or reason not in error:
            sys.exit("FAIL doctor did not reject invalid preferences before the desktop query")
    print(f"PASS kbd53 doctor read {count} TIS layouts in English and Russian and protected private settings")
    try:
        ui = subprocess.run(
            [binary.with_name("kbd53-ui"), "--check-ui"],
            env=environment(home), cwd=home, capture_output=True, timeout=30
        )
    except subprocess.TimeoutExpired:
        sys.exit("FAIL kbd53-ui did not finish its native window check")
    if ui.returncode or b"PASS kbd53-ui rendered all settings pages" not in ui.stdout:
        sys.exit(f"FAIL native window check on macOS (exit {ui.returncode})")
    if b"PASS AppKit menu refresh, pause and restart" not in ui.stdout:
        sys.exit("FAIL native menu actions were not checked")
    print("PASS AppKit menu refresh, pause and restart in Russian and English")
    print("PASS kbd53-ui rendered all settings pages on macOS")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        check(Path(sys.argv[1]).resolve(), Path(work).resolve())
