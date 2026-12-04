#!/bin/bash
set -euo pipefail

project="$(cd "$(dirname "$0")/.." && pwd)"
args=()
for arg in "$@"; do
    case "$arg" in
        # Xcode 11 Clang rejects the modern deployment-target spelling.
        -mmacosx-version-min=12.3|-mmacosx-version-min=12.3.0)
            args+=(-mmacosx-version-min=10.15.0)
            ;;
        *) args+=("$arg") ;;
    esac
done

case "${MACOSX_DEPLOYMENT_TARGET:-}" in
    12.3|12.3.0) export MACOSX_DEPLOYMENT_TARGET=10.15.0 ;;
esac

exec xcrun clang -F "$project/.local-sdk/frameworks" "${args[@]}"
