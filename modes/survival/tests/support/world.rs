//! A world for the module to run against: seats, the bundle's blueprints, a map's
//! anchors and a table of units that walk where they are ordered. It answers every
//! hostcall Survival makes the way `mc_script_abi::HOSTCALLS` says the game does,
//! and keeps what the script showed and said so the tests can read it back.

use std::collections::BTreeMap;

use mc_core::{Fx, FxVec2};
use mc_mode::ModeEvent;
use mc_script::{BadPtr, GuestMem, HostBackend};
use mc_script_abi::{
    self as abi, AnchorRec, AttrRec, BpRec, GrownRec, Hostcall, LauncherRec, MapRec, QueryFilter,
    QueryRec, SeatRec, StrategicMarkRec, UnitRec, Vec2Rec,
};

/// Metres across the map, each way.
pub(crate) const MAP: i32 = 8192;
/// The sea: everything east of this.
const SHORE: i32 = 6400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Bp {
    pub rec: BpRec,
    pub key: String,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Attr {
    Fx(i64),
    Word(String),
    Ref(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Anchor {
    pub name: String,
    pub tag: String,
    pub kind: u32,
    pub points: Vec<(i32, i32)>,
    pub facing: u32,
    pub z: i32,
    pub attrs: BTreeMap<String, Attr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unit {
    pub rec: UnitRec,
    /// Where it was last ordered to.
    pub goal: Option<FxVec2>,
    pub foot: i64,
}

/// Everything the script did that is not a unit: what the tests assert on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Told {
    /// The view channels' bytes (`mc_script_abi::view`).
    pub views: BTreeMap<i32, Vec<u8>>,
    pub events: Vec<ModeEvent>,
    pub marks: Vec<StrategicMarkRec>,
    pub vars: BTreeMap<String, i64>,
    /// (unit, parameter) to its value.
    pub params: BTreeMap<(u32, i32), i64>,
    /// (silo, slot, x, y) of each launch ordered.
    pub launches: Vec<(u32, u32, i64, i64)>,
    pub objective: Option<(i64, i64)>,
    /// The units the defenders' AI was last sent at (`set_objective_units`).
    pub objective_units: Vec<u32>,
    /// Ships given a warp jump, all told.
    pub warped: u32,
    /// Area crushes dealt.
    pub crushes: u32,
    pub reveals: u64,
    /// How many times each hostcall reached the world.
    pub calls: BTreeMap<Hostcall, u32>,
    /// Units spawned, finished or not, by seat.
    pub spawned: BTreeMap<u32, u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct World {
    pub tick: i64,
    pub seed: i64,
    pub seats: Vec<SeatRec>,
    pub bps: Vec<Bp>,
    pub anchors: Vec<Anchor>,
    pub units: BTreeMap<u32, Unit>,
    pub next: u32,
    pub told: Told,
}

fn status(r: Result<(), BadPtr>) -> i64 {
    i64::from(if r.is_ok() { abi::OK } else { abi::BAD_ARG })
}

fn counted(r: Result<i64, BadPtr>) -> i64 {
    r.unwrap_or(i64::from(abi::BAD_ARG))
}

fn at(x: i64, y: i64) -> FxVec2 {
    FxVec2::new(Fx(x), Fx(y))
}

impl World {
    pub(crate) fn bp_tagged(&self, tag: &str) -> Vec<u32> {
        self.bps
            .iter()
            .filter(|b| b.tags.iter().any(|t| t == tag))
            .map(|b| b.rec.id)
            .collect()
    }

    pub(crate) fn bp_keyed(&self, key: &str) -> u32 {
        let found = self.bps.iter().find(|b| b.key == key);
        found.unwrap_or_else(|| panic!("no blueprint {key}")).rec.id
    }

    /// Puts a finished unit down, as the map's placed units are before a match.
    pub(crate) fn place(&mut self, bp: u32, seat: u32, x: i32, y: i32) -> u32 {
        let p = FxVec2::from_ints(x, y);
        self.spawn(bp, seat, p, 0, abi::spawn::FINISHED | abi::spawn::FORCE)
            .unwrap()
    }

    fn passable(&self, p: FxVec2, layer: i32) -> bool {
        let edge = Fx::from_int(MAP);
        let on_map = p.x >= Fx::ZERO && p.y >= Fx::ZERO && p.x < edge && p.y < edge;
        let sea = p.x >= Fx::from_int(SHORE);
        on_map
            && match layer {
                abi::layer::LAND => !sea,
                abi::layer::SEA => sea,
                _ => true,
            }
    }

    fn spawn(
        &mut self,
        bp: u32,
        seat: u32,
        p: FxVec2,
        facing: u32,
        flags: u32,
    ) -> Result<u32, i32> {
        let rec = self.bps.get(bp as usize).ok_or(abi::NO_SUCH)?.rec;
        if seat as usize >= self.seats.len() {
            return Err(abi::NO_SUCH);
        }
        let layer = if rec.flags & abi::bp::AIR != 0 {
            abi::layer::AIR
        } else if rec.flags & abi::bp::NAVAL != 0 {
            abi::layer::SEA
        } else {
            abi::layer::LAND
        };
        if !self.passable(p, layer) {
            return Err(abi::BLOCKED);
        }
        let finished = flags & abi::spawn::FINISHED != 0;
        let mut unit_flags = abi::unit::IDLE;
        for (bit, flag) in [
            (abi::bp::STRUCTURE, abi::unit::STRUCTURE),
            (abi::bp::AIR, abi::unit::AIR),
            (abi::bp::NAVAL, abi::unit::NAVAL),
        ] {
            if rec.flags & bit != 0 {
                unit_flags |= flag;
            }
        }
        if finished {
            unit_flags |= abi::unit::BUILT;
        }
        let id = self.next;
        self.next += 1;
        self.units.insert(
            id,
            Unit {
                rec: UnitRec {
                    id,
                    seat,
                    bp,
                    flags: unit_flags,
                    x: p.x.raw(),
                    y: p.y.raw(),
                    z: 0,
                    hp: if finished {
                        rec.hp_max
                    } else {
                        rec.hp_max / 10
                    },
                    hp_max: rec.hp_max,
                    build: if finished { Fx::ONE.raw() } else { 0 },
                    facing,
                    level: 0,
                },
                goal: None,
                foot: 0,
            },
        );
        *self.told.spawned.entry(seat).or_default() += 1;
        Ok(id)
    }

    /// A tick of the world: every unit with somewhere to go walks towards it at its
    /// blueprint's speed, and stands idle once there.
    pub(crate) fn step(&mut self) {
        self.tick += 1;
        for unit in self.units.values_mut() {
            let Some(goal) = unit.goal else {
                continue;
            };
            let here = at(unit.rec.x, unit.rec.y);
            let speed = Fx(self.bps[unit.rec.bp as usize].rec.speed);
            let next = if here.distance(goal) <= speed {
                unit.goal = None;
                unit.rec.flags |= abi::unit::IDLE;
                goal
            } else {
                here + (goal - here).normalize() * speed
            };
            unit.rec.x = next.x.raw();
            unit.rec.y = next.y.raw();
        }
    }

    fn query(&self, f: &QueryFilter) -> Vec<QueryRec> {
        let centre = at(f.x, f.y);
        self.units
            .values()
            .map(|u| &u.rec)
            .filter(|u| {
                u.seat < 32
                    && f.seat_mask & (1 << u.seat) != 0
                    && u.flags & f.flags_all == f.flags_all
                    && u.flags & f.flags_none == 0
                    && (f.bp < 0 || u.bp == f.bp as u32)
                    && (f.radius <= 0 || at(u.x, u.y).distance(centre) <= Fx(f.radius))
            })
            .map(|u| QueryRec {
                id: u.id,
                seat: u.seat,
                bp: u.bp,
                flags: u.flags,
                x: u.x,
                y: u.y,
            })
            .collect()
    }

    /// The layer a blueprint's units stand on.
    fn layer(&self, bp: u32) -> i32 {
        let flags = self.bps.get(bp as usize).map_or(0, |b| b.rec.flags);
        if flags & abi::bp::AIR != 0 {
            abi::layer::AIR
        } else if flags & abi::bp::NAVAL != 0 {
            abi::layer::SEA
        } else {
            abi::layer::LAND
        }
    }

    /// `formation_places`: rows of eight 24 m apart round the centre, each moved
    /// off the wrong side of the shore when `passable`.
    fn formation(&self, bps: &[u32], centre: FxVec2, passable: bool) -> Vec<Vec2Rec> {
        let cols = bps.len().clamp(1, 8);
        bps.iter()
            .enumerate()
            .map(|(i, bp)| {
                let (row, col) = ((i / cols) as i32, (i % cols) as i32);
                let off = FxVec2::from_ints(24 * row, 24 * col - 12 * (cols as i32 - 1));
                let mut p = centre + off;
                if passable {
                    let shore = Fx::from_int(SHORE);
                    match self.layer(*bp) {
                        abi::layer::LAND if p.x >= shore => p.x = shore - Fx::from_int(50),
                        abi::layer::SEA if p.x < shore => p.x = shore + Fx::from_int(50),
                        _ => {}
                    }
                }
                Vec2Rec {
                    x: p.x.raw(),
                    y: p.y.raw(),
                }
            })
            .collect()
    }

    fn ids(mem: &mut GuestMem<'_>, ptr: i64, n: i64) -> Option<Vec<u32>> {
        let bytes = mem.read(ptr, n * 4).ok()?;
        Some(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|w| u32::from_le_bytes(*w))
                .collect(),
        )
    }

    /// The calls that print, lay out, warp, launch and crush.
    fn print_call(&mut self, call: Hostcall, a: &[i64], mem: &mut GuestMem<'_>) -> Option<i64> {
        let no_such = i64::from(abi::NO_SUCH);
        let ok = i64::from(abi::OK);
        let bad = i64::from(abi::BAD_ARG);
        Some(match call {
            Hostcall::UnitProgress => {
                let Some(u) = self.units.get_mut(&(a[0] as u32)) else {
                    return Some(no_such);
                };
                if u.rec.flags & abi::unit::BUILT != 0 {
                    return Some(i64::from(abi::NOT_PERMITTED));
                }
                let t = Fx(a[1]).clamp(Fx::ZERO, Fx::ONE);
                let full = Fx(u.rec.hp_max);
                let want = full / 10 + (full - full / 10) * t;
                u.rec.hp = u.rec.hp.max(want.raw());
                u.rec.build = t.raw();
                ok
            }
            Hostcall::UnitComplete => match self.units.get_mut(&(a[0] as u32)) {
                Some(u) => {
                    u.rec.flags |= abi::unit::BUILT;
                    u.rec.build = Fx::ONE.raw();
                    ok
                }
                None => no_such,
            },
            Hostcall::UnitGrown => match self.units.get(&(a[0] as u32)) {
                Some(u) => {
                    let bp = &self.bps[u.rec.bp as usize].rec;
                    // A unit that grows carries a dome a quarter of its hull, half up.
                    let dome = if bp.flags & abi::bp::GROWS != 0 {
                        u.rec.hp_max / 4
                    } else {
                        0
                    };
                    let rec = GrownRec {
                        unit: u.rec.id,
                        level: u.rec.level,
                        levels: bp.levels,
                        shield_hp: dome / 2,
                        shield_max: dome,
                        shield_regen: dome / 100,
                        blast_radius: bp.blast_radius,
                        ..GrownRec::default()
                    };
                    status(mem.write_pod(a[1], &rec))
                }
                None => no_such,
            },
            Hostcall::UnitShieldFeed => match self.units.get(&(a[0] as u32)) {
                Some(_) => ok,
                None => no_such,
            },
            Hostcall::FormationPlaces => {
                let Some(bps) = Self::ids(mem, a[0], a[1]) else {
                    return Some(bad);
                };
                let places = self.formation(&bps, at(a[2], a[3]), a[5] != 0);
                counted(mem.write_pods(a[6], a[7], &places))
            }
            Hostcall::OrderNuke => match self.units.get(&(a[1] as u32)) {
                Some(u) if u.rec.seat != a[0] as u32 => i64::from(abi::NOT_PERMITTED),
                Some(_) => {
                    self.told.launches.push((a[1] as u32, 0, a[2], a[3]));
                    ok
                }
                None => no_such,
            },
            Hostcall::OrderWarp => {
                let Some(ids) = Self::ids(mem, a[1], a[2]) else {
                    return Some(bad);
                };
                // The jump is instant here: each ship lands at its place about the mark.
                let mark = at(a[3], a[4]);
                let mut jumped = 0;
                for id in ids {
                    if let Some(u) = self.units.get_mut(&id) {
                        u.rec.x = mark.x.raw();
                        u.rec.y = mark.y.raw();
                        u.rec.flags |= abi::unit::IDLE;
                        u.goal = None;
                        jumped += 1;
                    }
                }
                self.told.warped += jumped;
                i64::from(jumped)
            }
            Hostcall::AreaCrush => {
                self.told.crushes += 1;
                self.damage(a[0] as u32, at(a[2], a[3]), Fx(a[5]), a[6]);
                ok
            }
            Hostcall::RevealFollow => {
                self.told.reveals += 1;
                self.told.reveals as i64
            }
            Hostcall::SetObjectiveUnits => match Self::ids(mem, a[1], a[2]) {
                Some(ids) => {
                    self.told.objective_units = ids;
                    ok
                }
                None => bad,
            },
            _ => return None,
        })
    }

    fn order(&mut self, unit: i64, x: i64, y: i64) -> i64 {
        match self.units.get_mut(&(unit as u32)) {
            Some(u) if u.rec.flags & abi::unit::STRUCTURE == 0 => {
                u.goal = Some(at(x, y));
                u.rec.flags &= !abi::unit::IDLE;
                i64::from(abi::OK)
            }
            Some(_) => i64::from(abi::REFUSED),
            None => i64::from(abi::NO_SUCH),
        }
    }

    fn anchor(&self, index: i64) -> Option<&Anchor> {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.anchors.get(i))
    }

    fn anchor_rec(&self, index: i64) -> Option<AnchorRec> {
        let a = self.anchor(index)?;
        let (x, y) = a.points.first().copied().unwrap_or_default();
        Some(AnchorRec {
            index: index as u32,
            kind: a.kind,
            points: a.points.len() as u32,
            facing: a.facing,
            x: Fx::from_int(x).raw(),
            y: Fx::from_int(y).raw(),
            z: Fx::from_int(a.z).raw(),
            radius: 0,
        })
    }

    fn attr_rec(&self, attr: &Attr) -> AttrRec {
        let (kind, a) = match attr {
            Attr::Fx(v) => (abi::attr::FX, *v),
            Attr::Word(_) => (abi::attr::WORD, 0),
            Attr::Ref(name) => (
                abi::attr::REF,
                self.anchors
                    .iter()
                    .position(|a| a.name == *name)
                    .map_or(-1, |i| i as i64),
            ),
        };
        AttrRec {
            kind,
            a,
            ..AttrRec::default()
        }
    }

    fn damage(&mut self, seat: u32, centre: FxVec2, radius: Fx, amount: i64) -> i64 {
        let mut hit = 0;
        for u in self.units.values_mut() {
            if u.rec.seat != seat && at(u.rec.x, u.rec.y).distance(centre) <= radius {
                // The test's defenders are never killed: the match plays on.
                u.rec.hp = (u.rec.hp - amount).max(1);
                hit += 1;
            }
        }
        hit
    }

    /// The reads of the map and its anchors.
    fn map_call(&self, call: Hostcall, a: &[i64], mem: &mut GuestMem<'_>) -> Option<i64> {
        let no_such = i64::from(abi::NO_SUCH);
        let text =
            |mem: &mut GuestMem<'_>, ptr: i64, len: i64| mem.read_str(ptr, len).map(str::to_owned);
        Some(match call {
            Hostcall::MapGet => status(mem.write_pod(
                a[0],
                &MapRec {
                    width: Fx::from_int(MAP).raw(),
                    height: Fx::from_int(MAP).raw(),
                    sea_level: 0,
                    seats: self.seats.len() as u32,
                    anchors: self.anchors.len() as u32,
                },
            )),
            Hostcall::MapHeight => 0,
            Hostcall::MapPassable => i64::from(self.passable(at(a[0], a[1]), a[2] as i32)),
            Hostcall::AnchorFind => match text(mem, a[0], a[1]) {
                Ok(name) => self
                    .anchors
                    .iter()
                    .position(|x| x.name == name)
                    .map_or(no_such, |i| i as i64),
                Err(_) => i64::from(abi::BAD_ARG),
            },
            Hostcall::AnchorTagged => match text(mem, a[0], a[1]) {
                Ok(tag) => {
                    let found: Vec<u32> = (0..self.anchors.len() as u32)
                        .filter(|i| self.anchors[*i as usize].tag == tag)
                        .collect();
                    counted(mem.write_pods(a[2], a[3], &found))
                }
                Err(_) => i64::from(abi::BAD_ARG),
            },
            Hostcall::AnchorGet => match self.anchor_rec(a[0]) {
                Some(rec) => status(mem.write_pod(a[1], &rec)),
                None => no_such,
            },
            Hostcall::AnchorName => match self.anchor(a[0]) {
                Some(x) => counted(mem.write_capped(a[1], a[2], x.name.as_bytes())),
                None => no_such,
            },
            Hostcall::AnchorPoint => {
                let point = self
                    .anchor(a[0])
                    .and_then(|x| x.points.get(usize::try_from(a[1]).ok()?));
                match point {
                    Some((x, y)) => status(mem.write_pod(
                        a[2],
                        &Vec2Rec {
                            x: Fx::from_int(*x).raw(),
                            y: Fx::from_int(*y).raw(),
                        },
                    )),
                    None => no_such,
                }
            }
            Hostcall::AnchorAttr | Hostcall::AnchorWord => {
                let Ok(key) = text(mem, a[1], a[2]) else {
                    return Some(i64::from(abi::BAD_ARG));
                };
                let Some(attr) = self.anchor(a[0]).and_then(|x| x.attrs.get(&key)) else {
                    return Some(no_such);
                };
                match (call, attr) {
                    (Hostcall::AnchorAttr, attr) => {
                        status(mem.write_pod(a[3], &self.attr_rec(attr)))
                    }
                    (_, Attr::Word(w) | Attr::Ref(w)) => {
                        counted(mem.write_capped(a[3], a[4], w.as_bytes()))
                    }
                    (_, Attr::Fx(_)) => i64::from(abi::BAD_ARG),
                }
            }
            _ => return None,
        })
    }

    /// The reads of seats and blueprints.
    fn table_call(&mut self, call: Hostcall, a: &[i64], mem: &mut GuestMem<'_>) -> Option<i64> {
        let no_such = i64::from(abi::NO_SUCH);
        let seat = |i: i64| usize::try_from(i).ok().filter(|i| *i < self.seats.len());
        let bp = |i: i64| usize::try_from(i).ok().and_then(|i| self.bps.get(i));
        Some(match call {
            Hostcall::Tick => self.tick,
            Hostcall::MatchSeed => self.seed,
            Hostcall::SeatCount => self.seats.len() as i64,
            Hostcall::SeatGet => match seat(a[0]) {
                Some(i) => status(mem.write_pod(a[1], &self.seats[i])),
                None => no_such,
            },
            Hostcall::SeatSetScripted => match seat(a[0]) {
                Some(i) => {
                    let on = if a[1] != 0 { abi::seat::SCRIPTED } else { 0 };
                    self.seats[i].flags = self.seats[i].flags & !abi::seat::SCRIPTED | on;
                    i64::from(abi::OK)
                }
                None => no_such,
            },
            Hostcall::SeatSetObjective => {
                self.told.objective = Some((a[1], a[2]));
                i64::from(abi::OK)
            }
            Hostcall::BpGet => match bp(a[0]) {
                Some(b) => status(mem.write_pod(a[1], &b.rec)),
                None => no_such,
            },
            Hostcall::BpKey => match bp(a[0]) {
                Some(b) => counted(mem.write_capped(a[1], a[2], b.key.as_bytes())),
                None => no_such,
            },
            Hostcall::BpTagged => match mem.read_str(a[0], a[1]).map(str::to_owned) {
                Ok(tag) => counted(mem.write_pods(a[2], a[3], &self.bp_tagged(&tag))),
                Err(_) => i64::from(abi::BAD_ARG),
            },
            _ => return None,
        })
    }

    /// Units: reads, spawns, removals and orders.
    fn unit_call(&mut self, call: Hostcall, a: &[i64], mem: &mut GuestMem<'_>) -> Option<i64> {
        let no_such = i64::from(abi::NO_SUCH);
        let ok = i64::from(abi::OK);
        Some(match call {
            Hostcall::UnitSpawn => {
                match self.spawn(
                    a[0] as u32,
                    a[1] as u32,
                    at(a[2], a[3]),
                    a[4] as u32,
                    a[5] as u32,
                ) {
                    Ok(id) => i64::from(id),
                    Err(e) => i64::from(e),
                }
            }
            Hostcall::UnitGet => match self.units.get(&(a[0] as u32)) {
                Some(u) => status(mem.write_pod(a[1], &u.rec)),
                None => no_such,
            },
            Hostcall::UnitQuery => match mem.read_pod::<QueryFilter>(a[0]) {
                Ok(filter) => counted(mem.write_pods(a[1], a[2], &self.query(&filter))),
                Err(_) => i64::from(abi::BAD_ARG),
            },
            Hostcall::UnitRemove => match self.units.remove(&(a[0] as u32)) {
                Some(_) => ok,
                None => no_such,
            },
            Hostcall::UnitSetHp | Hostcall::UnitSetLevel | Hostcall::FootSet => {
                let Some(u) = self.units.get_mut(&(a[0] as u32)) else {
                    return Some(no_such);
                };
                match call {
                    Hostcall::UnitSetHp => u.rec.hp = a[1].clamp(1, u.rec.hp_max),
                    Hostcall::UnitSetLevel => u.rec.level = a[1] as u32,
                    _ => {
                        u.foot = a[1];
                        u.rec.flags |= abi::unit::FOOT;
                    }
                }
                ok
            }
            Hostcall::UnitLaunchers => match self.units.get(&(a[0] as u32)) {
                Some(u) => {
                    let launcher = self.bps[u.rec.bp as usize].rec.flags & abi::bp::LAUNCHER != 0;
                    let built = u.rec.flags & abi::unit::BUILT != 0;
                    let loaded = LauncherRec {
                        slot: 0,
                        loaded: 1,
                        capacity: 1,
                        ..LauncherRec::default()
                    };
                    let list = if launcher && built {
                        vec![loaded]
                    } else {
                        Vec::new()
                    };
                    counted(mem.write_pods(a[1], a[2], &list))
                }
                None => no_such,
            },
            Hostcall::OrderMove | Hostcall::OrderAttackMove => self.order(a[0], a[1], a[2]),
            Hostcall::OrderLaunch => {
                if !self.units.contains_key(&(a[0] as u32)) {
                    return Some(no_such);
                }
                self.told
                    .launches
                    .push((a[0] as u32, a[1] as u32, a[2], a[3]));
                ok
            }
            Hostcall::DamageArea => self.damage(a[0] as u32, at(a[1], a[2]), Fx(a[3]), a[4]),
            _ => return None,
        })
    }

    /// What the script shows and says.
    fn told_call(&mut self, call: Hostcall, a: &[i64], mem: &mut GuestMem<'_>) -> Option<i64> {
        let ok = i64::from(abi::OK);
        let bad = i64::from(abi::BAD_ARG);
        Some(match call {
            Hostcall::RevealSet => {
                self.told.reveals += 1;
                self.told.reveals as i64
            }
            Hostcall::MissionVarGet => match mem.read_str(a[0], a[1]).map(str::to_owned) {
                Ok(name) => match self.told.vars.get(&name) {
                    Some(v) => status(mem.write(a[2], &v.to_le_bytes())),
                    None => i64::from(abi::NO_SUCH),
                },
                Err(_) => bad,
            },
            Hostcall::MissionVarSet => match mem.read_str(a[0], a[1]).map(str::to_owned) {
                Ok(name) => {
                    self.told.vars.insert(name, a[2]);
                    ok
                }
                Err(_) => bad,
            },
            Hostcall::ViewSet => match mem.read(a[1], a[2]).map(<[u8]>::to_vec) {
                Ok(bytes) if (0..abi::view::COUNT).contains(&(a[0] as i32)) => {
                    self.told.views.insert(a[0] as i32, bytes);
                    ok
                }
                _ => bad,
            },
            Hostcall::ViewUnitParam => {
                self.told.params.insert((a[0] as u32, a[1] as i32), a[2]);
                ok
            }
            Hostcall::MarkSet => match mem.read_pod::<StrategicMarkRec>(a[0]) {
                Ok(mark) => {
                    self.told.marks.push(mark);
                    self.told.marks.len() as i64
                }
                Err(_) => bad,
            },
            Hostcall::EmitEvent => {
                let event = mem.read(a[0], a[1]).ok().and_then(|b| {
                    mc_mode::decode_untrusted::<ModeEvent>(b, mc_mode::LIMITS.reply).ok()
                });
                match event {
                    Some(event) => {
                        self.told.events.push(event);
                        ok
                    }
                    None => bad,
                }
            }
            _ => return None,
        })
    }
}

impl HostBackend for World {
    fn hostcall(&mut self, call: Hostcall, args: &[i64], mem: &mut GuestMem<'_>) -> i64 {
        *self.told.calls.entry(call).or_default() += 1;
        if let Some(r) = self.table_call(call, args, mem) {
            return r;
        }
        if let Some(r) = self.map_call(call, args, mem) {
            return r;
        }
        if let Some(r) = self.unit_call(call, args, mem) {
            return r;
        }
        if let Some(r) = self.print_call(call, args, mem) {
            return r;
        }
        self.told_call(call, args, mem)
            // A call Survival has no business making: the test fails on its status.
            .unwrap_or(i64::from(abi::NOT_PERMITTED))
    }
}
