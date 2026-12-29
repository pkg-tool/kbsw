#!/usr/bin/env python3
"""Bundle the macOS GUI and CLI with their local resources and an ad hoc signature."""

import argparse
import datetime
import hashlib
import os
from pathlib import Path
import platform
import plistlib
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import zipfile

from workspace_version import MANIFEST, workspace_version

ROOT = MANIFEST.parent
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
ARCHES = {"arm64": "aarch64-apple-darwin", "x86_64": "x86_64-apple-darwin"}
NATIVE = platform.system() == "Darwin"


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def tool(name):
    if NATIVE:
        return subprocess.check_output(["xcrun", "--find", name], text=True).strip()
    if name == "lipo":
        path = Path(os.environ.get("LLVM_BIN", "/usr/bin")) / "llvm-lipo"
    else:
        path = Path(os.environ.get("RCODESIGN") or shutil.which("rcodesign") or
                    ROOT / "target/tools/bin/rcodesign")
    if not os.access(path, os.X_OK):
        sys.exit(f"Missing {path}. Install LLVM and run make install-rcodesign.")
    return path


def sign(app, epoch):
    binary = app / "Contents/MacOS"
    if NATIVE:
        for path in (binary / "kbd53", app):
            run("codesign", "--force", "--sign", "-", "--timestamp=none", path)
        run("codesign", "--verify", "--deep", "--strict", app)
    else:
        # Never read the developer's signing profile or contact a timestamp server.
        signer = tool("rcodesign")
        run(signer, "sign", "--config-file", "/dev/null", "--timestamp-url", "none",
            "--signing-time", epoch.isoformat(), app)
        # rcodesign 0.29 verify expects CMS even for ad hoc signatures.
        # test-macos.py checks CodeDirectory pages without requiring a certificate.


def app_info(version):
    return {
        "CFBundleName": "kbd53",
        "CFBundleDisplayName": "kbd53",
        "CFBundleIdentifier": "io.github.kbd53.ui",
        "CFBundleExecutable": "kbd53-ui",
        "CFBundleIconFile": "kbd53.icns",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "CFBundleDevelopmentRegion": "en",
        # Interface catalogs are compiled into Rust, independently of the
        # correction dictionaries installed under Contents/Resources.
        "CFBundleLocalizations": sorted(
            p.stem for p in (ROOT / "crates/kbd53-i18n/locales").glob("*.toml")
        ),
        "LSMinimumSystemVersion": "12.0",
        "LSUIElement": True,
        "NSHighResolutionCapable": True,
        "NSHumanReadableCopyright": "Copyright (c) 2026 pkg",
    }


def make_app(stage, version, triples, args):
    app = stage / "kbd53.app"
    contents = app / "Contents"
    resources = contents / "Resources"
    binaries = contents / "MacOS"
    resources.mkdir(parents=True)
    binaries.mkdir()
    (contents / "Info.plist").write_bytes(plistlib.dumps(app_info(version)))
    for name in ("kbd53", "kbd53-ui"):
        paths = [TARGET / triple / "release" / name for triple in triples]
        out = binaries / name
        if len(paths) == 1:
            shutil.copyfile(paths[0], out)
        else:
            run(tool("lipo"), "-create", *paths, "-output", out)
        out.chmod(0o755)
    png = (ROOT / "packaging/kbd53.png").read_bytes()
    if struct.unpack_from(">II", png, 16) != (512, 512):
        sys.exit("Expected a 512 × 512 application icon")
    icon = b"ic09" + struct.pack(">I", len(png) + 8) + png
    (resources / "kbd53.icns").write_bytes(b"icns" + struct.pack(">I", len(icon) + 8) + icon)
    shutil.copyfile(ROOT / "LICENSE", resources / "LICENSE")
    notices = {
        subprocess.check_output([sys.executable, ROOT / "scripts/third-party-notices.py", "--target", t])
        for t in triples
    }
    if len(notices) != 1:
        sys.exit("Review different Rust dependency notices for the two architectures")
    (resources / "THIRD-PARTY-NOTICES").write_bytes(notices.pop())
    dictionaries = stage / "dictionaries"
    cache = args.cache or TARGET / "dict-cache"
    option = "--cache" if args.offline or args.cache else "--download-cache"
    run(ROOT / "scripts/fetch-dicts.sh", "--dest", dictionaries, option, cache, "en", "ru")
    for language in ("en", "ru"):
        # Resolve the version symlinks before sealing bundle resources.
        shutil.copytree(dictionaries / language, resources / "dicts" / language)
    return app


def archive(app, path, epoch):
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as output:
        for source in sorted(app.rglob("*")):
            if source.is_symlink():
                sys.exit(f"Unexpected symlink in bundle: {source}")
            if source.is_dir():
                continue
            info = zipfile.ZipInfo(source.relative_to(app.parent).as_posix(), epoch.timetuple()[:6])
            info.create_system = 3
            mode = 0o755 if source.parent.name == "MacOS" else 0o644
            info.external_attr = (stat.S_IFREG | mode) << 16
            output.writestr(info, source.read_bytes(), compress_type=zipfile.ZIP_DEFLATED)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=(*ARCHES, "universal"),
                        default=os.environ.get("MACOS_ARCH", "universal"))
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--cache", type=Path)
    parser.add_argument("--output", type=Path, default=ROOT / "dist")
    parser.add_argument("--with-linux", action="store_true",
                        help="include the preceding Linux package checksums")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    version = workspace_version()
    epoch = int(os.environ.get("SOURCE_DATE_EPOCH", MANIFEST.stat().st_mtime))
    timestamp = datetime.datetime.fromtimestamp(max(epoch, 315532800), datetime.timezone.utc)
    triples = list(ARCHES.values()) if args.arch == "universal" else [ARCHES[args.arch]]
    name = f"kbd53-{version}-macos-{args.arch}.zip"
    with tempfile.TemporaryDirectory(dir=args.output, prefix=".kbd53-") as work:
        stage = Path(work)
        app = make_app(stage, version, triples, args)
        sign(app, timestamp)
        package = stage / name
        archive(app, package, timestamp)
        run(sys.executable, ROOT / "scripts/test-macos.py", package)
        checksums = args.output / "SHA256SUMS"
        old = checksums.read_text() if args.with_linux else ""
        digest = hashlib.sha256(package.read_bytes()).hexdigest()
        index = stage / checksums.name
        index.write_text(f"{old}{digest}  {name}\n")
        package.replace(args.output / name)
        index.replace(checksums)
        print(args.output / name)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"package-macos: {error}")
