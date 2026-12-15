//! Survival under the game's own script host: the module built from this source is
//! validated as the game validates a bundle's script, the bundle's files are held
//! to each other and to the script, and a match is played against a mock world
//! (`support/world.rs`) through a snapshot and a restore.
//!
//! `cargo test --manifest-path modes/survival/Cargo.toml` runs it; the first test
//! to need the module builds it for wasm32-unknown-unknown (the target must be
//! installed: `rustup target add wasm32-unknown-unknown`).

mod support;

use std::collections::BTreeSet;

use mc_mode::{
    CheckReport, LobbyView, Mark, ModeEvent, ModeIcon, Panel, TeamRule, UiTree, Untrusted, LIMITS,
};
use mc_script::limits::FUEL_TICK;
use mc_script::{check_module, ScriptEngine, ScriptInstance, ScriptModule};
use mc_script_abi::{self as abi, view, Hostcall};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use support::world::World;
use support::{input, match_world, Keys};

fn decode<T: DeserializeOwned + Untrusted>(bytes: &[u8]) -> T {
    mc_mode::decode_untrusted(bytes, LIMITS.reply).expect("a reply the game accepts")
}

fn load() -> (ScriptEngine, ScriptModule) {
    let engine = ScriptEngine::new();
    let module = engine.load(support::wasm()).expect("the module loads");
    (engine, module)
}

#[test]
fn the_module_is_one_the_game_runs() {
    let wasm = support::wasm();
    // Float opcodes, an import the ABI does not have, a missing export or a bad
    // signature all fail here, as they would when the game loads the bundle.
    let info = check_module(wasm).expect("the module passes the script validator");
    assert!(info.has_check && info.has_lobby && info.has_inspect);
    assert!(
        info.globals.iter().any(|g| g.name == "__stack_pointer"),
        "build.rs exports the stack pointer for snapshots: {:?}",
        info.globals
    );
    // The commit hook refuses files over 5 MB; a bundle's script is far under it.
    assert!(wasm.len() < 1 << 20, "{} bytes", wasm.len());
    println!(
        "survival.wasm: {} bytes, {} functions, {} pages, {} imports",
        wasm.len(),
        info.functions,
        info.pages,
        info.imports.len()
    );
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
enum ModuleKind {
    Mod,
    Map,
}

/// `module.ron`, as mc-mappack's workspace reads a module's (`ModuleManifest`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Module {
    kind: ModuleKind,
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    dependencies: Vec<(String, String)>,
}

fn module(dir: &str) -> Module {
    let path = support::tree().join("bundles").join(dir).join("module.ron");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    ron::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn the_bundle_names_its_module_and_what_it_needs() {
    let survival = module("survival");
    assert_eq!(survival.kind, ModuleKind::Mod);
    assert_ne!(survival.kind, ModuleKind::Map);
    assert_eq!(survival.id, "survival");
    assert!(!survival.name.is_empty());
    assert_eq!(
        survival.version.split('.').count(),
        3,
        "{}",
        survival.version
    );
    // The base is under every module and never named: its units and its Precursor
    // props are all the bundle builds on.
    assert!(
        survival.dependencies.is_empty(),
        "{:?}",
        survival.dependencies
    );
}

#[test]
fn mode_ron_is_the_mode_the_script_plays() {
    let def = support::mode_def();
    def.validate_untrusted().unwrap();
    assert_eq!(def.id, "survival");
    assert_eq!(def.engine.abi, abi::ABI_VERSION);
    assert!(matches!(def.icon, ModeIcon::Glyph(_)));
    // Every player defends on one team; the facility's is the one hidden seat, on
    // the other, and its faction is the bundle's.
    assert_eq!(def.seats.teams, TeamRule::Coop);
    let [engine] = def.seats.hidden.as_slice() else {
        panic!("one hidden seat");
    };
    assert_eq!((engine.key.as_str(), engine.team), ("engine", 1));
    let faction = support::bundle_file("data/factions/progenitor/faction.ron");
    assert!(faction
        .to_ascii_lowercase()
        .contains(&format!("key: \"{}\"", engine.faction)));
    // The options are the ones `SurvivalRules::from_values` reads, at its defaults.
    let defaults = support::defaults(&def);
    let want = [
        ("fronts", 7),
        ("grace", 240),
        ("intensity", 1000),
        ("interval", 150),
        ("rounds", 15),
        ("shapers", 2),
        ("tier_cap", 3),
    ];
    let have: Vec<(&str, i64)> = defaults.0.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    assert_eq!(have, want);
    assert!(def
        .presets
        .iter()
        .any(|p| p.key == "endless" && p.values.0["rounds"] == 0));
    // The anchors `layout.rs` reads, and the chart draws only tags the schema has.
    let tags: BTreeSet<&str> = def.anchors.rules.iter().map(|r| r.tag.as_str()).collect();
    for tag in [
        "survival.engine",
        "survival.bay",
        "survival.front",
        "survival.site",
    ] {
        assert!(tags.contains(tag), "{tag}");
    }
    assert!(def.chart.iter().all(|c| tags.contains(c.tag.as_str())));
    // The beams in the order `marks::beam` numbers them; the effects the brief of
    // the mode names, and the ones the script emits.
    let beams: Vec<&str> = def.beams.entries.iter().map(|b| b.key.as_str()).collect();
    assert_eq!(beams, ["ray", "print"]);
    let recipes: BTreeSet<&str> = def.recipes.iter().map(|r| r.key.as_str()).collect();
    for recipe in [
        "lance",
        "warp_in",
        "warp_cancel",
        "fleet_arrival",
        "warhead",
    ] {
        assert!(recipes.contains(recipe), "{recipe}");
    }
    // Every text it names is in the bundle's strings.
    let mut keys = Keys::default();
    keys.def(&def);
    assert_eq!(keys.missing(&support::strings()), Vec::<&String>::new());
}

#[test]
fn the_cues_play_sounds_the_bundle_carries() {
    let def = support::mode_def();
    assert!(!def.sounds.bindings.is_empty());
    let sounds = support::sound_names();
    for b in &def.sounds.bindings {
        assert!(sounds.contains(&b.sound), "no sound {}", b.sound);
    }
}

#[test]
fn the_bundle_tags_what_the_script_looks_for() {
    let kit = support::kit_units();
    for tag in [
        "survival:engine",
        "survival:shaper_printer",
        "survival:shaper_seedcaster",
        "survival:shaper_unmaker",
        "survival:shaper_gatewright",
        "survival:platform",
        "survival:platform_great",
        "survival:slip",
        "survival:slip_great",
        "survival:pylon",
        "survival:silo",
    ] {
        let carriers = kit.iter().filter(|(_, tags)| tags.iter().any(|t| t == tag));
        assert_eq!(carriers.count(), 1, "{tag}");
    }
    assert!(kit.iter().all(|(_, tags)| tags.len() == 1));
    let patched = support::patched_units();
    let count = |tag: &str| {
        patched
            .iter()
            .filter(|(_, tags)| tags.iter().any(|t| t == tag))
            .count()
    };
    assert!(count("survival:wave") >= 50);
    assert!(count("survival:heavy") >= 10);
    assert!(count("survival:fleet") >= 10);
    assert_eq!(count("survival:damper"), 3);
    let keys: BTreeSet<&str> = patched.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys.len(), patched.len(), "a unit patched twice");
}

/// The bundle's blueprints compiled as the game compiles an overlay: the
/// Progenitor as a faction of the bundle's own, over the base data without it
/// (the base still carries its copy until the engine loads this bundle), and the
/// tags patched onto the base units.
#[cfg(unix)]
#[test]
fn the_bundle_compiles_over_the_base_data() {
    use mc_data::overlay::{BaseData, Overlay};
    let data = support::tree().join(".meridian/data");
    let scratch = std::env::temp_dir().join(format!("survival-bundle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(scratch.join("factions")).unwrap();
    let link = |from: &std::path::Path, to: &std::path::Path| {
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            if name != "factions" && name != "progenitor" {
                std::os::unix::fs::symlink(entry.path(), to.join(name)).unwrap();
            }
        }
    };
    link(&data, &scratch);
    link(&data.join("factions"), &scratch.join("factions"));
    let base = BaseData::load(&scratch);
    std::fs::remove_dir_all(&scratch).unwrap();
    let base = base.expect("the base data loads without the Progenitor");

    let file = |path: &str| support::bundle_file(path).into_bytes();
    let mut overlay = Overlay::new();
    overlay
        .add_faction(&file("data/factions/progenitor/faction.ron"))
        .unwrap();
    overlay
        .add_units(
            "Progenitor",
            &file("data/factions/progenitor/units/survival.ron"),
        )
        .unwrap();
    overlay
        .add_patches(&file("data/patches/survival.ron"))
        .unwrap();
    let blueprints = base
        .with_overlay(&overlay)
        .expect("the bundle compiles over the base");

    let tagged = |tag: &str| blueprints.tagged(tag).count();
    for (key, tags) in support::kit_units() {
        assert_eq!(tagged(&tags[0]), 1, "{key}");
    }
    let patched = support::patched_units();
    for tag in [
        "survival:wave",
        "survival:heavy",
        "survival:fleet",
        "survival:damper",
    ] {
        let want = patched
            .iter()
            .filter(|(_, t)| t.iter().any(|x| x == tag))
            .count();
        assert!(tagged(tag) >= want, "{tag}: {} of {want}", tagged(tag));
    }
}

#[test]
fn a_map_with_no_facility_is_refused() {
    let def = support::mode_def();
    let (engine, module) = load();
    let bytes = mc_mode::encode(&input(&def, &[])).unwrap();
    let mut script = ScriptInstance::new(&engine, &module, match_world(false)).unwrap();
    let report: CheckReport = decode(&script.check(&bytes).unwrap());
    let problems: Vec<&str> = report.problems.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(problems, ["survival.check.no_engine"]);
    assert!(
        script.init(&bytes).is_err(),
        "a match with no engine starts"
    );
}

/// The beams channel: a `Vec<(u32, u32, u32)>` as `mc_mode::encode` writes one, a
/// count in eight bytes and three little-endian words a beam.
fn beams(bytes: &[u8]) -> Vec<(u32, u32, u32)> {
    let (count, rest) = bytes.split_at(8);
    let count = u64::from_le_bytes(count.try_into().unwrap()) as usize;
    assert_eq!(rest.len(), count * 12);
    let word = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
    rest.as_chunks::<12>()
        .0
        .iter()
        .map(|c| (word(&c[..4]), word(&c[4..8]), word(&c[8..])))
        .collect()
}

/// What a run showed and said, held to the bundle: every reply decodes as the game
/// decodes it, and every text, cue and effect it names is one the bundle has.
fn held_to_the_bundle(world: &World, keys: &mut Keys) {
    let def = support::mode_def();
    let cues: BTreeSet<&str> = def
        .sounds
        .bindings
        .iter()
        .map(|b| b.event.as_str())
        .collect();
    let recipes: BTreeSet<&str> = def.recipes.iter().map(|r| r.key.as_str()).collect();
    for event in &world.told.events {
        keys.event(event);
        match event {
            ModeEvent::Cue { event, .. } => assert!(cues.contains(event.as_str()), "cue {event}"),
            ModeEvent::Vfx { recipe, .. } => {
                assert!(recipes.contains(recipe.as_str()), "recipe {recipe}");
            }
            _ => {}
        }
    }
    let ui: UiTree = decode(&world.told.views[&view::UI_TREE]);
    assert_eq!(ui.cards.len(), 1);
    keys.ui(&ui);
    let marks: Vec<Mark> = decode(&world.told.views[&view::MARKS]);
    assert!(!marks.is_empty(), "the facility's heart is always marked");
    keys.marks(&marks);
    for (from, to, look) in beams(&world.told.views[&view::BEAMS]) {
        assert!(
            (look as usize) < def.beams.entries.len(),
            "beam look {look}"
        );
        assert!(world.units.contains_key(&from) && world.units.contains_key(&to));
    }
    assert_eq!(keys.missing(&support::strings()), Vec::<&String>::new());
}

/// Ticks `script` from the world's tick to `until`, stepping the world between
/// ticks; the most fuel one tick spent.
fn run(script: &mut ScriptInstance<World>, until: u32) -> u64 {
    let mut most = 0;
    while script.backend().tick < i64::from(until) {
        script.backend_mut().step();
        let tick = script.backend().tick as u32;
        let fuel = script
            .tick(tick, FUEL_TICK)
            .unwrap_or_else(|e| panic!("tick {tick}: {e:?}"));
        most = most.max(fuel);
    }
    most
}

const SNAPSHOT_AT: u32 = 200;
const PLAYED_TO: u32 = 3000;

#[test]
fn survival_plays_a_match_under_the_script_host() {
    let def = support::mode_def();
    let (engine, module) = load();
    // A quick match: the first round after three seconds, four between rounds, the
    // Shapers frequent and every tier open, so 300 seconds reach every system.
    let set = [
        ("grace", 3),
        ("interval", 4),
        ("rounds", 0),
        ("tier_cap", 5),
        ("shapers", 3),
    ];
    let bytes = mc_mode::encode(&input(&def, &set)).unwrap();
    let mut keys = Keys::default();

    let mut script = ScriptInstance::new(&engine, &module, match_world(true)).unwrap();
    let report: CheckReport = decode(&script.check(&bytes).unwrap());
    assert_eq!(report.problems, Vec::new(), "the map hosts the mode");
    let lobby: LobbyView = decode(&script.lobby(&bytes).unwrap());
    assert!(
        lobby
            .widgets
            .iter()
            .any(|w| matches!(w, mc_mode::LobbyWidget::Plot { bars, .. } if bars.len() >= 10)),
        "expected a rich forecast plot in lobby: {lobby:?}"
    );
    keys.lobby(&lobby);
    // Checking and forecasting change nothing in the world.
    assert_eq!(script.backend().units, match_world(true).units);

    script.init(&bytes).expect("mc_init");
    assert_ne!(script.backend().seats[2].flags & abi::seat::SCRIPTED, 0);
    let before = run(&mut script, SNAPSHOT_AT);
    assert!(
        script
            .backend()
            .told
            .spawned
            .get(&2)
            .is_some_and(|n| *n > 0),
        "nothing printed"
    );

    // A snapshot restored against the same world carries on tick for tick.
    let image = script.snapshot();
    let twin_world = script.backend().clone();
    let mut twin = ScriptInstance::restore(&engine, &module, twin_world, &image).unwrap();
    assert_eq!(
        twin.digest(u64::from(SNAPSHOT_AT)),
        script.digest(u64::from(SNAPSHOT_AT))
    );
    let after = run(&mut script, PLAYED_TO);
    run(&mut twin, PLAYED_TO);
    assert_eq!(
        twin.digest(u64::from(PLAYED_TO)),
        script.digest(u64::from(PLAYED_TO))
    );
    assert_eq!(twin.backend(), script.backend());

    let world = script.backend();
    held_to_the_bundle(world, &mut keys);
    // The rounds came, Shapers rose and grew, and the auxiliary Shapers worked.
    assert!(world.told.vars["mode.round"] >= 8, "{:?}", world.told.vars);
    let called = |call: Hostcall| world.told.calls.get(&call).copied().unwrap_or(0);
    let never: Vec<Hostcall> = [
        Hostcall::UnitSpawn,
        Hostcall::UnitRemove,
        Hostcall::UnitProgress,
        Hostcall::UnitComplete,
        Hostcall::UnitSetLevel,
        Hostcall::FormationPlaces,
        Hostcall::OrderAttackMove,
        Hostcall::OrderNuke,
        Hostcall::OrderWarp,
        Hostcall::FootSet,
        Hostcall::RevealSet,
        Hostcall::SeatSetObjective,
        Hostcall::SetObjectiveUnits,
        Hostcall::ViewUnitParam,
        Hostcall::EmitEvent,
        Hostcall::AreaCrush,
        Hostcall::UnitShieldFeed,
    ]
    .into_iter()
    .filter(|&call| called(call) == 0)
    .collect();
    assert_eq!(never, Vec::new(), "never called");
    assert_eq!(called(Hostcall::SeatDefeat), 0);
    let shapers: Vec<u32> = [
        "survival:shaper_printer",
        "survival:shaper_seedcaster",
        "survival:shaper_unmaker",
        "survival:shaper_gatewright",
    ]
    .iter()
    .flat_map(|tag| world.bp_tagged(tag))
    .collect();
    let standing: Vec<_> = world
        .units
        .values()
        .filter(|u| shapers.contains(&u.rec.bp) && u.rec.flags & abi::unit::BUILT != 0)
        .collect();
    let kinds: BTreeSet<u32> = standing.iter().map(|u| u.rec.bp).collect();
    assert_eq!(kinds.len(), 4, "every kind of Shaper stands");
    assert!(standing.iter().any(|u| u.rec.level > 1), "no Shaper grew");

    // The inspector describes every Shaper, and nothing else.
    for shaper in &standing {
        let panel = script
            .inspect(world.clone(), shaper.rec.id)
            .expect("mc_inspect");
        let panel: Panel = decode(&panel);
        assert!(panel.blocks.len() >= 3);
        keys.panel(&panel);
    }
    let commander = world.bp_keyed("test_commander");
    let other = world
        .units
        .values()
        .find(|u| u.rec.bp == commander)
        .unwrap();
    assert!(script.inspect(world.clone(), other.rec.id).is_err());
    assert_eq!(keys.missing(&support::strings()), Vec::<&String>::new());
    // No tick comes near the budget the game stops a script at.
    let most = before.max(after);
    assert!(
        most < FUEL_TICK / 3,
        "a tick spent {most} of {FUEL_TICK} fuel"
    );
    println!(
        "{PLAYED_TO} ticks: round {}, {} units spawned, {} events, most fuel in a tick {most} of {FUEL_TICK}",
        world.told.vars["mode.round"],
        world.told.spawned[&2],
        world.told.events.len(),
    );
}

/// The numbers of `Phase` the mission variable `mode.phase` carries.
const PHASE_FINAL: i64 = 3;
const PHASE_WON: i64 = 4;

#[test]
fn the_last_round_beaten_wins_and_every_defender_out_loses() {
    let def = support::mode_def();
    let (engine, module) = load();
    let set = [("grace", 2), ("interval", 2), ("rounds", 1), ("shapers", 0)];
    let bytes = mc_mode::encode(&input(&def, &set)).unwrap();
    let ended = |world: &World| {
        world.told.events.iter().find_map(|e| match e {
            ModeEvent::Victory { seats } => Some((true, *seats)),
            ModeEvent::Defeat { seats } => Some((false, *seats)),
            _ => None,
        })
    };

    // The one round is printed and sent; nothing ends while any of it lives.
    let mut script = ScriptInstance::new(&engine, &module, match_world(true)).unwrap();
    script.init(&bytes).unwrap();
    let mut tick = 0;
    while script.backend().told.vars["mode.phase"] != PHASE_FINAL {
        tick += 10;
        assert!(tick < 3000, "the round never launched");
        run(&mut script, tick);
    }
    run(&mut script, tick + 50);
    assert_eq!(ended(script.backend()), None);
    // The last round's units are shown to the defenders wherever they go.
    assert!(script.backend().told.calls[&Hostcall::RevealFollow] > 0);
    // The defenders destroy it: they have held out.
    let sent: Vec<u32> = script
        .backend()
        .units
        .values()
        .filter(|u| u.rec.seat == 2 && u.rec.flags & abi::unit::STRUCTURE == 0)
        .map(|u| u.rec.id)
        .collect();
    assert!(!sent.is_empty());
    for id in sent {
        script.backend_mut().units.remove(&id);
    }
    run(&mut script, tick + 60);
    assert_eq!(ended(script.backend()), Some((true, 0b11)));
    assert_eq!(script.backend().told.vars["mode.phase"], PHASE_WON);

    // Every defender out of the match: the facility's side has it.
    let mut script = ScriptInstance::new(&engine, &module, match_world(true)).unwrap();
    script.init(&bytes).unwrap();
    run(&mut script, 10);
    for seat in 0..2 {
        script.backend_mut().seats[seat].flags &= !abi::seat::ALIVE;
    }
    run(&mut script, 20);
    assert_eq!(ended(script.backend()), Some((false, 0b11)));
}
