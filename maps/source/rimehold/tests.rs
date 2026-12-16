//! Rimehold laid out (not baked): the rooms stand level and the ways climb
//! gently, as the plan promises. (The baked map is held to its sidecar by
//! `tests/rimehold.rs`.)

use super::*;
use crate::bake::sites::{site_problems, site_relief};
use crate::bake::test_maps::RIMEHOLD;

#[test]
fn rooms_are_level_and_ways_gentle() {
    let t = &*RIMEHOLD;
    // (Over a bridge a way runs on the deck, not the ground.)
    let problems = site_problems(t, SITES, &t.rh.plan.ways, |p| {
        !BRIDGES.iter().any(|b| b.under(p, 40.0))
    });
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Prints the sidecar's survival block: `cargo test --profile gate -p mc-map --lib rimehold_block -- --nocapture`.
#[test]
fn rimehold_block() {
    println!("{}", RIMEHOLD.rimehold_block());
}

/// `RIMEHOLD_RELIEF=x0,y0,span,px,out.ppm cargo test --profile gate -p mc-map --lib rimehold_relief -- --ignored`:
/// a hillshade (sun from the north-west), the bridges' decks bright blue, sea ice and
/// bergs pale blue, water blue,
/// ground a unit cannot climb grey, the starts red, the sites' rooms yellow
/// (auxiliary ones orange), to judge the land without the game.
#[test]
#[ignore]
fn rimehold_relief() {
    let t = &*RIMEHOLD;
    // By height: pale tundra low, grey-brown up the plateau, grey rock, white heights.
    let stops = [
        (0.0, (150.0, 160.0, 150.0)),
        (60.0, (175.0, 175.0, 165.0)),
        (200.0, (160.0, 150.0, 140.0)),
        (500.0, (140.0, 140.0, 145.0)),
        (1_000.0, (240.0, 240.0, 245.0)),
    ];
    site_relief(
        "RIMEHOLD_RELIEF",
        "0,0,20480,1024,relief.ppm",
        t,
        SITES,
        |p, _| {
            if BRIDGES.iter().any(|b| b.under((p.x, p.y), 0.0)) {
                Some((120.0, 190.0, 255.0))
            } else {
                (t.rh_ice((p.x, p.y), p.h) > 0.5).then_some((200.0, 225.0, 240.0))
            }
        },
        &stops,
    );
}
