//! The Shapers: the facility's ray raises one on each of the map's Shaper
//! sites, each of one domain (land, air or naval). Online, a Shaper prints
//! formations of its products and sends each down its site's path at the
//! defenders. It grows the longer it stands, with no ceiling: every level its
//! formations are bigger, every other level it takes on another kind of unit
//! (of the tier the engine prints at by then), from level 8 heavies join its
//! formations, and it builds up taller. Killing one early is the answer: its
//! site stands empty until the ray reseeds it, though a reseeded Shaper quickly
//! evolves to a level that fits the round.

use crate::layout::{Domain, Site, SiteKind};
use crate::marks::param;
use crate::plan::{newest_new, Fighter};
use crate::print::Route;
use crate::rules::{
    aux_first_round, fleet_gap_ticks, launch_gap_ticks, reseed_round, shaper_batch,
    shaper_gains_heavy, shaper_gains_product, shaper_height, shaper_tier, volley_ticks,
    CATCH_UP_TICKS, CLIMB_PER_TICK,
};
use crate::world::{self, NO_UNIT};
use crate::{hud, Hold, Node, Spot, Survival, HZ, RAISE_TICKS};
use mc_core::{Angle, Fx};
use mc_mode_sdk::{host, HostResult};

impl Survival {
    /// Picks a free site and starts the ray on it: one Shaper to a site, and a
    /// site whose Shaper was destroyed stands empty until `reseed_from`.
    pub(crate) fn start_node(&mut self, now: u32) -> HostResult<()> {
        if self.nodes.len() >= self.rules.node_limit() {
            return Ok(());
        }
        let tier = self.rules.tier_at(self.round);
        let free: Vec<(usize, SiteKind)> = self
            .layout
            .sites
            .iter()
            .enumerate()
            .take(u8::MAX as usize)
            .filter(|(i, _)| {
                !self.nodes.iter().any(|n| n.site as usize == *i)
                    && self.reseed_from.get(*i).is_none_or(|r| *r <= self.round)
            })
            .filter_map(|(i, site)| Some((i, self.raise_kind(site, tier)?)))
            .collect();
        if free.is_empty() {
            return Ok(());
        }
        let mut rng = self.rng;
        let (site_i, kind) = free[rng.below(free.len() as u32) as usize];
        let site = self.layout.sites[site_i].clone();
        // A land site raises land Shapers, a sea site naval ones; either may raise air.
        // A Seedcaster's squads are land units; an Unmaker prints nothing, and a
        // Gatewright's fleets are its own.
        let mut kinds = Vec::new();
        match kind {
            SiteKind::Printer => {
                if self.rules.has(site.domain) && site.domain != Domain::Air {
                    kinds.push(site.domain);
                }
                if self.rules.has(Domain::Air) {
                    kinds.push(Domain::Air);
                }
            }
            SiteKind::Fleet => kinds.push(Domain::Air),
            SiteKind::Artillery | SiteKind::Nuke | SiteKind::Auxiliary => kinds.push(Domain::Land),
        }
        if kinds.is_empty() {
            return Ok(());
        }
        let domain = kinds[rng.below(kinds.len() as u32) as usize];
        let products = match kind {
            SiteKind::Nuke | SiteKind::Auxiliary => Vec::new(),
            SiteKind::Fleet => self.fleet_classes_of(1, tier),
            SiteKind::Printer | SiteKind::Artillery => {
                let Some(p) = newest_new(&self.roster.light(domain, tier), &[], &mut rng) else {
                    return Ok(());
                };
                vec![p]
            }
        };
        let bp = self.kit.shaper(kind);
        self.rng = rng;
        let heading = self.site_heading(&site)?;
        // Something of the defenders' stands on the site: the ray waits for it to clear.
        let Some(unit) = world::spawn_site(bp, self.seats.engine, site.at, heading, false)? else {
            return Ok(());
        };
        let pos = world::unit(unit)?.map_or(site.at, |u| world::pos(&u));
        let start_h = shaper_height(1);
        host::view_unit_param(unit, param::KIND, kind as i64)?;
        host::view_unit_param(unit, param::LEVEL, 1)?;
        host::view_unit_param(unit, param::TIER, shaper_tier(1) as i64)?;
        host::view_unit_param(unit, param::HEIGHT, start_h.raw())?;
        self.nodes.push(Node {
            unit,
            site: site_i as u8,
            kind,
            pos,
            domain,
            products: products.clone(),
            level: 1,
            born: self.round,
            started: now,
            raised: false,
            next_print: 0,
            printed: 0,
            height: shaper_height(1),
            next_level_at: 0,
            pieces: Vec::new(),
            next_piece_at: 0,
            next_fire: 0,
            hold: Hold::None,
            foot: Fx::ZERO,
        });
        hud::node_raising(&site, kind, products.first().copied())
    }

    /// The first round a Shaper of auxiliary `kind` may rise in this match, and the
    /// tech it waits for (a Gatewright's cheapest warship's, else 0); None when the
    /// match never reaches it (no warship at its tier cap).
    pub(crate) fn wake_round(&self, kind: SiteKind) -> Option<(u16, u8)> {
        let first = aux_first_round(kind);
        if kind != SiteKind::Fleet {
            return Some((first, 0));
        }
        let tech = self.roster.fleet(u8::MAX).iter().map(|b| b.tech).min()?;
        let round = self.rules.first_round_of(tech)?;
        Some((round.max(first), tech))
    }

    /// The kind of Shaper the ray would raise on `site` now (the round's tier `tier`),
    /// if any. A printing site raises a printer while it has a front to print for; a
    /// site naming an auxiliary kind raises that once its first round has come; an
    /// `Auxiliary` site raises the auxiliary kind fewest of the Shapers standing (or
    /// rising) are, of those whose first round has come and that have something to
    /// do: a tie goes to the first in `SiteKind::AUXILIARY`.
    fn raise_kind(&self, site: &Site, tier: u8) -> Option<SiteKind> {
        let rules = &self.rules;
        let can = |kind: SiteKind| {
            self.round >= aux_first_round(kind)
                && match kind {
                    SiteKind::Printer if site.domain == Domain::Naval => {
                        rules.has(Domain::Naval) || rules.has(Domain::Air)
                    }
                    SiteKind::Printer => rules.has(Domain::Land) || rules.has(Domain::Air),
                    // A Seedcaster's squads are land units; an Unmaker needs no front.
                    SiteKind::Artillery => rules.has(Domain::Land),
                    SiteKind::Nuke => true,
                    // A Gatewright needs warships at the round's tier.
                    SiteKind::Fleet => !self.roster.fleet(tier).is_empty(),
                    SiteKind::Auxiliary => false,
                }
        };
        if site.kind != SiteKind::Auxiliary {
            return can(site.kind).then_some(site.kind);
        }
        SiteKind::AUXILIARY
            .iter()
            .enumerate()
            .filter(|(_, k)| can(**k))
            .min_by_key(|(order, k)| (self.nodes.iter().filter(|n| n.kind == **k).count(), *order))
            .map(|(_, k)| *k)
    }

    /// The way site `site`'s base faces: its own facing, else toward the first
    /// point of its path, else toward the defenders.
    pub(crate) fn site_heading(&self, site: &Site) -> HostResult<Angle> {
        if let Some(facing) = site.facing {
            return Ok(facing);
        }
        let toward = match site.path.first() {
            Some(p) => *p,
            None => self.target()?,
        };
        Ok((toward - site.at).angle())
    }

    /// The rays build up the Shapers they are on.
    pub(crate) fn raise(&mut self, now: u32) -> HostResult<()> {
        for i in 0..self.nodes.len() {
            let n = &self.nodes[i];
            if n.raised {
                continue;
            }
            let (kind, site) = (n.kind, n.site);
            let t = Fx::ratio((now - n.started) as i64, RAISE_TICKS as i64).min(Fx::ONE);
            // Gone: `nodes_lost` strikes it off next tick.
            if !world::build_up(n.unit, t)? || t < Fx::ONE {
                continue;
            }
            if !world::complete(n.unit)? {
                continue;
            }
            let round = self.round;
            let n = &mut self.nodes[i];
            let unit = n.unit;
            n.raised = true;
            n.born = round;
            n.next_print = now + 3 * HZ;
            n.next_level_at = now + CATCH_UP_TICKS;
            // An auxiliary Shaper's first volley, launch or fleet comes after half a beat.
            n.next_fire = now
                + match kind {
                    SiteKind::Artillery => volley_ticks(1) / 2,
                    SiteKind::Nuke => launch_gap_ticks(1),
                    SiteKind::Fleet => fleet_gap_ticks(1) / 2,
                    SiteKind::Printer | SiteKind::Auxiliary => 0,
                };
            let product = n.products.first().copied();
            host::view_unit_param(unit, param::KIND, kind as i64)?;
            if let Some(site) = self.layout.sites.get(site as usize) {
                hud::node_online(site, kind, product)?;
            }
        }
        Ok(())
    }

    /// As a round begins, the Shapers that have stood long enough gain a level,
    /// and with some levels another kind of unit.
    pub(crate) fn level_shapers(&mut self, round: u16) -> HostResult<()> {
        let due: Vec<usize> = (0..self.nodes.len())
            .filter(|i| {
                self.nodes[*i].raised && self.rules.shaper_levels_up(round, self.nodes[*i].born)
            })
            .collect();
        for i in due {
            self.gain_level(i, self.rules.tier_at(round))?;
        }
        Ok(())
    }

    /// Shapers grow: each climbs toward its level's height, and one raised
    /// late evolves a level every `CATCH_UP_TICKS` until it has caught up.
    pub(crate) fn grow(&mut self, now: u32) -> HostResult<()> {
        for n in self.nodes.iter_mut().filter(|n| n.raised) {
            let top = shaper_height(n.level);
            let height = (n.height + CLIMB_PER_TICK).min(top.max(n.height));
            if height != n.height {
                n.height = height;
                host::view_unit_param(n.unit, param::HEIGHT, height.raw())?;
            }
        }
        let tier = self.rules.tier_at(self.round.max(1));
        let catch_up = self.rules.catch_up_level(self.round.max(1));
        let due: Vec<usize> = (0..self.nodes.len())
            .filter(|i| {
                let n = &self.nodes[*i];
                n.raised && n.level < catch_up && now >= n.next_level_at
            })
            .collect();
        for i in due {
            self.nodes[i].next_level_at = now + CATCH_UP_TICKS;
            self.gain_level(i, tier)?;
        }
        Ok(())
    }

    /// Shaper `i` gains a level: every other level from 3 another kind of its
    /// domain (or its oldest kind gives way to a newer), from 8 heavies.
    fn gain_level(&mut self, i: usize, tier: u8) -> HostResult<()> {
        let mut rng = self.rng;
        let mut n = self.nodes[i].clone();
        // An Unmaker prints nothing: its levels grow its defences and its silos. A
        // Gatewright's levels open bigger classes of warship to its fleets.
        let prints = matches!(n.kind, SiteKind::Printer | SiteKind::Artillery);
        n.level = n.level.saturating_add(1);
        let mut added = None;
        if n.kind == SiteKind::Fleet {
            let classes = self.fleet_classes_of(n.level, tier);
            added = classes.iter().copied().find(|c| !n.products.contains(c));
            n.products = classes;
        }
        if prints && shaper_gains_product(n.level) {
            let light: Vec<Fighter> = self.roster.light(n.domain, tier);
            added = newest_new(&light, &n.products, &mut rng);
            // Nothing new of its domain left: its oldest kind gives way to one of the
            // newest tier.
            if added.is_none() {
                let top = light.iter().map(|u| u.tech).max().unwrap_or(1);
                let oldest = n
                    .products
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| {
                        let t = self.roster.tech(**p);
                        t < top && t < 4
                    })
                    .min_by_key(|(i, p)| (self.roster.tech(**p), *i))
                    .map(|(i, _)| i);
                let newest: Vec<u32> = light
                    .iter()
                    .filter(|u| u.tech == top)
                    .map(|u| u.id)
                    .collect();
                if let (Some(i), false) = (oldest, newest.is_empty()) {
                    let p = newest[rng.below(newest.len() as u32) as usize];
                    n.products[i] = p;
                    added = Some(p);
                }
            }
            if let Some(p) = added.filter(|p| !n.products.contains(p)) {
                n.products.push(p);
            }
        }
        if prints && shaper_gains_heavy(n.level) {
            let fresh: Vec<u32> = self
                .roster
                .heavies(n.domain)
                .iter()
                .filter(|h| h.tech <= tier && !n.products.contains(&h.id))
                .map(|h| h.id)
                .collect();
            if !fresh.is_empty() {
                let p = fresh[rng.below(fresh.len() as u32) as usize];
                n.products.push(p);
                added = Some(p);
            }
        }
        if let Some(site) = self.layout.sites.get(n.site as usize) {
            hud::shaper_levelled(site, n.level, added)?;
        }
        // What a level is worth in hit points, shield, Lance and interceptors is its
        // blueprint's growth block.
        self.set_level(n.unit, n.level)?;
        host::view_unit_param(n.unit, param::LEVEL, n.level as i64)?;
        host::view_unit_param(n.unit, param::TIER, shaper_tier(n.level) as i64)?;
        // Its silos grow with it (pieces without a `growth` block are left alone).
        for p in n.pieces.iter().filter(|p| p.raised) {
            self.set_level(p.unit, n.level)?;
        }
        self.nodes[i] = n;
        self.rng = rng;
        Ok(())
    }

    /// A Shaper's products: its light kinds (T1 to T3), and its heavies.
    fn products_split(&self, n: &Node) -> (Vec<u32>, Vec<u32>) {
        n.products.iter().partition(|p| self.roster.tech(**p) < 4)
    }

    /// How many units a Shaper prints or warps in at once by `size`: (light, heavy).
    pub(crate) fn batch_split(
        &self,
        n: &Node,
        size: fn(u16, u8, bool) -> (usize, usize),
    ) -> (usize, usize) {
        let (light, heavy) = self.products_split(n);
        let light_tech = light
            .iter()
            .map(|p| self.roster.tech(*p))
            .max()
            .unwrap_or(1);
        let (nl, nh) = size(n.level, light_tech, !heavy.is_empty());
        (if light.is_empty() { 0 } else { nl }, nh)
    }

    /// What a Shaper prints or warps in at once, by `size`: its heavies first, then
    /// its light units, each kind in turn.
    pub(crate) fn batch_of(&self, n: &Node, size: fn(u16, u8, bool) -> (usize, usize)) -> Vec<u32> {
        let (light, heavy) = self.products_split(n);
        let (nl, nh) = self.batch_split(n, size);
        let mut batch: Vec<u32> = (0..nh).map(|k| heavy[k % heavy.len()]).collect();
        if !light.is_empty() {
            batch.extend((0..nl).map(|k| light[k % light.len()]));
        }
        batch
    }

    /// Online Shapers print a formation of their products at a time on one of
    /// their free platforms (the smallest the biggest unit fits, else the
    /// biggest), on a beat set by their tech and level. Without a free platform
    /// it waits for one.
    pub(crate) fn node_prints(&mut self, now: u32) -> HostResult<()> {
        let ready: Vec<usize> = (0..self.nodes.len())
            .filter(|i| {
                let n = &self.nodes[*i];
                n.raised && now >= n.next_print && n.kind == SiteKind::Printer
            })
            .collect();
        for i in ready {
            let n = self.nodes[i].clone();
            if !world::alive(n.unit)?
                || self.printing.iter().any(|p| p.source == n.unit && !p.round)
            {
                continue;
            }
            let batch = self.batch_of(&n, shaper_batch);
            if batch.is_empty() {
                continue;
            }
            let radius = self.roster.radius(&batch);
            let free: Vec<(u32, Fx)> = self
                .shaper_pads(&n)?
                .into_iter()
                .filter(|(pad, _)| !self.spot_taken(Spot::Pad(*pad)))
                .collect();
            let fit = free
                .iter()
                .filter(|(_, room)| radius <= *room)
                .min_by_key(|(pad, room)| (*room, *pad))
                .or_else(|| {
                    free.iter()
                        .max_by_key(|(pad, room)| (*room, std::cmp::Reverse(*pad)))
                });
            let Some(&(pad, _)) = fit else {
                self.nodes[i].next_print = now + HZ;
                continue;
            };
            let tech = batch
                .iter()
                .map(|p| self.roster.tech(*p))
                .max()
                .unwrap_or(1);
            let route = Route::Site(n.site as usize);
            self.print_formation(&batch, Spot::Pad(pad), n.unit, route, false, now)?;
            // Slower for bigger units; faster as the rounds climb and as it grows.
            // The more Shapers stand, the slower each prints: the facility grows
            // busier, not runaway.
            let online = self.nodes.iter().filter(|n| n.raised).count() as u32;
            let beat = (14 + 10 * tech as u32) * HZ * 10 / (10 + self.round.min(20) as u32 / 2);
            let beat = beat * (6 + online) / 7;
            let beat = beat * 20 / (20 + n.level.min(200) as u32);
            let node = &mut self.nodes[i];
            node.printed += batch.len() as u32;
            node.next_print = now + beat;
        }
        Ok(())
    }

    /// Shapers that died since last tick: their bases unravel, and the defenders
    /// are told.
    pub(crate) fn nodes_lost(&mut self) -> HostResult<()> {
        let mut lost = Vec::new();
        let mut standing = Vec::with_capacity(self.nodes.len());
        for n in std::mem::take(&mut self.nodes) {
            if world::alive(n.unit)? {
                standing.push(n);
            } else {
                lost.push(n);
            }
        }
        self.nodes = standing;
        for n in lost {
            // Its base unravels with it; its foot went with its unit.
            self.unravel(&n)?;
            self.nodes_destroyed += 1;
            // Its site stands empty until the ray reseeds it.
            if let Some(r) = self.reseed_from.get_mut(n.site as usize) {
                *r = reseed_round(self.round);
            }
            if let Some(site) = self.layout.sites.get(n.site as usize) {
                hud::node_destroyed(site, n.raised)?;
            }
            crate::win::publish(self)?;
        }
        Ok(())
    }

    /// The Shaper standing or rising whose unit is `unit`.
    pub(crate) fn node_of(&self, unit: u32) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|n| n.unit == unit && unit != NO_UNIT)
    }
}
