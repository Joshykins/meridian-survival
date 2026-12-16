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
maps=(maps/*.mcmap)
if [[ ${#maps[@]} -ne 1 || ! -f ${maps[0]} ]]; then
    echo "Expected a single maps/*.mcmap" >&2
    exit 2
fi
out="$root/target"
destination="$out/official/$mode"
staging=$(mktemp -d "${TMPDIR:-/tmp}/meridian-example.XXXXXXXX")
trap 'rm -rf "$staging"' EXIT
mkdir -p "$staging/$mode/scripts"
# Keep local paths and compiler symbol hashes out of the multiplayer content ID.
env -u RUSTFLAGS -u CARGO_BUILD_TARGET -u CARGO_ENCODED_RUSTFLAGS \
    RUSTC_WRAPPER="$root/guest-rustc.sh" MERIDIAN_GUEST="$mode" MERIDIAN_SDK_PATH="$root/.meridian" \
    cargo rustc --lib --target wasm32-unknown-unknown --release --locked \
    --manifest-path "modes/$mode/Cargo.toml" --target-dir "$out/stable" -- -Cstrip=symbols
cp "$out/stable/wasm32-unknown-unknown/release/$mode.wasm" "$staging/$mode/scripts/"
if [[ -f "modes/$mode/presentation/Cargo.toml" ]]; then
    mkdir -p "$staging/$mode/view"
    env -u RUSTFLAGS -u CARGO_BUILD_TARGET -u CARGO_ENCODED_RUSTFLAGS \
        RUSTC_WRAPPER="$root/guest-rustc.sh" MERIDIAN_GUEST="$mode-view" MERIDIAN_SDK_PATH="$root/.meridian" \
        cargo build --lib --target wasm32-unknown-unknown --release --locked \
        --manifest-path "modes/$mode/presentation/Cargo.toml" --target-dir "$out/view"
    cp "$out/view/wasm32-unknown-unknown/release/${mode}_view.wasm" "$staging/$mode/view/view.wasm"
fi
if [[ -d data/music ]]; then cp -R data/music "$staging/$mode/music"; fi
if [[ -f "$bundle/model_gen/Cargo.toml" ]]; then
    mkdir -p "$staging/$mode/meshes"
    cargo run --release --manifest-path "$bundle/model_gen/Cargo.toml" \
        --target-dir "$out/models" --bin "mc-$mode-meshes" -- "$staging/$mode/meshes"
fi
(
    cd "$engine"
    mkdir -p "$destination"
    tool() {
        local name=$1
        shift
        if [[ -n ${MERIDIAN_TOOLS:-} ]]; then
            "$MERIDIAN_TOOLS/$name" "$@"
        else
            cargo run --profile gate -p mc-mappack --bin "$name" -- "$@"
        fi
    }
    tool mc-bundle-build build \
        "$root/$bundle" "$destination/bundle.mcbndl" --with "$staging" --data data
    tool mc-mapcheck --data data "$destination/bundle.mcbndl"
    tool mc-bundle-build build \
        "$root/$bundle" "$out/$mode.mcbndl" --with "$staging" --data data --playable "$root/${maps[0]}"
    tool mc-mapcheck --data data "$out/$mode.mcbndl"
)
cp listing.ron "$destination/"
cp -R "data/arcade/media/$mode/." "$destination/"
mkdir -p "$destination/maps"
cp maps/*.mcmap maps/*.ron "$destination/maps/"
echo "Checked $destination/bundle.mcbndl and $out/$mode.mcbndl"
