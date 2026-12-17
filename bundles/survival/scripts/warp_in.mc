// A Seedcaster's warp-ins (Shapers raised as `SiteKind::Artillery`). On a beat
// that quickens with its level it marks a volley of places beside something of
// the defenders' (a structure, six in ten, or an army on the ground), each
// announced to every side with its countdown from the moment it is chosen
// (`marks`). When the countdown runs out the squad warps in at the mark: a
// modest shock where it comes out, and its units come out of the warp all but
// whole, finished in a moment, then attack-move at the defenders.
//
// A defender's warp dampening field (a finished structure whose blueprint
// carries the tag `survival:damper`) is the counter, with the Seedcaster itself:
//
// - No mark falls in a field, and no squad stands in one. A target inside a field
//   has its mark moved to the nearest ground clear of every field, no further than
//   `WARP_REACH` from it; with no such ground another target is tried, and with
//   none left the volley is held (`Hold::Dampened`, "Dampened" on the HUD).
// - A field that comes up over a mark already announced cancels it: that squad is
//   lost.
//
// Squad size, heavies, squads a volley, the beat, the countdown and the shock grow
// with the level (`rules`); a squad is made of the Seedcaster's products, which it
// takes on as it levels like a printing Shaper.

import root::layout::SiteKind;
import root::plan::Roster;
import root::print::{block, centre, Job, Route};
import root::rules::{
    arrival_shock, squad_size, squads_per_volley, volley_ticks, warp_in_ticks, WARP_IN_PRINT_TICKS,
    WARP_IN_WHOLE,
};
import root::world::{self, NO_UNIT};
import root::{hud, Hold, Spot, Survival, HZ};
import math::{Angle, Fx, FxVec2, Rng};
import api::abi;
import api::host::Crush;
import api::{host, HostResult};

// Ticks a held volley waits before it tries again.
const HELD_RETRY_TICKS: u32 = 5 * HZ;
// Metres from the thing it is aimed at a mark falls: beside it, not on it.
const NEAR: (i32, i32) = (40, 120);
// Metres the ground a squad can stand on may lie from the mark.
const LAND_REACH: i32 = 150;
// Targets tried for one mark before the volley gives up on it. A bound on the search.
const TRIES: usize = 8;
// Metres from the target a mark moved out of a field may go: one dampener's field
// (1600 m) pushes a squad to its edge, two overlapping hold it off.
const WARP_REACH: i32 = 2000;
// Metres past a field's edge a moved mark keeps, and between a squad's edge and a field.
const EDGE: i32 = 24;
// Rings of ground tried round a target in a field, and metres between them (out to
// `WARP_REACH`), sixteen points a ring. A bound on the search.
const RINGS: i32 = 8;
const RING_STEP: i32 = WARP_REACH / RINGS;
// Ticks between looks for a field come up over a mark: twice a second.
const CANCEL_EVERY: u32 = 5;

// A squad marked to warp in.
struct WarpIn [clone, debug] {
    site: u8,
    // The mark, on the ground.
    at: FxVec2,
    // The way the squad faces as it comes out: on from the Seedcaster.
    heading: Angle,
    // Where each of `squad` comes out.
    places: List<FxVec2>,
    // Metres round the mark the squad stands in: no field may reach inside it.
    reach: Fx,
    // The tick it comes in.
    arrive: u32,
    squad: List<u32>,
    // Its Seedcaster's level when it marked it: the shock's.
    level: u16,
}

// Every squad marked and not yet in, and the auxiliary Shapers' own dice.
struct WarpIns [clone, debug] {
    pending: List<WarpIn>,
    // The auxiliary Shapers' own dice (warp-in, warhead and fleet marks), so their
    // aim never changes what the rounds plan.
    rng: Rng,
}

extend WarpIns {
    fn new(seed: u64) -> WarpIns {
        WarpIns {
            pending: List::new(),
            rng: Rng::new(seed),
        }
    }
}

// A warp dampening field of the defenders': its middle and radius.
struct Field [copy, debug] {
    at: FxVec2,
    radius: Fx,
}

// The first field reaching within `reach` of `p`, if any.
fn field_over(fields: @[Field], p: FxVec2, reach: Fx) -> Option<@Field> {
    fields.iter().find(|f| {
        let r = f.radius + reach + Fx::from_int(EDGE);
        f.at.distance_sq(p) < r * r
    })
}

// What looking for a mark came to.
enum Found {
    At(FxVec2),
    // Every target tried lay in the defenders' fields, too deep to move out of.
    Dampened,
    // Nothing to aim at, or no ground near what was tried.
    Nothing,
}

// What the auxiliary Shapers aim at: the defenders' structures, and their units
// on the ground.
struct Targets {
    structures: List<FxVec2>,
    armies: List<FxVec2>,
}

// Metres from the middle of a squad of `units` laid out as a block
// (`print::block`) to the far edge of its furthest unit.
fn squad_reach(roster: @Roster, units: @[u32]) -> Fx {
    let radius = roster.radius(units);
    let spots = block(units.len(), radius, FxVec2::ZERO, Angle::ZERO);
    let mid = centre(@spots);
    let far = spots
        .iter()
        .map(|p| p.distance(mid))
        .max()
        .unwrap_or(Fx::ZERO);
    far + radius
}

// `p` if a squad `reach` across can stand there clear of every field; else the
// nearest place to it that can, no further than `WARP_REACH` from `target`: each
// field's edge straight out from `p`, and rings of points round `p`. None when
// there is none. `turn` picks the way out of a field whose middle is `p` itself.
fn clear_ground(
    map: @abi::MapRec,
    target: FxVec2,
    p: FxVec2,
    reach: Fx,
    fields: @[Field],
    turn: Angle,
) -> Option<FxVec2> {
    if field_over(fields, p, reach).is_none() {
        return Some(p);
    }
    let most = Fx::from_int(WARP_REACH);
    var best: Option<(Fx, FxVec2)> = None;
    var consider = |q: FxVec2| {
        let q = world::clamp_to_map(map, q);
        if q.distance(target) > most || field_over(fields, q, reach).is_some() {
            return;
        }
        let d = q.distance_sq(p);
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, q));
        }
    };
    for f in fields {
        let out = if f.at == p {
            FxVec2::from_angle(turn)
        } else {
            (p - f.at).normalize()
        };
        consider(f.at + out * (f.radius + reach + Fx::from_int(EDGE * 2)));
    }
    for ring in 1..=RINGS {
        for k in 0..16u16 {
            // Sixteen ways round, each ring turned half a step on from the last.
            let step = k
                .wrapping_mul(4096)
                .wrapping_add((ring as u16).wrapping_mul(2048));
            let angle = Angle(turn.0.wrapping_add(step));
            consider(p + FxVec2::from_angle(angle) * Fx::from_int(ring * RING_STEP));
        }
    }
    best.map(|b| b.1)
}

extend Survival {
    // A tick of the Seedcasters: marks a field has come up over are cancelled,
    // squads due come in, and Seedcasters due mark their next volley.
    update warp_in_tick(now: u32) -> HostResult<()> {
        if now.is_multiple_of(CANCEL_EVERY) {
            self.warp_ins_dampened()?;
        }
        self.warp_ins_arrive(now)?;
        let due: List<usize> = (0..self.nodes.len())
            .filter(|@i| {
                let n = @self.nodes[i];
                n.raised && now >= n.next_fire && n.kind == SiteKind::Artillery
            })
            .collect();
        for i in due {
            self.volley(i, now)?;
        }
        Ok(())
    }

    // The defenders' warp dampening fields up now: every finished dampener of theirs.
    query fields() -> HostResult<List<Field>> {
        if self.kit.dampers.is_empty() {
            return Ok(List::new());
        }
        let built = abi::unit::BUILT | abi::unit::STRUCTURE;
        Ok(world::units(self.seats.defenders, built, 0)?
            .iter()
            .filter_map(|u| {
                self.kit.damper(u.bp).map(|radius| Field {
                    at: world::query_pos(u),
                    radius,
                })
            })
            .collect())
    }

    // The defenders' structures and their units on the ground.
    query targets() -> HostResult<Targets> {
        let (mut structures, mut armies) = (List::new(), List::new());
        for u in world::units(self.seats.defenders, abi::unit::BUILT, abi::unit::AIR)? {
            if u.flags & abi::unit::STRUCTURE != 0 {
                structures.push(world::query_pos(@u));
            } else {
                armies.push(world::query_pos(@u));
            }
        }
        Ok(Targets { structures, armies })
    }

    // Shaper `i` marks a volley: a squad a mark, each its own. One with nowhere
    // outside the defenders' fields to go holds the volley there, and it tries
    // again shortly.
    update volley(i: usize, now: u32) -> HostResult<()> {
        let n = self.nodes[i].clone();
        let Some(shaper) = world::unit(n.unit)? else {
            return Ok(());
        };
        let from = world::pos(@shaper);
        let squad = self.batch_of(@n, squad_size);
        let reach = squad_reach(@self.roster, @squad) + Fx::from_int(EDGE);
        let fields = self.fields()?;
        let targets = self.targets()?;
        var rng = self.warp_ins.rng;
        var marks: List<(FxVec2, List<FxVec2>, Angle)> = List::new();
        var hold = Hold::None;
        for _ in 0..squads_per_volley(n.level) {
            if squad.is_empty() {
                break;
            }
            let taken: List<FxVec2> = marks.iter().map(|m| m.0).collect();
            let mark = match self.warp_mark(~rng, reach, @taken, @fields, @targets) {
                Found::At(at) => at,
                Found::Dampened => {
                    hold = Hold::Dampened;
                    break;
                }
                Found::Nothing => break,
            };
            let heading = (mark - from).angle();
            let places = self.formation_places(@squad, mark, heading)?;
            // A unit the ground pushed into a field: this mark will not do.
            let roster = @self.roster;
            if places.iter().zip(@squad).any(|(p, b)| {
                field_over(@fields, *p, roster.radius(single(b))).is_some()
            }) {
                hold = Hold::Dampened;
                break;
            }
            marks.push((mark, places, heading));
        }
        let ticks = warp_in_ticks(n.level);
        let units = squad.len() as u32;
        for (mark, places, heading) in @marks {
            self.warp_ins.pending.push(WarpIn {
                site: n.site,
                at: *mark,
                heading: *heading,
                places: places.clone(),
                reach,
                arrive: now + ticks,
                squad: squad.clone(),
                level: n.level,
            });
        }
        if let (Some(first), Some(site)) = (marks.first(), self.layout.sites.get(n.site as usize)) {
            hud::warp_in_marked(site, first.0, units, ticks)?;
        }
        self.warp_ins.rng = rng;
        let node = ~self.nodes[i];
        node.hold = hold;
        node.next_fire = if hold != Hold::None && marks.is_empty() {
            now + HELD_RETRY_TICKS
        } else {
            now + volley_ticks(n.level)
        };
        Ok(())
    }

    // A mark beside something of the defenders': six in ten at a structure, the rest
    // at an army on the ground, each a little way off it on ground a squad can stand
    // on, its `reach` clear of every field, and not within two reaches of a mark
    // already chosen. A target in a field has its mark moved out (`clear_ground`).
    query warp_mark(
        rng: ~Rng,
        reach: Fx,
        taken: @[FxVec2],
        fields: @[Field],
        targets: @Targets,
    ) -> Found {
        let (structures, armies) = (@targets.structures, @targets.armies);
        let apart = reach * 2;
        var dampened = false;
        for _ in 0..TRIES {
            let structure = armies.is_empty() || (!structures.is_empty() && rng.below(10) < 6);
            let pool = if structure { structures } else { armies };
            if pool.is_empty() {
                return Found::Nothing;
            }
            let target = pool[rng.below(pool.len() as u32) as usize];
            let turn = Angle(rng.below(1 << 16) as u16);
            let off = Fx::from_int(NEAR.0 + rng.below((NEAR.1 - NEAR.0) as u32) as i32);
            let first = world::clamp_to_map(@self.map, target + FxVec2::from_angle(turn) * off);
            let Some(mark) = clear_ground(@self.map, target, first, reach, fields, turn) else {
                dampened = true;
                continue;
            };
            let Some(ground) = world::nearest_passable(abi::layer::LAND, mark, LAND_REACH)
                .filter(|p| p.distance(mark) <= Fx::from_int(LAND_REACH))
            else {
                continue;
            };
            if field_over(fields, ground, reach).is_some() {
                dampened = true;
                continue;
            }
            if taken.iter().all(|t| t.distance(ground) >= apart) {
                return Found::At(ground);
            }
        }
        if dampened {
            Found::Dampened
        } else {
            Found::Nothing
        }
    }

    // Marks a defender's field has come up over since they were announced are
    // cancelled: those squads are lost.
    update warp_ins_dampened() -> HostResult<()> {
        if self.warp_ins.pending.is_empty() {
            return Ok(());
        }
        let fields = self.fields()?;
        if fields.is_empty() {
            return Ok(());
        }
        let pending = take(~self.warp_ins.pending);
        var keep = List::with_capacity(pending.len());
        for w in pending {
            if field_over(@fields, w.at, w.reach).is_none() {
                keep.push(w);
            } else if let Some(site) = self.layout.sites.get(w.site as usize) {
                hud::warp_in_cancelled(site, w.at, w.squad.len() as u32)?;
            }
        }
        self.warp_ins.pending = keep;
        Ok(())
    }

    // Squads whose countdown is over come in: the shock where they come out, and
    // the squad out of the warp all but whole.
    update warp_ins_arrive(now: u32) -> HostResult<()> {
        let (due, pending): (List<WarpIn>, List<WarpIn>) = take(~self.warp_ins.pending)
            .into_iter()
            .partition(|w| now >= w.arrive);
        self.warp_ins.pending = pending;
        for w in due {
            let (radius, damage) = arrival_shock(w.level);
            // One tick of a well's crush where it comes out: the defenders' domes
            // first, then what they do not cover, the same to its edge; aircraft are
            // spared.
            host::area_crush(@Crush {
                seat: self.seats.engine,
                source: None,
                at: w.at,
                z: host::map_height(w.at),
                radius,
                per_tick: damage,
                edge: Fx::ONE,
                aircraft: None,
                everyone: false,
            })?;
            hud::warp_in_arrived(w.at)?;
            let job = Job {
                spot: Spot::WarpIn,
                source: NO_UNIT,
                route: Route::Free,
                round: false,
                ticks: WARP_IN_PRINT_TICKS,
                done: WARP_IN_PRINT_TICKS * WARP_IN_WHOLE.0 / WARP_IN_WHOLE.1,
            };
            self.print_at(@w.squad, @w.places, w.heading, job, now)?;
        }
        Ok(())
    }
}
