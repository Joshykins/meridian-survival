// What a round is made of: formations, each printed on one bay and sent
// together, and the round's heavy wave (squads of experimentals, one kind of
// unit to a squad). And the roster the rounds draw from.
//
// The roster is data: a bundle marks the units the engine sends with the
// blueprint tag `survival:wave`, its experimentals with `survival:heavy`, and the
// warships a Gatewright builds with `survival:fleet`
// (`bundles/survival/data/patches/survival.ron`). With no unit marked, the roster falls
// back to what a blueprint record shows: every mobile unit of another faction
// that is no builder, experimentals being those of T4 and up.

import root::layout::Domain;
import root::rules::{HeavyWave, SurvivalRules};
import root::world;
import math::{Fx, Rng};
import api::abi;
import api::{host, HostResult};

// `Formation::front` of one no front leads from: only a Shaper's platform takes it.
const NO_FRONT: u8 = u8::MAX;

const TAG_WAVE: @str = "survival:wave";
const TAG_HEAVY: @str = "survival:heavy";
const TAG_FLEET: @str = "survival:fleet";

// One formation: printed on one bay at once, mustered and sent as one block.
struct Formation [clone, debug, equal] {
    units: List<u32>,
    // Index into `Layout::fronts`, or `NO_FRONT`.
    front: u8,
    // A squad of the round's heavy wave.
    heavy: bool,
}

// A unit the engine can send.
struct Fighter [copy, debug, equal] {
    id: u32,
    faction: u32,
    tech: u8,
    // Materials, whole.
    cost: i64,
    domain: Domain,
    // Its collision radius.
    radius: Fx,
    // An experimental: it comes in the heavy waves, never in a formation.
    heavy: bool,
}

// Every unit the engine sends, in blueprint order.
struct Roster [clone, debug, default] {
    fighters: List<Fighter>,
    // The warships a Gatewright builds, the cheapest class first.
    fleet: List<Fighter>,
}

fn fighter(rec: @abi::BpRec, heavy: bool) -> Fighter {
    Fighter {
        id: rec.id,
        faction: rec.faction,
        tech: rec.tier.clamp(1, 5) as u8,
        cost: (Fx(rec.cost_materials).round_int().max(1)) as i64,
        domain: Domain::of(rec.flags, abi::bp::AIR, abi::bp::NAVAL),
        radius: Fx(rec.hull_radius),
        heavy,
    }
}

extend Roster {
    // The roster of this match's blueprints. `engine_faction` is the facility's:
    // its own units are never sent.
    fn read(engine_faction: u32) -> HostResult<Roster> {
        let mobile = |rec: @abi::BpRec| {
            rec.flags & (abi::bp::STRUCTURE | abi::bp::BUILDER) == 0 && rec.speed > 0
        };
        var fighters = List::new();
        let wave = host::bp_tagged(TAG_WAVE)?;
        let heavy = host::bp_tagged(TAG_HEAVY)?;
        if wave.is_empty() && heavy.is_empty() {
            var id = 0;
            while let Some(rec) = world::blueprint(id)? {
                if mobile(@rec) && rec.faction != engine_faction && rec.cost_materials > 0 {
                    fighters.push(fighter(@rec, rec.tier >= 4));
                }
                id += 1;
            }
        } else {
            for (ids, heavy) in [(@wave, false), (@heavy, true)] {
                for id in ids {
                    if let Some(rec) = world::blueprint(*id)?.filter(mobile) {
                        fighters.push(fighter(@rec, heavy));
                    }
                }
            }
            fighters.sort_by_key(|f| f.id);
            fighters.dedup_by_key(|f| f.id);
        }
        var fleet = List::new();
        for id in host::bp_tagged(TAG_FLEET)? {
            if let Some(rec) = world::blueprint(id)?.filter(mobile) {
                fleet.push(fighter(@rec, false));
            }
        }
        // Cost then id: a total order.
        fleet.sort_by_key(|f| (f.cost, f.id));
        Ok(Roster { fighters, fleet })
    }

    // One unit of the roster or the fleet roster.
    query get(id: u32) -> Option<@Fighter> {
        self.fighters.iter().chain(@self.fleet).find(|f| f.id == id)
    }

    // The tech of a unit (1 for one the roster does not know).
    query tech(id: u32) -> u8 {
        self.get(id).map_or(1, |f| f.tech)
    }

    // The collision radius of the biggest of `units`.
    query radius(units: @[u32]) -> Fx {
        units
            .iter()
            .filter_map(|u| self.get(*u))
            .map(|f| f.radius)
            .max()
            .unwrap_or(Fx::ZERO)
    }

    // The domain a unit fights in.
    query domain(id: u32) -> Domain {
        self.get(id).map_or(Domain::Land, |f| f.domain)
    }

    // Fighting units of `domain` up to `tier`, of any faction. Experimentals are
    // not in it: they come in the heavy waves (`heavies`).
    query light(domain: Domain, tier: u8) -> List<Fighter> {
        self.fighters
            .iter()
            .copied()
            .filter(|u| !u.heavy && u.domain == domain && u.tech <= tier)
            .collect()
    }

    // The T4 and T5 experimentals of `domain`.
    query heavies(domain: Domain) -> List<Fighter> {
        self.fighters
            .iter()
            .copied()
            .filter(|u| u.heavy && u.domain == domain && u.tech >= 4)
            .collect()
    }

    // Every warship a Gatewright may build at `tier`, the cheapest class first.
    query fleet(tier: u8) -> List<Fighter> {
        self.fleet
            .iter()
            .copied()
            .filter(|u| u.tech <= tier)
            .collect()
    }
}

// Shares of a round's budget: land carries most, then air, then the sea.
fn domain_weight(d: Domain) -> i64 {
    match d {
        Domain::Land => 60,
        Domain::Air => 25,
        Domain::Naval => 20,
    }
}

// Which ways a round can go: the fronts of each domain that attack, and whether
// ships have anywhere to be printed.
struct Lanes [clone, debug, default] {
    // Indices into `Layout::fronts` per domain (`Domain::index`), of the domains
    // the rules let attack.
    fronts: [List<u8>; 3],
    // The sea gate has slips, or a naval Shaper has a platform up.
    naval_bays: bool,
    naval_pads: bool,
}

extend Lanes {
    query open(rules: @SurvivalRules, d: Domain) -> bool {
        let lanes = !self.fronts[d.index()].is_empty();
        match d {
            // Ships print on the sea gate's slips (down a sea front) or a naval
            // Shaper's: while neither stands, a round has no naval share.
            Domain::Naval => rules.has(d) && ((self.naval_bays && lanes) || self.naval_pads),
            _ => lanes,
        }
    }

    // A formation with no front of its domain is one only a Shaper's platform takes.
    query pick(d: Domain, rng: ~Rng) -> u8 {
        let lane = @self.fronts[d.index()];
        if lane.is_empty() {
            NO_FRONT
        } else {
            lane[rng.below(lane.len() as u32) as usize]
        }
    }
}

// The formations of `round`, thrown with `rng`: the engine's own dice for the
// round it prints, dice of their own for a forecast.
fn plan_round(
    rules: @SurvivalRules,
    roster: @Roster,
    lanes: @Lanes,
    round: u16,
    rng: ~Rng,
) -> List<Formation> {
    let tier = rules.tier_at(round);
    let open: List<Domain> = Domain::ALL
        .into_iter()
        .filter(|d| lanes.open(rules, *d))
        .collect();
    let domains: List<Domain> = open
        .iter()
        .copied()
        .filter(|d| !roster.light(*d, tier).is_empty())
        .collect();
    var out = List::new();
    if let Some(wave) = rules.heavy_wave(round) {
        for (unit, n) in plan_heavy_wave(roster, @wave, @open, rng) {
            let front = lanes.pick(roster.domain(unit), rng);
            out.push(Formation {
                units: list[unit; n],
                front,
                heavy: true,
            });
        }
    }
    let budget = rules.formation_budget(round);
    let total: i64 = domains.iter().map(|d| domain_weight(*d)).sum();
    let size = rules.formation_size(round);
    for d in @domains {
        var left = budget * domain_weight(*d) / total.max(1);
        let pool = roster.light(*d, tier);
        var factions: List<u32> = pool.iter().map(|u| u.faction).collect();
        factions.sort_unstable();
        factions.dedup();
        var first = true;
        while left > 0 {
            // Most formations are one faction's; one in four mixes them.
            let pool: List<Fighter> = if factions.len() > 1 && rng.below(4) == 0 {
                pool.clone()
            } else {
                let f = factions[rng.below(factions.len() as u32) as usize];
                pool.iter().copied().filter(|u| u.faction == f).collect()
            };
            let kinds = pick_kinds(@pool, rng);
            var units = List::new();
            var k = 0;
            while units.len() < size {
                let u = kinds[k % kinds.len()];
                k += 1;
                // The domain's first formation always gets its first unit, so a
                // lean budget still sends something.
                if u.cost > left && !(first && units.is_empty()) {
                    break;
                }
                left -= u.cost;
                units.push(u.id);
            }
            if units.is_empty() {
                break;
            }
            first = false;
            out.push(Formation {
                units,
                front: lanes.pick(*d, rng),
                heavy: false,
            });
        }
    }
    out
}

// The squads of a heavy wave: (blueprint, how many). The wave splits into one to
// a few squads, more as it grows, each one kind of experimental of one faction;
// each squad is T5s at `t5_share` once T5 is open.
fn plan_heavy_wave(
    roster: @Roster,
    wave: @HeavyWave,
    domains: @[Domain],
    rng: ~Rng,
) -> List<(u32, usize)> {
    let pool: List<Fighter> = domains
        .iter()
        .flat_map(|d| roster.heavies(*d))
        .filter(|u| u.tech <= wave.top)
        .collect();
    if pool.is_empty() {
        return List::new();
    }
    // Heavies are counted at no less than the middle T4's price, so a cheap
    // experimental comes in the same numbers as the rest.
    var t4: List<i64> = pool
        .iter()
        .filter(|u| u.tech == 4)
        .map(|u| u.cost)
        .collect();
    t4.sort_unstable();
    let par = t4
        .get(t4.len() / 2)
        .copied()
        .unwrap_or_else(|| pool.iter().map(|u| u.cost).min().unwrap_or(1))
        .max(1);
    let floor = wave.floor as usize;
    let worth = (wave.value / par) as usize;
    let count = floor.max(worth);
    let squads = (1 + rng.below(1 + count as u32 / 4) as usize).min(count);
    let per_value = wave.value / squads as i64;
    let per_floor = floor.div_ceil(squads);
    var out = List::new();
    for _ in 0..squads {
        let t5 = wave.t5_share > 0 && rng.below(100) < wave.t5_share;
        let want = if t5 { 5 } else { 4 };
        let pick: List<@Fighter> = pool.iter().filter(|u| u.tech == want).collect();
        let pick = if pick.is_empty() {
            pool.iter().collect()
        } else {
            pick
        };
        let u = pick[rng.below(pick.len() as u32) as usize];
        let n = (per_value / u.cost.max(par)) as usize;
        // A squad of T4s meets the floor; a T5 counts for more and comes as it is paid for.
        let n = if u.tech >= 5 {
            n.max(1)
        } else {
            n.max(per_floor)
        };
        out.push((u.id, n));
    }
    out
}

// The kinds of unit one formation is made of: a core of the newest tier the
// pool has, and up to two more, mostly of that tier, some of the ones below.
fn pick_kinds(pool: @[Fighter], rng: ~Rng) -> List<Fighter> {
    let top = pool.iter().map(|u| u.tech).max().unwrap_or(1);
    let newest: List<Fighter> = pool.iter().copied().filter(|u| u.tech == top).collect();
    let older: List<Fighter> = pool.iter().copied().filter(|u| u.tech < top).collect();
    var kinds = list[newest[rng.below(newest.len() as u32) as usize]];
    for _ in 0..rng.below(3) {
        let from = if older.is_empty() || rng.below(10) < 7 {
            @newest
        } else {
            @older
        };
        let u = from[rng.below(from.len() as u32) as usize];
        if !kinds.iter().any(|k| k.id == u.id) {
            kinds.push(u);
        }
    }
    kinds
}

// Units per domain and tech of a plan.
fn tally(roster: @Roster, plan: @[Formation]) -> [[u16; 5]; 3] {
    var out = [[0u16; 5]; 3];
    for b in plan.iter().flat_map(|f| f.units.iter()) {
        let t = (roster.tech(*b).clamp(1, 5) - 1) as usize;
        let c = ~out[roster.domain(*b).index()][t];
        *c = c.saturating_add(1);
    }
    out
}

// The heavy wave of a plan: each squad's kind and size, in the plan's order.
fn heavy_squads(plan: @[Formation]) -> List<(u32, u16)> {
    plan.iter()
        .filter(|f| f.heavy)
        .filter_map(|f| {
            Some((
                *f.units.first()?,
                f.units.len().min(u16::MAX as usize) as u16,
            ))
        })
        .collect()
}

// A unit of the newest tier in `roster` that is not in `have`, if there is one;
// else of any tier.
fn newest_new(roster: @[Fighter], have: @[u32], rng: ~Rng) -> Option<u32> {
    let fresh: List<@Fighter> = roster.iter().filter(|u| !have.contains(@u.id)).collect();
    let top = fresh.iter().map(|u| u.tech).max()?;
    let pick: List<u32> = fresh
        .iter()
        .filter(|u| u.tech == top)
        .map(|u| u.id)
        .collect();
    Some(pick[rng.below(pick.len() as u32) as usize])
}
