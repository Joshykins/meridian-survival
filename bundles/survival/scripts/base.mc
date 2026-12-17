// A Shaper's base: the progenitor structures it raises round itself as it
// grows. Print platforms stand in an arc in front of it (slips in the water at
// a naval site), more of them and great ones as it levels so bigger units fit;
// pylons stand at its sides and behind it and feed its shield. Each piece is
// printed up by the Shaper's beam, one at a time; one destroyed is raised
// again after a while; all of them unravel when their Shaper dies.
//
// How many of each a level raises and what a pylon feeds are `rules`; where
// they stand is here (`slot_at`), inside the site's `room`.

import root::layout::SiteKind;
import root::marks::param;
import root::rules::{
    pylon_feed, shaper_foot, shaper_height, shaper_platforms, shaper_pylons, shaper_silos,
    PIECE_GAP_TICKS, PIECE_LOST_TICKS, PIECE_RAISE_TICKS,
};
import root::world::{self, PieceKind};
import root::{Node, Piece, Survival, HZ};
import math::{Angle, Fx, FxVec2};
import api::{host, HostResult};

// Most slots of one kind round a Shaper: past this the arc has no room. A bound on
// the geometry, not on growth: the site's `room` runs out first.
const MOST_SLOTS: u8 = 12;
// Metres between neighbouring pieces in an arc.
const GAP: i32 = 24;
// Angle units per radian (65536 / 2 pi).
const PER_RADIAN: i64 = 10_430;

// Where slot `k` of a piece `side` metres across stands round a Shaper at `at`
// facing `heading` whose foot reaches `foot` (`rules::shaper_foot` at its level's
// height), inside `room`: platforms on arcs in front (great ones on the outer arc),
// pylons on a ring at the sides and behind, silos further out behind. The middle
// slot first, then out to either side. None past the arc's ends, or when the room
// has no ring clear of the foot left for it.
fn slot_at(
    kind: PieceKind,
    k: u8,
    at: FxVec2,
    heading: Angle,
    (foot, room): (Fx, Fx),
    side: i32,
) -> Option<FxVec2> {
    let half = side / 2;
    let (foot, room) = (foot.round_int(), room.round_int());
    // Each ring a way out past the foot, further as the room allows; never past the
    // room's edge, and never on the foot. The rooms (450 m, 350 m) hold every ring
    // round the widest feet (200 m, 180 m) but the great platforms', which the room
    // pulls in at the highest levels.
    let ring = |near: i32, far: i32| (room - half).min(far).max(near).min(room - half);
    let (ring, centre, spread) = match kind {
        PieceKind::Platform => (ring(foot + 50 + half / 2, foot + 90), 0u16, 0x3555u16),
        PieceKind::GreatPlatform => (ring(foot + 160, foot + 240), 0, 0x3555),
        PieceKind::Pylon => (ring(foot + 30 + half / 2, foot + 50), 0x8000, 0x4800),
        PieceKind::Silo => (ring(foot + 40 + half / 2, foot + 80), 0x8000, 0x3000),
    };
    if ring - half <= foot {
        return None;
    }
    let step = ((side + GAP) as i64 * PER_RADIAN / ring.max(1) as i64).min(0x4000) as i32;
    let out = (k as i32 + 1) / 2 * if k % 2 == 1 { 1 } else { -1 };
    let off = out * step;
    if off.unsigned_abs() > spread as u32 {
        return None;
    }
    let angle = Angle(heading.0.wrapping_add(centre).wrapping_add(off as u16));
    Some(at + FxVec2::from_angle(angle) * Fx::from_int(ring))
}

extend Survival {
    // Every Shaper's base a tick: pieces lost are noted, those being printed
    // build up, the next is started when one is due, and pylons feed the dome.
    update base(now: u32) -> HostResult<()> {
        for i in 0..self.nodes.len() {
            if !self.nodes[i].raised || !world::alive(self.nodes[i].unit)? {
                continue;
            }
            self.pieces_lost(i, now)?;
            self.pieces_rise(i, now)?;
            self.next_piece(i, now)?;
            self.pylons_feed(i)?;
        }
        Ok(())
    }

    update pieces_lost(i: usize, now: u32) -> HostResult<()> {
        var standing = List::with_capacity(self.nodes[i].pieces.len());
        for p in @self.nodes[i].pieces {
            if world::alive(p.unit)? {
                standing.push(*p);
            }
        }
        let n = ~self.nodes[i];
        if standing.len() < n.pieces.len() {
            n.next_piece_at = n.next_piece_at.max(now + PIECE_LOST_TICKS);
        }
        n.pieces = standing;
        Ok(())
    }

    // Pieces being printed build up under the Shaper's beam.
    update pieces_rise(i: usize, now: u32) -> HostResult<()> {
        let level = self.nodes[i].level;
        for k in 0..self.nodes[i].pieces.len() {
            let p = self.nodes[i].pieces[k];
            if p.raised {
                continue;
            }
            let t = Fx::ratio((now - p.started) as i64, PIECE_RAISE_TICKS as i64).min(Fx::ONE);
            if !world::build_up(p.unit, t)? || t < Fx::ONE {
                continue;
            }
            if !world::complete(p.unit)? {
                continue;
            }
            self.nodes[i].pieces[k].raised = true;
            // A silo grows with its Unmaker (its blueprint's `growth`).
            self.set_level(p.unit, level)?;
        }
        Ok(())
    }

    // When one is due and none is being printed, the Shaper starts the next
    // piece its level asks for: platforms first, then great ones, then pylons.
    update next_piece(i: usize, now: u32) -> HostResult<()> {
        let n = @self.nodes[i];
        if now < n.next_piece_at || n.pieces.iter().any(|p| !p.raised) {
            return Ok(());
        }
        let Some(site) = self.layout.sites.get(n.site as usize) else {
            return Ok(());
        };
        // A printer raises platforms; an auxiliary Shaper prints nothing on the ground,
        // and an Unmaker raises its silos instead.
        let (small, great) = match n.kind {
            SiteKind::Printer => shaper_platforms(n.level),
            _ => (0, 0),
        };
        let silos = match n.kind {
            SiteKind::Nuke => shaper_silos(n.level),
            _ => 0,
        };
        let want = [
            (PieceKind::Platform, small),
            (PieceKind::GreatPlatform, great),
            (PieceKind::Silo, silos),
            (PieceKind::Pylon, shaper_pylons(n.level)),
        ];
        let count = |kind| n.pieces.iter().filter(|p| p.kind == kind).count();
        let Some(kind) = want.iter().find(|(k, w)| count(*k) < *w).map(|(k, _)| *k) else {
            return Ok(());
        };
        let taken: List<u8> = n
            .pieces
            .iter()
            .filter(|p| p.kind == kind)
            .map(|p| p.slot)
            .collect();
        let Some(shaper) = world::unit(n.unit)? else {
            return Ok(());
        };
        let heading = Angle(shaper.facing as u16);
        // Clear of the foot the Shaper's level will spread it to.
        let foot = shaper_foot(n.kind, shaper_height(n.level));
        let bp = self.kit.piece(kind, site.domain);
        let across = world::blueprint(bp)?.map_or(0, |b| (Fx(b.hull_radius) * 2).round_int());
        let (at, room) = (n.pos, site.room);
        // The first free slot it fits in; a slot the ground or something standing
        // there refuses is passed over.
        var started = None;
        for k in (0..MOST_SLOTS).filter(|k| !taken.contains(k)) {
            let Some(place) = slot_at(kind, k, at, heading, (foot, room), across) else {
                continue;
            };
            if let Some(unit) = world::spawn_site(bp, self.seats.engine, place, heading, false)? {
                started = Some((k, unit));
                break;
            }
        }
        let n = ~self.nodes[i];
        n.next_piece_at = now + PIECE_GAP_TICKS;
        if let Some((slot, unit)) = started {
            n.pieces.push(Piece {
                unit,
                kind,
                slot,
                started: now,
                raised: false,
            });
        }
        Ok(())
    }

    // Standing pylons feed their Shaper's dome while it is up: each a quarter of
    // what the dome refills by itself at the Shaper's level (`rules::pylon_feed`).
    // The renderer is told how many stand.
    update pylons_feed(i: usize) -> HostResult<()> {
        let n = @self.nodes[i];
        let pylons = self.pylons(n);
        host::view_unit_param(n.unit, param::PYLONS, pylons as i64)?;
        if pylons == 0 {
            return Ok(());
        }
        let grown = host::unit_grown(n.unit)?;
        // A dome that is down (or a Shaper with none) is not fed.
        if grown.shield_hp <= 0 || grown.shield_max <= 0 {
            return Ok(());
        }
        let feed = pylon_feed(Fx(grown.shield_regen), pylons) / HZ as i32;
        world::ordered(host::unit_shield_feed(n.unit, feed))
    }

    // The pylons of `node` standing.
    query pylons(node: @Node) -> usize {
        node.pieces
            .iter()
            .filter(|p| p.kind == PieceKind::Pylon && p.raised)
            .count()
    }

    // A Shaper that died: its base unravels with it, leaving nothing.
    update unravel(node: @Node) -> HostResult<()> {
        for p in @node.pieces {
            world::unravel(p.unit)?;
        }
        Ok(())
    }

    // The raised platforms of Shaper `node`: (platform unit, the biggest unit it
    // takes: what fits on it with a margin round it).
    query shaper_pads(node: @Node) -> HostResult<List<(u32, Fx)>> {
        var out = List::new();
        for p in node
            .pieces
            .iter()
            .filter(|p| p.raised && p.kind.is_platform())
        {
            let Some(rec) = world::unit(p.unit)? else {
                continue;
            };
            let Some(bp) = world::blueprint(rec.bp)? else {
                continue;
            };
            let room = (Fx(bp.hull_radius) - Fx::from_int(8)).max(Fx::from_int(8));
            out.push((p.unit, room));
        }
        Ok(out)
    }

    // Sets the growth stage of a unit whose blueprint grows, no higher than its
    // blueprint goes; a unit that does not grow is left alone.
    query set_level(unit: u32, level: u16) -> HostResult<()> {
        let Some(rec) = world::unit(unit)? else {
            return Ok(());
        };
        let levels = world::blueprint(rec.bp)?.map_or(0, |b| b.levels);
        if levels == 0 {
            return Ok(());
        }
        world::ordered(host::unit_set_level(unit, (level as u32).min(levels)))
    }
}
