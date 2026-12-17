typed;
// Survival: one side holds out against round after round from a Precursor
// facility, a foundry built into the map that nothing can harm. The whole mode
// is this script: the game runs it as a WASM module beside the simulation
// (`mc-script`), and it plays the match through the `"mc"` hostcalls
// (`mc-mode-sdk`).
//
// The facility does not conjure units. Every one is printed, a whole
// formation at a time: the formation stands in its block on one of the print
// bays built into the halls (or, for ships, a slip in the sea gate) as
// construction sites while the bay's projector builds them all up together,
// then marches off to muster at the head of its front. When the round's last
// formation is out, the whole round is sent down its fronts, each formation
// as one block, and on to wherever the defenders are. The bays are the map's
// (`layout`).
//
// A round is formations of the tier it prints at (`plan`), most of them one
// faction's, and from the first T4 round a heavy wave: squads of
// experimentals, each one kind of unit, worth a growing share of the round.
// The schedule is `rules`; nothing in it has a ceiling or reacts to the
// defenders.
//
// As the rounds climb the facility wakes: at the start of a round it fires
// its ray from the heart at one or more sites and raises Shapers (`shapers`)
// on them, more each round. A printing Shaper is of one domain and prints
// formations of its products straight at the defenders; the auxiliary ones warp
// squads in beside them (`warp_in`), launch warheads (`warheads`) and build
// fleets (`fleet`). All grow the longer they stand, and raise a base round
// themselves (`base`, `foot`). Shapers can be destroyed (while being raised
// too), and a destroyed one leaves a rich wreck: they are the bonus objectives.
//
// Nothing is handed out. The defenders' materials are what the engine sends
// them: every unit it prints dies into a wreck worth most of its cost, so a
// survival map carries little ore and the field is the economy (reclaim).
//
// All of it is the script's own memory, driven from the lobby's option values,
// the map's anchors, the match seed and the tick, in fixed point and integers:
// every peer plays it out the same, and a snapshot of the module's memory
// restores it mid-match.

// The determinism gate (clippy.toml beside Cargo.toml lists what it bans;
// CLAUDE.md section 3): a mode script is part of the simulation.

module base;
module fleet;
module fog;
module foot;
module hud;
module inspect;
module layout;
module marks;
module plan;
module print;
module rules;
module shapers;

module text;
module warheads;
module warp_in;
module win;
module world;

import layout::{Domain, Layout, SiteKind};
import math::{Fx, FxVec2, Rng};
import api::abi::{self, MapRec};
import mode::Text;
import api::{host, CheckReport, HostError, HostResult, LobbyView};
import api::{ModeInput, Panel};
import plan::{Formation, Lanes, Roster};
import print::Route;
import rules::SurvivalRules;
import world::{Kit, PieceKind, Seats};

// Ticks per second.
const HZ: u32 = 10;
// How long the ray takes to raise a Shaper.
const RAISE_TICKS: u32 = 20 * HZ;
// Idle hostile units are sent at the defenders this often.
const HUNT_EVERY: u32 = 5 * HZ;

// Where a round stands. The numbers are the mission variable `mode.phase`:
// never renumber one.
enum Phase [copy, debug, equal] {
    // Before the first round.
    Grace = 0,
    // A round is being printed and mustered.
    Printing = 1,
    // The round has gone; the next is `next_at`.
    Launched = 2,
    // The last round has gone: kill what is left to win.
    Final = 3,
    // Held out.
    Won = 4,
}

// Where a unit is printed.
enum Spot [copy, debug, equal] {
    // A print bay of the facility (index into `Layout::bays`).
    Bay(u8),
    // A Shaper's print platform (the platform's unit).
    Pad(u32),
    // Where a Seedcaster's squad warps in (`warp_in`): it prints at its mark, no beam.
    WarpIn,
    // A Gatewright's berth in front of it (`fleet`): its fleet prints in the air.
    Berth,
}

// Why an auxiliary Shaper's last volley was held back.
enum Hold [copy, debug, equal] {
    None,
    // Every target lies in the defenders' warp dampening fields (`warp_in`).
    Dampened,
}

// A unit being printed: a construction site the mode builds up.
struct Print [copy, debug] {
    unit: u32,
    spot: Spot,
    // The Shaper whose beam prints it; `NO_UNIT` on a bay.
    source: u32,
    // The way it goes once printed.
    route: Route,
    // Printed for the round: it musters and goes with it. Else a Shaper's own,
    // sent as soon as it is done.
    round: bool,
    // The formation it is printed with: they finish and go together.
    formation: u16,
    started: u32,
    ticks: u32,
}

// A printed unit waiting for the round to go, near the head of its route.
struct Muster [copy, debug] {
    unit: u32,
    route: Route,
    formation: u16,
}

struct Piece [copy, debug] {
    unit: u32,
    kind: PieceKind,
    // Its place in its kind's arc (`base::slot_at`).
    slot: u8,
    // Tick its printing started.
    started: u32,
    raised: bool,
}

// A Shaper, rising or standing.
struct Node [clone, debug] {
    unit: u32,
    site: u8,
    // What it is: a printer, or the auxiliary kind its site raised
    // (`shapers::raise_kind`; never `Auxiliary`).
    kind: SiteKind,
    // Where it stands: on its site, one Shaper to a site.
    pos: FxVec2,
    // What it prints for: its products are all of this domain.
    domain: Domain,
    // What it prints, the first kind first; more as it levels.
    products: List<u32>,
    level: u16,
    // The round it came online in (the round its ray started, until then).
    born: u16,
    // Tick the ray started. Online once `raised`.
    started: u32,
    raised: bool,
    next_print: u32,
    printed: u32,
    // Metres it is built up to now, climbing toward its level's height
    // (`rules::shaper_height`).
    height: Fx,
    // Tick of its next catch-up level: while it stands below the round's
    // `SurvivalRules::catch_up_level` it gains one every `CATCH_UP_TICKS`.
    next_level_at: u32,
    // Its base: platforms and pylons, raised or being printed (`base`).
    pieces: List<Piece>,
    // Tick it may start its next piece.
    next_piece_at: u32,
    // An auxiliary Shaper's next volley (a Seedcaster), launch (an Unmaker) or
    // fleet (a Gatewright).
    next_fire: u32,
    // Why its last volley was held back, if it was.
    hold: Hold,
    // Metres out its foot is blocked now (`foot`), growing with its height.
    foot: Fx,
}

// Where a defender is: the mode aims the rounds at the nearest of them.
struct Home [copy, debug] {
    seat: u32,
    // Their commander, while it lives.
    commander: u32,
    // Where it stood when the match began.
    start: FxVec2,
}

// The mode: everything Survival holds between ticks.
struct Survival {
    rules: SurvivalRules,
    layout: Layout,
    // The facility's heart, where the ray leaves.
    heart: FxVec2,
    map: MapRec,
    seats: Seats,
    homes: List<Home>,
    // What the Shapers and their bases are made of.
    kit: Kit,
    roster: Roster,
    // The facility's own unit, when the map has one: print beams leave from it.
    engine_unit: Option<u32>,
    // Rounds begun so far; the current one while printing.
    round: u16,
    phase: Phase,
    // Tick the next round starts printing.
    next_at: u32,
    queue: List<Formation>,
    printing: List<Print>,
    // Printed and waiting at the head of their front for the round to go.
    mustered: List<Muster>,
    // Every unit sent in a round and not yet dead.
    waves: List<u32>,
    // How many of `waves`, in order, the defenders are shown wherever they go
    // (`fog`); `waves` only grows.
    followed: usize,
    nodes: List<Node>,
    // Per site: the first round its ray may raise a Shaper there again; a site
    // whose Shaper was destroyed stands empty for a while.
    reseed_from: List<u16>,
    // Squads marked to warp in (`warp_in`), and the auxiliary Shapers' dice.
    warp_ins: warp_in::WarpIns,
    // The Gatewrights' fleets (`fleet`).
    fleets: List<fleet::Fleet>,
    // Marks the Unmakers' warheads are bound for (`warheads`).
    warheads: List<warheads::Bound>,
    rng: Rng,
    nodes_destroyed: u16,
    // The last formation number handed out.
    next_formation: u16,
    // What the round being printed is made of, per domain, then per tech.
    incoming: [[u16; 5]; 3],
    // The heavy wave of the round being printed (or the next): each squad's kind
    // and size.
    incoming_heavy: List<(u32, u16)>,
    // The defenders are all out of the match.
    fallen: bool,
    // What was last shown, so the same thing is not sent every tick (`hud`).
    shown: hud::Shown,
}

// What stops a match being set up, as a line in the game log.
fn refuse<T>(why: @str) -> HostResult<T> {
    host::log(abi::log::ERROR, why);
    Err(HostError::Refused)
}

// Why this map and these players cannot play Survival.
fn problems(input: @ModeInput) -> HostResult<List<Text>> {
    let rules = SurvivalRules::from_values(@input.values);
    var out = Layout::read()?.problems(rules.fronts);
    if Kit::read()?.is_err() {
        out.push(Text::key("survival.check.no_kit"));
    }
    Ok(out)
}

extend Survival {
    // The ways a round can go now (`plan::Lanes`).
    query lanes() -> Lanes {
        var fronts: [List<u8>; 3] = Default::default();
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

    // Where the defenders are: the nearest living defender's commander to the
    // heart, else where the nearest of them started.
    query target() -> HostResult<FxVec2> {
        let alive = self.seats.alive()?;
        var best: Option<(Fx, FxVec2)> = None;
        for home in self.homes.iter().filter(|h| alive & 1 << h.seat != 0) {
            let at = world::unit(home.commander)?.map_or(home.start, |u| world::pos(@u));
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

    // Finds each defender's commander: their mobile builder with the most hit
    // points. A seat with no unit yet is looked at again later.
    update find_homes() -> HostResult<()> {
        for seat in (0..32u32).filter(|s| self.seats.defenders & 1 << s != 0) {
            if self.homes.iter().any(|h| h.seat == seat) {
                continue;
            }
            var best: Option<(i64, u32, FxVec2)> = None;
            for u in world::units(1 << seat, 0, abi::unit::STRUCTURE)? {
                let Some(bp) = world::blueprint(u.bp)? else {
                    continue;
                };
                if bp.flags & abi::bp::BUILDER != 0 && best.is_none_or(|b| bp.hp_max > b.0) {
                    best = Some((bp.hp_max, u.id, world::query_pos(@u)));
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

    // What round `round` will bring, for the HUD between rounds: planned with
    // dice of its own, so the forecast changes nothing.
    update forecast(round: u16) {
        var rng = Rng::new(self.rng.state() ^ round as u64);
        let plan = plan::plan_round(@self.rules, @self.roster, @self.lanes(), round, ~rng);
        self.incoming = plan::tally(@self.roster, @plan);
        self.incoming_heavy = plan::heavy_squads(@plan);
    }

    // A round begins: it is planned and queued for the bays, the Shapers that
    // have stood long enough level, and the ray starts on new sites.
    update begin_round(now: u32) -> HostResult<()> {
        let round = self.round + 1;
        var rng = self.rng;
        let plan = plan::plan_round(@self.rules, @self.roster, @self.lanes(), round, ~rng);
        self.rng = rng;
        self.round = round;
        self.phase = Phase::Printing;
        self.incoming = plan::tally(@self.roster, @plan);
        self.incoming_heavy = plan::heavy_squads(@plan);
        // Playing on with the defenders gone, it prints no more rounds: they still
        // come and its Shapers grow with them.
        self.queue = if self.fallen { List::new() } else { plan };
        self.announce_round(round)?;
        self.level_shapers(round)?;
        for _ in 0..self.rules.nodes_raised(round) {
            self.start_node(now)?;
        }
        win::publish(self)
    }

    // Idle hostile units that are not waiting to muster go at the defenders, and
    // the facility's side is told where they are.
    update hunt() -> HostResult<()> {
        self.find_homes()?;
        let target = self.target()?;
        world::ordered(host::seat_set_objective(self.seats.engine, target))?;
        let idle: List<u32> = world::units(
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
        self.send(@idle, Route::Free, false)
    }
}

game Survival {
    init(input) {
        // mc-core builds its sine table the first time an angle is turned into a
        // direction, which costs most of a tick's fuel: it is built here, on
        // `mc_init`'s budget, and is part of every snapshot after.
        let _ = math::Angle::ZERO.sin();
        var rules = SurvivalRules::from_values(@input.values);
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
        var mode = Survival {
            next_at: now + (rules.grace_secs as u32 * HZ).max(1),
            rules,
            layout,
            heart,
            map: host::map()?,
            seats,
            homes: List::new(),
            kit,
            roster,
            engine_unit,
            round: 0,
            phase: Phase::Grace,
            queue: List::new(),
            printing: List::new(),
            mustered: List::new(),
            waves: List::new(),
            followed: 0,
            nodes: List::new(),
            reseed_from: list[0; sites],
            warp_ins: warp_in::WarpIns::new(seed ^ 0xA87_111E),
            fleets: List::new(),
            warheads: List::new(),
            rng: Rng::new(seed),
            nodes_destroyed: 0,
            next_formation: 0,
            incoming: [[0; 5]; 3],
            incoming_heavy: List::new(),
            fallen: false,
            shown: hud::Shown::default(),
        };
        mode.find_homes()?;
        mode.forecast(1);
        mode.reveal(now, true)?;
        win::publish(@mode)?;
        mode.present(now)?;
        Ok(mode)
    }

    // Survival's tick: after the AI, before the match's program.
    tick(now) {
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

    check(input) {
        CheckReport {
            // A host that cannot be asked says so in the log; the lobby then shows
            // the map as unreadable instead of as fine.
            problems: problems(input)
                .unwrap_or_else(|_| list[Text::key("survival.check.unreadable")]),
        }
    }

    lobby(input) {
        let rules = SurvivalRules::from_values(@input.values);
        let layout = Layout::read().unwrap_or_default();
        let problems = problems(input).unwrap_or_default();
        rules::lobby(@rules, @layout, problems)
    }

    inspect(unit) {
        inspect::panel(self, unit)
    }
}
