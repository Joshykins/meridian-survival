//! What the mode draws in the world: the marks on the map and the minimap
//! (where a squad or a fleet will warp in, with its countdown; where a Shaper
//! rises or stands), the beams between units (the facility's ray raising a
//! Shaper, a print beam building a unit up) with the hum each holds while it is up
//! (`UiTree::loops`), and the values it hands the renderer for its own units
//! (`param`).

use crate::fleet::FleetStage;
use crate::layout::Domain;
use crate::rules::{arrival_shock, warp_in_ticks, FLEET_LEAD_TICKS};
use crate::text::t;
use crate::world::NO_UNIT;
use crate::{Spot, Survival, HZ};
use mc_core::Fx;
use mc_mode_sdk::mc_mode::{
    Audience, Mark, MarkShape, MinimapMark, SoundLoop, Text, TextArg, UiTone, ValueUnit,
};

/// The values the mode sends the renderer for a unit (`view_unit_param`). The
/// numbers are the interface with the Progenitor's models: never renumber one.
pub(crate) mod param {
    // retired: 0 (a site's build share: the host raises sites with their own build
    // progress now, `world::build_up`)
    /// What kind of Shaper it is (`SiteKind`'s numbers).
    pub(crate) const KIND: u32 = 1;
    /// Metres a Shaper is built up to, Fx.
    pub(crate) const HEIGHT: u32 = 2;
    /// A Shaper's visual tier (`rules::shaper_tier`).
    pub(crate) const TIER: u32 = 3;
    /// Pylons standing that feed a Shaper's dome.
    pub(crate) const PYLONS: u32 = 4;
    /// A Shaper's growth level (`STAGE_LEVELS` threshold for its stage group).
    pub(crate) const LEVEL: u32 = 5;
}

/// Beam looks, as indices into `mode.ron`'s beam palette.
mod beam {
    /// The facility's ray raising a Shaper.
    pub(super) const RAY: u32 = 0;
    /// A print beam building a unit up.
    pub(super) const PRINT: u32 = 1;
}

/// Most beams drawn at once. A cap on what is drawn, not on what is printed: a
/// round of hundreds prints under the beams of its first units.
const MOST_BEAMS: usize = 256;

/// The hum each beam holds while it is up, as `mode.ron`'s sound binding keys.
mod hum {
    /// The ray raising a Shaper.
    pub(super) const RAY: &str = "survival_ray";
    /// A print beam: one a formation (or piece) printing, at its first unit.
    pub(super) const PRINT: &str = "survival_print";
}

/// Most beam hums held at once (`mc_mode::LIMITS.loops`). A cap on what is heard,
/// not on what is printed: the rays come first, then the prints in the order they
/// started.
const MOST_LOOPS: usize = 64;

impl Survival {
    /// The beams up now, as (from unit, to unit, look): the ray from the facility
    /// to every Shaper rising, and a print beam from a Shaper (or the facility) to
    /// every unit and piece being printed.
    pub(crate) fn beams(&self) -> Vec<(u32, u32, u32)> {
        let mut out = Vec::new();
        let heart = self.engine_unit;
        for n in &self.nodes {
            if let (false, Some(heart)) = (n.raised, heart) {
                out.push((heart, n.unit, beam::RAY));
            }
            for p in n.pieces.iter().filter(|p| !p.raised) {
                out.push((n.unit, p.unit, beam::PRINT));
            }
        }
        for p in &self.printing {
            let from = match p.spot {
                // A squad comes out of the warp: nothing prints it.
                Spot::WarpIn => continue,
                _ if p.source != NO_UNIT => Some(p.source),
                _ => heart,
            };
            if let Some(from) = from {
                out.push((from, p.unit, beam::PRINT));
            }
        }
        out.truncate(MOST_BEAMS);
        out
    }

    /// The beams' hum: the ray's on every Shaper rising, and a print beam's on the
    /// first unit of every formation and piece being printed (a squad out of the
    /// warp has no beam).
    pub(crate) fn loops(&self) -> Vec<SoundLoop> {
        let held = |key: String, event: &str, unit: u32| SoundLoop {
            key,
            event: event.into(),
            unit: Some(unit),
            at: None,
            audience: Audience::All,
        };
        let mut out = Vec::new();
        for n in self.nodes.iter().filter(|n| !n.raised) {
            out.push(held(format!("ray.{}", n.unit), hum::RAY, n.unit));
        }
        for n in &self.nodes {
            for p in n.pieces.iter().filter(|p| !p.raised) {
                out.push(held(format!("piece.{}", p.unit), hum::PRINT, p.unit));
            }
        }
        let mut formations: Vec<u16> = Vec::new();
        for p in self.printing.iter().filter(|p| p.spot != Spot::WarpIn) {
            if !formations.contains(&p.formation) {
                formations.push(p.formation);
                out.push(held(format!("print.{}", p.formation), hum::PRINT, p.unit));
            }
        }
        out.truncate(MOST_LOOPS);
        out
    }
}

fn on_minimap(shape: MarkShape, tone: UiTone, pulse: bool) -> Option<MinimapMark> {
    Some(MinimapMark { shape, tone, pulse })
}

/// Seconds, rounded up, until `tick`.
fn seconds_until(tick: u32, now: u32) -> i64 {
    tick.saturating_sub(now).div_ceil(HZ) as i64
}

fn domain_tone(domain: Domain) -> UiTone {
    match domain {
        Domain::Land => UiTone::Land,
        Domain::Air => UiTone::Air,
        Domain::Naval => UiTone::Navy,
    }
}

/// 0..=100 urgency as `tick` approaches (`0` at full `lead`, `100` at impact).
fn urgency(tick: u32, now: u32, lead: u32) -> u8 {
    let left = tick.saturating_sub(now);
    let total = lead.max(1);
    let done = total.saturating_sub(left.min(total));
    ((done as u64 * 100) / total as u64).min(100) as u8
}

/// Every mark up now.
pub(crate) fn marks(s: &Survival, now: u32) -> Vec<Mark> {
    let mut out = Vec::new();
    // Active attack front routes on the minimap (flowing dashed lines by domain).
    for front in &s.layout.fronts {
        if !s.rules.has(front.domain) || front.path.len() < 2 {
            continue;
        }
        let tone = domain_tone(front.domain);
        let path = front.path.iter().take(64).copied().collect();
        out.push(Mark {
            shape: MarkShape::Route,
            tone,
            at: front.path[0],
            radius: Fx::ZERO,
            unit: None,
            label: None,
            audience: Audience::All,
            minimap: on_minimap(MarkShape::Route, tone, false),
            path,
            tether_from: None,
            inner_radius: Fx::ZERO,
            spots: Vec::new(),
            altitude: Fx::ZERO,
            urgency: 0,
        });
    }
    // The facility's heart (Hex emblem on minimap & world).
    out.push(Mark {
        shape: MarkShape::Hex,
        tone: UiTone::Accent,
        at: s.heart,
        radius: Fx::from_int(110),
        unit: s.engine_unit,
        label: Some(t("survival.mark.engine")),
        audience: Audience::All,
        minimap: on_minimap(MarkShape::Hex, UiTone::Accent, false),
        path: Vec::new(),
        tether_from: None,
        inner_radius: Fx::ZERO,
        spots: Vec::new(),
        altitude: Fx::ZERO,
        urgency: 0,
    });
    // The Shapers, rising (tethered to Engine heart on minimap) and standing.
    for n in &s.nodes {
        let tone = if n.kind.is_auxiliary() {
            UiTone::Accent
        } else {
            domain_tone(n.domain)
        };
        out.push(Mark {
            shape: MarkShape::Pin,
            tone,
            at: n.pos,
            radius: n.foot.max(Fx::from_int(30)),
            unit: Some(n.unit),
            label: Some(t(n.kind.key())),
            audience: Audience::All,
            minimap: on_minimap(MarkShape::Pin, tone, !n.raised),
            path: Vec::new(),
            tether_from: (!n.raised).then_some(s.heart),
            inner_radius: Fx::ZERO,
            spots: Vec::new(),
            altitude: Fx::ZERO,
            urgency: if n.raised { 0 } else { 50 },
        });
    }
    // Squads marked to warp in: outer reach ring, solid shock inner ring, per-unit spots,
    // Seedcaster tether on minimap, and urgency-scaled pulse.
    for w in &s.warp_ins.pending {
        let (shock_r, _) = arrival_shock(w.level);
        let source = s.layout.sites.get(w.site as usize).map(|st| st.at);
        let spots = w.places.iter().take(32).copied().collect();
        out.push(Mark {
            shape: MarkShape::Ring,
            tone: UiTone::Bad,
            at: w.at,
            radius: w.reach,
            unit: None,
            label: Some(Text {
                key: "survival.mark.warp_in_detail".into(),
                args: vec![
                    TextArg::Int(w.squad.len() as i64),
                    TextArg::Value {
                        value: seconds_until(w.arrive, now),
                        unit: ValueUnit::Seconds,
                    },
                ],
            }),
            audience: Audience::All,
            minimap: on_minimap(MarkShape::Ring, UiTone::Bad, true),
            path: Vec::new(),
            tether_from: source,
            inner_radius: shock_r,
            spots,
            altitude: Fx::ZERO,
            urgency: urgency(w.arrive, now, warp_in_ticks(w.level)),
        });
    }
    // Fleets marked to warp in: vertical orbital altitude tether, Gatewright tether, urgency.
    for f in s.fleets.iter().filter(|f| f.stage == FleetStage::Marked) {
        let source = s.layout.sites.get(f.site as usize).map(|st| st.at);
        out.push(Mark {
            shape: MarkShape::Ring,
            tone: UiTone::Accent,
            at: f.mark,
            radius: Fx::from_int(240),
            unit: None,
            label: Some(Text {
                key: "survival.mark.fleet_detail".into(),
                args: vec![
                    TextArg::Int(f.ships.len() as i64),
                    TextArg::Value {
                        value: seconds_until(f.jump_at, now),
                        unit: ValueUnit::Seconds,
                    },
                ],
            }),
            audience: Audience::All,
            minimap: on_minimap(MarkShape::Ring, UiTone::Accent, true),
            path: Vec::new(),
            tether_from: source,
            inner_radius: Fx::from_int(80),
            spots: Vec::new(),
            altitude: Fx::from_int(80),
            urgency: urgency(f.jump_at, now, FLEET_LEAD_TICKS),
        });
    }
    out
}
