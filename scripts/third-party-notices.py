#!/usr/bin/env python3
"""Write a release's Rust dependency notices to stdout, offline."""

import argparse
import json
import re
import subprocess
import sys
from itertools import chain
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
LINUX = "x86_64-unknown-linux-gnu"
TARGETS = (LINUX, "aarch64-apple-darwin", "x86_64-apple-darwin")
NOTICES = ROOT / "scripts" / "notices"

# Upstream workspace licenses omitted from the published crates. Originals:
# https://github.com/emilk/egui/blob/1669e52a7ccfc3489c1b0999b9ed48894a0b3887/LICENSE-MIT
# https://github.com/madsmtm/objc2/blob/4fc083f1c6d6784577e38b0ee8dbd344481e2fd2/LICENSE.txt
# https://github.com/rust-windowing/gl-rs/blob/ea503e8d5fb6d73c6030e6191ce738cd3bf3433e/LICENSE
# dispatch 0.2.0 declares MIT and the same author as the original objc2 license.
# profiling, zune and newer generated objc2 bindings also offer Apache-2.0.
# AccessKit and atspi-proxies omit workspace license files from their crates.
APACHE_FALLBACK = {
    "gl_generator", "khronos_api", "profiling", "zune-core", "zune-jpeg",
    "accesskit", "accesskit_atspi_common", "accesskit_consumer", "accesskit_macos",
    "accesskit_unix", "accesskit_winit", "atspi-proxies",
}
OBJC2_REPO = "https://github.com/madsmtm/objc2"

# The standalone OFL and Ubuntu license texts omit the copyright lines.
# Preserve name ID 0 from those two bundled TTFs in epaint_default_fonts 0.31.1.
FONTS = {
    "Hack-Regular.ttf": ("Hack-Regular.txt", "BITSTREAM VERA LICENSE", ""),
    "emoji-icon-font.ttf": ("emoji-icon-font-mit-license.txt", "Copyright (c) 2014 John Slegers", ""),
    "NotoEmoji-Regular.ttf": (
        "OFL.txt", "SIL OPEN FONT LICENSE Version 1.1",
        "Copyright 2013 Google Inc. All Rights Reserved.",
    ),
    "Ubuntu-Light.ttf": (
        "UFL.txt", "UBUNTU FONT LICENCE Version 1.0",
        "Copyright 2011 Canonical Ltd.  Licensed under the Ubuntu Font Licence 1.0",
    ),
}

# Additional notices supplied by these crates, including embedded components.
EXTRA = {
    "cgl": ["COPYING"],
    "crossbeam-channel": ["LICENSE-THIRD-PARTY"],
    "linux-raw-sys": ["COPYRIGHT"],
    "regex-syntax": ["src/unicode_tables/LICENSE-UNICODE"],
    "rustix": ["COPYRIGHT"],
    "tracing-core": ["src/spin/LICENSE"],
    "wayland-protocols": ["protocols/COPYING"],
    "wayland-protocols-plasma": [
        "plasma-wayland-protocols/LICENSES/BSD-3-Clause.txt",
        "plasma-wayland-protocols/LICENSES/LGPL-2.1-or-later.txt",
        "plasma-wayland-protocols/LICENSES/MIT-CMU.txt",
        "plasma-wayland-protocols/LICENSES/MIT.txt",
    ],
}
MARKERS = {
    "MPL-2.0": "Mozilla Public License Version 2.0",
    "MIT": "Permission is hereby granted",
    "Apache-2.0": "END OF TERMS AND CONDITIONS",
    "BSD-2-Clause": "Redistribution and use",
    "BSD-3-Clause": "Redistribution and use",
    "ISC": "Permission to use, copy, modify",
    "Unicode-3.0": "UNICODE LICENSE V3",
    "Zlib": "This notice may not be removed or altered from any source distribution.",
}


def cargo(command, *args):
    return subprocess.check_output(
        ["cargo", command, "--frozen", "--color", "never", *args], cwd=ROOT, encoding="utf-8"
    )


def dependencies(target):
    # Metadata also lists optional crates. Use the actual target tree to select
    # packages, then ask Cargo where it unpacked each version.
    packages = ["-p", "kbd53", "-p", "kbd53-ui"]
    if target == LINUX:
        packages.extend(["-p", "kbd53d"])
    tree = cargo(
        "tree", "--target", target, "--edges", "normal,build", "--prefix", "none", *packages
    )
    specs = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    meta = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", target))
    matched = set()
    for package in meta["packages"]:
        spec = (package["name"], "v" + package["version"])
        if spec not in specs:
            continue
        if spec in matched:
            raise ValueError(f"ambiguous dependency: {spec}")
        matched.add(spec)
        if package["id"] in meta["workspace_members"]:
            continue
        if package["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            raise ValueError(f"{package['name']}: review non-crates.io source")
        yield package
    if specs != matched:
        raise ValueError(f"unmatched release packages: {sorted(specs - matched)}")


def license_files(package, root):
    name = package["name"]
    expression = package["license"]
    repo = package["repository"] or ""
    if expression == "(MIT OR Apache-2.0) AND Unicode-3.0":
        return {"LICENSE-MIT": "MIT", "LICENSE-UNICODE": "Unicode-3.0"}
    if name == "dpi" and expression == "Apache-2.0 AND MIT":
        return {"LICENSE": "Apache-2.0", "LICENSE-LIBM-MIT": "MIT"}
    if name == "epaint_default_fonts":
        if expression != "(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0":
            raise ValueError(f"{name}: review font license {expression!r}")
        expression = "MIT OR Apache-2.0"  # Font terms are handled separately below.
    # Older Cargo manifests used "/" to spell "OR".
    choices = re.split(r"\s*(?:/|\bOR\b)\s*", expression or "")
    if "Apache-2.0" in choices and (name in APACHE_FALLBACK or repo == OBJC2_REPO):
        return {NOTICES / "Apache-2.0.txt": "Apache-2.0"}
    if name == "foldhash" and expression == "Zlib":
        return {"LICENSE": expression}
    if name == "spellbook" and expression == "MPL-2.0":
        return {"LICENSE": expression}
    if expression in ("ISC", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "Unicode-3.0"):
        return {"LICENSE": expression}
    if expression == "BSD-3-Clause OR Apache-2.0":
        return {"LICENSE.md": "BSD-3-Clause"}
    if "MIT" in choices:
        for stem in ("LICENSE-MIT", "LICENSE"):
            for suffix in ("", ".txt", ".md"):
                filename = stem + suffix
                if (root / filename).is_file():
                    return {filename: "MIT"}
        if (repo.partition("/tree/")[0] == "https://github.com/emilk/egui"
                and package["version"] == "0.31.1"):
            return {NOTICES / "egui-MIT.txt": "MIT"}
        # zbus_xml 4.0.0 omits its MIT license. Its sibling zbus_names 3.0.0
        # publishes the text from the same zbus workspace revision,
        # 25876f399b068749c337374505c35e92dc9e5872.
        if (name == "zbus_xml" and package["version"] == "4.0.0"
                and repo == "https://github.com/dbus2/zbus/"):
            return {NOTICES / "zbus-MIT.txt": "MIT"}
        if repo == OBJC2_REPO or (
            name == "dispatch" and package["version"] == "0.2.0"
            and repo == "http://github.com/SSheldon/rust-dispatch"
            and package["authors"] == ["Steven Sheldon"]
        ):
            return {NOTICES / "objc2-MIT.txt": "MIT"}
    raise ValueError(f"{name}: review license {expression!r}")


def font_notices(root):
    fonts = root / "fonts"
    if {f.name for f in fonts.glob("*.ttf")} != set(FONTS):
        raise ValueError("epaint_default_fonts: review bundled fonts")
    for font, (filename, marker, copyright_line) in FONTS.items():
        text = (fonts / filename).read_text(encoding="utf-8").rstrip()
        if marker not in text or "AS IS" not in text:
            raise ValueError(f"{font}: incomplete {filename}")
        if copyright_line and copyright_line.encode("utf-16-be") not in (fonts / font).read_bytes():
            raise ValueError(f"{font}: review embedded copyright")
        heading = f"fonts/{filename} ({font})"
        if copyright_line:
            heading += "\n" + copyright_line
        yield f"{heading}\n\n{text}"


def cantarell_notice(root):
    # winit's wayland-csd-adwaita enables the ab_glyph title renderer. Its
    # fallback font carries these lines in name ID 0, without the full OFL.
    font = "src/title/Cantarell-Regular.ttf"
    data = (root / font).read_bytes()
    lines = (
        "Copyright (c) 2009-2011, Understanding Limited (dave@understandinglimited.com),",
        "Copyright (c) 2010-2011, Jakub Steiner (jimmac@gmail.com).",
        "This Font Software is licensed under the SIL Open Font License, Version 1.1.",
    )
    if any(line.encode("utf-16-be") not in data for line in lines):
        raise ValueError(f"{font}: review embedded font license")
    return "\n".join((font, *lines, "Full license: see fonts/OFL.txt under epaint_default_fonts."))


def source_notices(root):
    # Some copyright notices are embedded in Rust comments. Preserve the
    # entire block, notably the musl notice in tracing-subscriber's datetime.
    blocks = set()
    # gl_generator and document-features keep lib.rs at the crate root.
    sources = root.rglob("*.rs") if (root / "lib.rs").is_file() else chain(
        root.glob("*.rs"), (root / "src").rglob("*.rs")
    )
    for source in sources:
        text = source.read_text(encoding="utf-8")
        if "copyright " not in text.lower():
            continue
        for block in re.findall(r"(?m)^(?://(?:[ \t][^\n]*)?\n)+|(?ms:^/\*.*?\*/)", text):
            if "copyright " in block.lower():
                blocks.add(re.sub(r"(?m)^// ?", "", block).rstrip())
    return sorted(blocks)


def protocol_notices(root):
    # Wayland and OpenGL build scripts generate bindings from XML specifications.
    for source in sorted(root.rglob("*.xml")):
        text = source.read_text(encoding="utf-8")
        for match in re.finditer(r"<(copyright|comment)>(.*?)</\1>|<!--(.*?)-->", text, re.DOTALL):
            body = (match[2] if match[1] else match[3]).strip()
            if "copyright" in body.lower():
                if body.startswith("<![CDATA[") and body.endswith("]]>"):
                    body = body[9:-3].strip()
                yield f"Protocol specification: {source.relative_to(root)}\n\n{body}"


def notices(package):
    name = package["name"]
    version = package["version"]
    root = Path(package["manifest_path"]).parent
    files = license_files(package, root)
    chosen = " AND ".join(files.values())
    if name == "epaint_default_fonts":
        chosen += " AND OFL-1.1 AND Ubuntu-font-1.0"
    if name == "sctk-adwaita":
        chosen += " AND OFL-1.1"
    extra = set(EXTRA.get(name, []))
    extra.update(
        f.name for f in root.iterdir()
        if f.name.upper().startswith(("NOTICE", "COPYRIGHT", "LICENSE-THIRD-PARTY"))
    )
    parts = [f"{name} {version}  |  {chosen}\nhttps://crates.io/crates/{name}/{version}"]
    if name == "spellbook":
        parts.append(f"Unmodified source under MPL-2.0 is available at https://crates.io/api/v1/crates/spellbook/{version}/download")
    if any(Path(f).is_absolute() for f in files) and package["authors"]:
        parts.append("Authors: " + ", ".join(package["authors"]))
    for filename in [*files, *sorted(extra)]:
        path = root / filename
        if not path.is_file():
            raise ValueError(f"{name}: missing {filename}")
        text = path.read_text(encoding="utf-8").rstrip()
        disclaimer = "AS-IS" if files.get(filename) == "Zlib" else "AS IS"
        if not text or (filename in files and
                        (MARKERS[files[filename]] not in text or disclaimer not in text.upper())):
            raise ValueError(f"{name}: incomplete {filename}")
        label = path.name if path.parent == NOTICES else filename
        parts.append(f"{label}\n\n{text}")
    if name == "epaint_default_fonts":
        parts.extend(font_notices(root))
    if name == "sctk-adwaita":
        parts.append(cantarell_notice(root))
    if name.startswith("wayland-protocols") or name in ("wayland-client", "khronos_api"):
        parts.extend(protocol_notices(root))
    blocks = source_notices(root)
    if name in ("gethostname", "tracing-subscriber") and not blocks:
        raise ValueError(f"{name}: missing embedded copyright notice")
    parts.extend(blocks)
    return "\n\n".join(parts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--target", choices=TARGETS, default=LINUX, help="release target (default: %(default)s)"
    )
    target = parser.parse_args().target
    packages = sorted(dependencies(target), key=lambda p: (p["name"], p["version"]))
    if not packages:
        raise ValueError("empty release dependency tree")
    names = {p["name"] for p in packages}
    if "sctk-adwaita" in names and "epaint_default_fonts" not in names:
        raise ValueError("sctk-adwaita: missing shared SIL Open Font License text")
    platform = "Linux x86_64" if target == LINUX else "macOS"
    sections = [f"kbd53 third-party notices\nRust dependencies for {platform}, including build tools"]
    inter = ROOT / "bin/kbd53-ui/assets/inter"
    license_text = (inter / "LICENSE.txt").read_text(encoding="utf-8")
    if "The Inter Project Authors" not in license_text or "SIL Open Font License" not in license_text:
        raise ValueError("missing Inter copyright or license")
    sections.append("Inter 4.1 (Regular and SemiBold)\nhttps://github.com/rsms/inter/releases/tag/v4.1\n\n"
                    + license_text.strip())
    sections.extend(notices(p) for p in packages)
    output = ("\n\n" + "=" * 72 + "\n\n").join(sections) + "\n"
    if any(str(path) + "/" in output for path in (ROOT, Path.home()) if path.parent != path):
        raise ValueError("local build path in notices")
    sys.stdout.buffer.write(output.encode("utf-8"))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"third-party-notices: {error}")
