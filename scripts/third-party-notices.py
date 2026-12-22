#!/usr/bin/env python3
"""Write the Linux release's Rust dependency notices to stdout, offline."""

import json
import re
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-unknown-linux-gnu"

# Additional notices supplied by these crates, including embedded components.
EXTRA = {
    "crossbeam-channel": ["LICENSE-THIRD-PARTY"],
    "linux-raw-sys": ["COPYRIGHT"],
    "regex-syntax": ["src/unicode_tables/LICENSE-UNICODE"],
    "rustix": ["COPYRIGHT"],
    "tracing-core": ["src/spin/LICENSE"],
}
MARKERS = {
    "MIT": "Permission is hereby granted",
    "Apache-2.0": "END OF TERMS AND CONDITIONS",
    "ISC": "Permission to use, copy, modify",
    "Unicode-3.0": "UNICODE LICENSE V3",
}


def cargo(command, *args):
    return subprocess.check_output(
        ["cargo", command, "--frozen", "--color", "never", *args], cwd=ROOT, encoding="utf-8"
    )


def dependencies():
    # Metadata also lists optional crates. Use the actual target tree to select
    # packages, then ask Cargo where it unpacked each version.
    tree = cargo(
        "tree", "--target", TARGET, "--edges", "normal,build", "--prefix", "none",
        "-p", "kbd53", "-p", "kbd53d",
    )
    specs = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    meta = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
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
    expression = package["license"]
    if expression == "(MIT OR Apache-2.0) AND Unicode-3.0":
        return {"LICENSE-MIT": "MIT", "LICENSE-UNICODE": "Unicode-3.0"}
    if expression in ("ISC", "Apache-2.0"):
        return {"LICENSE": expression}
    # Older Cargo manifests used "/" to spell "OR".
    if expression and "MIT" in expression.replace("/", " OR ").split(" OR "):
        if expression == "MIT" and not (root / "LICENSE-MIT").is_file():
            return {"LICENSE": "MIT"}
        return {"LICENSE-MIT": "MIT"}
    raise ValueError(f"{package['name']}: review license {expression!r}")


def source_notices(root):
    # Some copyright notices are embedded in Rust comments. Preserve the
    # entire block, notably the musl notice in tracing-subscriber's datetime.
    blocks = set()
    for source in (root / "src").rglob("*.rs"):
        text = source.read_text(encoding="utf-8")
        if "copyright " not in text.lower():
            continue
        for block in re.findall(r"(?m)^(?://(?:[ \t][^\n]*)?\n)+", text):
            if "copyright " in block.lower():
                blocks.add(re.sub(r"(?m)^// ?", "", block).rstrip())
    return sorted(blocks)


def notices(package):
    name = package["name"]
    version = package["version"]
    root = Path(package["manifest_path"]).parent
    files = license_files(package, root)
    chosen = " AND ".join(files.values())
    extra = set(EXTRA.get(name, []))
    extra.update(
        f.name for f in root.iterdir()
        if f.name.upper().startswith(("NOTICE", "COPYRIGHT", "LICENSE-THIRD-PARTY"))
    )
    parts = [f"{name} {version}  |  {chosen}\nhttps://crates.io/crates/{name}/{version}"]
    for filename in [*files, *sorted(extra)]:
        path = root / filename
        if not path.is_file():
            raise ValueError(f"{name}: missing {filename}")
        text = path.read_text(encoding="utf-8").rstrip()
        if not text or (filename in files and
                        (MARKERS[files[filename]] not in text or "AS IS" not in text)):
            raise ValueError(f"{name}: incomplete {filename}")
        parts.append(f"{filename}\n\n{text}")
    blocks = source_notices(root)
    if name in ("gethostname", "tracing-subscriber") and not blocks:
        raise ValueError(f"{name}: missing embedded copyright notice")
    parts.extend(blocks)
    return "\n\n".join(parts)


def main():
    packages = sorted(dependencies(), key=lambda p: (p["name"], p["version"]))
    if not packages:
        raise ValueError("empty release dependency tree")
    sections = ["kbd53 third-party notices\nRust dependencies for Linux x86_64, including build tools"]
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
