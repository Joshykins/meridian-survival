//! A Shaper's foot: the ground its tower stands on grows with it. As its built
//! height climbs (`Node::height`) the foot spreads (`rules::shaper_foot`, a disc
//! of 30 m at level 1 to about 180 m at level 20 for a printer), and the game
//! blocks the ground under it and shoves what stands there out (`foot_set`), so
//! the bigger tower is walked round, built round and shot at as the bigger thing
//! it is.
//!
//! A piece of its own base standing where the foot spreads to unravels back into
//! it, to be raised again further out (`base::slot_at`, which places pieces past
//! the foot of the Shaper's level). Any other structure in the way holds the foot
//! where it is until it is gone: structures are never moved. When the Shaper dies
//! its foot goes with it.

use crate::rules::shaper_foot;
use crate::world;
use crate::Survival;
use mc_core::Fx;
use mc_mode_sdk::abi;
use mc_mode_sdk::{host, HostError, HostResult};

/// Metres across a path cell: a foot grows a whole cell at a time, so the ground
/// is blocked again as a cell's worth comes, not every tick.
const CELL_M: i32 = 8;

/// The foot a Shaper standing `height` tall is due: `rules::shaper_foot` in whole cells.
pub(crate) fn foot_due(kind: crate::layout::SiteKind, height: Fx) -> Fx {
    let cell = Fx::from_int(CELL_M);
    Fx::from_int((shaper_foot(kind, height) / cell).floor_int()) * cell
}

impl Survival {
    /// Every standing Shaper's foot spreads toward its built height's: the new ring
    /// of ground is blocked and whatever stands on it is shoved out; a structure
    /// there holds it.
    pub(crate) fn feet(&mut self) -> HostResult<()> {
        for i in 0..self.nodes.len() {
            let n = &self.nodes[i];
            if !n.raised {
                continue;
            }
            let want = foot_due(n.kind, n.height);
            if want <= n.foot {
                continue;
            }
            if !world::alive(n.unit)? {
                continue;
            }
            self.unravel_pieces_on(i, want)?;
            if self.structure_on(i, want)? {
                continue;
            }
            match host::foot_set(self.nodes[i].unit, want) {
                Ok(()) => self.nodes[i].foot = want,
                // Something the mode cannot see holds it: it tries again next tick.
                Err(HostError::Blocked | HostError::Refused) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Pieces of Shaper `i`'s own base standing within `reach` of it unravel back
    /// into it (its base raises them again past the foot, `base::slot_at`).
    fn unravel_pieces_on(&mut self, i: usize, reach: Fx) -> HostResult<()> {
        let at = self.nodes[i].pos;
        let mut keep = Vec::with_capacity(self.nodes[i].pieces.len());
        for p in self.nodes[i].pieces.clone() {
            let Some(rec) = world::unit(p.unit)? else {
                continue;
            };
            let radius = world::blueprint(rec.bp)?.map_or(Fx::ZERO, |b| Fx(b.hull_radius));
            if world::pos(&rec).distance(at) - radius < reach {
                // Gone on purpose, not lost: no wait before it is raised again.
                world::unravel(p.unit)?;
            } else {
                keep.push(p);
            }
        }
        self.nodes[i].pieces = keep;
        Ok(())
    }

    /// Whether a structure other than Shaper `i` stands within `reach` of it.
    fn structure_on(&self, i: usize, reach: Fx) -> HostResult<bool> {
        let n = &self.nodes[i];
        // Out past the reach by the biggest structure's half-width, then each by its own.
        let far = reach + Fx::from_int(200);
        for u in world::units_near(u32::MAX, abi::unit::STRUCTURE, n.pos, far)? {
            if u.id == n.unit {
                continue;
            }
            let radius = world::blueprint(u.bp)?.map_or(Fx::ZERO, |b| Fx(b.hull_radius));
            if world::query_pos(&u).distance(n.pos) - radius < reach {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::SiteKind;

    #[test]
    fn a_foot_grows_in_whole_cells() {
        // 30 m at level 1's height: three whole cells.
        assert_eq!(
            foot_due(SiteKind::Printer, Fx::from_int(60)),
            Fx::from_int(24)
        );
        let tall = foot_due(SiteKind::Printer, Fx::from_int(1160));
        assert_eq!(tall, Fx::from_int(200));
        assert_eq!(tall.raw() % Fx::from_int(CELL_M).raw(), 0);
        assert!(foot_due(SiteKind::Fleet, Fx::from_int(1160)) <= Fx::from_int(180));
    }
}
