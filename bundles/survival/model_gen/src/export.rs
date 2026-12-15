//! Survival's 71 models as one `.mcmesh`, with every point the game reads off them as
//! a named anchor: `turret_pivot`, `spinner_pivot`, `muzzle`, `ray`, `bay_projector`
//! 0..8 and `print_spot` 0..8 on the engine; `lens`, `halo_blade` (its scalar the
//! blade's length) and `halo_slot` 0..N on a Shaper, `gate_emitter` 0..5 on the
//! Gatewright too; `pad_emitter` 0..N on a platform or a slip. Each Shaper's stages are
//! a stage group, its threshold the level each is first drawn at.

use mc_mesh::export::{anchor, mesh_model_of, outward, ExportError, FORWARD, UP};
use mc_mesh::{MeshAnchor, MeshBundle, MeshModel, StageGroup, StageStep};

use crate::{engine, shaper};

/// The model `key` made here as a bundle's, with `anchors`.
fn mesh_model(key: &str, anchors: Vec<MeshAnchor>) -> Result<MeshModel, ExportError> {
    let unknown = || ExportError::UnknownModel(key.to_owned());
    let model = crate::build_model(key).ok_or_else(unknown)?;
    let nominal = crate::authored_size(key).ok_or_else(unknown)?;
    mesh_model_of(&model, nominal, anchors)
}

/// The Replication Engine's points: its pivots, the lance's muzzle, the ray's emitter,
/// and each print bay's projector head and the spot its unit stands on.
fn engine_anchors(model: &MeshModel) -> Vec<MeshAnchor> {
    let mut anchors = vec![
        anchor("turret_pivot", 0, model.turret_pivot, UP, 0.0),
        anchor("spinner_pivot", 0, model.spinner_pivot, UP, 0.0),
        anchor("muzzle", 0, engine::LANCE_MUZZLE.to_array(), FORWARD, 0.0),
        anchor("ray", 0, engine::ENGINE_RAY_EMITTER, UP, 0.0),
    ];
    for (name, r, z) in [
        (
            "bay_projector",
            engine::BAY_PROJECTOR_RADIUS,
            engine::BAY_PROJECTOR_Z,
        ),
        ("print_spot", engine::BAY_PRINT_RADIUS, 0.0),
    ] {
        for k in 0..engine::BAY_COUNT {
            let a = k as f32 * std::f32::consts::TAU / engine::BAY_COUNT as f32;
            let out = [a.cos(), a.sin(), 0.0];
            anchors.push(anchor(name, k, [out[0] * r, out[1] * r, z], out, 0.0));
        }
    }
    anchors
}

/// A Shaper's points at `level`, by `kind` (0 the printer, 1 the Seedcaster, 2 the
/// Unmaker, 3 the Gatewright): its Lens, its halo's blades, and a Gatewright's gate.
fn shaper_anchors(kind: u8, level: u16) -> Vec<MeshAnchor> {
    let blade = shaper::halo_blade(kind, level);
    let lens = [0.0, 0.0, shaper::lens_height(kind, level)];
    let mut anchors = vec![
        anchor("lens", 0, lens, UP, 0.0),
        // The blades hang point down.
        anchor("halo_blade", 0, lens, [0.0, 0.0, -1.0], blade),
    ];
    for k in 0..shaper::halo_slot_count(kind, level) {
        let at = shaper::halo_slot(kind, level, k);
        anchors.push(anchor("halo_slot", k, at, outward(at), blade));
    }
    if kind == 3 {
        for (k, at) in shaper::gate_emitters(level).into_iter().enumerate() {
            anchors.push(anchor("gate_emitter", k, at, FORWARD, 0.0));
        }
    }
    anchors
}

/// The base pieces with print beams, in `shaper::pad_emitters` order.
const PADS: [&str; 4] = [
    "progenitor_platform",
    "progenitor_platform_great",
    "progenitor_slip",
    "progenitor_slip_great",
];

/// Survival's 71 models: the engine, the four Shapers' stages (a stage group each), the
/// silo, the platforms, the slips and the pylon.
pub fn survival_bundle() -> Result<MeshBundle, ExportError> {
    let mut bundle = MeshBundle::default();
    let mut engine = mesh_model("replication_engine", Vec::new())?;
    engine.anchors = engine_anchors(&engine);
    bundle.models.push(engine);
    for kind in 0..4u8 {
        let keys = shaper::stage_keys(kind);
        let mut steps = Vec::with_capacity(keys.len());
        for (key, level) in keys.iter().zip(shaper::STAGE_LEVELS) {
            steps.push(StageStep {
                threshold: u32::from(level),
                model: bundle.models.len() as u32,
                full_height: shaper::height(level),
            });
            let mut model = mesh_model(key, shaper_anchors(kind, level))?;
            model.staged_cut = true;
            bundle.models.push(model);
        }
        bundle.stage_groups.push(StageGroup {
            key: keys[0].to_owned(),
            steps,
        });
    }
    bundle
        .models
        .push(mesh_model("progenitor_silo", Vec::new())?);
    for (piece, key) in PADS.iter().enumerate() {
        let emitters = shaper::pad_emitters(piece)
            .into_iter()
            .enumerate()
            .map(|(k, at)| anchor("pad_emitter", k, at, UP, 0.0))
            .collect();
        bundle.models.push(mesh_model(key, emitters)?);
    }
    bundle
        .models
        .push(mesh_model("progenitor_pylon", Vec::new())?);
    mc_mesh::validate::check(&bundle, None)?;
    Ok(bundle)
}
