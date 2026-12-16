//! Survival, the arcade mode (`modes/survival`, built for `wasm32-unknown-unknown`),
//! playing a real match on a real `World` through `mc_script::Match`: Rimehold's
//! anchors from `maps/rimehold.placed.ron`, the
//! Progenitor's faction and units compiled from the bundle over the base data, two
//! defenders and the engine's hidden seat, a Progenitor seat. In 600 ticks the engine prints rounds (each unit
//! keeps its id from site to finished unit), raises a Shaper that then grows, and
//! shows its cards, marks and an inspector's panel; the match hashes the same at 0,
//! 1, 3 and 8 workers, and one snapshotted at tick 150 and restored steps on to tick
//! 300 bit-identically.
//!
//! This test uses a flat surface: every bay and front
//! stands on land, so the test plays the land and air fronts.
//!
//! The module is built by the test, once per run, into `target/mode-survival`; its
//! first build takes about a minute, later ones are incremental.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, OnceLock};

use mc_core::{Fx, FxVec2};
use mc_data::overlay::{BaseData, Overlay};
use mc_data::weather::MapConfig;
use mc_data::Blueprints;
use mc_jobs::Pool;
use mc_map::placed::Placed;
use mc_map::Heightfield;
use mc_mode::{ModeDef, ModeEvent, ModeInput, PanelBlock};
use mc_script::limits::{FUEL_TICK, FUEL_TICK_STALL};
use mc_script::{check_module, Match, ModeConfig};
use mc_script_abi as abi;
use mc_sim::state_hash::SectionHashes;
use mc_sim::tables::Controller;
use mc_sim::world::MapData;
use mc_sim::{MatchConfig, PlayerSetup, SimEvent, World};

const SEED: u64 = 23;
const TICKS: u32 = 600;
const SNAPSHOT_AT: u32 = 150;
const RESTORED_TO: u32 = 300;
/// Rimehold's edge, metres, in 8 m cells.
const MAP_CELLS: u32 = 20_480 / 8;
/// The engine's seat: after the two defenders.
const ENGINE: u8 = 2;

fn tree() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("run by cargo")).join("../..")
}

fn survival_wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| {
        let root = tree();
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map_or_else(|| root.join("target"), PathBuf::from)
            .join("mode-survival");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        // modes/survival's build.rs passes the link arguments the host needs.
        let out = Command::new(cargo)
            .args(["build", "--release", "--target", "wasm32-unknown-unknown"])
            .arg("--manifest-path")
            .arg(root.join("modes/survival/Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("CARGO_BUILD_TARGET")
            .output()
            .expect("cargo runs");
        assert!(
            out.status.success(),
            "building modes/survival failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        std::fs::read(target.join("wasm32-unknown-unknown/release/survival.wasm"))
            .expect("the survival module")
    })
}

fn bundle(path: &str) -> Vec<u8> {
    let path = tree().join("bundles/survival").join(path);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The base units with the bundle's Progenitor and patches laid over them.
fn blueprints() -> Arc<Blueprints> {
    static BLUEPRINTS: OnceLock<Arc<Blueprints>> = OnceLock::new();
    BLUEPRINTS
        .get_or_init(|| {
            let mut overlay = Overlay::new();
            overlay
                .add_faction(&bundle("data/factions/progenitor/faction.ron"))
                .unwrap();
            overlay
                .add_units(
                    "Progenitor",
                    &bundle("data/factions/progenitor/units/survival.ron"),
                )
                .unwrap();
            overlay
                .add_patches(&bundle("data/patches/survival.ron"))
                .unwrap();
            BaseData::load(&tree().join(".meridian/data"))
                .expect("the base data")
                .with_overlay(&overlay)
                .unwrap()
        })
        .clone()
}

/// Rimehold's anchors (`maps/rimehold.placed.ron`), on a map made for Survival.
fn rimehold() -> &'static Placed {
    static PLACED: OnceLock<Placed> = OnceLock::new();
    PLACED.get_or_init(|| {
        let text = std::fs::read_to_string(tree().join("maps/rimehold.placed.ron")).unwrap();
        let placed: Placed = ron::Options::default()
            .with_recursion_limit(64)
            .from_str(&text)
            .expect("the bundle's placed.ron");
        let sidecar = std::fs::read_to_string(tree().join("maps/rimehold.ron")).unwrap();
        let config = MapConfig::parse(&sidecar).unwrap();
        assert_eq!(config.mode.as_deref(), Some("survival"));
        assert!(
            config
                .seat_roles
                .iter()
                .any(|r| r.key.as_deref() == Some("survival.engine")),
            "Rimehold seats the engine"
        );
        assert!(
            placed.point("survival.engine").is_some(),
            "the engine's anchor"
        );
        placed
    })
}

fn mode_def() -> ModeDef {
    ModeDef::from_ron(std::str::from_utf8(&bundle("mode.ron")).unwrap()).unwrap()
}

/// A quick match, quicker than the lobby offers (as the mode's own tests play it):
/// the first round after three seconds, four between rounds, the Shapers frequent
/// and every tier open, on the land and air fronts.
fn input() -> ModeInput {
    let mut values = mode_def().options.defaults();
    for (k, v) in [
        ("grace", 3),
        ("interval", 4),
        ("rounds", 0),
        ("tier_cap", 5),
        ("shapers", 3),
        ("fronts", 0b011),
    ] {
        values.0.insert(k.to_owned(), v);
    }
    ModeInput {
        values,
        players: 2,
        map: "rimehold".into(),
    }
}

fn terrain() -> Heightfield {
    Heightfield::flat(MAP_CELLS, MAP_CELLS, Fx::from_int(40))
}

fn world(workers: usize) -> Box<World> {
    let seat = |name: &str, faction: &str, team, controller, start| PlayerSetup {
        name: name.into(),
        faction: faction.into(),
        ai: Default::default(),
        team,
        controller,
        start,
    };
    // The defenders on the hold, west of the Causeway; the engine's seat at the
    // facility. A civilian seat is the one a mode sees as hidden.
    let map = MapData {
        doodads: Default::default(),
        name: "rimehold".into(),
        content_id: 7,
        ore: Vec::new(),
        starts: vec![
            FxVec2::from_ints(9_600, 10_600),
            FxVec2::from_ints(9_600, 9_800),
            FxVec2::from_ints(17_700, 10_236),
        ],
        props: Vec::new(),
    };
    let config = MatchConfig {
        seed: SEED,
        players: vec![
            seat("you", "Aster", 0, Controller::Human, 0),
            seat("ally", "Aster", 0, Controller::Ai, 1),
            // The mode's own seat plays its own faction, which no player can take.
            seat("engine", "Progenitor", 1, Controller::Civilian, ENGINE),
        ],
        cheats: false,
        fog: true,
        spawn_commanders: true,
    };
    Box::new(
        World::with_terrain(
            terrain(),
            map,
            blueprints(),
            Arc::new(Pool::new(workers)),
            &config,
        )
        .unwrap(),
    )
}

fn cfg() -> ModeConfig {
    ModeConfig::new(input(), rimehold())
}

fn new_match(workers: usize) -> Match {
    Match::new(world(workers), survival_wasm(), cfg(), SEED).unwrap()
}

fn run_to(m: &mut Match, to: u32) -> Vec<SectionHashes> {
    let from = m.world().unwrap().state.tick;
    (from..to).map(|_| m.tick(&[]).unwrap()).collect()
}

/// The engine's units of blueprints tagged `tag` (a prefix), as the script sees them.
fn engine_units(m: &mut Match, tag: &str) -> Vec<abi::UnitRec> {
    let w = m.world_mut().unwrap();
    let bps: BTreeSet<u32> = w
        .blueprints
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.tags.iter().any(|t| t.starts_with(tag)))
        .map(|(i, _)| i as u32)
        .collect();
    let filter = abi::QueryFilter {
        seat_mask: 1 << ENGINE,
        bp: -1,
        ..abi::QueryFilter::default()
    };
    let api = w.mode_api();
    let ids: Vec<u32> = api
        .query(&filter)
        .into_iter()
        .filter(|q| bps.contains(&q.bp))
        .map(|q| q.id)
        .collect();
    ids.into_iter().filter_map(|id| api.unit(id).ok()).collect()
}

fn built(u: &abi::UnitRec) -> bool {
    u.flags & abi::unit::BUILT != 0
}

#[test]
fn survival_plays_a_real_match() {
    let info = check_module(survival_wasm()).expect("the module passes the validator");
    assert!(info.has_check && info.has_lobby && info.has_inspect);
    println!(
        "survival.wasm: {} bytes, {} functions, {} pages",
        survival_wasm().len(),
        info.functions,
        info.pages
    );

    let mut m = new_match(1);
    assert!(m.world().unwrap().state.players[usize::from(ENGINE)].scripted);
    // Units seen as sites, by id, and whether each was later seen finished.
    let mut printing: BTreeSet<u32> = BTreeSet::new();
    let mut printed: BTreeSet<u32> = BTreeSet::new();
    let mut rising: BTreeSet<u32> = BTreeSet::new();
    let mut raised: BTreeSet<u32> = BTreeSet::new();
    let (mut peak, mut total, mut stalls) = (0u64, 0u64, 0u32);
    let mut last = m.script().unwrap().fuel_total();
    let mut cues = 0;
    for _ in 0..TICKS {
        m.tick(&[]).unwrap();
        let spent = m.script().unwrap().fuel_total() - last;
        last += spent;
        peak = peak.max(spent);
        total += spent;
        for e in &m.world().unwrap().events {
            match e {
                SimEvent::Mode(ModeEvent::ScriptStall { .. }) => stalls += 1,
                SimEvent::Mode(ModeEvent::Cue { .. }) => cues += 1,
                _ => {}
            }
        }
        for u in engine_units(&mut m, "survival:wave") {
            if !built(&u) {
                printing.insert(u.id);
            } else if printing.contains(&u.id) {
                printed.insert(u.id);
            }
        }
        for u in engine_units(&mut m, "survival:shaper_") {
            if !built(&u) {
                rising.insert(u.id);
            } else if rising.contains(&u.id) {
                raised.insert(u.id);
            }
        }
    }
    println!(
        "fuel over {TICKS} ticks: peak {peak}, mean {}, total {total}; {stalls} stalls; \
         {} printed of {} seen printing; {} Shapers raised of {} rising",
        total / u64::from(TICKS),
        printed.len(),
        printing.len(),
        raised.len(),
        rising.len()
    );
    assert!(peak < FUEL_TICK / 4, "peak fuel {peak} of {FUEL_TICK}");
    assert!(peak <= FUEL_TICK_STALL && stalls == 0, "{stalls} stalls");
    assert!(cues > 0, "the rounds' and Shapers' cues");
    // Printed in place: the site's id is the finished unit's.
    assert!(!printed.is_empty(), "nothing finished printing");
    assert!(!raised.is_empty(), "no Shaper was raised");

    // The Shaper grows: its height climbs and its level comes from the rules.
    let shaper = *raised.iter().next().unwrap();
    let w = m.world().unwrap();
    let frame = w.mode_frame(Some(0));
    assert!(
        frame
            .staged_units
            .iter()
            .any(|s| s.unit == shaper && s.value > 0),
        "the Shaper's height"
    );
    let grown = m.world_mut().unwrap().mode_api().grown(shaper).unwrap();
    assert!(grown.level >= 1 && grown.levels > 1, "{grown:?}");
    let w = m.world().unwrap();
    let frame = w.mode_frame(Some(0));
    let ui = frame.ui.as_ref().expect("the HUD cards");
    assert!(!ui.cards.is_empty());
    assert!(!frame.marks.is_empty(), "the marks");

    let before = m.hash().unwrap();
    let panel = m.inspect(shaper).expect("the Shaper's panel");
    assert!(!panel.blocks.is_empty());
    assert!(panel
        .blocks
        .iter()
        .any(|b| matches!(b, PanelBlock::Rows(_) | PanelBlock::Ring(_))));
    assert_eq!(m.hash().unwrap(), before, "inspecting changes nothing");
}

#[test]
fn survival_hashes_the_same_at_every_worker_count() {
    let base = run_to(&mut new_match(0), RESTORED_TO);
    for workers in [1, 3, 8] {
        let hashes = run_to(&mut new_match(workers), RESTORED_TO);
        let first = base.iter().zip(&hashes).position(|(a, b)| a != b);
        assert_eq!(
            first, None,
            "desync with {workers} workers at tick {first:?}"
        );
    }
}

#[test]
fn survival_restored_mid_match_steps_on_bit_identically() {
    let mut a = new_match(1);
    run_to(&mut a, SNAPSHOT_AT);
    let bytes = a.snapshot().unwrap();
    println!("snapshot at tick {SNAPSHOT_AT}: {} bytes", bytes.len());
    let mut b = Match::restore(world(1), terrain(), &bytes, Some(survival_wasm()), cfg()).unwrap();
    assert_eq!(b.hash().unwrap(), a.hash().unwrap(), "restored as it was");
    let ahead = run_to(&mut a, RESTORED_TO);
    let restored = run_to(&mut b, RESTORED_TO);
    let first = ahead.iter().zip(&restored).position(|(x, y)| x != y);
    assert_eq!(first, None, "desync after the restore at tick {first:?}");
    assert_eq!(a.hash().unwrap(), b.hash().unwrap());
}
