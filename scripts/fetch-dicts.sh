#!/usr/bin/env bash
# Install upstream Hunspell data and licenses. Never replace user word lists.
set -euo pipefail

exec python3 - "$@" <<'PY'
import argparse
import hashlib
import io
import os
from pathlib import Path
import tarfile
import tempfile
from urllib.request import urlopen

# wooorm/dictionaries npm archives. No package code is extracted or run.
packages = {
    "en": ("4.0.0", "160cba5e6c0230d43d70b0c929e498566ff2c3c4bcf840318d98ce28e31ee756"),
    "ru": ("3.0.0", "53fe1b0ff870c35b61dbc957116a15590458d145dbf89126ebf85a13adce0416"),
    "de": ("3.0.0", "50b5640b33c276a49cc15f426f2d31ee5faf397f4a27e92b1678e77f43f8d14a"),
}
data_home = Path(os.environ.get("XDG_DATA_HOME", ""))
if not data_home.is_absolute():
    data_home = Path.home() / ".local/share"

parser = argparse.ArgumentParser(
    prog="fetch-dicts.sh",
    description="Install pinned Hunspell dictionaries, with their original licenses. "
                "Existing plain-text word lists are left intact.",
)
parser.add_argument("--dest", type=Path, default=data_home / "kbd53/dicts",
                    help="dictionary directory (default: %(default)s)")
cache = parser.add_mutually_exclusive_group()
cache.add_argument("--cache", type=Path,
                   help="read dictionary-<lang>-<version>.tgz here without using the network")
cache.add_argument("--download-cache", type=Path,
                   help="cache verified downloads here and reuse them on the next build")
parser.add_argument("languages", nargs="*", metavar="LANG", help="en, ru, de (default: all)")
args = parser.parse_args()
languages = list(dict.fromkeys(args.languages or packages))
for lang in languages:
    if lang not in packages:
        parser.error(f"unsupported dictionary {lang!r}: choose en, ru, or de")


def unpack(lang, stage):
    version, expected = packages[lang]
    name = f"dictionary-{lang}-{version}"
    filename = name + ".tgz"
    directory = args.cache or args.download_cache
    cached = directory / filename if directory else None
    downloaded = not args.cache and (not cached or not cached.is_file())
    if downloaded:
        url = f"https://registry.npmjs.org/dictionary-{lang}/-/{filename}"
        with urlopen(url, timeout=60) as response:
            data = response.read(8 * 1024 * 1024)
    else:
        data = cached.read_bytes()
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"{filename}: SHA-256 mismatch, check the archive in {directory or 'npm'}")
    if downloaded and cached:
        directory.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=directory) as tmp:
            archive = Path(tmp) / filename
            archive.write_bytes(data)
            archive.replace(cached)

    current = args.dest / lang
    final = args.dest / name
    if current.is_symlink():
        previous = os.readlink(current)
        if "/" in previous or not previous.startswith(f"dictionary-{lang}-"):
            raise ValueError(f"refusing to overwrite unrelated symlink {current}")
    elif current.exists():
        raise ValueError(f"refusing to overwrite {current}")

    incoming = stage / name
    incoming.mkdir()
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for part in ["index.aff", "index.dic", "license"]:
            with archive.extractfile("package/" + part) as file:
                payload = file.read()
            if final.exists() and (final / part).read_bytes() != payload:
                raise ValueError(f"existing file differs: {final / part}")
            (incoming / part).write_bytes(payload)
    (stage / lang).symlink_to(name, target_is_directory=True)
    return name


try:
    args.dest.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".kbd53-", dir=args.dest) as temp:
        stage = Path(temp)
        # Verify the whole request before changing any active dictionary.
        ready = {lang: unpack(lang, stage) for lang in languages}
        for lang, name in ready.items():
            final = args.dest / name
            if not final.exists():
                (stage / name).rename(final)
            # A single rename publishes the matched .dic and .aff together.
            (stage / lang).replace(args.dest / lang)
            print(f"{lang}: {final}")
except (OSError, ValueError, tarfile.TarError, KeyError) as error:
    raise SystemExit(f"fetch-dicts.sh: {error}") from None
PY
