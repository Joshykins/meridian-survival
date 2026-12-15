//! What the players are told: the Survival card on the HUD (a `UiTree` the game
//! draws), and the banners, toasts and sound cues of the things that happen
//! (`ModeEvent`s). The mode names text by key (`text`), sounds by the cue events
//! `mode.ron` binds, and effects by its recipes; the game does the rest.

use crate::layout::{Domain, Site, SiteKind};
use crate::text::{ints, t};
use crate::{marks, world, Hold, Node, Phase, Survival, HZ, RAISE_TICKS};
use mc_core::{Fx, FxVec2};
use mc_mode_sdk::abi;
use mc_mode_sdk::mc_mode::{
    Audience, MarkShape, ModeEvent, ObjectiveState, TallyItem, Text, TextArg, UiCard, UiChip,
    UiClick, UiNode, UiTone, UiTree, ValueUnit,
};
use mc_mode_sdk::{host, HostResult};

/// Ticks between two looks at what to show: the card and the marks are rebuilt
/// twice a second, and sent only when they changed.
const SHOW_EVERY: u32 = HZ / 2;
/// Ticks a tier banner stays up.
const BANNER_TICKS: u32 = 55;
/// Heavy squads listed on the card. A cap on the card's length (a card holds 64
/// lines), not on the wave: the toast names it whole and the count line is of all.
const HEAVY_ROWS: usize = 6;
/// Site lines on the card, for the same reason; the map's marks show every site.
const SITE_ROWS: usize = 24;

/// What was last sent, so the same thing is not sent again.
#[derive(Default)]
pub(crate) struct Shown {
    ui: UiTree,
    marks: Vec<mc_mode_sdk::mc_mode::Mark>,
    beams: Vec<(u32, u32, u32)>,
    ambient: Option<Fx>,
    /// The Shapers the defenders' AI was last sent at.
    objectives: Vec<u32>,
}

fn toast(text: Text, tone: UiTone) -> HostResult<()> {
    host::emit(&ModeEvent::Toast {
        text,
        tone,
        audience: Audience::All,
    })
}

/// A sound cue: `mode.ron` binds the event to a sound of the bundle.
fn cue(event: &str, at: Option<FxVec2>) -> HostResult<()> {
    host::emit(&ModeEvent::Cue {
        event: event.into(),
        at,
        audience: Audience::All,
    })
}

/// An effect of `mode.ron`'s recipes, on the ground at `at`.
fn vfx(recipe: &str, at: FxVec2) -> HostResult<()> {
    host::emit(&ModeEvent::Vfx {
        recipe: recipe.into(),
        at: at.extend(host::map_height(at)),
    })
}

/// A text argument naming a unit by its blueprint's key: the game shows its name.
fn unit_word(bp: u32) -> TextArg {
    TextArg::Word(host::bp_key(bp).unwrap_or_default())
}

fn site_word(site: &Site) -> TextArg {
    TextArg::Word(site.name.clone())
}

pub(crate) fn round_launched(round: u16, units: u32) -> HostResult<()> {
    toast(
        ints(
            "survival.toast.round_inbound",
            &[round as i64, units as i64],
        ),
        UiTone::Bad,
    )?;
    cue("survival_launch", None)
}

pub(crate) fn node_raising(site: &Site, kind: SiteKind, product: Option<u32>) -> HostResult<()> {
    let text = match (kind, product) {
        (SiteKind::Printer, Some(p)) => Text {
            key: "survival.toast.shaper_rising_prints".into(),
            args: vec![site_word(site), unit_word(p)],
        },
        _ => Text {
            key: "survival.toast.shaper_rising".into(),
            args: vec![site_word(site), TextArg::Key(kind.key().into())],
        },
    };
    toast(text, UiTone::Warn)?;
    cue("survival_node_raising", Some(site.at))
}

pub(crate) fn node_online(site: &Site, kind: SiteKind, product: Option<u32>) -> HostResult<()> {
    let text = match (kind, product) {
        (SiteKind::Printer, Some(p)) => Text {
            key: "survival.toast.shaper_online_prints".into(),
            args: vec![site_word(site), unit_word(p)],
        },
        _ => Text {
            key: "survival.toast.shaper_online".into(),
            args: vec![site_word(site), TextArg::Key(kind.key().into())],
        },
    };
    toast(text, UiTone::Bad)?;
    cue("survival_node_online", Some(site.at))
}

pub(crate) fn shaper_levelled(site: &Site, level: u16, added: Option<u32>) -> HostResult<()> {
    // A level with nothing new to print is seen on the card and the tower, not told.
    let Some(added) = added else {
        return Ok(());
    };
    toast(
        Text {
            key: "survival.toast.shaper_level".into(),
            args: vec![
                site_word(site),
                TextArg::Int(level as i64),
                unit_word(added),
            ],
        },
        UiTone::Warn,
    )?;
    cue("survival_shaper_level", Some(site.at))
}

pub(crate) fn node_destroyed(site: &Site, raised: bool) -> HostResult<()> {
    let key = if raised {
        "survival.toast.shaper_down"
    } else {
        "survival.toast.shaper_down_unfinished"
    };
    toast(
        Text {
            key: key.into(),
            args: vec![site_word(site)],
        },
        UiTone::Good,
    )?;
    cue("survival_node_down", Some(site.at))
}

pub(crate) fn warp_in_marked(site: &Site, at: FxVec2, units: u32, ticks: u32) -> HostResult<()> {
    toast(
        Text {
            key: "survival.toast.warp_in".into(),
            args: vec![
                site_word(site),
                TextArg::Int(units as i64),
                TextArg::Value {
                    value: ticks as i64,
                    unit: ValueUnit::Ticks,
                },
            ],
        },
        UiTone::Bad,
    )?;
    cue("progenitor_volley", Some(at))
}

pub(crate) fn warp_in_cancelled(site: &Site, at: FxVec2, units: u32) -> HostResult<()> {
    toast(
        Text {
            key: "survival.toast.warp_in_blocked".into(),
            args: vec![site_word(site), TextArg::Int(units as i64)],
        },
        UiTone::Good,
    )?;
    vfx("warp_cancel", at)?;
    cue("progenitor_warp_cancel", Some(at))
}

pub(crate) fn warp_in_arrived(at: FxVec2) -> HostResult<()> {
    vfx("warp_in", at)?;
    cue("progenitor_warp_in", Some(at))
}

pub(crate) fn fleet_marked(site: &Site, at: FxVec2, ships: u32, ticks: u32) -> HostResult<()> {
    toast(
        Text {
            key: "survival.toast.fleet".into(),
            args: vec![
                site_word(site),
                TextArg::Int(ships as i64),
                TextArg::Value {
                    value: ticks as i64,
                    unit: ValueUnit::Ticks,
                },
            ],
        },
        UiTone::Bad,
    )?;
    cue("progenitor_fleet_mark", Some(at))
}

pub(crate) fn fleet_arrived(at: FxVec2) -> HostResult<()> {
    vfx("fleet_arrival", at)?;
    cue("progenitor_fleet_arrival", Some(at))
}

/// A warhead is away: its mark is shown to the defenders on the map and the
/// minimap until it lands.
pub(crate) fn warhead_launched(defenders: u32, at: FxVec2, radius: Fx) -> HostResult<()> {
    host::mark_set(&abi::StrategicMarkRec {
        id: 0,
        shape: MarkShape::Cross as u32,
        tone: UiTone::Bad as u32,
        seat_mask: defenders,
        unit: -1,
        x: at.x.raw(),
        y: at.y.raw(),
        radius: radius.raw(),
        ticks: crate::warheads::FLIGHT_TICKS,
        minimap: 1,
    })?;
    toast(t("survival.toast.warhead"), UiTone::Bad)?;
    cue("progenitor_nuke_launch", None)
}

pub(crate) fn survived(rounds: u16) -> HostResult<()> {
    toast(
        ints("survival.toast.survived", &[rounds as i64]),
        UiTone::Good,
    )
}

impl Survival {
    /// A round starts printing: the defenders are told, and of a new tier and a
    /// heavy wave with it.
    pub(crate) fn announce_round(&self, round: u16) -> HostResult<()> {
        let last = self.rules.rounds != 0 && round >= self.rules.rounds;
        let text = if last {
            t("survival.toast.final_round")
        } else {
            ints("survival.toast.round_building", &[round as i64])
        };
        toast(text, UiTone::Accent)?;
        cue("survival_round", None)?;
        let tier = self.rules.tier_at(round);
        if round > 1 && tier > self.rules.tier_at(round - 1) {
            let sub_key = if tier >= 4 {
                "survival.banner.tier_heavy_sub"
            } else {
                "survival.banner.tier_sub"
            };
            host::emit(&ModeEvent::Banner {
                text: ints("survival.banner.tier", &[tier as i64]),
                tone: if tier >= 4 {
                    UiTone::Heavy
                } else {
                    UiTone::Accent
                },
                ticks: BANNER_TICKS,
                subtitle: Some(ints(sub_key, &[tier as i64])),
            })?;
            toast(ints("survival.toast.tier", &[tier as i64]), UiTone::Warn)?;
            cue("survival_tier", None)?;
        }
        if let Some((bp, n)) = self.incoming_heavy.first() {
            let squads = self.incoming_heavy.len() as i64;
            toast(
                Text {
                    key: "survival.toast.heavy_wave".into(),
                    args: vec![
                        TextArg::Int(squads),
                        TextArg::Int(*n as i64),
                        unit_word(*bp),
                    ],
                },
                UiTone::Bad,
            )?;
            cue("survival_heavy", None)?;
        }
        Ok(())
    }

    /// The defenders the built-in AI plays make for the standing Shapers, the bonus
    /// objectives; with none standing they are left to their own plans.
    fn objectives(&mut self) -> HostResult<()> {
        if self.seats.ai == 0 {
            return Ok(());
        }
        let standing: Vec<u32> = self
            .nodes
            .iter()
            .filter(|n| n.raised)
            .map(|n| n.unit)
            .collect();
        if standing != self.shown.objectives {
            world::ordered(host::set_objective_units(self.seats.ai, &standing))?;
            self.shown.objectives = standing;
        }
        Ok(())
    }

    /// Shows what changed since last time: the card, the marks, the beams, their
    /// hum, the defenders' AI's objectives and how awake the facility is.
    pub(crate) fn present(&mut self, now: u32) -> HostResult<()> {
        let beams = self.beams();
        if beams != self.shown.beams {
            host::view_beams(&beams)?;
            self.shown.beams = beams;
        }
        self.objectives()?;
        // The beams' hum starts and stops with them; the card keeps its beat.
        let loops = self.loops();
        let card_due = now.is_multiple_of(SHOW_EVERY) || self.shown.ui.cards.is_empty();
        if !card_due && loops == self.shown.ui.loops {
            return Ok(());
        }
        let cards = if card_due {
            vec![self.card(now)?]
        } else {
            self.shown.ui.cards.clone()
        };
        let ui = UiTree { cards, loops };
        if !card_due {
            host::view_ui(&ui)?;
            self.shown.ui = ui;
            return Ok(());
        }
        if ui != self.shown.ui {
            host::view_ui(&ui)?;
            self.shown.ui = ui;
        }
        let marks = marks::marks(self, now);
        if marks != self.shown.marks {
            host::view_marks(&marks)?;
            self.shown.marks = marks;
        }
        let ambient = self.activity();
        if self.shown.ambient != Some(ambient) {
            host::view_ambient(ambient)?;
            self.shown.ambient = Some(ambient);
        }
        Ok(())
    }

    /// How awake the facility is, 0..1: it climbs with the rounds and the Shapers
    /// online. The renderer brightens the Precursor light with it.
    fn activity(&self) -> Fx {
        let online = self.nodes.iter().filter(|n| n.raised).count() as i64;
        let rounds = if self.rules.rounds == 0 {
            20
        } else {
            self.rules.rounds as i64
        };
        let done = Fx::ratio((self.round as i64).min(rounds), rounds);
        (Fx::ratio(15, 100) + Fx::ratio(55, 100) * done + Fx::ratio(4, 100) * online as i32)
            .min(Fx::ONE)
    }

    /// The Survival card.
    fn card(&self, now: u32) -> HostResult<UiCard> {
        let rules = &self.rules;
        let now_round = self.round.max(1);
        let tier = rules.tier_at(now_round);
        let tier_tone = if tier >= 4 {
            UiTone::Heavy
        } else {
            UiTone::Accent
        };
        let hostile = world::units(
            self.seats.engine_mask(),
            abi::unit::BUILT,
            abi::unit::STRUCTURE,
        )?
        .len();
        let mut nodes = Vec::new();
        nodes.push(self.hero_node(now, tier_tone, hostile));
        self.wave_lines(&mut nodes, tier, hostile);
        if self.nodes.iter().any(|n| n.hold == Hold::Dampened) {
            nodes.push(UiNode::Text {
                text: t("survival.hud.dampened"),
                tone: UiTone::Good,
            });
        }
        self.site_lines(&mut nodes, now);
        Ok(UiCard {
            key: "survival".into(),
            title: t("survival.hud.title"),
            tone: tier_tone,
            audience: Audience::All,
            chips: vec![UiChip {
                text: ints("survival.hud.tier_badge", &[tier as i64]),
                tone: tier_tone,
            }],
            nodes,
        })
    }

    /// Prominent round/phase hero header with countdown or build-wave progress bar.
    fn hero_node(&self, now: u32, tier_tone: UiTone, hostile: usize) -> UiNode {
        let rules = &self.rules;
        let sub = if rules.rounds == 0 {
            Some(t("survival.hud.endless_sub"))
        } else {
            Some(ints("survival.hud.of_rounds", &[rules.rounds as i64]))
        };
        match self.phase {
            Phase::Grace | Phase::Launched => {
                let wait_ticks = if self.phase == Phase::Grace {
                    (rules.grace_secs as u32 * HZ).max(1)
                } else {
                    (rules.interval_secs as u32 * HZ).max(1)
                };
                let left = self.next_at.saturating_sub(now).min(wait_ticks);
                UiNode::Hero {
                    label: t("survival.hud.round_label"),
                    value: ints("survival.hud.round_num", &[self.round as i64]),
                    sub,
                    right_label: t(if self.phase == Phase::Grace {
                        "survival.hud.first_wave_in"
                    } else {
                        "survival.hud.next_round_in"
                    }),
                    right_value: None,
                    until_tick: Some(self.next_at as u64),
                    bar_value: left as i64,
                    bar_max: wait_ticks as i64,
                    tone: tier_tone,
                    glint: false,
                }
            }
            Phase::Printing => {
                let size: i64 = self.incoming.iter().flatten().map(|n| *n as i64).sum();
                let left = self.queue.iter().map(|f| f.units.len()).sum::<usize>()
                    + self.printing.iter().filter(|p| p.round).count();
                let done = (size - left as i64).clamp(0, size.max(1));
                UiNode::Hero {
                    label: t("survival.hud.round_label"),
                    value: ints("survival.hud.round_num", &[self.round as i64]),
                    sub,
                    right_label: t("survival.hud.building_wave"),
                    right_value: Some(t("survival.hud.status_building")),
                    until_tick: None,
                    bar_value: done,
                    bar_max: size.max(1),
                    tone: UiTone::Accent,
                    glint: true,
                }
            }
            Phase::Final => UiNode::Hero {
                label: t("survival.hud.round_label"),
                value: ints("survival.hud.round_num", &[self.round as i64]),
                sub,
                right_label: t("survival.hud.status_final"),
                right_value: Some(ints("survival.hud.remaining_units", &[hostile as i64])),
                until_tick: None,
                bar_value: 1,
                bar_max: 1,
                tone: UiTone::Warn,
                glint: false,
            },
            Phase::Won => UiNode::Hero {
                label: t("survival.hud.round_label"),
                value: ints("survival.hud.round_num", &[self.round as i64]),
                sub,
                right_label: t("survival.hud.status_survived"),
                right_value: Some(t("survival.hud.survived")),
                until_tick: None,
                bar_value: 1,
                bar_max: 1,
                tone: UiTone::Good,
                glint: false,
            },
        }
    }

    /// What the round being printed (or the next one) is made of: compact domain
    /// icon tally strip, Shaper rise pips, hostiles count, reclaim pace, and heavies.
    fn wave_lines(&self, nodes: &mut Vec<UiNode>, tier: u8, hostile: usize) {
        if matches!(self.phase, Phase::Final | Phase::Won) {
            return;
        }
        let next_tier_note = if tier < self.rules.tier_cap {
            self.rules.first_round_of(tier + 1).map(|r| {
                ints(
                    "survival.hud.next_tier",
                    &[
                        tier as i64 + 1,
                        r.saturating_sub(self.round) as i64,
                        r as i64,
                    ],
                )
            })
        } else {
            None
        };
        nodes.push(UiNode::Section {
            title: t(if self.phase == Phase::Printing {
                "survival.hud.inbound"
            } else {
                "survival.hud.forecast"
            }),
            right: next_tier_note,
            tone: UiTone::Neutral,
        });
        let mut items = Vec::new();
        for d in Domain::ALL {
            let counts = &self.incoming[d.index()];
            let count: u32 = counts.iter().map(|n| *n as u32).sum();
            let top_tier = counts.iter().rposition(|&c| c > 0).map_or(1, |i| i + 1) as u8;
            if count > 0 || self.rules.has(d) {
                let (icon, tone) = match d {
                    Domain::Land => (0, UiTone::Land),
                    Domain::Air => (1, UiTone::Air),
                    Domain::Naval => (2, UiTone::Navy),
                };
                items.push(TallyItem {
                    icon,
                    tech: top_tier,
                    count,
                    tone,
                });
            }
        }
        let next_shapers = match self.phase {
            Phase::Grace | Phase::Launched => self.rules.nodes_raised(self.round + 1),
            Phase::Printing => self.rules.nodes_raised(self.round.max(1)),
            Phase::Final | Phase::Won => 0,
        }
        .min(self.rules.node_limit().saturating_sub(self.nodes.len()));
        let forecast_round = match self.phase {
            Phase::Grace | Phase::Launched => self.round + 1,
            _ => self.round.max(1),
        };
        let reclaim_ps = (self.rules.budget(forecast_round) * 80
            / 100
            / (self.rules.interval_secs as i64).max(1))
        .max(1);
        nodes.push(UiNode::Tally {
            items,
            pips: next_shapers.min(6) as u8,
            pip_tone: UiTone::Accent,
            right_top: Some(ints("survival.hud.remaining_units", &[hostile as i64])),
            right_top_tone: if hostile > 0 {
                UiTone::Bad
            } else {
                UiTone::Neutral
            },
            right_bottom: Some(ints("survival.hud.reclaim_rate", &[reclaim_ps])),
            right_bottom_tone: UiTone::Good,
        });
        if !self.incoming_heavy.is_empty() {
            nodes.push(UiNode::Text {
                text: ints("survival.hud.heavy_wave_next", &[tier.max(4) as i64]),
                tone: UiTone::Heavy,
            });
            for (bp, n) in self.incoming_heavy.iter().take(HEAVY_ROWS) {
                nodes.push(UiNode::Unit {
                    bp: host::bp_key(*bp).unwrap_or_default(),
                    count: *n as u32,
                });
            }
        }
    }

    /// The Shapers: how many stand and have fallen, then rich 2-line clickable
    /// objective rows with product icons and rising progress bars.
    fn site_lines(&self, nodes: &mut Vec<UiNode>, now: u32) {
        if self.rules.nodes == 0 || self.layout.sites.is_empty() {
            return;
        }
        nodes.push(UiNode::Section {
            title: t("survival.hud.shapers_header"),
            right: Some(ints(
                "survival.hud.shapers_count",
                &[
                    self.nodes.iter().filter(|n| n.raised).count() as i64,
                    self.nodes_destroyed as i64,
                ],
            )),
            tone: UiTone::Accent,
        });
        let mut rows = Vec::new();
        for n in &self.nodes {
            rows.push(self.node_objective(n, now));
        }
        for (i, site) in self.layout.sites.iter().enumerate() {
            if self.nodes.iter().any(|n| n.site as usize == i) {
                continue;
            }
            let reseeds = self.reseed_from.get(i).copied().unwrap_or(0);
            let title = Text {
                key: "survival.word".into(),
                args: vec![site_word(site)],
            };
            let (subtitle, state) = if reseeds > self.round {
                (
                    ints("survival.hud.obj_empty", &[reseeds as i64]),
                    ObjectiveState::Empty,
                )
            } else if site.kind.is_auxiliary() && site.kind != SiteKind::Auxiliary {
                match self.wake_round(site.kind) {
                    Some((round, _)) if self.round >= round => continue,
                    Some((round, _)) => (
                        Text {
                            key: "survival.hud.obj_dormant".into(),
                            args: vec![
                                TextArg::Key(site.kind.key().into()),
                                TextArg::Int(round as i64),
                            ],
                        },
                        ObjectiveState::Dormant,
                    ),
                    None => (
                        Text {
                            key: "survival.hud.obj_never".into(),
                            args: vec![TextArg::Key(site.kind.key().into())],
                        },
                        ObjectiveState::Dormant,
                    ),
                }
            } else {
                continue;
            };
            rows.push(UiNode::Objective {
                title,
                subtitle,
                tone: site_tone(site.kind, site.domain),
                state,
                icons: Vec::new(),
                click: Some(UiClick::FocusAt { at: site.at }),
            });
        }
        rows.truncate(SITE_ROWS);
        nodes.extend(rows);
    }

    /// One Shaper's 2-line objective row: site name + product icons on top,
    /// rising/evolving/standing status below, and rising progress bar.
    fn node_objective(&self, n: &Node, now: u32) -> UiNode {
        let site = self
            .layout
            .sites
            .get(n.site as usize)
            .map_or(TextArg::Int(n.site as i64 + 1), site_word);
        let title = Text {
            key: "survival.word".into(),
            args: vec![site],
        };
        let icons: Vec<String> = n
            .products
            .iter()
            .take(4)
            .filter_map(|&bp| host::bp_key(bp).ok())
            .collect();
        let tone = site_tone(n.kind, n.domain);
        let (subtitle, state) = if !n.raised {
            let pct = (now.saturating_sub(n.started) * 100 / RAISE_TICKS).min(99) as u8;
            (
                Text {
                    key: "survival.hud.obj_rising".into(),
                    args: vec![TextArg::Value {
                        value: pct as i64,
                        unit: ValueUnit::Percent,
                    }],
                },
                ObjectiveState::Rising(pct),
            )
        } else {
            let catch_up = self.rules.catch_up_level(self.round.max(1));
            if n.level < catch_up {
                (
                    Text {
                        key: "survival.hud.obj_evolving".into(),
                        args: vec![
                            TextArg::Key(n.kind.key().into()),
                            TextArg::Int(n.level as i64),
                            TextArg::Int(catch_up as i64),
                        ],
                    },
                    ObjectiveState::Evolving,
                )
            } else {
                (
                    Text {
                        key: "survival.hud.obj_standing".into(),
                        args: vec![
                            TextArg::Key(n.kind.key().into()),
                            TextArg::Int(n.level as i64),
                            TextArg::Int(n.printed as i64),
                        ],
                    },
                    ObjectiveState::Active,
                )
            }
        };
        UiNode::Objective {
            title,
            subtitle,
            tone,
            state,
            icons,
            click: Some(UiClick::FocusUnit { unit: n.unit }),
        }
    }
}

fn site_tone(kind: SiteKind, domain: Domain) -> UiTone {
    if kind.is_auxiliary() {
        UiTone::Accent
    } else {
        match domain {
            Domain::Land => UiTone::Land,
            Domain::Air => UiTone::Air,
            Domain::Naval => UiTone::Navy,
        }
    }
}
