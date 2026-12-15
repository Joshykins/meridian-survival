//! Survival's 71 models go out as its bundle's meshes, through the file and back, and
//! come out the models built here: nothing of them is lost on the way to the bundle.

use mc_mesh::format::{MAX_LOD_TRIANGLES, MAX_LOD_VERTICES};
use mc_mesh::{decode_and_validate, encode, to_runtime_models, MeshBundle, MAX_MESHES_BYTES};
use mc_survival_models::{engine, shaper, survival_bundle};

/// `bundle` through a file and back, the same bundle; the file fits, and packed (as a
/// bundle is published, zstd) it is a small part of what a file may be.
fn round_trip(bundle: &MeshBundle) -> MeshBundle {
    let file = encode(bundle).unwrap();
    assert!(file.len() <= MAX_MESHES_BYTES);
    let packed = zstd::bulk::compress(&file, 3).unwrap();
    assert!(
        packed.len() * 4 < MAX_MESHES_BYTES,
        "{} bytes packed",
        packed.len()
    );
    let read = decode_and_validate(&file, None).unwrap();
    // Not `assert_eq`: a difference would print a hundred megabytes of vertices.
    assert!(read == *bundle, "the bundle read is not the bundle written");
    read
}

/// The model `key` as the renderer mounts it: its hull-shield directions packed at load.
fn mounted(key: &str) -> mc_models::Model {
    let mut model = mc_survival_models::build_model(key).unwrap();
    for lod in model.lods.iter_mut().chain(&mut model.far) {
        mc_models::shell::pack(&mut lod.vertices);
    }
    model
}

/// Every model of `bundle`, mounted, is the one built but for mc-models' own tables
/// of points by key, which the bundle carries as named anchors.
fn mounts_as_built(bundle: &MeshBundle) {
    let models = to_runtime_models(bundle).unwrap();
    assert_eq!(models.len(), bundle.models.len());
    for mut model in models {
        let built = mounted(&model.key);
        model.anchors = built.anchors.clone();
        assert!(model == built, "{} mounts differently", model.key);
    }
}

fn close(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
}

#[test]
fn survival_goes_out_whole_and_comes_back() {
    let bundle = survival_bundle().unwrap();
    assert_eq!(bundle.models.len(), 71);
    assert_eq!(bundle.stage_groups.len(), 4);
    let read = round_trip(&bundle);

    // Each level of each model is within what one level may be.
    for model in &read.models {
        for (k, lod) in model.levels().enumerate() {
            assert!(lod.vertices.len() <= MAX_LOD_VERTICES[k], "{}", model.key);
            assert!(
                lod.indices.len() / 3 <= MAX_LOD_TRIANGLES[k],
                "{}",
                model.key
            );
        }
    }

    // The engine: its pivots, the lance, the ray, and the eight bays.
    let (at, engine) = read.model("replication_engine").unwrap();
    assert_eq!(at, 0);
    assert_eq!(engine.anchors.len(), 4 + 2 * engine::BAY_COUNT);
    assert_eq!(
        engine.anchor("turret_pivot", 0).unwrap().pos,
        engine.turret_pivot
    );
    assert_eq!(
        engine.anchor("spinner_pivot", 0).unwrap().pos,
        engine.spinner_pivot
    );
    assert_eq!(
        engine.anchor("muzzle", 0).unwrap().pos,
        engine::LANCE_MUZZLE.to_array()
    );
    assert_eq!(
        engine.anchor("ray", 0).unwrap().pos,
        engine::ENGINE_RAY_EMITTER
    );
    for name in ["bay_projector", "print_spot"] {
        let bays: Vec<_> = engine.anchors_named(name).collect();
        assert_eq!(bays.len(), engine::BAY_COUNT);
        for (k, bay) in bays.iter().enumerate() {
            assert_eq!(bay.index as usize, k);
            // Each bay faces out along its own spoke.
            let r = bay.pos[0].hypot(bay.pos[1]);
            assert!(close(bay.dir, [bay.pos[0] / r, bay.pos[1] / r, 0.0]));
        }
        // The first faces +x, the third +y.
        assert!(close(bays[0].dir, [1.0, 0.0, 0.0]));
        assert!(close(bays[2].dir, [0.0, 1.0, 0.0]));
    }
    let (projector_r, projector_z) = (engine::BAY_PROJECTOR_RADIUS, engine::BAY_PROJECTOR_Z);
    assert!(close(
        engine.anchor("bay_projector", 0).unwrap().pos,
        [projector_r, 0.0, projector_z]
    ));
    assert!(close(
        engine.anchor("print_spot", 4).unwrap().pos,
        [-engine::BAY_PRINT_RADIUS, 0.0, 0.0]
    ));

    // The four Shapers: sixteen stages each, ascending, each stage its own model with
    // its Lens, its halo and (the Gatewright) its gate.
    for kind in 0..4u8 {
        let keys = shaper::stage_keys(kind);
        let group = read.stage_group(keys[0]).unwrap();
        assert_eq!(group.steps.len(), shaper::STAGES);
        for (n, step) in group.steps.iter().enumerate() {
            let level = shaper::STAGE_LEVELS[n];
            assert_eq!(step.threshold, level as u32);
            assert_eq!(step.full_height, shaper::height(level));
            let model = &read.models[step.model as usize];
            assert_eq!(model.key, keys[n]);
            assert!(model.staged_cut && !model.cutaway);

            let lens = model.anchor("lens", 0).unwrap();
            assert_eq!(lens.pos, [0.0, 0.0, shaper::lens_height(kind, level)]);
            let blade = model.anchor("halo_blade", 0).unwrap();
            assert_eq!(blade.scalar, shaper::halo_blade(kind, level));
            let slots: Vec<_> = model.anchors_named("halo_slot").collect();
            assert_eq!(slots.len(), shaper::halo_slot_count(kind, level));
            for (k, slot) in slots.iter().enumerate() {
                assert_eq!(slot.index as usize, k);
                assert_eq!(slot.pos, shaper::halo_slot(kind, level, k));
            }
            let gate: Vec<_> = model.anchors_named("gate_emitter").map(|a| a.pos).collect();
            if kind == 3 {
                assert_eq!(gate, shaper::gate_emitters(level));
                assert_eq!(gate.len(), 5);
            } else {
                assert!(gate.is_empty());
            }
            assert_eq!(model.anchors.len(), 2 + slots.len() + gate.len());
        }
        // A Shaper between two stages wears the lower; one past the last, the last.
        assert_eq!(group.at(9).unwrap().threshold, 8);
        assert_eq!(group.at(1000).unwrap().threshold, 40);
    }

    // The base pieces' print beams.
    for (piece, key) in [
        "progenitor_platform",
        "progenitor_platform_great",
        "progenitor_slip",
        "progenitor_slip_great",
    ]
    .into_iter()
    .enumerate()
    {
        let (_, model) = read.model(key).unwrap();
        let pads: Vec<_> = model.anchors_named("pad_emitter").map(|a| a.pos).collect();
        assert!(!pads.is_empty(), "{key}");
        assert_eq!(pads, shaper::pad_emitters(piece), "{key}");
        assert_eq!(model.anchors.len(), pads.len());
    }
    for key in ["progenitor_silo", "progenitor_pylon"] {
        assert!(read.model(key).unwrap().1.anchors.is_empty());
    }

    mounts_as_built(&read);
}
