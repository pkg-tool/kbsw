#!/usr/bin/env python3
"""Read the workspace version for packaging, tests and publication."""

from pathlib import Path
import tomllib

MANIFEST = Path(__file__).resolve().parents[1] / "Cargo.toml"


def workspace_version(manifest=MANIFEST):
    with manifest.open("rb") as source:
        return tomllib.load(source)["workspace"]["package"]["version"]


if __name__ == "__main__":
    print(workspace_version())
