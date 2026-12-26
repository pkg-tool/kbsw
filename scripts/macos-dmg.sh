#!/usr/bin/env bash
# Package an already tested macOS ZIP without modifying or re-signing its app.
set -euo pipefail

zip=${1:-}
if [[ $# != 1 || ! -f $zip || ( $zip != *-macos-arm64.zip && $zip != *-macos-universal.zip ) ]]; then
    echo "Usage: $0 kbd53-<version>-macos-<arm64|universal>.zip" >&2
    exit 2
fi
if [[ $(uname -s) != Darwin ]]; then
    echo "Building a DMG requires macOS." >&2
    exit 2
fi
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
[[ $zip == /* ]] || zip=$PWD/$zip
dmg=${zip%.zip}.dmg
if [[ -d $dmg || -L $dmg ]]; then
    echo "Refusing to replace a directory or link: $dmg" >&2
    exit 1
fi
# Validate archive paths and the expected version before extracting anything.
python3 "$root/scripts/test-macos.py" "$zip"
version=${zip##*/kbd53-}
version=${version%-macos-*.zip}

work=$(mktemp -d "${zip%/*}/.kbd53-dmg.XXXXXXXX")
stage=$work/stage
mountpoint=$work/mount
image=$work/kbd53.dmg
attached=false
detach() {
    hdiutil detach "$mountpoint" -quiet || hdiutil detach "$mountpoint" -quiet -force || return 1
    attached=false
}
cleanup() {
    local status=$?
    trap - EXIT
    trap '' HUP INT TERM
    # A signal may arrive after mounting but before attach returns.
    if "$attached" || [[ -d $mountpoint/kbd53.app ]]; then
        if ! detach; then
            echo "Could not detach $mountpoint. Keeping $work for recovery." >&2
            exit 1
        fi
    fi
    rm -rf -- "$work"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir "$stage" "$mountpoint"
ditto -x -k "$zip" "$stage"
codesign --verify --deep --strict "$stage/kbd53.app"
ln -s /Applications "$stage/Applications"

# Disk arbitration on CI runners can briefly report "Resource busy".
for attempt in 1 2 3; do
    if hdiutil create -quiet -ov -volname kbd53 -fs HFS+ -format UDZO -srcfolder "$stage" "$image"; then
        break
    fi
    if [[ $attempt == 3 ]]; then exit 1; fi
    sleep "$attempt"
done
hdiutil verify "$image"
hdiutil attach "$image" -readonly -nobrowse -noautoopen -quiet -mountpoint "$mountpoint"
attached=true

app=$mountpoint/kbd53.app
if [[ ! -L $mountpoint/Applications || $(readlink "$mountpoint/Applications") != /Applications ]]; then
    echo "Expected an Applications link to /Applications in the DMG." >&2
    exit 1
fi
# Compare every byte, including CodeResources and embedded signatures for all slices.
diff -qr "$stage/kbd53.app" "$app"
codesign --verify --deep --strict --verbose=2 "$app"
if [[ $(uname -m) == arm64 || $zip == *-universal.zip ]]; then
    for name in kbd53-ui kbd53; do
        actual=$("$app/Contents/MacOS/$name" --version)
        if [[ $actual != "$name $version" ]]; then
            echo "Unexpected $name --version in the DMG: $actual" >&2
            exit 1
        fi
        echo "PASS $actual started from the read-only DMG"
    done
    python3 "$root/scripts/test-macos-doctor.py" "$app/Contents/MacOS/kbd53"
fi
detach
mv -f "$image" "$dmg"
echo "PASS $dmg"
