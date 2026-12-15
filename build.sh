#!/usr/bin/env bash
# Build one independently checked out game against the local Meridian developer tools.
set -euo pipefail
cd "$(dirname "$0")"
root=$PWD
if [[ ! -f .meridian/crates/mc-mode-sdk/Cargo.toml ]]; then
    echo "Link a compatible Meridian developer checkout at .meridian (see README.md)." >&2
    exit 2
fi
engine=$(cd -P .meridian && pwd)
modules=(bundles/*/module.ron)
if [[ ${#modules[@]} -ne 1 || ! -f ${modules[0]} ]]; then
    echo "Expected one bundles/<mode>/module.ron" >&2
    exit 2
fi
bundle=${modules[0]%/*}
mode=${bundle##*/}
out="$root/target"
destination="$out/official/$mode"
staging=$(mktemp -d "${TMPDIR:-/tmp}/meridian-example.XXXXXXXX")
trap 'rm -rf "$staging"' EXIT
mkdir -p "$staging/$mode/scripts"
env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS -u CARGO_BUILD_TARGET \
    cargo build --target wasm32-unknown-unknown --release --locked \
    --manifest-path "modes/$mode/Cargo.toml" --target-dir "$out/guest"
cp "$out/guest/wasm32-unknown-unknown/release/$mode.wasm" "$staging/$mode/scripts/"
if [[ -f "$bundle/model_gen/Cargo.toml" ]]; then
    mkdir -p "$staging/$mode/meshes"
    cargo run --release --manifest-path "$bundle/model_gen/Cargo.toml" \
        --target-dir "$out/models" --bin "mc-$mode-meshes" -- "$staging/$mode/meshes"
fi
(
    cd "$engine"
    mkdir -p "$destination"
    cargo run --profile gate -p mc-mappack --bin mc-bundle-build -- build \
        "$root/$bundle" "$destination/bundle.mcbndl" --with "$staging" --data data
    cargo run --profile gate -p mc-mappack --bin mc-mapcheck -- --data data "$destination/bundle.mcbndl"
)
echo "Checked $destination/bundle.mcbndl"
