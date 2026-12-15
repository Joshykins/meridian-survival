//! What the players choose in the lobby (`SurvivalRules`, read from the mode's
//! option values) and the schedule it sets: the tech each round prints at, what
//! the round is worth, its heavy wave, the Shapers raised, and how a Shaper grows
//! (its levels, the catch-up of a reseeded one, its height and visual tier). All
//! of it is a pure function of the rules, the round and the level, so the lobby
//! shows the same forecast the match plays (`lobby`). What a level is worth in
//! hit points, shield, Lance and interceptors is the Shaper blueprint's `growth`
//! block (data).
//!
//! Nothing here reacts to the defenders. The engine spends what the schedule
//! says, and what it spends is most of what the defenders can reclaim from
//! the wrecks, so a defender who reclaims well grows with it.

use crate::layout::{Domain, Layout, SiteKind};
use crate::text::{ints, t};
use crate::HZ;
use mc_mode_sdk::mc_mode::{
    LobbyView, LobbyWidget, OptionValues, PlotBar, PlotMarker, Text, TextArg, UiTone, ValueUnit,
};

/// The highest tech a unit has.
const MAX_TECH: u8 = 5;
use mc_core::Fx;

/// What the players choose in the lobby (the options of `mode.ron`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SurvivalRules {
    /// Rounds to survive; zero is endless.
    pub(crate) rounds: u16,
    /// Seconds before the first round starts printing.
    pub(crate) grace_secs: u16,
    /// Seconds from one round's launch to the next round's printing.
    pub(crate) interval_secs: u16,
    /// Round size, in thousandths of standard.
    pub(crate) intensity: u16,
    /// Which fronts attack: `Domain::bit`s.
    pub(crate) fronts: u8,
    /// The highest tech the engine replicates.
    pub(crate) tier_cap: u8,
    /// Replication nodes: 0 none, 1 rare, 2 regular, 3 frequent.
    pub(crate) nodes: u8,
    /// A debug run's, never the lobby's: the engine plays on after the defenders fall,
    /// its rounds coming (printing nothing) and its Shapers growing as before, so a
    /// headless run can watch them grow. Set by the mission variable `mode.play_on`.
    pub(crate) play_on: bool,
}

impl Default for SurvivalRules {
    fn default() -> Self {
        SurvivalRules {
            rounds: 15,
            grace_secs: 240,
            interval_secs: 150,
            intensity: 1000,
            fronts: 7,
            tier_cap: 3,
            nodes: 2,
            play_on: false,
        }
    }
}

/// A round's heavy wave: squads of T4 and T5 experimentals, each squad one
/// kind of unit, printed with the round and sent with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HeavyWave {
    /// Materials the wave is worth, taken out of the round's budget.
    pub(crate) value: i64,
    /// Fewest heavies the wave holds however lean `value` is, by intensity.
    pub(crate) floor: u16,
    /// The highest tech it takes: 4, or 5 once the rounds print at T5.
    pub(crate) top: u8,
    /// Chance in percent that a squad is of T5s (0 below T5).
    pub(crate) t5_share: u32,
}

/// Endless rounds the schedule looks ahead through for the first round of a tier.
const LOOK_AHEAD: u16 = 1000;

impl SurvivalRules {
    /// The rules the lobby's option values ask for. The host has resolved them against
    /// the schema; a value out of a field's range still reads as the default.
    pub(crate) fn from_values(values: &OptionValues) -> SurvivalRules {
        let d = SurvivalRules::default();
        let get = |key: &str| values.0.get(key).copied();
        let small = |key: &str, default: u16| {
            get(key)
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(default)
        };
        SurvivalRules {
            rounds: small("rounds", d.rounds),
            grace_secs: small("grace", d.grace_secs).max(1),
            interval_secs: small("interval", d.interval_secs).max(1),
            intensity: small("intensity", d.intensity).max(1),
            fronts: small("fronts", d.fronts as u16).min(7) as u8,
            tier_cap: small("tier_cap", d.tier_cap as u16).clamp(1, MAX_TECH as u16) as u8,
            nodes: small("shapers", d.nodes as u16).min(3) as u8,
            play_on: false,
        }
    }

    pub(crate) fn has(&self, domain: Domain) -> bool {
        self.fronts & domain.bit() != 0
    }

    /// The tech the engine prints at in `round` (1-based).
    pub(crate) fn tier_at(&self, round: u16) -> u8 {
        let cap = self.tier_cap.clamp(1, MAX_TECH) as u32;
        let r = round.max(1) as u32 - 1;
        // Endless climbs a tier every six rounds.
        let tier = if self.rounds == 0 {
            1 + r / 6
        } else {
            1 + r * cap / self.rounds as u32
        };
        tier.min(cap) as u8
    }

    /// The first round that prints at `tier` or above, if one does.
    pub(crate) fn first_round_of(&self, tier: u8) -> Option<u16> {
        let last = if self.rounds == 0 {
            LOOK_AHEAD
        } else {
            self.rounds
        };
        (1..=last).find(|r| self.tier_at(*r) >= tier)
    }

    /// Materials the engine spends on `round`: 800 at the first, a quarter
    /// more each round after, with no ceiling. Tiers cost about four times the
    /// one below, so this keeps the rounds' numbers up as the tiers climb.
    pub(crate) fn budget(&self, round: u16) -> i64 {
        let mut materials: i64 = 800;
        for _ in 1..round.clamp(1, 200) {
            materials = (materials * 5 / 4).min(1 << 40);
        }
        materials * self.intensity as i64 / 1000
    }

    /// The heavy wave of `round`, if it has one. Heavy waves start with the
    /// first T4 round and come every third round, then every other from six
    /// rounds on and every round from twelve (all of it six rounds sooner at
    /// Onslaught and above). A wave takes a quarter of the round's budget,
    /// two points more each round after the first T4 one, up to half: it grows
    /// with the rounds and has no count of its own.
    pub(crate) fn heavy_wave(&self, round: u16) -> Option<HeavyWave> {
        let round = round.max(1);
        let first = self.first_round_of(4)?;
        if round < first {
            return None;
        }
        let since = round - first;
        let pace = since + if self.intensity >= 2200 { 6 } else { 0 };
        let every = match pace {
            0..=5 => 3,
            6..=11 => 2,
            _ => 1,
        };
        if !since.is_multiple_of(every) {
            return None;
        }
        let share = (25 + 2 * since as i64).min(50);
        let top = self.tier_at(round);
        let t5_share = match self.first_round_of(5) {
            Some(f5) if top >= 5 => (30 + 5 * (round - f5) as u32).min(80),
            _ => 0,
        };
        Some(HeavyWave {
            value: self.budget(round) * share / 100,
            floor: (self.intensity as u32 * 2 / 1000).max(1) as u16,
            top,
            t5_share,
        })
    }

    /// What the round's ordinary formations share: its budget less its heavy wave.
    pub(crate) fn formation_budget(&self, round: u16) -> i64 {
        self.budget(round) - self.heavy_wave(round).map_or(0, |w| w.value)
    }

    /// Units in one of the round's ordinary formations: six at the first, one
    /// more every other round, up to 24. One formation is printed on one bay's
    /// apron, so a bigger round brings more formations, not bigger ones.
    pub(crate) fn formation_size(&self, round: u16) -> usize {
        (6 + round as usize / 2).min(24)
    }

    /// Shapers the facility starts raising as `round` begins: it wakes as the
    /// rounds climb, so more come each round (up to `node_limit` standing).
    pub(crate) fn nodes_raised(&self, round: u16) -> usize {
        let r = round as usize;
        match self.nodes {
            0 => 0,
            // One every third round from the third.
            1 => (r >= 3 && (r - 3).is_multiple_of(3)) as usize,
            // One a round from the second, two from the seventh, three from the twelfth.
            2 if r >= 2 => 1 + (r >= 7) as usize + (r >= 12) as usize,
            2 => 0,
            // From the first: one, two from the fourth, three from the eighth, four from the twelfth.
            _ if r >= 1 => 1 + (r >= 4) as usize + (r >= 8) as usize + (r >= 12) as usize,
            _ => 0,
        }
    }

    /// Most Shapers standing at once.
    pub(crate) fn node_limit(&self) -> usize {
        match self.nodes {
            0 => 0,
            1 => 6,
            2 => 12,
            _ => 18,
        }
    }

    /// Whether a Shaper that came online in round `born` gains a level as
    /// `round` begins: every second round it stands, every round from the
    /// twentieth. Its level has no ceiling.
    pub(crate) fn shaper_levels_up(&self, round: u16, born: u16) -> bool {
        let age = round.saturating_sub(born);
        age > 0 && (round >= 20 || age.is_multiple_of(2))
    }

    /// The level a Shaper that has stood since the first round has reached as
    /// `round` begins.
    pub(crate) fn round_level(&self, round: u16) -> u16 {
        (2..=round).fold(1u16, |l, r| {
            l.saturating_add(self.shaper_levels_up(r, 1) as u16)
        })
    }

    /// The level a Shaper raised as `round` begins quickly evolves to
    /// (`CATCH_UP_TICKS` a level): three quarters of one that stood from the
    /// start, so a reseeded Shaper is a match for the round, and one that was
    /// never killed is still the bigger.
    pub(crate) fn catch_up_level(&self, round: u16) -> u16 {
        let l = self.round_level(round);
        (l - l / 4).max(1)
    }
}

/// Ticks between levels while a newly raised Shaper evolves to its catch-up level.
pub(crate) const CATCH_UP_TICKS: u32 = 15 * HZ;

/// The first round a site whose Shaper died in round `died` may be reseeded in:
/// it stands empty for the rest of that round and the next.
pub(crate) fn reseed_round(died: u16) -> u16 {
    died.saturating_add(2)
}

/// Metres a Shaper of `level` stands when fully grown: 60 at level 1, about
/// 700 by level 10 and 1000 by 20, toward 1160.
/// `60 + 1100 * (1 - 0.9^(level - 1))`.
pub(crate) fn shaper_height(level: u16) -> Fx {
    let mut left = Fx::ONE;
    // 0.9^200 is below what Fx resolves: a deliberate bound, not a ceiling on the level.
    for _ in 1..level.clamp(1, 200) {
        left *= Fx::ratio(9, 10);
    }
    Fx::from_int(60) + Fx::from_int(1100) * (Fx::ONE - left)
}

/// Metres a Shaper's built height climbs a tick toward its level's height:
/// 3 m/s, so it is seen to build.
pub(crate) const CLIMB_PER_TICK: Fx = Fx(3 * Fx::ONE.0 / HZ as i64);

/// Print platforms a Shaper of `level` raises in front of itself: (ordinary,
/// great). One more every third level; great ones, for the big units, from
/// level 8 and one more every sixth. The site's room holds the arcs: past it
/// they stop (`base::slot_at`).
pub(crate) fn shaper_platforms(level: u16) -> (usize, usize) {
    let small = 1 + level.saturating_sub(1) as usize / 3;
    let great = if level >= 8 {
        1 + (level - 8) as usize / 6
    } else {
        0
    };
    (small, great)
}

/// Pylons a Shaper of `level` raises at its sides and behind: one every third level.
pub(crate) fn shaper_pylons(level: u16) -> usize {
    level as usize / 3
}

/// What `pylons` standing pylons add to their Shaper's dome a second: a quarter of
/// what the dome refills by itself (`regen`, a second) each.
pub(crate) fn pylon_feed(regen: Fx, pylons: usize) -> Fx {
    regen * pylons as i32 / 4
}

/// Ticks a piece of a Shaper's base takes to print.
pub(crate) const PIECE_RAISE_TICKS: u32 = 12 * HZ;
/// Ticks between one piece done and the next started.
pub(crate) const PIECE_GAP_TICKS: u32 = 4 * HZ;
/// Ticks after a piece is destroyed before the Shaper raises its next.
pub(crate) const PIECE_LOST_TICKS: u32 = 45 * HZ;

/// Metres from its middle to the edge of the foot of a Shaper of `kind` standing
/// `height` metres tall: it grows broad as it grows tall. With grown = `(height - 60) /
/// 1100` (0 at level 1, about 0.61 at level 10 and 0.86 at 20), a printer's is
/// `30 + 170 * grown` (30 m at level 1, 134 m at 10, 177 m at 20), never past 200 m; an
/// auxiliary Shaper's `28 + 150 * grown` (28, 120, 158 m), never past 180 m. Its base's
/// pieces stand out past it (`base::slot_at`). The model is drawn to match
/// (mc-models `shaper::reach`, a test in mc-render holds the two equal).
pub(crate) fn shaper_foot(kind: SiteKind, height: Fx) -> Fx {
    let grown = ((height - Fx::from_int(60)) / 1100).clamp(Fx::ZERO, Fx::ONE);
    let (least, spread, most) = if kind.is_auxiliary() {
        (28, 150, 180)
    } else {
        (30, 170, 200)
    };
    (Fx::from_int(least) + grown * spread).min(Fx::from_int(most))
}

/// A Shaper's visual tier: one every four levels, each a stage, collar or ring more.
pub(crate) fn shaper_tier(level: u16) -> u8 {
    (1 + level.saturating_sub(1) / 4).min(u8::MAX as u16) as u8
}

/// What a Shaper of `level` prints in one go: light units (T1-T3), then heavies.
/// Two light units and one more a level (one more again when they are T1);
/// from level 8, with a heavy product, one heavy and one more every four levels.
pub(crate) fn shaper_batch(level: u16, light_tech: u8, has_heavy: bool) -> (usize, usize) {
    let light = 2 + level as usize + (light_tech <= 1) as usize;
    let heavy = if has_heavy && level >= 8 {
        1 + (level as usize - 8) / 4
    } else {
        0
    };
    (light, heavy)
}

/// Whether a Shaper reaching `level` takes on a new light product (every other level from 3).
pub(crate) fn shaper_gains_product(level: u16) -> bool {
    level >= 3 && level % 2 == 1
}

/// Whether a Shaper reaching `level` takes on a heavy product (8, then every four levels).
pub(crate) fn shaper_gains_heavy(level: u16) -> bool {
    level >= 8 && (level - 8).is_multiple_of(4)
}

/// The first round the ray may raise a Shaper of `kind`: printers from the first, the
/// auxiliary Seedcasters (warp-ins) from the third, Unmakers (nukes) from the sixth and
/// Gatewrights (fleets) from the eighth, so the defenders have a base to lose before the
/// squads come. An `Auxiliary` site may raise from the earliest of them.
pub(crate) fn aux_first_round(kind: SiteKind) -> u16 {
    match kind {
        SiteKind::Printer => 1,
        SiteKind::Artillery | SiteKind::Auxiliary => 3,
        SiteKind::Nuke => 6,
        SiteKind::Fleet => 8,
    }
}

/// Squads a Seedcaster of `level` warps in a volley: one, and one more every sixth level.
pub(crate) fn squads_per_volley(level: u16) -> usize {
    1 + level.max(1) as usize / 6
}

/// Ticks between a Seedcaster's volleys: 75 s at level 1, quicker as it levels (50 s at
/// 10, 37 s at 20), never under 20 s.
pub(crate) fn volley_ticks(level: u16) -> u32 {
    (75 * HZ * 20 / (20 + level.min(1000) as u32)).max(20 * HZ)
}

/// Ticks from a squad's mark being announced to its warping in: 16 s shortened as the
/// Seedcaster levels (15 s at level 1, 12 s at 7), never under 10 s, so the defenders
/// always have time to see it coming.
pub(crate) fn warp_in_ticks(level: u16) -> u32 {
    (16 * HZ * 20 / (20 + level.min(1000) as u32)).max(10 * HZ)
}

/// The units one warp-in brings: light units (T1-T3), then heavies. Three light units and
/// one more every other level (one more again when they are T1); from level 8, with a
/// heavy product, one heavy and one more every sixth level.
pub(crate) fn squad_size(level: u16, light_tech: u8, has_heavy: bool) -> (usize, usize) {
    let light = 3 + level as usize / 2 + (light_tech <= 1) as usize;
    let heavy = if has_heavy && level >= 8 {
        1 + (level as usize - 8) / 6
    } else {
        0
    };
    (light, heavy)
}

/// The shock where a squad warps in: (radius in metres, damage over it). Modest, the squad
/// is the threat: 40 m and 600 at level 1, two metres more a level up to 100 m, and a
/// tenth more damage a level.
pub(crate) fn arrival_shock(level: u16) -> (Fx, Fx) {
    let steps = level.max(1) - 1;
    let radius = Fx::from_int(40 + 2 * steps.min(30) as i32);
    let mut damage = Fx::from_int(600);
    // A bound on the compounding (1.1^200 is past any hull), not on the level.
    for _ in 0..steps.min(200) {
        damage = (damage * Fx::ratio(11, 10)).min(Fx::from_int(1_000_000));
    }
    (radius, damage)
}

/// Ticks a squad's print takes as it warps in, and the share of it already done as it
/// comes out: it arrives two thirds whole and is finished a second later.
pub(crate) const WARP_IN_PRINT_TICKS: u32 = 3 * HZ;
pub(crate) const WARP_IN_WHOLE: (u32, u32) = (2, 3);

/// Silos an Unmaker of `level` raises behind itself: one, and one more every eighth level.
pub(crate) fn shaper_silos(level: u16) -> usize {
    1 + level.max(1).saturating_sub(1) as usize / 8
}

/// Ticks between two warheads out of one Unmaker's silos: 30 s at level 1, quicker as it
/// levels, never under 6 s. Its silos' stock and round time grow by their `growth` block.
pub(crate) fn launch_gap_ticks(level: u16) -> u32 {
    (30 * HZ * 20 / (20 + level.min(1000) as u32)).max(6 * HZ)
}

/// Warships one fleet of a Gatewright of `level` holds: (light, capital). Two light ships
/// and one more every fourth level; from level 10 a capital ship, one more every eighth
/// level (capitals only once the rounds print at T4: none is in its roster before).
pub(crate) fn fleet_size(level: u16) -> (usize, usize) {
    let light = 2 + level as usize / 4;
    let capital = if level >= 10 {
        1 + (level as usize - 10) / 8
    } else {
        0
    };
    (light, capital)
}

/// Classes a Gatewright of `level` builds from, the cheapest first: (light, capital). The
/// cheapest light class, one bigger every fifth level; from level 10 the cheapest capital
/// class, one bigger every tenth.
pub(crate) fn fleet_classes(level: u16) -> (usize, usize) {
    let light = 1 + level as usize / 5;
    let capital = if level >= 10 {
        1 + (level as usize - 10) / 10
    } else {
        0
    };
    (light, capital)
}

/// Ticks a Gatewright rests between one fleet warping in and the next starting to print:
/// 90 s at level 1, quicker as it levels (60 s at 10), never under 40 s.
pub(crate) fn fleet_gap_ticks(level: u16) -> u32 {
    (90 * HZ * 20 / (20 + level.min(1000) as u32)).max(40 * HZ)
}

/// Ticks a fleet's mark is announced before its ships start to spool their drives. The
/// spool and the jump follow (`warp.rs`), so the whole warning is longer.
pub(crate) const FLEET_LEAD_TICKS: u32 = 20 * HZ;

/// Shapers the ray starts raising over the whole match (`rounds` of them), no more
/// than may stand at once.
fn shapers_raised(rules: &SurvivalRules, rounds: u16) -> usize {
    (1..=rounds)
        .map(|r| rules.nodes_raised(r))
        .sum::<usize>()
        .min(rules.node_limit())
}

/// The lobby's forecast: what these rules bring, before the match is made.
/// `layout` gives the map's fronts and Shaper sites; `problems` explains why the
/// map cannot host these rules.
pub(crate) fn lobby(rules: &SurvivalRules, layout: &Layout, problems: Vec<Text>) -> LobbyView {
    let mut widgets = Vec::new();
    let endless = rules.rounds == 0;
    let rounds = if endless { 30 } else { rules.rounds.max(1) };
    let sites = layout.sites.len();

    // Count active fronts per domain on this map so stacked bar shares match the map.
    let mut land_lanes = 0i64;
    let mut air_lanes = 0i64;
    let mut naval_lanes = 0i64;
    for f in &layout.fronts {
        if !rules.has(f.domain) {
            continue;
        }
        match f.domain {
            Domain::Land => land_lanes += 1,
            Domain::Air => air_lanes += 1,
            Domain::Naval => naval_lanes += 1,
        }
    }
    let total_lanes = (land_lanes + air_lanes + naval_lanes).max(1);

    let mut legend = Vec::new();
    if land_lanes > 0 {
        legend.push((t("survival.domain.land"), UiTone::Land));
    }
    if air_lanes > 0 {
        legend.push((t("survival.domain.air"), UiTone::Air));
    }
    if naval_lanes > 0 {
        legend.push((t("survival.domain.naval"), UiTone::Navy));
    }
    let any_heavy = (1..=rounds).any(|r| rules.heavy_wave(r).is_some());
    if any_heavy {
        legend.push((t("survival.lobby.legend_heavy"), UiTone::Heavy));
    }
    if rules.nodes > 0 && sites > 0 {
        legend.push((t("survival.lobby.legend_shaper"), UiTone::Accent));
    }

    // Sample rounds into bars (up to 30 bars so wide round counts stay crisp).
    let step: u16 = if rounds > 30 { 2 } else { 1 };
    let mut bars = Vec::new();
    let mut prev_band = 0u8;
    let mut raised_so_far = 0usize;
    let max_nodes = rules.node_limit().min(sites);
    let mut r = 1u16;
    while r <= rounds {
        let tier = rules.tier_at(r);
        let budget = rules.budget(r);
        let heavy = rules.heavy_wave(r);
        let heavy_val = heavy.map_or(0, |h| h.value);
        let form_val = (budget - heavy_val).max(0);
        let mut segments = Vec::new();
        if land_lanes > 0 {
            segments.push((form_val * land_lanes / total_lanes, UiTone::Land));
        }
        if air_lanes > 0 {
            segments.push((form_val * air_lanes / total_lanes, UiTone::Air));
        }
        if naval_lanes > 0 {
            segments.push((form_val * naval_lanes / total_lanes, UiTone::Navy));
        }
        if heavy_val > 0 {
            segments.push((heavy_val, UiTone::Heavy));
        }
        let raised = rules
            .nodes_raised(r)
            .min(max_nodes.saturating_sub(raised_so_far));
        raised_so_far += raised;
        let marker = heavy.map(|h| {
            if h.top >= 5 {
                PlotMarker::HexFilled
            } else {
                PlotMarker::Hex
            }
        });
        let band_label = (tier != prev_band).then(|| ints("survival.lobby.band", &[tier as i64]));
        prev_band = tier;
        let show_tick = r == 1 || r == rounds || (r % 5 == 0 && rounds - r >= 2);
        let x_label = show_tick.then(|| ints("survival.lobby.round_tick", &[r as i64]));
        let budget_fx = Fx::from_int(budget.min(i32::MAX as i64) as i32).raw();
        let detail_key = if heavy.is_some() {
            "survival.lobby.bar_detail_heavy"
        } else {
            "survival.lobby.bar_detail"
        };
        let detail = Some(Text {
            key: detail_key.into(),
            args: vec![
                TextArg::Int(r as i64),
                TextArg::Int(tier as i64),
                TextArg::Value {
                    value: budget_fx,
                    unit: ValueUnit::Materials,
                },
                TextArg::Int(raised as i64),
            ],
        });
        bars.push(PlotBar {
            value: budget_fx,
            tone: if heavy.is_some() {
                UiTone::Heavy
            } else {
                UiTone::Accent
            },
            band: tier,
            pips: raised.min(4) as u8,
            segments,
            marker,
            band_label,
            x_label,
            detail,
        });
        if r < rounds && r.saturating_add(step) > rounds {
            r = rounds;
        } else {
            r = r.saturating_add(step);
        }
    }

    let shapers = shapers_raised(rules, rounds).min(sites);
    let summary = if endless {
        Some(Text {
            key: "survival.lobby.summary_endless".into(),
            args: vec![
                TextArg::Value {
                    value: rules.grace_secs as i64,
                    unit: ValueUnit::Seconds,
                },
                TextArg::Int(rules.tier_at(rounds) as i64),
                TextArg::Int(shapers as i64),
            ],
        })
    } else {
        let secs = rules.grace_secs as i64 + rules.interval_secs as i64 * (rounds as i64 - 1);
        Some(Text {
            key: "survival.lobby.summary".into(),
            args: vec![
                TextArg::Int(rounds as i64),
                TextArg::Value {
                    value: secs,
                    unit: ValueUnit::Seconds,
                },
                TextArg::Value {
                    value: rules.grace_secs as i64,
                    unit: ValueUnit::Seconds,
                },
                TextArg::Int(rules.tier_at(rounds) as i64),
                TextArg::Int(shapers as i64),
            ],
        })
    };

    widgets.push(LobbyWidget::Plot {
        title: t("survival.lobby.forecast"),
        unit: ValueUnit::Materials,
        bars,
        legend,
        summary,
    });
    widgets.push(LobbyWidget::Note {
        text: t("survival.lobby.reclaim"),
        tone: UiTone::Neutral,
    });
    for text in problems {
        widgets.push(LobbyWidget::Note {
            text,
            tone: UiTone::Bad,
        });
    }
    LobbyView { widgets }
}
