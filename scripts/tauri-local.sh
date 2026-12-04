#!/bin/bash
set -euo pipefail

project="$(cd "$(dirname "$0")/.." && pwd)"
cd "$project"

if [[ "$(uname -s)" == Darwin && "$(uname -m)" == x86_64 ]]; then
    sdk_version="$(xcrun --show-sdk-version)"
    if [[ "$sdk_version" == 10.* ]]; then
        for arg in "$@"; do
            case "$arg" in
                aarch64-apple-darwin|universal-apple-darwin|--target=aarch64-apple-darwin|--target=universal-apple-darwin)
                    printf '%s\n' 'Apple Silicon 和通用包需要支持 arm64 的 macOS SDK（11.0 或更新版本）。请切换 Xcode 后重新构建。' >&2
                    exit 1
                    ;;
            esac
        done
        framework="$project/.local-sdk/frameworks/UniformTypeIdentifiers.framework/UniformTypeIdentifiers.tbd"
        if [[ ! -r "$framework" ]]; then
            printf '%s\n' '当前 macOS SDK 缺少 UniformTypeIdentifiers。请切换到较新的 Xcode/Command Line Tools，或参照 README 配置本地兼容文件。' >&2
            exit 1
        fi
        export CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER="$project/scripts/clang-legacy.sh"
        export CC_x86_64_apple_darwin="$CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER"
        if [[ -z "${CARGO_HOME:-}" && -d "$project/.cargo-local/registry" ]]; then
            export CARGO_HOME="$project/.cargo-local"
        fi
    fi
fi

exec "$project/node_modules/.bin/tauri" "$@"
