#!/bin/bash
# Test the packaged daemon in a private desktop with no network or host devices.
set -euo pipefail
repo=$(cd -- "$(dirname "$0")/.." && pwd)
source_dir="$repo/tests/desktop"
session=${1:-wayland}
# The two full suites also wait for device closure and recovery on every
# login transition. Individual actions keep their own deadlines.
suite_timeout=110s
if [[ "$session" == wayland ]]; then
    suite_timeout=260s
elif [[ "$session" == x11 ]]; then
    suite_timeout=150s
elif [[ "$session" == wayland-ibus ]]; then
    suite_timeout=180s
fi
package=${KBD_TEST_PACKAGE:-}
if [[ -z "$package" ]]; then
    version=$(python3 "$repo/scripts/workspace_version.py")
    package="$repo/dist/kbd53_${version}_amd64.deb"
    if [[ ! -f "$package" ]]; then
        echo "Run make package or set KBD_TEST_PACKAGE to a single release package" >&2
        exit 2
    fi
fi
case "$session" in
    wayland|wayland-ibus|wayland-x11|wayland-three|wayland-four|wayland-settings|wayland-memory)
        browser=${KBD_TEST_BROWSER:-/usr/lib/chromium}
        if [[ ! -x "$browser/chrome" && ! -x "$browser/chromium" ]]; then
            echo "Set KBD_TEST_BROWSER to the directory containing chrome or chromium" >&2
            exit 2
        fi
        desktop=(--ro-bind "$browser" /opt/chrome --setenv XDG_CURRENT_DESKTOP GNOME)
        if [[ "$session" == wayland-ibus ]]; then
            desktop+=(--setenv KBD_TEST_IBUS_ONLY 1)
            session=wayland
        elif [[ "$session" == wayland-x11 ]]; then
            desktop+=(--setenv KBD_TEST_XWAYLAND 1)
            session=wayland
        elif [[ "$session" == wayland-memory ]]; then
            desktop+=(--setenv KBD_TEST_MEMORY 1)
            session=wayland
        elif [[ "$session" == wayland-settings ]]; then
            desktop+=(--setenv KBD_TEST_LAYOUTS us,de,ru+mac --setenv KBD_TEST_SETTINGS 1)
            session=wayland
        elif [[ "$session" == wayland-three ]]; then
            desktop+=(--setenv KBD_TEST_LAYOUTS us,de,ru+mac)
            session=wayland
        elif [[ "$session" == wayland-four ]]; then
            desktop+=(--setenv KBD_TEST_LAYOUTS us,de,ru,ru+mac)
            session=wayland
        fi
        ;;
    x11)
        xvfb=${KBD_TEST_XVFB:-/usr/bin/Xvfb}
        if [[ ! -x "$xvfb" ]]; then
            echo "Install Xvfb or set KBD_TEST_XVFB to the Xvfb executable" >&2
            exit 2
        fi
        desktop=(--ro-bind "$xvfb" /opt/Xvfb --setenv GDK_BACKEND x11)
        ;;
    *) echo "Usage: $0 [wayland|wayland-ibus|wayland-x11|wayland-three|wayland-four|wayland-settings|wayland-memory|x11]" >&2; exit 2;;
esac

mkdir -p "$repo/target/verification"
work=$(mktemp -d "$repo/target/verification/$session.XXXXXX")
echo "Desktop test in $work"
mkdir "$work"/{input,results,pkg}
case "$package" in
    *.deb)
        dpkg-deb --extract "$package" "$work/pkg"
        # Merge the package into the private /usr. Symlink the remaining
        # system programs and data to a read-only mount. No overlayfs needed.
        system=$(mktemp -d "$work/system.XXXXXX")
        trap 'rm -rf -- "$system"' EXIT
        cp -al "$work/pkg/usr" "$system/usr"
        python3 - "$system/usr" <<'PY'
from pathlib import Path
import sys

for folder in ("bin", "share", "share/applications", "share/gnome-shell", "share/gnome-shell/extensions"):
    source = Path("/usr") / folder
    if source.is_dir():
        for node in source.iterdir():
            dest = Path(sys.argv[1]) / folder / node.name
            if not dest.exists() and not dest.is_symlink():
                dest.symlink_to(Path("/base") / folder / node.name)
PY
        install_tree=(--ro-bind /usr /usr --ro-bind /usr /base
                      --ro-bind "$system/usr/bin" /usr/bin --ro-bind "$system/usr/share" /usr/share)
        prefix=/usr
        ;;
    *.tar.gz)
        mkdir "$work/pkg/usr"
        tar --no-same-owner --strip-components=1 -xzf "$package" -C "$work/pkg/usr"
        install_tree=(--ro-bind /usr /usr --ro-bind "$work/pkg/usr" /opt/kbd53)
        prefix=/opt/kbd53
        ;;
    *) echo "Use a kbd53 .deb or .tar.gz release package" >&2; exit 2;;
esac
sha256sum "$package" > "$work/results/package.sha256"
mkfifo "$work/input/event0" "$work/virtual-output"
# Like Kanata, the virtual keyboard exposes pointer axes too. Its FIFO has
# st_rdev 0:0, so provide matching udev and sysfs data only inside bwrap.
printf 'E:ID_INPUT_KEYBOARD=1\nE:ID_INPUT_MOUSE=1\n' > "$work/udev-test"
gcc -Wall -O2 -shared -fPIC "$source_dir/devices.c" -o "$work/devices.so"
if [[ "${1:-}" == wayland-x11 || "${1:-}" == wayland-ibus ]]; then
    gcc -Wall -O2 -shared -fPIC "$source_dir/unmanaged.c" -o "$work/unmanaged.so"
    desktop+=(--ro-bind "$work/unmanaged.so" /test-unmanaged.so)
fi
rc=0
timeout -k 5s "$suite_timeout" bwrap --unshare-all --die-with-parent --new-session --clearenv \
    "${install_tree[@]}" --ro-bind /etc /etc --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
    --symlink usr/bin /bin --symlink usr/sbin /sbin --proc /proc --dev /dev \
    --dir /run --dir /var --dir /var/tmp --tmpfs /tmp --tmpfs /dev/shm \
    --ro-bind "$work/udev-test" /run/udev/data/c0:0 \
    --dir /sys/devices/virtual/input/input0/event0 \
    --symlink /sys/devices/virtual/input/input0/event0 /sys/dev/char/0:0 \
    --ro-bind "$source_dir" /test --setenv KBD_TEST_PREFIX "$prefix" \
    --ro-bind "$work/devices.so" /test-devices.so --bind "$work/results" /results \
    --bind "$work/input" /dev/input --bind "$work/virtual-output" /dev/uinput --chdir /tmp \
    --setenv PATH "$prefix/bin:/usr/bin:/bin:/usr/sbin" --setenv KBD53_ISOLATED 1 \
    --setenv LANG C.UTF-8 --setenv USER "$(id -un)" --setenv HOME /tmp/kbd53-test \
    --setenv XDG_RUNTIME_DIR /tmp/kbd53-test/run --setenv XDG_DATA_HOME /tmp/kbd53-test/data \
    --setenv XDG_CONFIG_HOME /tmp/kbd53-test/config --setenv XDG_CACHE_HOME /tmp/kbd53-test/cache \
    --setenv XDG_SESSION_TYPE "$session" --setenv GSETTINGS_BACKEND keyfile \
    --setenv LIBGL_ALWAYS_SOFTWARE 1 --setenv GSK_RENDERER cairo --setenv GTK_A11Y none \
    --setenv NO_AT_BRIDGE 1 --setenv SHELL_BACKGROUND_IMAGE /usr/share/gnome-shell/perf-background.xml \
    "${desktop[@]}" -- /bin/bash /test/inside.sh > "$work/results/setup.log" 2>&1 || rc=$?
if [[ -f "$work/results/result.log" ]]; then
    cat "$work/results/result.log"
fi
if (( rc )); then
    tail -10 "$work/results/setup.log"
    echo "See $work/results for logs" >&2
fi
exit "$rc"
