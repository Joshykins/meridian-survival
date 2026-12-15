# Survival

An official [Meridian Conflict](https://meridianconflict.com/) Arcade game. Defend your base against formations printed by a Precursor facility. Reclaim wrecks to finance the next defense and destroy Shapers before they gain ground.

## Try a change

Open **Arcade → Installed** and choose the Survival map Rimehold. Try a new wave interval or intensity in the lobby. The game supplies the terrain and map anchors. The module in this repo provides the rules, models and faction that maps can share.

* [Mode options](bundles/survival/mode.ron) define the lobby presets and required map anchors.
* [Wave rules](modes/survival/src/rules.rs) govern timing, while [planning](modes/survival/src/plan.rs) chooses formations.
* [Faction data](bundles/survival/data/factions/progenitor) and [model generator](bundles/survival/model_gen) define the facility and its units.
* [Host tests](modes/survival/tests/host.rs) run the WebAssembly guest against a mock world.

For a game using the fixed-step arena, see [Overdrive](https://github.com/Joshykins/meridian-overdrive).

## Build from source

This repository contains the game module. Building it requires access to a compatible **private Meridian developer checkout**, including the mode SDK, host tools and base data. The installed game alone cannot compile this example. The source is available here for study without that checkout.

From the repository root on Linux, macOS or WSL, use Bash and Rustup with the toolchain pinned in [rust-toolchain.toml](rust-toolchain.toml). Replace the path below with the absolute path to your developer checkout.

```sh
ln -s /path/to/meridian .meridian
rustup target add wasm32-unknown-unknown
./build.sh
cargo test --manifest-path modes/survival/Cargo.toml
```

The ignored local link supplies the SDK and game data. The build compiles the script, generates any required meshes, packs the module and validates it against the base data. It writes `target/official/survival/bundle.mcbndl` and leaves the installed game unchanged.

In a developer build, use **Test Range → Bundle → Overview** to open the [module folder](bundles/survival). On **Script**, enter the absolute path to [the crate](modes/survival) and click **Build** to test compilation. To play the checked bundle in a developer build, point the game at the output directory for one launch.

```sh
MERIDIAN_OFFICIAL_BUNDLES="$PWD/target/official" ./.meridian/play.sh
```

When launching Windows from WSL, first run `export WSLENV="MERIDIAN_OFFICIAL_BUNDLES/p${WSLENV:+:$WSLENV}"` so Windows receives the converted path. The override selects the entire official bundle directory. Launch without it to return to the shipped versions.
