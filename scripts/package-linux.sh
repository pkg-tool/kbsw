#!/usr/bin/env bash
# Package the release binaries without touching the running desktop.
set -euo pipefail
umask 022

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
target=$(realpath -m -- "${CARGO_TARGET_DIR:-$root/target}")
cache="$target/dict-cache"
dist="$root/dist"
offline=false
debian=true
usage="Usage: scripts/package-linux.sh [--offline | --cache DIR] [--archive-only] [--output DIR]"
while (( $# )); do
    case "$1" in
        --offline) offline=true; shift ;;
        --cache) cache=${2:?expected a dictionary cache directory}; offline=true; shift 2 ;;
        --archive-only) debian=false; shift ;;
        --output) dist=${2:?expected an output directory}; shift 2 ;;
        -h|--help) echo "$usage"; exit 0 ;;
        *) echo "$usage" >&2; exit 2 ;;
    esac
done

if [[ $(uname -s) != Linux || $(uname -m) != x86_64 ]]; then
    echo "Packaging is supported on Linux x86-64." >&2
    exit 1
fi
if "$debian" && ! command -v dpkg-deb >/dev/null; then
    echo "Install dpkg or run make archive for the portable build." >&2
    exit 1
fi
export LC_ALL=C
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(stat -c %Y "$root/Cargo.toml")}
[[ "$SOURCE_DATE_EPOCH" =~ ^[0-9]+$ ]] || { echo "Invalid SOURCE_DATE_EPOCH" >&2; exit 2; }

version=$(awk -F '"' '
    /^\[/ { package = ($0 == "[workspace.package]") }
    package && /^version[[:space:]]*=/ { print $2; exit }
' "$root/Cargo.toml")
: "${version:?missing workspace.package.version in Cargo.toml}"
name="kbd53-$version-linux-x86_64"
package="kbd53_${version}_amd64.deb"
sources="kbd53-$version-source.tar.gz"
mkdir -p -- "$dist"
dist=$(cd -- "$dist" && pwd)
stage=$(mktemp -d "$dist/.kbd53-XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT

bundle="$stage/$name"
share="$bundle/share"
install -Dm755 -t "$bundle/bin" \
    "$target/release/kbd53" "$target/release/kbd53d" \
    "$root/packaging/linux/kbd53-ui" "$root/packaging/linux/kbd53-indicator"
for binary in kbd53 kbd53d; do
    file="$bundle/bin/$binary"
    if [[ $("$file" --version) != "$binary $version" ]] || grep -aFq -- "$HOME/" "$file"; then
        echo "$binary: wrong version or local path found. Rebuild with make release." >&2
        exit 1
    fi
done
install -Dm644 "$root/packaging/linux/kbd53.desktop" "$share/applications/kbd53.desktop"
install -Dm644 -t "$share/doc/kbd53" "$root/README.md" "$root/TESTING.md" \
    "$root/LICENSE" "$root/examples/config.toml" "$root/packaging/udev/99-kbd53-uinput.rules"
python3 "$root/scripts/third-party-notices.py" > "$share/doc/kbd53/THIRD-PARTY-NOTICES"
uuid=kbd53@kbd53.local
install -Dm644 -t "$share/kbd53/gnome/$uuid" "$root/packaging/gnome/$uuid"/{metadata.json,extension.js}

# The dynamic loader checks VERNEED, even for an individual weak symbol
# whose version requirement is mandatory. Read both shipped executables.
glibc=$(
    LC_ALL=C readelf --wide --version-info "$bundle/bin/kbd53" "$bundle/bin/kbd53d" |
        awk '$2 == "Name:" && $3 ~ /^GLIBC_[0-9.]+$/ && $5 == "none" {print substr($3, 7)}' |
        sort -Vu | tail -n 1
)
: "${glibc:?cannot determine the required glibc version from the release binaries}"

# Keep the upstream license files and relative links for both dictionaries.
dict_args=(--download-cache "$cache")
if "$offline"; then
    dict_args=(--cache "$cache")
fi
"$root/scripts/fetch-dicts.sh" --dest "$share/kbd53/dicts" "${dict_args[@]}" en ru
{
    cat "$root/LICENSE"
    printf '\nRust dependency licenses and copyright notices: see THIRD-PARTY-NOTICES.\n'
    for dict in "$share/kbd53/dicts"/dictionary-*; do
        printf '\nHunspell data: %s\n\n' "${dict##*/}"
        cat "$dict/license"
    done
} > "$share/doc/kbd53/copyright"

archive() {
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" \
        --mode='u+rwX,go+rX,go-w' -cf - "$@" | gzip -n
}
archive -C "$stage" "$name" > "$stage/$name.tar.gz"

# Include only the build inputs, tests and documentation. This also works
# when rebuilding from the extracted sources without a .git directory.
(
    cd "$root"
    shopt -s globstar nullglob
    files=(.cargo/mutants.toml .gitignore Cargo.toml Cargo.lock Makefile README.md TESTING.md DESIGN.md LICENSE
           bin/*/Cargo.toml bin/*/src/**/*.rs crates/*/Cargo.toml crates/*/{src,tests}/**/*.rs
           dicts/{en,ru,de}.txt examples/config.toml packaging/udev/*.rules
           packaging/linux/{kbd53-ui,kbd53-indicator,kbd53.desktop}
           packaging/gnome/"$uuid"/{metadata.json,extension.js}
           scripts/*.{py,sh} tests/**/*.{c,html,js,py,sh})
    for file in "${files[@]}"; do
        [[ -f "$file" && ! -L "$file" ]] || { echo "Invalid source file: $file" >&2; exit 1; }
    done
    archive --transform="s,^,kbd53-$version/," -- "${files[@]}"
) > "$stage/$sources"

artifacts=("$name.tar.gz" "$sources")
if "$debian"; then
    # Both packages use the same tree. Only the system package installs the
    # extension under GNOME's search path. Enabling it is a separate user action.
    deb="$stage/deb"
    mkdir -p "$deb/DEBIAN"
    mv "$bundle" "$deb/usr"
    extensions="$deb/usr/share/gnome-shell/extensions"
    mkdir -p "$extensions"
    mv "$deb/usr/share/kbd53/gnome/$uuid" "$extensions/"
    rmdir "$deb/usr/share/kbd53/gnome"
    cat > "$deb/DEBIAN/control" <<CONTROL
Package: kbd53
Version: $version
Section: utils
Priority: optional
Architecture: amd64
Maintainer: ${DEB_MAINTAINER:-pkg <pkg@example.com>}
Homepage: https://github.com/pkg-tool/kbsw
Depends: libc6 (>= $glibc), libgcc-s1, libxkbcommon0 (>= 0.5.0), xkb-data, libdbus-1-3, python3, python3-gi, gir1.2-gtk-4.0, gir1.2-adw-1 (>= 1.4), libhunspell-1.7-0
Recommends: ibus, sudo, kmod, udev, gir1.2-gtk-3.0, gir1.2-ayatanaappindicator3-0.1
Suggests: gnome-shell-extension-appindicator
Description: Automatic keyboard layout correction for GNOME and X11
 Correct words and sentences typed in the wrong keyboard layout using
 local dictionaries, with a graphical control panel and command-line client.
CONTROL
    find "$deb" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
    dpkg-deb --build --root-owner-group -Zxz "$deb" "$stage/$package"
    artifacts+=("$package")
fi

(cd "$stage" && sha256sum "${artifacts[@]}" > SHA256SUMS)
for file in "${artifacts[@]}" SHA256SUMS; do
    mv -fT -- "$stage/$file" "$dist/$file"
    printf '%s\n' "$dist/$file"
done
