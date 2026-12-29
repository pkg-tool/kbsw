#!/bin/bash
# Run only under scripts/test-desktop.sh, before the graphical session starts.
set -euo pipefail
[[ ${KBD53_ISOLATED:-} == 1 && "$HOME" == /tmp/kbd53-test && -p /dev/input/event0 &&
    -p /dev/uinput && ! -e /dev/input/event1 && ! -e /run/dbus && ! -e /tmp/.X11-unix ]] || exit 77

if [[ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]]; then
    mkdir -p "$HOME"/{run,data,config,cache}
    chmod 700 "$XDG_RUNTIME_DIR"
    # Exercise live extension changes with a real, private dconf service.
    # The IBus-only setup test also covers stale keyfile caches in Shell.
    if [[ "$XDG_SESSION_TYPE" == wayland && ${KBD_TEST_IBUS_ONLY:-} != 1 ]]; then
        export GSETTINGS_BACKEND=dconf
    fi
    exec dbus-run-session -- /bin/bash /test/inside.sh
fi
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=/tmp/kbd53-test/local-system
# Exercise the original Russian setup path before switching languages in the UI.
export LANGUAGE=ru
dbus-daemon --session --fork --address="$DBUS_SYSTEM_BUS_ADDRESS" --nopidfile
python3 /test/session.py >/results/logind.log 2>&1 &
gdbus wait --system -t 3 org.freedesktop.login1
if [[ "$XDG_SESSION_TYPE" == x11 ]]; then
    export DISPLAY=:73 XAUTHORITY="$HOME/.Xauthority"
    touch "$XAUTHORITY"
    chmod 600 "$XAUTHORITY"
    xauth -f "$XAUTHORITY" add "$DISPLAY" . "$(mcookie)"
    /opt/Xvfb "$DISPLAY" -auth "$XAUTHORITY" -screen 0 640x480x24 -noreset -nolisten tcp \
        -extension GLX >/results/server.log 2>&1 &
    pid=$!
    for _ in {1..100}; do
        kill -0 "$pid"
        xdpyinfo >/results/server-info.log 2>/dev/null && break
        sleep 0.05
    done
    setxkbmap -layout us,ru -option '' -option grp:caps_toggle
else
    if [[ -n ${KBD_TEST_LAYOUTS:-} ]]; then
        IFS=',' read -r -a layout_list <<< "$KBD_TEST_LAYOUTS"
        sources=""
        for item in "${layout_list[@]}"; do
            [[ -n $sources ]] && sources+=","
            sources+="('xkb','$item')"
        done
        sources="[$sources]"
    else
        sources="[('xkb','us'),('xkb','ru+mac')]"
    fi
    gsettings set org.gnome.desktop.input-sources sources "$sources"
    gsettings set org.gnome.desktop.input-sources mru-sources "$sources"
    gsettings set org.gnome.desktop.input-sources xkb-options "['grp:caps_toggle']"
    if [[ ${KBD_TEST_MEMORY:-} == 1 ]]; then
        gsettings set org.gnome.desktop.input-sources per-window false
    else
        gsettings set org.gnome.desktop.input-sources per-window true
    fi
    gsettings set org.gnome.desktop.interface enable-hot-corners false
    gsettings set org.gnome.desktop.notifications show-banners false
    gsettings set org.gnome.shell welcome-dialog-last-shown-version "'100.1'"
    probe="$XDG_DATA_HOME/gnome-shell/extensions/probe@kbd53"
    mkdir -p "$probe"
    printf '%s\n' '{"uuid":"probe@kbd53","name":"Probe","description":"Isolated keyboard test","shell-version":["46","50"]}' > "$probe/metadata.json"
    cp /test/fixture.js "$probe/extension.js"
    gsettings set org.gnome.shell enabled-extensions "['probe@kbd53']"
    gsettings set org.gnome.shell disable-user-extensions false
    if [[ $KBD_TEST_PREFIX == /usr ]]; then
        # A previous portable copy must not shadow the one in /usr after setup.
        local_dir="$XDG_DATA_HOME/gnome-shell/extensions/kbd53@kbd53.local"
        cp -r /usr/share/gnome-shell/extensions/kbd53@kbd53.local "$local_dir"
        printf '%s' '/opt/old-kbd53/bin' > "$local_dir/bin-dir"
    fi
    export WAYLAND_DISPLAY=kbd53-test
    shell_args=(--no-x11)
    if [[ ${KBD_TEST_IBUS_ONLY:-} == 1 || ${KBD_TEST_XWAYLAND:-} == 1 ]]; then
        # Exercise the PRIMARY bridge and native X11 clients separately.
        # The default Wayland suite still runs without an X server.
        # Mutter 46 expects the X socket directory in the private tmpfs.
        mkdir -m 1777 /tmp/.X11-unix
        shell_args=()
        if [[ -f /usr/share/glvnd/egl_vendor.d/50_mesa.json ]]; then
            export __EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json
        fi
    fi
    if [[ ${KBD_TEST_IBUS_ONLY:-} != 1 ]]; then
        timeout 6 kbd53 extension
    fi
    # Ubuntu 24.04 normally starts IBus from the GNOME login service.
    # The private desktop has no systemd user manager.
    shell_env=()
    if [[ $(gnome-shell --version) == *" 46."* ]]; then
        if [[ -x /usr/bin/ibus-daemon ]]; then
            ibus-daemon --daemonize --panel disable
        fi
        if [[ -f /test-unmanaged.so ]]; then
            shell_env+=(LD_PRELOAD=/test-unmanaged.so)
        fi
    fi
    env "${shell_env[@]}" gnome-shell --headless --wayland "${shell_args[@]}" --virtual-monitor 1200x840 \
        --wayland-display "$WAYLAND_DISPLAY" >/results/gnome.log 2>&1 &
    pid=$!
    gdbus wait --session -t 10 org.gnome.Shell
    # On Shell 46 the D-Bus service that lists extensions also opens GTK.
    dbus-update-activation-environment WAYLAND_DISPLAY
    gnome-extensions list --enabled
fi
trap 'kill "$pid" 2>/dev/null || true' EXIT
python3 -u "/test/$XDG_SESSION_TYPE.py" > /results/result.log 2>&1
