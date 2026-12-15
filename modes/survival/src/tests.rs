//! The schedule and the plan, tested without a host: the curves of `rules`, what
//! `plan::plan_round` makes of a roster, and the block a formation stands in.

use crate::layout::Domain;
use crate::plan::{heavy_squads, newest_new, plan_round, tally, Fighter, Lanes, Roster, NO_FRONT};
use crate::print::{block, centre};
use crate::rules::{shaper_height, shaper_platforms, shaper_tier, SurvivalRules};
use mc_core::{Angle, Fx, FxVec2, Rng};
use mc_mode_sdk::mc_mode::OptionValues;

fn fighter(id: u32, faction: u32, tech: u8, cost: i64, domain: Domain) -> Fighter {
    Fighter {
        id,
        faction,
        tech,
        cost,
        domain,
        radius: Fx::from_int(4 + tech as i32 * 3),
        heavy: tech >= 4,
    }
}

/// Two factions' land armies T1 to T5, some aircraft and a ship.
fn roster() -> Roster {
    let mut fighters = Vec::new();
    let mut id = 1;
    for faction in 0..2 {
        for tech in 1..=5u8 {
            let cost = 60 * 4i64.pow(tech as u32 - 1);
            fighters.push(fighter(id, faction, tech, cost, Domain::Land));
            fighters.push(fighter(id + 1, faction, tech, cost * 2, Domain::Land));
            id += 2;
        }
        fighters.push(fighter(id, faction, 1, 90, Domain::Air));
        fighters.push(fighter(id + 1, faction, 2, 300, Domain::Naval));
        id += 2;
    }
    Roster::of(fighters, Vec::new())
}

fn lanes() -> Lanes {
    Lanes {
        fronts: [vec![0, 1], vec![2], Vec::new()],
        naval_bays: false,
        naval_pads: false,
    }
}

#[test]
fn the_tiers_climb_with_the_rounds() {
    let r = SurvivalRules::default();
    assert_eq!(r.tier_at(1), 1);
    assert_eq!(r.tier_at(6), 2);
    assert_eq!(r.tier_at(11), 3);
    assert_eq!(r.tier_at(15), 3);
    assert!(r.budget(10) > 5 * r.budget(1));
    let endless = SurvivalRules {
        rounds: 0,
        tier_cap: 5,
        ..r
    };
    assert_eq!(endless.tier_at(6), 1);
    assert_eq!(endless.tier_at(7), 2);
    assert_eq!(endless.tier_at(200), 5);
    assert_eq!(endless.first_round_of(4), Some(19));
    assert_eq!(r.first_round_of(4), None);
}

#[test]
fn heavy_waves_start_with_t4_and_quicken() {
    let r = SurvivalRules {
        rounds: 50,
        tier_cap: 5,
        ..SurvivalRules::default()
    };
    let first = r.first_round_of(4).unwrap();
    assert!((1..first).all(|k| r.heavy_wave(k).is_none()));
    let waves: Vec<u16> = (first..=50)
        .filter(|k| r.heavy_wave(*k).is_some())
        .collect();
    assert_eq!(waves.first(), Some(&first));
    // Every third round at first, every round from twelve rounds on.
    assert_eq!(waves[1], first + 3);
    assert!((first + 12..=50).all(|k| r.heavy_wave(k).is_some()));
    for k in &waves {
        let w = r.heavy_wave(*k).unwrap();
        assert_eq!(w.top, r.tier_at(*k));
        assert_eq!(w.t5_share > 0, r.tier_at(*k) >= 5);
        assert!(w.value * 2 <= r.budget(*k));
        assert_eq!(r.formation_budget(*k), r.budget(*k) - w.value);
    }
}

#[test]
fn shapers_wake_as_the_rounds_climb() {
    let at = |nodes: u8, round: u16| {
        SurvivalRules {
            nodes,
            ..SurvivalRules::default()
        }
        .nodes_raised(round)
    };
    assert!((1..=30).all(|k| at(0, k) == 0));
    assert_eq!((1..=9).map(|k| at(1, k)).sum::<usize>(), 3);
    assert_eq!([at(2, 1), at(2, 2), at(2, 7), at(2, 12)], [0, 1, 2, 3]);
    assert_eq!([at(3, 1), at(3, 4), at(3, 8), at(3, 12)], [1, 2, 3, 4]);
    let r = SurvivalRules::default();
    let levels: Vec<u16> = [10, 20, 40, 80, 160].map(|k| r.round_level(k)).to_vec();
    assert!(levels.windows(2).all(|w| w[0] < w[1]), "{levels:?}");
    assert!(r.round_level(300) > 250);
    assert!(r.catch_up_level(30) < r.round_level(30));
    assert!(r.catch_up_level(30) * 4 >= r.round_level(30) * 3 - 3);
}

#[test]
fn a_shaper_grows_with_its_level() {
    assert!(shaper_height(1) < shaper_height(10));
    assert!(shaper_height(10) < shaper_height(20));
    assert_eq!([shaper_tier(1), shaper_tier(4), shaper_tier(5)], [1, 1, 2]);
    assert!((2..=40).all(|l| shaper_tier(l) >= shaper_tier(l - 1)));
    let (small, great) = shaper_platforms(1);
    assert!(small >= 1 && great == 0);
    let (small20, great20) = shaper_platforms(20);
    assert!(small20 >= small && great20 >= 1);
}

#[test]
fn the_lobby_values_set_the_rules() {
    let mut v = OptionValues::default();
    assert_eq!(SurvivalRules::from_values(&v), SurvivalRules::default());
    for (k, n) in [
        ("rounds", 0),
        ("grace", 480),
        ("interval", 90),
        ("intensity", 2200),
        ("fronts", 5),
        ("tier_cap", 5),
        ("shapers", 3),
    ] {
        v.0.insert(k.into(), n);
    }
    assert_eq!(
        SurvivalRules::from_values(&v),
        SurvivalRules {
            rounds: 0,
            grace_secs: 480,
            interval_secs: 90,
            intensity: 2200,
            fronts: 5,
            tier_cap: 5,
            nodes: 3,
            play_on: false,
        }
    );
    // A value no field holds reads as the default; one past a range is clamped.
    v.0.insert("rounds".into(), -4);
    v.0.insert("tier_cap".into(), 9);
    v.0.insert("fronts".into(), 255);
    let r = SurvivalRules::from_values(&v);
    assert_eq!((r.rounds, r.tier_cap, r.fronts), (15, 5, 7));
}

#[test]
fn a_round_spends_its_budget_on_the_open_fronts() {
    let rules = SurvivalRules::default();
    let roster = roster();
    let lanes = lanes();
    for round in [1u16, 4, 8, 15] {
        let plan = plan_round(&rules, &roster, &lanes, round, &mut Rng::new(round as u64));
        assert!(!plan.is_empty());
        let tier = rules.tier_at(round);
        let mut spent = 0;
        for f in &plan {
            assert!(!f.heavy);
            assert!(f.units.len() <= rules.formation_size(round));
            let d = roster.domain(f.units[0]);
            // No sea front and no slips: nothing naval, and every unit goes down a
            // front of its own domain.
            assert_ne!(d, Domain::Naval);
            assert!(lanes.fronts[d.index()].contains(&f.front));
            for u in &f.units {
                assert!(roster.tech(*u) <= tier);
                assert_eq!(roster.domain(*u), d);
                spent += roster.get(*u).unwrap().cost;
            }
        }
        // Each domain may send one unit past a lean share, never more.
        assert!(spent <= rules.budget(round) + 2 * 60 * 4i64.pow(tier as u32));
        let counted: u16 = tally(&roster, &plan).iter().flatten().sum();
        assert_eq!(
            counted as usize,
            plan.iter().map(|f| f.units.len()).sum::<usize>()
        );
    }
}

#[test]
fn the_same_dice_plan_the_same_round() {
    let rules = SurvivalRules {
        rounds: 20,
        tier_cap: 5,
        ..SurvivalRules::default()
    };
    let roster = roster();
    let plan = |seed| plan_round(&rules, &roster, &lanes(), 19, &mut Rng::new(seed));
    let (a, b) = (plan(7), plan(7));
    assert_eq!(a.len(), b.len());
    assert!(a
        .iter()
        .zip(&b)
        .all(|(x, y)| x.units == y.units && x.front == y.front && x.heavy == y.heavy));
    // Round 19 of 20 at a cap of five prints T5 and brings a heavy wave.
    let heavy = heavy_squads(&a);
    assert!(!heavy.is_empty());
    assert!(heavy.iter().all(|(u, n)| roster.tech(*u) >= 4 && *n >= 1));
}

#[test]
fn ships_wait_for_a_slip() {
    let rules = SurvivalRules::default();
    let roster = roster();
    let naval = |plan: &[crate::plan::Formation]| {
        plan.iter()
            .filter(|f| roster.domain(f.units[0]) == Domain::Naval)
            .map(|f| f.front)
            .collect::<Vec<u8>>()
    };
    let mut l = lanes();
    let dry = plan_round(&rules, &roster, &l, 8, &mut Rng::new(3));
    assert!(naval(&dry).is_empty());
    // A naval Shaper's slips print ships with no sea front to send them down.
    l.naval_pads = true;
    let wet = plan_round(&rules, &roster, &l, 8, &mut Rng::new(3));
    let fronts = naval(&wet);
    assert!(!fronts.is_empty() && fronts.iter().all(|f| *f == NO_FRONT));
}

#[test]
fn a_shaper_takes_the_newest_kind_it_lacks() {
    let roster = roster();
    let pool = roster.light(Domain::Land, 3);
    let mut have = Vec::new();
    let mut rng = Rng::new(11);
    let first = newest_new(&pool, &have, &mut rng).unwrap();
    assert_eq!(roster.tech(first), 3);
    while let Some(u) = newest_new(&pool, &have, &mut rng) {
        assert!(!have.contains(&u));
        have.push(u);
    }
    assert_eq!(have.len(), pool.len());
}

#[test]
fn a_block_is_wider_than_deep_and_centred() {
    let at = FxVec2::from_ints(1000, 1000);
    let radius = Fx::from_int(6);
    let spots = block(12, radius, at, Angle::ZERO);
    assert_eq!(spots.len(), 12);
    let gap = radius * 2 + Fx::from_int(8);
    for (i, a) in spots.iter().enumerate() {
        for b in &spots[i + 1..] {
            assert!(a.distance(*b) >= gap - Fx::ratio(1, 100));
        }
    }
    let (min_x, max_x) = spots
        .iter()
        .fold((Fx::MAX, Fx::MIN), |(lo, hi), p| (lo.min(p.x), hi.max(p.x)));
    let (min_y, max_y) = spots
        .iter()
        .fold((Fx::MAX, Fx::MIN), |(lo, hi), p| (lo.min(p.y), hi.max(p.y)));
    let (across, deep) = if max_x - min_x > max_y - min_y {
        (max_y - min_y, max_x - min_x)
    } else {
        (max_x - min_x, max_y - min_y)
    };
    assert!(deep >= across);
    assert!(centre(&spots).distance(at) < gap * 2);
    assert!(block(0, radius, at, Angle::ZERO).is_empty());
}
