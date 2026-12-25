#!/usr/bin/env bash
# Check locally produced Linux artifacts. Never install to the host.
set -euo pipefail
export LC_ALL=C
repo=$(cd -- "$(dirname -- "$0")/.." && pwd)
dist=$(realpath -- "${1:-$repo/dist}")
cd "$repo"
(cd "$dist" && sha256sum --strict -c SHA256SUMS)
version=$(awk -F '"' '/^version *=/ {print $2; exit}' Cargo.toml)
deb="$dist/kbd53_${version}_amd64.deb"
archive="kbd53-$version-linux-x86_64"
source="kbd53-$version-source.tar.gz"
for artifact in "${deb##*/}" "$archive.tar.gz" "$source"; do
    grep -Fxq -- "$(cd "$dist" && sha256sum "$artifact")" "$dist/SHA256SUMS"
done
test "$(dpkg-deb -f "$deb" Package)" = kbd53
test "$(dpkg-deb -f "$deb" Version)" = "$version"
test "$(dpkg-deb -f "$deb" Architecture)" = amd64
test "$(dpkg-deb -f "$deb" Maintainer)" = "${DEB_MAINTAINER:-pkg <pkg@example.com>}"
test "$(dpkg-deb -f "$deb" Homepage)" = https://github.com/pkg-tool/kbsw

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
tar --no-same-owner -xzf "$dist/$source" -C "$work"
tar --no-same-owner -xzf "$dist/$archive.tar.gz" -C "$work"
src="$work/kbd53-$version"
portable="$work/$archive"
dpkg-deb -x "$deb" "$work/deb"
prefix="$work/deb/usr"
uuid=kbd53@kbd53.local
mkdir "$portable/share/gnome-shell"
mv "$portable/share/kbd53/gnome" "$portable/share/gnome-shell/extensions"
diff -qr --no-dereference "$prefix" "$portable"
for program in kbd53 kbd53d kbd53-ui; do
    test "$("$prefix/bin/$program" --version)" = "$program $version"
    if grep -aFq -- "$HOME/" "$prefix/bin/$program"; then
        echo "Found personal build path in $program" >&2
        exit 1
    fi
done
desktop-file-validate "$prefix/share/applications/kbd53.desktop"
cmp packaging/kbd53.png "$prefix/share/icons/hicolor/512x512/apps/kbd53.png"
cmp bin/kbd53-ui/src/menu.m "$src/bin/kbd53-ui/src/menu.m"
cmp crates/kbd53-macos/src/desktop.m "$src/crates/kbd53-macos/src/desktop.m"
cmp "$src/Cargo.lock" Cargo.lock
cmp "$src/.github/workflows/release.yml" .github/workflows/release.yml
if [[ -f releases/$version.md ]]; then
    cmp "$src/releases/$version.md" "releases/$version.md"
fi
for path in .git .claude .codex .agents .aws .ssh .env .omx KBDSwitcher.c target dist; do
    test ! -e "$src/$path"
done
for file in "$src"/scripts/* "$prefix/bin"/kbd53*; do
    test -x "$file"
done
doc="$prefix/share/doc/kbd53"
cmp LICENSE "$src/LICENSE"
cmp LICENSE "$doc/LICENSE"
cmp -n "$(stat -c %s LICENSE)" LICENSE "$doc/copyright"
grep -Fxq 'SPDX-License-Identifier: LicenseRef-MITNC-1.0' LICENSE
grep -Fxq 'Copyright (c) 2026 pkg <pkg@example.com>' LICENSE
python3 - "$src" <<'PY'
import json
import subprocess
import sys
from pathlib import Path

root = Path(sys.argv[1])
metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--frozen", "--no-deps", "--format-version", "1"], cwd=root
))
for package in metadata["packages"]:
    manifest = Path(package["manifest_path"])
    license_path = manifest.parent / (package["license_file"] or "")
    if package["license"] or license_path.resolve() != (root / "LICENSE").resolve():
        sys.exit(f"{manifest}: expected the project's LICENSE file")
    if package["authors"] != ["pkg <pkg@example.com>"]:
        sys.exit(f"{manifest}: unexpected package author")
PY
echo "PASS project author and MITNC-1.0 in Cargo metadata, source archive and both packages"
notices="$doc/THIRD-PARTY-NOTICES"
python3 "$src/scripts/third-party-notices.py" | cmp - "$notices"
for name in x11rb libloading gethostname spellbook epaint_default_fonts egui eframe; do grep -q "^$name " "$notices"; done
for lang in en ru; do
    for file in index.dic index.aff license; do
        test -s "$prefix/share/kbd53/dicts/$lang/$file"
    done
done
echo "PASS $version package contents, sources, licenses and desktop entry"

# Use a private dpkg database populated only with the installed dependencies.
# fakeroot emulates ownership. No host configuration or maintainer scripts run.
root="$work/root"
db="$root/var/lib/dpkg"
mkdir -p "$db"/{info,updates,triggers} "$root/var/log" "$root/tmp"
mapfile -t deps < <(
    for package in "$deb" ${KBD_TEST_PREVIOUS_DEB:+"$KBD_TEST_PREVIOUS_DEB"}; do
        dpkg-deb -f "$package" Depends
    done | tr , '\n' | awk 'NF {print $1}' | sort -u
)
dpkg-query -s "${deps[@]}" > "$db/status"
for dep in "${deps[@]}"; do
    for list in /var/lib/dpkg/info/"$dep"{,:amd64}.list; do
        if [[ -f "$list" ]]; then cp "$list" "$db/info/"; fi
    done
done
private_dpkg() {
    fakeroot dpkg --root="$root" --no-triggers --log="$root/var/log/dpkg.log" "$@"
}
if [[ -n ${KBD_TEST_PREVIOUS_DEB:-} ]]; then
    test "$(dpkg-deb -f "$KBD_TEST_PREVIOUS_DEB" Package)" = kbd53
    private_dpkg --install "$KBD_TEST_PREVIOUS_DEB"
fi
private_dpkg --install "$deb"
diff -qr --no-dereference "$root/usr" "$prefix"
private_dpkg --purge kbd53
test ! -e "$root/usr/bin/kbd53d"
test ! -e "$root/usr/share/gnome-shell/extensions/$uuid"
echo "PASS isolated dpkg install and purge"

KBD53_TEST_DICTS="$prefix/share/kbd53/dicts" cargo test --locked -p kbd53-app --test real_words -- --nocapture
