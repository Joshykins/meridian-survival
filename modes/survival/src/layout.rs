//! How a survival map is laid out, read from its mode anchors: the facility's
//! heart, the print bays in its halls and its sea gate, the fronts its rounds go
//! down, and the sites where Shapers rise.
//!
//! The tags and attribute keys are the ones the map editor writes for the
//! `survival` block of a map (mc-map `placed::survival`), and the ones
//! `bundles/survival/mode.ron` declares in its anchor schema.

use mc_core::{Angle, Fx, FxVec2};
use mc_mode_sdk::abi::{self, AttrRec};
use mc_mode_sdk::mc_mode::Text;
use mc_mode_sdk::{host, HostError, HostResult};

/// The facility's heart: a point; its `z` is the height the ray leaves from.
const ENGINE: &str = "survival.engine";
/// Print bays: points with a facing, and `domain` and `max_radius` attributes.
const BAY: &str = "survival.bay";
/// Fronts: routes with a `domain` attribute.
const FRONT: &str = "survival.front";
/// Shaper sites: points with `kind`, `domain`, `room` and `path` attributes.
const SITE: &str = "survival.site";

/// Which kind of force comes down a front, and what a Shaper site may print.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Domain {
    Land,
    Air,
    Naval,
}

impl Domain {
    pub(crate) const ALL: [Domain; 3] = [Domain::Land, Domain::Air, Domain::Naval];

    /// The bit this domain takes in the `fronts` option's mask.
    pub(crate) fn bit(self) -> u8 {
        1 << self.index()
    }

    pub(crate) fn index(self) -> usize {
        match self {
            Domain::Land => 0,
            Domain::Air => 1,
            Domain::Naval => 2,
        }
    }

    /// The domain of a blueprint or unit by its flag bits: the air and naval bits
    /// sit at different places in the two (`abi::bp`, `abi::unit`).
    pub(crate) fn of(flags: u32, air: u32, naval: u32) -> Domain {
        if flags & air != 0 {
            Domain::Air
        } else if flags & naval != 0 {
            Domain::Naval
        } else {
            Domain::Land
        }
    }

    fn word(word: &str) -> Option<Domain> {
        match word {
            "Land" => Some(Domain::Land),
            "Air" => Some(Domain::Air),
            "Naval" => Some(Domain::Naval),
            _ => None,
        }
    }

    /// The text key of its name.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Domain::Land => "survival.domain.land",
            Domain::Air => "survival.domain.air",
            Domain::Naval => "survival.domain.naval",
        }
    }
}

/// What a Shaper site is for, and what kind a Shaper is. The numbers reach the
/// interface (a Shaper's `kind` view parameter): never renumber one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SiteKind {
    /// Prints formations on its platforms and sends them down its path.
    Printer = 0,
    /// Warps squads in beside the defenders (the Seedcaster).
    Artillery = 1,
    /// Launches warheads (the Unmaker).
    Nuke = 2,
    /// Builds fleets of warships and warps them in over the defenders (the Gatewright).
    Fleet = 3,
    /// A map's auxiliary site, for any auxiliary kind. Never a Shaper's own kind.
    Auxiliary = 4,
}

impl SiteKind {
    /// The kinds an `Auxiliary` site may raise, in the order a tie is settled.
    pub(crate) const AUXILIARY: [SiteKind; 3] =
        [SiteKind::Artillery, SiteKind::Nuke, SiteKind::Fleet];

    pub(crate) fn is_auxiliary(self) -> bool {
        self != SiteKind::Printer
    }

    fn word(word: &str) -> Option<SiteKind> {
        match word {
            "Printer" => Some(SiteKind::Printer),
            "Artillery" => Some(SiteKind::Artillery),
            "Nuke" => Some(SiteKind::Nuke),
            "Fleet" => Some(SiteKind::Fleet),
            "Auxiliary" => Some(SiteKind::Auxiliary),
            _ => None,
        }
    }

    /// The text key of its name.
    pub(crate) fn key(self) -> &'static str {
        match self {
            SiteKind::Printer => "survival.kind.printer",
            SiteKind::Artillery => "survival.kind.warp_in",
            SiteKind::Nuke => "survival.kind.nuke",
            SiteKind::Fleet => "survival.kind.fleet",
            SiteKind::Auxiliary => "survival.kind.auxiliary",
        }
    }
}

/// A print bay built into the facility.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bay {
    /// Where the printed unit stands.
    pub(crate) at: FxVec2,
    pub(crate) heading: Angle,
    /// Land bays print land units (and aircraft when no aerie is free), air bays
    /// aircraft, naval ones ships.
    pub(crate) domain: Domain,
    /// The biggest unit (collision radius) it takes; zero for any size.
    pub(crate) max_radius: Fx,
}

/// One way the engine's forces come, from its side to the defenders.
#[derive(Clone, Debug)]
pub(crate) struct Front {
    pub(crate) domain: Domain,
    pub(crate) path: Vec<FxVec2>,
}

/// A Shaper site: where the ray raises a Shaper, which grows there.
#[derive(Clone, Debug)]
pub(crate) struct Site {
    /// The site's name on the map, as the anchor is named.
    pub(crate) name: String,
    pub(crate) at: FxVec2,
    pub(crate) domain: Domain,
    /// The way its base faces; None: toward the first point of `path`, or the
    /// defenders when it has none.
    pub(crate) facing: Option<Angle>,
    pub(crate) kind: SiteKind,
    /// Radius of level, clear ground its base grows into.
    pub(crate) room: Fx,
    /// Route from the site toward the defenders; the last leg to them is the
    /// mode's. Aircraft fly straight.
    pub(crate) path: Vec<FxVec2>,
}

/// A survival map's layout.
#[derive(Clone, Debug, Default)]
pub(crate) struct Layout {
    /// The facility's heart, where the ray leaves; None on a map with no layout.
    pub(crate) engine: Option<FxVec2>,
    pub(crate) bays: Vec<Bay>,
    pub(crate) fronts: Vec<Front>,
    pub(crate) sites: Vec<Site>,
}

fn at(rec: &abi::AnchorRec) -> FxVec2 {
    FxVec2::new(Fx(rec.x), Fx(rec.y))
}

/// An attribute that may be absent.
fn attr(index: u32, key: &str) -> HostResult<Option<AttrRec>> {
    match host::anchor_attr(index, key) {
        Ok(rec) => Ok(Some(rec)),
        Err(HostError::NoSuch) => Ok(None),
        Err(e) => Err(e),
    }
}

/// A word attribute that may be absent.
fn word(index: u32, key: &str) -> HostResult<Option<String>> {
    Ok(match attr(index, key)? {
        Some(_) => Some(host::anchor_word(index, key)?),
        None => None,
    })
}

fn domain(index: u32) -> HostResult<Domain> {
    Ok(word(index, "domain")?
        .and_then(|w| Domain::word(&w))
        .unwrap_or(Domain::Land))
}

/// A route anchor's points.
fn route(index: u32) -> HostResult<Vec<FxVec2>> {
    let rec = host::anchor(index)?;
    (0..rec.points)
        .map(|i| host::anchor_point(index, i))
        .collect()
}

impl Layout {
    /// The map's layout. A map with none reads as empty (`problems` says so).
    pub(crate) fn read() -> HostResult<Layout> {
        let engine = match host::anchor_find(ENGINE) {
            Ok(i) => Some(at(&host::anchor(i)?)),
            Err(HostError::NoSuch) => None,
            Err(e) => return Err(e),
        };
        let mut bays = Vec::new();
        for i in host::anchor_tagged(BAY)? {
            let rec = host::anchor(i)?;
            bays.push(Bay {
                at: at(&rec),
                heading: Angle(rec.facing as u16),
                domain: domain(i)?,
                max_radius: attr(i, "max_radius")?.map_or(Fx::ZERO, |a| Fx(a.a)),
            });
        }
        let mut fronts = Vec::new();
        for i in host::anchor_tagged(FRONT)? {
            fronts.push(Front {
                domain: domain(i)?,
                path: route(i)?,
            });
        }
        let mut sites = Vec::new();
        for i in host::anchor_tagged(SITE)? {
            let rec = host::anchor(i)?;
            let kind = word(i, "kind")?
                .and_then(|w| SiteKind::word(&w))
                .unwrap_or(SiteKind::Printer);
            let room = match attr(i, "room")? {
                Some(a) if a.a > 0 => Fx(a.a),
                _ => Fx::from_int(if kind.is_auxiliary() { 350 } else { 450 }),
            };
            let path = match word(i, "path")? {
                Some(name) => route(host::anchor_find(&name)?)?,
                None => Vec::new(),
            };
            sites.push(Site {
                name: host::anchor_name(i)?,
                at: at(&rec),
                domain: domain(i)?,
                // An anchor with no facing reads zero, as one facing due east does: a
                // site that faces due east says so with a path instead.
                facing: (rec.facing != 0).then_some(Angle(rec.facing as u16)),
                kind,
                room,
                path,
            });
        }
        Ok(Layout {
            engine,
            bays,
            fronts,
            sites,
        })
    }

    /// Whether a front of `domain` leads from the facility.
    pub(crate) fn has_front(&self, domain: Domain) -> bool {
        self.fronts.iter().any(|f| f.domain == domain)
    }

    /// Why this map cannot host a match with `fronts` attacking, if it cannot.
    pub(crate) fn problems(&self, fronts: u8) -> Vec<Text> {
        let mut out = Vec::new();
        if self.engine.is_none() {
            out.push(Text::key("survival.check.no_engine"));
            return out;
        }
        if !self.bays.iter().any(|b| b.domain == Domain::Land) {
            out.push(Text::key("survival.check.no_land_bays"));
        }
        if self.fronts.iter().any(|f| f.path.is_empty()) {
            out.push(Text::key("survival.check.empty_front"));
        }
        if self.has_front(Domain::Naval) && !self.bays.iter().any(|b| b.domain == Domain::Naval) {
            out.push(Text::key("survival.check.no_naval_bay"));
        }
        if self
            .sites
            .iter()
            .any(|s| s.kind.is_auxiliary() && s.domain != Domain::Land)
        {
            out.push(Text::key("survival.check.auxiliary_not_land"));
        }
        if !Domain::ALL
            .into_iter()
            .any(|d| fronts & d.bit() != 0 && self.has_front(d))
        {
            out.push(Text::key("survival.check.no_fronts"));
        }
        out
    }
}
