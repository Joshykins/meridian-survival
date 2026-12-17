#!/usr/bin/env bash
# Build from the public project files. The historical Rust guests are references only.
set -euo pipefail
cd "$(dirname "$0")"
root=$PWD
mode=survival
out="${MERIDIAN_OUTPUT:-$root/target}"
dest="$out/official/$mode"
mkdir -p "$dest/maps"
if [[ -z ${MERIDIAN_TOOLS:-} ]]; then
    engine=$(cd -P .meridian && pwd)
    (cd "$engine" && ./scripts/script-kit.sh && cargo build --locked --profile gate -p mc-mappack --bins)
    MERIDIAN_TOOLS="$engine/target/gate"
fi
data="${MERIDIAN_DATA:-$root/.meridian/data}"
build() {
    local project=$1 target=$2
    shift 2
    "$MERIDIAN_TOOLS/mc-bundle-build" build "$root/bundles/$project" "$target" --data "$data" "$@"
    "$MERIDIAN_TOOLS/mc-mapcheck" --data "$data" "$target"
}
build "$mode" "$dest/bundle.mcbndl"
build "$mode" "$out/$mode.mcbndl" --playable "$root/maps/rimehold.mcmap"
cp listing.ron "$dest/"
cp -R "data/arcade/media/$mode/." "$dest/"
cp maps/*.mcmap maps/*.ron "$dest/maps/"
