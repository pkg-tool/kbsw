#!/usr/bin/env bash
# Source this file before cargo in a dedicated subshell for one Darwin target.
# No SDK, system libraries or signing credentials are downloaded.
set -euo pipefail

macos_env() {
    local triple=$1 sdk_version host cc ld ar tool_dir suffix upper
    export MACOSX_DEPLOYMENT_TARGET=12.0
    host=$(uname -s)
    if [[ -z ${SDKROOT:-} ]]; then
        if [[ "$host" == Darwin ]]; then
            SDKROOT=$(xcrun --sdk macosx --show-sdk-path)
        else
            SDKROOT="$HOME/.swiftpm/swift-sdks/darwin.artifactbundle/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"
        fi
    fi
    if [[ ! -f "$SDKROOT/usr/lib/libSystem.tbd" || ! -d "$SDKROOT/System/Library/Frameworks/AppKit.framework" ]]; then
        echo "Set SDKROOT to a local MacOSX.sdk with AppKit and libSystem.tbd." >&2
        return 2
    fi
    SDKROOT=$(cd "$SDKROOT" && pwd -P)
    export SDKROOT
    if [[ "$host" == Darwin ]]; then
        return 0
    fi
    tool_dir=${LLVM_BIN:-/usr/bin}
    cc="$tool_dir/clang"
    ld="$tool_dir/ld64.lld"
    ar="$tool_dir/llvm-ar"
    for tool in "$cc" "$ld" "$ar"; do
        if [[ ! -x "$tool" ]]; then
            echo "Missing $tool. Set LLVM_BIN to the LLVM bin directory." >&2
            return 2
        fi
    done
    sdk_version=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["Version"])' "$SDKROOT/SDKSettings.json")
    [[ "$sdk_version" =~ ^[0-9]+(\.[0-9]+){1,2}$ ]] || return 2
    suffix=${triple//-/_}
    upper=${suffix^^}
    export "CC_$suffix=$cc" "AR_$suffix=$ar" "CARGO_TARGET_${upper}_LINKER=$cc"
    # Keep host build scripts on their native linker. Only target Cargo units
    # get these flags, since the caller always passes --target.
    local flags=${CARGO_ENCODED_RUSTFLAGS:-${RUSTFLAGS:-}}
    if [[ -z ${CARGO_ENCODED_RUSTFLAGS:-} ]]; then flags=${flags// /$'\x1f'};fi
    flags+=$'\x1f'"-Clink-arg=--target=$triple"
    flags+=$'\x1f'"-Clink-arg=-fuse-ld=$ld"
    flags+=$'\x1f'"-Clink-arg=-Wl,-platform_version,macos,$MACOSX_DEPLOYMENT_TARGET,$sdk_version"
    flags+=$'\x1f'"-Clink-arg=-Wl,-adhoc_codesign"
    export CARGO_ENCODED_RUSTFLAGS=${flags#$'\x1f'}
}
