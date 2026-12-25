#!/usr/bin/env python3
"""Publish verified build artifacts once per stable workspace version."""

import hashlib
import json
import os
from pathlib import Path
import re
import sys
import tomllib
from urllib.request import Request, urlopen

REPO = "pkg-tool/kbsw"
MARKER = "<!-- kbsw automated release -->"
NOTES_DIR = Path(__file__).resolve().parents[1] / "releases"


def release_notes(version):
    try:
        highlights = (NOTES_DIR / f"{version}.md").read_text(encoding="utf-8").strip()
    except FileNotFoundError:
        highlights = ""

    repo = f"https://github.com/{REPO}"
    download = f"{repo}/releases/download/v{version}"
    archive = f"{download}/kbd53-{version}"
    downloads = f"""## Downloads

| Platform | Installer or disk image | Archive |
| --- | --- | --- |
| Ubuntu 24.04+ (x86-64) | [Debian package]({download}/kbd53_{version}_amd64.deb) | [Portable tar.gz]({archive}-linux-x86_64.tar.gz) |
| Mac with Apple Silicon (M series) | [Apple Silicon DMG]({archive}-macos-arm64.dmg) | [Apple Silicon ZIP]({archive}-macos-arm64.zip) |
| Mac with Intel or Apple Silicon | [Universal DMG]({archive}-macos-universal.dmg) | [Universal ZIP]({archive}-macos-universal.zip) |

[Installation guide]({repo}/blob/v{version}/README.md) · [Source archive]({archive}-source.tar.gz) · [SHA-256 checksums]({download}/SHA256SUMS)

**Ubuntu** — Install with `sudo apt install ./kbd53_{version}_amd64.deb`. For first-time setup, run `kbd53 configure` as your regular user to set up keyboard access and enable the extension on GNOME. Then open kbd53 from the application menu.

**macOS 12+ (experimental)** — Open the DMG and drag kbd53 to Applications. The app needs Input Monitoring and Accessibility permissions. It has an ad hoc signature and no Apple notarization. Gatekeeper may block it.

{MARKER}"""
    return f"{highlights}\n\n{downloads}" if highlights else downloads


def api(endpoint, method="GET", *, upload=None, **fields):
    host = "uploads.github.com" if upload else "api.github.com"
    payload = upload.read_bytes() if upload else json.dumps(fields).encode() if fields else None
    request = Request(f"https://{host}/repos/{REPO}/{endpoint}", data=payload, method=method, headers={
        "Authorization": "Bearer " + os.environ["GH_TOKEN"],
        "Accept": "application/vnd.github+json",
        "Content-Type": "application/octet-stream" if upload else "application/json",
    })
    with urlopen(request, timeout=90) as response:
        return None if response.status == 204 else json.load(response)


def packages(directory, version):
    prefix = f"kbd53-{version}"
    names = {
        f"kbd53_{version}_amd64.deb",
        f"{prefix}-linux-x86_64.tar.gz",
        f"{prefix}-source.tar.gz",
        *(f"{prefix}-macos-{arch}.{ext}" for arch in ("arm64", "universal") for ext in ("dmg", "zip")),
    }
    found = {path.name for path in directory.iterdir()}
    if found != names:
        raise ValueError(f"Missing files: {names - found}. Unexpected files: {found - names}.")

    digests = {}
    for name in sorted(names):
        path = directory / name
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Invalid release asset: {name}")
        digests[name] = hashlib.sha256(path.read_bytes()).hexdigest()
    checksums = "".join(f"{digest}  {name}\n" for name, digest in digests.items()).encode()
    (directory / "SHA256SUMS").write_bytes(checksums)
    digests["SHA256SUMS"] = hashlib.sha256(checksums).hexdigest()
    return digests


def existing_release(tag):
    page = 1
    while True:
        releases = api(f"releases?per_page=100&page={page}")
        for release in releases:
            if release["tag_name"] == tag:
                return release
        if len(releases) < 100:
            return None
        page += 1


def current(commit):
    if api("git/ref/heads/master")["object"]["sha"] == commit:
        return True
    print("A newer master push superseded this build. Skipping publication.")
    return False


def check_draft(release, tag):
    if (not release["draft"] or release["tag_name"] != tag
            or release["author"]["login"] != "github-actions[bot]" or MARKER not in (release["body"] or "")):
        raise ValueError(f"Refusing to edit a published release or unrelated draft for {tag}")


def upload_assets(release, directory, digests):
    # Address this exact draft, even if a human publishes another release
    # while the job runs. Reuse verified assets after an interrupted upload.
    endpoint = f"releases/{release['id']}"
    existing = {asset["name"]: asset for asset in release["assets"]}
    for name, digest in digests.items():
        asset = existing.get(name)
        if asset:
            if asset["state"] == "uploaded" and asset.get("digest") == f"sha256:{digest}":
                continue
            check_draft(api(endpoint), release["tag_name"])
            api(f"releases/assets/{asset['id']}", "DELETE")
        api(f"{endpoint}/assets?name={name}", "POST", upload=directory / name)
        print(f"Uploaded {name}")


def publish(directory, version, commit):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError(f"Expected a stable version, got {version!r}")
    tag = f"v{version}"
    release = existing_release(tag)
    if release and not release["draft"]:
        print(f"{tag} is already public. Keeping the original tag and downloads.")
        return
    if release:
        check_draft(release, tag)
    if not current(commit):
        return
    for ref in api(f"git/matching-refs/tags/{tag}"):
        if ref["ref"] == f"refs/tags/{tag}" and ref["object"]["sha"] != commit:
            raise ValueError(f"{tag} already points to a different commit")

    digests = packages(directory, version)
    notes = release_notes(version)
    fields = dict(tag_name=tag, target_commitish=commit, name=f"kbd53 {version}", body=notes)
    if release:
        if any(asset["name"] not in digests for asset in release["assets"]):
            raise ValueError("Unexpected files in the release draft")
        release = api(f"releases/{release['id']}", "PATCH", **fields)
    else:
        release = api("releases", "POST", draft=True, **fields)

    endpoint = f"releases/{release['id']}"
    check_draft(release, tag)
    if release["target_commitish"] != commit:
        raise ValueError("Expected a draft of the tested commit")
    upload_assets(release, directory, digests)
    draft = api(endpoint)
    check_draft(draft, tag)
    uploaded = {a["name"]: a.get("digest") for a in draft["assets"] if a["state"] == "uploaded"}
    if (draft["target_commitish"] != commit or draft["body"].splitlines() != notes.splitlines()
            or len(draft["assets"]) != len(digests)
            or uploaded != {name: f"sha256:{digest}" for name, digest in digests.items()}):
        raise ValueError("Release draft or GitHub asset checksums do not match the tested build")
    if not current(commit):
        return
    result = api(endpoint, "PATCH", draft=False)
    print(result["html_url"])


if __name__ == "__main__":
    if (os.getenv("GITHUB_REPOSITORY") != REPO or os.getenv("GITHUB_EVENT_NAME") != "push"
            or os.getenv("GITHUB_REF") != "refs/heads/master"):
        sys.exit("Publishing requires a push to pkg-tool/kbsw master")
    with open("Cargo.toml", "rb") as manifest:
        version = tomllib.load(manifest)["workspace"]["package"]["version"]
    publish(Path("dist"), version, os.environ["GITHUB_SHA"])
