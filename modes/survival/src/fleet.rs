//! A Gatewright's fleets (Shapers raised as `SiteKind::Fleet`). A Gatewright
//! prints a fleet of warships beside itself, hanging in the air in front of it
//! under its beam (`Spot::Berth`): every warship of the fleet roster up to the
//! tier the rounds print at (`plan::Roster::fleet`), more of them and bigger
//! classes as it levels, and capital ships from level 10 once the rounds reach T4
//! (`rules::fleet_size`, `fleet_classes`). Built, the fleet is given a mark over
//! the defenders (one of their structures, else an army on the ground), announced
//! to every side with its countdown; `FLEET_LEAD_TICKS` later its ships jump
//! there, in the formation they were built in. Out of the warp they attack-move
//! at the defenders, and the Gatewright rests (`fleet_gap_ticks`) before printing
//! the next.
//!
//! The jump is a real warp jump (`host::order_warp`, the sim's `Command::Warp`): the
//! ships spool up on their berth and jump to the mark in the formation they were
//! built in, and a defender's dampening field drags them as it drags anyone's. A
//! fleet prefers a mark clear of every field when one is near its target.

use crate::layout::SiteKind;
use crate::print::{centre, Job, Route};
use crate::rules::{fleet_classes, fleet_gap_ticks, fleet_size, shaper_foot, FLEET_LEAD_TICKS};
use crate::warp_in::clear_ground;
use crate::world;
use crate::{hud, Hold, Spot, Survival, HZ};
use mc_core::{Angle, Fx, FxVec2, Rng};
use mc_mode_sdk::abi;
use mc_mode_sdk::{host, HostResult};

/// Ticks a Gatewright with nothing to build or nothing to aim at waits to look again.
const RETRY_TICKS: u32 = 5 * HZ;
/// Targets tried for a mark clear of every field before the fleet takes the first. A
/// bound on the search.
const TRIES: usize = 6;
/// Ticks after a fleet's jump before its ships are looked at: the drives spool first.
const SPOOL_TICKS: u32 = 2 * HZ;
/// Ticks a jump may run (a dampened transit drags) before the fleet is sent on from
/// wherever its ships are.
const WARP_TIMEOUT_TICKS: u32 = 60 * HZ;
/// Metres between the edge of a Gatewright's widest foot and its fleet's berth.
const BERTH_GAP: i32 = 80;

/// Where a Gatewright's fleet is. The numbers reach the interface (the
/// Gatewright's `GATE` view parameter): never renumber one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FleetStage {
    /// Resting after its last fleet (or not yet started), until its next is due.
    Resting = 0,
    /// Printing its fleet beside it.
    Building = 1,
    /// Built, its mark announced; its ships jump at `Fleet::jump_at`.
    Marked = 2,
    /// Jumped: spooling, in transit or coming out of the warp.
    Warping = 3,
}

/// One Gatewright's fleet.
#[derive(Clone, Debug)]
pub(crate) struct Fleet {
    pub(crate) shaper: u32,
    pub(crate) site: u8,
    pub(crate) stage: FleetStage,
    /// The ships of the fleet being built or about to warp in (none while it rests).
    pub(crate) ships: Vec<u32>,
    /// Its mark, and the tick its ships jump (then the tick they jumped).
    pub(crate) mark: FxVec2,
    pub(crate) jump_at: u32,
    /// Tick its build started, and the ticks it takes.
    pub(crate) started: u32,
    pub(crate) build_ticks: u32,
    /// Its ships sent at the defenders and still alive.
    pub(crate) field: Vec<u32>,
}

impl Fleet {
    /// Whether `unit` is one of its ships not yet sent at the defenders: the
    /// Gatewright gives it its orders.
    pub(crate) fn holds(&self, unit: u32) -> bool {
        self.ships.contains(&unit)
    }
}

impl Survival {
    /// The classes a Gatewright of `level` builds from at `tier`: its light classes,
    /// then its capital ones (`rules::fleet_classes`).
    pub(crate) fn fleet_classes_of(&self, level: u16, tier: u8) -> Vec<u32> {
        let (light, capital): (Vec<_>, Vec<_>) = self
            .roster
            .fleet(tier)
            .into_iter()
            .partition(|b| b.tech < 4);
        let (cl, cc) = fleet_classes(level);
        let mut open: Vec<u32> = light.iter().map(|b| b.id).take(cl).collect();
        open.extend(capital.iter().map(|b| b.id).take(cc));
        open
    }

    /// One fleet of a Gatewright of `level` at `tier`: its capital ships, then its
    /// light ones, each the biggest classes open to it first.
    pub(crate) fn fleet_of(&self, level: u16, tier: u8) -> Vec<u32> {
        let (light, capital): (Vec<u32>, Vec<u32>) = self
            .fleet_classes_of(level, tier)
            .into_iter()
            .partition(|b| self.roster.tech(*b) < 4);
        let (nl, nc) = fleet_size(level);
        let pick = |set: &[u32], n: usize| -> Vec<u32> {
            if set.is_empty() {
                return Vec::new();
            }
            (0..n).map(|k| set[set.len() - 1 - k % set.len()]).collect()
        };
        let mut fleet = pick(&capital, nc);
        fleet.extend(pick(&light, nl));
        fleet
    }

    /// A tick of the Gatewrights' fleets.
    pub(crate) fn fleet_tick(&mut self, now: u32) -> HostResult<()> {
        self.fleets_tally()?;
        for k in 0..self.fleets.len() {
            let f = &self.fleets[k];
            match f.stage {
                FleetStage::Resting => self.fleet_rest(k, now)?,
                FleetStage::Building => self.fleet_built(k, now)?,
                FleetStage::Marked if now >= f.jump_at => self.fleet_jump(k, now)?,
                FleetStage::Marked => {}
                FleetStage::Warping => self.fleet_arrived(k, now)?,
            }
        }
        Ok(())
    }

    /// A fleet record for every Gatewright standing; the dead struck off the fleets,
    /// and a fleet whose Gatewright is gone and that has nothing left to send let go.
    fn fleets_tally(&mut self) -> HostResult<()> {
        for n in self
            .nodes
            .iter()
            .filter(|n| n.kind == SiteKind::Fleet && n.raised)
        {
            if !self.fleets.iter().any(|f| f.shaper == n.unit) {
                self.fleets.push(Fleet {
                    shaper: n.unit,
                    site: n.site,
                    stage: FleetStage::Resting,
                    ships: Vec::new(),
                    mark: FxVec2::ZERO,
                    jump_at: 0,
                    started: 0,
                    build_ticks: 0,
                    field: Vec::new(),
                });
            }
        }
        for f in &mut self.fleets {
            for list in [&mut f.ships, &mut f.field] {
                let mut standing = Vec::with_capacity(list.len());
                for u in list.iter() {
                    if world::alive(*u)? {
                        standing.push(*u);
                    }
                }
                *list = standing;
            }
            if f.ships.is_empty() && matches!(f.stage, FleetStage::Marked | FleetStage::Warping) {
                f.stage = FleetStage::Resting;
            }
        }
        let nodes = &self.nodes;
        self.fleets.retain(|f| {
            nodes.iter().any(|n| n.unit == f.shaper) || !f.ships.is_empty() || !f.field.is_empty()
        });
        Ok(())
    }

    /// The Gatewright of fleet `k`, if it stands: its index among the Shapers.
    fn fleet_node(&self, k: usize) -> Option<usize> {
        let shaper = self.fleets[k].shaper;
        self.nodes.iter().position(|n| n.unit == shaper && n.raised)
    }

    /// Resting: when its next fleet is due, the Gatewright starts printing it at its berth.
    fn fleet_rest(&mut self, k: usize, now: u32) -> HostResult<()> {
        let Some(i) = self.fleet_node(k) else {
            return Ok(());
        };
        let n = self.nodes[i].clone();
        if now < n.next_fire {
            return Ok(());
        }
        let tier = self.rules.tier_at(self.round.max(1));
        let fleet = self.fleet_of(n.level, tier);
        if fleet.is_empty() {
            self.nodes[i].next_fire = now + RETRY_TICKS;
            return Ok(());
        }
        let Some(shaper) = world::unit(n.unit)? else {
            return Ok(());
        };
        // In front of it, clear of the widest its foot grows, the block's middle there.
        let heading = Angle(shaper.facing as u16);
        let out = shaper_foot(SiteKind::Fleet, Fx::from_int(100_000))
            + self.roster.radius(&fleet) * 2
            + Fx::from_int(BERTH_GAP);
        let at = world::clamp_to_map(&self.map, n.pos + FxVec2::from_angle(heading) * out);
        let ticks = self.formation_ticks(&fleet);
        let job = Job {
            spot: Spot::Berth,
            source: n.unit,
            route: Route::Held,
            round: false,
            ticks,
            done: 0,
        };
        let places = self.formation_places(&fleet, at, heading)?;
        let ships = self.print_at(&fleet, &places, heading, job, now)?;
        let node = &mut self.nodes[i];
        node.hold = Hold::None;
        node.printed += ships.len() as u32;
        let f = &mut self.fleets[k];
        f.ships = ships;
        f.stage = FleetStage::Building;
        f.started = now;
        f.build_ticks = ticks;
        Ok(())
    }

    /// Building: once every ship left is finished, the fleet is given its mark.
    fn fleet_built(&mut self, k: usize, now: u32) -> HostResult<()> {
        let f = &self.fleets[k];
        if f.ships.is_empty() {
            // Shot down on the berth: it rests, and starts again.
            let shaper = f.shaper;
            self.fleets[k].stage = FleetStage::Resting;
            if let Some(n) = self.nodes.iter_mut().find(|n| n.unit == shaper) {
                n.next_fire = now + fleet_gap_ticks(n.level) / 2;
            }
            return Ok(());
        }
        if self.printing.iter().any(|p| f.ships.contains(&p.unit)) {
            return Ok(());
        }
        let ships = f.ships.clone();
        let mut rng = self.warp_ins.rng;
        let mark = self.fleet_mark(&mut rng, &ships)?;
        self.warp_ins.rng = rng;
        let Some(mark) = mark else {
            // Nothing of the defenders' to aim at: it holds, ready, and looks again.
            self.fleets[k].started = now;
            return Ok(());
        };
        let f = &mut self.fleets[k];
        f.stage = FleetStage::Marked;
        f.mark = mark;
        f.jump_at = now + FLEET_LEAD_TICKS;
        if let Some(site) = self.layout.sites.get(f.site as usize) {
            hud::fleet_marked(site, mark, ships.len() as u32, FLEET_LEAD_TICKS)?;
        }
        Ok(())
    }

    /// Where fleet `ships` warps in: over one of the defenders' structures (else an
    /// army on the ground), the first of a few tried whose ground round it keeps the
    /// whole fleet clear of the defenders' fields, else the first tried, field and all.
    fn fleet_mark(&self, rng: &mut Rng, ships: &[u32]) -> HostResult<Option<FxVec2>> {
        let targets = self.targets()?;
        let pool = if targets.structures.is_empty() {
            targets.armies
        } else {
            targets.structures
        };
        if pool.is_empty() {
            return Ok(None);
        }
        let mut at: Vec<(FxVec2, Fx)> = Vec::with_capacity(ships.len());
        for u in ships {
            if let Some(rec) = world::unit(*u)? {
                let radius = world::blueprint(rec.bp)?.map_or(Fx::ZERO, |b| Fx(b.hull_radius));
                at.push((world::pos(&rec), radius));
            }
        }
        let places: Vec<FxVec2> = at.iter().map(|a| a.0).collect();
        let middle = centre(&places);
        let reach = at
            .iter()
            .map(|(p, r)| p.distance(middle) + *r)
            .max()
            .unwrap_or(Fx::ZERO);
        let fields = self.fields()?;
        let mut first = None;
        for _ in 0..TRIES {
            let target = pool[rng.below(pool.len() as u32) as usize];
            first.get_or_insert(target);
            let turn = Angle(rng.below(1 << 16) as u16);
            if let Some(clear) = clear_ground(&self.map, target, target, reach, &fields, turn) {
                return Ok(Some(clear));
            }
        }
        Ok(first)
    }

    /// Marked, and its lead run out: its ships are given the jump to the mark, in
    /// their formation.
    fn fleet_jump(&mut self, k: usize, now: u32) -> HostResult<()> {
        let (ships, mark) = (self.fleets[k].ships.clone(), self.fleets[k].mark);
        world::ordered(host::order_warp(self.seats.engine, &ships, mark).map(|_| ()))?;
        let f = &mut self.fleets[k];
        f.stage = FleetStage::Warping;
        f.jump_at = now;
        Ok(())
    }

    /// Warping: once every ship is out of the warp (its jump order done), or the
    /// jump has run too long, the fleet attack-moves at the defenders and the
    /// Gatewright rests.
    fn fleet_arrived(&mut self, k: usize, now: u32) -> HostResult<()> {
        let f = &self.fleets[k];
        if now < f.jump_at + SPOOL_TICKS {
            return Ok(());
        }
        let mut out = true;
        for u in &f.ships {
            if let Some(rec) = world::unit(*u)? {
                out &= rec.flags & abi::unit::IDLE != 0;
            }
        }
        if !out && now < f.jump_at + WARP_TIMEOUT_TICKS {
            return Ok(());
        }
        let (ships, shaper, mark) = (f.ships.clone(), f.shaper, f.mark);
        hud::fleet_arrived(mark)?;
        self.send(&ships, Route::Free, false)?;
        let f = &mut self.fleets[k];
        f.field.extend(ships);
        f.ships.clear();
        f.stage = FleetStage::Resting;
        if let Some(n) = self.nodes.iter_mut().find(|n| n.unit == shaper) {
            n.next_fire = now + fleet_gap_ticks(n.level);
        }
        Ok(())
    }

    /// The fleet of the Gatewright whose unit is `shaper`.
    pub(crate) fn fleet_by(&self, shaper: u32) -> Option<&Fleet> {
        self.fleets.iter().find(|f| f.shaper == shaper)
    }
}
