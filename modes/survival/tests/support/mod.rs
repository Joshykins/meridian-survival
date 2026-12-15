//! What the host tests share: where this crate and its bundle are, the module built
//! from this source, the bundle's files read back, and a small map for the mock
//! world (`world.rs`) whose blueprints are the bundle's.

pub(crate) mod world;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use mc_core::Fx;
use mc_mode::{
    LobbyView, LobbyWidget, Mark, ModeDef, ModeEvent, ModeInput, OptionKind, OptionValues, Panel,
    PanelBlock, PanelGadget, Text, TextArg, UiNode, UiTree, Untrusted,
};
use mc_script_abi::{self as abi, BpRec, SeatRec};
use world::{Anchor, Attr, Bp, Told, World};

/// This crate's directory, found when the test runs: no path is compiled in.
pub(crate) fn manifest_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("run with cargo test"))
}

/// The game tree's root.
pub(crate) fn tree() -> PathBuf {
    manifest_dir().join("../..")
}

pub(crate) fn bundle_dir() -> PathBuf {
    tree().join("bundles/survival")
}

fn read(path: &str) -> String {
    let path = bundle_dir().join(path);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub(crate) fn bundle_file(path: &str) -> String {
    read(path)
}

/// The module, built from this source for the script host: the same command the
/// bundle's script is built with. Nothing built is checked in.
pub(crate) fn wasm() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| {
        let dir = manifest_dir();
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let status = Command::new(cargo)
            .args(["build", "--target", "wasm32-unknown-unknown", "--release"])
            .arg("--manifest-path")
            .arg(dir.join("Cargo.toml"))
            .status()
            .expect("cargo runs");
        assert!(status.success(), "the wasm build failed");
        let target = std::env::var_os("CARGO_TARGET_DIR").map_or(dir.join("target"), PathBuf::from);
        let path = target.join("wasm32-unknown-unknown/release/survival.wasm");
        std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    })
}

/// `mode.ron` with `sounds/bindings.ron` laid in, as a bundle's reader lays it.
pub(crate) fn mode_def() -> ModeDef {
    let mut def = ModeDef::from_ron(&read("mode.ron")).expect("mode.ron is a valid ModeDef");
    assert!(
        def.sounds.bindings.is_empty(),
        "mode.ron's cues are sounds/bindings.ron's"
    );
    def.sounds = ron::from_str(&read("sounds/bindings.ron")).expect("sounds/bindings.ron");
    def.validate_untrusted()
        .expect("the mode with its bindings");
    def
}

pub(crate) fn strings() -> BTreeMap<String, String> {
    ron::from_str(&read("strings/en.ron")).expect("strings/en.ron is a map of strings")
}

/// The quoted words of a line after `after`.
fn quoted(line: &str, after: &str) -> Vec<String> {
    let Some(i) = line.find(after) else {
        return Vec::new();
    };
    line[i + after.len()..]
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// The Progenitor's units in the bundle: each key with its tags.
pub(crate) fn kit_units() -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for line in read("data/factions/progenitor/units/survival.ron").lines() {
        // A unit's own fields sit one level in; its weapons' and parts' are deeper.
        if let Some(key) = line.strip_prefix("        key: ") {
            out.push((key.trim_matches(['"', ',']).to_owned(), Vec::new()));
        } else if line.starts_with("        tags: ") {
            out.last_mut().expect("tags follow a key").1 = quoted(line, "tags: ");
        }
    }
    out
}

/// The base units the bundle's patches tag: each key with its tags.
pub(crate) fn patched_units() -> Vec<(String, Vec<String>)> {
    read("data/patches/survival.ron")
        .lines()
        .filter(|l| l.trim_start().starts_with("(unit: "))
        .map(|l| {
            let key = quoted(l, "(unit: ").swap_remove(0);
            (key, quoted(l, "tags: "))
        })
        .collect()
}

/// The names of the sounds the bundle carries.
pub(crate) fn sound_names() -> BTreeSet<String> {
    read("sounds/sounds.ron")
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.trim_start().strip_prefix('"')?.split_once('"')?;
            rest.trim_start()
                .starts_with(": (")
                .then(|| name.to_owned())
        })
        .collect()
}

const PROGENITOR: u32 = 3;
const ENGINE_SEAT: u32 = 2;

fn kit_bp(id: u32, key: &str, tags: &[String]) -> Bp {
    let has = |t: &str| tags.iter().any(|x| x == t);
    let shaper = tags.iter().any(|t| t.starts_with("survival:shaper_"));
    let radius = match () {
        _ if has("survival:engine") => 200,
        _ if has("survival:platform_great") || has("survival:slip_great") => 96,
        _ if has("survival:platform") || has("survival:slip") => 48,
        _ if has("survival:pylon") => 14,
        _ => 30,
    };
    let mut flags = abi::bp::STRUCTURE;
    if shaper {
        flags |= abi::bp::GROWS;
    }
    if has("survival:silo") {
        flags |= abi::bp::LAUNCHER;
    }
    if has("survival:slip") || has("survival:slip_great") {
        flags |= abi::bp::NAVAL;
    }
    Bp {
        rec: BpRec {
            id,
            flags,
            faction: PROGENITOR,
            tier: 5,
            hp_max: Fx::from_int(20_000).raw(),
            hull_radius: Fx::from_int(radius).raw(),
            levels: if shaper { 20 } else { 0 },
            ..BpRec::default()
        },
        key: key.to_owned(),
        tags: tags.to_vec(),
    }
}

/// A base unit the bundle tags, with made-up figures: its tier is its key's, and
/// one in five flies and one in eleven sails.
fn base_bp(id: u32, n: usize, key: &str, tags: &[String]) -> Bp {
    let has = |t: &str| tags.iter().any(|x| x == t);
    let tier = (1..=5u32)
        .find(|t| key.contains(&format!("_t{t}_")))
        .unwrap_or(1);
    let faction = ["aster", "regency", "edict"]
        .iter()
        .position(|f| key.starts_with(f))
        .unwrap_or(0) as u32;
    let damper = has("survival:damper");
    let flags = match () {
        _ if damper => abi::bp::STRUCTURE,
        _ if has("survival:fleet") || n % 5 == 1 => abi::bp::AIR,
        _ if n % 11 == 7 => abi::bp::NAVAL,
        _ => 0,
    };
    Bp {
        rec: BpRec {
            id,
            flags,
            faction,
            tier,
            hp_max: Fx::from_int(400 * tier as i32).raw(),
            cost_materials: Fx::from_int(40 * 4i32.pow(tier - 1) + (n % 7) as i32 * 5).raw(),
            hull_radius: Fx::from_int(3 + 3 * tier as i32).raw(),
            speed: if damper { 0 } else { Fx::from_int(4).raw() },
            ..BpRec::default()
        },
        key: key.to_owned(),
        tags: tags.to_vec(),
    }
}

fn point(name: &str, tag: &str, at: (i32, i32), attrs: &[(&str, Attr)]) -> Anchor {
    Anchor {
        name: name.to_owned(),
        tag: tag.to_owned(),
        kind: abi::anchor::POINT,
        points: vec![at],
        attrs: attrs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect(),
        ..Anchor::default()
    }
}

fn route(name: &str, tag: &str, points: &[(i32, i32)], domain: Option<&str>) -> Anchor {
    Anchor {
        name: name.to_owned(),
        tag: tag.to_owned(),
        kind: abi::anchor::ROUTE,
        points: points.to_vec(),
        attrs: domain
            .iter()
            .map(|d| ("domain".to_owned(), Attr::Word((*d).to_owned())))
            .collect(),
        ..Anchor::default()
    }
}

fn word(w: &str) -> Attr {
    Attr::Word(w.to_owned())
}

/// A facility in the middle of the map, the defenders to its south and the sea to
/// its east, laid out with the anchors `mc-map` writes for a Survival map.
fn anchors() -> Vec<Anchor> {
    let mut out = vec![Anchor {
        z: 300,
        ..point("survival.engine", "survival.engine", (4000, 4000), &[])
    }];
    let south = 0xC000;
    for (n, (x, y, domain)) in [
        (3800, 3700, "Land"),
        (4000, 3700, "Land"),
        (4200, 3700, "Land"),
        (4000, 4300, "Air"),
        (6700, 4000, "Naval"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut attrs = vec![("domain", word(domain))];
        if n == 0 {
            attrs.push(("max_radius", Attr::Fx(Fx::from_int(120).raw())));
        }
        out.push(Anchor {
            facing: south,
            ..point(&format!("survival.bay.{n}"), "survival.bay", (x, y), &attrs)
        });
    }
    out.push(route(
        "South Road",
        "survival.front",
        &[(4000, 3400), (4000, 2000), (4000, 800)],
        Some("Land"),
    ));
    out.push(route(
        "Sky Lane",
        "survival.front",
        &[(4000, 3400), (4000, 800)],
        Some("Air"),
    ));
    out.push(route(
        "East Channel",
        "survival.front",
        &[(6800, 3600), (6800, 800)],
        Some("Naval"),
    ));
    let path = "survival.site_path:North Yard";
    out.push(route(
        path,
        "survival.site_path",
        &[(3000, 2600), (3600, 800)],
        None,
    ));
    out.push(point(
        "North Yard",
        "survival.site",
        (3000, 3000),
        &[
            ("kind", word("Printer")),
            ("domain", word("Land")),
            ("room", Attr::Fx(Fx::from_int(420).raw())),
            ("path", Attr::Ref(path.to_owned())),
        ],
    ));
    for (name, at, kind, domain) in [
        ("West Yard", (2200, 4000), "Printer", "Land"),
        ("East Reach", (5200, 3000), "Auxiliary", "Land"),
        ("Fleet Yard", (3000, 5200), "Fleet", "Land"),
        ("High Ground", (5200, 5200), "Artillery", "Land"),
        ("Far Ground", (2200, 5600), "Nuke", "Land"),
        ("Deep Slip", (7200, 4600), "Printer", "Naval"),
    ] {
        let attrs = [("kind", word(kind)), ("domain", word(domain))];
        out.push(point(name, "survival.site", at, &attrs));
    }
    out
}

/// A match about to start: two defenders with a commander and a few buildings
/// each, the facility's hidden seat with its engine placed, and the bundle's
/// blueprints. With `facility` false the map carries no Survival anchors at all.
pub(crate) fn match_world(facility: bool) -> World {
    let mut bps = Vec::new();
    for (key, tags) in kit_units() {
        bps.push(kit_bp(bps.len() as u32, &key, &tags));
    }
    for (n, (key, tags)) in patched_units().iter().enumerate() {
        bps.push(base_bp(bps.len() as u32, n, key, tags));
    }
    let own = |id: u32, key: &str, flags: u32, speed: i32| Bp {
        rec: BpRec {
            id,
            flags,
            tier: 1,
            hp_max: Fx::from_int(30_000).raw(),
            hull_radius: Fx::from_int(12).raw(),
            speed: Fx::from_int(speed).raw(),
            ..BpRec::default()
        },
        key: key.to_owned(),
        tags: Vec::new(),
    };
    bps.push(own(bps.len() as u32, "test_commander", abi::bp::BUILDER, 2));
    bps.push(own(bps.len() as u32, "test_depot", abi::bp::STRUCTURE, 0));
    let seat = |seat: u32, team: u32, faction: u32, flags: u32| SeatRec {
        seat,
        team,
        faction,
        flags: flags | abi::seat::ALIVE,
        ..SeatRec::default()
    };
    let mut world = World {
        tick: 0,
        seed: 0x5EED,
        seats: vec![
            seat(0, 0, 0, abi::seat::HUMAN),
            // The built-in AI plays the second defender: it makes for the Shapers.
            seat(1, 0, 1, abi::seat::AI),
            seat(ENGINE_SEAT, 1, PROGENITOR, abi::seat::HIDDEN),
        ],
        bps,
        anchors: if facility { anchors() } else { Vec::new() },
        units: BTreeMap::new(),
        next: 1,
        told: Told::default(),
    };
    let commander = world.bp_keyed("test_commander");
    let depot = world.bp_keyed("test_depot");
    world.place(commander, 0, 3900, 700);
    world.place(commander, 1, 4100, 700);
    for (seat, x, y) in [
        (0, 3700, 900),
        (0, 3760, 940),
        (0, 3820, 900),
        (1, 4300, 900),
    ] {
        world.place(depot, seat, x, y);
    }
    if facility {
        let engine = world.bp_tagged("survival:engine")[0];
        world.place(engine, ENGINE_SEAT, 4000, 4000);
    }
    world.told = Told::default();
    world
}

/// What the lobby hands the mode: the schema's defaults with `set` over them.
pub(crate) fn input(def: &ModeDef, set: &[(&str, i64)]) -> ModeInput {
    let mut values = def.options.defaults();
    for (k, v) in set {
        values.0.insert((*k).to_owned(), *v);
    }
    ModeInput {
        values,
        players: 2,
        map: "test".to_owned(),
    }
}

/// The values the schema's defaults give: every option has one it accepts.
pub(crate) fn defaults(def: &ModeDef) -> OptionValues {
    def.options
        .resolve(&def.options.defaults())
        .expect("the defaults are values the schema takes")
}

/// Every text key something names, so the tests can hold them to the bundle's
/// strings.
#[derive(Default)]
pub(crate) struct Keys(pub BTreeSet<String>);

impl Keys {
    pub(crate) fn text(&mut self, t: &Text) {
        self.0.insert(t.key.clone());
        for arg in &t.args {
            if let TextArg::Key(k) = arg {
                self.0.insert(k.clone());
            }
        }
    }

    pub(crate) fn texts<'a>(&mut self, texts: impl IntoIterator<Item = &'a Text>) {
        texts.into_iter().for_each(|t| self.text(t));
    }

    pub(crate) fn def(&mut self, def: &ModeDef) {
        self.text(&def.name);
        self.texts(&def.blurb);
        for o in &def.options.options {
            self.text(&o.label);
            self.texts(&o.help);
            match &o.kind {
                OptionKind::Choice { choices } => self.texts(choices.iter().map(|c| &c.label)),
                OptionKind::Mask { bits } => self.texts(bits),
                OptionKind::Steps { .. } | OptionKind::Toggle | OptionKind::Range { .. } => {}
            }
        }
        self.texts(def.presets.iter().map(|p| &p.label));
        self.texts(def.seats.hidden.iter().map(|h| &h.label));
        self.texts(def.chart.iter().filter_map(|c| c.label.as_ref()));
    }

    pub(crate) fn lobby(&mut self, view: &LobbyView) {
        for w in &view.widgets {
            match w {
                LobbyWidget::Heading(t) => self.text(t),
                LobbyWidget::Stat { label, .. } => self.text(label),
                LobbyWidget::Note { text, .. } => self.text(text),
                LobbyWidget::Plot {
                    title,
                    bars,
                    legend,
                    summary,
                    ..
                } => {
                    self.text(title);
                    for (lt, _) in legend {
                        self.text(lt);
                    }
                    if let Some(s) = summary {
                        self.text(s);
                    }
                    for b in bars {
                        if let Some(bl) = &b.band_label {
                            self.text(bl);
                        }
                        if let Some(xl) = &b.x_label {
                            self.text(xl);
                        }
                        if let Some(d) = &b.detail {
                            self.text(d);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn ui(&mut self, tree: &UiTree) {
        for card in &tree.cards {
            self.text(&card.title);
            self.texts(card.chips.iter().map(|c| &c.text));
            for node in &card.nodes {
                match node {
                    UiNode::Text { text, .. } => self.text(text),
                    UiNode::Value { label, .. }
                    | UiNode::Bar { label, .. }
                    | UiNode::Timer { label, .. }
                    | UiNode::Button { label, .. } => self.text(label),
                    UiNode::Hero {
                        label,
                        value,
                        sub,
                        right_label,
                        right_value,
                        ..
                    } => {
                        self.text(label);
                        self.text(value);
                        if let Some(s) = sub {
                            self.text(s);
                        }
                        self.text(right_label);
                        if let Some(rv) = right_value {
                            self.text(rv);
                        }
                    }
                    UiNode::Section { title, right, .. } => {
                        self.text(title);
                        if let Some(r) = right {
                            self.text(r);
                        }
                    }
                    UiNode::Tally {
                        right_top,
                        right_bottom,
                        ..
                    } => {
                        if let Some(t) = right_top {
                            self.text(t);
                        }
                        if let Some(b) = right_bottom {
                            self.text(b);
                        }
                    }
                    UiNode::Objective {
                        title, subtitle, ..
                    } => {
                        self.text(title);
                        self.text(subtitle);
                    }
                    _ => {}
                }
            }
        }
    }

    pub(crate) fn marks(&mut self, marks: &[Mark]) {
        self.texts(marks.iter().filter_map(|m| m.label.as_ref()));
    }

    pub(crate) fn event(&mut self, event: &ModeEvent) {
        match event {
            ModeEvent::Banner { text, subtitle, .. } => {
                self.text(text);
                if let Some(s) = subtitle {
                    self.text(s);
                }
            }
            ModeEvent::Toast { text, .. } => self.text(text),
            _ => {}
        }
    }

    pub(crate) fn panel(&mut self, panel: &Panel) {
        self.text(&panel.title);
        if let Some(sub) = &panel.subtitle {
            self.text(sub);
        }
        for block in &panel.blocks {
            match block {
                PanelBlock::Rows(rows) => {
                    for r in rows {
                        self.text(&r.label);
                        if let Some(d) = &r.delta {
                            self.text(d);
                        }
                    }
                }
                PanelBlock::Gadget(
                    PanelGadget::Bar { label, .. }
                    | PanelGadget::Timer { label, .. }
                    | PanelGadget::Charge { label, .. }
                    | PanelGadget::Slots { label, .. },
                ) => self.text(label),
                PanelBlock::Ring(r) => self.text(&r.label),
                PanelBlock::Text(t) => self.text(t),
                PanelBlock::Section { title, .. } => self.text(title),
                PanelBlock::Gadget(PanelGadget::Stages { .. }) => {}
            }
        }
    }

    /// The keys the bundle's strings do not have.
    pub(crate) fn missing(&self, strings: &BTreeMap<String, String>) -> Vec<&String> {
        self.0
            .iter()
            .filter(|k| !strings.contains_key(*k))
            .collect()
    }
}
