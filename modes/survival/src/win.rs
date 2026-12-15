//! How a match of Survival ends, and what the match's own program can read of
//! it. The defenders win when the last round has gone and none of it is left;
//! they lose when every one of them is out. The mission bridge carries
//! `mode.round`, `mode.phase` (`Phase`'s numbers) and `mode.nodes_destroyed`, so
//! a map's mission can hang objectives on them.

use crate::world;
use crate::{hud, Phase, Survival, HZ};
use mc_mode_sdk::mc_mode::ModeEvent;
use mc_mode_sdk::{host, HostResult};

/// The mission variables the mode keeps.
const VAR_ROUND: &str = "mode.round";
const VAR_PHASE: &str = "mode.phase";
const VAR_NODES_DESTROYED: &str = "mode.nodes_destroyed";

/// Writes the mission variables. Called when one changes.
pub(crate) fn publish(s: &Survival) -> HostResult<()> {
    host::mission_var_set(VAR_ROUND, s.round as i64)?;
    host::mission_var_set(VAR_PHASE, s.phase as i64)?;
    host::mission_var_set(VAR_NODES_DESTROYED, s.nodes_destroyed as i64)
}

/// The last round has gone and none of it is left: the defenders win.
pub(crate) fn check_won(s: &mut Survival, now: u32) -> HostResult<()> {
    // The units sent are counted off as they die: every tick once the last round
    // has gone, when the count decides the match, and once a second before that,
    // when nothing reads it (a lookup a unit a tick is fuel a late round needs).
    if s.phase == Phase::Final || now.is_multiple_of(HZ) {
        let mut left = Vec::with_capacity(s.waves.len());
        for u in &s.waves {
            if world::alive(*u)? {
                left.push(*u);
            }
        }
        s.waves = left;
    }
    if s.phase != Phase::Final || !s.waves.is_empty() || !s.mustered.is_empty() {
        return Ok(());
    }
    s.phase = Phase::Won;
    publish(s)?;
    let winners = s.seats.alive()?;
    if winners == 0 || s.fallen {
        return Ok(());
    }
    hud::survived(s.round)?;
    host::emit(&ModeEvent::Victory { seats: winners })
}

/// Every defender is out: the facility's side has the match.
pub(crate) fn fallen(s: &Survival) -> HostResult<()> {
    host::emit(&ModeEvent::Defeat {
        seats: s.seats.defenders,
    })
}
