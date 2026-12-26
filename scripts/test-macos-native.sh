#!/usr/bin/env bash
# A native check for a trusted release. No event tap or permission prompts.
set -euo pipefail
if [[ $(uname -s) != Darwin ]]; then
    echo "Requires macOS. Run scripts/test-macos.py to inspect an archive on Linux." >&2
    exit 2
fi
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
zip=${1:?expected a local kbd53 macOS ZIP}
python3 "$root/scripts/test-macos.py" "$zip"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
ditto -x -k "$zip" "$work"
app="$work/kbd53.app"
info="$app/Contents/Info.plist"
plutil -lint "$info"
codesign --verify --deep --strict --verbose=2 "$app"
version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$info")
cpu=$(uname -m)
for name in kbd53-ui kbd53; do
    binary="$app/Contents/MacOS/$name"
    lipo -info "$binary"
    archs=$(lipo -archs "$binary")
    if [[ " $archs " == *" $cpu "* ]]; then
        actual=$("$binary" --version)
        [[ $actual == "$name $version" ]]
        echo "PASS $actual started on $cpu"
        if [[ $name == kbd53 ]]; then
            python3 "$root/scripts/test-macos-doctor.py" "$binary"
        fi
    else
        echo "Skipped startup of $name for a different CPU"
    fi
done
