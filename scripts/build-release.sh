#!/usr/bin/env bash
# Do not embed the build user's paths in panic locations or error messages.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target}

# Cargo's encoded flags keep paths with spaces intact. Preserve caller flags.
flags=${RUSTFLAGS:-}
flags=${CARGO_ENCODED_RUSTFLAGS:-${flags// /$'\x1f'}}
remap() {
    flags+=$'\x1f'"--remap-path-prefix=$(realpath -m -- "$1")=$2"
}
remap "$HOME" /build/home
remap "${CARGO_HOME:-$HOME/.cargo}" /cargo
remap "$(rustc --print sysroot)" /rust
remap "$PWD" /src/kbd53
remap "$CARGO_TARGET_DIR" /build
export CARGO_ENCODED_RUSTFLAGS=${flags#$'\x1f'}
cargo build --release --workspace --locked
install -m755 packaging/linux/kbd53-ui packaging/linux/kbd53-indicator "$CARGO_TARGET_DIR/release/"
