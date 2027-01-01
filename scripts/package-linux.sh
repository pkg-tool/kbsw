#!/usr/bin/env bash
# Package the release binaries without touching the running desktop.
set -euo pipefail
umask 022

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
target=$(realpath -m -- "${CARGO_TARGET_DIR:-$root/target}")
cache="$target/dict-cache"
release="$target/release"
if [[ -n ${LINUX_GLIBC:-} ]]; then release="$target/x86_64-unknown-linux-gnu/release"; fi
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

version=$(python3 "$root/scripts/workspace_version.py")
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
    "$release/kbd53" "$release/kbd53d" \
    "$release/kbd53-ui" "$root/packaging/linux/kbd53-indicator"
for binary in kbd53 kbd53d kbd53-ui; do
    file="$bundle/bin/$binary"
    if [[ $(HOME="$stage" XDG_CONFIG_HOME="$stage" "$file" --version) != "$binary $version" ]] ||
        grep -aFq -- "$HOME/" "$file"; then
        echo "$binary: wrong version or local path found. Rebuild with make release." >&2
        exit 1
    fi
done
install -Dm644 "$root/packaging/linux/kbd53.desktop" "$share/applications/kbd53.desktop"
install -Dm644 "$root/packaging/kbd53.png" "$share/icons/hicolor/512x512/apps/kbd53.png"
install -Dm644 -t "$share/doc/kbd53" "$root"/{README,GUIDE,TESTING,DESIGN,ROADMAP,UX-RESEARCH}.md \
    "$root/LICENSE" "$root/examples/config.toml" "$root/packaging/udev/99-kbd53-uinput.rules"
install -Dm644 -t "$share/doc/kbd53/docs" \
    "$root/docs/settings-light.png" \
    "$root/docs/settings-dark.png" \
    "$root/docs/layouts-light.png" \
    "$root/docs/layouts-dark.png" \
    "$root/docs/how-it-works-light.svg" \
    "$root/docs/how-it-works-dark.svg"
install -Dm644 -t "$share/doc/kbd53/releases" "$root"/releases/*.md
python3 "$root/scripts/third-party-notices.py" > "$share/doc/kbd53/THIRD-PARTY-NOTICES"
uuid=kbd53@kbd53.local
install -Dm644 -t "$share/kbd53/gnome/$uuid" "$root/packaging/gnome/$uuid"/{metadata.json,extension.js}

# The dynamic loader checks VERNEED, even for an individual weak symbol
# whose version requirement is mandatory. Check all shipped executables.
glibc=$(
    LC_ALL=C readelf --wide --version-info "$bundle/bin/kbd53" "$bundle/bin/kbd53d" "$bundle/bin/kbd53-ui" |
        awk '$2 == "Name:" && $3 ~ /^GLIBC_[0-9.]+$/ && $5 == "none" {print substr($3, 7)}' |
        sort -Vu | tail -n 1
)
: "${glibc:?cannot determine the required glibc version from the release binaries}"

if [[ -n ${LINUX_GLIBC:-} ]] && ! printf '%s\n' "$glibc" "$LINUX_GLIBC" | sort -VC; then
    echo "Expected at most glibc $LINUX_GLIBC, got $glibc." >&2
    exit 1
fi

# Keep the upstream license files and relative links for both dictionaries.
dict_args=(--download-cache "$cache")
if "$offline"; then
    dict_args=(--cache "$cache")
fi
"$root/scripts/fetch-dicts.sh" --dest "$share/kbd53/dicts" "${dict_args[@]}" en ru
{
    cat "$root/LICENSE"
    printf '\nDependency and font licenses are in THIRD-PARTY-NOTICES.\n'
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
    files=(.cargo/mutants.toml .github/workflows/release.yml .gitignore
           Cargo.toml Cargo.lock Makefile {README,GUIDE,TESTING,DESIGN,ROADMAP,UX-RESEARCH}.md LICENSE releases/*.md
           docs/settings-light.png docs/settings-dark.png
           docs/layouts-light.png docs/layouts-dark.png
           docs/how-it-works-light.svg docs/how-it-works-dark.svg
           bin/kbd53-ui/assets/inter/{Inter-Regular.ttf,Inter-SemiBold.ttf,LICENSE.txt}
           bin/*/Cargo.toml bin/*/build.rs bin/*/{src,tests}/**/*.{rs,m}
           crates/*/Cargo.toml crates/*/build.rs crates/*/{src,tests,examples}/**/*.{rs,m}
           crates/kbd53-i18n/locales/*.toml
           dicts/{en,ru,de}.txt examples/config.toml packaging/udev/*.rules
           packaging/kbd53.{svg,png} packaging/linux/{kbd53-indicator,kbd53.desktop}
           packaging/gnome/"$uuid"/{metadata.json,extension.js}
           scripts/*.{py,sh} scripts/notices/*.txt tests/**/*.{c,html,js,py,sh})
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
Depends: libc6 (>= $glibc), libgcc-s1, libxkbcommon0 (>= 0.5.0), libxkbcommon-x11-0, xkb-data, libdbus-1-3, libgl1, libegl1, libwayland-client0, libx11-6, libxi6, libxrandr2, libxcursor1
Recommends: ibus, at-spi2-core, sudo, kmod, udev, python3, python3-gi, gir1.2-gtk-3.0, gir1.2-ayatanaappindicator3-0.1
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
