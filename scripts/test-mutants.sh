#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

cargo_home="${CARGO_HOME:-$HOME/.cargo}"
rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"
local_bin="$repo_root/target/tools/bin"
export PATH="$local_bin:$cargo_home/bin:$PATH"
export CARGO_HOME="$cargo_home"
export RUSTUP_HOME="$rustup_home"

if ! cargo mutants --version >/dev/null 2>&1; then
    echo "Run make install-mutants to install cargo-mutants in the project directory" >&2
    exit 1
fi

tmp_home="$(mktemp -d)"
cleanup() {
    rm -rf "$tmp_home"
}
trap cleanup EXIT

export HOME="$tmp_home" XDG_RUNTIME_DIR="$tmp_home/run"
mkdir -m 700 "$XDG_RUNTIME_DIR"
export DBUS_SYSTEM_BUS_ADDRESS="unix:path=$tmp_home/no-system-bus"
unset DISPLAY WAYLAND_DISPLAY XAUTHORITY DBUS_SESSION_BUS_ADDRESS CARGO_TARGET_DIR \
      XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CURRENT_DESKTOP XDG_SESSION_TYPE

out_dir="$repo_root/target/verification"
mkdir -p "$out_dir"

has_output=0
for arg in "$@"; do
    case "$arg" in
        -o|--output|--output=*)
            has_output=1
            break
            ;;
    esac
done

output_args=()
if [[ "$has_output" -eq 0 ]]; then
    output_args=(-o "$out_dir")
fi

if [[ "$#" -eq 0 ]]; then
    cargo mutants "${output_args[@]}" -p kbd53-core -p kbd53-i18n
else
    cargo mutants "${output_args[@]}" "$@"
fi
