#!/usr/bin/env bash
# Do not embed the build user's paths in panic locations or error messages.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target}

platform=
arch=${MACOS_ARCH:-universal}
explicit_arch=false
glibc=${LINUX_GLIBC:-}
dist=${DIST_DIR:-dist}
profile=release
package=false
offline=false
archive=false
usage="Usage: $0 [--linux | --macos | --all | --platform linux|macos|all]
       [--arch universal|arm64|x86_64] [--zig | --glibc 2.N]
       [--debug | --package | --archive-only] [--offline] [--output DIR]"
select_platform() {
    case "$1" in linux|macos|all) ;; *) echo "$usage" >&2; exit 2 ;; esac
    if [[ -z "$platform" || "$platform" == "$1" ]]; then platform=$1; else platform=all; fi
}
while (( $# )); do
    case "$1" in
        --linux|--macos|--all) select_platform "${1#--}"; shift ;;
        --platform) select_platform "${2:?expected linux, macos or all}"; shift 2 ;;
        --arch) arch=${2:?expected a Mac architecture}; explicit_arch=true; shift 2 ;;
        --zig) glibc=2.39; shift ;;
        --glibc) glibc=${2:?expected e.g. 2.39}; shift 2 ;;
        --debug) profile=debug; shift ;;
        --package) package=true; shift ;;
        --offline) offline=true; export CARGO_NET_OFFLINE=true; shift ;;
        --archive-only) archive=true; package=true; shift ;;
        --output) dist=${2:?expected an output directory}; shift 2 ;;
        -h|--help) echo "$usage"; exit 0 ;;
        *) echo "$usage" >&2; exit 2 ;;
    esac
done
if [[ -z "$platform" ]]; then
    case "$(uname -s)" in
        Linux) select_platform "${PLATFORM:-linux}" ;;
        Darwin) select_platform "${PLATFORM:-macos}" ;;
        *) echo "Unsupported build host." >&2; exit 2 ;;
    esac
fi
if [[ "$profile" == debug && "$package" == true ]] ||
   [[ "$platform" == linux && "$explicit_arch" == true ]]; then
    echo "$usage" >&2
    exit 2
fi
case "$arch" in
    universal) targets=(aarch64-apple-darwin x86_64-apple-darwin) ;;
    arm64) targets=(aarch64-apple-darwin) ;;
    x86_64) targets=(x86_64-apple-darwin) ;;
    *) echo "$usage" >&2; exit 2 ;;
esac
if [[ "$platform" != macos && "$(uname -s)-$(uname -m)" != Linux-x86_64 ]]; then
    echo "The Linux build requires a Linux x86-64 host." >&2
    exit 2
fi

if [[ -n "$glibc" && ( "$platform" == macos || ! "$glibc" =~ ^2\.[0-9]+$ ) ]]; then
    echo "--zig and --glibc 2.N select a Linux build only." >&2
    exit 2
fi
export LINUX_GLIBC="$glibc"

if [[ "$platform" != linux ]]; then
    for target in "${targets[@]}"; do
        if [[ ! -d $(rustc --target "$target" --print target-libdir) ]]; then
            echo "Missing Rust target. Run: rustup target add $target" >&2
            exit 2
        fi
    done
fi

# Cargo's encoded flags keep paths with spaces intact. Preserve caller flags.
flags=${RUSTFLAGS:-}
flags=${CARGO_ENCODED_RUSTFLAGS:-${flags// /$'\x1f'}}
remap() {
    flags+=$'\x1f'"--remap-path-prefix=$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$1")=$2"
}
cargo_args=(--locked)
if [[ "$profile" == release ]]; then
    remap "$HOME" /build/home
    remap "${CARGO_HOME:-$HOME/.cargo}" /cargo
    remap "$(rustc --print sysroot)" /rust
    remap "$PWD" /src/kbd53
    remap "$CARGO_TARGET_DIR" /build
    export CARGO_ENCODED_RUSTFLAGS=${flags#$'\x1f'}
    cargo_args+=(--release)
fi
if [[ "$platform" != macos ]]; then
    linux_dir="$CARGO_TARGET_DIR/$profile"
    build=(build)
    if [[ -n "$glibc" ]]; then
        export PATH="$PWD/target/tools/bin:$PWD/target/tools/zig-dist/ziglang:$PATH"
        if ! command -v cargo-zigbuild >/dev/null || ! command -v zig >/dev/null; then
            echo "Install Zig and cargo-zigbuild, or run make install-zigbuild." >&2
            exit 2
        fi
        cache=$(python3 -c 'import os,sys; print(os.path.abspath(sys.argv[1]))' "$CARGO_TARGET_DIR"/zig)
        export ZIG_GLOBAL_CACHE_DIR=${ZIG_GLOBAL_CACHE_DIR:-$cache/cache}
        export CARGO_ZIGBUILD_CACHE_DIR=${CARGO_ZIGBUILD_CACHE_DIR:-$cache/wrappers}
        build=(zigbuild --target "x86_64-unknown-linux-gnu.$glibc")
        linux_dir="$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/$profile"
    fi
    cargo "${build[@]}" "${cargo_args[@]}"
    install -m755 packaging/linux/kbd53-indicator "$linux_dir/"
fi
if [[ "$platform" != linux ]]; then
    source scripts/macos-env.sh
    for target in "${targets[@]}"; do
        (
            # Strip debug records and local symbols before the Mach-O linker
            # computes LC_UUID. Stripping afterwards leaves a build-path-
            # dependent UUID and changes the signature on identical code.
            if [[ "$profile" == release ]]; then
                CARGO_ENCODED_RUSTFLAGS+=$'\x1f'"-Clink-arg=-Wl,-S,-x"
            fi
            macos_env "$target"
            cargo build --target "$target" "${cargo_args[@]}"
        )
    done
fi

if "$package"; then
    options=(--output "$dist")
    if "$offline"; then options+=(--offline); fi
    if [[ "$platform" != macos ]]; then
        linux_args=("${options[@]}")
        if "$archive"; then linux_args+=(--archive-only); fi
        scripts/package-linux.sh "${linux_args[@]}"
        options+=(--with-linux)
    fi
    if [[ "$platform" != linux ]]; then
        python3 scripts/package-macos.py --arch "$arch" "${options[@]}"
    fi
fi
