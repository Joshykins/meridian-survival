//! Survival's models, made by code outside the base game's catalogue (mc-models), and
//! written as the bundle's `meshes/survival.mcmesh` ([`survival_bundle`], the program
//! `mc-survival-meshes`):
//!
//! - [`engine`]: the Replication Engine, the facility's heart.
//! - [`shaper`]: the four Shapers at each of their sixteen stages, the silo and the
//!   pieces of their bases.
//!
//! Every point the game reads off a model (the engine's bays and lance, a Shaper's Lens,
//! halo and gate, a platform's print beams) goes into the file as a named anchor; the
//! mode script (`modes/survival`) and the renderer read the anchors, never this crate.

pub mod engine;
mod export;
pub mod shaper;

pub use export::survival_bundle;

use mc_models::{Model, ModelDef};

/// Every model made here.
fn catalogue() -> impl Iterator<Item = &'static ModelDef> {
    engine::MODELS
        .iter()
        .chain(shaper::MODELS.iter().flat_map(|m| m.iter()))
}

/// Every key [`build_model`] makes.
pub fn all_model_keys() -> Vec<&'static str> {
    catalogue().map(|def| def.key).collect()
}

/// The model `key`, at the size it is authored at; `None` for a key not made here.
pub fn build_model(key: &str) -> Option<Model> {
    catalogue()
        .find(|def| def.key == key)
        .map(mc_models::build_def)
}

/// The model `key` fitted to a collision `radius` and `height` at `tech`.
pub fn build_model_scaled(key: &str, radius: f32, height: f32, tech: u8) -> Option<Model> {
    catalogue()
        .find(|def| def.key == key)
        .map(|def| mc_models::build_def_scaled(def, radius, height, tech))
}

/// The size `key` is authored at: (collision radius, height).
pub fn authored_size(key: &str) -> Option<(f32, f32)> {
    catalogue()
        .find(|def| def.key == key)
        .map(|def| def.nominal[0])
}
