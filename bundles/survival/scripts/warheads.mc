// An Unmaker's warheads (Shapers on `SiteKind::Nuke` sites). An Unmaker raises
// silos behind itself (`PieceKind::Silo`, more as it levels: `shaper_silos`), and
// each silo is an ordinary nuclear launcher that grows with its Unmaker's level
// by its blueprint's `growth` block: more warheads held, each assembled sooner, a
// bigger blast. Whenever a silo holds a warhead and the Unmaker's launch gap
// (`launch_gap_ticks`) has run, the Unmaker gives it a mark: the defenders'
// densest knot of structures (else of units on the ground) that no warhead of
// its is already bound for. From there the warhead is any other: the defenders'
// anti-nukes shoot it down as they would any enemy's, and its mark is shown to
// them from launch.

import root::layout::SiteKind;
import root::rules::launch_gap_ticks;
import root::world::{self, PieceKind};
import root::{hud, Survival, HZ};
import math::{Fx, FxVec2, Rng};
import api::{host, HostResult};

// Places tried as a warhead's mark; the densest wins. A bound on the search.
const CANDIDATES: usize = 48;
// Ticks an Unmaker with nothing to launch (or nothing to aim at) waits to look again.
const RETRY_TICKS: u32 = 2 * HZ;
// Ticks a warhead's mark is held as one it is bound for, and shown to the
// defenders: longer than the flight across the widest map.
const FLIGHT_TICKS: u32 = 90 * HZ;

// A mark a warhead is bound for.
struct Bound [copy, debug] {
    at: FxVec2,
    // The tick it is forgotten.
    until: u32,
}

// Metres a warhead of `silo` reaches: its blast at the silo's level (its
// blueprint's `growth` block), as the host reads it.
fn blast_reach(silo: u32) -> HostResult<Fx> {
    Ok(Fx(host::unit_grown(silo)?.blast_radius))
}

// Where a warhead of `radius` does the defenders most harm: of up to
// `CANDIDATES` of the places in `pool`, the one with the most of them within the
// blast, none within a blast of a mark in `taken`.
fn densest(pool: @[FxVec2], taken: @[FxVec2], radius: Fx, rng: ~Rng) -> Option<FxVec2> {
    let open: List<FxVec2> = pool
        .iter()
        .copied()
        .filter(|p| taken.iter().all(|t| t.distance(*p) > radius))
        .collect();
    if open.is_empty() {
        return None;
    }
    let picks: List<FxVec2> = if open.len() <= CANDIDATES {
        open.clone()
    } else {
        (0..CANDIDATES)
            .map(|_| open[rng.below(open.len() as u32) as usize])
            .collect()
    };
    let reach = radius * radius;
    picks
        .iter()
        .enumerate()
        .map(|(k, c)| {
            let hits = pool.iter().filter(|p| p.distance_sq(*c) <= reach).count();
            (Reverse(hits), k, *c)
        })
        .min_by_key(|(hits, k, _)| (*hits, *k))
        .map(|(_, _, c)| c)
}

extend Survival {
    // Unmakers whose launch gap has run give a silo holding a warhead its mark.
    update warhead_tick(now: u32) -> HostResult<()> {
        self.warheads.retain(|b| b.until > now);
        let due: List<usize> = (0..self.nodes.len())
            .filter(|@i| {
                let n = @self.nodes[i];
                n.raised && now >= n.next_fire && n.kind == SiteKind::Nuke
            })
            .collect();
        for i in due {
            let level = self.nodes[i].level;
            self.nodes[i].next_fire = now + RETRY_TICKS;
            let Some(silo) = self.ready_silo(i)? else {
                continue;
            };
            let radius = blast_reach(silo)?;
            let targets = self.targets()?;
            let pool = if targets.structures.is_empty() {
                targets.armies
            } else {
                targets.structures
            };
            let taken: List<FxVec2> = self.warheads.iter().map(|b| b.at).collect();
            var rng = self.warp_ins.rng;
            let mark = densest(@pool, @taken, radius, ~rng);
            self.warp_ins.rng = rng;
            let Some(mark) = mark else {
                continue;
            };
            // A silo that will not launch (its warhead taken since) is asked again.
            if host::order_nuke(self.seats.engine, silo, mark).is_err() {
                continue;
            }
            self.warheads.push(Bound {
                at: mark,
                until: now + FLIGHT_TICKS,
            });
            hud::warhead_launched(self.seats.defenders, mark, radius)?;
            self.nodes[i].next_fire = now + launch_gap_ticks(level);
        }
        Ok(())
    }

    // The standing silo of Unmaker `i` with the most warheads ready (ties: the
    // lowest id); None when none holds one.
    query ready_silo(i: usize) -> HostResult<Option<u32>> {
        var best: Option<(Reverse<u32>, u32)> = None;
        for p in self.nodes[i]
            .pieces
            .iter()
            .filter(|p| p.kind == PieceKind::Silo && p.raised)
        {
            if !world::alive(p.unit)? {
                continue;
            }
            for l in host::unit_launchers(p.unit)? {
                let key = (Reverse(l.loaded), p.unit);
                if l.loaded > 0 && best.is_none_or(|b| key < b) {
                    best = Some(key);
                }
            }
        }
        Ok(best.map(|(_, silo)| silo))
    }
}
