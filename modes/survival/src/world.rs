//! The mode's reach into the match: the seats, the blueprints it knows by their
//! tags, and the handful of things it does to units through the host (spawn a
//! print, raise and finish it, look for ground).
//!
//! Everything here goes through `mc_mode_sdk::host`. A unit that is gone answers
//! `NoSuch`, which is not an error to the mode: units die, and it reads that as
//! `None` (`unit`).

use crate::layout::{Domain, SiteKind};
use mc_core::{Angle, Fx, FxVec2};
use mc_mode_sdk::abi::{self, BpRec, MapRec, QueryFilter, QueryRec, UnitRec};
use mc_mode_sdk::{host, HostError, HostResult};

/// A unit's id. The host never hands this one out.
pub(crate) const NO_UNIT: u32 = u32::MAX;

/// Blueprint tags of the bundle's own units (`bundles/survival/data`): the mode
/// finds every Progenitor unit by what it is for, never by its key.
mod tag {
    pub(super) const ENGINE: &str = "survival:engine";
    pub(super) const SHAPERS: [&str; 4] = [
        "survival:shaper_printer",
        "survival:shaper_seedcaster",
        "survival:shaper_unmaker",
        "survival:shaper_gatewright",
    ];
    pub(super) const PLATFORM: [&str; 2] = ["survival:platform", "survival:platform_great"];
    pub(super) const SLIP: [&str; 2] = ["survival:slip", "survival:slip_great"];
    pub(super) const PYLON: &str = "survival:pylon";
    pub(super) const SILO: &str = "survival:silo";
    /// A defender's structure whose warp dampening field holds off warp-ins.
    pub(super) const DAMPER: &str = "survival:damper";
}

/// A piece of a Shaper's base. The numbers are the slot order of a Shaper's base,
/// and reach the interface: never renumber one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PieceKind {
    /// A print platform in front (a slip at a naval site).
    Platform = 0,
    /// A great print platform, further out, for the big units.
    GreatPlatform = 1,
    /// A pylon at the sides or behind that feeds the Shaper's shield.
    Pylon = 2,
    /// An Unmaker's silo behind it, where its warheads are assembled and launched.
    Silo = 3,
}

impl PieceKind {
    /// A print platform, ordinary or great.
    pub(crate) fn is_platform(self) -> bool {
        matches!(self, PieceKind::Platform | PieceKind::GreatPlatform)
    }
}

/// The blueprints the facility, the Shapers and their bases are made of.
#[derive(Clone, Debug)]
pub(crate) struct Kit {
    /// The facility itself, when the bundle has one: print beams leave from it.
    pub(crate) engine: Option<u32>,
    /// The Shaper of each kind, in `SiteKind`'s numbers' order.
    pub(crate) shapers: [u32; 4],
    /// Print platforms on land: ordinary, great.
    pub(crate) platform: [u32; 2],
    /// Print platforms in the water (slips): ordinary, great.
    pub(crate) slip: [u32; 2],
    pub(crate) pylon: u32,
    /// An Unmaker's silo.
    pub(crate) silo: u32,
    /// The defenders' warp dampeners, each with how far its field reaches (its
    /// blueprint's `damper_radius`).
    pub(crate) dampers: Vec<(u32, Fx)>,
}

/// The first blueprint carrying `tag`.
fn tagged(tag: &str) -> HostResult<Option<u32>> {
    Ok(host::bp_tagged(tag)?.first().copied())
}

/// Every blueprint tagged a warp dampener whose field reaches anywhere, with its reach.
fn dampers() -> HostResult<Vec<(u32, Fx)>> {
    let mut out = Vec::new();
    for bp in host::bp_tagged(tag::DAMPER)? {
        let radius = Fx(host::bp(bp)?.damper_radius);
        if radius > Fx::ZERO {
            out.push((bp, radius));
        }
    }
    Ok(out)
}

impl Kit {
    /// How far the field of a dampener of blueprint `bp` reaches; None for a unit
    /// that is not one.
    pub(crate) fn damper(&self, bp: u32) -> Option<Fx> {
        self.dampers.iter().find(|d| d.0 == bp).map(|d| d.1)
    }

    /// The kit, or the tag no blueprint carries.
    pub(crate) fn read() -> HostResult<Result<Kit, &'static str>> {
        let mut missing = None;
        let mut need = |tag: &'static str| -> HostResult<u32> {
            Ok(match tagged(tag)? {
                Some(bp) => bp,
                None => {
                    missing.get_or_insert(tag);
                    0
                }
            })
        };
        let [a, b, c, d] = tag::SHAPERS;
        let kit = Kit {
            engine: tagged(tag::ENGINE)?,
            shapers: [need(a)?, need(b)?, need(c)?, need(d)?],
            platform: [need(tag::PLATFORM[0])?, need(tag::PLATFORM[1])?],
            slip: [need(tag::SLIP[0])?, need(tag::SLIP[1])?],
            pylon: need(tag::PYLON)?,
            silo: need(tag::SILO)?,
            dampers: dampers()?,
        };
        Ok(match missing {
            Some(tag) => Err(tag),
            None => Ok(kit),
        })
    }

    /// The Shaper of `kind` (an `Auxiliary` site's kind is chosen before it is raised:
    /// never asked for, the Seedcaster).
    pub(crate) fn shaper(&self, kind: SiteKind) -> u32 {
        match kind {
            SiteKind::Printer => self.shapers[0],
            SiteKind::Artillery | SiteKind::Auxiliary => self.shapers[1],
            SiteKind::Nuke => self.shapers[2],
            SiteKind::Fleet => self.shapers[3],
        }
    }

    /// The blueprint a piece of `kind` is at a site of `domain`.
    pub(crate) fn piece(&self, kind: PieceKind, domain: Domain) -> u32 {
        let set = if domain == Domain::Naval {
            self.slip
        } else {
            self.platform
        };
        match kind {
            PieceKind::Platform => set[0],
            PieceKind::GreatPlatform => set[1],
            PieceKind::Pylon => self.pylon,
            PieceKind::Silo => self.silo,
        }
    }
}

/// Who plays: the facility's side, and everyone holding out against it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Seats {
    /// The facility's seat: the mode's hidden seat (`mode.ron`).
    pub(crate) engine: u32,
    /// Every seat on another team, as a mask of seat bits.
    pub(crate) defenders: u32,
    /// The defenders the built-in AI plays: it makes for the standing Shapers.
    pub(crate) ai: u32,
}

impl Seats {
    /// The seats of the match; None when it has no hidden seat for the facility.
    pub(crate) fn read() -> HostResult<Option<Seats>> {
        let mut engine = None;
        let mut all = Vec::new();
        for seat in 0..host::seat_count() {
            let rec = host::seat(seat)?;
            if engine.is_none() && rec.flags & abi::seat::HIDDEN != 0 {
                engine = Some(rec);
            }
            all.push(rec);
        }
        let mask = |e: &abi::SeatRec, flags: u32| {
            all.iter()
                .filter(|s| s.team != e.team && s.seat < 32 && s.flags & flags == flags)
                .fold(0, |m, s| m | 1 << s.seat)
        };
        Ok(engine.map(|e| Seats {
            engine: e.seat,
            defenders: mask(&e, 0),
            ai: mask(&e, abi::seat::AI),
        }))
    }

    pub(crate) fn engine_mask(&self) -> u32 {
        1u32.checked_shl(self.engine).unwrap_or(0)
    }

    /// The defenders still in the match, as a mask.
    pub(crate) fn alive(&self) -> HostResult<u32> {
        let mut mask = 0;
        for seat in (0..32).filter(|s| self.defenders & 1 << s != 0) {
            if host::seat(seat)?.flags & abi::seat::ALIVE != 0 {
                mask |= 1 << seat;
            }
        }
        Ok(mask)
    }
}

/// A unit, or None when it is gone.
pub(crate) fn unit(id: u32) -> HostResult<Option<UnitRec>> {
    match host::unit(id) {
        Ok(rec) => Ok(Some(rec)),
        Err(HostError::NoSuch) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether a unit still stands.
pub(crate) fn alive(id: u32) -> HostResult<bool> {
    Ok(unit(id)?.is_some())
}

pub(crate) fn pos(rec: &UnitRec) -> FxVec2 {
    FxVec2::new(Fx(rec.x), Fx(rec.y))
}

pub(crate) fn query_pos(rec: &QueryRec) -> FxVec2 {
    FxVec2::new(Fx(rec.x), Fx(rec.y))
}

/// A blueprint, or None past the last.
pub(crate) fn blueprint(id: u32) -> HostResult<Option<BpRec>> {
    match host::bp(id) {
        Ok(rec) => Ok(Some(rec)),
        Err(HostError::NoSuch) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Every unit of the seats in `seats` with all of `all` and none of `none`.
pub(crate) fn units(seats: u32, all: u32, none: u32) -> HostResult<Vec<QueryRec>> {
    host::unit_query(&QueryFilter {
        seat_mask: seats,
        flags_all: all,
        flags_none: none,
        bp: -1,
        x: 0,
        y: 0,
        radius: 0,
    })
}

/// Units of `seats` within `radius` of `at`.
pub(crate) fn units_near(
    seats: u32,
    all: u32,
    at: FxVec2,
    radius: Fx,
) -> HostResult<Vec<QueryRec>> {
    host::unit_query(&QueryFilter {
        seat_mask: seats,
        flags_all: all,
        flags_none: 0,
        bp: -1,
        x: at.x.raw(),
        y: at.y.raw(),
        radius: radius.raw().max(1),
    })
}

/// `p` kept on the map, a little in from its edge.
pub(crate) fn clamp_to_map(map: &MapRec, p: FxVec2) -> FxVec2 {
    let edge = Fx::from_int(16);
    let hi = |v: i64| (Fx(v) - edge).max(edge);
    FxVec2::new(
        p.x.clamp(edge, hi(map.width)),
        p.y.clamp(edge, hi(map.height)),
    )
}

/// Rings of places tried round a point for ground a unit can stand on, eight to a
/// ring. A bound on the search, not on where units go: past it the point itself
/// is used.
const RINGS: i32 = 12;

/// The nearest place to `at` a unit of `layer` can be, looking out to `reach`
/// metres; None when there is none that near.
pub(crate) fn nearest_passable(layer: i32, at: FxVec2, reach: i32) -> Option<FxVec2> {
    if host::map_passable(at, layer) {
        return Some(at);
    }
    let step = (reach / RINGS).max(8);
    (1..=RINGS).find_map(|ring| {
        (0..8u16).find_map(|k| {
            // Every other ring is turned half a step, so the rings do not line up.
            let angle = Angle(
                k.wrapping_mul(0x2000)
                    .wrapping_add((ring as u16 & 1) * 0x1000),
            );
            let p = at + FxVec2::from_angle(angle) * Fx::from_int(ring * step);
            host::map_passable(p, layer).then_some(p)
        })
    })
}

/// Starts a unit as a construction site the mode builds up itself (`build_up`):
/// a print on a bay, a Shaper under the ray, a piece of a base. With `force` it
/// is put down whatever stands there; without, a place that is taken or cannot be
/// built on answers None.
pub(crate) fn spawn_site(
    bp: u32,
    seat: u32,
    at: FxVec2,
    facing: Angle,
    force: bool,
) -> HostResult<Option<u32>> {
    let flags = if force { abi::spawn::FORCE } else { 0 };
    match host::unit_spawn(bp, seat, at, facing, flags) {
        Ok(id) => Ok(Some(id)),
        Err(HostError::Blocked | HostError::Refused) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Builds a site up to `t` (0..1) of the way (`host::unit_progress`): its build
/// progress, and its hit points up from a tenth with it (damage taken stays
/// taken: they never drop). False when the unit is gone.
pub(crate) fn build_up(id: u32, t: Fx) -> HostResult<bool> {
    match host::unit_progress(id, t) {
        // Already finished: nothing left to raise.
        Ok(()) | Err(HostError::NotPermitted) => Ok(true),
        Err(HostError::NoSuch) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Finishes a site the mode built up where it stands (`host::unit_complete`): the
/// unit keeps its id. False when the site is gone.
pub(crate) fn complete(id: u32) -> HostResult<bool> {
    match host::unit_complete(id) {
        Ok(()) => Ok(true),
        Err(HostError::NoSuch) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Takes a unit away, leaving nothing.
pub(crate) fn unravel(id: u32) -> HostResult<()> {
    match host::unit_remove(id, abi::remove::VANISH | abi::remove::NO_WRECK) {
        Ok(()) | Err(HostError::NoSuch) => Ok(()),
        Err(e) => Err(e),
    }
}

/// An order to a unit that may have died since it was chosen.
pub(crate) fn ordered(result: HostResult<()>) -> HostResult<()> {
    match result {
        Ok(()) | Err(HostError::NoSuch | HostError::Refused | HostError::Blocked) => Ok(()),
        Err(e) => Err(e),
    }
}
