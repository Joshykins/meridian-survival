// The print bays: each takes a whole formation and prints it at once, its
// units laid out in their block on the bay's apron and out past its doors,
// then the formation musters at the head of its front, and when the round's
// last formation is out the round goes together.
//
// A print is a construction site the mode builds up itself (`world::build_up`)
// and finishes where it stands when it is done (`world::complete`): the unit
// keeps its id from the first beam to the front.

import root::layout::Domain;
import root::world::{self, NO_UNIT};
import root::{hud, Muster, Phase, Print, Spot, Survival, HZ};
import math::{Angle, Fx, FxVec2};
import api::abi;
import api::{host, HostResult};

// The way a group of the engine's units goes before it turns on the defenders.
enum Route [copy, debug, equal] {
    // Down a front (index into `Layout::fronts`).
    Front(usize),
    // Down a Shaper site's path (index into `Layout::sites`).
    Site(usize),
    // Straight at them (ships: down the nearest sea front).
    Free,
    // Nowhere yet: a Gatewright's fleet, which it sends itself (`fleet`).
    Held,
}

// How a formation is printed (`Survival::print_at`).
struct Job [copy, debug] {
    spot: Spot,
    // The Shaper whose beam prints it; `NO_UNIT` on a bay or out of a warp.
    source: u32,
    route: Route,
    // Printed for the round: it musters and goes with it.
    round: bool,
    // Ticks the whole print takes, and how many of them are done as it starts (a
    // squad warped in comes out all but whole).
    ticks: u32,
    done: u32,
}

// A place a round's formation may be printed (`Survival::spots`).
struct PrintSpot {
    spot: Spot,
    // What it prints: Land (land units and aircraft), Air (an aerie: aircraft),
    // Naval (ships; a naval site's platform takes aircraft too).
    domain: Domain,
    // The biggest unit it takes; zero for any.
    max_radius: Fx,
    // The Shaper site whose platform it is.
    site: Option<u8>,
    // The Shaper printing on it; `NO_UNIT` for a bay.
    source: u32,
}

extend PrintSpot {
    // Room for a unit of `radius`, as a sort key: the smaller, the better the fit.
    query room(radius: Fx) -> Option<Fx> {
        if self.max_radius == Fx::ZERO {
            Some(Fx::from_int(1 << 20))
        } else if radius <= self.max_radius {
            Some(self.max_radius)
        } else {
            None
        }
    }
}

// A ship's goal is open water no further than this from a defender (m).
const SEA_GOAL_REACH: i32 = 500;
// Metres a unit sent with its block keeps from the block's middle, at most: a
// straggler far from the rest goes to the way point itself.
const BLOCK_REACH: i32 = 200;

// Ticks to print a unit of `tech` and collision `radius`: a second more for
// every 4 m of radius, so a capital ship takes most of a minute.
fn print_ticks(tech: u8, radius: Fx) -> u32 {
    (3 + 2 * tech as u32 + radius.round_int().max(0) as u32 / 4) * HZ
}

// Where `n` units of up to `radius` stand in a block whose front row is
// centred on `at`, facing `heading`, the further rows ahead of it: wider than
// deep, the way the block will march.
fn block(n: usize, radius: Fx, at: FxVec2, heading: Angle) -> List<FxVec2> {
    var cols = 1;
    while cols * cols < 2 * n {
        cols += 1;
    }
    let cols = cols.min(n.max(1));
    let gap = (radius * 2 + Fx::from_int(8)).max(Fx::from_int(16));
    let ahead = FxVec2::from_angle(heading);
    let across = FxVec2::new(-ahead.y, ahead.x);
    (0..n)
        .map(|i| {
            let (row, col) = (i / cols, i % cols);
            let in_row = cols.min(n - row * cols);
            let off = Fx::ratio(2 * col as i64 - (in_row as i64 - 1), 2);
            at + across * (gap * off) + ahead * (gap * Fx::from_int(row as i32))
        })
        .collect()
}

// The middle of `points`.
fn centre(points: @[FxVec2]) -> FxVec2 {
    let n = points.len().max(1) as i32;
    let sum = points.iter().fold(FxVec2::ZERO, |a, b| a + *b);
    FxVec2::new(sum.x / n, sum.y / n)
}

extend Survival {
    // Ticks to print a whole formation at once: its slowest unit's time, and a
    // quarter of that again for every unit after the first.
    query formation_ticks(units: @[u32]) -> u32 {
        let one = units
            .iter()
            .filter_map(|b| self.roster.get(*b))
            .map(|u| print_ticks(u.tech, u.radius))
            .max()
            .unwrap_or(HZ);
        one + one * units.len().saturating_sub(1) as u32 / 4
    }

    // Hands queued formations to free print spots: the facility's bays, and
    // the platforms of the Shapers standing. Ships go to the sea gate's slips
    // or a naval site's; aircraft to the aeries, else any bay or platform;
    // land units to the halls' bays or a land site's platforms. Of those, the
    // smallest free one that fits the formation's biggest unit, so the great
    // ones wait for the great units; a unit too big for every spot takes the
    // biggest. A formation printed on a bay goes down its front, one printed on
    // a platform down its site's path.
    update bays(now: u32) -> HostResult<()> {
        if self.queue.is_empty() {
            return Ok(());
        }
        let spots = self.spots()?;
        var queue = take(~self.queue);
        var i = 0;
        while i < queue.len() {
            let Some(lead) = queue[i].units.first().copied() else {
                queue.remove(i);
                continue;
            };
            let domain = self.roster.domain(lead);
            let has_front = (queue[i].front as usize) < self.layout.fronts.len();
            let takes = |p: @PrintSpot| {
                (has_front || matches(p.spot, Spot::Pad(_)))
                    && match domain {
                        Domain::Naval => p.domain == Domain::Naval,
                        Domain::Air => p.domain != Domain::Naval || matches(p.spot, Spot::Pad(_)),
                        Domain::Land => p.domain == Domain::Land,
                    }
            };
            let radius = self.roster.radius(@queue[i].units);
            if !spots.iter().any(takes) {
                // Nowhere prints it, now or later: the formation is not sent. The
                // round's count on the HUD is of what was printed.
                queue.remove(i);
                continue;
            }
            let fits_any = spots.iter().any(|p| takes(p) && p.room(radius).is_some());
            let room = |p: @PrintSpot| {
                if fits_any {
                    p.room(radius)
                } else {
                    // Too big for all of them: the biggest will do.
                    Some(Fx::from_int(1 << 20) - p.room(Fx::ZERO).unwrap_or(Fx::ZERO))
                }
            };
            let Some(k) = (0..spots.len())
                .filter(|k| takes(@spots[*k]) && !self.spot_taken(spots[*k].spot))
                .filter_map(|k| {
                    let p = @spots[k];
                    let aerie = p.domain == Domain::Air && matches(p.spot, Spot::Bay(_));
                    room(p).map(|r| ((domain == Domain::Air && !aerie, r), k))
                })
                .min()
                .map(|(_, k)| k)
            else {
                i += 1;
                continue;
            };
            let f = queue.remove(i);
            let p = @spots[k];
            let route = match p.site {
                Some(site) => Route::Site(site as usize),
                None => Route::Front(f.front as usize),
            };
            self.print_formation(@f.units, p.spot, p.source, route, true, now)?;
        }
        self.queue = queue;
        Ok(())
    }

    // Every place a round's formation may be printed: the bays, then the raised
    // platforms of the Shapers standing.
    query spots() -> HostResult<List<PrintSpot>> {
        var out: List<PrintSpot> = self
            .layout
            .bays
            .iter()
            .enumerate()
            .take(u8::MAX as usize)
            .map(|(k, b)| PrintSpot {
                spot: Spot::Bay(k as u8),
                domain: b.domain,
                max_radius: b.max_radius,
                site: None,
                source: NO_UNIT,
            })
            .collect();
        for n in self.nodes.iter().filter(|n| n.raised) {
            let Some(site) = self.layout.sites.get(n.site as usize) else {
                continue;
            };
            let domain = if site.domain == Domain::Naval {
                Domain::Naval
            } else {
                Domain::Land
            };
            for (pad, room) in self.shaper_pads(n)? {
                out.push(PrintSpot {
                    spot: Spot::Pad(pad),
                    domain,
                    max_radius: room,
                    site: Some(n.site),
                    source: n.unit,
                });
            }
        }
        Ok(out)
    }

    // Starts printing `units` as one block on `spot` (a bay's apron and out past
    // its doors, or a Shaper's platform under `source`'s beam). All of it takes the
    // same time and finishes together, then goes by `route`: with the round when
    // `round`, else at once.
    update print_formation(
        units: @[u32],
        spot: Spot,
        source: u32,
        route: Route,
        round: bool,
        now: u32,
    ) -> HostResult<()> {
        let (at, heading) = match spot {
            Spot::Bay(b) => {
                let Some(b) = self.layout.bays.get(b as usize) else {
                    return Ok(());
                };
                (b.at, b.heading)
            }
            Spot::Pad(pad) => {
                let Some(rec) = world::unit(pad)? else {
                    return Ok(());
                };
                (world::pos(@rec), Angle(rec.facing as u16))
            }
            Spot::WarpIn | Spot::Berth => return Ok(()),
        };
        let centre = match spot {
            // A bay's front row is at its mark: the block's middle is ahead of it.
            Spot::Bay(_) => {
                let radius = self.roster.radius(units);
                at + centre(@block(units.len(), radius, FxVec2::ZERO, heading))
            }
            _ => at,
        };
        let places = self.formation_places(units, centre, heading)?;
        let job = Job {
            spot,
            source,
            route,
            round,
            ticks: self.formation_ticks(units),
            done: 0,
        };
        self.print_at(units, @places, heading, job, now)?;
        Ok(())
    }

    // Where `units` stand as a block centred on `at`, facing `heading`, each on the
    // nearest ground (or water, or air) its blueprint can be on: the host lays the
    // block out as it lays out any formation (`host::formation_places`).
    query formation_places(
        units: @[u32],
        at: FxVec2,
        heading: Angle,
    ) -> HostResult<List<FxVec2>> {
        let at = world::clamp_to_map(@self.map, at);
        let places = host::formation_places(units, at, heading, true)?;
        Ok(places
            .into_iter()
            .map(|p| world::clamp_to_map(@self.map, p))
            .collect())
    }

    // Starts printing `units` at `places`, facing `heading`, as one formation by
    // `job`; the units it started.
    update print_at(
        units: @[u32],
        places: @[FxVec2],
        heading: Angle,
        job: Job,
        now: u32,
    ) -> HostResult<List<u32>> {
        self.next_formation = self.next_formation.wrapping_add(1);
        let formation = self.next_formation;
        var started = List::with_capacity(units.len());
        for (bp, place) in units.iter().zip(places) {
            // A place is the block's, found passable: the print is put down there
            // whatever else stands on it.
            let Some(unit) = world::spawn_site(*bp, self.seats.engine, *place, heading, true)?
            else {
                continue;
            };
            started.push(unit);
            self.printing.push(Print {
                unit,
                spot: job.spot,
                source: job.source,
                route: job.route,
                round: job.round,
                formation,
                started: now.saturating_sub(job.done),
                ticks: job.ticks,
            });
        }
        Ok(started)
    }

    // A formation still standing on its spot keeps it.
    query spot_taken(spot: Spot) -> bool {
        self.printing.iter().any(|p| p.spot == spot)
    }

    // Builds up everything being printed; releases each formation that is done.
    update prints(now: u32) -> HostResult<()> {
        let prints = take(~self.printing);
        var keep = List::with_capacity(prints.len());
        var done: List<Print> = List::new();
        for p in prints {
            if p.source != NO_UNIT && !world::alive(p.source)? {
                // Its Shaper fell: what it was printing falls apart with it.
                world::ordered(host::unit_remove(p.unit, abi::remove::KILL))?;
                continue;
            }
            let t = Fx::ratio((now - p.started) as i64, p.ticks.max(1) as i64).min(Fx::ONE);
            if !world::build_up(p.unit, t)? {
                continue; // shot down on the bay
            }
            if t < Fx::ONE {
                keep.push(p);
                continue;
            }
            if world::complete(p.unit)? {
                done.push(p);
            }
        }
        self.printing = keep;
        // A formation finishes together; it goes on as one.
        var formations: List<u16> = done.iter().map(|p| p.formation).collect();
        formations.dedup();
        for f in formations {
            let group: List<@Print> = done.iter().filter(|p| p.formation == f).collect();
            let units: List<u32> = group.iter().map(|p| p.unit).collect();
            let (route, round) = (group[0].route, group[0].round);
            if route == Route::Held {
                // A Gatewright's fleet: it gives the orders (`fleet`).
                continue;
            }
            if round {
                self.muster(@units, route, f)?;
            } else {
                // A Shaper's own formation goes at once, down its site's path.
                self.send(@units, route, true)?;
            }
        }
        Ok(())
    }

    // Sends a printed formation to wait, in its block, near the head of its
    // route: a front's first point, or a Shaper site's (else the edge of its
    // base in front).
    update muster(units: @[u32], route: Route, formation: u16) -> HostResult<()> {
        let head = match route {
            Route::Front(f) => self
                .layout
                .fronts
                .get(f)
                .and_then(|f| f.path.first().copied()),
            Route::Site(i) => match self.layout.sites.get(i) {
                Some(site) => Some(match site.path.first() {
                    Some(p) => *p,
                    None => {
                        let ahead = FxVec2::from_angle(self.site_heading(site)?);
                        site.at + ahead * (site.room + Fx::from_int(100))
                    }
                }),
                None => None,
            },
            Route::Free | Route::Held => None,
        };
        let Some(head) = head else {
            return self.send(units, Route::Free, true);
        };
        var waiting: List<u16> = self
            .mustered
            .iter()
            .filter(|m| m.route == route)
            .map(|m| m.formation)
            .collect();
        waiting.dedup();
        let n = waiting.len() as i32;
        // Spread the formations round the head so the round does not stand on one point.
        let ring = Angle(((n as u32 * 40503) & 0xFFFF) as u16);
        let at = head
            + FxVec2::from_angle(ring) * Fx::from_int(if n == 0 { 0 } else { 60 + 45 * (n % 10) });
        self.mustered.extend(units.iter().map(|@unit| Muster {
            unit,
            route,
            formation,
        }));
        for (unit, off) in self.in_block(units)? {
            world::ordered(host::order_move(unit, at + off, false))?;
        }
        Ok(())
    }

    // Each of `units` still standing, with where it stands from their middle
    // (no further than `BLOCK_REACH`): a block ordered to a point keeps its shape.
    query in_block(units: @[u32]) -> HostResult<List<(u32, FxVec2)>> {
        var at = List::with_capacity(units.len());
        for id in units {
            if let Some(rec) = world::unit(*id)? {
                at.push((*id, world::pos(@rec)));
            }
        }
        let places: List<FxVec2> = at.iter().map(|a| a.1).collect();
        let mid = centre(@places);
        Ok(at
            .into_iter()
            .map(|(id, p)| (id, (p - mid).clamp_length(Fx::from_int(BLOCK_REACH))))
            .collect())
    }

    // The round goes: every mustered formation down its route, then at the defenders.
    update launch(now: u32) -> HostResult<()> {
        let mustered = take(~self.mustered);
        let round = self.round;
        let last = self.rules.rounds != 0 && round >= self.rules.rounds;
        self.phase = if last { Phase::Final } else { Phase::Launched };
        self.next_at = now + self.rules.interval_secs as u32 * HZ;
        var formations: List<(Route, u16)> =
            mustered.iter().map(|m| (m.route, m.formation)).collect();
        formations.dedup();
        var sent = 0u32;
        for (route, f) in formations {
            var units = List::new();
            for m in mustered.iter().filter(|m| m.formation == f) {
                if world::alive(m.unit)? {
                    units.push(m.unit);
                }
            }
            if units.is_empty() {
                continue;
            }
            sent = sent.saturating_add(units.len() as u32);
            self.send(@units, route, true)?;
        }
        self.waves.extend(mustered.iter().map(|m| m.unit));
        if last {
            self.incoming = [[0; 5]; 3];
            self.incoming_heavy.clear();
        } else {
            self.forecast(round + 1);
        }
        hud::round_launched(round, sent)?;
        root::win::publish(self)
    }

    // Attack-moves `units` down `route`, then at the defenders: as one block
    // when `together`, else each its own way. Ships can reach neither a
    // commander ashore nor a front of another domain, so they go down the
    // nearest sea front when their route has no sea path, and on to the
    // water by the nearest defender they can reach. Aircraft from a Shaper
    // site fly straight.
    update send(units: @[u32], route: Route, together: bool) -> HostResult<()> {
        let (mut ships, mut air, mut land) = (List::new(), List::new(), List::new());
        for id in units {
            let Some(rec) = world::unit(*id)? else {
                continue;
            };
            match Domain::of(rec.flags, abi::unit::AIR, abi::unit::NAVAL) {
                Domain::Naval => ships.push(*id),
                // Only from a Shaper's site do aircraft leave the block to fly straight.
                Domain::Air if matches(route, Route::Site(_)) => air.push(*id),
                _ => land.push(*id),
            }
        }
        // The route's way points, without the facility end of a front.
        let path: List<FxVec2> = match route {
            Route::Front(f) => self
                .layout
                .fronts
                .get(f)
                .map_or(List::new(), |f| f.path.iter().skip(1).copied().collect()),
            Route::Site(i) => self
                .layout
                .sites
                .get(i)
                .map_or(List::new(), |n| n.path.clone()),
            Route::Free | Route::Held => List::new(),
        };
        var legs: List<(List<u32>, List<FxVec2>)> = List::new();
        if !land.is_empty() || !air.is_empty() {
            let target = self.target()?;
            if !land.is_empty() {
                var p = path.clone();
                p.push(target);
                legs.push((land, p));
            }
            if !air.is_empty() {
                legs.push((air, list[target]));
            }
        }
        if !ships.is_empty() {
            let from = self.centre_of(@ships)?;
            var p = if path.is_empty() {
                self.nearest_sea_front(from)
            } else {
                path
            };
            let end = p.last().copied().unwrap_or(from);
            if let Some(goal) = self.sea_goal(end)? {
                p.push(goal);
            }
            legs.push((ships, p));
        }
        for (group, path) in legs {
            let block = if together {
                self.in_block(@group)?
            } else {
                group.iter().map(|id| (*id, FxVec2::ZERO)).collect()
            };
            for (unit, off) in block {
                var queue = false;
                for @p in @path {
                    let to = world::clamp_to_map(@self.map, p + off);
                    world::ordered(host::order_attack_move(unit, to, queue))?;
                    queue = true;
                }
            }
        }
        Ok(())
    }

    // Where `units` stand, on average.
    query centre_of(units: @[u32]) -> HostResult<FxVec2> {
        var at = List::with_capacity(units.len());
        for id in units {
            if let Some(rec) = world::unit(*id)? {
                at.push(world::pos(@rec));
            }
        }
        Ok(centre(@at))
    }

    // The rest of the sea front nearest `from`: its points from the one nearest on.
    query nearest_sea_front(from: FxVec2) -> List<FxVec2> {
        let best = self
            .layout
            .fronts
            .iter()
            .filter(|f| f.domain == Domain::Naval)
            .flat_map(|f| {
                f.path
                    .iter()
                    .enumerate()
                    .map(move |(i, p)| (p.distance_sq(from), i, f))
            })
            .min_by_key(|(d, i, _)| (*d, *i));
        best.map_or(List::new(), |(_, i, f)| f.path[i..].to_vec())
    }

    // Water by the defender nearest `from` that ships can reach: the open water
    // within a gun's reach of the nearest of their units and buildings that has
    // any. None when none has water near it.
    query sea_goal(from: FxVec2) -> HostResult<Option<FxVec2>> {
        var near: List<(Fx, FxVec2)> = world::units(self.seats.defenders, abi::unit::BUILT, 0)?
            .iter()
            .map(|u| (world::query_pos(u).distance_sq(from), world::query_pos(u)))
            .collect();
        near.sort_by_key(|(d, _)| *d);
        // The nearest few: a ship that cannot reach the closest goes for the next.
        // A bound on the search, not on what ships do.
        Ok(near.iter().take(48).find_map(|(_, at)| {
            world::nearest_passable(abi::layer::SEA, *at, SEA_GOAL_REACH)
                .filter(|w| w.distance(*at) < Fx::from_int(SEA_GOAL_REACH))
        }))
    }
}
