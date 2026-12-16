#!/usr/bin/env bash
# Cargo hashes the absolute path of out-of-workspace SDK dependencies. That
# changes function order even after stripping symbols. Use a stable crate
# disambiguator only for this guest and Meridian's own wasm dependencies.
set -euo pipefail
args=("$@")
case "${CARGO_PKG_NAME:-}" in
    mc-*|"$MERIDIAN_GUEST")
        if [[ " $* " == *" --target wasm32-unknown-unknown "* ]]; then
            for i in "${!args[@]}"; do
                case "${args[i]}" in
                    metadata=*) args[i]="metadata=$CARGO_PKG_NAME-$CARGO_PKG_VERSION" ;;
                esac
            done
        fi
        ;;
esac
exec "${args[@]}" "--remap-path-prefix=$MERIDIAN_SDK_PATH=meridian"
