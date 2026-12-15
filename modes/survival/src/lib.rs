//! Survival: one side holds out against round after round from a Precursor
//! facility, a foundry built into the map that nothing can harm. The whole mode
//! is this script: the game runs it as a WASM module beside the simulation
//! (`mc-script`), and it plays the match through the `"mc"` hostcalls
//! (`mc-mode-sdk`).
//!
//! The facility does not conjure units. Every one is printed, a whole
//! formation at a time: the formation stands in its block on one of the print
//! bays built into the halls (or, for ships, a slip in the sea gate) as
//! construction sites while the bay's projector builds them all up together,
//! then marches off to muster at the head of its front. When the round's last
//! formation is out, the whole round is sent down its fronts, each formation
//! as one block, and on to wherever the defenders are. The bays are the map's
//! (`layout`).
//!
//! A round is formations of the tier it prints at (`plan`), most of them one
//! faction's, and from the first T4 round a heavy wave: squads of
//! experimentals, each one kind of unit, worth a growing share of the round.
//! The schedule is `rules`; nothing in it has a ceiling or reacts to the
//! defenders.
//!
//! As the rounds climb the facility wakes: at the start of a round it fires
//! its ray from the heart at one or more sites and raises Shapers (`shapers`)
//! on them, more each round. A printing Shaper is of one domain and prints
//! formations of its products straight at the defenders; the auxiliary ones warp
//! squads in beside them (`warp_in`), launch warheads (`warheads`) and build
//! fleets (`fleet`). All grow the longer they stand, and raise a base round
//! themselves (`base`, `foot`). Shapers can be destroyed (while being raised
//! too), and a destroyed one leaves a rich wreck: they are the bonus objectives.
//!
//! Nothing is handed out. The defenders' materials are what the engine sends
//! them: every unit it prints dies into a wreck worth most of its cost, so a
//! survival map carries little ore and the field is the economy (reclaim).
//!
//! All of it is the script's own memory, driven from the lobby's option values,
//! the map's anchors, the match seed and the tick, in fixed point and integers:
//! every peer plays it out the same, and a snapshot of the module's memory
//! restores it mid-match.

// The determinism gate (clippy.toml beside Cargo.toml lists what it bans;
// CLAUDE.md section 3): a mode script is part of the simulation.
#![warn(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    clippy::float_arithmetic
)]

mod base;
mod fleet;
mod fog;
mod foot;
mod hud;
mod inspect;
mod layout;
mod marks;
mod plan;
mod print;
mod rules;
mod shapers;
#[cfg(test)]
mod tests;
mod text;
mod warheads;
mod warp_in;
mod win;
mod world;

use layout::{Domain, Layout, SiteKind};
use mc_core::{Fx, FxVec2, Rng};
use mc_mode_sdk::abi::{self, MapRec};
use mc_mode_sdk::mc_mode::Text;
use mc_mode_sdk::{export_mode, host, CheckReport, HostError, HostResult, LobbyView, Mode};
use mc_mode_sdk::{ModeInput, Panel};
use plan::{Formation, Lanes, Roster};
use print::Route;
use rules::SurvivalRules;
use world::{Kit, PieceKind, Seats};

/// Ticks per second.
pub(crate) const HZ: u32 = 10;
/// How long the ray takes to raise a Shaper.
const RAISE_TICKS: u32 = 20 * HZ;
/// Idle hostile units are sent at the defenders this often.
const HUNT_EVERY: u32 = 5 * HZ;

/// Where a round stands. The numbers are the mission variable `mode.phase`:
/// never renumber one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Before the first round.
    Grace = 0,
    /// A round is being printed and mustered.
    Printing = 1,
    /// The round has gone; the next is `next_at`.
    Launched = 2,
    /// The last round has gone: kill what is left to win.
    Final = 3,
    /// Held out.
    Won = 4,
}

/// Where a unit is printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    /// A print bay of the facility (index into `Layout::bays`).
    Bay(u8),
    /// A Shaper's print platform (the platform's unit).
    Pad(u32),
    /// Where a Seedcaster's squad warps in (`warp_in`): it prints at its mark, no beam.
    WarpIn,
    /// A Gatewright's berth in front of it (`fleet`): its fleet prints in the air.
    Berth,
}

/// Why an auxiliary Shaper's last volley was held back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hold {
    None,
    /// Every target lies in the defenders' warp dampening fields (`warp_in`).
    Dampened,
}

/// A unit being printed: a construction site the mode builds up.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Print {
    pub(crate) unit: u32,
    pub(crate) spot: Spot,
    /// The Shaper whose beam prints it; `NO_UNIT` on a bay.
    pub(crate) source: u32,
    /// The way it goes once printed.
    pub(crate) route: Route,
    /// Printed for the round: it musters and goes with it. Else a Shaper's own,
    /// sent as soon as it is done.
    pub(crate) round: bool,
    /// The formation it is printed with: they finish and go together.
    pub(crate) formation: u16,
    pub(crate) started: u32,
    pub(crate) ticks: u32,
}

/// A printed unit waiting for the round to go, near the head of its route.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Muster {
    pub(crate) unit: u32,
    pub(crate) route: Route,
    pub(crate) formation: u16,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Piece {
    pub(crate) unit: u32,
    pub(crate) kind: PieceKind,
    /// Its place in its kind's arc (`base::slot_at`).
    pub(crate) slot: u8,
    /// Tick its printing started.
    pub(crate) started: u32,
    pub(crate) raised: bool,
}

/// A Shaper, rising or standing.
#[derive(Clone, Debug)]
pub(crate) struct Node {
    pub(crate) unit: u32,
    pub(crate) site: u8,
    /// What it is: a printer, or the auxiliary kind its site raised
    /// (`shapers::raise_kind`; never `Auxiliary`).
    pub(crate) kind: SiteKind,
    /// Where it stands: on its site, one Shaper to a site.
    pub(crate) pos: FxVec2,
    /// What it prints for: its products are all of this domain.
    pub(crate) domain: Domain,
    /// What it prints, the first kind first; more as it levels.
    pub(crate) products: Vec<u32>,
    pub(crate) level: u16,
    /// The round it came online in (the round its ray started, until then).
    pub(crate) born: u16,
    /// Tick the ray started. Online once `raised`.
    pub(crate) started: u32,
    pub(crate) raised: bool,
    pub(crate) next_print: u32,
    pub(crate) printed: u32,
    /// Metres it is built up to now, climbing toward its level's height
    /// (`rules::shaper_height`).
    pub(crate) height: Fx,
    /// Tick of its next catch-up level: while it stands below the round's
    /// `SurvivalRules::catch_up_level` it gains one every `CATCH_UP_TICKS`.
    pub(crate) next_level_at: u32,
    /// Its base: platforms and pylons, raised or being printed (`base`).
    pub(crate) pieces: Vec<Piece>,
    /// Tick it may start its next piece.
    pub(crate) next_piece_at: u32,
    /// An auxiliary Shaper's next volley (a Seedcaster), launch (an Unmaker) or
    /// fleet (a Gatewright).
    pub(crate) next_fire: u32,
    /// Why its last volley was held back, if it was.
    pub(crate) hold: Hold,
    /// Metres out its foot is blocked now (`foot`), growing with its height.
    pub(crate) foot: Fx,
}

/// Where a defender is: the mode aims the rounds at the nearest of them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Home {
    pub(crate) seat: u32,
    /// Their commander, while it lives.
    pub(crate) commander: u32,
    /// Where it stood when the match began.
    pub(crate) start: FxVec2,
}

/// The mode: everything Survival holds between ticks.
pub(crate) struct Survival {
    pub(crate) rules: SurvivalRules,
    pub(crate) layout: Layout,
    /// The facility's heart, where the ray leaves.
    pub(crate) heart: FxVec2,
    pub(crate) map: MapRec,
    pub(crate) seats: Seats,
    pub(crate) homes: Vec<Home>,
    /// What the Shapers and their bases are made of.
    pub(crate) kit: Kit,
    pub(crate) roster: Roster,
    /// The facility's own unit, when the map has one: print beams leave from it.
    pub(crate) engine_unit: Option<u32>,
    /// Rounds begun so far; the current one while printing.
    pub(crate) round: u16,
    pub(crate) phase: Phase,
    /// Tick the next round starts printing.
    pub(crate) next_at: u32,
    pub(crate) queue: Vec<Formation>,
    pub(crate) printing: Vec<Print>,
    /// Printed and waiting at the head of their front for the round to go.
    pub(crate) mustered: Vec<Muster>,
    /// Every unit sent in a round and not yet dead.
    pub(crate) waves: Vec<u32>,
    /// How many of `waves`, in order, the defenders are shown wherever they go
    /// (`fog`); `waves` only grows.
    pub(crate) followed: usize,
    pub(crate) nodes: Vec<Node>,
    /// Per site: the first round its ray may raise a Shaper there again; a site
    /// whose Shaper was destroyed stands empty for a while.
    pub(crate) reseed_from: Vec<u16>,
    /// Squads marked to warp in (`warp_in`), and the auxiliary Shapers' dice.
    pub(crate) warp_ins: warp_in::WarpIns,
    /// The Gatewrights' fleets (`fleet`).
    pub(crate) fleets: Vec<fleet::Fleet>,
    /// Marks the Unmakers' warheads are bound for (`warheads`).
    pub(crate) warheads: Vec<warheads::Bound>,
    pub(crate) rng: Rng,
    pub(crate) nodes_destroyed: u16,
    /// The last formation number handed out.
    pub(crate) next_formation: u16,
    /// What the round being printed is made of, per domain, then per tech.
    pub(crate) incoming: [[u16; 5]; 3],
    /// The heavy wave of the round being printed (or the next): each squad's kind
    /// and size.
    pub(crate) incoming_heavy: Vec<(u32, u16)>,
    /// The defenders are all out of the match.
    pub(crate) fallen: bool,
    /// What was last shown, so the same thing is not sent every tick (`hud`).
    pub(crate) shown: hud::Shown,
}

/// What stops a match being set up, as a line in the game log.
fn refuse<T>(why: &str) -> HostResult<T> {
    host::log(abi::log::ERROR, why);
    Err(HostError::Refused)
}

/// Why this map and these players cannot play Survival.
fn problems(input: &ModeInput) -> HostResult<Vec<Text>> {
    let rules = SurvivalRules::from_values(&input.values);
    let mut out = Layout::read()?.problems(rules.fronts);
    if Kit::read()?.is_err() {
        out.push(Text::key("survival.check.no_kit"));
    }
    Ok(out)
}

impl Survival {
    /// The ways a round can go now (`plan::Lanes`).
    pub(crate) fn lanes(&self) -> Lanes {
        let mut fronts: [Vec<u8>; 3] = Default::default();
        for (i, f) in self.layout.fronts.iter().enumerate() {
            if self.rules.has(f.domain) && i < plan::NO_FRONT as usize {
                fronts[f.domain.index()].push(i as u8);
            }
        }
        let naval_pads = self.nodes.iter().any(|n| {
            self.layout
                .sites
                .get(n.site as usize)
                .is_some_and(|site| site.domain == Domain::Naval)
                && n.pieces.iter().any(|p| p.raised && p.kind.is_platform())
        });
        Lanes {
            fronts,
            naval_bays: self.layout.bays.iter().any(|b| b.domain == Domain::Naval),
            naval_pads,
        }
    }

    /// Where the defenders are: the nearest living defender's commander to the
    /// heart, else where the nearest of them started.
    pub(crate) fn target(&self) -> HostResult<FxVec2> {
        let alive = self.seats.alive()?;
        let mut best: Option<(Fx, FxVec2)> = None;
        for home in self.homes.iter().filter(|h| alive & 1 << h.seat != 0) {
            let at = world::unit(home.commander)?.map_or(home.start, |u| world::pos(&u));
            let d = at.distance_sq(self.heart);
            if best.is_none_or(|(b, _)| d < b) {
                best = Some((d, at));
            }
        }
        Ok(best.map_or_else(
            || self.homes.first().map_or(self.heart, |h| h.start),
            |(_, at)| at,
        ))
    }

    /// Finds each defender's commander: their mobile builder with the most hit
    /// points. A seat with no unit yet is looked at again later.
    fn find_homes(&mut self) -> HostResult<()> {
        for seat in (0..32u32).filter(|s| self.seats.defenders & 1 << s != 0) {
            if self.homes.iter().any(|h| h.seat == seat) {
                continue;
            }
            let mut best: Option<(i64, u32, FxVec2)> = None;
            for u in world::units(1 << seat, 0, abi::unit::STRUCTURE)? {
                let Some(bp) = world::blueprint(u.bp)? else {
                    continue;
                };
                if bp.flags & abi::bp::BUILDER != 0 && best.is_none_or(|b| bp.hp_max > b.0) {
                    best = Some((bp.hp_max, u.id, world::query_pos(&u)));
                }
            }
            if let Some((_, commander, start)) = best {
                self.homes.push(Home {
                    seat,
                    commander,
                    start,
                });
            }
        }
        Ok(())
    }

    /// What round `round` will bring, for the HUD between rounds: planned with
    /// dice of its own, so the forecast changes nothing.
    pub(crate) fn forecast(&mut self, round: u16) {
        let mut rng = Rng::new(self.rng.state() ^ round as u64);
        let plan = plan::plan_round(&self.rules, &self.roster, &self.lanes(), round, &mut rng);
        self.incoming = plan::tally(&self.roster, &plan);
        self.incoming_heavy = plan::heavy_squads(&plan);
    }

    /// A round begins: it is planned and queued for the bays, the Shapers that
    /// have stood long enough level, and the ray starts on new sites.
    fn begin_round(&mut self, now: u32) -> HostResult<()> {
        let round = self.round + 1;
        let mut rng = self.rng;
        let plan = plan::plan_round(&self.rules, &self.roster, &self.lanes(), round, &mut rng);
        self.rng = rng;
        self.round = round;
        self.phase = Phase::Printing;
        self.incoming = plan::tally(&self.roster, &plan);
        self.incoming_heavy = plan::heavy_squads(&plan);
        // Playing on with the defenders gone, it prints no more rounds: they still
        // come and its Shapers grow with them.
        self.queue = if self.fallen { Vec::new() } else { plan };
        self.announce_round(round)?;
        self.level_shapers(round)?;
        for _ in 0..self.rules.nodes_raised(round) {
            self.start_node(now)?;
        }
        win::publish(self)
    }

    /// Idle hostile units that are not waiting to muster go at the defenders, and
    /// the facility's side is told where they are.
    fn hunt(&mut self) -> HostResult<()> {
        self.find_homes()?;
        let target = self.target()?;
        world::ordered(host::seat_set_objective(self.seats.engine, target))?;
        let idle: Vec<u32> = world::units(
            self.seats.engine_mask(),
            abi::unit::BUILT | abi::unit::IDLE,
            abi::unit::STRUCTURE,
        )?
        .iter()
        .map(|u| u.id)
        .filter(|id| {
            !self.mustered.iter().any(|m| m.unit == *id)
                && !self.fleets.iter().any(|f| f.holds(*id))
        })
        .collect();
        if idle.is_empty() {
            return Ok(());
        }
        self.send(&idle, Route::Free, false)
    }
}

impl Mode for Survival {
    fn init(input: &ModeInput) -> HostResult<Self> {
        // mc-core builds its sine table the first time an angle is turned into a
        // direction, which costs most of a tick's fuel: it is built here, on
        // `mc_init`'s budget, and is part of every snapshot after.
        let _ = mc_core::Angle::ZERO.sin();
        let mut rules = SurvivalRules::from_values(&input.values);
        // A debug run plays on after the defenders fall (`SurvivalRules::play_on`).
        rules.play_on = host::mission_var_get("mode.play_on").is_ok_and(|v| v != 0);
        let layout = Layout::read()?;
        let Some(heart) = layout.engine else {
            return refuse("survival: the map has no survival.engine anchor");
        };
        if !layout.bays.iter().any(|b| b.domain == Domain::Land) {
            return refuse("survival: the facility has no land print bays");
        }
        let Some(seats) = Seats::read()? else {
            return refuse("survival: the match has no hidden seat for the facility");
        };
        let kit = match Kit::read()? {
            Ok(kit) => kit,
            Err(tag) => {
                host::log(abi::log::ERROR, tag);
                return refuse("survival: no blueprint carries the tag above");
            }
        };
        let roster = Roster::read(host::seat(seats.engine)?.faction)?;
        // The facility's side is the mode's: its AI leaves its army to the script.
        host::seat_set_scripted(seats.engine, true)?;
        let engine_unit = match kit.engine {
            Some(bp) => world::units(seats.engine_mask(), 0, 0)?
                .iter()
                .find(|u| u.bp == bp)
                .map(|u| u.id),
            None => None,
        };
        let now = host::tick() as u32;
        let seed = host::match_seed() ^ 0x5EED_5A1A;
        let sites = layout.sites.len();
        let mut mode = Survival {
            next_at: now + (rules.grace_secs as u32 * HZ).max(1),
            rules,
            layout,
            heart,
            map: host::map()?,
            seats,
            homes: Vec::new(),
            kit,
            roster,
            engine_unit,
            round: 0,
            phase: Phase::Grace,
            queue: Vec::new(),
            printing: Vec::new(),
            mustered: Vec::new(),
            waves: Vec::new(),
            followed: 0,
            nodes: Vec::new(),
            reseed_from: vec![0; sites],
            warp_ins: warp_in::WarpIns::new(seed ^ 0xA87_111E),
            fleets: Vec::new(),
            warheads: Vec::new(),
            rng: Rng::new(seed),
            nodes_destroyed: 0,
            next_formation: 0,
            incoming: [[0; 5]; 3],
            incoming_heavy: Vec::new(),
            fallen: false,
            shown: hud::Shown::default(),
        };
        mode.find_homes()?;
        mode.forecast(1);
        mode.reveal(now, true)?;
        win::publish(&mode)?;
        mode.present(now)?;
        Ok(mode)
    }

    /// Survival's tick: after the AI, before the match's program.
    fn tick(&mut self, now: u32) -> HostResult<()> {
        // Held out: the engine falls quiet.
        if self.phase == Phase::Won {
            return Ok(());
        }
        // The defenders are gone: so does it, but in a debug run that plays on.
        if !self.fallen && self.seats.alive()? == 0 {
            self.fallen = true;
            self.queue.clear();
            win::fallen(self)?;
        }
        if self.fallen && !self.rules.play_on {
            return Ok(());
        }
        self.nodes_lost()?;
        self.prints(now)?;
        self.raise(now)?;
        self.grow(now)?;
        self.feet()?;
        self.base(now)?;
        self.node_prints(now)?;
        self.warp_in_tick(now)?;
        self.warhead_tick(now)?;
        self.fleet_tick(now)?;

        match self.phase {
            Phase::Grace | Phase::Launched if now >= self.next_at => self.begin_round(now)?,
            Phase::Printing => {
                let done = self.queue.is_empty() && !self.printing.iter().any(|p| p.round);
                if done {
                    self.launch(now)?;
                }
            }
            _ => {}
        }
        self.bays(now)?;
        if now.is_multiple_of(HUNT_EVERY) {
            self.hunt()?;
        }
        win::check_won(self, now)?;
        self.reveal(now, false)?;
        self.present(now)
    }

    fn check(input: &ModeInput) -> CheckReport {
        CheckReport {
            // A host that cannot be asked says so in the log; the lobby then shows
            // the map as unreadable instead of as fine.
            problems: problems(input)
                .unwrap_or_else(|_| vec![Text::key("survival.check.unreadable")]),
        }
    }

    fn lobby(input: &ModeInput) -> LobbyView {
        let rules = SurvivalRules::from_values(&input.values);
        let layout = Layout::read().unwrap_or_default();
        let problems = problems(input).unwrap_or_default();
        rules::lobby(&rules, &layout, problems)
    }

    fn inspect(&self, unit: u32) -> Option<Panel> {
        inspect::panel(self, unit)
    }
}

export_mode!(Survival);
