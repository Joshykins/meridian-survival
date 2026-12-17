# Survival

An official [Meridian Conflict](https://meridianconflict.com/) Arcade game. Defend your base against formations printed by a Precursor facility. Reclaim wrecks to finance the next defense and destroy Shapers before they gain ground.

## Try a change

Open **Arcade → Installed** and choose the Survival map Rimehold. Try a new wave interval or intensity in the lobby. The [map](maps) includes the terrain and all placed anchors. The module in this repo provides the rules, models and faction that maps can share.

* [Mode options](bundles/survival/mode.ron) define the lobby presets and required map anchors.
* [Wave rules](bundles/survival/scripts/rules.mc) govern timing, while [planning](bundles/survival/scripts/plan.mc) chooses formations.
* [Faction data](bundles/survival/data/factions/progenitor) and [model assets](bundles/survival/meshes) define the facility and its units.
* [Host tests](modes/survival/tests/host.rs) run the WebAssembly guest against a mock world.

For a game using the canvas API, see [Overdrive](https://github.com/Joshykins/meridian-overdrive).

## Play or remix

Download the [complete Arcade package](playable/survival.mcbndl) for a Meridian client with Game API v1. It includes [rimehold](maps/rimehold.mcmap), the compiled game script and the script sources and assets. The [terrain generator](maps/source) is included for reference.

To remix the game, open **rimehold** in the map editor. In **Bundle → Overview**, enter the downloaded package path and choose **Open**. The editor copies its game onto the active terrain and gives it a separate ID. Choose a new folder to save your work. Use the designer to add rules or HUD elements, then playtest before publishing. These steps need no compiler.

## Build from source

Edit the [game scripts](bundles/survival/scripts/main.mc), mode data and assets in the project folder. The builder uses the Meridian script API (see `docs/SCRIPT_API.md` in the engine checkout) and a shared compiler kit. The historical Rust game and terrain sources remain available for reference. The release build uses the baked map and does not compile the historical sources.

A compatible Meridian checkout supplies the tools and base data. With prepared tools, set `MERIDIAN_TOOLS` to the binaries directory, `MERIDIAN_DATA` to the base data folder and `MERIDIAN_SCRIPT_SDK` to the directory containing `libmc_script_kit.rlib`. Set `MERIDIAN_OUTPUT` to change the output directory.

From the repository root on Linux, macOS or WSL, use Bash and Rustup with the toolchain pinned in [rust-toolchain.toml](rust-toolchain.toml). Replace the path below with the absolute path to your developer checkout.

```sh
ln -s /path/to/meridian .meridian
rustup target add wasm32-unknown-unknown
./build.sh
cargo test --manifest-path modes/survival/Cargo.toml --test host
```

The ignored local link supplies the SDK and game data. If you already have compatible native packaging tools, set `MERIDIAN_TOOLS` to the absolute directory containing `mc-bundle-build` and `mc-mapcheck` to reuse them. The build compiles the scripts, loads the compressed model asset, packs the module and validates it against the base data. It writes the full map to `target/survival.mcbndl` and the module to `target/official/survival/bundle.mcbndl` and leaves the installed game unchanged.

To edit the complete game, open the checked package from `target/` in **Test Range → Bundle → Overview**. To install the local distribution with its maps, [listing](listing.ron) and media, run `./.meridian/scripts/official-bundles.sh "$PWD/target/official/survival"`. To select the output directory for one launch, use the developer override.

```sh
MERIDIAN_OFFICIAL_BUNDLES="$PWD/target/official" ./.meridian/play.sh
```

When launching Windows from WSL, first run `export WSLENV="MERIDIAN_OFFICIAL_BUNDLES/p${WSLENV:+:$WSLENV}"` so Windows receives the converted path. The override selects the entire official bundle directory. Launch without it to return to the shipped versions.

## Stack changes on Survival

[Veterans](bundles/veterans) patches the facility’s vision and radar. [Night Watch](bundles/nightwatch) inherits that change, increases vision again, scales the model and lowers one sound cue. Its four source files leave upstream data intact. After preparing the tools, build the playable variant with

```sh
.meridian/target/gate/mc-bundle-build build bundles/nightwatch target/nightwatch.mcbndl --data .meridian/data --playable maps/rimehold.mcmap
```

The effective values are 1200 vision and 3300 radar. Edit only the radar value in Veterans and rebuild to see it flow through. The host test in the build instructions compiles the typed game directly.
