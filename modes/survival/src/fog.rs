//! What the defenders are shown through the fog: the facility hides nothing.
//! Its heart and its print bays are always seen, a standing Shaper shows its
//! whole site, and after the last round has gone what is left of it is shown, so
//! the defenders can hunt the stragglers down and finish.
//!
//! Each standing reveal is given a life a little longer than the beat it is
//! renewed on, so nothing is left behind when a Shaper falls; a straggler's
//! follows it (`host::reveal_follow`) and ends with it.

use crate::{Phase, Survival, HZ};
use mc_core::{Fx, FxVec2};
use mc_mode_sdk::{host, HostError, HostResult};

/// Ticks between renewals of the standing reveals (heart, bays, Shaper sites).
const STANDING_EVERY: u32 = 5 * HZ;
/// Metres round the heart, a bay, a Shaper (at least) and a straggler that are shown.
const HEART_M: i32 = 600;
const BAY_M: i32 = 160;
const SITE_M: i32 = 160;
const STRAGGLER_M: i32 = 60;

impl Survival {
    /// Renews what the defenders are shown, each on its beat; all of it when `all`.
    pub(crate) fn reveal(&mut self, now: u32, all: bool) -> HostResult<()> {
        let seats = self.seats.defenders;
        let show = |at: FxVec2, metres: Fx, every: u32| {
            host::reveal_set(seats, at, metres, every + 1).map(|_| ())
        };
        if all || now.is_multiple_of(STANDING_EVERY) {
            show(self.heart, Fx::from_int(HEART_M), STANDING_EVERY)?;
            for b in &self.layout.bays {
                show(b.at, Fx::from_int(BAY_M), STANDING_EVERY)?;
            }
            // A standing Shaper shows its whole site, the ground its base grows into.
            for n in &self.nodes {
                let Some(site) = self.layout.sites.get(n.site as usize) else {
                    continue;
                };
                show(n.pos, site.room.max(Fx::from_int(SITE_M)), STANDING_EVERY)?;
            }
        }
        if self.phase == Phase::Final {
            self.follow_stragglers()?;
        }
        Ok(())
    }

    /// Every unit of the last round not yet followed is shown wherever it goes,
    /// until it dies. The host's table of reveals full, the rest go unshown: a
    /// round of thousands is hunted down by the ones it can show.
    fn follow_stragglers(&mut self) -> HostResult<()> {
        let seats = self.seats.defenders;
        while let Some(&u) = self.waves.get(self.followed) {
            match host::reveal_follow(seats, u, Fx::from_int(STRAGGLER_M), 0) {
                // A unit already dead needs no showing.
                Ok(_) | Err(HostError::NoSuch) => self.followed += 1,
                Err(HostError::Refused) => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}
