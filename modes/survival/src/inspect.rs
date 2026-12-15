//! The unit inspector: what the details card shows of a Shaper, or of a piece of
//! its base, when a player selects it — Lance, Aegis Dome, Strategic Defence,
//! role-specific systems (Replication / Warp Projection / Warhead Launch / Fleet
//! Slipway), and Shaper Base, with live gauges, missile/warhead slots, per-level
//! growth deltas, and 3D ground range-ring focus radii.

use crate::fleet::FleetStage;
use crate::layout::SiteKind;
use crate::rules::{
    arrival_shock, fleet_classes, fleet_gap_ticks, fleet_size, launch_gap_ticks, pylon_feed,
    shaper_batch, shaper_height, shaper_platforms, shaper_pylons, shaper_silos, shaper_tier,
    squad_size, squads_per_volley, volley_ticks, warp_in_ticks, FLEET_LEAD_TICKS,
};
use crate::text::{ints, t};
use crate::warheads::blast_reach;
use crate::world::PieceKind;
use crate::{Hold, Node, Survival, HZ, RAISE_TICKS};
use mc_core::Fx;
use mc_mode_sdk::host;
use mc_mode_sdk::mc_mode::{
    Panel, PanelBlock, PanelGadget, PanelRow, Text, TextArg, UiTone, ValueUnit,
};

fn row(label: &str, value: i64, unit: ValueUnit) -> PanelRow {
    PanelRow {
        label: t(label),
        value,
        unit,
        tone: UiTone::Neutral,
        delta: None,
    }
}

fn row_delta(label: &str, value: i64, unit: ValueUnit, delta: Text) -> PanelRow {
    PanelRow {
        label: t(label),
        value,
        unit,
        tone: UiTone::Neutral,
        delta: Some(delta),
    }
}

fn delta_pct(pct: i64) -> Text {
    ints("survival.inspect.delta_pct", &[pct])
}

fn delta_m(metres: i32) -> Text {
    Text {
        key: "survival.inspect.delta_m".into(),
        args: vec![TextArg::Value {
            value: Fx::from_int(metres).raw(),
            unit: ValueUnit::Metres,
        }],
    }
}

fn delta_int(n: i64) -> Text {
    ints("survival.inspect.delta_int", &[n])
}

fn count(label: &str, value: usize) -> PanelRow {
    row(label, value as i64, ValueUnit::Count)
}

/// How many of a thing stand, of how many the level asks for.
fn standing(label: &str, have: usize, want: usize) -> PanelBlock {
    PanelBlock::Gadget(PanelGadget::Bar {
        label: t(label),
        value: have.min(want.max(1)) as i64,
        max: want.max(1) as i64,
        tone: UiTone::Accent,
    })
}

/// The name of a piece of a base.
fn piece_key(kind: PieceKind, sea: bool) -> &'static str {
    match (kind, sea) {
        (PieceKind::Platform, false) => "survival.piece.platform",
        (PieceKind::Platform, true) => "survival.piece.slip",
        (PieceKind::GreatPlatform, false) => "survival.piece.platform_great",
        (PieceKind::GreatPlatform, true) => "survival.piece.slip_great",
        (PieceKind::Pylon, _) => "survival.piece.pylon",
        (PieceKind::Silo, _) => "survival.piece.silo",
    }
}

/// Compounds `base` by `(100 + pct) / 100` for `steps` levels (integer-only).
fn compound_pct(base: i64, pct: i64, steps: u16) -> i64 {
    let mut v = base;
    for _ in 0..steps.min(200) {
        v = (v * (100 + pct) / 100).clamp(1, 10_000_000);
    }
    v
}

/// The panel of `unit`, if it is a Shaper or a piece of one's base.
pub(crate) fn panel(s: &Survival, unit: u32) -> Option<Panel> {
    if let Some(n) = s.node_of(unit) {
        return Some(shaper(s, n, None));
    }
    let (n, piece) = s.nodes.iter().find_map(|n| {
        n.pieces
            .iter()
            .find(|p| p.unit == unit)
            .map(|p| (n, p.kind))
    })?;
    Some(shaper(s, n, Some(piece)))
}

/// A Shaper's panel; `piece` when one of its base's pieces is what was selected.
fn shaper(s: &Survival, n: &Node, piece: Option<PieceKind>) -> Panel {
    let now = host::tick() as u32;
    let sea = n.domain == crate::layout::Domain::Naval;
    let icons: Vec<String> = n
        .products
        .iter()
        .take(6)
        .filter_map(|&bp| host::bp_key(bp).ok())
        .collect();
    let mut blocks = Vec::new();
    if let Some(kind) = piece {
        blocks.push(PanelBlock::Text(Text {
            key: "survival.inspect.selected_piece".into(),
            args: vec![TextArg::Key(piece_key(kind, sea).into())],
        }));
    }
    if !n.raised {
        let pct = (now.saturating_sub(n.started) * 100 / RAISE_TICKS).min(99);
        blocks.push(PanelBlock::Gadget(PanelGadget::Bar {
            label: t("survival.inspect.rising"),
            value: now.saturating_sub(n.started).min(RAISE_TICKS) as i64,
            max: RAISE_TICKS as i64,
            tone: UiTone::Warn,
        }));
        return Panel {
            title: t(n.kind.key()),
            subtitle: Some(Text {
                key: "survival.inspect.sub_rising".into(),
                args: vec![
                    TextArg::Value {
                        value: pct as i64,
                        unit: ValueUnit::Percent,
                    },
                    TextArg::Key(n.domain.key().into()),
                ],
            }),
            icons,
            blocks,
        };
    }

    let catch_up = s.rules.catch_up_level(s.round.max(1));
    let subtitle = if n.level < catch_up {
        Text {
            key: "survival.inspect.sub_evolving".into(),
            args: vec![
                TextArg::Int(n.level as i64),
                TextArg::Int(catch_up as i64),
                TextArg::Key(n.domain.key().into()),
            ],
        }
    } else {
        Text {
            key: "survival.inspect.sub_stage".into(),
            args: vec![
                TextArg::Int(n.level as i64),
                TextArg::Int(shaper_tier(n.level) as i64),
                TextArg::Key(n.domain.key().into()),
            ],
        }
    };

    let steps = n.level.saturating_sub(1);
    let grown = host::unit_grown(n.unit).ok();

    // --- Suppression Lance (blueprint base + growth curve) ---
    let lance_dmg = compound_pct(1500, 20, steps);
    let lance_splash = (14 + 3 * steps as i32).min(120);
    let lance_range = (800 + 35 * steps as i32).min(2200);
    let charge_tenths = (30 + (steps as i64 * 15) / 10).min(80);
    let reload_tenths = compound_pct(60, -4, steps).max(15);
    let cycle_ticks = (charge_tenths + reload_tenths).max(1);
    let dps = lance_dmg * 10 / cycle_ticks;
    blocks.push(PanelBlock::Section {
        title: t("survival.inspect.sec_lance"),
        tone: UiTone::Bad,
        focus_radius: Fx::from_int(lance_range),
    });
    blocks.push(PanelBlock::Rows(vec![
        row_delta(
            "survival.inspect.damage",
            lance_dmg,
            ValueUnit::None,
            delta_pct(20),
        ),
        row_delta(
            "survival.inspect.splash",
            Fx::from_int(lance_splash).raw(),
            ValueUnit::Metres,
            delta_m(3),
        ),
        row_delta(
            "survival.inspect.range",
            Fx::from_int(lance_range).raw(),
            ValueUnit::Metres,
            delta_m(35),
        ),
        row("survival.inspect.reload", cycle_ticks, ValueUnit::Ticks),
        row("survival.inspect.dps", dps, ValueUnit::None),
    ]));

    // --- Aegis Dome (live shield HP/max/regen + pylon feed) ---
    let shield_r = (180 + 22 * steps as i32).min(900);
    let (sh_hp, sh_max, sh_regen) = match grown {
        Some(g) if g.shield_max > 0 => (g.shield_hp >> 16, g.shield_max >> 16, Fx(g.shield_regen)),
        _ => (
            0,
            compound_pct(6000, 18, steps),
            Fx::from_int(compound_pct(60, 18, steps) as i32),
        ),
    };
    let standing_pylons = s.pylons(n);
    let feed = pylon_feed(sh_regen, standing_pylons);
    blocks.push(PanelBlock::Section {
        title: t("survival.inspect.sec_shield"),
        tone: UiTone::Air,
        focus_radius: Fx::from_int(shield_r),
    });
    blocks.push(PanelBlock::Gadget(PanelGadget::Bar {
        label: t("survival.inspect.shield_bar"),
        value: sh_hp.max(0),
        max: sh_max.max(1),
        tone: UiTone::Air,
    }));
    let mut shield_rows = vec![
        row_delta(
            "survival.inspect.radius",
            Fx::from_int(shield_r).raw(),
            ValueUnit::Metres,
            delta_m(22),
        ),
        row_delta(
            "survival.inspect.capacity",
            sh_max,
            ValueUnit::None,
            delta_pct(18),
        ),
        row_delta(
            "survival.inspect.regen",
            sh_regen.raw() >> 16,
            ValueUnit::None,
            delta_pct(18),
        ),
    ];
    if standing_pylons > 0 {
        shield_rows.push(PanelRow {
            label: t("survival.inspect.pylon_feed"),
            value: feed.raw() >> 16,
            unit: ValueUnit::None,
            tone: UiTone::Accent,
            delta: None,
        });
    }
    blocks.push(PanelBlock::Rows(shield_rows));

    // --- Strategic Defence (live anti-nuke interceptor slots) ---
    let coverage = (1600 + 80 * steps as i32).min(4000);
    let round_time_s = (compound_pct(60_000, -6, steps).max(6000) / 600).max(1);
    let launchers = host::unit_launchers(n.unit).unwrap_or_default();
    let (stock, cap, next_pct) = launchers.first().map_or((0, 1, 0), |l| {
        let round_ticks = (round_time_s * HZ as i64).max(1);
        let pct = if l.loaded >= l.capacity {
            100
        } else {
            let done = round_ticks.saturating_sub(l.reload.clamp(0, round_ticks));
            (done * 100 / round_ticks).clamp(0, 99) as u8
        };
        (
            l.loaded.min(u16::MAX as u32) as u16,
            l.capacity.max(1).min(u16::MAX as u32) as u16,
            pct,
        )
    });
    blocks.push(PanelBlock::Section {
        title: t("survival.inspect.sec_antinuke"),
        tone: UiTone::Good,
        focus_radius: Fx::from_int(coverage),
    });
    blocks.push(PanelBlock::Gadget(PanelGadget::Slots {
        label: t("survival.inspect.interceptors"),
        stock,
        capacity: cap,
        next_percent: next_pct,
        warhead: false,
        tone: UiTone::Air,
    }));
    blocks.push(PanelBlock::Rows(vec![
        row_delta(
            "survival.inspect.coverage",
            Fx::from_int(coverage).raw(),
            ValueUnit::Metres,
            delta_m(80),
        ),
        row(
            "survival.inspect.assembly",
            round_time_s,
            ValueUnit::Seconds,
        ),
    ]));

    // --- Role-specific systems ---
    match n.kind {
        SiteKind::Printer => printer(s, n, sea, now, &mut blocks),
        SiteKind::Artillery => seedcaster(s, n, now, &mut blocks),
        SiteKind::Nuke => unmaker(s, n, now, &mut blocks),
        SiteKind::Fleet => gatewright(s, n, now, &mut blocks),
        SiteKind::Auxiliary => {}
    }

    // --- Shaper Base ---
    blocks.push(PanelBlock::Section {
        title: t("survival.inspect.sec_base"),
        tone: UiTone::Accent,
        focus_radius: n.foot,
    });
    blocks.push(PanelBlock::Rows(vec![
        row("survival.inspect.height", n.height.raw(), ValueUnit::Metres),
        row(
            "survival.inspect.full_height",
            shaper_height(n.level).raw(),
            ValueUnit::Metres,
        ),
        row(
            "survival.inspect.printed",
            n.printed as i64,
            ValueUnit::Count,
        ),
    ]));
    blocks.push(standing(
        "survival.inspect.pylons",
        standing_pylons,
        shaper_pylons(n.level),
    ));

    Panel {
        title: t(n.kind.key()),
        subtitle: Some(subtitle),
        icons,
        blocks,
    }
}

fn pieces(n: &Node, kind: PieceKind) -> usize {
    n.pieces
        .iter()
        .filter(|p| p.kind == kind && p.raised)
        .count()
}

fn printer(s: &Survival, n: &Node, sea: bool, now: u32, blocks: &mut Vec<PanelBlock>) {
    let (light, heavy) = s.batch_split(n, shaper_batch);
    blocks.push(PanelBlock::Section {
        title: t("survival.inspect.sec_print"),
        tone: UiTone::Accent,
        focus_radius: Fx::ZERO,
    });
    let mut rows = vec![row_delta(
        "survival.inspect.formation",
        light as i64,
        ValueUnit::Count,
        delta_int(1),
    )];
    if heavy > 0 {
        rows.push(count("survival.inspect.formation_heavy", heavy));
    }
    blocks.push(PanelBlock::Rows(rows));
    let (small, great) = shaper_platforms(n.level);
    blocks.push(standing(
        piece_key(PieceKind::Platform, sea),
        pieces(n, PieceKind::Platform),
        small,
    ));
    if great > 0 {
        blocks.push(standing(
            piece_key(PieceKind::GreatPlatform, sea),
            pieces(n, PieceKind::GreatPlatform),
            great,
        ));
    }
    if n.next_print > now {
        blocks.push(PanelBlock::Gadget(PanelGadget::Timer {
            label: t("survival.inspect.next_print"),
            until_tick: n.next_print as u64,
        }));
    }
}

fn seedcaster(s: &Survival, n: &Node, now: u32, blocks: &mut Vec<PanelBlock>) {
    let (light, heavy) = s.batch_split(n, squad_size);
    let (radius, damage) = arrival_shock(n.level);
    let marked = s
        .warp_ins
        .pending
        .iter()
        .filter(|w| w.site == n.site)
        .count();
    blocks.push(PanelBlock::Section {
        title: t("survival.inspect.sec_warp"),
        tone: UiTone::Accent,
        focus_radius: radius,
    });
    let mut rows = vec![
        row(
            "survival.inspect.volley_every",
            volley_ticks(n.level) as i64,
            ValueUnit::Ticks,
        ),
        count("survival.inspect.squads", squads_per_volley(n.level)),
        count("survival.inspect.squad", light),
    ];
    if heavy > 0 {
        rows.push(count("survival.inspect.squad_heavy", heavy));
    }
    rows.extend([
        row(
            "survival.inspect.warp_in_after",
            warp_in_ticks(n.level) as i64,
            ValueUnit::Ticks,
        ),
        row_delta(
            "survival.inspect.shock",
            radius.raw(),
            ValueUnit::Metres,
            delta_m(2),
        ),
        row_delta(
            "survival.inspect.shock_damage",
            damage.raw(),
            ValueUnit::Fx,
            delta_pct(10),
        ),
        count("survival.inspect.marked", marked),
    ]);
    blocks.push(PanelBlock::Rows(rows));
    if n.hold == Hold::Dampened {
        blocks.push(PanelBlock::Text(t("survival.inspect.dampened")));
    } else if n.next_fire > now {
        blocks.push(PanelBlock::Gadget(PanelGadget::Timer {
            label: t("survival.inspect.next_volley"),
            until_tick: n.next_fire as u64,
        }));
    }
}

/// How far an Unmaker's warheads reach now: a standing silo's blast at its level,
/// else a silo's own at level 1 (its blueprint's).
fn blast(s: &Survival, n: &Node) -> Fx {
    let silo = n
        .pieces
        .iter()
        .find(|p| p.kind == PieceKind::Silo && p.raised)
        .and_then(|p| blast_reach(p.unit).ok());
    silo.unwrap_or_else(|| host::bp(s.kit.silo).map_or(Fx::ZERO, |b| Fx(b.blast_radius)))
}

fn unmaker(s: &Survival, n: &Node, now: u32, blocks: &mut Vec<PanelBlock>) {
    let b_radius = blast(s, n);
    blocks.push(PanelBlock::Section {
        title: t("survival.inspect.sec_nuke"),
        tone: UiTone::Bad,
        focus_radius: b_radius,
    });
    // Aggregate live warhead stock & capacity across all standing silos.
    let mut stock = 0u32;
    let mut cap = 0u32;
    for p in n
        .pieces
        .iter()
        .filter(|p| p.kind == PieceKind::Silo && p.raised)
    {
        if let Ok(ls) = host::unit_launchers(p.unit) {
            for l in ls {
                stock = stock.saturating_add(l.loaded);
                cap = cap.saturating_add(l.capacity);
            }
        }
    }
    if cap > 0 {
        blocks.push(PanelBlock::Gadget(PanelGadget::Slots {
            label: t("survival.inspect.warheads"),
            stock: stock.min(u16::MAX as u32) as u16,
            capacity: cap.min(u16::MAX as u32) as u16,
            next_percent: 0,
            warhead: true,
            tone: UiTone::Bad,
        }));
    }
    blocks.push(standing(
        "survival.inspect.silos",
        pieces(n, PieceKind::Silo),
        shaper_silos(n.level),
    ));
    blocks.push(PanelBlock::Rows(vec![
        row(
            "survival.inspect.launch_every",
            launch_gap_ticks(n.level) as i64,
            ValueUnit::Ticks,
        ),
        row("survival.inspect.blast", b_radius.raw(), ValueUnit::Metres),
        count("survival.inspect.in_flight", s.warheads.len()),
    ]));
    if n.next_fire > now {
        blocks.push(PanelBlock::Gadget(PanelGadget::Timer {
            label: t("survival.inspect.next_launch"),
            until_tick: n.next_fire as u64,
        }));
    }
}

fn gatewright(s: &Survival, n: &Node, now: u32, blocks: &mut Vec<PanelBlock>) {
    let (light, capital) = fleet_size(n.level);
    let (cl, cc) = fleet_classes(n.level);
    let fleet = s.fleet_by(n.unit);
    blocks.push(PanelBlock::Section {
        title: t("survival.inspect.sec_fleet"),
        tone: UiTone::Navy,
        focus_radius: Fx::from_int(240),
    });
    let mut rows = vec![
        count("survival.inspect.fleet", light),
        count("survival.inspect.fleet_capital", capital),
        count("survival.inspect.classes", cl + cc),
        row(
            "survival.inspect.rests",
            fleet_gap_ticks(n.level) as i64,
            ValueUnit::Ticks,
        ),
        row(
            "survival.inspect.mark_shown",
            FLEET_LEAD_TICKS as i64,
            ValueUnit::Ticks,
        ),
        count(
            "survival.inspect.in_field",
            fleet.map_or(0, |f| f.field.len()),
        ),
    ];
    if let Some(f) = fleet {
        let worth: i64 = f
            .ships
            .iter()
            .filter_map(|u| crate::world::unit(*u).ok().flatten())
            .filter_map(|u| s.roster.get(u.bp))
            .map(|b| b.cost)
            .sum();
        if worth > 0 {
            rows.push(row(
                "survival.inspect.fleet_worth",
                Fx::from_int(worth.min(i32::MAX as i64) as i32).raw(),
                ValueUnit::Materials,
            ));
        }
        blocks.push(PanelBlock::Rows(rows));
        blocks.push(match f.stage {
            FleetStage::Resting => PanelBlock::Gadget(PanelGadget::Timer {
                label: t("survival.inspect.next_fleet"),
                until_tick: n.next_fire.max(now) as u64,
            }),
            FleetStage::Building => PanelBlock::Gadget(PanelGadget::Bar {
                label: ints("survival.inspect.fleet_printing", &[f.ships.len() as i64]),
                value: now.saturating_sub(f.started).min(f.build_ticks.max(1)) as i64,
                max: f.build_ticks.max(1) as i64,
                tone: UiTone::Warn,
            }),
            FleetStage::Marked | FleetStage::Warping => PanelBlock::Gadget(PanelGadget::Timer {
                label: t("survival.inspect.fleet_warp"),
                until_tick: f.jump_at as u64,
            }),
        });
    } else {
        blocks.push(PanelBlock::Rows(rows));
    }
}
